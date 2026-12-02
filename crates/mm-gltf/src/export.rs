//! A whole template as glTF 2.0: the body part hierarchy, every action as an animation,
//! every costume as a material variant. What [`crate::import`] reads back.
//!
//! * The scene has one root node, named after the template, rotated by the rest
//!   orientation (`TMPLF` angles, `ACTR::_MatrixRotUpdate`), so the actor faces glTF's
//!   front (+Z) the way 3D Movie Maker turns it to the camera.
//! * Each body part is a node (child of its `GLPI` parent) holding its model as a mesh in
//!   the part's own space; the node's transform is the part's matrix in action 0, cel 0.
//!   A `GLXF` matrix that scales after rotating (squash, stretch) cannot be a glTF TRS:
//!   such a part gets a "frame" node above it carrying the scale (a singular value
//!   decomposition, exact).
//! * A part that changes model between cels gets one child node per model, shown (at
//!   scale 1) or hidden (at scale 0) per cel. Accessory parts (`chidNil` in the cels; the model
//!   comes from the costume) get one child per costume choice that has a model.
//! * Each action is an animation sampled at one key per cel, 6 a second (3D Movie Maker
//!   plays a cel per frame at 6 frames a second), `STEP` interpolation. Walking actions
//!   stay in place, as in the template: the distance per cel (`CEL.dwr`) is in the
//!   animation's extras.
//! * Every costume choice beyond the default is a `KHR_materials_variants` variant named
//!   `set S costume C` (the default costume, with body part set S wearing its C-th
//!   choice). Textures are PNGs of the `TMAP` in the studio palette (texel 0 transparent,
//!   `alphaMode: MASK`), `TXXF` as `KHR_texture_transform`. Solid materials get the ramp
//!   shade [`crate::quant::ramp_shade`] as their colour.
//! * Lengths are in metres, 10 3DMM units to the metre ([`crate::UNITS_PER_METRE`]): a
//!   retail actor is about 1.7 m tall.
//!
//! The exact 3DMM values (rest angles, flags, palette ramps, `dwr`, body part sets, part
//! and model numbers) are in `extras` (`3dmm_*`, [`crate::keys`]), which Blender keeps as
//! custom properties, so a template exported, edited and imported again keeps them.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use mm_chunky::{ChunkId, ChunkyFile};
use mm_core::{Error, Result};
use mm_image::Palette;
use mm_model::tmpl::CHID_MODEL_NIL;
use mm_model::{ActorTemplate, Material, Model};
use serde_json::{Value, json};

use crate::glb::{ARRAY_BUFFER, GlbBuilder};
use crate::keys;
use crate::quant::{ramp_shade, srgb_to_linear};
use crate::xf::{Trs, Xf};

/// Seconds per cel.
const CEL_SECONDS: f64 = 1.0 / crate::CELS_PER_SECOND;

/// Per part, per set choice: the outfit's slot of a part (`SetPartSetCmtl`).
struct Slots<'a> {
    material: Vec<Option<&'a Material>>,
    accessory: Vec<Option<&'a (ChunkId, Model)>>,
}

fn slots<'a>(t: &'a ActorTemplate, cmids: &[Option<u32>]) -> Slots<'a> {
    let n = t.part_count();
    let mut s = Slots {
        material: vec![None; n],
        accessory: vec![None; n],
    };
    for cmid in cmids.iter().flatten() {
        let Some(cm) = t.custom_materials.get(cmid) else {
            continue;
        };
        let mut k = 0usize;
        for i in 0..n {
            if i64::from(t.part_sets[i]) == i64::from(cm.part_set) {
                if let Some(p) = cm.parts.get(k) {
                    s.material[i] = p.material.as_ref();
                    s.accessory[i] = p.model.as_ref();
                }
                k += 1;
            }
        }
    }
    s
}

/// The material BRender draws part `i` with: its own, else its parent's.
fn effective<'a>(t: &ActorTemplate, s: &Slots<'a>, mut i: usize) -> Option<&'a Material> {
    for _ in 0..=t.part_count() {
        if let Some(m) = s.material[i] {
            return Some(m);
        }
        let p = *t.parents.get(i)?;
        if p < 0 {
            return None;
        }
        i = p as usize;
    }
    None
}

/// A glTF mesh's identity: the model chunk, its material per variant set, the default.
type MeshKey = (ChunkId, Vec<(usize, Vec<usize>)>, usize);

struct Out<'a> {
    t: &'a ActorTemplate,
    file: &'a ChunkyFile,
    palette: Palette,
    g: GlbBuilder,
    nodes: Vec<Value>,
    meshes: Vec<Value>,
    materials: Vec<Value>,
    material_index: HashMap<Option<u32>, usize>,
    images: Vec<Value>,
    textures: Vec<Value>,
    texture_index: HashMap<ChunkId, usize>,
    /// glTF mesh per (model chunk, material set key).
    mesh_index: HashMap<MeshKey, usize>,
}

impl Out<'_> {
    fn material(&mut self, m: Option<&Material>) -> Result<usize> {
        let key = m.map(|m| m.cno.0);
        if let Some(&i) = self.material_index.get(&key) {
            return Ok(i);
        }
        let v = match m {
            None => json!({
                "name": "brender_default",
                "pbrMetallicRoughness": {"baseColorFactor": [1.0, 1.0, 1.0, 1.0], "metallicFactor": 0.0, "roughnessFactor": 1.0},
                "extras": {keys::DEFAULT_MATERIAL: true},
            }),
            Some(m) => {
                let r = &m.record;
                let rec = json!([
                    r.color,
                    r.ka,
                    r.kd,
                    r.ks,
                    r.index_base,
                    r.index_range,
                    r.power
                ]);
                let mut pbr = json!({"metallicFactor": 0.0, "roughnessFactor": 1.0});
                let mut mat = json!({"name": format!("mtrl_{:x}", m.cno.0)});
                if let Some(tid) = m.texture {
                    let ti = self.texture(tid)?;
                    let mut info = json!({"index": ti});
                    if let Some(x) = &m.texture_transform {
                        let f = x.m.m.map(|r| r.map(|v| v.to_f64()));
                        info["extensions"] = json!({"KHR_texture_transform": {
                            "offset": [f[2][0], f[2][1]],
                            "scale": [f[0][0], f[1][1]],
                        }});
                        if f[0][1] != 0.0 || f[1][0] != 0.0 {
                            // TXXF never rotates in the shipped data; keep the exact matrix too.
                            mat["extras"] = json!({keys::TXXF: f});
                        }
                    }
                    pbr["baseColorTexture"] = info;
                    if self.has_holes(tid) {
                        mat["alphaMode"] = json!("MASK");
                    }
                } else {
                    let c = self.palette.get(ramp_shade(r.index_base, r.index_range));
                    let l = c.map(srgb_to_linear);
                    pbr["baseColorFactor"] = json!([l[0], l[1], l[2], 1.0]);
                }
                mat["pbrMetallicRoughness"] = pbr;
                if mat.get("extras").is_none() {
                    mat["extras"] = json!({});
                }
                mat["extras"][keys::MTRL] = rec;
                mat
            }
        };
        self.materials.push(v);
        self.material_index.insert(key, self.materials.len() - 1);
        Ok(self.materials.len() - 1)
    }

    fn tmap(&self, id: ChunkId) -> Result<mm_image::IndexedImage> {
        mm_image::Tmap::parse(&self.file.data_of(id.tag, id.number)?)?.to_image()
    }

    fn has_holes(&self, id: ChunkId) -> bool {
        self.tmap(id).is_ok_and(|i| i.pixels.contains(&0))
    }

    fn texture(&mut self, id: ChunkId) -> Result<usize> {
        if let Some(&i) = self.texture_index.get(&id) {
            return Ok(i);
        }
        let img = self.tmap(id)?;
        let mut rgba = mm_image::RgbaImage {
            width: img.width,
            height: img.height,
            rgba: Vec::with_capacity(img.pixels.len() * 4),
        };
        for &p in &img.pixels {
            let [r, g, b] = self.palette.get(p);
            rgba.rgba
                .extend_from_slice(&[r, g, b, if p == 0 { 0 } else { 255 }]);
        }
        let png = mm_image::png::rgba_to_vec(&rgba)?;
        let view = self.g.view(&png, None);
        self.images.push(json!({"bufferView": view, "mimeType": "image/png", "name": format!("tmap_{:x}", id.number.0)}));
        self.textures
            .push(json!({"source": self.images.len() - 1, "sampler": 0}));
        self.texture_index.insert(id, self.textures.len() - 1);
        Ok(self.textures.len() - 1)
    }

    /// A mesh of `model` drawn with `material`, switching to other materials in variants.
    fn mesh(
        &mut self,
        name: &str,
        id: ChunkId,
        model: &Model,
        material: usize,
        mappings: Vec<(usize, Vec<usize>)>,
    ) -> Option<usize> {
        let key = (id, mappings.clone(), material);
        if let Some(&i) = self.mesh_index.get(&key) {
            return Some(i);
        }
        let mesh = model.prepare();
        if mesh.faces.is_empty() {
            return None;
        }
        let scale = 1.0 / crate::UNITS_PER_METRE as f32;
        let pos: Vec<[f32; 3]> = mesh
            .vertices
            .iter()
            .map(|v| v.position.to_array().map(|x| x * scale))
            .collect();
        let nrm: Vec<[f32; 3]> = mesh.vertices.iter().map(|v| v.normal.to_array()).collect();
        let uv: Vec<[f32; 2]> = mesh.vertices.iter().map(|v| v.uv).collect();
        let idx: Vec<u32> = mesh.faces.iter().flat_map(|f| f.vertices).collect();
        let pa = self.g.floats(&pos, Some(ARRAY_BUFFER), true);
        let na = self.g.floats(&nrm, Some(ARRAY_BUFFER), false);
        let ua = self.g.floats(&uv, Some(ARRAY_BUFFER), false);
        let ia = self.g.indices(&idx);
        let mut prim = json!({
            "attributes": {"POSITION": pa, "NORMAL": na, "TEXCOORD_0": ua},
            "indices": ia,
            "material": material,
            "mode": 4,
        });
        if !mappings.is_empty() {
            let m: Vec<Value> = mappings
                .iter()
                .map(|(mat, vs)| json!({"material": mat, "variants": vs}))
                .collect();
            prim["extensions"] = json!({"KHR_materials_variants": {"mappings": m}});
        }
        self.meshes
            .push(json!({"name": name, "primitives": [prim]}));
        self.mesh_index.insert(key, self.meshes.len() - 1);
        Some(self.meshes.len() - 1)
    }
}

fn trs_json(t: &Trs) -> Value {
    json!({"translation": t.t, "rotation": t.r, "scale": t.s})
}

fn put_trs(node: &mut Value, t: &Trs) {
    let v = trs_json(t);
    for k in ["translation", "rotation", "scale"] {
        node[k] = v[k].clone();
    }
}

/// A part matrix as glTF: translation in metres.
fn part_xf(m: &mm_math::FixedMat34) -> Xf {
    Xf::from_fixed(m).scale_translation(1.0 / crate::UNITS_PER_METRE)
}

/// Export template `t` (loaded from `file`, where its textures are) as a `.glb`.
pub fn export_template(t: &ActorTemplate, file: &ChunkyFile) -> Result<Vec<u8>> {
    let n = t.part_count();
    let mut o = Out {
        t,
        file,
        palette: Palette::studio(),
        g: GlbBuilder::default(),
        nodes: Vec::new(),
        meshes: Vec::new(),
        materials: Vec::new(),
        material_index: HashMap::new(),
        images: Vec::new(),
        textures: Vec::new(),
        texture_index: HashMap::new(),
        mesh_index: HashMap::new(),
    };
    let _ = o.t;

    // Variants: (set, choice) for every choice beyond the default.
    let default = t.default_costume();
    let mut variants: Vec<(usize, usize)> = Vec::new();
    for s in 0..t.set_count {
        for c in 1..t.costume_count(s) {
            variants.push((s, c));
        }
    }
    let outfit = |s: usize, c: usize| -> Vec<Option<u32>> {
        let mut cm = default.cmids.clone();
        cm[s] = t.costumes[s].get(c).copied();
        cm
    };
    let default_slots = slots(t, &default.cmids);
    let variant_slots: Vec<Slots> = variants
        .iter()
        .map(|&(s, c)| slots(t, &outfit(s, c)))
        .collect();

    // Models each part uses, and whether it is an accessory part.
    let mut used: Vec<BTreeSet<i16>> = vec![BTreeSet::new(); n];
    for a in &t.actions {
        for c in &a.cels {
            for (i, p) in c.parts.iter().take(n).enumerate() {
                used[i].insert(p.model);
            }
        }
    }
    // Whether a part needs a frame node (some matrix is not a TRS).
    let mut split = vec![false; n];
    for a in &t.actions {
        for c in &a.cels {
            for (i, p) in c.parts.iter().take(n).enumerate() {
                if let Some(m) = a.matrices_fixed.get(p.matrix as usize)
                    && part_xf(m).to_trs().is_none()
                {
                    split[i] = true;
                }
            }
        }
    }

    // Root.
    let rest = t.header.rest_matrix();
    let rest_trs = Xf::from_mat34(&rest)
        .to_trs()
        .ok_or_else(|| Error::invalid("rest orientation is not a rotation"))?;
    let kind = if t.is_prop() { "prop" } else { "actor" };
    o.nodes.push(json!({
        "name": t.name,
        "extras": {
            keys::NAME: t.name,
            keys::KIND: kind,
            keys::REST: t.header.rest,
            keys::TEMPLATE_FLAGS: t.header.flags,
        },
    }));
    put_trs(&mut o.nodes[0], &rest_trs);

    // Part nodes: (frame node, part node).
    let first = |i: usize| -> Option<Xf> {
        let a = t.actions.first()?;
        let c = a.cels.first()?;
        let m = a.matrices_fixed.get(c.parts.get(i)?.matrix as usize)?;
        Some(part_xf(m))
    };
    let mut part_node = vec![0usize; n];
    let mut frame_node: Vec<Option<usize>> = vec![None; n];
    let mut variant_nodes: Vec<Vec<(i16, usize)>> = vec![Vec::new(); n];
    for i in 0..n {
        let x = first(i).unwrap_or(Xf::IDENTITY);
        let base = format!("{} part {i}", t.name);
        let extras = json!({keys::PART: i, keys::SET: t.part_sets[i]});
        if split[i] {
            let (inner, outer) = x
                .split_shear()
                .ok_or_else(|| Error::invalid(format!("part {i}: singular matrix")))?;
            let mut f = json!({"name": format!("{base} frame")});
            put_trs(&mut f, &outer);
            o.nodes.push(f);
            frame_node[i] = Some(o.nodes.len() - 1);
            let mut p = json!({"name": base, "extras": extras});
            put_trs(&mut p, &inner);
            o.nodes.push(p);
        } else {
            let mut p = json!({"name": base, "extras": extras});
            put_trs(
                &mut p,
                &x.to_trs().unwrap_or(Trs {
                    t: [0.0; 3],
                    r: [0.0, 0.0, 0.0, 1.0],
                    s: [1.0; 3],
                }),
            );
            o.nodes.push(p);
        }
        part_node[i] = o.nodes.len() - 1;

        // Materials of the part: default and per variant.
        let def = effective(t, &default_slots, i);
        let def_mat = o.material(def)?;
        let mut by_mat: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for (vi, vs) in variant_slots.iter().enumerate() {
            let m = effective(t, vs, i);
            if m.map(|m| m.cno) != def.map(|m| m.cno) {
                let mi = o.material(m)?;
                by_mat.entry(mi).or_default().push(vi);
            }
        }
        let mappings: Vec<(usize, Vec<usize>)> = by_mat.into_iter().collect();

        let models: Vec<i16> = used[i]
            .iter()
            .copied()
            .filter(|&m| m != CHID_MODEL_NIL)
            .collect();
        if models.len() == 1 && !used[i].contains(&CHID_MODEL_NIL) {
            if let Some((id, m)) = t.models.get(&(models[0] as u32))
                && let Some(mi) = o.mesh(&base, *id, m, def_mat, mappings.clone())
            {
                o.nodes[part_node[i]]["mesh"] = json!(mi);
            }
        } else {
            for &chid in &models {
                let mut v =
                    json!({"name": format!("{base} model {chid}"), "extras": {keys::MODEL: chid}});
                if let Some((id, m)) = t.models.get(&(chid as u32))
                    && let Some(mi) = o.mesh(
                        &format!("{base} model {chid}"),
                        *id,
                        m,
                        def_mat,
                        mappings.clone(),
                    )
                {
                    v["mesh"] = json!(mi);
                }
                o.nodes.push(v);
                variant_nodes[i].push((chid, o.nodes.len() - 1));
            }
        }
        if used[i].contains(&CHID_MODEL_NIL) {
            // Accessories: one child per choice of the part's set that gives it a model.
            let s = t.part_sets[i] as usize;
            for c in 0..t.costume_count(s) {
                let sl = slots(t, &outfit(s, c));
                let Some((id, m)) = sl.accessory[i] else {
                    continue;
                };
                let mat = o.material(effective(t, &sl, i))?;
                let name = format!("{base} costume {c}");
                let mut v = json!({"name": name, "extras": {keys::COSTUME: c}});
                if c != 0 {
                    v["scale"] = json!([0.0, 0.0, 0.0]);
                }
                if let Some(mi) = o.mesh(&name, *id, m, mat, Vec::new()) {
                    v["mesh"] = json!(mi);
                }
                o.nodes.push(v);
                let vn = o.nodes.len() - 1;
                push_child(&mut o.nodes[part_node[i]], vn);
            }
        }
        for &(_, vn) in &variant_nodes[i] {
            push_child(&mut o.nodes[part_node[i]], vn);
        }
        // A part whose node carries no mesh (no geometry, several models, accessories):
        // its material in every choice of its set, so that every CMTL slot gets its MTRL
        // back (`CMTL::Pbmtl` reads every slot).
        if o.nodes[part_node[i]].get("mesh").is_none() {
            let s = t.part_sets[i] as usize;
            let mut per_choice = Vec::new();
            for c in 0..t.costume_count(s) {
                let sl = slots(t, &outfit(s, c));
                per_choice.push(json!(o.material(sl.material[i])?));
            }
            if !per_choice.is_empty() {
                o.nodes[part_node[i]]["extras"][keys::COSTUME_MATERIALS] = Value::Array(per_choice);
            }
        }
    }
    // Wire the tree.
    for i in 0..n {
        let top = frame_node[i].unwrap_or(part_node[i]);
        if let Some(f) = frame_node[i] {
            push_child(&mut o.nodes[f], part_node[i]);
        }
        let parent = match t.parents[i] {
            p if p >= 0 => part_node[p as usize],
            _ => 0,
        };
        push_child(&mut o.nodes[parent], top);
    }

    // Static visibility of model variants: action 0, cel 0.
    let shown = |a: usize, c: usize, i: usize| -> Option<i16> {
        t.actions.get(a)?.cels.get(c)?.parts.get(i).map(|p| p.model)
    };
    for (i, nodes) in variant_nodes.iter().enumerate().take(n) {
        for &(chid, vn) in nodes {
            if shown(0, 0, i) != Some(chid) {
                o.nodes[vn]["scale"] = json!([0.0, 0.0, 0.0]);
            }
        }
    }

    // Animations.
    let mut animations = Vec::new();
    for a in &t.actions {
        let times: Vec<[f32; 1]> = (0..a.cels.len())
            .map(|k| [(k as f64 * CEL_SECONDS) as f32])
            .collect();
        let input = o.g.floats(&times, None, true);
        let mut samplers = Vec::new();
        let mut channels = Vec::new();
        let mut add = |o: &mut Out, node: usize, path: &str, data: Vec<Vec<f32>>| {
            let acc = match data.first().map(Vec::len) {
                Some(3) => o.g.floats(
                    &data.iter().map(|v| [v[0], v[1], v[2]]).collect::<Vec<_>>(),
                    None,
                    false,
                ),
                _ => o.g.floats(
                    &data
                        .iter()
                        .map(|v| [v[0], v[1], v[2], v[3]])
                        .collect::<Vec<_>>(),
                    None,
                    false,
                ),
            };
            samplers.push(json!({"input": input, "output": acc, "interpolation": "STEP"}));
            channels.push(
                json!({"sampler": samplers.len() - 1, "target": {"node": node, "path": path}}),
            );
        };
        for i in 0..n {
            let mut outer = Vec::new();
            let mut inner = Vec::new();
            for c in &a.cels {
                let m = c
                    .parts
                    .get(i)
                    .and_then(|p| a.matrices_fixed.get(p.matrix as usize))
                    .map(part_xf)
                    .unwrap_or(Xf::IDENTITY);
                if split[i] {
                    let (inn, out) = m.split_shear().ok_or_else(|| {
                        Error::invalid(format!("{}: part {i}: singular matrix", a.name))
                    })?;
                    inner.push(inn);
                    outer.push(out);
                } else {
                    outer.push(m.to_trs().ok_or_else(|| {
                        Error::invalid(format!("{}: part {i}: not a TRS", a.name))
                    })?);
                }
            }
            let (main, rot_only) = match frame_node[i] {
                Some(f) => (f, Some(part_node[i])),
                None => (part_node[i], None),
            };
            add(
                &mut o,
                main,
                "translation",
                outer
                    .iter()
                    .map(|x| x.t.map(|v| v as f32).to_vec())
                    .collect(),
            );
            add(
                &mut o,
                main,
                "rotation",
                outer
                    .iter()
                    .map(|x| x.r.map(|v| v as f32).to_vec())
                    .collect(),
            );
            add(
                &mut o,
                main,
                "scale",
                outer
                    .iter()
                    .map(|x| x.s.map(|v| v as f32).to_vec())
                    .collect(),
            );
            if let Some(p) = rot_only {
                add(
                    &mut o,
                    p,
                    "rotation",
                    inner
                        .iter()
                        .map(|x| x.r.map(|v| v as f32).to_vec())
                        .collect(),
                );
            }
            for &(chid, vn) in &variant_nodes[i] {
                let vis: Vec<Vec<f32>> = a
                    .cels
                    .iter()
                    .map(|c| {
                        let on = c.parts.get(i).map(|p| p.model) == Some(chid);
                        vec![if on { 1.0 } else { 0.0 }; 3]
                    })
                    .collect();
                add(&mut o, vn, "scale", vis);
            }
        }
        animations.push(json!({
            "name": a.name,
            "samplers": samplers,
            "channels": channels,
            "extras": {
                keys::ACTION_FLAGS: a.flags,
                keys::DWR: a.cels.iter().map(|c| c.distance).collect::<Vec<_>>(),
                keys::CELS: a.cels.len(),
            },
        }));
    }

    let mut doc = json!({
        "asset": {"version": "2.0", "generator": "mm-gltf (3dmm-rs)", "extras": {keys::UNITS: crate::UNITS_PER_METRE}},
        "scene": 0,
        "scenes": [{"name": t.name, "nodes": [0]}],
        "nodes": o.nodes,
        "materials": o.materials,
    });
    if !o.meshes.is_empty() {
        doc["meshes"] = json!(o.meshes);
    }
    if !animations.is_empty() {
        doc["animations"] = json!(animations);
    }
    let mut used_ext = Vec::new();
    if !o.images.is_empty() {
        doc["images"] = json!(o.images);
        doc["textures"] = json!(o.textures);
        // NEAREST, REPEAT: BRender tiles textures and does not filter them.
        doc["samplers"] =
            json!([{"magFilter": 9728, "minFilter": 9728, "wrapS": 10497, "wrapT": 10497}]);
        if t.custom_materials.values().flat_map(|c| &c.parts).any(|p| {
            p.material
                .as_ref()
                .is_some_and(|m| m.texture_transform.is_some())
        }) {
            used_ext.push("KHR_texture_transform");
        }
    }
    if !variants.is_empty() {
        let names: Vec<Value> = variants
            .iter()
            .map(|(s, c)| json!({"name": crate::variant_name(*s, *c)}))
            .collect();
        doc["extensions"] = json!({"KHR_materials_variants": {"variants": names}});
        used_ext.push("KHR_materials_variants");
    }
    if !used_ext.is_empty() {
        doc["extensionsUsed"] = json!(used_ext);
    }
    o.g.finish(doc).map_err(Error::invalid)
}

fn push_child(node: &mut Value, child: usize) {
    match node.get_mut("children").and_then(Value::as_array_mut) {
        Some(c) => c.push(json!(child)),
        None => node["children"] = json!([child]),
    }
}
