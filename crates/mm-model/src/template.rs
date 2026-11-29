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

    /// Pose with an explicit costume and root matrix (the body's root
    /// BRender actor, e.g. the actor's placement in the scene).
    pub fn pose_with(
        &self,
        action: usize,
        cel: i64,
        costume: &Costume,
        root: &Mat34,
    ) -> Result<Vec<PosedPart<'_>>> {
        let act = self
            .actions
            .get(action)
            .ok_or_else(|| Error::not_found(format!("action {action}")))?;
        let icel = act
            .wrap_cel(cel)
            .ok_or_else(|| Error::invalid(format!("action {action} has no cels")))?;
        let c = &act.cels[icel];
        let n = self.part_count();
        if c.parts.len() < n {
            return Err(Error::invalid(format!(
                "action {action} cel {icel}: {} CPS for {n} body parts",
                c.parts.len()
            )));
        }

        // Materials and accessory models from the costume.
        let mut material: Vec<Option<&Material>> = vec![None; n];
        let mut accessory: Vec<Option<&(ChunkId, Model)>> = vec![None; n];
        for set in 0..self.set_count {
            let Some(cm) = costume
                .cmids
                .get(set)
                .copied()
                .flatten()
                .and_then(|cmid| self.custom_materials.get(&cmid))
            else {
                continue;
            };
            // SetPartSetCmtl applies a CMTL to the set it names.
            let Ok(target) = usize::try_from(cm.part_set) else {
                continue;
            };
            let mut k = 0usize;
            for i in 0..n {
                if self.part_sets[i] as usize == target {
                    if let Some(p) = cm.parts.get(k) {
                        material[i] = p.material.as_ref();
                        accessory[i] = p.model.as_ref();
                    }
                    k += 1;
                }
            }
        }

        // Local matrices and models.
        let mut local = Vec::with_capacity(n);
        let mut model: Vec<Option<&(ChunkId, Model)>> = Vec::with_capacity(n);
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
            local.push(*m);
            if cps.model == CHID_MODEL_NIL {
                model.push(accessory[i]);
            } else {
                // `_PmodlFetch(cps.chidModl)` sign-extends the short to a CHID.
                let chid = i32::from(cps.model) as u32;
                let mm = self.models.get(&chid).ok_or_else(|| {
                    Error::not_found(format!(
                        "action {action} cel {icel} part {i}: no BMDL with chid {chid}"
                    ))
                })?;
                model.push(Some(mm));
            }
        }

        let world = compose(&self.parents, &local, root)?;
        let mut out = Vec::with_capacity(n);
        for i in 0..n {
            if let Some((cid, m)) = model[i] {
                out.push(PosedPart {
                    part: i,
                    part_set: self.part_sets[i] as usize,
                    model_chunk: *cid,
                    model: m,
                    local: local[i],
                    world: world[i],
                    material: material[i],
                });
            }
        }
        Ok(out)
    }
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
    if local.len() < parents.len() {
        return Err(Error::invalid("fewer matrices than body parts"));
    }
    let n = parents.len();
    let mut world: Vec<Option<Mat34>> = vec![None; n];
    for start in 0..n {
        // Walk up to the first resolved ancestor, then back down.
        let mut chain = Vec::new();
        let mut cur = Some(start);
        while let Some(i) = cur {
            if world[i].is_some() {
                break;
            }
            chain.push(i);
            cur = usize::try_from(parents[i]).ok();
        }
        let mut acc = match cur {
            Some(i) => world[i].unwrap_or(*root),
            None => *root,
        };
        for &i in chain.iter().rev() {
            acc = local[i].then(&acc);
            world[i] = Some(acc);
        }
    }
    Ok(world.into_iter().map(|w| w.unwrap_or(*root)).collect())
}
