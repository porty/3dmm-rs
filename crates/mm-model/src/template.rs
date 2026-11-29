//! [`ActorTemplate`]: a whole `TMPL` subtree decoded, plus posing.
//!
//! This follows `TMPL::_FInit`, `TMPL::FSetActnCel`, `TMPL::FSetDefaultCost`
//! (`SRC/ENGINE/TMPL.CPP`) and `BODY::_FInitShape`, `BODY::SetPartSetCmtl`
//! (`SRC/ENGINE/BODY.CPP`):
//!
//! * The body is a tree of BRender actors: one per entry of `GLPI`; an entry
//!   of `-1` (`ivNil`) hangs the part off the body's root actor, otherwise
//!   off the given part. A part's matrix is relative to its parent, so its
//!   world matrix is `local · parent_world` (row vectors).
//! * For a cel, every part `i` takes `cel.parts[i]`: the model is the
//!   `BMDL` child of the `TMPL` with chid `chidModl` — unless `chidModl` is
//!   `chidNil` (-1), in which case the part keeps its current model, which
//!   for accessories is the one installed by the costume — and the matrix
//!   is `GLXF[imat34]`.
//! * A costume is one `CMTL` per body part set. `SetPartSetCmtl` walks the
//!   parts in ascending order; the k-th part belonging to the set gets the
//!   CMTL's material (and accessory model, if any) with chid k.
//! * The default costume is the first cmid of every set in `GGCM`.

use std::collections::BTreeMap;

use mm_chunky::{ChunkId, ChunkyFile};
use mm_core::{ChunkNumber, Error, Result};

use crate::bmdl::Model;
use crate::math::{FixedMat34, Mat34};
use crate::mtrl::{CustomMaterial, Material};
use crate::tmpl::{
    self, CHID_MODEL_NIL, Cel, FACTN_STATIC, Tag, TemplateHeader, parse_action_header,
};
use crate::util::{self, ACTN, BMDL, CMTL, GGCL, GGCM, GLBS, GLMS, GLPI, GLXF, TDT, TMPL};

/// Maximum number of body parts accepted (BRender actors are allocated per
/// part; real templates have at most a few dozen).
pub const MAX_PARTS: usize = 1024;

/// One action of a template.
#[derive(Debug, Clone, PartialEq)]
pub struct Action {
    /// The action id (`anid`, the chid under the `TMPL`).
    pub id: u32,
    /// The `ACTN` chunk.
    pub chunk: ChunkId,
    /// The action's name (the `ACTN` chunk name).
    pub name: String,
    /// `grfactn` (`tmpl::FACTN_*`).
    pub flags: u32,
    /// The cels.
    pub cels: Vec<Cel>,
    /// `GLXF`: the matrices referenced by `CelPart::matrix`.
    pub matrices: Vec<Mat34>,
    /// The raw (16.16) matrices.
    pub matrices_fixed: Vec<FixedMat34>,
    /// `GLMS`: motion-match sounds indexed by `Cel::sound`.
    pub sounds: Vec<Tag>,
}

impl Action {
    /// Whether this is a stationary action (`factnStatic`).
    pub fn is_static(&self) -> bool {
        self.flags & FACTN_STATIC != 0
    }

    /// Wrap a cel number the way `FSetActnCel` does (`celn % ccel`, made
    /// non-negative). `None` for an action without cels.
    pub fn wrap_cel(&self, celn: i64) -> Option<usize> {
        let n = i64::try_from(self.cels.len()).ok().filter(|&n| n > 0)?;
        usize::try_from(celn.rem_euclid(n)).ok()
    }

    /// Total distance travelled over one loop of the action (16.16 summed,
    /// converted to float).
    pub fn loop_distance(&self) -> f32 {
        self.cels.iter().map(|c| util::fx(c.distance)).sum()
    }
}

/// Which costume piece each body part set wears.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Costume {
    /// Per body part set: the cmid (chid of a `CMTL` under the `TMPL`) or
    /// `None` for no material.
    pub cmids: Vec<Option<u32>>,
}

/// A posed body part.
#[derive(Debug, Clone, Copy)]
pub struct PosedPart<'a> {
    /// The body part index.
    pub part: usize,
    /// The body part set the part belongs to.
    pub part_set: usize,
    /// The chunk the model came from.
    pub model_chunk: ChunkId,
    /// The model.
    pub model: &'a Model,
    /// The part's matrix relative to its parent.
    pub local: Mat34,
    /// Model-to-body (template space) matrix.
    pub world: Mat34,
    /// The material applied by the costume, if any.
    pub material: Option<&'a Material>,
}

/// A fully decoded actor / prop template.
#[derive(Debug, Clone)]
pub struct ActorTemplate {
    /// The `TMPL` chunk number.
    pub cno: ChunkNumber,
    /// The template's name (the `TMPL` chunk name).
    pub name: String,
    /// The `TMPLF`.
    pub header: TemplateHeader,
    /// `GLPI`: parent of each body part (-1 for the root).
    pub parents: Vec<i16>,
    /// `GLBS`: body part set of each body part.
    pub part_sets: Vec<i16>,
    /// Number of body part sets (`_cbset`: highest GLBS entry + 1).
    pub set_count: usize,
    /// `GGCM`: cmids available per body part set; the first is the default.
    pub costumes: Vec<Vec<u32>>,
    /// Whether `GGCM` was missing and rebuilt from the CMTLs (as the
    /// original's fallback does).
    pub costumes_rebuilt: bool,
    /// The actions, indexed by anid.
    pub actions: Vec<Action>,
    /// `BMDL` children of the `TMPL` by chid.
    pub models: BTreeMap<u32, (ChunkId, Model)>,
    /// `CMTL` children of the `TMPL` by cmid (chid).
    pub custom_materials: BTreeMap<u32, CustomMaterial>,
}

impl ActorTemplate {
    /// Decode the `TMPL` chunk `cno` of `file` and everything below it.
    ///
    /// 3-D text templates (those with a `TDT ` child) have no body data and
    /// return [`Error::Unsupported`].
    pub fn load(file: &ChunkyFile, cno: impl Into<ChunkNumber>) -> Result<Self> {
        let id = ChunkId::new(TMPL, cno);
        let c = util::chunk(file, id)?;
        if util::kid(file, id, 0, TDT).is_some() {
            return Err(Error::unsupported(format!("{id} is a 3-D text template")));
        }
        let header = TemplateHeader::parse(&file.data(c)?)?;
        let name = c.name.clone().unwrap_or_default();

        let parents =
            tmpl::parse_i16_list(&file.data(util::required_kid(file, id, 0, GLPI)?)?, "GLPI")?;
        let part_sets =
            tmpl::parse_i16_list(&file.data(util::required_kid(file, id, 0, GLBS)?)?, "GLBS")?;
        if parents.len() != part_sets.len() {
            return Err(Error::invalid(format!(
                "{id}: GLPI has {} parts but GLBS {}",
                parents.len(),
                part_sets.len()
            )));
        }
        if parents.len() > MAX_PARTS {
            return Err(Error::too_large(format!(
                "{id}: {} body parts",
                parents.len()
            )));
        }
        check_tree(&parents).map_err(|e| Error::invalid(format!("{id}: {e}")))?;
        if let Some(bad) = part_sets.iter().find(|&&s| s < 0) {
            return Err(Error::invalid(format!(
                "{id}: negative body part set {bad}"
            )));
        }
        let set_count = part_sets.iter().map(|&s| s as usize + 1).max().unwrap_or(0);

        let mut models = BTreeMap::new();
        let mut custom_materials = BTreeMap::new();
        let mut action_kids = BTreeMap::new();
        for k in &c.kids {
            let Some(kc) = file.get_id(k.id) else {
                continue;
            };
            if k.id.tag == BMDL {
                // FGetKidChidCtg takes the first kid with a given chid.
                if let std::collections::btree_map::Entry::Vacant(v) = models.entry(k.chid.0) {
                    let m = Model::parse(&file.data(kc)?)
                        .map_err(|e| Error::invalid(format!("{}: {e}", k.id)))?;
                    v.insert((k.id, m));
                }
            } else if k.id.tag == CMTL {
                if let std::collections::btree_map::Entry::Vacant(v) =
                    custom_materials.entry(k.chid.0)
                {
                    let cm = CustomMaterial::load(file, k.id.number)
                        .map_err(|e| Error::invalid(format!("{}: {e}", k.id)))?;
                    v.insert(cm);
                }
            } else if k.id.tag == ACTN {
                action_kids.entry(k.chid.0).or_insert(k.id);
            }
        }

        // _cactn: actions are counted by contiguous chids from 0.
        let mut actions = Vec::new();
        for anid in 0u32.. {
            let Some(&aid) = action_kids.get(&anid) else {
                break;
            };
            actions.push(
                load_action(file, aid, anid).map_err(|e| Error::invalid(format!("{aid}: {e}")))?,
            );
        }

        let (costumes, costumes_rebuilt) = match util::kid(file, id, 0, GGCM) {
            Some(g) => (tmpl::parse_costume_lists(&file.data(g)?)?, false),
            None => {
                // TMPL::_FInit's LBuildGgcm fallback: every CMTL kid, in kid
                // order, grouped by its body part set.
                let mut lists = vec![Vec::new(); set_count];
                for k in c.kids.iter().filter(|k| k.id.tag == CMTL) {
                    if let Some(cm) = custom_materials.get(&k.chid.0)
                        && let Some(l) = usize::try_from(cm.part_set)
                            .ok()
                            .and_then(|s| lists.get_mut(s))
                    {
                        l.push(k.chid.0);
                    }
                }
                (lists, true)
            }
        };

        Ok(ActorTemplate {
            cno: id.number,
            name,
            header,
            parents,
            part_sets,
            set_count,
            costumes,
            costumes_rebuilt,
            actions,
            models,
            custom_materials,
        })
    }

    /// Number of body parts.
    pub fn part_count(&self) -> usize {
        self.parents.len()
    }

    /// Whether the template is a prop.
    pub fn is_prop(&self) -> bool {
        self.header.is_prop()
    }

    /// Find an action by name (case-insensitive).
    pub fn action_by_name(&self, name: &str) -> Option<usize> {
        self.actions
            .iter()
            .position(|a| a.name.eq_ignore_ascii_case(name))
    }

    /// The default costume (`FSetDefaultCost`): the first cmid of each set.
    pub fn default_costume(&self) -> Costume {
        Costume {
            cmids: (0..self.set_count)
                .map(|s| self.costumes.get(s).and_then(|l| l.first().copied()))
                .collect(),
        }
    }

    /// The number of costume choices for a body part set (`CcmidOfBset`).
    pub fn costume_count(&self, set: usize) -> usize {
        self.costumes.get(set).map_or(0, Vec::len)
    }

    /// A costume choosing, for every set, the `choice`-th cmid (wrapping),
    /// e.g. to cycle through outfits.
    pub fn costume_variant(&self, choice: usize) -> Costume {
        Costume {
            cmids: (0..self.set_count)
                .map(|s| {
                    let l = self.costumes.get(s)?;
                    l.get(choice % l.len().max(1)).copied()
                })
                .collect(),
        }
    }

    /// Whether body part set `set` holds accessories (`FBsetIsAccessory`:
    /// its default CMTL has a model child with chid 0).
    pub fn is_accessory_set(&self, set: usize) -> bool {
        self.costumes
            .get(set)
            .and_then(|l| l.first())
            .and_then(|cmid| self.custom_materials.get(cmid))
            .and_then(|cm| cm.parts.first())
            .is_some_and(|p| p.model.is_some())
    }

    /// Pose the body for cel `cel` of action `action` wearing the default
    /// costume. Parts without a model are omitted from the result (their
    /// transforms still apply to their children).
    pub fn pose(&self, action: usize, cel: i64) -> Result<Vec<PosedPart<'_>>> {
        self.pose_with(action, cel, &self.default_costume(), &Mat34::IDENTITY)
    }

    /// Pose a *fresh* body (as just created by `TMPL::PbodyCreate` with `costume` applied)
    /// for one cel, with an explicit root matrix (the body's root BRender actor, e.g. the
    /// actor's placement in the scene).
    ///
    /// Stateless: a `chidNil` part shows the costume's accessory model (or nothing), never
    /// a model installed by an earlier cel, and generic materials cannot be expressed. To
    /// play an actor frame after frame use [`crate::Body`], which keeps state exactly as
    /// `BODY` does. For repeated calls without allocating use
    /// [`pose_into`](Self::pose_into).
    pub fn pose_with(
        &self,
        action: usize,
        cel: i64,
        costume: &Costume,
        root: &Mat34,
    ) -> Result<Vec<PosedPart<'_>>> {
        let mut out = Vec::new();
        self.pose_into(
            action,
            cel,
            costume,
            root,
            &mut PoseScratch::default(),
            &mut out,
        )?;
        Ok(out)
    }

    /// [`pose_with`](Self::pose_with) into reusable buffers: `out` is cleared and filled,
    /// and nothing is allocated once `scratch` and `out` have grown to the template's size.
    /// The body part tree is not revalidated (it was at [`load`](Self::load)); a
    /// hand-built template with a bad tree still gets an error, not a hang.
    pub fn pose_into<'a>(
        &'a self,
        action: usize,
        cel: i64,
        costume: &Costume,
        root: &Mat34,
        scratch: &mut PoseScratch,
        out: &mut Vec<PosedPart<'a>>,
    ) -> Result<()> {
        out.clear();
        let act = self
            .actions
            .get(action)
            .ok_or_else(|| Error::not_found(format!("action {action}")))?;
        let icel = act
            .wrap_cel(cel)
            .ok_or_else(|| Error::invalid(format!("action {action} has no cels")))?;
        let c = &act.cels[icel];
        let n = self.part_count();
        if c.parts.len() < n || self.part_sets.len() < n {
            return Err(Error::invalid(format!(
                "action {action} cel {icel}: {} CPS for {n} body parts",
                c.parts.len()
            )));
        }

        // Costume slot (cmid, index within the CMTL) of every part.
        scratch.slot.clear();
        scratch.slot.resize(n, None);
        for set in 0..self.set_count {
            let Some((cmid, cm)) = costume
                .cmids
                .get(set)
                .copied()
                .flatten()
                .and_then(|cmid| Some((cmid, self.custom_materials.get(&cmid)?)))
            else {
                continue;
            };
            // SetPartSetCmtl applies a CMTL to the set it names.
            let Ok(target) = usize::try_from(cm.part_set) else {
                continue;
            };
            let mut k = 0usize;
            for i in 0..n {
                if usize::try_from(self.part_sets[i]) == Ok(target) {
                    scratch.slot[i] = Some((cmid, k));
                    k += 1;
                }
            }
        }

        // Local matrices; models are checked here and looked up again below.
        scratch.local.clear();
        for (i, cps) in c.parts.iter().take(n).enumerate() {
            let m = usize::try_from(cps.matrix)
                .ok()
                .and_then(|m| act.matrices.get(m))
                .ok_or_else(|| {
                    Error::invalid(format!(
                        "action {action} cel {icel} part {i}: matrix {} of {}",
                        cps.matrix,
                        act.matrices.len()
                    ))
                })?;
            scratch.local.push(*m);
            if cps.model != CHID_MODEL_NIL && !self.models.contains_key(&model_chid(cps.model)) {
                return Err(Error::not_found(format!(
                    "action {action} cel {icel} part {i}: no BMDL with chid {}",
                    model_chid(cps.model)
                )));
            }
        }

        compose_into(
            &self.parents,
            &scratch.local,
            root,
            &mut scratch.world,
            &mut scratch.done,
            &mut scratch.stack,
        )?;
        for i in 0..n {
            let slot = scratch.slot[i].and_then(|(cmid, k)| {
                self.custom_materials
                    .get(&cmid)
                    .and_then(|cm| cm.parts.get(k))
            });
            let cps = c.parts[i];
            let model = if cps.model == CHID_MODEL_NIL {
                slot.and_then(|p| p.model.as_ref())
            } else {
                self.models.get(&model_chid(cps.model))
            };
            if let Some((cid, m)) = model {
                out.push(PosedPart {
                    part: i,
                    part_set: self.part_sets[i] as usize,
                    model_chunk: *cid,
                    model: m,
                    local: scratch.local[i],
                    world: scratch.world[i],
                    material: slot.and_then(|p| p.material.as_ref()),
                });
            }
        }
        Ok(())
    }
}

/// `_PmodlFetch(cps.chidModl)` sign-extends the short to a CHID.
fn model_chid(m: i16) -> u32 {
    i32::from(m) as u32
}

/// Reusable buffers for [`ActorTemplate::pose_into`].
#[derive(Debug, Clone, Default)]
pub struct PoseScratch {
    slot: Vec<Option<(u32, usize)>>,
    local: Vec<Mat34>,
    world: Vec<Mat34>,
    done: Vec<bool>,
    stack: Vec<usize>,
}

fn load_action(file: &ChunkyFile, id: ChunkId, anid: u32) -> Result<Action> {
    let c = util::chunk(file, id)?;
    let flags = parse_action_header(&file.data(c)?)?;
    let cels = tmpl::parse_cels(&file.data(util::required_kid(file, id, 0, GGCL)?)?)?;
    let matrices_fixed = tmpl::parse_matrices(&file.data(util::required_kid(file, id, 0, GLXF)?)?)?;
    let sounds = match util::kid(file, id, 0, GLMS) {
        Some(g) => tmpl::parse_sound_tags(&file.data(g)?)?,
        None => Vec::new(),
    };
    Ok(Action {
        id: anid,
        chunk: id,
        name: c.name.clone().unwrap_or_default(),
        flags,
        cels,
        matrices: matrices_fixed.iter().map(FixedMat34::to_f32).collect(),
        matrices_fixed,
        sounds,
    })
}

/// Validate a GLPI parent list: every parent is -1 or a valid part index and
/// the graph has no cycles.
pub fn check_tree(parents: &[i16]) -> std::result::Result<(), String> {
    for (i, &p) in parents.iter().enumerate() {
        if p < -1 || (p >= 0 && p as usize >= parents.len()) {
            return Err(format!("body part {i} has parent {p}"));
        }
    }
    for start in 0..parents.len() {
        let mut cur = start;
        for _ in 0..=parents.len() {
            match parents[cur] {
                -1 => break,
                p => cur = p as usize,
            }
            if cur == start {
                return Err(format!("body part {start} is its own ancestor"));
            }
        }
        if parents[cur] != -1 {
            return Err(format!("body part {start} has a cyclic ancestry"));
        }
    }
    Ok(())
}

/// Compose hierarchical transforms: `world[i] = local[i] · world[parent[i]]`,
/// with `root` as the parent of the top-level parts.
pub fn compose(parents: &[i16], local: &[Mat34], root: &Mat34) -> Result<Vec<Mat34>> {
    check_tree(parents).map_err(Error::invalid)?;
    let mut world = Vec::new();
    compose_into(
        parents,
        local,
        root,
        &mut world,
        &mut Vec::new(),
        &mut Vec::new(),
    )?;
    Ok(world)
}

/// [`compose`] into reusable buffers, in O(n) without validating the tree first: a bad
/// parent index or a cycle is reported when the walk meets it.
pub fn compose_into(
    parents: &[i16],
    local: &[Mat34],
    root: &Mat34,
    world: &mut Vec<Mat34>,
    done: &mut Vec<bool>,
    stack: &mut Vec<usize>,
) -> Result<()> {
    let n = parents.len();
    if local.len() < n {
        return Err(Error::invalid("fewer matrices than body parts"));
    }
    world.clear();
    world.resize(n, *root);
    done.clear();
    done.resize(n, false);
    for start in 0..n {
        if done[start] {
            continue;
        }
        // Walk up to the first resolved ancestor (or the root), then back down.
        stack.clear();
        let mut cur = Some(start);
        while let Some(i) = cur {
            if done[i] {
                break;
            }
            if stack.len() >= n {
                return Err(Error::invalid(format!(
                    "body part {start} has a cyclic ancestry"
                )));
            }
            stack.push(i);
            cur = match parents[i] {
                -1 => None,
                p if p >= 0 && (p as usize) < n => Some(p as usize),
                p => return Err(Error::invalid(format!("body part {i} has parent {p}"))),
            };
        }
        let mut acc = cur.map_or(*root, |i| world[i]);
        while let Some(i) = stack.pop() {
            acc = local[i].then(&acc);
            world[i] = acc;
            done[i] = true;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compose_into_is_linear_and_reports_bad_trees() {
        let mut t = Mat34::IDENTITY;
        t.m[3] = [1.0, 0.0, 0.0];
        // A deep chain given leaf first.
        let n = 500;
        let parents: Vec<i16> = (0..n)
            .map(|i| if i == n - 1 { -1 } else { i + 1 })
            .collect();
        let local = vec![t; n as usize];
        let (mut w, mut d, mut s) = (Vec::new(), Vec::new(), Vec::new());
        compose_into(&parents, &local, &Mat34::IDENTITY, &mut w, &mut d, &mut s).unwrap();
        assert_eq!(w[0].m[3], [n as f32, 0.0, 0.0]);
        assert_eq!(compose(&parents, &local, &Mat34::IDENTITY).unwrap(), w);
        let cyclic = [1i16, 2, 0];
        assert!(compose_into(&cyclic, &local, &Mat34::IDENTITY, &mut w, &mut d, &mut s).is_err());
        let bad = [-1i16, 7];
        assert!(compose_into(&bad, &local, &Mat34::IDENTITY, &mut w, &mut d, &mut s).is_err());
        assert!(
            compose_into(
                &[-1, 0],
                &local[..1],
                &Mat34::IDENTITY,
                &mut w,
                &mut d,
                &mut s
            )
            .is_err()
        );
    }
}
