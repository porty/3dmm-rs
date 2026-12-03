//! An FBX scene as a glTF 2.0 document (`.glb` bytes), which the glTF actor and room
//! importers then read: the FBX side only has to get the scene right in glTF's terms
//! (metres, +Y up, +Z front, TRS nodes, skins with inverse bind matrices, sampled
//! animations, cameras and `KHR_lights_punctual`). See `docs/formats/fbx.md`.

use std::collections::{BTreeMap, HashMap, HashSet};

use mm_core::{Error, Result};
use serde_json::{Map, Value, json};

use super::scene::{Curve, Local, Object, Scene, matrix16};
use super::tree::{Document, Limits, Prop};
use crate::glb::{ARRAY_BUFFER, GlbBuilder};
use crate::import::Resolver;
use crate::xf::{Trs, Xf, rows_to_quat};

fn bad(m: impl Into<String>) -> Error {
    Error::invalid(format!("FBX: {}", m.into()))
}

/// Most models (glTF nodes) in a file.
const MAX_MODELS: usize = 65_536;
/// Most polygon corners of all geometry together.
const MAX_CORNERS: usize = 8 << 20;
/// Most vertices written (after splitting by normal and UV).
const MAX_VERTICES: usize = 4 << 20;
/// Polygons with more corners are fanned instead of ear-clipped.
const MAX_EAR_CLIP: usize = 64;
/// Most animation stacks.
const MAX_STACKS: usize = 256;
/// Stacks before those of one name are merged (Blender writes one per object and action).
const MAX_RAW_STACKS: usize = 16_384;
/// Most keys of all animation curves together.
const MAX_KEYS: usize = 4 << 20;
/// Most samples per stack (3D Movie Maker's cel cap, plus the first).
const MAX_STACK_SAMPLES: usize = 3_601;
/// Most baked transforms in all (animated nodes × samples of every stack).
const MAX_BAKED: usize = 2 << 20;
/// Most images.
const MAX_IMAGES: usize = 1_024;

/// How to convert.
#[derive(Debug, Clone)]
pub struct ConvertOptions {
    /// Animations are sampled at this rate (the importer's cel rate: its samples then
    /// fall exactly on ours).
    pub fps: f64,
    pub limits: Limits,
}

impl Default for ConvertOptions {
    fn default() -> Self {
        ConvertOptions {
            fps: crate::CELS_PER_SECOND,
            limits: Limits::default(),
        }
    }
}

/// The glTF made from an FBX.
#[derive(Debug, Clone)]
pub struct Converted {
    pub glb: Vec<u8>,
    pub warnings: Vec<String>,
}

/// FBX axes → glTF: the file's up axis to +Y, front to +Z, coord (right) to +X, and its
/// unit to metres (`UnitScaleFactor` is centimetres per file unit).
#[derive(Debug, Clone, Copy)]
struct Space {
    /// Row form: `p_gltf = p_fbx · m`.
    m: Xf,
    inv: Xf,
    /// The axis change alone (a signed permutation).
    axes: Xf,
    mirrored: bool,
}

impl Space {
    fn of(s: &Scene<'_>, warn: &mut Warnings) -> Space {
        let axis = |name: &str, sign: &str, default: (i64, i64)| {
            let a = s.setting_i64(name, default.0);
            let g = s.setting_i64(sign, default.1);
            (a, if g < 0 { -1.0 } else { 1.0 })
        };
        let mut up = axis("UpAxis", "UpAxisSign", (1, 1));
        let mut front = axis("FrontAxis", "FrontAxisSign", (2, 1));
        let mut coord = axis("CoordAxis", "CoordAxisSign", (0, 1));
        let ok = [up.0, front.0, coord.0].iter().all(|a| (0..3).contains(a))
            && up.0 != front.0
            && up.0 != coord.0
            && front.0 != coord.0;
        if !ok {
            warn.add("GlobalSettings: inconsistent axes; taken as Y up, Z front");
            up = (1, 1.0);
            front = (2, 1.0);
            coord = (0, 1.0);
        }
        let mut axes = Xf { m: [[0.0; 3]; 4] };
        axes.m[up.0 as usize] = [0.0, up.1, 0.0];
        axes.m[front.0 as usize] = [0.0, 0.0, front.1];
        axes.m[coord.0 as usize] = [coord.1, 0.0, 0.0];
        let unit = s.setting_f64("UnitScaleFactor", 1.0);
        let unit = if unit.is_finite() && unit > 1e-6 && unit < 1e6 {
            unit
        } else {
            warn.add("GlobalSettings: a bad UnitScaleFactor; taken as centimetres");
            1.0
        };
        let k = unit / 100.0;
        let mut m = axes;
        for r in &mut m.m[..3] {
            *r = r.map(|v| v * k);
        }
        let inv = m
            .inverse()
            .expect("a scaled signed permutation is invertible");
        Space {
            m,
            inv,
            axes,
            mirrored: axes.determinant() < 0.0,
        }
    }

    /// A transform between two FBX spaces, as one between the glTF ones.
    fn conj(&self, l: &Xf) -> Xf {
        self.inv.then(l).then(&self.m)
    }
}

#[derive(Default)]
struct Warnings(Vec<String>);

impl Warnings {
    fn add(&mut self, m: impl Into<String>) {
        let m = m.into();
        if !self.0.contains(&m) && self.0.len() < 64 {
            self.0.push(m);
        }
    }
}

/// Names Unreal reads as collision hulls and sockets, not geometry: `UCX_`, `UBX_`,
/// `USP_`, `UCP_`, `SOCKET_` (any case, as Unreal compares them).
pub fn is_unreal_helper(name: &str) -> bool {
    let n = name.rsplit(':').next().unwrap_or(name);
    ["UCX_", "UBX_", "USP_", "UCP_", "SOCKET_"].iter().any(|p| {
        n.as_bytes()
            .get(..p.len())
            .is_some_and(|b| b.eq_ignore_ascii_case(p.as_bytes()))
    })
}

/// The stack name Unreal gives every exported animation sequence.
pub const UNREAL_TAKE: &str = "Unreal Take";

/// An FBX file and its name (the file name without its extension, or empty): a file
/// whose only animation is Unreal's "Unreal Take" names it.
#[derive(Clone, Copy, Debug)]
pub struct Named<'a> {
    pub name: &'a str,
    pub data: &'a [u8],
}

/// Convert an FBX (and FBX files holding more animations for its skeleton, as Unreal
/// exports an animation sequence per file) into a `.glb`.
pub fn convert(
    main: Named<'_>,
    extra_animations: &[Named<'_>],
    resolve: Option<Resolver<'_>>,
    opts: &ConvertOptions,
) -> Result<Converted> {
    if !(opts.fps > 0.0 && opts.fps <= 240.0) {
        return Err(bad("cel rate must be in (0, 240]"));
    }
    let doc = super::tree::parse(main.data, &opts.limits)?;
    let scene = Scene::new(&doc)?;
    let mut w = Warnings::default();
    let space = Space::of(&scene, &mut w);
    let mut cx = Cx {
        s: &scene,
        space,
        opts,
        resolve,
        w,
        b: GlbBuilder::default(),
        nodes: Vec::new(),
        node_of: HashMap::new(),
        materials: Vec::new(),
        material_of: HashMap::new(),
        textures: Vec::new(),
        texture_of: HashMap::new(),
        texture_transforms: false,
        unreal: scene.application() == Some("Unreal Engine"),
        images: Vec::new(),
        image_of: HashMap::new(),
        meshes: Vec::new(),
        skins: Vec::new(),
        cameras: Vec::new(),
        lights: Vec::new(),
        animations: Vec::new(),
        baked: 0,
        corners: 0,
        vertices: 0,
        keys: 0,
    };
    let roots = cx.nodes_from_models()?;
    cx.geometry()?;
    cx.attributes();
    cx.animations_of(&scene, &space, false, main.name)?;
    let extra_docs: Vec<(&str, Document)> = extra_animations
        .iter()
        .map(|d| Ok((d.name, super::tree::parse(d.data, &opts.limits)?)))
        .collect::<Result<_>>()?;
    for (name, d) in &extra_docs {
        let s = Scene::new(d)?;
        let sp = Space::of(&s, &mut cx.w);
        let before = cx.animations.len();
        cx.animations_of(&s, &sp, true, name)?;
        if cx.animations.len() == before {
            cx.w.add("an animation file without animations for this file's models");
        }
    }
    cx.finish(roots)
}

struct NodeOut {
    model: i64,
    name: String,
    children: Vec<usize>,
    parent: Option<usize>,
    /// Local transform at rest, glTF space.
    rest: Xf,
    extras: Map<String, Value>,
    mesh: Option<usize>,
    skin: Option<usize>,
    /// Extra child nodes (camera/light orientation fix-ups) added at the end.
    attach: Vec<Value>,
}

struct Cx<'s, 'a, 'r> {
    s: &'s Scene<'a>,
    space: Space,
    opts: &'s ConvertOptions,
    resolve: Option<Resolver<'r>>,
    w: Warnings,
    b: GlbBuilder,
    nodes: Vec<NodeOut>,
    node_of: HashMap<i64, usize>,
    materials: Vec<Value>,
    material_of: HashMap<i64, usize>,
    textures: Vec<Value>,
    texture_of: HashMap<i64, Option<usize>>,
    /// A material uses `KHR_texture_transform`.
    texture_transforms: bool,
    /// Written by Unreal Engine (its cameras' focal lengths differ, see `camera`).
    unreal: bool,
    images: Vec<Value>,
    image_of: HashMap<Vec<u8>, usize>,
    meshes: Vec<Value>,
    skins: Vec<Value>,
    cameras: Vec<Value>,
    lights: Vec<Value>,
    animations: Vec<Value>,
    baked: usize,
    corners: usize,
    vertices: usize,
    keys: usize,
}

/// User properties (`P` flagged `U`) as glTF extras: Blender writes its custom
/// properties so, and `3dmm_*` keys work as they do in glTF.
fn user_extras(props: &super::scene::Props<'_>) -> Map<String, Value> {
    let mut m = Map::new();
    for (name, p) in props.user() {
        let v = match p.values {
            [] => continue,
            [Prop::Str(s)] => json!(s),
            [one] => match (one.as_i64(), one.as_f64()) {
                (Some(i), _)
                    if matches!(
                        one,
                        Prop::I16(_) | Prop::I32(_) | Prop::I64(_) | Prop::Bool(_)
                    ) =>
                {
                    json!(i)
                }
                (_, Some(f)) if f.is_finite() => json!(f),
                _ => continue,
            },
            many => {
                let v: Vec<f64> = many.iter().filter_map(Prop::as_f64).collect();
                if v.len() != many.len() || v.iter().any(|x| !x.is_finite()) {
                    continue;
                }
                json!(v)
            }
        };
        // Blender stores lists of numbers as strings of JSON-ish text ("[0, 16384, 0]").
        let v = match &v {
            Value::String(s) if s.starts_with('[') => serde_json::from_str::<Value>(s).unwrap_or(v),
            _ => v,
        };
        m.insert(name.to_string(), v);
    }
    m
}

fn trs_json(t: &Trs) -> (Value, Value, Value) {
    (
        json!(t.t.map(|v| v as f32)),
        json!(t.r.map(|v| v as f32)),
        json!(t.s.map(|v| v as f32)),
    )
}

/// TRS of a matrix, or (for a shear, which a glTF node cannot hold) the nearest
/// rotation and per-axis scale.
fn trs_or_nearest(x: &Xf) -> Trs {
    if let Some(t) = x.to_trs() {
        return t;
    }
    let mut s = [1.0; 3];
    let mut r = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    // Gram–Schmidt on the rows.
    for i in 0..3 {
        let mut v = x.m[i];
        for rj in r.iter().take(i) {
            let d: f64 = (0..3).map(|k| v[k] * rj[k]).sum();
            for k in 0..3 {
                v[k] -= d * rj[k];
            }
        }
        let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
        s[i] = (x.m[i][0].powi(2) + x.m[i][1].powi(2) + x.m[i][2].powi(2)).sqrt();
        if l > 1e-12 {
            r[i] = v.map(|c| c / l);
        }
    }
    if (Xf {
        m: [r[0], r[1], r[2], [0.0; 3]],
    })
    .determinant()
        < 0.0
    {
        r[2] = r[2].map(|c| -c);
        s[2] = -s[2];
    }
    Trs {
        t: x.m[3],
        r: rows_to_quat(&r),
        s,
    }
}

fn col_major(x: &Xf) -> [f32; 16] {
    let m = &x.m;
    [
        m[0][0], m[0][1], m[0][2], 0.0, m[1][0], m[1][1], m[1][2], 0.0, m[2][0], m[2][1], m[2][2],
        0.0, m[3][0], m[3][1], m[3][2], 1.0,
    ]
    .map(|v| v as f32)
}

impl<'s, 'a, 'r> Cx<'s, 'a, 'r> {
    fn local_of(&self, o: &Object<'a>) -> Local {
        self.s.local(o)
    }

    /// The local matrix of a model in FBX space, with its inheritance (`Rrs` drops the
    /// parent's own scale).
    fn local_matrix<'b>(
        s: &Scene<'b>,
        l: &Local,
        parent: Option<&Object<'b>>,
        parent_scale: Option<[f64; 3]>,
    ) -> Xf {
        let m = l.matrix();
        if l.inherit == 2
            && let Some(p) = parent
        {
            let ps = parent_scale.unwrap_or_else(|| s.vec3(p, "Lcl Scaling", [1.0; 3]));
            if ps.iter().all(|v| v.abs() > 1e-12) {
                let mut inv = Xf::IDENTITY;
                for k in 0..3 {
                    inv.m[k][k] = 1.0 / ps[k];
                }
                return m.then(&inv);
            }
        }
        m
    }

    /// The model tree as glTF nodes, preorder. Returns the root node indices.
    fn nodes_from_models(&mut self) -> Result<Vec<usize>> {
        let s = self.s;
        let models: Vec<&Object<'a>> = s.objects.iter().filter(|o| o.kind == "Model").collect();
        if models.len() > MAX_MODELS {
            return Err(Error::too_large(format!(
                "FBX: more than {MAX_MODELS} models"
            )));
        }
        let is_model = |id: i64| s.object(id).is_some_and(|o| o.kind == "Model");
        // Parent: the first Model this one is connected to.
        let parent_of = |id: i64| -> Option<i64> {
            s.up.get(&id)?
                .iter()
                .find(|l| l.property.is_none() && l.parent != 0 && is_model(l.parent))
                .map(|l| l.parent)
        };
        let mut kids: HashMap<i64, Vec<i64>> = HashMap::new();
        let mut roots = Vec::new();
        for o in &models {
            match parent_of(o.id) {
                Some(p) => kids.entry(p).or_default().push(o.id),
                None => roots.push(o.id),
            }
        }
        // Children in connection order (the parent's list), which is the file's.
        for (p, list) in kids.iter_mut() {
            if let Some(down) = s.down.get(p) {
                let pos: HashMap<i64, usize> =
                    down.iter().enumerate().map(|(i, l)| (l.child, i)).collect();
                list.sort_by_key(|c| pos.get(c).copied().unwrap_or(usize::MAX));
            }
        }
        let mut out_roots = Vec::new();
        let mut seen = HashSet::new();
        let mut stack: Vec<(i64, Option<usize>)> = roots.iter().rev().map(|&r| (r, None)).collect();
        let mut dropped_lods = 0usize;
        while let Some((id, parent)) = stack.pop() {
            if !seen.insert(id) {
                continue;
            }
            let o = s.object(id).expect("a model");
            let parent_obj = parent.and_then(|p| s.object(self.nodes[p].model));
            let local = Self::local_matrix(s, &self.local_of(o), parent_obj, None);
            if !local.is_finite() {
                return Err(bad(format!("{}: a transform that is not finite", o.name)));
            }
            let idx = self.nodes.len();
            self.nodes.push(NodeOut {
                model: id,
                name: o.name.clone(),
                children: Vec::new(),
                parent,
                rest: self.space.conj(&local),
                extras: user_extras(&o.props),
                mesh: None,
                skin: None,
                attach: Vec::new(),
            });
            self.node_of.insert(id, idx);
            match parent {
                Some(p) => self.nodes[p].children.push(idx),
                None => out_roots.push(idx),
            }
            let mut ch = kids.get(&id).cloned().unwrap_or_default();
            // A LOD group shows LOD0: the child named …LOD0, else its first.
            if o.sub == "LodGroup" && ch.len() > 1 {
                let name = |c: &i64| {
                    s.object(*c)
                        .map(|o| o.name.to_ascii_lowercase())
                        .unwrap_or_default()
                };
                let keep = ch
                    .iter()
                    .position(|c| name(c).ends_with("lod0") || name(c).ends_with("lod_0"))
                    .unwrap_or(0);
                dropped_lods += ch.len() - 1;
                ch = vec![ch[keep]];
            }
            for c in ch.into_iter().rev() {
                stack.push((c, Some(idx)));
            }
        }
        if dropped_lods > 0 {
            self.w.add(format!(
                "LOD groups: LOD0 kept, {dropped_lods} other level(s) of detail left out"
            ));
        }
        Ok(out_roots)
    }

    /// The world matrix (glTF space) of a node at rest.
    fn rest_world(&self, i: usize) -> Xf {
        let mut w = self.nodes[i].rest;
        let mut p = self.nodes[i].parent;
        while let Some(q) = p {
            w = w.then(&self.nodes[q].rest);
            p = self.nodes[q].parent;
        }
        w
    }

    // --- Geometry ----------------------------------------------------------------------

    fn geometry(&mut self) -> Result<()> {
        let s = self.s;
        // One glTF mesh per (geometry, geometric transform); instances share it.
        let mut made: HashMap<(i64, [u64; 12]), (usize, Option<usize>)> = HashMap::new();
        for ni in 0..self.nodes.len() {
            let model = s.object(self.nodes[ni].model).expect("model");
            let geos: Vec<&Object<'a>> = s
                .children_of(model.id, Some("Geometry"))
                .into_iter()
                .map(|(o, _)| o)
                .collect();
            if geos.is_empty() {
                continue;
            }
            let g = s.geometric(model);
            let gkey: [u64; 12] = std::array::from_fn(|k| g.m[k / 3][k % 3].to_bits());
            let mut extra_children = Vec::new();
            for (gi, geo) in geos.iter().enumerate() {
                if geo.sub != "Mesh" {
                    self.w.add(format!(
                        "{}: {} geometry is left out (only meshes are read)",
                        model.name, geo.sub
                    ));
                    continue;
                }
                let key = (geo.id, gkey);
                let (mesh, skin) = match made.get(&key) {
                    Some(&v) => v,
                    None => {
                        let Some(v) = self.mesh(model, geo, &g, ni)? else {
                            continue;
                        };
                        made.insert(key, v);
                        v
                    }
                };
                // A glTF node holds one mesh: further geometries go to child nodes.
                if gi == 0 || self.nodes[ni].mesh.is_none() {
                    self.nodes[ni].mesh = Some(mesh);
                    self.nodes[ni].skin = skin;
                } else {
                    extra_children.push((mesh, skin));
                }
            }
            for (mesh, skin) in extra_children {
                let mut n =
                    json!({"name": format!("{} (geometry)", self.nodes[ni].name), "mesh": mesh});
                if let Some(k) = skin {
                    n["skin"] = json!(k);
                }
                self.nodes[ni].attach.push(n);
            }
        }
        // Skinned meshes at the top level beside their skeleton's top (Blender puts the
        // mesh beside the armature): move them under it, so the file has one root as
        // its glTF export has. A skinned mesh's own transform does not matter in glTF.
        for ni in 0..self.nodes.len() {
            if self.nodes[ni].parent.is_some() || self.nodes[ni].skin.is_none() {
                continue;
            }
            let Some(skin) = self.nodes[ni].skin else {
                continue;
            };
            let joints: Vec<usize> = self.skins[skin]["joints"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|v| v.as_u64().map(|v| v as usize))
                .filter(|&j| j != ni)
                .collect();
            let top = |mut j: usize| {
                while let Some(p) = self.nodes[j].parent {
                    j = p;
                }
                j
            };
            let tops: HashSet<usize> = joints.iter().map(|&j| top(j)).collect();
            if tops.len() == 1 {
                let t = *tops.iter().next().expect("one");
                let is_null = self
                    .s
                    .object(self.nodes[t].model)
                    .is_some_and(|o| o.sub == "Null" || o.sub.is_empty());
                if t != ni && is_null {
                    self.nodes[ni].parent = Some(t);
                    self.nodes[t].children.push(ni);
                    self.nodes[ni].rest = self.nodes[ni]
                        .rest
                        .then(&self.rest_world(t).inverse().unwrap_or(Xf::IDENTITY));
                }
            }
        }
        Ok(())
    }

    /// A Geometry object as a glTF mesh (one primitive per material), with its skin.
    fn mesh(
        &mut self,
        model: &Object<'a>,
        geo: &Object<'a>,
        g: &Xf,
        node: usize,
    ) -> Result<Option<(usize, Option<usize>)>> {
        let s = self.s;
        let n = geo.node;
        let arr = |name: &str| n.child(name).and_then(|c| c.prop(0));
        let verts = arr("Vertices").and_then(Prop::to_f64s).unwrap_or_default();
        let poly = arr("PolygonVertexIndex")
            .and_then(Prop::to_i64s)
            .unwrap_or_default();
        if verts.len() % 3 != 0 {
            return Err(bad(format!("{}: vertices not in threes", geo.name)));
        }
        let cps: Vec<[f64; 3]> = verts.as_chunks::<3>().0.to_vec();
        if cps.iter().flatten().any(|v| !v.is_finite()) {
            return Err(bad(format!("{}: a vertex that is not finite", geo.name)));
        }
        if poly.is_empty() || cps.is_empty() {
            return Ok(None);
        }
        self.corners = self.corners.saturating_add(poly.len());
        if self.corners > MAX_CORNERS {
            return Err(Error::too_large(format!(
                "FBX: more than {MAX_CORNERS} polygon corners"
            )));
        }
        // Polygons: corner index ranges; a negative index (bitwise not) ends one.
        let mut polys: Vec<(usize, usize)> = Vec::new();
        let mut start = 0;
        let mut cp_of = Vec::with_capacity(poly.len());
        for (k, &v) in poly.iter().enumerate() {
            let (p, end) = if v < 0 { (!v, true) } else { (v, false) };
            let p = usize::try_from(p)
                .ok()
                .filter(|&p| p < cps.len())
                .ok_or_else(|| bad(format!("{}: polygon vertex {p} out of range", geo.name)))?;
            cp_of.push(p);
            if end {
                polys.push((start, k + 1));
                start = k + 1;
            }
        }
        if start < poly.len() {
            polys.push((start, poly.len()));
        }

        let normals = layer(n, "LayerElementNormal", "Normals", 3);
        let uvs = layer(n, "LayerElementUV", "UV", 2);
        let mats = n.children_named("LayerElementMaterial").next().map(|l| {
            let mapping = l
                .child("MappingInformationType")
                .and_then(|c| c.prop(0))
                .and_then(Prop::as_str)
                .unwrap_or("AllSame")
                .to_string();
            let ids = l
                .child("Materials")
                .and_then(|c| c.prop(0))
                .and_then(Prop::to_i64s)
                .unwrap_or_default();
            (mapping, ids)
        });
        let slots: Vec<&Object<'a>> = s
            .children_of(model.id, Some("Material"))
            .into_iter()
            .map(|(o, _)| o)
            .collect();
        let material_of_poly = |pi: usize| -> Option<usize> {
            let (mapping, ids) = mats.as_ref()?;
            let id = match mapping.as_str() {
                "ByPolygon" => ids.get(pi).copied(),
                _ => ids.first().copied(),
            }?;
            usize::try_from(id).ok().filter(|&i| i < slots.len())
        };

        // Skin weights per control point.
        let skin = self.skin_of(geo, cps.len(), node)?;
        let ng = g.normal_matrix().map(|r| {
            let mut x = Xf::IDENTITY;
            x.m[..3].copy_from_slice(&r);
            x
        });

        // Vertices by (control point, normal, uv) within a primitive.
        struct Prim {
            pos: Vec<[f32; 3]>,
            nrm: Vec<[f32; 3]>,
            uv: Vec<[f32; 2]>,
            cp: Vec<usize>,
            idx: Vec<u32>,
            seen: HashMap<(usize, [u32; 3], [u32; 2]), u32>,
        }
        let mut prims: BTreeMap<Option<usize>, Prim> = BTreeMap::new();
        let mut warned_ngon = false;
        for (pi, &(a, b)) in polys.iter().enumerate() {
            let count = b - a;
            if count < 3 {
                continue;
            }
            let slot = material_of_poly(pi);
            let pr = prims.entry(slot).or_insert_with(|| Prim {
                pos: Vec::new(),
                nrm: Vec::new(),
                uv: Vec::new(),
                cp: Vec::new(),
                idx: Vec::new(),
                seen: HashMap::new(),
            });
            let mut corner_vertex = Vec::with_capacity(count);
            for (c, &cp) in cp_of.iter().enumerate().take(b).skip(a) {
                let p = g.point(cps[cp]);
                let p = self.space.m.point(p);
                let nr = normals.as_ref().and_then(|l| l.get(c, cp, pi)).map(|v| {
                    let v = ng
                        .as_ref()
                        .map_or([v[0], v[1], v[2]], |m| m.vector([v[0], v[1], v[2]]));
                    let v = self.space.axes.vector(v);
                    let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
                    if l > 1e-12 {
                        v.map(|x| x / l)
                    } else {
                        [0.0, 1.0, 0.0]
                    }
                });
                let uv = uvs
                    .as_ref()
                    .and_then(|l| l.get(c, cp, pi))
                    .map(|v| [v[0], 1.0 - v[1]]);
                let nf = nr.unwrap_or([0.0; 3]).map(|v| v as f32);
                let uf = uv.unwrap_or([0.0; 2]).map(|v| v as f32);
                let key = (cp, nf.map(f32::to_bits), uf.map(f32::to_bits));
                let vi = match pr.seen.get(&key) {
                    Some(&v) => v,
                    None => {
                        self.vertices += 1;
                        if self.vertices > MAX_VERTICES {
                            return Err(Error::too_large(format!(
                                "FBX: more than {MAX_VERTICES} vertices"
                            )));
                        }
                        let v = pr.pos.len() as u32;
                        pr.pos.push(p.map(|v| v as f32));
                        pr.nrm.push(nf);
                        pr.uv.push(uf);
                        pr.cp.push(cp);
                        pr.seen.insert(key, v);
                        v
                    }
                };
                corner_vertex.push((vi, p));
            }
            let tris = if count == 3 {
                vec![[0, 1, 2]]
            } else if count > MAX_EAR_CLIP {
                if !warned_ngon {
                    self.w.add(format!(
                        "{}: polygons of more than {MAX_EAR_CLIP} corners are fanned",
                        geo.name
                    ));
                    warned_ngon = true;
                }
                (2..count).map(|k| [0, k - 1, k]).collect()
            } else {
                let pts: Vec<[f64; 3]> = corner_vertex.iter().map(|c| c.1).collect();
                // Ear clipping works on the polygon as the file winds it (in glTF
                // space a mirror reverses it, which `ear_clip` handles by its normal).
                ear_clip(&pts)
            };
            for t in tris {
                let mut t = t.map(|k| corner_vertex[k].0);
                if self.space.mirrored {
                    t.swap(1, 2);
                }
                pr.idx.extend_from_slice(&t);
            }
        }
        let has_normals = normals.is_some();
        let has_uv = uvs.is_some();
        let mut primitives = Vec::new();
        for (slot, pr) in prims {
            if pr.idx.is_empty() {
                continue;
            }
            let mut attrs = Map::new();
            attrs.insert(
                "POSITION".into(),
                json!(self.b.floats(&pr.pos, Some(ARRAY_BUFFER), true)),
            );
            if has_normals {
                attrs.insert(
                    "NORMAL".into(),
                    json!(self.b.floats(&pr.nrm, Some(ARRAY_BUFFER), false)),
                );
            }
            if has_uv {
                attrs.insert(
                    "TEXCOORD_0".into(),
                    json!(self.b.floats(&pr.uv, Some(ARRAY_BUFFER), false)),
                );
            }
            if let Some(sk) = &skin {
                let eight = pr.cp.iter().any(|&cp| sk.weights[cp].1[4] > 0.0);
                for set in 0..if eight { 2 } else { 1 } {
                    let mut joints = Vec::with_capacity(pr.cp.len());
                    let mut weights = Vec::with_capacity(pr.cp.len());
                    for &cp in &pr.cp {
                        let (j, w) = &sk.weights[cp];
                        let r = set * 4..set * 4 + 4;
                        joints.push(<[u16; 4]>::try_from(&j[r.clone()]).expect("4"));
                        weights.push(<[f32; 4]>::try_from(&w[r]).expect("4"));
                    }
                    attrs.insert(format!("JOINTS_{set}"), json!(self.u16x4(&joints)));
                    attrs.insert(
                        format!("WEIGHTS_{set}"),
                        json!(self.b.floats(&weights, Some(ARRAY_BUFFER), false)),
                    );
                }
            }
            let mut p = json!({"attributes": attrs, "indices": self.b.indices(&pr.idx), "mode": 4});
            if let Some(m) = slot.and_then(|k| slots.get(k)) {
                let mi = self.material(m)?;
                p["material"] = json!(mi);
            }
            primitives.push(p);
        }
        if primitives.is_empty() {
            return Ok(None);
        }
        if n.children_named("LayerElementUV").count() > 1 {
            self.w.add("only the first UV set of a mesh is used");
        }
        if s.children_of(geo.id, Some("Deformer"))
            .iter()
            .any(|(d, _)| d.sub == "BlendShape")
        {
            self.w.add("blend shapes (morph targets) are left out");
        }
        self.meshes
            .push(json!({"name": geo.name, "primitives": primitives}));
        let skin_index = skin.map(|sk| {
            let ibm = self.b.floats(&sk.ibms, None, false);
            self.skins
                .push(json!({"joints": sk.joints, "inverseBindMatrices": ibm}));
            self.skins.len() - 1
        });
        Ok(Some((self.meshes.len() - 1, skin_index)))
    }

    fn u16x4(&mut self, v: &[[u16; 4]]) -> usize {
        let bytes: Vec<u8> = v.iter().flatten().flat_map(|x| x.to_le_bytes()).collect();
        let view = self.b.view(&bytes, Some(ARRAY_BUFFER));
        self.b.accessors.push(
            json!({"bufferView": view, "componentType": 5123, "count": v.len(), "type": "VEC4"}),
        );
        self.b.accessors.len() - 1
    }

    /// A geometry's skin: per control point the four largest weights (normalised), the
    /// joints (glTF nodes) and inverse bind matrices. Points no cluster weights stay
    /// with the mesh's own node (a joint of its own, at the identity).
    fn skin_of(&mut self, geo: &Object<'a>, n: usize, mesh_node: usize) -> Result<Option<SkinOut>> {
        let s = self.s;
        let skins: Vec<&Object<'a>> = s
            .children_of(geo.id, Some("Deformer"))
            .into_iter()
            .map(|(o, _)| o)
            .filter(|o| o.sub == "Skin")
            .collect();
        let Some(skin) = skins.first() else {
            return Ok(None);
        };
        let mesh_model = s.object(self.nodes[mesh_node].model).expect("model");
        let mut per: Vec<Vec<(u16, f64)>> = vec![Vec::new(); n];
        let mut joints: Vec<usize> = Vec::new();
        let mut ibms: Vec<[f32; 16]> = Vec::new();
        let bind_pose = self.bind_pose();
        for (cl, _) in s.children_of(skin.id, Some("Deformer")) {
            if cl.sub != "Cluster" {
                continue;
            }
            let Some((bone, _)) = s.children_of(cl.id, Some("Model")).into_iter().next() else {
                continue;
            };
            let Some(&bi) = self.node_of.get(&bone.id) else {
                continue;
            };
            let arr = |name: &str| cl.node.child(name).and_then(|c| c.prop(0));
            let idx = arr("Indexes").and_then(Prop::to_i64s).unwrap_or_default();
            let wts = arr("Weights").and_then(Prop::to_f64s).unwrap_or_default();
            // The file's `Transform` is the mesh's space in the bone's at bind time (the
            // FBX SDK's GetTransformMatrix returns TransformLink · Transform, the mesh's
            // world): that is the inverse bind matrix. Without it, the bone's world at
            // bind (`TransformLink`, else the bind pose, else its rest) and the mesh's.
            let mesh_to_bone = match arr("Transform")
                .and_then(Prop::to_f64s)
                .and_then(|v| matrix16(&v))
            {
                Some(t) => Some(t),
                None => {
                    let link = arr("TransformLink")
                        .and_then(Prop::to_f64s)
                        .and_then(|v| matrix16(&v))
                        .or_else(|| bind_pose.get(&bone.id).copied())
                        .unwrap_or_else(|| {
                            self.space
                                .m
                                .then(&self.rest_world(bi))
                                .then(&self.space.inv)
                        });
                    let mesh_world = bind_pose.get(&mesh_model.id).copied().unwrap_or_else(|| {
                        self.space
                            .m
                            .then(&self.rest_world(mesh_node))
                            .then(&self.space.inv)
                    });
                    link.inverse().map(|li| mesh_world.then(&li))
                }
            };
            let Some(ibm) = mesh_to_bone.filter(|m| m.determinant().is_normal()) else {
                self.w.add(format!(
                    "{}: a singular bind matrix; the bone's triangles are left out",
                    bone.name
                ));
                continue;
            };
            // Vertices are stored with the geometric transform applied (as the SDK
            // applies it before the cluster's).
            let ibm = self.space.conj(&ibm);
            if joints.len() >= u16::MAX as usize - 1 {
                return Err(Error::too_large("FBX: too many skin clusters"));
            }
            let j = joints.len() as u16;
            joints.push(bi);
            ibms.push(col_major(&ibm));
            for (&i, &wt) in idx.iter().zip(&wts) {
                if let Some(v) = usize::try_from(i).ok().and_then(|i| per.get_mut(i))
                    && wt.is_finite()
                    && wt > 0.0
                {
                    v.push((j, wt));
                }
            }
        }
        if joints.is_empty() {
            self.w.add(format!(
                "{}: a skin without clusters is left as a plain mesh",
                geo.name
            ));
            return Ok(None);
        }
        // Unweighted points follow the mesh's node.
        let own = if per.iter().any(Vec::is_empty) {
            let j = joints.len() as u16;
            joints.push(mesh_node);
            ibms.push(col_major(&Xf::IDENTITY));
            Some(j)
        } else {
            None
        };
        // Up to eight influences (two JOINTS/WEIGHTS sets, as Unreal's glTF exporter
        // writes), the largest, normalised.
        let weights = per
            .into_iter()
            .map(|mut v| {
                let mut j = [0u16; 8];
                let mut w = [0f32; 8];
                if v.is_empty() {
                    j[0] = own.unwrap_or(0);
                    w[0] = 1.0;
                    return (j, w);
                }
                v.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
                v.truncate(8);
                let sum: f64 = v.iter().map(|x| x.1).sum();
                for (k, (jj, ww)) in v.iter().enumerate() {
                    j[k] = *jj;
                    w[k] = (ww / sum) as f32;
                }
                (j, w)
            })
            .collect();
        Ok(Some(SkinOut {
            joints,
            ibms,
            weights,
        }))
    }

    /// `BindPose` matrices by model id (FBX space, world).
    fn bind_pose(&self) -> HashMap<i64, Xf> {
        let mut out = HashMap::new();
        for o in self
            .s
            .objects
            .iter()
            .filter(|o| o.kind == "Pose" && o.sub == "BindPose")
        {
            for pn in o.node.children_named("PoseNode") {
                let id = pn
                    .child("Node")
                    .and_then(|c| c.prop(0))
                    .and_then(Prop::as_i64);
                let m = pn
                    .child("Matrix")
                    .and_then(|c| c.prop(0))
                    .and_then(Prop::to_f64s)
                    .and_then(|v| matrix16(&v));
                if let (Some(id), Some(m)) = (id, m) {
                    out.entry(id).or_insert(m);
                }
            }
        }
        out
    }

    // --- Materials and textures ----------------------------------------------------------

    fn material(&mut self, m: &Object<'a>) -> Result<usize> {
        if let Some(&i) = self.material_of.get(&m.id) {
            return Ok(i);
        }
        let s = self.s;
        let diffuse = s
            .prop(m, "DiffuseColor")
            .or_else(|| s.prop(m, "Diffuse"))
            .and_then(super::scene::Property::vec3)
            .unwrap_or([0.8; 3]);
        let factor = s.f64(m, "DiffuseFactor", 1.0);
        let alpha = match s.prop(m, "Opacity").and_then(super::scene::Property::f64) {
            Some(o) => o,
            None => {
                1.0 - s.f64(m, "TransparencyFactor", 0.0) * {
                    let tc = s.vec3(m, "TransparentColor", [1.0; 3]);
                    (tc[0] + tc[1] + tc[2]) / 3.0
                }
            }
        }
        .clamp(0.0, 1.0);
        let tex = s
            .children_of(m.id, Some("Texture"))
            .into_iter()
            .find(|(_, p)| {
                p.is_some_and(|p| {
                    let p = p.to_ascii_lowercase();
                    p == "diffusecolor"
                        || p == "diffuse"
                        || p.contains("basecolor")
                        || p.contains("base_color")
                })
            })
            .map(|(t, _)| t);
        let texture = match tex {
            Some(t) => self.texture(t)?,
            None => None,
        };
        let uv_transform = tex.and_then(|t| self.uv_transform(t));
        let base = if texture.is_some() {
            [1.0, 1.0, 1.0]
        } else {
            diffuse.map(|c| (c * factor).clamp(0.0, 1.0))
        };
        let mut pbr = json!({
            "baseColorFactor": [base[0], base[1], base[2], alpha],
            "metallicFactor": 0.0,
            "roughnessFactor": 1.0,
        });
        if let Some(t) = texture {
            pbr["baseColorTexture"] = json!({"index": t});
            if let Some(x) = uv_transform {
                pbr["baseColorTexture"]["extensions"] = json!({"KHR_texture_transform": x});
                self.texture_transforms = true;
            }
        }
        let mut mat = json!({"name": m.name, "pbrMetallicRoughness": pbr, "doubleSided": false});
        if alpha < 1.0 {
            mat["alphaMode"] = json!("BLEND");
        }
        let extras = user_extras(&m.props);
        if !extras.is_empty() {
            mat["extras"] = Value::Object(extras);
        }
        self.materials.push(mat);
        let i = self.materials.len() - 1;
        self.material_of.insert(m.id, i);
        Ok(i)
    }

    /// A texture's UV transform as `KHR_texture_transform`. FBX keeps it as Blender's
    /// Mapping node (scale, then rotate, then translate, in UV space with v up) with the
    /// scale inverted and the rotation negated, which is how Blender reads and writes it;
    /// the rotation is in degrees, as FBX has it (Blender writes radians there). In glTF
    /// space (v down): `uv' = R(-θ)·S·uv + b`.
    fn uv_transform(&mut self, t: &Object<'a>) -> Option<Value> {
        let s = self.s;
        let tr = s.vec3(t, "Translation", [0.0; 3]);
        let sc = s.vec3(t, "Scaling", [1.0; 3]);
        let ro = s.vec3(t, "Rotation", [0.0; 3]);
        if tr == [0.0; 3] && sc == [1.0; 3] && ro == [0.0; 3] {
            return None;
        }
        if s.i64(t, "UVSwap", 0) != 0 {
            self.w
                .add(format!("texture {:?}: UV swap is ignored", t.name));
        }
        let inv = |v: f64| if v == 0.0 { 1.0 } else { 1.0 / v };
        let (su, sv) = (inv(sc[0]), inv(sc[1]));
        let th = -ro[2].to_radians();
        let b = [tr[0] - th.sin() * sv, 1.0 - tr[1] - th.cos() * sv];
        let vals = [b[0], b[1], su, sv, th];
        if vals.iter().any(|v| !v.is_finite()) {
            self.w.add(format!(
                "texture {:?}: its UV transform is not finite and is ignored",
                t.name
            ));
            return None;
        }
        Some(json!({"offset": [b[0], b[1]], "rotation": th, "scale": [su, sv]}))
    }

    fn texture(&mut self, t: &Object<'a>) -> Result<Option<usize>> {
        if let Some(&i) = self.texture_of.get(&t.id) {
            return Ok(i);
        }
        let s = self.s;
        let video = s
            .children_of(t.id, Some("Video"))
            .into_iter()
            .next()
            .map(|(v, _)| v);
        let mut bytes = video.and_then(|v| video_content(v.node));
        if bytes.is_none() {
            // A file beside the FBX: its relative name, else its base name. Absolute
            // paths and `..` are refused (the resolver confines reads to the folder).
            let mut names: Vec<String> = Vec::new();
            for o in [Some(t), video].into_iter().flatten() {
                for key in ["RelativeFilename", "FileName", "Filename"] {
                    if let Some(v) = o
                        .node
                        .child(key)
                        .and_then(|c| c.prop(0))
                        .and_then(Prop::as_str)
                    {
                        names.push(v.to_string());
                    }
                }
                if let Some(p) = o.props.get("Path").and_then(super::scene::Property::str) {
                    names.push(p.to_string());
                }
            }
            let mut tries: Vec<String> = Vec::new();
            for n in &names {
                let n = n.replace('\\', "/");
                if !n.is_empty() && !tries.contains(&n) {
                    tries.push(n.clone());
                }
                if let Some(base) = n.rsplit('/').next().filter(|b| !b.is_empty())
                    && !tries.iter().any(|x| x == base)
                {
                    tries.push(base.to_string());
                }
            }
            if let Some(resolve) = self.resolve {
                for n in &tries {
                    if let Ok(b) = resolve(n) {
                        bytes = Some(b);
                        break;
                    }
                }
            }
            if bytes.is_none() {
                self.w.add(format!(
                    "texture {:?}: not embedded and not found beside the file ({}); its material's colour is used",
                    t.name,
                    tries.first().map_or("no file name", String::as_str)
                ));
            }
        }
        let image = match bytes {
            Some(b) => self.image(&t.name, b)?,
            None => None,
        };
        let out = image.map(|img| {
            let wrap = |name: &str| if s.i64(t, name, 0) == 1 { 33071 } else { 10497 };
            self.textures.push(json!({
                "source": img,
                "sampler": Self::sampler_spec(wrap("WrapModeU"), wrap("WrapModeV")),
            }));
            self.textures.len() - 1
        });
        self.texture_of.insert(t.id, out);
        Ok(out)
    }

    fn sampler_spec(wrap_s: i64, wrap_t: i64) -> Value {
        // Samplers are written in `finish`, one per distinct pair.
        json!({"wrapS": wrap_s, "wrapT": wrap_t})
    }

    /// An image: PNG and JPEG as they are; TGA and BMP (common in game pipelines)
    /// re-encoded as PNG. Deduplicated by content.
    fn image(&mut self, name: &str, bytes: Vec<u8>) -> Result<Option<usize>> {
        if let Some(&i) = self.image_of.get(&bytes) {
            return Ok(Some(i));
        }
        let (data, mime) = if bytes.starts_with(b"\x89PNG") {
            (bytes.clone(), "image/png")
        } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
            (bytes.clone(), "image/jpeg")
        } else {
            let fmt = if bytes.starts_with(b"BM") {
                Some(image::ImageFormat::Bmp)
            } else if name.to_ascii_lowercase().ends_with(".tga") || looks_like_tga(&bytes) {
                Some(image::ImageFormat::Tga)
            } else {
                None
            };
            let decoded = fmt.and_then(|f| {
                let r = image::ImageReader::with_format(std::io::Cursor::new(&bytes), f);
                let (w, h) = r.into_dimensions().ok()?;
                if u64::from(w) * u64::from(h) > 4096 * 4096 {
                    return None;
                }
                image::load_from_memory_with_format(&bytes, f).ok()
            });
            let Some(img) = decoded else {
                self.w.add(format!(
                    "texture {name:?}: not a PNG, JPEG, TGA or BMP image (or too large); its material's colour is used"
                ));
                return Ok(None);
            };
            let mut png = Vec::new();
            img.to_rgba8()
                .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
                .map_err(|e| bad(format!("texture {name:?}: {e}")))?;
            (png, "image/png")
        };
        if self.images.len() >= MAX_IMAGES {
            return Err(Error::too_large(format!(
                "FBX: more than {MAX_IMAGES} images"
            )));
        }
        let view = self.b.view(&data, None);
        self.images
            .push(json!({"bufferView": view, "mimeType": mime, "name": name}));
        let i = self.images.len() - 1;
        self.image_of.insert(bytes, i);
        Ok(Some(i))
    }

    // --- Cameras and lights -----------------------------------------------------------

    fn attributes(&mut self) {
        let s = self.s;
        for ni in 0..self.nodes.len() {
            let model = s.object(self.nodes[ni].model).expect("model");
            for (attr, _) in s.children_of(model.id, Some("NodeAttribute")) {
                match attr.sub.as_str() {
                    "Camera" => self.camera(ni, attr),
                    "Light" => self.light(ni, attr),
                    _ => {}
                }
            }
        }
    }

    /// The rotation (glTF space) that turns a glTF camera or light (looking down −Z, +Y
    /// up) to look down `fwd` with `up` up, both FBX local axes.
    fn fix_up(&self, fwd: [f64; 3], up: [f64; 3]) -> Value {
        let f = self.space.axes.vector(fwd);
        let u = self.space.axes.vector(up);
        let z = f.map(|v| -v);
        let x = [
            u[1] * z[2] - u[2] * z[1],
            u[2] * z[0] - u[0] * z[2],
            u[0] * z[1] - u[1] * z[0],
        ];
        json!(rows_to_quat(&[x, u, z]).map(|v| v as f32))
    }

    fn camera(&mut self, ni: usize, attr: &Object<'a>) {
        let s = self.s;
        let ortho = s.i64(attr, "CameraProjectionType", 0) == 1;
        // The picture's aspect (render resolution), else the film's.
        let film_w = s.f64(attr, "FilmWidth", 0.816);
        let film_h = s.f64(attr, "FilmHeight", 0.612);
        let film_aspect = if film_h > 0.0 {
            film_w / film_h
        } else {
            4.0 / 3.0
        };
        let aw = s.f64(attr, "AspectWidth", 0.0);
        let ah = s.f64(attr, "AspectHeight", 0.0);
        let aspect = if aw > 0.0 && ah > 0.0 {
            aw / ah
        } else {
            s.f64(attr, "FilmAspectRatio", film_aspect)
        };
        let aspect = if aspect.is_finite() && aspect > 0.01 {
            aspect
        } else {
            16.0 / 9.0
        };
        let tan_half = |deg: f64| (deg.clamp(0.01, 179.0) / 2.0).to_radians().tan();
        // Tangents of the half angles across and up the film gate.
        let focal = s.f64(attr, "FocalLength", 35.0).max(1e-3);
        let (tx, ty) = match s.i64(attr, "ApertureMode", 2) {
            0 => (
                tan_half(s.f64(attr, "FieldOfViewX", 40.0)),
                tan_half(s.f64(attr, "FieldOfViewY", 40.0)),
            ),
            1 => {
                let t = tan_half(s.f64(attr, "FieldOfView", 40.0));
                (t, t / film_aspect)
            }
            // Unreal computes the focal length for its camera's horizontal field of
            // view against the film's height (Maya's 0.612 in), so in its files that
            // angle runs across the picture. (UE 5.8: a 60° camera at 16:9 is written
            // as 13.46 mm on a 1.088 × 0.612 in film; its glTF has the 36° vertical.)
            3 if self.unreal => {
                let t = film_h * 25.4 / 2.0 / focal;
                (t, t / film_aspect)
            }
            3 => (film_w * 25.4 / 2.0 / focal, film_h * 25.4 / 2.0 / focal),
            _ => {
                let t = tan_half(s.f64(attr, "FieldOfView", 40.0));
                (t * film_aspect, t)
            }
        };
        // Fit the gate to the picture (`GateFit`): horizontal keeps the width, vertical
        // the height; fill and overscan pick by aspect.
        let horizontal = match s.i64(attr, "GateFit", 0) {
            2 => true,
            1 => false,
            3 => aspect > film_aspect,
            4 => aspect < film_aspect,
            _ => false,
        };
        let tan_y = if horizontal { tx / aspect } else { ty };
        let yfov = 2.0 * tan_y.atan();
        let unit = self
            .space
            .m
            .m
            .iter()
            .take(3)
            .map(|r| (r[0] * r[0] + r[1] * r[1] + r[2] * r[2]).sqrt())
            .fold(0.0, f64::max);
        let near = (s.f64(attr, "NearPlane", 10.0) * unit).max(1e-4);
        let far = (s.f64(attr, "FarPlane", 4000.0) * unit).max(near * 2.0);
        let cam = if ortho {
            let half = s.f64(attr, "OrthoZoom", 1.0).max(1e-3) * unit;
            json!({"type": "orthographic", "name": attr.name, "orthographic": {"xmag": half * aspect, "ymag": half, "znear": near, "zfar": far}})
        } else {
            json!({"type": "perspective", "name": attr.name, "perspective": {"yfov": yfov, "aspectRatio": aspect, "znear": near, "zfar": far}})
        };
        self.cameras.push(cam);
        let ci = self.cameras.len() - 1;
        // FBX cameras look down their +X, +Y up.
        let r = self.fix_up([1.0, 0.0, 0.0], [0.0, 1.0, 0.0]);
        let name = self.nodes[ni].name.clone();
        // Named as its node: the room importer names views after camera nodes.
        self.nodes[ni]
            .attach
            .push(json!({"name": name, "rotation": r, "camera": ci}));
    }

    fn light(&mut self, ni: usize, attr: &Object<'a>) {
        let s = self.s;
        let ty = match s.i64(attr, "LightType", 0) {
            0 => "point",
            1 => "directional",
            2 => "spot",
            3 => {
                self.w.add(format!(
                    "light {:?}: an area light becomes a point light",
                    attr.name
                ));
                "point"
            }
            _ => {
                self.w
                    .add(format!("light {:?}: a volume light is left out", attr.name));
                return;
            }
        };
        let c = s.vec3(attr, "Color", [1.0; 3]).map(|v| v.clamp(0.0, 1e6));
        let intensity = s.f64(attr, "Intensity", 100.0) / 100.0;
        let mut l =
            json!({"type": ty, "name": attr.name, "color": c, "intensity": intensity.max(0.0)});
        if ty == "spot" {
            // Full cone angles in degrees; glTF wants half angles in radians.
            let outer = (s.f64(attr, "OuterAngle", 45.0) / 2.0)
                .to_radians()
                .clamp(1e-3, std::f64::consts::FRAC_PI_2);
            let inner = (s.f64(attr, "InnerAngle", 0.0) / 2.0)
                .to_radians()
                .clamp(0.0, outer * 0.999);
            l["spot"] = json!({"innerConeAngle": inner, "outerConeAngle": outer});
        }
        self.lights.push(l);
        let li = self.lights.len() - 1;
        // FBX lights shine down their −Y (Blender's exporter turns its −Z lights so).
        let r = self.fix_up([0.0, -1.0, 0.0], [0.0, 0.0, -1.0]);
        let name = self.nodes[ni].name.clone();
        self.nodes[ni].attach.push(json!({
            "name": name,
            "rotation": r,
            "extensions": {"KHR_lights_punctual": {"light": li}},
        }));
    }

    // --- Animation ------------------------------------------------------------------------

    /// Bake every animation stack of `s` (this file, or another holding animations for
    /// this file's models by name) at the cel rate.
    fn animations_of<'b>(
        &mut self,
        s: &Scene<'b>,
        sp: &Space,
        extra: bool,
        file_name: &str,
    ) -> Result<()> {
        let stacks: Vec<&Object<'b>> = s
            .objects
            .iter()
            .filter(|o| o.kind == "AnimationStack")
            .collect();
        if stacks.len() > MAX_RAW_STACKS {
            return Err(Error::too_large(format!(
                "FBX: more than {MAX_RAW_STACKS} animation stacks"
            )));
        }
        // Stacks of one name are one animation: Blender's "all actions" export writes a
        // stack per object and action ("Cube|Spin", "Lid|Spin"), each animating only
        // that object.
        let mut groups: Vec<(String, Vec<&Object<'b>>)> = Vec::new();
        for st in stacks {
            let name = stack_name(&st.name);
            match groups.iter_mut().find(|(n, _)| *n == name) {
                Some((_, g)) => g.push(st),
                None => groups.push((name, vec![st])),
            }
        }
        // Unreal names every sequence's stack "Unreal Take": one per file, named by it.
        if let [(name, _)] = groups.as_mut_slice()
            && name == UNREAL_TAKE
            && !file_name.trim().is_empty()
        {
            *name = file_name.trim().to_string();
        }
        if groups.len() > MAX_STACKS {
            return Err(Error::too_large(format!(
                "FBX: more than {MAX_STACKS} animations"
            )));
        }
        // Target nodes: by object (this file) or by name (another file).
        let by_name: HashMap<String, usize> = if extra {
            let mut m = HashMap::new();
            for (i, n) in self.nodes.iter().enumerate() {
                m.entry(bare(&n.name).to_string()).or_insert(i);
            }
            m
        } else {
            HashMap::new()
        };
        let target = |o: &Object<'b>| -> Option<usize> {
            if extra {
                by_name.get(bare(&o.name)).copied()
            } else {
                self.node_of.get(&o.id).copied()
            }
        };
        let mut unmatched = 0usize;
        for (name, group) in groups {
            let layers: Vec<(i64, &Object<'b>)> = group
                .iter()
                .flat_map(|st| {
                    s.children_of(st.id, Some("AnimationLayer"))
                        .into_iter()
                        .map(|(o, _)| (st.id, o))
                })
                .collect();
            // model id → property → [curve per axis] and curve node defaults.
            type Channels<'o> = HashMap<&'o str, ([Option<Curve>; 3], [Option<f64>; 3])>;
            let mut per_model: BTreeMap<i64, Channels<'b>> = BTreeMap::new();
            let mut layers_used: HashMap<i64, usize> = HashMap::new();
            for &(stack_id, layer) in &layers {
                let mut used = false;
                for (cn, _) in s.children_of(layer.id, Some("AnimationCurveNode")) {
                    for (model, prop) in s.parents_of(cn.id, Some("Model")) {
                        let Some(prop) = prop else { continue };
                        if !matches!(prop, "Lcl Translation" | "Lcl Rotation" | "Lcl Scaling") {
                            continue;
                        }
                        let entry = per_model.entry(model.id).or_default();
                        if entry.contains_key(prop) {
                            continue; // the first layer wins
                        }
                        let mut curves: [Option<Curve>; 3] = [None, None, None];
                        let mut defaults = [None; 3];
                        for (k, axis) in ["d|X", "d|Y", "d|Z"].iter().enumerate() {
                            defaults[k] = cn.props.get(axis).and_then(super::scene::Property::f64);
                        }
                        for (c, p) in s.children_of(cn.id, Some("AnimationCurve")) {
                            let k = match p {
                                Some("d|X") => 0,
                                Some("d|Y") => 1,
                                Some("d|Z") => 2,
                                _ => continue,
                            };
                            let curve = Curve::read(c.node, MAX_KEYS)?;
                            self.keys = self.keys.saturating_add(curve.times.len());
                            if self.keys > MAX_KEYS {
                                return Err(Error::too_large(format!(
                                    "FBX: more than {MAX_KEYS} animation keys"
                                )));
                            }
                            curves[k] = Some(curve);
                        }
                        entry.insert(prop, (curves, defaults));
                        used = true;
                    }
                }
                if used {
                    *layers_used.entry(stack_id).or_default() += 1;
                }
            }
            if layers_used.values().any(|&n| n > 1) {
                self.w.add("animation layers beyond the first are not blended: each property is taken from the first layer that animates it");
            }
            // Drop models we cannot place.
            let animated: Vec<(i64, usize)> = per_model
                .keys()
                .filter_map(|&id| {
                    let o = s.object(id)?;
                    let t = target(o);
                    if t.is_none() {
                        unmatched += 1;
                    }
                    Some((id, t?))
                })
                .collect();
            if animated.is_empty() {
                continue;
            }
            // The time span: the stack's, else its keys'.
            // Over the group: the earliest start and the latest stop.
            let ktime = |prop: &str| {
                let vs = group.iter().filter_map(|st| {
                    s.prop(st, prop)
                        .and_then(super::scene::Property::i64)
                        .map(|v| v as f64 / super::scene::KTIME_PER_SECOND)
                });
                if prop.ends_with("Start") {
                    vs.reduce(f64::min)
                } else {
                    vs.reduce(f64::max)
                }
            };
            let (mut k0, mut k1) = (f64::INFINITY, f64::NEG_INFINITY);
            for ch in per_model.values() {
                for (curves, _) in ch.values() {
                    for c in curves.iter().flatten() {
                        if let (Some(a), Some(b)) = (c.times.first(), c.times.last()) {
                            k0 = k0.min(*a);
                            k1 = k1.max(*b);
                        }
                    }
                }
            }
            let (t0, t1) = match (ktime("LocalStart"), ktime("LocalStop")) {
                (Some(a), Some(b)) if b > a => (a, b),
                _ => match (ktime("ReferenceStart"), ktime("ReferenceStop")) {
                    (Some(a), Some(b)) if b > a => (a, b),
                    _ if k1 >= k0 => (k0, k1),
                    _ => (0.0, 0.0),
                },
            };
            let mut n = ((t1 - t0) * self.opts.fps).round().clamp(0.0, 1e9) as usize + 1;
            if n > MAX_STACK_SAMPLES {
                self.w
                    .add(format!("{name}: cut to {} cels", MAX_STACK_SAMPLES - 1));
                n = MAX_STACK_SAMPLES;
            }
            self.baked = self.baked.saturating_add(n.saturating_mul(animated.len()));
            if self.baked > MAX_BAKED {
                return Err(Error::too_large(format!(
                    "FBX: {} animated models over these stacks' cels are too many transforms (at most {MAX_BAKED})",
                    animated.len()
                )));
            }
            let times: Vec<[f32; 1]> = (0..n)
                .map(|k| [(k as f64 / self.opts.fps) as f32])
                .collect();
            let time_acc = self.b.floats(&times, None, true);
            let mut channels = Vec::new();
            let mut samplers = Vec::new();
            for (id, node) in animated {
                let o = s.object(id).expect("model");
                let base = s.local(o);
                let ch = &per_model[&id];
                // The parent (for Rrs inheritance): its own scale, static here.
                let parent_obj =
                    s.up.get(&id)
                        .and_then(|ls| ls.iter().find(|l| l.property.is_none() && l.parent != 0))
                        .and_then(|l| s.object(l.parent))
                        .filter(|p| p.kind == "Model");
                let value = |prop: &str, k: usize, t: f64, rest: f64| -> f64 {
                    match ch.get(prop) {
                        Some((curves, defaults)) => match &curves[k] {
                            Some(c) => c.eval(t),
                            None => defaults[k].unwrap_or(rest),
                        },
                        None => rest,
                    }
                };
                let mut tr = Vec::with_capacity(n);
                let mut rot: Vec<[f32; 4]> = Vec::with_capacity(n);
                let mut sc = Vec::with_capacity(n);
                let mut prev: Option<[f64; 4]> = None;
                for k in 0..n {
                    let t = t0 + k as f64 / self.opts.fps;
                    let mut l = base;
                    for a in 0..3 {
                        l.t[a] = value("Lcl Translation", a, t, base.t[a]);
                        l.r[a] = value("Lcl Rotation", a, t, base.r[a]);
                        l.s[a] = value("Lcl Scaling", a, t, base.s[a]);
                    }
                    let m = Self::local_matrix(s, &l, parent_obj, None);
                    let x = sp.conj(&m);
                    let mut trs = trs_or_nearest(&x);
                    if let Some(p) = prev
                        && p.iter().zip(&trs.r).map(|(a, b)| a * b).sum::<f64>() < 0.0
                    {
                        trs.r = trs.r.map(|v| -v);
                    }
                    prev = Some(trs.r);
                    tr.push(trs.t.map(|v| v as f32));
                    rot.push(trs.r.map(|v| v as f32));
                    sc.push(trs.s.map(|v| v as f32));
                }
                if tr
                    .iter()
                    .flatten()
                    .chain(rot.iter().flatten())
                    .chain(sc.iter().flatten())
                    .any(|v| !v.is_finite())
                {
                    return Err(bad(format!(
                        "{name}: {} animates to a transform that is not finite",
                        o.name
                    )));
                }
                for (path, acc) in [
                    ("translation", self.b.floats(&tr, None, false)),
                    ("rotation", self.b.floats(&rot, None, false)),
                    ("scale", self.b.floats(&sc, None, false)),
                ] {
                    samplers
                        .push(json!({"input": time_acc, "output": acc, "interpolation": "LINEAR"}));
                    channels.push(json!({"sampler": samplers.len() - 1, "target": {"node": node, "path": path}}));
                }
            }
            let mut a = json!({"name": name, "channels": channels, "samplers": samplers});
            let mut extras = Map::new();
            for st in &group {
                for (k, v) in user_extras(&st.props) {
                    extras.entry(k).or_insert(v);
                }
            }
            if !extras.is_empty() {
                a["extras"] = Value::Object(extras);
            }
            self.animations.push(a);
        }
        if unmatched > 0 {
            self.w.add(format!(
                "{unmatched} animated model(s) of an animation file match no model of this file by name and are left out"
            ));
        }
        Ok(())
    }

    // --- Output ---------------------------------------------------------------------------

    fn finish(mut self, roots: Vec<usize>) -> Result<Converted> {
        let mut nodes: Vec<Value> = Vec::with_capacity(self.nodes.len());
        let mut extra: Vec<Value> = Vec::new();
        let base = self.nodes.len();
        for n in &self.nodes {
            let mut v = json!({"name": n.name});
            let trs = n.rest.to_trs();
            match trs {
                Some(t) => {
                    let (tt, rr, ss) = trs_json(&t);
                    v["translation"] = tt;
                    v["rotation"] = rr;
                    v["scale"] = ss;
                }
                None => v["matrix"] = json!(col_major(&n.rest)),
            }
            let mut children: Vec<usize> = n.children.clone();
            for a in &n.attach {
                children.push(base + extra.len());
                extra.push(a.clone());
            }
            if !children.is_empty() {
                v["children"] = json!(children);
            }
            if let Some(m) = n.mesh {
                v["mesh"] = json!(m);
            }
            if let Some(s) = n.skin {
                v["skin"] = json!(s);
            }
            if !n.extras.is_empty() {
                v["extras"] = Value::Object(n.extras.clone());
            }
            nodes.push(v);
        }
        nodes.extend(extra);
        // Roots: those still without a parent (skinned meshes may have moved).
        let roots: Vec<usize> = roots
            .into_iter()
            .filter(|&r| self.nodes[r].parent.is_none())
            .collect();
        // Samplers: one per distinct wrap pair.
        let mut samplers: Vec<Value> = Vec::new();
        for t in &mut self.textures {
            let s = t["sampler"].take();
            let i = match samplers.iter().position(|x| *x == s) {
                Some(i) => i,
                None => {
                    samplers.push(s);
                    samplers.len() - 1
                }
            };
            t["sampler"] = json!(i);
        }
        let mut doc = json!({
            "asset": {"version": "2.0", "generator": "3dmm-rs FBX reader"},
            "scene": 0,
            "scenes": [{"nodes": roots}],
            "nodes": nodes,
        });
        let put = |doc: &mut Value, k: &str, v: Vec<Value>| {
            if !v.is_empty() {
                doc[k] = json!(v);
            }
        };
        put(&mut doc, "meshes", self.meshes);
        put(&mut doc, "materials", self.materials);
        put(&mut doc, "textures", self.textures);
        put(&mut doc, "samplers", samplers);
        put(&mut doc, "images", self.images);
        put(&mut doc, "skins", self.skins);
        put(&mut doc, "cameras", self.cameras);
        put(&mut doc, "animations", self.animations);
        let mut used = Vec::new();
        if !self.lights.is_empty() {
            doc["extensions"] = json!({"KHR_lights_punctual": {"lights": self.lights}});
            used.push("KHR_lights_punctual");
        }
        if self.texture_transforms {
            used.push("KHR_texture_transform");
        }
        if !used.is_empty() {
            doc["extensionsUsed"] = json!(used);
        }
        let glb = self.b.finish(doc).map_err(bad)?;
        Ok(Converted {
            glb,
            warnings: self.w.0,
        })
    }
}

struct SkinOut {
    joints: Vec<usize>,
    ibms: Vec<[f32; 16]>,
    weights: Vec<([u16; 8], [f32; 8])>,
}

/// A name without its namespace (`Character1:Hips` → `Hips`).
fn bare(name: &str) -> &str {
    name.rsplit(':').next().unwrap_or(name)
}

/// A stack's action name: Blender writes `Object|Action`.
fn stack_name(name: &str) -> String {
    let n = name.rsplit('|').next().unwrap_or(name).trim();
    if n.is_empty() {
        name.to_string()
    } else {
        n.to_string()
    }
}

/// Embedded media (`Content`: raw bytes, or base64 in ASCII files).
fn video_content(n: &super::tree::Node) -> Option<Vec<u8>> {
    let c = n.child("Content")?;
    let mut raw = Vec::new();
    let mut text = String::new();
    for p in &c.props {
        match p {
            Prop::Raw(r) => raw.extend_from_slice(r),
            Prop::Str(s) => text.push_str(s),
            _ => {}
        }
    }
    if raw.is_empty() && !text.is_empty() {
        raw = base64_decode(&text)?;
    }
    (!raw.is_empty()).then_some(raw)
}

fn base64_decode(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let mut acc = 0u32;
    let mut bits = 0;
    for c in s.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' | b'\n' | b'\r' | b' ' => continue,
            _ => return None,
        };
        acc = (acc << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}

fn looks_like_tga(b: &[u8]) -> bool {
    // No magic: colour map type 0/1 and an image type TGA defines.
    b.len() > 18 && b[1] <= 1 && matches!(b[2], 1 | 2 | 3 | 9 | 10 | 11)
}

/// A layer element (normals, UVs): its values and how they map to corners.
struct Layer {
    values: Vec<f64>,
    index: Option<Vec<i64>>,
    mapping: Mapping,
    width: usize,
}

#[derive(Clone, Copy, PartialEq)]
enum Mapping {
    PolygonVertex,
    Vertex,
    Polygon,
    AllSame,
}

fn layer(n: &super::tree::Node, element: &str, values: &str, width: usize) -> Option<Layer> {
    let l = n.children_named(element).next()?;
    let s = |k: &str| {
        l.child(k)
            .and_then(|c| c.prop(0))
            .and_then(Prop::as_str)
            .unwrap_or("")
    };
    let mapping = match s("MappingInformationType") {
        "ByPolygonVertex" => Mapping::PolygonVertex,
        "ByVertice" | "ByVertex" | "ByControlPoint" => Mapping::Vertex,
        "ByPolygon" => Mapping::Polygon,
        "AllSame" => Mapping::AllSame,
        _ => return None,
    };
    let vals = l
        .child(values)
        .and_then(|c| c.prop(0))
        .and_then(Prop::to_f64s)?;
    let index_name = format!(
        "{}Index",
        if values == "Normals" {
            "Normals"
        } else {
            values
        }
    );
    let index = match s("ReferenceInformationType") {
        "IndexToDirect" | "Index" => Some(
            l.child(&index_name)
                .and_then(|c| c.prop(0))
                .and_then(Prop::to_i64s)
                .unwrap_or_default(),
        ),
        _ => None,
    };
    Some(Layer {
        values: vals,
        index,
        mapping,
        width,
    })
}

impl Layer {
    /// The value at polygon corner `c` (control point `cp`, polygon `pi`).
    fn get(&self, c: usize, cp: usize, pi: usize) -> Option<[f64; 3]> {
        let i = match self.mapping {
            Mapping::PolygonVertex => c,
            Mapping::Vertex => cp,
            Mapping::Polygon => pi,
            Mapping::AllSame => 0,
        };
        let i = match &self.index {
            Some(ix) => usize::try_from(*ix.get(i)?).ok()?,
            None => i,
        };
        let v = self
            .values
            .get(i * self.width..i * self.width + self.width)?;
        if v.iter().any(|x| !x.is_finite()) {
            return None;
        }
        let mut out = [0.0; 3];
        out[..self.width].copy_from_slice(v);
        Some(out)
    }
}

/// Triangulate a polygon (≥ 4 corners) by ear clipping in the plane of its Newell
/// normal; falls back to a fan for degenerate polygons. Triangles keep the polygon's
/// winding.
fn ear_clip(p: &[[f64; 3]]) -> Vec<[usize; 3]> {
    let n = p.len();
    let fan = || (2..n).map(|k| [0, k - 1, k]).collect::<Vec<_>>();
    let mut nrm = [0.0; 3];
    for i in 0..n {
        let (a, b) = (p[i], p[(i + 1) % n]);
        nrm[0] += (a[1] - b[1]) * (a[2] + b[2]);
        nrm[1] += (a[2] - b[2]) * (a[0] + b[0]);
        nrm[2] += (a[0] - b[0]) * (a[1] + b[1]);
    }
    let len = (nrm[0] * nrm[0] + nrm[1] * nrm[1] + nrm[2] * nrm[2]).sqrt();
    if len.is_nan() || len <= 1e-20 {
        return fan();
    }
    // Project to 2D on the two axes other than the normal's largest.
    let ax = (0..3)
        .max_by(|&a, &b| nrm[a].abs().total_cmp(&nrm[b].abs()))
        .unwrap_or(2);
    let (u, v) = match ax {
        0 => (1, 2),
        1 => (2, 0),
        _ => (0, 1),
    };
    let flip = nrm[ax] < 0.0;
    let q: Vec<[f64; 2]> = p
        .iter()
        .map(|c| if flip { [c[v], c[u]] } else { [c[u], c[v]] })
        .collect();
    let cross = |a: [f64; 2], b: [f64; 2], c: [f64; 2]| {
        (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
    };
    let inside = |pt: [f64; 2], a: [f64; 2], b: [f64; 2], c: [f64; 2]| {
        cross(a, b, pt) >= 0.0 && cross(b, c, pt) >= 0.0 && cross(c, a, pt) >= 0.0
    };
    let mut idx: Vec<usize> = (0..n).collect();
    let mut out = Vec::with_capacity(n - 2);
    let mut guard = 0;
    while idx.len() > 3 && guard < n * n {
        guard += 1;
        let m = idx.len();
        let mut clipped = false;
        // Ears from the second corner on, so a convex polygon comes out as the fan
        // from its first corner (what other triangulators do with quads).
        for i in (1..=m).map(|i| i % m) {
            let (a, b, c) = (idx[(i + m - 1) % m], idx[i], idx[(i + 1) % m]);
            if cross(q[a], q[b], q[c]) <= 0.0 {
                continue;
            }
            let blocked = idx
                .iter()
                .any(|&k| k != a && k != b && k != c && inside(q[k], q[a], q[b], q[c]));
            if blocked {
                continue;
            }
            out.push([a, b, c]);
            idx.remove(i);
            clipped = true;
            break;
        }
        if !clipped {
            return fan();
        }
    }
    if idx.len() == 3 {
        out.push([idx[0], idx[1], idx[2]]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ear_clipping_handles_concave_polygons() {
        // An L shape, counter-clockwise in XY.
        let p = [
            [0.0, 0.0, 0.0],
            [2.0, 0.0, 0.0],
            [2.0, 1.0, 0.0],
            [1.0, 1.0, 0.0],
            [1.0, 2.0, 0.0],
            [0.0, 2.0, 0.0],
        ];
        let t = ear_clip(&p);
        assert_eq!(t.len(), 4);
        // Every triangle winds counter-clockwise and the areas add up to 3.
        let mut area = 0.0;
        for [a, b, c] in t {
            let cr = (p[b][0] - p[a][0]) * (p[c][1] - p[a][1])
                - (p[b][1] - p[a][1]) * (p[c][0] - p[a][0]);
            assert!(cr > 0.0);
            area += cr / 2.0;
        }
        assert!((area - 3.0).abs() < 1e-12);
    }

    #[test]
    fn helper_names() {
        assert!(is_unreal_helper("UCX_Crate_00"));
        assert!(is_unreal_helper("ucx_crate"));
        assert!(is_unreal_helper("SOCKET_hand_r"));
        assert!(is_unreal_helper("ns:UBX_Box"));
        assert!(!is_unreal_helper("Crate"));
        assert!(!is_unreal_helper("UCXCrate"));
        // Not a char boundary at the prefix length: no panic.
        assert!(!is_unreal_helper("Mod\u{c6c5}\u{bc}air"));
        assert!(!is_unreal_helper("é"));
    }

    #[test]
    fn stack_names_drop_the_object() {
        assert_eq!(stack_name("Armature|Walk"), "Walk");
        assert_eq!(stack_name("Take 001"), "Take 001");
    }
}
