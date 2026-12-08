//! An FBX scene as a glTF 2.0 document (`.glb` bytes), which the glTF actor and room
//! importers then read: the FBX side only has to get the scene right in glTF's terms
//! (metres, +Y up, +Z front, TRS nodes, skins with inverse bind matrices, sampled
//! animations, cameras and `KHR_lights_punctual`). See `docs/formats/fbx.md`.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;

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

fn too_many_corners() -> Error {
    Error::too_large(format!("FBX: more than {MAX_CORNERS} polygon corners"))
}

/// Most models (glTF nodes) in a file.
const MAX_MODELS: usize = 65_536;
/// Most polygon corners of all geometry together.
const MAX_CORNERS: usize = 8 << 20;
/// Most vertices written (after splitting by normal and UV).
const MAX_VERTICES: usize = 4 << 20;
/// Polygons with more corners are not ear-clipped: fanned when convex, else left out.
const MAX_EAR_CLIP: usize = 1_024;
/// Point-in-triangle tests ear clipping may do in all.
const MAX_EAR_WORK: usize = 1 << 30;
/// Skin data read in all, over every skin and every mesh instance: each cluster's
/// `Indexes` and `Weights` entries and matrix elements, and each skinned instance's
/// control points.
const MAX_SKIN_ENTRIES: usize = 16 << 20;
/// Control points of all geometry together (each geometry's read once).
const MAX_CONTROL_POINTS: usize = 8 << 20;
/// Connections visited in all by the walks over a model's, geometry's or skin's
/// children.
const MAX_LINK_WORK: usize = 64 << 20;
/// Node transforms evaluated in all while sampling animations (cels × nodes).
const MAX_ANIM_EVAL: usize = 16 << 20;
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
    /// Keep models named as Unreal's collision hulls and sockets (`UCX_`, `UBX_`, `USP_`,
    /// `UCP_`, `SOCKET_`); by default they and their children are left out.
    pub keep_helpers: bool,
}

impl Default for ConvertOptions {
    fn default() -> Self {
        ConvertOptions {
            fps: crate::CELS_PER_SECOND,
            limits: Limits::default(),
            keep_helpers: false,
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
        blender: scene
            .application()
            .is_some_and(|a| a.starts_with("Blender")),
        images: Vec::new(),
        image_of: HashMap::new(),
        video_image: HashMap::new(),
        file_image: HashMap::new(),
        bind_pose: bind_pose(&scene),
        meshes: Vec::new(),
        skins: Vec::new(),
        cameras: Vec::new(),
        lights: Vec::new(),
        animations: Vec::new(),
        baked: 0,
        corners: 0,
        vertices: 0,
        keys: 0,
        skin_entries: 0,
        ear_work: 0,
        control_points: 0,
        link_work: 0,
        anim_eval: 0,
        geo_data: HashMap::new(),
        cluster_bone: HashMap::new(),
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
    /// The model's transform inputs at rest (FBX space).
    local: Local,
    /// The FBX parent (the node tree's parent, before skinned meshes move).
    fbx_parent: Option<usize>,
    /// World transform at rest (FBX space), as the inheritance type has it.
    world: Xf,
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
    /// Written by Blender (texture rotations in radians, see `uv_transform`).
    blender: bool,
    images: Vec<Value>,
    /// Images by content; `None` for content that does not decode (not tried again).
    image_of: HashMap<Vec<u8>, Option<usize>>,
    /// Images by `Video` object, and by file name beside the FBX: each read once.
    video_image: HashMap<i64, Option<usize>>,
    file_image: HashMap<String, Option<usize>>,
    /// `BindPose` matrices by model id (FBX space, world), read once.
    bind_pose: HashMap<i64, Xf>,
    meshes: Vec<Value>,
    skins: Vec<Value>,
    cameras: Vec<Value>,
    lights: Vec<Value>,
    animations: Vec<Value>,
    baked: usize,
    corners: usize,
    vertices: usize,
    keys: usize,
    skin_entries: usize,
    ear_work: usize,
    control_points: usize,
    link_work: usize,
    anim_eval: usize,
    /// Geometry arrays by object id, read once however many models use them.
    geo_data: HashMap<i64, Rc<GeoData>>,
    /// The bone (glTF node) of each skin cluster, found once.
    cluster_bone: HashMap<i64, Option<(i64, usize)>>,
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

/// The linear part of a transform (no translation).
fn linear(x: &Xf) -> Xf {
    Xf {
        m: [x.m[0], x.m[1], x.m[2], [0.0; 3]],
    }
}

fn transpose3(x: &Xf) -> Xf {
    let m = &x.m;
    Xf {
        m: [
            [m[0][0], m[1][0], m[2][0]],
            [m[0][1], m[1][1], m[2][1]],
            [m[0][2], m[1][2], m[2][2]],
            [0.0; 3],
        ],
    }
}

/// Is a linear part a uniform scale (within rounding)?
fn is_uniform_scale(x: &Xf) -> bool {
    let k = x.m[0][0];
    let tol = 1e-12 * k.abs().max(1.0);
    (0..3).all(|r| (0..3).all(|c| (x.m[r][c] - if r == c { k } else { 0.0 }).abs() <= tol))
}

/// A model's local transform relative to its parent's world, and its own world linear
/// part (both FBX space), by its inheritance type, as the FBX SDK's
/// `CalculateGlobalTransform` evaluates them (column vectors, `PR`/`PS` the rotation
/// and scale-shear of the parent's world, `Lr` = `Rpre·R·Rpost⁻¹` and `Ls` the child's):
///
/// * `RSrs` (1): `PR·PS·Lr·Ls`, the plain product;
/// * `RrSs` (0, the default and Unreal's): `PR·Lr·PS·Ls`, the parent's scale applied
///   after the child's rotation (a non-uniform parent scale does not shear the child);
/// * `Rrs` (2): `PR·Lr·(PS·Spl⁻¹)·Ls`, without the parent's own `Lcl Scaling` `Spl`.
///
/// In every type the child's translation (with its pivots and offsets) is a point in
/// the parent's full space, so the local translation is the file's. `parent` is the
/// parent's world linear part and its `Lcl Scaling`.
fn inherit(l: &Local, m: &Xf, parent: Option<(&Xf, [f64; 3])>) -> (Xf, Xf) {
    let ml = linear(m);
    let Some((pw, spl)) = parent else {
        return (*m, ml);
    };
    if l.inherit == 1 {
        return (*m, ml.then(pw));
    }
    let pr = rotation_part(pw);
    let mut ps = pw.then(&transpose3(&pr));
    if l.inherit == 2 {
        if spl.iter().any(|v| v.abs() <= 1e-12) {
            return (*m, ml.then(pw));
        }
        let mut inv = Xf::IDENTITY;
        for k in 0..3 {
            inv.m[k][k] = 1.0 / spl[k];
        }
        ps = inv.then(&ps);
    } else if is_uniform_scale(&ps) {
        // A uniform parent scale commutes with the child's rotation: the plain product.
        return (*m, ml.then(pw));
    }
    let mut ls = Xf::IDENTITY;
    for k in 0..3 {
        ls.m[k][k] = l.s[k];
    }
    let world = ls.then(&ps).then(&l.rotation()).then(&pr);
    let Some(pinv) = pw.inverse() else {
        return (*m, ml.then(pw));
    };
    let mut local = world.then(&pinv);
    local.m[3] = m.m[3];
    (local, world)
}

fn trs_json(t: &Trs) -> (Value, Value, Value) {
    (
        json!(t.t.map(|v| v as f32)),
        json!(t.r.map(|v| v as f32)),
        json!(t.s.map(|v| v as f32)),
    )
}

/// The rotation of a linear part (row form): its rows Gram–Schmidt orthonormalised in
/// order, the last turned round for a mirror (the scale then takes the sign).
fn rotation_part(x: &Xf) -> Xf {
    let mut r = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    for i in 0..3 {
        let mut v = x.m[i];
        for rj in r.iter().take(i) {
            let d: f64 = (0..3).map(|k| v[k] * rj[k]).sum();
            for k in 0..3 {
                v[k] -= d * rj[k];
            }
        }
        let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
        if l > 1e-12 {
            r[i] = v.map(|c| c / l);
        }
    }
    let mut out = Xf {
        m: [r[0], r[1], r[2], [0.0; 3]],
    };
    if out.determinant() < 0.0 {
        out.m[2] = out.m[2].map(|c| -c);
    }
    out
}

/// TRS of a matrix, or (for a shear, which a glTF node cannot hold) the nearest
/// rotation and per-axis scale.
fn trs_or_nearest(x: &Xf) -> Trs {
    if let Some(t) = x.to_trs() {
        return t;
    }
    let r = rotation_part(x);
    let mut s: [f64; 3] =
        std::array::from_fn(|i| (x.m[i][0].powi(2) + x.m[i][1].powi(2) + x.m[i][2].powi(2)).sqrt());
    if linear(x).determinant() < 0.0 {
        s[2] = -s[2];
    }
    Trs {
        t: x.m[3],
        r: rows_to_quat(&[r.m[0], r.m[1], r.m[2]]),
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
        let mut helpers = 0usize;
        // World linear parts at rest (FBX space), for the inheritance types.
        let mut worlds: Vec<Xf> = Vec::new();
        while let Some((id, parent)) = stack.pop() {
            if !seen.insert(id) {
                continue;
            }
            let o = s.object(id).expect("a model");
            // Unreal's collision hulls and sockets: not geometry (FBX only; a glTF has
            // no such convention).
            if !self.opts.keep_helpers && is_unreal_helper(&o.name) {
                helpers += 1;
                continue;
            }
            let l = s.local(o);
            let m = l.matrix();
            let (local, world) =
                inherit(&l, &m, parent.map(|p| (&worlds[p], self.nodes[p].local.s)));
            if !local.is_finite() || !world.is_finite() {
                return Err(bad(format!("{}: a transform that is not finite", o.name)));
            }
            let idx = self.nodes.len();
            worlds.push(world);
            self.nodes.push(NodeOut {
                model: id,
                name: o.name.clone(),
                children: Vec::new(),
                parent,
                fbx_parent: parent,
                world,
                local: l,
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
        if helpers > 0 {
            self.w.add(format!(
                "{helpers} collision or socket helper node(s) (UCX_, UBX_, USP_, UCP_, SOCKET_) left out"
            ));
        }
        Ok(out_roots)
    }

    /// The objects connected below `id` (of one record kind), the links visited counted
    /// against [`MAX_LINK_WORK`].
    fn children(&mut self, id: i64, kind: &str) -> Result<Vec<(&'s Object<'a>, Option<&'a str>)>> {
        self.charge_links(self.s.child_links(id))?;
        Ok(self.s.children_of(id, Some(kind)))
    }

    fn charge_links(&mut self, n: usize) -> Result<()> {
        self.link_work = self.link_work.saturating_add(n);
        if self.link_work > MAX_LINK_WORK {
            return Err(Error::too_large(format!(
                "FBX: more than {MAX_LINK_WORK} connections visited"
            )));
        }
        Ok(())
    }

    /// Counts `n` more polygon corners against [`MAX_CORNERS`].
    fn charge_corners(&mut self, n: usize) -> Result<()> {
        self.corners = self.corners.saturating_add(n);
        if self.corners > MAX_CORNERS {
            return Err(too_many_corners());
        }
        Ok(())
    }

    fn charge_skin(&mut self, n: usize) -> Result<()> {
        self.skin_entries = self.skin_entries.saturating_add(n);
        if self.skin_entries > MAX_SKIN_ENTRIES {
            return Err(Error::too_large(format!(
                "FBX: more than {MAX_SKIN_ENTRIES} skin cluster entries"
            )));
        }
        Ok(())
    }

    /// A geometry's arrays (control points, polygons, layers), read once.
    fn geo_data(&mut self, geo: &Object<'a>) -> Result<Rc<GeoData>> {
        if let Some(d) = self.geo_data.get(&geo.id) {
            return Ok(d.clone());
        }
        let n = geo.node;
        let arr = |name: &str| n.child(name).and_then(|c| c.prop(0));
        // The corners are expanded to several arrays below (indices, control point per
        // corner, polygon ranges): refuse an array over the budget left before that, not
        // once the mesh charges them.
        let ncorners = arr("PolygonVertexIndex")
            .and_then(Prop::array_len)
            .unwrap_or(0);
        if self.corners.saturating_add(ncorners) > MAX_CORNERS {
            return Err(too_many_corners());
        }
        let nverts = arr("Vertices").and_then(Prop::array_len).unwrap_or(0);
        if nverts % 3 != 0 {
            return Err(bad(format!("{}: vertices not in threes", geo.name)));
        }
        self.control_points = self.control_points.saturating_add(nverts / 3);
        if self.control_points > MAX_CONTROL_POINTS {
            return Err(Error::too_large(format!(
                "FBX: more than {MAX_CONTROL_POINTS} control points"
            )));
        }
        let verts = arr("Vertices").and_then(Prop::to_f64s).unwrap_or_default();
        let cps: Vec<[f64; 3]> = verts.as_chunks::<3>().0.to_vec();
        drop(verts);
        if cps.iter().flatten().any(|v| !v.is_finite()) {
            return Err(bad(format!("{}: a vertex that is not finite", geo.name)));
        }
        let poly = arr("PolygonVertexIndex")
            .and_then(Prop::to_i64s)
            .unwrap_or_default();
        // Polygons: corner index ranges; a negative index (bitwise not) ends one.
        let mut polys: Vec<(usize, usize)> = Vec::new();
        let mut start = 0;
        let mut cp_of = Vec::with_capacity(poly.len());
        if !cps.is_empty() {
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
        }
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
        let d = Rc::new(GeoData {
            cps,
            cp_of,
            polys,
            normals: layer(n, "LayerElementNormal", "Normals", 3),
            uvs: layer(n, "LayerElementUV", "UV", 2),
            mats,
        });
        self.geo_data.insert(geo.id, d.clone());
        Ok(d)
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
        // One glTF mesh per (geometry, geometric transform, the model's materials);
        // instances with the same share it. A skinned one is the model's own (its
        // unweighted points follow its node).
        type Key = (i64, [u64; 12], Vec<i64>, Option<usize>);
        let mut made: HashMap<Key, (usize, Option<usize>)> = HashMap::new();
        for ni in 0..self.nodes.len() {
            let model = s.object(self.nodes[ni].model).expect("model");
            // Each geometry once: repeated connections are kept for material slots (a
            // material may fill two), but a geometry linked twice is one mesh.
            let mut seen_geo = HashSet::new();
            let geos: Vec<&Object<'a>> = self
                .children(model.id, "Geometry")?
                .into_iter()
                .map(|(o, _)| o)
                .filter(|o| seen_geo.insert(o.id))
                .collect();
            if geos.is_empty() {
                continue;
            }
            let g = s.geometric(model);
            let gkey: [u64; 12] = std::array::from_fn(|k| g.m[k / 3][k % 3].to_bits());
            let slots: Vec<i64> = self
                .children(model.id, "Material")?
                .into_iter()
                .map(|(o, _)| o.id)
                .collect();
            let mut extra_children = Vec::new();
            for (gi, geo) in geos.iter().enumerate() {
                if geo.sub != "Mesh" {
                    self.w.add(format!(
                        "{}: {} geometry is left out (only meshes are read)",
                        model.name, geo.sub
                    ));
                    continue;
                }
                let skinned = self
                    .children(geo.id, "Deformer")?
                    .iter()
                    .any(|(d, _)| d.sub == "Skin");
                let key = (geo.id, gkey, slots.clone(), skinned.then_some(ni));
                let (mesh, skin) = match made.get(&key) {
                    Some(&v) => {
                        // Shared with an earlier instance, which made it: this one is
                        // another copy of its corners.
                        let n = self.geo_data.get(&geo.id).map_or(0, |d| d.cp_of.len());
                        self.charge_corners(n)?;
                        v
                    }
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
        let n = geo.node;
        let data = self.geo_data(geo)?;
        let GeoData {
            cps,
            cp_of,
            polys,
            normals,
            uvs,
            mats,
        } = &*data;
        if cp_of.is_empty() || cps.is_empty() {
            return Ok(None);
        }
        // Each instance's polygons are triangulated again: counted per instance.
        self.charge_corners(cp_of.len())?;
        let slots: Vec<&Object<'a>> = self
            .children(model.id, "Material")?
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
        let mut warned_cut = false;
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
            // Corners the normals layer has no normal for (an index of -1) take the
            // polygon's own (its Newell normal, glTF space).
            let face_normal = normals.as_ref().map(|_| {
                let pts: Vec<[f64; 3]> = cp_of[a..b]
                    .iter()
                    .map(|&cp| self.space.m.point(g.point(cps[cp])))
                    .collect();
                let mut nn = newell(&pts);
                if self.space.mirrored {
                    nn = nn.map(|v| -v);
                }
                let l = (nn[0] * nn[0] + nn[1] * nn[1] + nn[2] * nn[2]).sqrt();
                if l > 1e-20 {
                    nn.map(|v| v / l)
                } else {
                    [0.0, 1.0, 0.0]
                }
            });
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
                let nr = nr.or(face_normal);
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
            let fan = || (2..count).map(|k| [0, k - 1, k]).collect::<Vec<_>>();
            let tris = if count == 3 {
                vec![[0, 1, 2]]
            } else {
                let pts: Vec<[f64; 3]> = corner_vertex.iter().map(|c| c.1).collect();
                if count > MAX_EAR_CLIP {
                    // Too many corners to ear-clip: a fan is right only when convex.
                    if is_convex(&pts) {
                        fan()
                    } else {
                        if !warned_ngon {
                            self.w.add(format!(
                                "{}: concave polygons of more than {MAX_EAR_CLIP} corners are left out",
                                geo.name
                            ));
                            warned_ngon = true;
                        }
                        Vec::new()
                    }
                } else {
                    // Ear clipping works on the polygon as the file winds it (in glTF
                    // space a mirror reverses it, which `ear_clip` handles by its
                    // normal); a polygon it cannot cut (self-intersecting) is fanned.
                    match ear_clip(&pts, &mut self.ear_work)? {
                        Some(t) => t,
                        None => {
                            if !warned_cut && project(&pts).is_some() {
                                self.w.add(format!(
                                    "{}: polygons that could not be cut into triangles exactly (self-intersecting) are fanned",
                                    geo.name
                                ));
                                warned_cut = true;
                            }
                            fan()
                        }
                    }
                }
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
        if self
            .children(geo.id, "Deformer")?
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

    /// A geometry's skin: per control point the eight largest weights (normalised), the
    /// joints (glTF nodes) and inverse bind matrices. Points no cluster weights stay
    /// with the mesh's own node (a joint of its own, at the identity).
    fn skin_of(&mut self, geo: &Object<'a>, n: usize, mesh_node: usize) -> Result<Option<SkinOut>> {
        let s = self.s;
        let skin = self
            .children(geo.id, "Deformer")?
            .into_iter()
            .map(|(o, _)| o)
            .find(|o| o.sub == "Skin");
        let Some(skin) = skin else {
            return Ok(None);
        };
        let mesh_model = s.object(self.nodes[mesh_node].model).expect("model");
        // At most eight influences per point, kept as they come: a cluster listing one
        // point a million times cannot grow this. Each instance's points count.
        self.charge_skin(n)?;
        let mut per: Vec<Vec<(u16, f64)>> = vec![Vec::new(); n];
        let mut joints: Vec<usize> = Vec::new();
        let mut ibms: Vec<[f32; 16]> = Vec::new();
        let mut clusters_seen = HashSet::new();
        for (cl, _) in self.children(skin.id, "Deformer")? {
            if cl.sub != "Cluster" || !clusters_seen.insert(cl.id) {
                continue;
            }
            // The cluster's bone, found once however many skins share the cluster.
            let bone = match self.cluster_bone.get(&cl.id) {
                Some(&b) => b,
                None => {
                    let (bone, visited) = s.first_child_of(cl.id, "Model");
                    self.charge_links(visited)?;
                    let b = bone.and_then(|b| self.node_of.get(&b.id).map(|&bi| (b.id, bi)));
                    self.cluster_bone.insert(cl.id, b);
                    b
                }
            };
            let Some((bone_id, bi)) = bone else {
                continue;
            };
            let bone = s.object(bone_id).expect("a model");
            let arr = |name: &str| cl.node.child(name).and_then(|c| c.prop(0));
            let len = |name: &str| arr(name).and_then(Prop::array_len).unwrap_or(0);
            // Every entry read counts, also a cluster shared by many skins or meshes:
            // the indexes, the weights and the matrices.
            let (ni, nw) = (len("Indexes"), len("Weights"));
            if ni != nw {
                return Err(bad(format!(
                    "skin cluster {}: {ni} indexes but {nw} weights",
                    cl.name
                )));
            }
            self.charge_skin(
                ni.saturating_add(nw)
                    .saturating_add(len("Transform").min(16))
                    .saturating_add(len("TransformLink").min(16)),
            )?;
            let idx = arr("Indexes").and_then(Prop::to_i64s).unwrap_or_default();
            let wts = arr("Weights").and_then(Prop::to_f64s).unwrap_or_default();
            // The file's `Transform` is the mesh's space in the bone's at bind time (the
            // FBX SDK's GetTransformMatrix returns TransformLink · Transform, the mesh's
            // world): that is the inverse bind matrix. Without it, the bone's world at
            // bind (`TransformLink`, else the bind pose, else its rest) and the mesh's.
            let mesh_to_bone = match matrix_prop(arr("Transform")) {
                Some(t) => Some(t),
                None => {
                    let link = matrix_prop(arr("TransformLink"))
                        .or_else(|| self.bind_pose.get(&bone.id).copied())
                        .unwrap_or(self.nodes[bi].world);
                    let mesh_world = self
                        .bind_pose
                        .get(&mesh_model.id)
                        .copied()
                        .unwrap_or(self.nodes[mesh_node].world);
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
                    add_influence(v, j, wt);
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
        if tex.is_none()
            && s.children_of(m.id, Some("LayeredTexture"))
                .iter()
                .any(|(_, p)| p.is_some_and(|p| p.to_ascii_lowercase().contains("diffuse")))
        {
            self.w.add(format!(
                "material {:?}: a layered texture is not read; its colour is used",
                m.name
            ));
        }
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
        let mut exact_uv = None;
        if let Some(t) = texture {
            pbr["baseColorTexture"] = json!({"index": t});
            if let Some((x, exact)) = uv_transform {
                pbr["baseColorTexture"]["extensions"] = json!({"KHR_texture_transform": x});
                self.texture_transforms = true;
                exact_uv = exact;
            }
        }
        let mut mat = json!({"name": m.name, "pbrMetallicRoughness": pbr, "doubleSided": false});
        if alpha < 1.0 {
            mat["alphaMode"] = json!("BLEND");
        }
        let mut extras = user_extras(&m.props);
        // A non-uniform scale with a rotation, which KHR_texture_transform cannot hold.
        if let Some(x) = exact_uv {
            extras
                .entry(crate::keys::TXXF.to_string())
                .or_insert_with(|| json!(x));
        }
        if !extras.is_empty() {
            mat["extras"] = Value::Object(extras);
        }
        self.materials.push(mat);
        let i = self.materials.len() - 1;
        self.material_of.insert(m.id, i);
        Ok(i)
    }

    /// A texture's UV transform as `KHR_texture_transform`, and the exact matrix (the
    /// `3dmm_txxf` extra) when that cannot hold it.
    ///
    /// FBX texture placement is read as Blender's importer reads it, as the inverse
    /// ("Texture") mapping of its translation `t`, rotation `θ` (about W) and scaling
    /// `S`: in UV space with v up, `uv' = S · R(θ) · (uv − t)`, so a scaling above 1
    /// compresses the texture, as the FBX SDK documents. In glTF's space (v down) that
    /// is `uv' = S · R(−θ) · uv + b` with `b = (0, 1) + F·S·R(θ)·((0, 1) − t)`, `F`
    /// turning v round. `KHR_texture_transform` (`T · R(−r) · S`) holds it exactly with
    /// `r = θ` when the scale is uniform or the rotation zero. The rotation is in
    /// degrees, as the SDK has it, except in Blender's files, whose exporter (and
    /// importer) put radians there.
    fn uv_transform(&mut self, t: &Object<'a>) -> Option<(Value, Option<[[f64; 2]; 3]>)> {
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
        if ro[0] != 0.0 || ro[1] != 0.0 {
            self.w.add(format!(
                "texture {:?}: rotations about U and V are ignored",
                t.name
            ));
        }
        // A zero scale is taken as 1, as Blender takes it.
        let one = |v: f64| if v == 0.0 { 1.0 } else { v };
        let (sx, sy) = (one(sc[0]), one(sc[1]));
        let th = if self.blender {
            ro[2]
        } else {
            ro[2].to_radians()
        };
        let (sn, cs) = th.sin_cos();
        // R(θ)·((0, 1) − t), then S, then into v-down space.
        let (px, py) = (-tr[0], 1.0 - tr[1]);
        let w = [cs * px - sn * py, sn * px + cs * py];
        let b = [sx * w[0], 1.0 - sy * w[1]];
        if [b[0], b[1], sx, sy, th].iter().any(|v| !v.is_finite()) {
            self.w.add(format!(
                "texture {:?}: its UV transform is not finite and is ignored",
                t.name
            ));
            return None;
        }
        let khr = json!({"offset": [b[0], b[1]], "rotation": th, "scale": [sx, sy]});
        // The linear part S·R(−θ), as rows of `uv' = uv · M` (the TXXF's form).
        let exact = (sx != sy && sn != 0.0).then_some([[sx * cs, -sy * sn], [sx * sn, sy * cs], b]);
        Some((khr, exact))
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
        // An embedded image is read (and decoded) once per Video, however many
        // textures share it; a file beside the FBX once per name.
        let mut image = None;
        let mut found = false;
        if let Some(v) = video {
            if let Some(&cached) = self.video_image.get(&v.id) {
                image = cached;
                found = true;
            } else if let Some(bytes) = video_content(v.node) {
                image = self.image(&t.name, bytes)?;
                self.video_image.insert(v.id, image);
                found = true;
            }
        }
        if !found {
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
            let key = tries.join("\n");
            if let Some(&cached) = self.file_image.get(&key) {
                image = cached;
            } else {
                let mut bytes = None;
                if let Some(resolve) = self.resolve {
                    for n in &tries {
                        if let Ok(b) = resolve(n) {
                            bytes = Some(b);
                            break;
                        }
                    }
                }
                image = match bytes {
                    Some(b) => self.image(&t.name, b)?,
                    None => {
                        self.w.add(format!(
                            "texture {:?}: not embedded and not found beside the file ({}); its material's colour is used",
                            t.name,
                            tries.first().map_or("no file name", String::as_str)
                        ));
                        None
                    }
                };
                self.file_image.insert(key, image);
            }
        }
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
            return Ok(i);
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
                self.image_of.insert(bytes, None);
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
        self.image_of.insert(bytes, Some(i));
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
            // `OrthoZoom` is the view's larger side, as Blender writes and reads it (its
            // `ortho_scale`, in scene units, which no unit scale touches).
            let half = s.f64(attr, "OrthoZoom", 1.0).max(1e-6) / 2.0;
            let (xmag, ymag) = if aspect >= 1.0 {
                (half, half / aspect)
            } else {
                (half * aspect, half)
            };
            json!({"type": "orthographic", "name": attr.name, "orthographic": {"xmag": xmag, "ymag": ymag, "znear": near, "zfar": far}})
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
        // Curves by id, read once however many curve nodes and models share them.
        let mut curve_cache: HashMap<i64, Rc<Curve>> = HashMap::new();
        for (name, group) in groups {
            // Each layer once, and each of its curve nodes once (a connection written
            // again must not read them again).
            let mut layers_seen = HashSet::new();
            let layers: Vec<(i64, &Object<'b>)> = group
                .iter()
                .flat_map(|st| {
                    s.children_of(st.id, Some("AnimationLayer"))
                        .into_iter()
                        .map(|(o, _)| (st.id, o))
                })
                .filter(|(_, o)| layers_seen.insert(o.id))
                .collect();
            // model id → property → [curve per axis] and curve node defaults.
            let mut per_model: BTreeMap<i64, Channels<'b>> = BTreeMap::new();
            let mut layers_used: HashMap<i64, usize> = HashMap::new();
            for &(stack_id, layer) in &layers {
                let mut used = false;
                let mut nodes_seen = HashSet::new();
                for (cn, _) in s.children_of(layer.id, Some("AnimationCurveNode")) {
                    if !nodes_seen.insert(cn.id) {
                        continue;
                    }
                    // The curve node's curves, read when a model first needs them (once
                    // for all the models it animates).
                    let mut read: Option<CurveNode> = None;
                    for (model, prop) in s.parents_of(cn.id, Some("Model")) {
                        let Some(prop) = prop else { continue };
                        if !matches!(prop, "Lcl Translation" | "Lcl Rotation" | "Lcl Scaling") {
                            continue;
                        }
                        let entry = per_model.entry(model.id).or_default();
                        if entry.contains_key(prop) {
                            continue; // the first layer wins
                        }
                        let data = match &read {
                            Some(d) => d.clone(),
                            None => {
                                let mut curves: [Option<Rc<Curve>>; 3] = [None, None, None];
                                let mut defaults = [None; 3];
                                for (k, axis) in ["d|X", "d|Y", "d|Z"].iter().enumerate() {
                                    defaults[k] =
                                        cn.props.get(axis).and_then(super::scene::Property::f64);
                                }
                                for (c, p) in s.children_of(cn.id, Some("AnimationCurve")) {
                                    let k = match p {
                                        Some("d|X") => 0,
                                        Some("d|Y") => 1,
                                        Some("d|Z") => 2,
                                        _ => continue,
                                    };
                                    let curve = match curve_cache.get(&c.id) {
                                        Some(c) => c.clone(),
                                        None => {
                                            let curve = Rc::new(Curve::read(c.node, MAX_KEYS)?);
                                            self.keys = self.keys.saturating_add(curve.times.len());
                                            if self.keys > MAX_KEYS {
                                                return Err(Error::too_large(format!(
                                                    "FBX: more than {MAX_KEYS} animation keys"
                                                )));
                                            }
                                            curve_cache.insert(c.id, curve.clone());
                                            curve
                                        }
                                    };
                                    curves[k] = Some(curve);
                                }
                                read = Some((curves, defaults));
                                read.clone().expect("just read")
                            }
                        };
                        let entry = per_model.entry(model.id).or_default();
                        entry.insert(prop, data);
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
            // Drop models we cannot place (an animation file's models that match none of
            // ours by name; this file's helpers, which are left out).
            let mut animated: Vec<(i64, usize)> = per_model
                .keys()
                .filter_map(|&id| {
                    let o = s.object(id)?;
                    let t = target(o);
                    if t.is_none() && extra {
                        unmatched += 1;
                    }
                    Some((id, t?))
                })
                .collect();
            // One model per node (an animation file may name two models alike).
            let mut taken = HashSet::new();
            animated.retain(|&(_, node)| taken.insert(node));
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
            // Nodes whose local transform depends on their parent's world (RrSs and Rrs
            // inheritance) move when an ancestor does, though not animated themselves.
            let animated_nodes: HashSet<usize> = animated.iter().map(|&(_, n)| n).collect();
            let mut moved = vec![false; self.nodes.len()];
            let mut inheriting = Vec::new();
            for i in 0..self.nodes.len() {
                let p = self.nodes[i].fbx_parent;
                moved[i] = animated_nodes.contains(&i) || p.is_some_and(|p| moved[p]);
                if !animated_nodes.contains(&i)
                    && self.nodes[i].local.inherit != 1
                    && p.is_some_and(|p| moved[p])
                {
                    inheriting.push(i);
                }
            }
            let worlds_needed = animated
                .iter()
                .map(|&(_, n)| n)
                .chain(inheriting.iter().copied())
                .any(|i| self.nodes[i].local.inherit != 1 && self.nodes[i].fbx_parent.is_some());
            // The nodes to evaluate per cel: the baked ones and (for inheritance) their
            // ancestors that move, in preorder (parents first). An ancestor that does not
            // move keeps its rest world, computed once.
            let mut eval: Vec<usize> = animated
                .iter()
                .map(|&(_, n)| n)
                .chain(inheriting.iter().copied())
                .collect();
            if worlds_needed {
                let mut all: HashSet<usize> = HashSet::new();
                for &i in &eval {
                    let mut j = Some(i);
                    while let Some(k) = j {
                        if !moved[k] || !all.insert(k) {
                            break;
                        }
                        j = self.nodes[k].fbx_parent;
                    }
                }
                eval.extend(all);
                eval.sort_unstable();
                eval.dedup();
            } else {
                eval.sort_unstable();
            }
            self.anim_eval = self.anim_eval.saturating_add(n.saturating_mul(eval.len()));
            if self.anim_eval > MAX_ANIM_EVAL {
                return Err(Error::too_large(format!(
                    "FBX: {} moving models over these stacks' cels are too many transforms to evaluate (at most {MAX_ANIM_EVAL})",
                    eval.len()
                )));
            }
            // Inputs per evaluated node: the animated ones' model (in `s`) and channels.
            let inputs: HashMap<usize, (Local, &Channels<'b>)> = animated
                .iter()
                .map(|&(id, node)| {
                    let o = s.object(id).expect("model");
                    (node, (s.local(o), &per_model[&id]))
                })
                .collect();
            let baked_nodes: Vec<usize> = animated
                .iter()
                .map(|&(_, n)| n)
                .chain(inheriting.iter().copied())
                .collect();
            // Bounded before sampling (those found not to move are then not counted).
            if self
                .baked
                .saturating_add(n.saturating_mul(baked_nodes.len()))
                > MAX_BAKED
            {
                return Err(Error::too_large(format!(
                    "FBX: {} animated models over these stacks' cels are too many transforms (at most {MAX_BAKED})",
                    baked_nodes.len()
                )));
            }
            let mut out: HashMap<usize, Baked> = baked_nodes
                .iter()
                .map(|&i| {
                    let rest = (!animated_nodes.contains(&i)).then_some(self.nodes[i].rest);
                    (i, Baked::new(n, rest))
                })
                .collect();
            let mut worlds: Vec<Xf> = self.nodes.iter().map(|nd| nd.world).collect();
            let mut locals: Vec<Local> = self.nodes.iter().map(|nd| nd.local).collect();
            for k in 0..n {
                let t = t0 + k as f64 / self.opts.fps;
                for &i in &eval {
                    let l = match inputs.get(&i) {
                        Some((base, ch)) => {
                            let value = |prop: &str, a: usize, rest: f64| -> f64 {
                                match ch.get(prop) {
                                    Some((curves, defaults)) => match &curves[a] {
                                        Some(c) => c.eval(t),
                                        None => defaults[a].unwrap_or(rest),
                                    },
                                    None => rest,
                                }
                            };
                            let mut l = *base;
                            for a in 0..3 {
                                l.t[a] = value("Lcl Translation", a, base.t[a]);
                                l.r[a] = value("Lcl Rotation", a, base.r[a]);
                                l.s[a] = value("Lcl Scaling", a, base.s[a]);
                            }
                            l
                        }
                        None => self.nodes[i].local,
                    };
                    locals[i] = l;
                    let m = l.matrix();
                    let parent = if worlds_needed {
                        self.nodes[i].fbx_parent.map(|p| (&worlds[p], locals[p].s))
                    } else {
                        None
                    };
                    let (local, world) = if worlds_needed {
                        inherit(&l, &m, parent)
                    } else {
                        (m, Xf::IDENTITY)
                    };
                    worlds[i] = world;
                    if let Some(b) = out.get_mut(&i) {
                        b.push(&sp.conj(&local));
                    }
                }
            }
            // An inheriting node that never leaves its rest is not animated.
            out.retain(|_, b| b.moves);
            self.baked = self.baked.saturating_add(n.saturating_mul(out.len()));
            let times: Vec<[f32; 1]> = (0..n)
                .map(|k| [(k as f64 / self.opts.fps) as f32])
                .collect();
            let time_acc = self.b.floats(&times, None, true);
            let mut channels = Vec::new();
            let mut samplers = Vec::new();
            for node in baked_nodes {
                let Some(b) = out.get(&node) else {
                    continue;
                };
                if b.tr
                    .iter()
                    .flatten()
                    .chain(b.rot.iter().flatten())
                    .chain(b.sc.iter().flatten())
                    .any(|v| !v.is_finite())
                {
                    return Err(bad(format!(
                        "{name}: {} animates to a transform that is not finite",
                        self.nodes[node].name
                    )));
                }
                for (path, acc) in [
                    ("translation", self.b.floats(&b.tr, None, false)),
                    ("rotation", self.b.floats(&b.rot, None, false)),
                    ("scale", self.b.floats(&b.sc, None, false)),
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

/// A geometry's arrays, read once.
struct GeoData {
    cps: Vec<[f64; 3]>,
    /// Each polygon corner's control point.
    cp_of: Vec<usize>,
    /// Polygons as corner ranges.
    polys: Vec<(usize, usize)>,
    normals: Option<Layer>,
    uvs: Option<Layer>,
    /// `LayerElementMaterial`: its mapping and material indices.
    mats: Option<(String, Vec<i64>)>,
}

/// A 4×4 matrix property, its length checked before it is copied.
fn matrix_prop(p: Option<&Prop>) -> Option<Xf> {
    p.filter(|p| p.array_len() == Some(16))
        .and_then(Prop::to_f64s)
        .and_then(|v| matrix16(&v))
}

struct SkinOut {
    joints: Vec<usize>,
    ibms: Vec<[f32; 16]>,
    weights: Vec<([u16; 8], [f32; 8])>,
}

/// A curve node's curves per axis and its default values.
type CurveNode = ([Option<Rc<Curve>>; 3], [Option<f64>; 3]);
/// A model's animated properties.
type Channels<'o> = HashMap<&'o str, CurveNode>;

/// A node's sampled transforms.
struct Baked {
    tr: Vec<[f32; 3]>,
    rot: Vec<[f32; 4]>,
    sc: Vec<[f32; 3]>,
    prev: Option<[f64; 4]>,
    /// For a node not animated itself: its rest, and whether a sample left it.
    rest: Option<Xf>,
    moves: bool,
}

impl Baked {
    fn new(n: usize, rest: Option<Xf>) -> Baked {
        Baked {
            tr: Vec::with_capacity(n),
            rot: Vec::with_capacity(n),
            sc: Vec::with_capacity(n),
            prev: None,
            rest,
            moves: rest.is_none(),
        }
    }

    /// A sample: its TRS (the quaternion kept on the previous one's side).
    fn push(&mut self, x: &Xf) {
        let mut trs = trs_or_nearest(x);
        if let Some(p) = self.prev
            && p.iter().zip(&trs.r).map(|(a, b)| a * b).sum::<f64>() < 0.0
        {
            trs.r = trs.r.map(|v| -v);
        }
        self.prev = Some(trs.r);
        self.tr.push(trs.t.map(|v| v as f32));
        self.rot.push(trs.r.map(|v| v as f32));
        self.sc.push(trs.s.map(|v| v as f32));
        if let Some(rest) = &self.rest
            && !self.moves
        {
            self.moves =
                !x.m.iter()
                    .flatten()
                    .zip(rest.m.iter().flatten())
                    .all(|(a, b)| (a - b).abs() <= 1e-9 * b.abs().max(1.0));
        }
    }
}

/// One influence of joint `j` on a point that keeps its eight largest: the same joint
/// again keeps its larger weight; a ninth replaces the smallest when larger (on ties
/// the later joint goes, as sorting by weight then joint would leave it out).
fn add_influence(v: &mut Vec<(u16, f64)>, j: u16, w: f64) {
    if let Some(e) = v.iter_mut().find(|e| e.0 == j) {
        e.1 = e.1.max(w);
        return;
    }
    if v.len() < 8 {
        v.push((j, w));
        return;
    }
    let (k, min) = v
        .iter()
        .enumerate()
        .min_by(|a, b| a.1.1.total_cmp(&b.1.1).then(b.1.0.cmp(&a.1.0)))
        .map(|(k, e)| (k, *e))
        .expect("eight");
    if w > min.1 || (w == min.1 && j < min.0) {
        v[k] = (j, w);
    }
}

/// `BindPose` matrices by model id (FBX space, world).
fn bind_pose(s: &Scene<'_>) -> HashMap<i64, Xf> {
    let mut out = HashMap::new();
    for o in s
        .objects
        .iter()
        .filter(|o| o.kind == "Pose" && o.sub == "BindPose")
    {
        for pn in o.node.children_named("PoseNode") {
            let id = pn
                .child("Node")
                .and_then(|c| c.prop(0))
                .and_then(Prop::as_i64);
            let m = matrix_prop(pn.child("Matrix").and_then(|c| c.prop(0)));
            if let (Some(id), Some(m)) = (id, m) {
                out.entry(id).or_insert(m);
            }
        }
    }
    out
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
        let start = i.checked_mul(self.width)?;
        let v = self.values.get(start..start.checked_add(self.width)?)?;
        if v.iter().any(|x| !x.is_finite()) {
            return None;
        }
        let mut out = [0.0; 3];
        out[..self.width].copy_from_slice(v);
        Some(out)
    }
}

/// A polygon's Newell normal (not normalised).
fn newell(p: &[[f64; 3]]) -> [f64; 3] {
    let n = p.len();
    let mut nrm = [0.0; 3];
    for i in 0..n {
        let (a, b) = (p[i], p[(i + 1) % n]);
        nrm[0] += (a[1] - b[1]) * (a[2] + b[2]);
        nrm[1] += (a[2] - b[2]) * (a[0] + b[0]);
        nrm[2] += (a[0] - b[0]) * (a[1] + b[1]);
    }
    nrm
}

/// A polygon in the plane of its Newell normal, counter-clockwise (2D), or `None` when
/// degenerate.
fn project(p: &[[f64; 3]]) -> Option<Vec<[f64; 2]>> {
    let nrm = newell(p);
    let len = (nrm[0] * nrm[0] + nrm[1] * nrm[1] + nrm[2] * nrm[2]).sqrt();
    if len.is_nan() || len <= 1e-20 {
        return None;
    }
    // The two axes other than the normal's largest.
    let ax = (0..3)
        .max_by(|&a, &b| nrm[a].abs().total_cmp(&nrm[b].abs()))
        .unwrap_or(2);
    let (u, v) = match ax {
        0 => (1, 2),
        1 => (2, 0),
        _ => (0, 1),
    };
    let flip = nrm[ax] < 0.0;
    Some(
        p.iter()
            .map(|c| if flip { [c[v], c[u]] } else { [c[u], c[v]] })
            .collect(),
    )
}

fn cross2(a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> f64 {
    (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
}

/// No corner turns the wrong way (a fan then covers the polygon exactly).
fn is_convex(p: &[[f64; 3]]) -> bool {
    let Some(q) = project(p) else {
        return true;
    };
    let n = q.len();
    (0..n).all(|i| cross2(q[(i + n - 1) % n], q[i], q[(i + 1) % n]) >= 0.0)
}

/// Drop corners that add no area and would leave slivers: a repeated corner (an edge
/// of no length) and the tip of a spike (an edge walked out and straight back). Each
/// pass is counted in `work`.
fn drop_spikes(q: &[[f64; 2]], idx: &mut Vec<usize>, work: &mut usize) -> Result<()> {
    loop {
        let m = idx.len();
        if m < 3 {
            return Ok(());
        }
        *work = work.saturating_add(m);
        if *work > MAX_EAR_WORK {
            return Err(Error::too_large("FBX: polygons too complex to triangulate"));
        }
        let found = (0..m).find(|&j| {
            let (a, b, c) = (q[idx[(j + m - 1) % m]], q[idx[j]], q[idx[(j + 1) % m]]);
            let back = (b[0] - a[0]) * (c[0] - b[0]) + (b[1] - a[1]) * (c[1] - b[1]);
            a == b || (cross2(a, b, c) == 0.0 && back < 0.0)
        });
        match found {
            Some(j) => {
                idx.remove(j);
            }
            None => return Ok(()),
        }
    }
}

/// Twice a polygon's signed area (counter-clockwise positive), about its first corner.
fn area2(q: &[[f64; 2]]) -> f64 {
    let o = q[0];
    (1..q.len().saturating_sub(1))
        .map(|i| cross2(o, q[i], q[i + 1]))
        .sum()
}

/// Triangulate a polygon (≥ 4 corners) by ear clipping in the plane of its Newell
/// normal; triangles keep the polygon's winding. A corner at the same place as one of
/// an ear's (the two ends of the bridge edge a face with a hole is written with) does
/// not block it, nor does a convex one (an ear holding any corner holds a reflex one).
/// Repeated corners and spikes are dropped first and after each ear. The triangles'
/// areas must add up to the polygon's. `Ok(None)` when it cannot cut the polygon
/// (degenerate, self-intersecting, or the areas differ); `work` counts point tests
/// against [`MAX_EAR_WORK`].
fn ear_clip(p: &[[f64; 3]], work: &mut usize) -> Result<Option<Vec<[usize; 3]>>> {
    let n = p.len();
    let Some(q) = project(p) else {
        return Ok(None);
    };
    let inside = |pt: [f64; 2], a: [f64; 2], b: [f64; 2], c: [f64; 2]| {
        cross2(a, b, pt) >= 0.0 && cross2(b, c, pt) >= 0.0 && cross2(c, a, pt) >= 0.0
    };
    let mut idx: Vec<usize> = (0..n).collect();
    let mut out = Vec::with_capacity(n - 2);
    drop_spikes(&q, &mut idx, work)?;
    while idx.len() > 3 {
        let m = idx.len();
        let corner = |j: usize| q[idx[j % m]];
        let reflex = |j: usize| cross2(corner(j + m - 1), corner(j), corner(j + 1)) <= 0.0;
        let mut ear = None;
        // Ears from the second corner on, so a convex polygon comes out as the fan
        // from its first corner (what other triangulators do with quads).
        for i in (1..=m).map(|i| i % m) {
            let (a, b, c) = (corner(i + m - 1), corner(i), corner(i + 1));
            if cross2(a, b, c) <= 0.0 {
                continue;
            }
            *work = work.saturating_add(m);
            if *work > MAX_EAR_WORK {
                return Err(Error::too_large("FBX: polygons too complex to triangulate"));
            }
            let blocked = (0..m).any(|j| {
                let x = q[idx[j]];
                j != i
                    && j != (i + m - 1) % m
                    && j != (i + 1) % m
                    && x != a
                    && x != b
                    && x != c
                    && reflex(j)
                    && inside(x, a, b, c)
            });
            if !blocked {
                ear = Some(i);
                break;
            }
        }
        // None: drop a corner on a straight line (no area lost), if any.
        let Some(i) = ear else {
            match (0..m).find(|&j| cross2(corner(j + m - 1), corner(j), corner(j + 1)) == 0.0) {
                Some(j) => {
                    idx.remove(j);
                    drop_spikes(&q, &mut idx, work)?;
                    continue;
                }
                None => return Ok(None),
            }
        };
        out.push([idx[(i + m - 1) % m], idx[i], idx[(i + 1) % m]]);
        idx.remove(i);
        drop_spikes(&q, &mut idx, work)?;
    }
    if idx.len() == 3 && cross2(q[idx[0]], q[idx[1]], q[idx[2]]) > 0.0 {
        out.push([idx[0], idx[1], idx[2]]);
    }
    // The triangles must cover the polygon exactly: a pinch or overlap the clipping
    // misread shows as a difference in area.
    let want = area2(&q);
    let got: f64 = out.iter().map(|t| cross2(q[t[0]], q[t[1]], q[t[2]])).sum();
    let scale: f64 = out
        .iter()
        .map(|t| cross2(q[t[0]], q[t[1]], q[t[2]]).abs())
        .sum::<f64>()
        .max(want.abs());
    if (got - want).abs() > 1e-9 * scale {
        return Ok(None);
    }
    Ok(Some(out))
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
        let t = ear_clip(&p, &mut 0).expect("work").expect("cut");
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

    fn area(p: &[[f64; 3]], t: &[[usize; 3]]) -> f64 {
        t.iter()
            .map(|&[a, b, c]| {
                let cr = (p[b][0] - p[a][0]) * (p[c][1] - p[a][1])
                    - (p[b][1] - p[a][1]) * (p[c][0] - p[a][0]);
                assert!(cr >= 0.0, "a triangle turned over");
                cr / 2.0
            })
            .sum()
    }

    fn poly(pts: &[[f64; 2]]) -> Vec<[f64; 3]> {
        pts.iter().map(|p| [p[0], p[1], 0.0]).collect()
    }

    #[test]
    fn ear_clipping_leaves_a_keyhole_open() {
        // Review: a face with a hole, written as one polygon with a bridge edge (its two
        // ends at the same place twice), was filled: the duplicated corners blocked
        // every ear and the fan covered the hole. A 4×4 square less a 2×2 hole: 12.
        let p = poly(&[
            [0.0, 0.0],
            [4.0, 0.0],
            [4.0, 4.0],
            [0.0, 4.0],
            [0.0, 0.0],
            [1.0, 1.0],
            [1.0, 3.0],
            [3.0, 3.0],
            [3.0, 1.0],
            [1.0, 1.0],
        ]);
        let t = ear_clip(&p, &mut 0).expect("work").expect("cut");
        assert!((area(&p, &t) - 12.0).abs() < 1e-9, "{t:?}");
        // A U, clockwise in the file (its normal faces −Z): 7.
        let u = poly(&[
            [0.0, 0.0],
            [0.0, 3.0],
            [1.0, 3.0],
            [1.0, 1.0],
            [2.0, 1.0],
            [2.0, 3.0],
            [3.0, 3.0],
            [3.0, 0.0],
        ]);
        let t = ear_clip(&u, &mut 0).expect("work").expect("cut");
        assert_eq!(t.len(), 6);
        let flipped: Vec<[f64; 3]> = u.iter().map(|p| [p[1], p[0], 0.0]).collect();
        assert!((area(&flipped, &t) - 7.0).abs() < 1e-9);
    }

    #[test]
    fn large_concave_polygons_are_ear_clipped_not_fanned() {
        // Review: polygons over 64 corners were fanned, wrong for concave ones. A
        // 70-point star is now cut exactly.
        let star: Vec<[f64; 2]> = (0..70)
            .map(|i| {
                let a = f64::from(i) / 70.0 * std::f64::consts::TAU;
                let r = if i % 2 == 0 { 2.0 } else { 0.5 };
                [r * a.cos(), r * a.sin()]
            })
            .collect();
        let want: f64 = (0..70)
            .map(|i| {
                let (a, b) = (star[i], star[(i + 1) % 70]);
                0.5 * (a[0] * b[1] - a[1] * b[0])
            })
            .sum();
        let p = poly(&star);
        let t = ear_clip(&p, &mut 0).expect("work").expect("cut");
        assert_eq!(t.len(), 68);
        assert!((area(&p, &t) - want).abs() < 1e-9);
        assert!(!is_convex(&p));
        // The work is bounded.
        let mut work = MAX_EAR_WORK;
        assert!(ear_clip(&p, &mut work).is_err());
    }

    #[test]
    fn layer_indices_that_overflow_are_no_data() {
        // Review: an index times the width overflowed (a panic in debug builds).
        let l = Layer {
            values: vec![0.0, 0.0, 1.0],
            index: Some(vec![i64::MAX, -1, 0]),
            mapping: Mapping::PolygonVertex,
            width: 3,
        };
        assert_eq!(l.get(0, 0, 0), None);
        assert_eq!(l.get(1, 0, 0), None);
        assert_eq!(l.get(2, 0, 0), Some([0.0, 0.0, 1.0]));
        let l = Layer {
            values: vec![0.0; 6],
            index: Some(vec![(usize::MAX / 2) as i64]),
            mapping: Mapping::AllSame,
            width: 2,
        };
        assert_eq!(l.get(0, 0, 0), None);
    }

    #[test]
    fn influences_keep_the_eight_largest() {
        let mut v = Vec::new();
        // One joint listed a million times stays one influence.
        for _ in 0..1_000_000 {
            add_influence(&mut v, 3, 0.5);
        }
        assert_eq!(v, [(3, 0.5)]);
        for j in 0..20u16 {
            add_influence(&mut v, j + 10, f64::from(j));
        }
        assert_eq!(v.len(), 8);
        let mut w: Vec<f64> = v.iter().map(|e| e.1).collect();
        w.sort_by(f64::total_cmp);
        assert_eq!(w, [12.0, 13.0, 14.0, 15.0, 16.0, 17.0, 18.0, 19.0]);
    }

    fn local(inherit: i64, t: [f64; 3], r: [f64; 3], s: [f64; 3]) -> Local {
        Local {
            t,
            r,
            s,
            order: 0,
            pre: [0.0; 3],
            post: [0.0; 3],
            r_offset: [0.0; 3],
            r_pivot: [0.0; 3],
            s_offset: [0.0; 3],
            s_pivot: [0.0; 3],
            inherit,
        }
    }

    fn close(a: &Xf, b: &Xf) -> bool {
        a.m.iter()
            .flatten()
            .zip(b.m.iter().flatten())
            .all(|(x, y)| (x - y).abs() < 1e-9)
    }

    #[test]
    fn inheritance_types_follow_the_fbx_sdk() {
        // A parent scaled (3, 1, 1) and a child turned 45° about Z, 1 along X.
        let parent = local(1, [0.0; 3], [0.0; 3], [3.0, 1.0, 1.0]);
        let pm = parent.matrix();
        let (_, pw) = inherit(&parent, &pm, None);
        let world = |l: &Local| {
            let (loc, w) = inherit(l, &l.matrix(), Some((&pw, parent.s)));
            // The local over the parent's world is the child's world.
            assert!(close(&linear(&loc.then(&pm)), &w));
            (loc, w)
        };
        let (sq, cq) = (0.5f64.sqrt(), 0.5f64.sqrt());
        // RSrs: the plain product (the parent's scale shears the turned child).
        let (loc, w) = world(&local(1, [1.0, 0.0, 0.0], [0.0, 0.0, 45.0], [1.0; 3]));
        assert!(close(
            &loc,
            &local(1, [1.0, 0.0, 0.0], [0.0, 0.0, 45.0], [1.0; 3]).matrix()
        ));
        assert!((w.m[0][0] - 3.0 * cq).abs() < 1e-12 && (w.m[0][1] - sq).abs() < 1e-12);
        // RrSs (review): the parent's scale after the child's rotation, PR·Lr·PS·Ls:
        // the child's axes stay square, x stretched 3 times before it turns.
        let (loc, w) = world(&local(0, [1.0, 0.0, 0.0], [0.0, 0.0, 45.0], [1.0; 3]));
        assert!((w.m[0][0] - 3.0 * cq).abs() < 1e-12 && (w.m[0][1] - 3.0 * sq).abs() < 1e-12);
        assert!((w.m[1][0] + sq).abs() < 1e-12 && (w.m[1][1] - cq).abs() < 1e-12);
        // Its translation is still in the parent's (scaled) space.
        assert_eq!(loc.m[3], [1.0, 0.0, 0.0]);
        // Rrs (review): no parent scale on the child's own axes, but its translation
        // still scaled by it (1 along X is 3 in the world).
        let (loc, w) = world(&local(2, [1.0, 0.0, 0.0], [0.0, 0.0, 45.0], [1.0; 3]));
        assert!(close(&w, &super::super::scene::euler([0.0, 0.0, 45.0], 0)));
        assert_eq!(loc.m[3], [1.0, 0.0, 0.0]);
        assert_eq!(loc.then(&pm).m[3], [3.0, 0.0, 0.0]);
        // A uniform parent scale: RrSs is the plain product, exactly.
        let up = local(1, [0.0; 3], [0.0; 3], [2.0; 3]);
        let (_, upw) = inherit(&up, &up.matrix(), None);
        let c = local(0, [1.0, 2.0, 3.0], [10.0, 20.0, 30.0], [1.0, 2.0, 3.0]);
        assert_eq!(inherit(&c, &c.matrix(), Some((&upw, up.s))).0, c.matrix());
    }
}
