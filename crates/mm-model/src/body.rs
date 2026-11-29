//! [`Body`]: the persistent per-actor body state of `BODY` (`SRC/ENGINE/BODY.CPP`), driven
//! by `TMPL::FSetActnCel` / `TMPL::FSetDefaultCost` (`SRC/ENGINE/TMPL.CPP`) and the
//! costume events of `ACTR` (`AEVCOST`, `SRC/ENGINE/ACTOR.CPP`).
//!
//! A `BODY` is a tree of BRender actors, one per body part, that *keeps* what was last
//! installed on it:
//!
//! * **Models.** `FSetActnCel` calls `SetPartModel` only for parts whose `CPS::chidModl` is
//!   not `chidNil`; a `chidNil` part keeps whatever model it has, which may be an accessory
//!   model installed by a costume (`SetPartSetCmtl`) *or* the model of an earlier cel.
//!   `SetPartSetCmtl` replaces a part's model only when the `CMTL` has one for it.
//! * **Materials**, per body part set: a `CMTL` (`SetPartSetCmtl`, the k-th part of the set
//!   gets the CMTL's material k) or one generic `MTRL` for every part of the set
//!   (`SetPartSetMtrl`, from an `AEVCOST` with `fCmtl == false`). Either replaces the other
//!   (`_RemoveMaterial`); models are untouched by `SetPartSetMtrl`.
//! * **Matrices**: each part's matrix relative to its parent, from the cel; the root's is
//!   the actor's placement (`LocateOrient`).
//!
//! At render time BRender lets a part without a material or model use its parent's
//! (`this_material = ap->material ? ap->material : material`, the same for `model`,
//! `zb/zbrendr.c`); [`Body::parts`] resolves both that way.
//!
//! [`ActorTemplate::pose_with`] is the stateless alternative: it poses a *fresh* body (no
//! model kept from earlier cels), which is only right for the first cel after a costume
//! change. Use a `Body` to play an actor frame after frame.
//!
//! A `Body` is created once per actor (allocations happen there); applying cels, costumes
//! and placements and iterating the posed parts allocate nothing.

use mm_chunky::ChunkId;
use mm_core::{Error, Result, Tag};

use crate::bmdl::Model;
use crate::math::Mat34;
use crate::mtrl::Material;
use crate::template::{ActorTemplate, Costume, check_tree};
use crate::tmpl::CHID_MODEL_NIL;

/// What a body part set wears (`BODY::_prgpcmtl[ibset]` or the parts' shared `MTRL`):
/// the per-set entry of an [`Outfit`] and of a [`Body`].
///
/// `M` is the caller's handle for a generic material (`AEVCOST::tag` with
/// `fCmtl == false`): the [`Tag`] by default, or e.g. an `Arc` of a loaded material.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub enum PartSetMaterial<M = Tag> {
    /// Nothing applied: the parts inherit their parent's material.
    #[default]
    None,
    /// A custom material: the `CMTL` child of the template with this cmid.
    Cmtl(u32),
    /// A generic material applied to every part of the set.
    Mtrl(M),
}

/// A costume that can also hold generic materials: one [`PartSetMaterial`] per body part
/// set. (The older [`Costume`] holds cmids only.)
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Outfit<M = Tag> {
    /// Per body part set, in set order.
    pub sets: Vec<PartSetMaterial<M>>,
}

impl<M> Default for Outfit<M> {
    fn default() -> Self {
        Outfit { sets: Vec::new() }
    }
}

impl<M> From<&Costume> for Outfit<M> {
    fn from(c: &Costume) -> Self {
        Outfit {
            sets: c
                .cmids
                .iter()
                .map(|c| c.map_or(PartSetMaterial::None, PartSetMaterial::Cmtl))
                .collect(),
        }
    }
}

/// The model installed on a body part.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PartModel {
    /// The template's `BMDL` with this chid (from a cel).
    Template(u32),
    /// The accessory model of part `index` of `CMTL` `cmid` (from a costume).
    Accessory {
        /// The CMTL's cmid.
        cmid: u32,
        /// The part slot within the CMTL.
        index: usize,
    },
}

/// The material a posed part is drawn with.
#[derive(Debug)]
pub enum PartMaterial<'a, M = Tag> {
    /// No material on the part or any ancestor: BRender's default material.
    None,
    /// Material `index` of `CMTL` `cmid`.
    Custom {
        /// The CMTL's cmid.
        cmid: u32,
        /// The part slot within the CMTL.
        index: usize,
        /// The material.
        material: &'a Material,
    },
    /// A generic material.
    Generic(&'a M),
}

impl<M> Clone for PartMaterial<'_, M> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<M> Copy for PartMaterial<'_, M> {}

impl<'a, M> PartMaterial<'a, M> {
    /// The custom material, if this is one.
    pub fn custom(&self) -> Option<&'a Material> {
        match *self {
            PartMaterial::Custom { material, .. } => Some(material),
            _ => None,
        }
    }
}

/// One posed body part of a [`Body`].
#[derive(Debug)]
pub struct BodyPart<'a, M = Tag> {
    /// The body part index.
    pub part: usize,
    /// The body part set it belongs to.
    pub part_set: usize,
    /// Which model is drawn (the part's own, or the nearest ancestor's).
    pub model_ref: PartModel,
    /// The chunk the model came from.
    pub model_chunk: ChunkId,
    /// The model.
    pub model: &'a Model,
    /// Whether the model is inherited from an ancestor (the part has none installed).
    pub model_inherited: bool,
    /// Matrix relative to the parent.
    pub local: Mat34,
    /// Model-to-world matrix (`local · parent world`, the root being the placement).
    pub world: Mat34,
    /// The material, inherited from the nearest ancestor that has one.
    pub material: PartMaterial<'a, M>,
    /// Whether [`material`](Self::material) is inherited.
    pub material_inherited: bool,
}

impl<M> Clone for BodyPart<'_, M> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<M> Copy for BodyPart<'_, M> {}

/// The persistent body of one actor (see the module docs).
#[derive(Debug, Clone)]
pub struct Body<M = Tag> {
    parents: Vec<i16>,
    part_sets: Vec<usize>,
    /// Position of each part within its set (`ibmtl` in `SetPartSetCmtl`).
    index_in_set: Vec<usize>,
    /// Parts in an order where every parent precedes its children.
    order: Vec<usize>,
    /// Parts in BRender's drawing order (see [`Body::draw_order`]).
    draw_order: Vec<usize>,
    set_count: usize,
    models: Vec<Option<PartModel>>,
    local: Vec<Mat34>,
    world: Vec<Mat34>,
    sets: Vec<PartSetMaterial<M>>,
    root: Mat34,
    dirty: bool,
}

impl<M> Body<M> {
    /// `TMPL::PbodyCreate`: a body for `t` wearing its default costume, all matrices
    /// identity and no models installed until the first [`set_action_cel`](Self::set_action_cel).
    pub fn new(t: &ActorTemplate) -> Result<Self> {
        let mut b = Self::bare(t)?;
        b.set_default_costume(t)?;
        Ok(b)
    }

    /// `BODY::PbodyNew`: a body with nothing installed.
    pub fn bare(t: &ActorTemplate) -> Result<Self> {
        let n = t.part_count();
        if t.part_sets.len() != n {
            return Err(Error::invalid(format!(
                "{} parents but {} part sets",
                n,
                t.part_sets.len()
            )));
        }
        check_tree(&t.parents).map_err(Error::invalid)?;
        let mut part_sets = Vec::with_capacity(n);
        for &s in &t.part_sets {
            let s = usize::try_from(s)
                .map_err(|_| Error::invalid(format!("negative body part set {s}")))?;
            if s >= t.set_count {
                return Err(Error::invalid(format!(
                    "body part set {s} of {}",
                    t.set_count
                )));
            }
            part_sets.push(s);
        }
        let mut seen = vec![0usize; t.set_count];
        let index_in_set = part_sets
            .iter()
            .map(|&s| {
                let k = seen[s];
                seen[s] += 1;
                k
            })
            .collect();
        // Depth-sort: a part's depth is larger than its parent's (the tree is acyclic).
        let depth: Vec<usize> = (0..n)
            .map(|mut i| {
                let mut d = 0;
                while let Ok(p) = usize::try_from(t.parents[i]) {
                    i = p;
                    d += 1;
                }
                d
            })
            .collect();
        let mut order: Vec<usize> = (0..n).collect();
        order.sort_by_key(|&i| depth[i]);
        let draw_order = brender_order(&t.parents);
        let mut sets = Vec::with_capacity(t.set_count);
        sets.resize_with(t.set_count, || PartSetMaterial::None);
        Ok(Body {
            parents: t.parents.clone(),
            part_sets,
            index_in_set,
            order,
            draw_order,
            set_count: t.set_count,
            models: vec![None; n],
            local: vec![Mat34::IDENTITY; n],
            world: vec![Mat34::IDENTITY; n],
            sets,
            root: Mat34::IDENTITY,
            dirty: true,
        })
    }

    fn check(&self, t: &ActorTemplate) -> Result<()> {
        if t.parents != self.parents || t.set_count != self.set_count {
            return Err(Error::invalid(
                "template does not match the one the body was made for",
            ));
        }
        Ok(())
    }

    /// Number of body parts.
    pub fn part_count(&self) -> usize {
        self.parents.len()
    }

    /// Number of body part sets.
    pub fn set_count(&self) -> usize {
        self.set_count
    }

    /// `TMPL::FSetActnCel`: install cel `celn` (wrapped) of action `anid`. Every part takes
    /// the cel's matrix; parts whose `chidModl` is not `chidNil` take the cel's model, the
    /// others keep their current one. Returns the cel's `dwr` (16.16). On error nothing
    /// changes (the original fetches every model before installing any).
    pub fn set_action_cel(&mut self, t: &ActorTemplate, anid: usize, celn: i64) -> Result<i32> {
        self.check(t)?;
        let act = t
            .actions
            .get(anid)
            .ok_or_else(|| Error::not_found(format!("action {anid}")))?;
        let icel = act
            .wrap_cel(celn)
            .ok_or_else(|| Error::invalid(format!("action {anid} has no cels")))?;
        let cel = &act.cels[icel];
        let n = self.part_count();
        if cel.parts.len() < n {
            return Err(Error::invalid(format!(
                "action {anid} cel {icel}: {} CPS for {n} body parts",
                cel.parts.len()
            )));
        }
        for (i, cps) in cel.parts.iter().take(n).enumerate() {
            if usize::try_from(cps.matrix).map_or(true, |m| m >= act.matrices.len()) {
                return Err(Error::invalid(format!(
                    "action {anid} cel {icel} part {i}: matrix {} of {}",
                    cps.matrix,
                    act.matrices.len()
                )));
            }
            if cps.model != CHID_MODEL_NIL && !t.models.contains_key(&model_chid(cps.model)) {
                return Err(Error::not_found(format!(
                    "action {anid} cel {icel} part {i}: no BMDL with chid {}",
                    model_chid(cps.model)
                )));
            }
        }
        for (i, cps) in cel.parts.iter().take(n).enumerate() {
            if cps.model != CHID_MODEL_NIL {
                self.models[i] = Some(PartModel::Template(model_chid(cps.model)));
            }
            self.local[i] = act.matrices[cps.matrix as usize];
        }
        self.dirty = true;
        Ok(cel.distance)
    }

    /// `BODY::SetPartSetCmtl`: apply `CMTL` `cmid` to the set it names. The k-th part of
    /// the set gets the CMTL's material k and, if the CMTL has one, its accessory model k.
    pub fn set_part_set_cmtl(&mut self, t: &ActorTemplate, cmid: u32) -> Result<()> {
        self.check(t)?;
        let cm = t
            .custom_materials
            .get(&cmid)
            .ok_or_else(|| Error::not_found(format!("no CMTL with cmid {cmid}")))?;
        let set = usize::try_from(cm.part_set)
            .ok()
            .filter(|&s| s < self.set_count)
            .ok_or_else(|| {
                Error::invalid(format!(
                    "CMTL {cmid} names body part set {} of {}",
                    cm.part_set, self.set_count
                ))
            })?;
        self.sets[set] = PartSetMaterial::Cmtl(cmid);
        for i in 0..self.part_count() {
            if self.part_sets[i] != set {
                continue;
            }
            let k = self.index_in_set[i];
            if cm.parts.get(k).is_some_and(|p| p.model.is_some()) {
                self.models[i] = Some(PartModel::Accessory { cmid, index: k });
            }
        }
        Ok(())
    }

    /// `BODY::SetPartSetMtrl`: one generic material for every part of `set` (models stay).
    pub fn set_part_set_mtrl(&mut self, set: usize, material: M) -> Result<()> {
        let slot = self
            .sets
            .get_mut(set)
            .ok_or_else(|| Error::invalid(format!("body part set {set} of {}", self.set_count)))?;
        *slot = PartSetMaterial::Mtrl(material);
        Ok(())
    }

    /// `BODY::_RemoveMaterial`: take the material off `set` (its parts then inherit).
    pub fn remove_material(&mut self, set: usize) -> Result<()> {
        let slot = self
            .sets
            .get_mut(set)
            .ok_or_else(|| Error::invalid(format!("body part set {set} of {}", self.set_count)))?;
        *slot = PartSetMaterial::None;
        Ok(())
    }

    /// Apply one set's entry: [`set_part_set_cmtl`](Self::set_part_set_cmtl),
    /// [`set_part_set_mtrl`](Self::set_part_set_mtrl) or
    /// [`remove_material`](Self::remove_material). For a `Cmtl` the CMTL's own set is
    /// used, as in the original (`set` is ignored).
    pub fn apply(&mut self, t: &ActorTemplate, set: usize, m: PartSetMaterial<M>) -> Result<()> {
        match m {
            PartSetMaterial::None => self.remove_material(set),
            PartSetMaterial::Cmtl(cmid) => self.set_part_set_cmtl(t, cmid),
            PartSetMaterial::Mtrl(m) => self.set_part_set_mtrl(set, m),
        }
    }

    /// `TMPL::FSetDefaultCost`: the first cmid of every set's `GGCM` list. All or nothing:
    /// if any set lacks a usable default, nothing is applied.
    pub fn set_default_costume(&mut self, t: &ActorTemplate) -> Result<()> {
        self.check(t)?;
        let default = |set: usize| t.costumes.get(set).and_then(|l| l.first().copied());
        for set in 0..self.set_count {
            let cmid = default(set)
                .ok_or_else(|| Error::not_found(format!("body part set {set}: no costume")))?;
            let cm = t.custom_materials.get(&cmid).ok_or_else(|| {
                Error::not_found(format!("body part set {set}: no CMTL with cmid {cmid}"))
            })?;
            if usize::try_from(cm.part_set).map_or(true, |s| s >= self.set_count) {
                return Err(Error::invalid(format!(
                    "CMTL {cmid} names body part set {} of {}",
                    cm.part_set, self.set_count
                )));
            }
        }
        for set in 0..self.set_count {
            if let Some(cmid) = default(set) {
                self.set_part_set_cmtl(t, cmid)?;
            }
        }
        Ok(())
    }

    /// Apply an outfit set by set (in set order), stopping at the first error.
    pub fn wear(&mut self, t: &ActorTemplate, outfit: &Outfit<M>) -> Result<()>
    where
        M: Clone,
    {
        for (set, m) in outfit.sets.iter().enumerate().take(self.set_count) {
            self.apply(t, set, m.clone())?;
        }
        Ok(())
    }

    /// `BODY::LocateOrient`: the root matrix (the actor's placement).
    pub fn locate(&mut self, root: Mat34) {
        self.root = root;
        self.dirty = true;
    }

    /// The root matrix.
    pub fn root(&self) -> &Mat34 {
        &self.root
    }

    /// What set `set` wears.
    pub fn part_set_material(&self, set: usize) -> Option<&PartSetMaterial<M>> {
        self.sets.get(set)
    }

    /// The model installed on part `part` (not inherited).
    pub fn part_model(&self, part: usize) -> Option<PartModel> {
        self.models.get(part).copied().flatten()
    }

    /// Part `part`'s matrix relative to its parent.
    pub fn local_matrix(&self, part: usize) -> Option<&Mat34> {
        self.local.get(part)
    }

    /// Recompute the world matrices if anything moved (done by [`parts`](Self::parts)).
    pub fn update(&mut self) {
        if !self.dirty {
            return;
        }
        for &i in &self.order {
            let parent = match usize::try_from(self.parents[i]) {
                Ok(p) => self.world[p],
                Err(_) => self.root,
            };
            self.world[i] = self.local[i].then(&parent);
        }
        self.dirty = false;
    }

    /// Part `part`'s world matrix (call [`update`](Self::update) first).
    pub fn world_matrix(&self, part: usize) -> Option<&Mat34> {
        self.world.get(part)
    }

    fn own_material<'a>(&'a self, t: &'a ActorTemplate, i: usize) -> PartMaterial<'a, M> {
        match &self.sets[self.part_sets[i]] {
            PartSetMaterial::None => PartMaterial::None,
            PartSetMaterial::Mtrl(m) => PartMaterial::Generic(m),
            &PartSetMaterial::Cmtl(cmid) => {
                let index = self.index_in_set[i];
                match t
                    .custom_materials
                    .get(&cmid)
                    .and_then(|cm| cm.parts.get(index))
                    .and_then(|p| p.material.as_ref())
                {
                    Some(material) => PartMaterial::Custom {
                        cmid,
                        index,
                        material,
                    },
                    None => PartMaterial::None,
                }
            }
        }
    }

    fn model_of(t: &ActorTemplate, m: PartModel) -> Option<&(ChunkId, Model)> {
        match m {
            PartModel::Template(chid) => t.models.get(&chid),
            PartModel::Accessory { cmid, index } => t
                .custom_materials
                .get(&cmid)?
                .parts
                .get(index)?
                .model
                .as_ref(),
        }
    }

    /// Part `i` as BRender draws it: model and material inherited from the nearest
    /// ancestor that has one. `None` if neither the part nor any ancestor has a model
    /// (BRender would draw its default cube there; 3DMM data never does that).
    /// [`update`](Self::update) must have run for `world` to be current.
    pub fn part<'a>(&'a self, t: &'a ActorTemplate, i: usize) -> Option<BodyPart<'a, M>> {
        let n = self.part_count();
        if i >= n {
            return None;
        }
        let mut cur = i;
        let mut model = None;
        let mut material = None;
        for _ in 0..=n {
            if model.is_none()
                && let Some(m) = self.models[cur]
            {
                model = Some((m, cur != i));
            }
            if material.is_none() {
                let m = self.own_material(t, cur);
                if !matches!(m, PartMaterial::None) {
                    material = Some((m, cur != i));
                }
            }
            if model.is_some() && material.is_some() {
                break;
            }
            match usize::try_from(self.parents[cur]) {
                Ok(p) => cur = p,
                Err(_) => break,
            }
        }
        let (model_ref, model_inherited) = model?;
        let (cid, m) = Self::model_of(t, model_ref)?;
        let (material, material_inherited) = material.unwrap_or((PartMaterial::None, false));
        Some(BodyPart {
            part: i,
            part_set: self.part_sets[i],
            model_ref,
            model_chunk: *cid,
            model: m,
            model_inherited,
            local: self.local[i],
            world: self.world[i],
            material,
            material_inherited,
        })
    }

    /// The parts in the order BRender draws them. `BODY::_FInit` adds each part to its
    /// parent (the root for top-level parts) in part order with `BrActorAdd`, which links
    /// it at the *head* of the parent's children (`BR_SIMPLEADDHEAD`, `fw/actsupt.c`), and
    /// `ZbActorRender` draws an actor's model before recursing into its children in list
    /// order: a pre-order walk with siblings in reverse part order. On depth ties (`z <=
    /// zbuffer`, later writes win) this order decides which part shows.
    pub fn draw_order(&self) -> &[usize] {
        &self.draw_order
    }

    /// Update and iterate over every drawn part, in BRender's drawing order
    /// ([`draw_order`](Self::draw_order)).
    pub fn parts_in_draw_order<'a>(
        &'a mut self,
        t: &'a ActorTemplate,
    ) -> Result<impl Iterator<Item = BodyPart<'a, M>> + 'a> {
        self.check(t)?;
        self.update();
        let this: &'a Self = self;
        Ok(this.draw_order.iter().filter_map(move |&i| this.part(t, i)))
    }

    /// Update and iterate over every drawn part, in part order.
    pub fn parts<'a>(
        &'a mut self,
        t: &'a ActorTemplate,
    ) -> Result<impl Iterator<Item = BodyPart<'a, M>> + 'a> {
        self.check(t)?;
        self.update();
        let this: &'a Self = self;
        Ok((0..this.part_count()).filter_map(move |i| this.part(t, i)))
    }
}

/// Pre-order over the part tree with each node's children in reverse index order (the
/// order `BrActorAdd` leaves them in). `parents` must be a valid tree (`check_tree`).
fn brender_order(parents: &[i16]) -> Vec<usize> {
    let n = parents.len();
    let mut children: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut roots = Vec::new();
    for (i, &p) in parents.iter().enumerate() {
        match usize::try_from(p) {
            Ok(p) if p < n => children[p].push(i),
            _ => roots.push(i),
        }
    }
    let mut out = Vec::with_capacity(n);
    // Stack of nodes to visit; pushing children in index order pops them in reverse.
    let mut stack: Vec<usize> = roots;
    while let Some(i) = stack.pop() {
        out.push(i);
        stack.extend(children[i].iter().copied());
    }
    out
}

/// `_PmodlFetch(cps.chidModl)` sign-extends the short to a CHID.
fn model_chid(m: i16) -> u32 {
    i32::from(m) as u32
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    #[test]
    fn brender_draw_order_is_preorder_with_siblings_reversed() {
        // 0 and 3 are top-level; 1, 2 are children of 0; 4 is a child of 2.
        let parents = [-1, 0, 0, -1, 2];
        // Root's children list (head first): 3, 0. Node 0's: 2, 1. Node 2's: 4.
        assert_eq!(super::brender_order(&parents), vec![3, 0, 2, 4, 1]);
        assert_eq!(super::brender_order(&[-1]), vec![0]);
        assert!(super::brender_order(&[]).is_empty());
    }

    use mm_core::{ChunkNumber, ChunkTag};

    use super::*;
    use crate::mtrl::{CostumePart, CustomMaterial, MaterialRecord};
    use crate::template::Action;
    use crate::tmpl::{Cel, CelPart};

    const BMDL: ChunkTag = ChunkTag::new(b"BMDL");

    fn mtrl(cno: u32) -> Material {
        Material {
            cno: ChunkNumber(cno),
            record: MaterialRecord::default(),
            texture: None,
            texture_transform: None,
        }
    }

    fn part(material: Option<u32>, model: Option<u32>) -> CostumePart {
        CostumePart {
            material: material.map(mtrl),
            model: model.map(|c| (ChunkId::new(BMDL, c), Model::default())),
        }
    }

    fn cel(parts: [(i16, i16); 3]) -> Cel {
        Cel {
            sound: 0,
            distance: 7,
            parts: parts
                .iter()
                .map(|&(model, matrix)| CelPart { model, matrix })
                .collect(),
        }
    }

    /// Part 0 (set 0) is the root, part 1 (set 0) and part 2 (set 1, an accessory slot)
    /// hang off it.
    fn template() -> ActorTemplate {
        let models = [0u32, 1]
            .iter()
            .map(|&c| (c, (ChunkId::new(BMDL, 0x100 + c), Model::default())))
            .collect();
        let mut custom_materials = BTreeMap::new();
        let cm = |cno: u32, part_set, parts| CustomMaterial {
            cno: ChunkNumber(cno),
            part_set,
            parts,
        };
        // Set 0: two parts; the second has no MTRL (inherits the root's).
        custom_materials.insert(
            10,
            cm(10, 0, vec![part(Some(0x10), None), part(None, None)]),
        );
        // Set 1: an accessory with a model, and one without.
        custom_materials.insert(11, cm(11, 1, vec![part(Some(0x11), Some(0x500))]));
        custom_materials.insert(12, cm(12, 1, vec![part(Some(0x12), None)]));
        let mut tr = Mat34::IDENTITY;
        tr.m[3] = [1.0, 0.0, 0.0];
        let mut tr2 = Mat34::IDENTITY;
        tr2.m[3] = [0.0, 2.0, 0.0];
        ActorTemplate {
            cno: ChunkNumber(1),
            name: "test".into(),
            header: Default::default(),
            parents: vec![-1, 0, 0],
            part_sets: vec![0, 0, 1],
            set_count: 2,
            costumes: vec![vec![10], vec![11, 12]],
            costumes_rebuilt: false,
            actions: vec![Action {
                id: 0,
                chunk: ChunkId::new(ChunkTag::new(b"ACTN"), 5u32),
                name: "walk".into(),
                flags: 0,
                cels: vec![
                    cel([(0, 0), (0, 1), (CHID_MODEL_NIL, 0)]),
                    cel([(1, 1), (1, 0), (1, 2)]),
                    cel([(0, 0), (CHID_MODEL_NIL, 1), (CHID_MODEL_NIL, 0)]),
                ],
                matrices: vec![Mat34::IDENTITY, tr, tr2],
                matrices_fixed: vec![],
                sounds: vec![],
            }],
            models,
            custom_materials,
        }
    }

    #[test]
    fn chid_nil_keeps_the_installed_model() {
        let t = template();
        let mut b: Body = Body::new(&t).unwrap();
        // Default costume: CMTL 11 installs the accessory on part 2.
        assert_eq!(
            b.part_model(2),
            Some(PartModel::Accessory { cmid: 11, index: 0 })
        );
        assert_eq!(b.set_action_cel(&t, 0, 0).unwrap(), 7);
        assert_eq!(
            b.part_model(2),
            Some(PartModel::Accessory { cmid: 11, index: 0 })
        );
        // Cel 1 installs template model 1 on every part...
        b.set_action_cel(&t, 0, 1).unwrap();
        assert_eq!(b.part_model(2), Some(PartModel::Template(1)));
        // ...and cel 2's chidNil parts keep it (FSetActnCel skips SetPartModel), where a
        // fresh body (pose_with) would show the accessory again.
        b.set_action_cel(&t, 0, 2).unwrap();
        assert_eq!(b.part_model(1), Some(PartModel::Template(1)));
        assert_eq!(b.part_model(2), Some(PartModel::Template(1)));
        let fresh = t
            .pose_with(0, 2, &t.default_costume(), &Mat34::IDENTITY)
            .unwrap();
        let fresh2 = fresh.iter().find(|p| p.part == 2).unwrap();
        assert_eq!(fresh2.model_chunk.number.0, 0x500);
        let parts: Vec<_> = b.parts(&t).unwrap().collect();
        assert_eq!(parts[2].model_chunk.number.0, 0x101);
        // A CMTL without a model for the part leaves the model alone.
        b.set_part_set_cmtl(&t, 12).unwrap();
        assert_eq!(b.part_model(2), Some(PartModel::Template(1)));
    }

    #[test]
    fn errors_leave_the_body_unchanged() {
        let mut t = template();
        t.actions[0].cels[1].parts[2].model = 9; // no BMDL 9
        let mut b: Body = Body::new(&t).unwrap();
        b.set_action_cel(&t, 0, 0).unwrap();
        let before = b.clone();
        assert!(b.set_action_cel(&t, 0, 1).is_err());
        assert_eq!(b.models, before.models);
        assert_eq!(b.local, before.local);
        assert!(b.set_action_cel(&t, 3, 0).is_err());
        assert!(b.set_part_set_cmtl(&t, 99).is_err());
        assert!(b.set_part_set_mtrl(5, Tag::default()).is_err());
        let other = ActorTemplate {
            parents: vec![-1],
            part_sets: vec![0],
            set_count: 1,
            ..template()
        };
        assert!(b.set_action_cel(&other, 0, 0).is_err());
    }

    #[test]
    fn materials_cmtl_mtrl_and_inheritance() {
        let t = template();
        let mut b: Body<&'static str> = Body::new(&t).unwrap();
        b.set_action_cel(&t, 0, 0).unwrap();
        let parts: Vec<_> = b.parts(&t).unwrap().collect();
        assert_eq!(parts.len(), 3);
        // Part 0: CMTL 10 slot 0. Part 1: slot 1 has no MTRL, inherits part 0's.
        assert_eq!(parts[0].material.custom().unwrap().cno.0, 0x10);
        assert!(!parts[0].material_inherited);
        assert_eq!(parts[1].material.custom().unwrap().cno.0, 0x10);
        assert!(parts[1].material_inherited);
        assert_eq!(parts[2].material.custom().unwrap().cno.0, 0x11);
        // A generic MTRL on set 1 replaces the CMTL's material but keeps the accessory.
        b.set_part_set_mtrl(1, "red").unwrap();
        let p2 = b.part(&t, 2).unwrap();
        assert!(matches!(p2.material, PartMaterial::Generic(&"red")));
        assert_eq!(p2.model_chunk.number.0, 0x500);
        // Removing set 0's material: part 0 has nothing, so BRender's default.
        b.remove_material(0).unwrap();
        assert!(matches!(
            b.part(&t, 1).unwrap().material,
            PartMaterial::None
        ));
        // Outfits apply per set.
        let o = Outfit {
            sets: vec![PartSetMaterial::Mtrl("blue"), PartSetMaterial::Cmtl(12)],
        };
        b.wear(&t, &o).unwrap();
        assert!(matches!(
            b.part(&t, 1).unwrap().material,
            PartMaterial::Generic(&"blue")
        ));
        assert_eq!(
            b.part(&t, 2).unwrap().material.custom().unwrap().cno.0,
            0x12
        );
        let legacy: Outfit<&str> = Outfit::from(&t.default_costume());
        assert_eq!(
            legacy.sets,
            vec![PartSetMaterial::Cmtl(10), PartSetMaterial::Cmtl(11)]
        );
    }

    #[test]
    fn world_matrices_and_model_inheritance() {
        let t = template();
        let mut b: Body = Body::bare(&t).unwrap();
        // Nothing installed: nothing drawn.
        assert_eq!(b.parts(&t).unwrap().count(), 0);
        b.set_action_cel(&t, 0, 0).unwrap();
        let mut root = Mat34::IDENTITY;
        root.m[3] = [0.0, 0.0, 5.0];
        b.locate(root);
        let parts: Vec<_> = b.parts(&t).unwrap().collect();
        // Part 1: matrix 1 (x + 1) under the root (z + 5).
        assert_eq!(parts[1].world.m[3], [1.0, 0.0, 5.0]);
        // Part 2 is chidNil with no model installed by the bare body: it draws its
        // parent's model, as BRender does for a model actor without a model.
        assert!(parts[2].model_inherited);
        assert_eq!(parts[2].model_chunk.number.0, 0x100);
    }
}
