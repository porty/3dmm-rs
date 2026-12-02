//! [`NewTemplate`]: an actor or prop template built from scratch and written as a `TMPL`
//! subtree into a [`ChunkyDoc`], laid out like the shipped templates (see
//! `docs/formats/models.md`, "The template tree"):
//!
//! ```text
//! TMPL (named)  GLPI, GLBS, GGCM (chid 0)
//!  +-- BMDL* (chid = chidModl)       models the cels use
//!  +-- CMTL* (chid = cmid)           costume pieces: MTRL* (chid k, + TMAP, TXXF),
//!  |                                 accessory BMDL* (chid k)
//!  +-- ACTN* (chid = anid, named)    GGCL, GLXF (chid 0)
//! ```
//!
//! Materials and textures used by several costume pieces are written once and shared
//! (chunky files are DAGs, and the original's `CRF` caches chunks by id, so sharing is
//! invisible to it). Chunk numbers are the lowest free ones of each tag in the document
//! (`CFL::_GetUniqueCno`), except the `TMPL`'s, which the caller chooses (it is what tags
//! name).

use mm_chunky::{ChunkData, ChunkId, ChunkyDoc, codec};
use mm_core::{ChunkNumber, Error, Result};
use mm_math::{FixedMat23, FixedMat34};

use crate::bmdl::Model;
use crate::mtrl::MaterialRecord;
use crate::template::check_tree;
use crate::tmpl::{Cel, TemplateHeader};
use crate::util::{ACTN, BMDL, CMTL, GGCL, GGCM, GLBS, GLPI, GLXF, MTRL, TMAP, TMPL, TXXF};
use crate::write;

/// A material of a [`NewTemplate`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewMaterial {
    /// The `MTRLF`.
    pub record: MaterialRecord,
    /// Index into [`NewTemplate::textures`] (the `TMAP` child), if textured.
    pub texture: Option<usize>,
    /// The `TXXF` texture transform child, if any.
    pub transform: Option<FixedMat23>,
}

/// One body part slot of a [`NewCostume`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct NewCostumePart {
    /// Index into [`NewTemplate::materials`].
    pub material: Option<usize>,
    /// Index into [`NewTemplate::accessories`]: the part's model while this costume is
    /// worn (an accessory; the cels then name `chidNil` for the part).
    pub accessory: Option<usize>,
}

/// A costume piece (`CMTL`) for one body part set: slot k is the k-th part of the set,
/// in body part order.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NewCostume {
    /// `CMTLF.ibset`.
    pub part_set: i32,
    /// The slots (`MTRL`/`BMDL` children with chid k).
    pub parts: Vec<NewCostumePart>,
}

/// An action (`ACTN`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NewAction {
    /// The action's name (the `ACTN` chunk name).
    pub name: String,
    /// `grfactn`.
    pub flags: u32,
    /// The cels: one `CPS` per body part each.
    pub cels: Vec<Cel>,
    /// `GLXF`.
    pub matrices: Vec<FixedMat34>,
}

/// A whole template to write. Indices are chids: model `i` is `BMDL` chid `i`, costume
/// `i` is cmid `i`, action `i` is anid `i`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct NewTemplate {
    /// The `TMPL` chunk name (what the browsers and the roll call show).
    pub name: String,
    /// `TMPLF`.
    pub header: TemplateHeader,
    /// `GLPI`.
    pub parents: Vec<i16>,
    /// `GLBS`.
    pub part_sets: Vec<i16>,
    /// `BMDL` children of the `TMPL`, by chid.
    pub models: Vec<Model>,
    /// Accessory models (written under the `CMTL`s that use them).
    pub accessories: Vec<Model>,
    /// `TMAP` chunks (already encoded, e.g. [`mm_image::Tmap::to_bytes`]).
    pub textures: Vec<Vec<u8>>,
    /// Materials.
    pub materials: Vec<NewMaterial>,
    /// Costume pieces, by cmid.
    pub costumes: Vec<NewCostume>,
    /// `GGCM`: the cmids of every body part set, the default first.
    pub costume_lists: Vec<Vec<u32>>,
    /// Actions, by anid.
    pub actions: Vec<NewAction>,
}

/// What [`NewTemplate::write`] stores.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct WriteOptions {
    /// Compress chunks with KCD2 when that makes them smaller (as `tmpls.3cn` is packed;
    /// both 3D Movie Maker and our reader decompress transparently).
    pub compress: bool,
}

impl NewTemplate {
    /// Check the template the way `TMPL::_FInit`, `ACTN::_FInit` and `BODY` would use it:
    /// a valid part tree, a set for every part, every cel with a `CPS` per part naming
    /// existing models and matrices, costume lists naming existing costumes of their set,
    /// and indices in range.
    pub fn validate(&self) -> Result<()> {
        let n = self.parents.len();
        let bad = |m: String| Err(Error::invalid(format!("{}: {m}", self.name)));
        if n == 0 {
            return bad("no body parts".into());
        }
        if self.part_sets.len() != n {
            return bad(format!("{n} parts but {} part sets", self.part_sets.len()));
        }
        check_tree(&self.parents).map_err(|e| Error::invalid(format!("{}: {e}", self.name)))?;
        if self.part_sets.iter().any(|&s| s < 0) {
            return bad("negative body part set".into());
        }
        let set_count = self
            .part_sets
            .iter()
            .map(|&s| s as usize + 1)
            .max()
            .unwrap_or(0);
        if self.costume_lists.len() != set_count {
            return bad(format!(
                "{set_count} body part sets but {} costume lists",
                self.costume_lists.len()
            ));
        }
        for (s, l) in self.costume_lists.iter().enumerate() {
            for &c in l {
                match self.costumes.get(c as usize) {
                    Some(cm) if cm.part_set as usize == s => {}
                    Some(_) => {
                        return bad(format!("costume {c} listed for set {s} is for another"));
                    }
                    None => return bad(format!("set {s} lists missing costume {c}")),
                }
            }
        }
        for s in 0..set_count {
            if !self.part_sets.iter().any(|&p| p as usize == s) {
                return bad(format!("body part set {s} has no parts"));
            }
        }
        for (i, c) in self.costumes.iter().enumerate() {
            // `BODY::SetPartSetCmtl` takes slot k for the k-th part of the set and
            // `CMTL::Pbmtl` reads its MTRL unchecked: every slot needs one.
            let members = self
                .part_sets
                .iter()
                .filter(|&&p| i64::from(p) == i64::from(c.part_set))
                .count();
            if c.parts.len() != members {
                return bad(format!(
                    "costume {i} has {} slots for the {members} parts of set {}",
                    c.parts.len(),
                    c.part_set
                ));
            }
            if let Some(k) = c.parts.iter().position(|p| p.material.is_none()) {
                return bad(format!("costume {i}: slot {k} has no material"));
            }
            for p in &c.parts {
                if p.material.is_some_and(|m| m >= self.materials.len())
                    || p.accessory.is_some_and(|m| m >= self.accessories.len())
                {
                    return bad(format!("costume {i} names a missing material or model"));
                }
            }
        }
        for m in &self.materials {
            if m.texture.is_some_and(|t| t >= self.textures.len()) {
                return bad("material names a missing texture".into());
            }
        }
        if self.actions.is_empty() {
            return bad("no actions".into());
        }
        for a in &self.actions {
            if a.cels.is_empty() {
                return bad(format!("action {:?} has no cels", a.name));
            }
            for c in &a.cels {
                if c.parts.len() != n {
                    return bad(format!(
                        "action {:?}: a cel with {} parts",
                        a.name,
                        c.parts.len()
                    ));
                }
                for p in &c.parts {
                    let model_ok = p.model == crate::tmpl::CHID_MODEL_NIL
                        || (p.model >= 0 && (p.model as usize) < self.models.len());
                    let matrix_ok = p.matrix >= 0 && (p.matrix as usize) < a.matrices.len();
                    if !model_ok || !matrix_ok {
                        return bad(format!(
                            "action {:?}: a cel names a missing model or matrix",
                            a.name
                        ));
                    }
                }
            }
        }
        if self.models.len() > i16::MAX as usize {
            return bad(format!("{} models", self.models.len()));
        }
        Ok(())
    }

    /// Write the template into `doc` as `TMPL` number `cno` (a loner), replacing nothing:
    /// `cno` must be free. Returns the `TMPL`'s id.
    pub fn write(
        &self,
        doc: &mut ChunkyDoc,
        cno: ChunkNumber,
        opts: WriteOptions,
    ) -> Result<ChunkId> {
        self.validate()?;
        let tmpl = ChunkId::new(TMPL, cno);
        if doc.contains(tmpl) {
            return Err(Error::invalid(format!("{tmpl} already exists")));
        }
        let data = |bytes: Vec<u8>| {
            if opts.compress {
                ChunkData::Compress(bytes, codec::Format::Kcd2)
            } else {
                ChunkData::Raw(bytes)
            }
        };
        doc.insert(tmpl, ChunkData::Raw(write::template_header(&self.header)))?;
        doc.set_name(tmpl, &self.name)?;
        doc.set_loner(tmpl, true)?;

        let glpi = doc.add(GLPI, data(write::i16_list(&self.parents)?))?;
        doc.adopt_child(tmpl, glpi, 0)?;
        let glbs = doc.add(GLBS, data(write::i16_list(&self.part_sets)?))?;
        doc.adopt_child(tmpl, glbs, 0)?;
        let ggcm = doc.add(GGCM, data(write::costume_lists(&self.costume_lists)?))?;
        doc.adopt_child(tmpl, ggcm, 0)?;

        for (chid, m) in self.models.iter().enumerate() {
            let id = doc.add(BMDL, data(write::model(m)?))?;
            doc.adopt_child(tmpl, id, chid as u32)?;
        }

        let mut textures = Vec::with_capacity(self.textures.len());
        for t in &self.textures {
            textures.push(doc.add(TMAP, data(t.clone()))?);
        }
        let mut materials = Vec::with_capacity(self.materials.len());
        for m in &self.materials {
            let id = doc.add(MTRL, ChunkData::Raw(write::material(&m.record)))?;
            if let Some(t) = m.texture {
                doc.adopt_child(id, textures[t], 0)?;
                if let Some(x) = &m.transform {
                    let x = doc.add(TXXF, ChunkData::Raw(write::texture_transform(x)))?;
                    doc.adopt_child(id, x, 0)?;
                }
            }
            materials.push(id);
        }
        let mut accessories = vec![None; self.accessories.len()];
        for (cmid, c) in self.costumes.iter().enumerate() {
            let id = doc.add(CMTL, ChunkData::Raw(write::custom_material(c.part_set)))?;
            doc.adopt_child(tmpl, id, cmid as u32)?;
            for (k, p) in c.parts.iter().enumerate() {
                if let Some(m) = p.material {
                    doc.adopt_child(id, materials[m], k as u32)?;
                }
                if let Some(a) = p.accessory {
                    let bm = match accessories[a] {
                        Some(bm) => bm,
                        None => {
                            let bm = doc.add(BMDL, data(write::model(&self.accessories[a])?))?;
                            accessories[a] = Some(bm);
                            bm
                        }
                    };
                    doc.adopt_child(id, bm, k as u32)?;
                }
            }
        }
        // Materials and textures nobody wears are dropped (a chunk needs a parent).
        for id in &materials {
            if doc.parent_count(*id) == 0 {
                doc.delete(*id)?;
            }
        }
        for id in textures {
            if doc.contains(id) && doc.parent_count(id) == 0 {
                doc.delete(id)?;
            }
        }

        for (anid, a) in self.actions.iter().enumerate() {
            let id = doc.add(ACTN, ChunkData::Raw(write::action_header(a.flags)))?;
            doc.set_name(id, &a.name)?;
            doc.adopt_child(tmpl, id, anid as u32)?;
            let ggcl = doc.add(GGCL, data(write::cels(&a.cels)?))?;
            doc.adopt_child(id, ggcl, 0)?;
            let glxf = doc.add(GLXF, data(write::matrices(&a.matrices)?))?;
            doc.adopt_child(id, glxf, 0)?;
        }
        Ok(tmpl)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tmpl::CelPart;

    /// Two parts in set 0, one costume.
    fn template() -> NewTemplate {
        let part = NewCostumePart {
            material: Some(0),
            accessory: None,
        };
        NewTemplate {
            name: "t".into(),
            parents: vec![-1, 0],
            part_sets: vec![0, 0],
            models: vec![Model::prepared(&[], &[]).unwrap()],
            materials: vec![NewMaterial {
                record: MaterialRecord::default(),
                texture: None,
                transform: None,
            }],
            costumes: vec![NewCostume {
                part_set: 0,
                parts: vec![part, part],
            }],
            costume_lists: vec![vec![0]],
            actions: vec![NewAction {
                name: "a".into(),
                flags: 0,
                cels: vec![Cel {
                    sound: 0,
                    distance: 0,
                    parts: vec![
                        CelPart {
                            model: 0,
                            matrix: 0
                        };
                        2
                    ],
                }],
                matrices: vec![FixedMat34::IDENTITY],
            }],
            ..NewTemplate::default()
        }
    }

    #[test]
    fn every_costume_slot_needs_a_material() {
        template().validate().unwrap();
        // A slot without an MTRL: retail's CMTL::Pbmtl dereferences it.
        let mut t = template();
        t.costumes[0].parts[1].material = None;
        assert!(
            t.validate()
                .unwrap_err()
                .to_string()
                .contains("slot 1 has no material")
        );
        // Fewer slots than parts in the set.
        let mut t = template();
        t.costumes[0].parts.pop();
        assert!(
            t.validate()
                .unwrap_err()
                .to_string()
                .contains("1 slots for the 2 parts")
        );
        // A set without parts.
        let mut t = template();
        t.part_sets = vec![0, 2];
        t.costume_lists = vec![vec![0], vec![], vec![]];
        assert!(t.validate().is_err());
    }
}
