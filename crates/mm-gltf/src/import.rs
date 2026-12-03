//! glTF 2.0 → an actor or prop template ([`NewTemplate`]). See `docs/import.md`.
//!
//! 3D Movie Maker actors are rigid hierarchies of body parts: every part has a model, a
//! matrix relative to its parent per cel, and a material per costume. The mapping:
//!
//! * **Body parts.** Every node with a mesh is a body part; its parent part is the nearest
//!   ancestor that is one (nodes without meshes in between are folded into the part's
//!   matrices). A mesh with several materials becomes one part per material (the others
//!   children of the first, with an identity matrix): a `BMDL` has one material.
//!   Skinned meshes are cut up: each triangle goes to the joint with the largest total
//!   weight over its corners, and each joint that gets triangles becomes a part, its
//!   vertices brought into the joint's space by the inverse bind matrix. Nodes may carry
//!   `3dmm_*` extras (see [`crate::keys`]) that our exporter writes; they make the round
//!   trip exact and can be set as Blender custom properties.
//! * **Space.** Template space is glTF space turned by the inverse of the rest orientation
//!   (`TMPLF`; by default `ya = 90°`, as on every shipped actor, which turns glTF's front,
//!   +Z, to the template's −X), scaled by the import scale (default
//!   [`crate::UNITS_PER_METRE`]; `height` makes the first pose that tall).
//! * **Actions.** Each animation is sampled at [`crate::CELS_PER_SECOND`] (one key per
//!   cel). A part hidden by a scale of 0 shows an empty model in that cel. The distance per
//!   cel (`dwr`) comes from the animation's extras, from [`ImportOptions::step`], or from
//!   the root part's horizontal motion, which is then removed (3DMM moves the actor along
//!   its path); without motion the action is stationary (`factnStatic`, `dwr` 2.5 like
//!   the shipped ones). A file without animations gets one stationary one-cel action.
//! * **Materials.** Solid colours become the nearest palette ramp, textures are quantised
//!   to the studio palette's shared range ([`crate::quant`]); `KHR_texture_transform`
//!   becomes the `TXXF`. `KHR_materials_variants` become costumes: variants named
//!   `set S costume C` ([`crate::variant_name`]) are body part set S's choices; any other
//!   variant is one more choice for every body part set it changes.

use std::collections::{BTreeMap, HashMap};

use gltf::Gltf;
use gltf::accessor::DataType;
use gltf::animation::{Interpolation, Property};
use gltf::mesh::Mode;
use mm_core::{Error, Result};
use mm_image::Palette;
use mm_math::{Fixed, FixedMat23, FixedMat34};
use mm_model::tmpl::{
    CHID_MODEL_NIL, Cel, CelPart, FACTN_ROTATE_Y, FACTN_STATIC, FTMPL_ONLY_CUSTOM_COSTUMES,
    FTMPL_PROP, TemplateHeader,
};
use mm_model::{
    MaterialRecord, Model, NewAction, NewCostume, NewCostumePart, NewMaterial, NewTemplate,
    PreparedVertex,
};
use serde_json::Value;

use crate::keys;
use crate::quant::{self, Quantizer};
use crate::xf::{Xf, slerp};

/// Actor or prop.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Kind {
    /// An actor (`ftmplOnlyCustomCostumes`: only its own costumes).
    #[default]
    Actor,
    /// A prop (`ftmplProp`).
    Prop,
}

impl Kind {
    /// `"actor"` or `"prop"`.
    pub fn name(self) -> &'static str {
        match self {
            Kind::Actor => "actor",
            Kind::Prop => "prop",
        }
    }

    /// From `"actor"` / `"prop"`.
    pub fn parse(s: &str) -> Option<Kind> {
        match s.to_ascii_lowercase().as_str() {
            "actor" => Some(Kind::Actor),
            "prop" => Some(Kind::Prop),
            _ => None,
        }
    }
}

/// How to import.
#[derive(Debug, Clone, PartialEq)]
pub struct ImportOptions {
    /// The template's name (default: the root node's `3dmm_name`, else the name of the
    /// scene's only root node, else [`DEFAULT_NAME`]).
    pub name: Option<String>,
    /// Actor or prop (default: the root node's `3dmm_kind`, else actor).
    pub kind: Option<Kind>,
    /// 3DMM units per glTF unit (metre). Default: the file's `3dmm_units_per_meter`, else
    /// [`crate::UNITS_PER_METRE`].
    pub scale: Option<f64>,
    /// Scale so that the first pose is this many 3DMM units tall (overrides `scale`).
    pub height: Option<f64>,
    /// Cels per second when sampling animations.
    pub fps: f64,
    /// Distance per cel (3DMM units) of every animation that has none in its extras:
    /// they become moving actions.
    pub step: Option<f64>,
    /// Floyd–Steinberg dithering when quantising textures.
    pub dither: bool,
    /// Textures larger than this (either side) are scaled down.
    pub max_texture: u32,
    /// The scene to import (default: the file's default scene, else the first).
    pub scene: Option<usize>,
    /// Keep nodes named as Unreal's collision hulls and sockets (`UCX_`, `UBX_`, `USP_`,
    /// `UCP_`, `SOCKET_`); by default they and their children are left out.
    pub keep_helpers: bool,
}

impl Default for ImportOptions {
    fn default() -> Self {
        ImportOptions {
            name: None,
            kind: None,
            scale: None,
            height: None,
            fps: crate::CELS_PER_SECOND,
            step: None,
            dither: false,
            max_texture: 512,
            scene: None,
            keep_helpers: false,
        }
    }
}

/// An imported template.
#[derive(Debug, Clone)]
pub struct Imported {
    pub template: NewTemplate,
    pub kind: Kind,
    /// Things that were approximated or left out.
    pub warnings: Vec<String>,
}

/// Reads a resource a `.gltf` names by relative URI (buffers, images).
pub type Resolver<'a> = &'a dyn Fn(&str) -> Result<Vec<u8>>;

/// Limits on what a file may make us do (checked before allocating).
pub(crate) const MAX_INPUT: usize = 512 << 20;
pub(crate) const MAX_NODES: usize = 65_536;
const MAX_ELEMENTS: usize = 4 << 20;
/// Most accessor components decoded in all (each accessor once: they are cached).
const MAX_TOTAL_ELEMENTS: usize = 24 << 20;
/// Most vertices of geometry in all (a mesh is copied into every node that uses it).
const MAX_TOTAL_VERTICES: usize = 4 << 20;
/// Most sampled transforms kept at once: sampled nodes (or body parts) × cels of every
/// action. A real actor needs well under 1 % of this.
const MAX_SAMPLES: usize = 2 << 20;
/// Most costume choices of one body part set (`3dmm_costume`, variant names).
pub const MAX_CHOICES: usize = 256;
const MAX_CELS: usize = 3_600;
/// `JOINTS_n` / `WEIGHTS_n` sets read per skinned primitive (four influences each).
const MAX_INFLUENCE_SETS: u32 = 8;
const MAX_ANIMATIONS: usize = 256;
const MAX_TEXTURE_PIXELS: u64 = 4096 * 4096;
/// The template name when neither the options nor the file give one.
pub const DEFAULT_NAME: &str = "Imported";
/// The `dwr` the shipped stationary actions have (2.5 units).
const STATIC_DWR: i32 = 0x28000;
/// Most vertices or faces in one model (`MODLF` counts are shorts).
const MAX_MODEL: usize = i16::MAX as usize;

fn bad(m: impl Into<String>) -> Error {
    Error::invalid(m.into())
}

/// Read a file a `.gltf` names by (percent-decoded) relative URI, from `base` (the
/// `.gltf`'s directory). Only paths inside `base` are read: an absolute path, a drive or
/// UNC prefix, or a `..` component is refused, so a file cannot make us read others.
pub fn read_relative(base: &std::path::Path, uri: &str) -> Result<Vec<u8>> {
    use std::path::Component;
    let rel = std::path::Path::new(uri);
    // `\` separates too on Windows; refuse it everywhere so files behave the same.
    let escapes = uri.contains('\\')
        || uri.contains(':')
        || rel
            .components()
            .any(|c| !matches!(c, Component::Normal(_) | Component::CurDir));
    if uri.is_empty() || escapes {
        return Err(bad(format!(
            "{uri:?}: a glTF may only name files in its own directory (no absolute paths or '..')"
        )));
    }
    let p = base.join(rel);
    std::fs::read(&p).map_err(|e| Error::not_found(format!("{}: {e}", p.display())))
}

/// Import a glTF (`.glb` bytes, or `.gltf` JSON with `resolve` for its other files) or
/// an FBX (binary or ASCII, told by its bytes; `resolve` reads textures beside it; see
/// [`crate::fbx`]).
pub fn import(
    data: &[u8],
    resolve: Option<Resolver<'_>>,
    opts: &ImportOptions,
) -> Result<Imported> {
    if crate::fbx::is_fbx(data) {
        return crate::fbx::import_with_animations(
            crate::fbx::Named { name: "", data },
            &[],
            resolve,
            opts,
        );
    }
    import_gltf(data, resolve, opts)
}

/// Import a glTF only.
pub(crate) fn import_gltf(
    data: &[u8],
    resolve: Option<Resolver<'_>>,
    opts: &ImportOptions,
) -> Result<Imported> {
    if data.len() > MAX_INPUT {
        return Err(Error::too_large("glTF file larger than 512 MiB"));
    }
    if !(opts.fps > 0.0 && opts.fps <= 240.0) {
        return Err(bad("cel rate must be in (0, 240]"));
    }
    let g = parse(data)?;
    let buffers = load_buffers(&g, resolve)?;
    let mut cx = Cx {
        g: &g,
        buffers: Buffers::new(buffers),
        vertices: 0,
        resolve,
        opts,
        warnings: Vec::new(),
        palette: Palette::studio(),
    };
    cx.run()
}

/// `Gltf::from_slice`, with the checks its validation misses done first (each found by
/// fuzzing; the `gltf` crate panics on them later): `gltf-json` 1.4's primitive hook
/// indexes the accessors by `POSITION` unchecked, animation channel targets (node, path)
/// and `KHR_materials_variants` mapping materials are not validated at all.
pub(crate) fn parse(data: &[u8]) -> Result<Gltf> {
    use gltf::json::validation::{Checked, Validate};
    let (json, blob) = match data.starts_with(b"glTF") {
        true => split_glb(data)?,
        false => (data, None),
    };
    let json: gltf::json::Root =
        gltf::json::deserialize::from_slice(json).map_err(|e| bad(format!("glTF: {e}")))?;
    let g = Gltf {
        document: gltf::Document::from_json_without_validation(json),
        blob: blob.map(<[u8]>::to_vec),
    };
    let root = g.document.as_json();
    let n = root.accessors.len();
    for m in &root.meshes {
        for p in &m.primitives {
            for (sem, a) in &p.attributes {
                if a.value() >= n {
                    return Err(bad(format!(
                        "glTF: attribute {sem:?} uses accessor {}, of {n}",
                        a.value()
                    )));
                }
            }
            let mappings = p
                .extensions
                .as_ref()
                .and_then(|e| e.khr_materials_variants.as_ref());
            for m in mappings.iter().flat_map(|v| &v.mappings) {
                if m.material as usize >= root.materials.len() {
                    return Err(bad(format!(
                        "glTF: a variant mapping uses material {}",
                        m.material
                    )));
                }
            }
        }
    }
    for (ai, a) in root.animations.iter().enumerate() {
        for c in &a.channels {
            if c.target.node.value() >= root.nodes.len()
                || matches!(c.target.path, Checked::Invalid)
            {
                return Err(bad(format!(
                    "glTF: animation {ai}: a channel's target is invalid"
                )));
            }
        }
    }
    let mut errors = Vec::new();
    root.validate(root, gltf::json::Path::new, &mut |path, e| {
        if errors.len() < 8 {
            errors.push(format!("{}: {e}", path()));
        }
    });
    if !errors.is_empty() {
        return Err(bad(format!("glTF: {}", errors.join("; "))));
    }
    Ok(g)
}

/// A `.glb`'s JSON and BIN chunks (our own reader: `gltf` 1.4's overflows on a header
/// length under 12).
fn split_glb(data: &[u8]) -> Result<(&[u8], Option<&[u8]>)> {
    let u32_at = |at: usize| -> Option<usize> {
        data.get(at..at + 4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize)
    };
    let version = u32_at(4).ok_or_else(|| bad("GLB: truncated header"))?;
    if version != 2 {
        return Err(bad(format!(
            "GLB version {version} (glTF 2.0 is version 2)"
        )));
    }
    let length = u32_at(8).ok_or_else(|| bad("GLB: truncated header"))?;
    if length < 12 || length > data.len() {
        return Err(bad(format!(
            "GLB: length {length}, file {} bytes",
            data.len()
        )));
    }
    let data = &data[..length];
    let (mut json, mut bin) = (None, None);
    let mut at = 12;
    while at + 8 <= data.len() {
        let len = u32_at(at).ok_or_else(|| bad("GLB: truncated chunk"))?;
        let kind = &data[at + 4..at + 8];
        let end = (at + 8).checked_add(len).filter(|&e| e <= data.len());
        let body = end
            .map(|e| &data[at + 8..e])
            .ok_or_else(|| bad("GLB: chunk past the end"))?;
        match kind {
            b"JSON" if json.is_none() => json = Some(body),
            b"BIN\0" if bin.is_none() && json.is_some() => bin = Some(body),
            _ => {}
        }
        // `end` ≤ the data's length, so this cannot overflow.
        at = (at + 8 + len).next_multiple_of(4);
    }
    Ok((json.ok_or_else(|| bad("GLB without a JSON chunk"))?, bin))
}

pub(crate) fn load_buffers(g: &Gltf, resolve: Option<Resolver<'_>>) -> Result<Vec<Vec<u8>>> {
    let mut out = Vec::new();
    for b in g.document.buffers() {
        let data = match b.source() {
            gltf::buffer::Source::Bin => g
                .blob
                .clone()
                .ok_or_else(|| bad("GLB without a BIN chunk"))?,
            gltf::buffer::Source::Uri(uri) => fetch_uri(uri, resolve)?,
        };
        if data.len() < b.length() {
            return Err(bad(format!(
                "buffer {}: {} bytes, {} declared",
                b.index(),
                data.len(),
                b.length()
            )));
        }
        out.push(data);
    }
    Ok(out)
}

fn fetch_uri(uri: &str, resolve: Option<Resolver<'_>>) -> Result<Vec<u8>> {
    if let Some(rest) = uri.strip_prefix("data:") {
        let (meta, payload) = rest.split_once(',').ok_or_else(|| bad("bad data URI"))?;
        if !meta.ends_with(";base64") {
            return Err(bad("data URI is not base64"));
        }
        return base64(payload);
    }
    match resolve {
        Some(r) => r(&percent_decode(uri)),
        None => Err(bad(format!(
            "external file {uri:?} (use a .glb, or open the .gltf from disk)"
        ))),
    }
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let Some(v) = std::str::from_utf8(&b[i + 1..(i + 3).min(b.len())])
                .ok()
                .and_then(|h| u8::from_str_radix(h, 16).ok())
        {
            out.push(v);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn base64(s: &str) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in s.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' | b'\r' | b'\n' | b' ' => continue,
            _ => return Err(bad("bad base64 in a data URI")),
        };
        acc = (acc << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------------------------------
// Accessors

fn comp_size(t: DataType) -> usize {
    match t {
        DataType::I8 | DataType::U8 => 1,
        DataType::I16 | DataType::U16 => 2,
        DataType::U32 | DataType::F32 => 4,
    }
}

fn read_comp(b: &[u8], t: DataType, normalized: bool) -> f64 {
    match t {
        DataType::I8 => {
            let v = f64::from(b[0] as i8);
            if normalized { (v / 127.0).max(-1.0) } else { v }
        }
        DataType::U8 => {
            let v = f64::from(b[0]);
            if normalized { v / 255.0 } else { v }
        }
        DataType::I16 => {
            let v = f64::from(i16::from_le_bytes([b[0], b[1]]));
            if normalized {
                (v / 32767.0).max(-1.0)
            } else {
                v
            }
        }
        DataType::U16 => {
            let v = f64::from(u16::from_le_bytes([b[0], b[1]]));
            if normalized { v / 65535.0 } else { v }
        }
        DataType::U32 => {
            let v = f64::from(u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
            if normalized { v / 4_294_967_295.0 } else { v }
        }
        DataType::F32 => f64::from(f32::from_le_bytes([b[0], b[1], b[2], b[3]])),
    }
}

/// The bytes of a buffer view, checked against the buffer.
fn view_bytes<'b>(buffers: &'b [Vec<u8>], v: &gltf::buffer::View<'_>) -> Result<&'b [u8]> {
    let b = buffers
        .get(v.buffer().index())
        .ok_or_else(|| bad("buffer view of a missing buffer"))?;
    let end = v
        .offset()
        .checked_add(v.length())
        .ok_or_else(|| bad("buffer view overflows"))?;
    b.get(v.offset()..end)
        .ok_or_else(|| bad("buffer view past the end of its buffer"))
}

/// Read `count × comps` values from a strided view region.
#[allow(clippy::too_many_arguments)]
fn read_strided(
    bytes: &[u8],
    offset: usize,
    stride: Option<usize>,
    count: usize,
    comps: usize,
    t: DataType,
    normalized: bool,
    out: &mut [f64],
) -> Result<()> {
    let cs = comp_size(t);
    let elem = cs * comps;
    let stride = stride.unwrap_or(elem);
    if stride < elem && count > 1 {
        return Err(bad("accessor stride smaller than its element"));
    }
    if count > 0 {
        let need = offset
            .checked_add(
                (count - 1)
                    .checked_mul(stride)
                    .ok_or_else(|| bad("accessor overflows"))?,
            )
            .and_then(|v| v.checked_add(elem))
            .ok_or_else(|| bad("accessor overflows"))?;
        if need > bytes.len() {
            return Err(bad("accessor past the end of its buffer view"));
        }
    }
    for i in 0..count {
        let at = offset + i * stride;
        for k in 0..comps {
            out[i * comps + k] = read_comp(&bytes[at + k * cs..], t, normalized);
        }
    }
    Ok(())
}

/// Every element of an accessor as `f64`s, `comps` per element (sparse substitution
/// included). Integers are converted as stored, or normalised when the accessor says so.
/// The buffers, and every accessor decoded so far (by index) within one budget.
pub(crate) struct Buffers {
    data: Vec<Vec<u8>>,
    cache: std::cell::RefCell<HashMap<usize, Rc<Decoded>>>,
    decoded: std::cell::Cell<usize>,
}

/// An accessor's components, flat, and how many make an element.
struct Decoded {
    values: Vec<f64>,
    comps: usize,
}

impl Buffers {
    pub(crate) fn new(data: Vec<Vec<u8>>) -> Buffers {
        Buffers {
            data,
            cache: Default::default(),
            decoded: Default::default(),
        }
    }
}

use std::rc::Rc;

fn accessor(buffers: &Buffers, a: &gltf::Accessor<'_>) -> Result<Rc<Decoded>> {
    if let Some(d) = buffers.cache.borrow().get(&a.index()) {
        return Ok(d.clone());
    }
    let comps = a.dimensions().multiplicity();
    let count = a.count();
    let total = count
        .checked_mul(comps)
        .filter(|&n| n <= MAX_ELEMENTS)
        .ok_or_else(|| Error::too_large("accessor too large"))?;
    let sum = buffers.decoded.get().saturating_add(total).saturating_add(
        a.sparse()
            .map_or(0, |s| s.count().saturating_mul(comps + 1)),
    );
    if sum > MAX_TOTAL_ELEMENTS {
        return Err(Error::too_large("the accessors are too large in all"));
    }
    buffers.decoded.set(sum);
    let buffers_data = &buffers.data;
    let mut out = vec![0.0; total];
    if let Some(v) = a.view() {
        let bytes = view_bytes(buffers_data, &v)?;
        read_strided(
            bytes,
            a.offset(),
            v.stride(),
            count,
            comps,
            a.data_type(),
            a.normalized(),
            &mut out,
        )?;
    }
    if let Some(s) = a.sparse() {
        let n = s.count();
        if n > count {
            return Err(bad("sparse accessor with more substitutions than elements"));
        }
        let iv = s.indices();
        let it = match iv.index_type() {
            gltf::accessor::sparse::IndexType::U8 => DataType::U8,
            gltf::accessor::sparse::IndexType::U16 => DataType::U16,
            gltf::accessor::sparse::IndexType::U32 => DataType::U32,
        };
        let mut idx = vec![0.0; n];
        read_strided(
            view_bytes(buffers_data, &iv.view())?,
            iv.offset(),
            None,
            n,
            1,
            it,
            false,
            &mut idx,
        )?;
        let vv = s.values();
        let mut vals = vec![0.0; n * comps];
        read_strided(
            view_bytes(buffers_data, &vv.view())?,
            vv.offset(),
            None,
            n,
            comps,
            a.data_type(),
            a.normalized(),
            &mut vals,
        )?;
        for (j, &i) in idx.iter().enumerate() {
            let i = i as usize;
            if i >= count {
                return Err(bad("sparse index out of range"));
            }
            out[i * comps..(i + 1) * comps].copy_from_slice(&vals[j * comps..(j + 1) * comps]);
        }
    }
    let d = Rc::new(Decoded { values: out, comps });
    buffers.cache.borrow_mut().insert(a.index(), d.clone());
    Ok(d)
}

fn accessor_n<const N: usize>(buffers: &Buffers, a: &gltf::Accessor<'_>) -> Result<Vec<[f64; N]>> {
    let d = accessor(buffers, a)?;
    let (v, comps) = (&d.values, d.comps);
    if comps != N {
        return Err(bad(format!(
            "accessor {} has {comps} components, expected {N}",
            a.index()
        )));
    }
    Ok(v.as_chunks::<N>().0.to_vec())
}

fn accessor_scalars(buffers: &Buffers, a: &gltf::Accessor<'_>) -> Result<Rc<Decoded>> {
    let d = accessor(buffers, a)?;
    if d.comps != 1 {
        return Err(bad(format!("accessor {} is not scalar", a.index())));
    }
    Ok(d)
}

// ---------------------------------------------------------------------------------------
// Geometry

/// Triangles with one material (and its variant mappings), in some node's space.
#[derive(Debug, Clone, Default)]
pub(crate) struct Geo {
    pub(crate) positions: Vec<[f64; 3]>,
    pub(crate) normals: Vec<[f64; 3]>,
    pub(crate) uvs: Vec<[f64; 2]>,
    pub(crate) tris: Vec<[u32; 3]>,
    /// Each vertex's index in its primitive's accessors (skin weights are looked up by
    /// it; coincident vertices may have different weights).
    orig: Vec<u32>,
    pub(crate) material: Option<usize>,
    /// `(variant, material)` pairs, sorted.
    mappings: Vec<(usize, Option<usize>)>,
}

impl Geo {
    fn key(&self) -> (Option<usize>, Vec<(usize, Option<usize>)>) {
        (self.material, self.mappings.clone())
    }

    fn append(&mut self, o: &Geo) {
        let base = self.positions.len() as u32;
        self.positions.extend_from_slice(&o.positions);
        self.normals.extend_from_slice(&o.normals);
        self.uvs.extend_from_slice(&o.uvs);
        self.orig.extend_from_slice(&o.orig);
        self.tris.extend(o.tris.iter().map(|t| t.map(|v| v + base)));
    }

    /// The triangles `tris` only, with their vertices renumbered.
    fn subset(&self, tris: impl Iterator<Item = [u32; 3]>) -> Geo {
        let mut map: HashMap<u32, u32> = HashMap::new();
        let mut g = Geo {
            material: self.material,
            mappings: self.mappings.clone(),
            ..Geo::default()
        };
        for t in tris {
            let t = t.map(|v| {
                *map.entry(v).or_insert_with(|| {
                    let i = v as usize;
                    g.positions.push(self.positions[i]);
                    g.normals.push(self.normals[i]);
                    g.uvs.push(self.uvs[i]);
                    g.orig.push(self.orig[i]);
                    (g.positions.len() - 1) as u32
                })
            });
            g.tris.push(t);
        }
        g
    }

    /// Split into pieces a `BMDL` can hold.
    fn split(self) -> Vec<Geo> {
        if self.positions.len() <= MAX_MODEL && self.tris.len() <= MAX_MODEL {
            return vec![self];
        }
        let mut out = Vec::new();
        let mut start = 0;
        while start < self.tris.len() {
            // Each triangle adds at most 3 vertices.
            let end = (start + MAX_MODEL / 3).min(self.tris.len());
            out.push(self.subset(self.tris[start..end].iter().copied()));
            start = end;
        }
        out
    }

    /// The model, with positions scaled by `s` and transformed by `xf` (normals by its
    /// normal matrix).
    fn model(&self, s: f64) -> Result<Model> {
        let reach = self
            .positions
            .iter()
            .map(|p| p.iter().map(|v| (v * s).powi(2)).sum::<f64>().sqrt())
            .fold(0.0, f64::max);
        if reach.is_nan() || reach >= mm_model::bmdl::MAX_EXTENT {
            return Err(Error::too_large(format!(
                "a body part reaches {reach:.0} units from its origin; 3D Movie Maker's 16.16 models hold less than {} (import with a smaller --scale or --height)",
                mm_model::bmdl::MAX_EXTENT
            )));
        }
        let vs: Vec<PreparedVertex> = (0..self.positions.len())
            .map(|i| PreparedVertex {
                position: self.positions[i].map(|v| (v * s) as f32),
                normal: self.normals[i].map(|v| v as f32),
                uv: self.uvs[i].map(|v| v as f32),
            })
            .collect();
        let tris: Vec<[u16; 3]> = self.tris.iter().map(|t| t.map(|v| v as u16)).collect();
        Model::prepared(&vs, &tris)
    }

    fn transformed(&self, xf: &Xf) -> Geo {
        let nm = xf
            .normal_matrix()
            .unwrap_or([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]);
        let mut g = self.clone();
        for p in &mut g.positions {
            *p = xf.point(*p);
        }
        for n in &mut g.normals {
            let v = [
                n[0] * nm[0][0] + n[1] * nm[1][0] + n[2] * nm[2][0],
                n[0] * nm[0][1] + n[1] * nm[1][1] + n[2] * nm[2][1],
                n[0] * nm[0][2] + n[1] * nm[1][2] + n[2] * nm[2][2],
            ];
            *n = normalize(v);
        }
        g
    }
}

fn normalize(v: [f64; 3]) -> [f64; 3] {
    let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if l > 1e-20 && l.is_finite() {
        v.map(|x| x / l)
    } else {
        [0.0, 1.0, 0.0]
    }
}

/// Merge geometries with the same material (and mappings).
fn group(geos: Vec<Geo>) -> Vec<Geo> {
    let mut out: Vec<Geo> = Vec::new();
    for g in geos {
        match out.iter_mut().find(|o| o.key() == g.key()) {
            Some(o) => o.append(&g),
            None => out.push(g),
        }
    }
    out
}

// ---------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq)]
enum Role {
    /// A body part (with geometry or a `3dmm_part` marker).
    Part,
    /// One of the parent part's models (`3dmm_model`).
    Model,
    /// The parent part's accessory for costume choice N (`3dmm_costume`).
    Costume(usize),
    /// Neither: its transform folds into the parts below it.
    Transform,
}

#[derive(Debug, Clone, Default)]
struct NodeInfo {
    parent: Option<usize>,
    extras: serde_json::Map<String, Value>,
    /// Geometry in the node's space, grouped by material.
    geos: Vec<Geo>,
    /// TRS (or matrix) at rest.
    rest_t: [f64; 3],
    rest_r: [f64; 4],
    rest_s: [f64; 3],
    rest_matrix: Option<Xf>,
}

/// One body part of the result.
#[derive(Debug, Clone)]
struct Part {
    node: usize,
    /// Which of the node's geometry pieces (sub-parts after the first sit at identity).
    geo: Option<usize>,
    sub: bool,
    parent: Option<usize>,
    set: i16,
    /// Model variants: (node, model chid).
    variants: Vec<(usize, Option<usize>)>,
    /// Accessories: (choice, node, model, geo of the node for its material).
    costumes: Vec<(usize, usize, Option<usize>)>,
    /// The part's own model chid.
    model: Option<usize>,
}

struct Sampler {
    node: usize,
    property: Property,
    interp: Interpolation,
    /// Key times (a scalar accessor, shared with other channels that use it).
    times: Rc<Decoded>,
    /// Key values, flat: `comps` per key (3 per key for cubic splines).
    values: Rc<Decoded>,
}

impl Sampler {
    fn times(&self) -> &[f64] {
        &self.times.values
    }
}

pub(crate) struct Cx<'a> {
    g: &'a Gltf,
    buffers: Buffers,
    /// Vertices of geometry made so far ([`MAX_TOTAL_VERTICES`]).
    vertices: usize,
    resolve: Option<Resolver<'a>>,
    opts: &'a ImportOptions,
    pub(crate) warnings: Vec<String>,
    palette: Palette,
}

fn extras_of(e: &gltf::json::Extras) -> serde_json::Map<String, Value> {
    e.as_ref()
        .and_then(|raw| serde_json::from_str::<Value>(raw.get()).ok())
        .and_then(|v| match v {
            Value::Object(m) => Some(m),
            _ => None,
        })
        .unwrap_or_default()
}

fn ext_i64(m: &serde_json::Map<String, Value>, k: &str) -> Option<i64> {
    m.get(k).and_then(|v| {
        v.as_i64()
            .or_else(|| v.as_f64().filter(|f| f.fract() == 0.0).map(|f| f as i64))
    })
}

impl<'a> Cx<'a> {
    /// A context for reading `g` (the room importer's way in).
    pub(crate) fn new(
        g: &'a Gltf,
        buffers: Buffers,
        resolve: Option<Resolver<'a>>,
        opts: &'a ImportOptions,
    ) -> Cx<'a> {
        Cx {
            g,
            buffers,
            vertices: 0,
            resolve,
            opts,
            warnings: Vec::new(),
            palette: Palette::studio(),
        }
    }

    pub(crate) fn warn(&mut self, m: impl Into<String>) {
        let m = m.into();
        if !self.warnings.contains(&m) && self.warnings.len() < 64 {
            self.warnings.push(m);
        }
    }

    fn run(&mut self) -> Result<Imported> {
        let doc = &self.g.document;
        if doc.nodes().len() > MAX_NODES {
            return Err(Error::too_large("too many nodes"));
        }
        let scene = match self.opts.scene {
            Some(i) => doc
                .scenes()
                .nth(i)
                .ok_or_else(|| bad(format!("no scene {i}")))?,
            None => doc
                .default_scene()
                .or_else(|| doc.scenes().next())
                .ok_or_else(|| bad("the file has no scene"))?,
        };

        // The node tree, preorder from the scene's roots.
        let n_nodes = doc.nodes().len();
        let mut info: Vec<NodeInfo> = vec![NodeInfo::default(); n_nodes];
        let mut order = Vec::new();
        let mut seen = vec![false; n_nodes];
        let mut stack: Vec<(usize, Option<usize>)> =
            scene.nodes().map(|n| (n.index(), None)).collect();
        stack.reverse();
        let mut helpers = 0usize;
        while let Some((i, parent)) = stack.pop() {
            if seen[i] {
                return Err(bad(format!("node {i} appears twice in the scene")));
            }
            seen[i] = true;
            let node = doc.nodes().nth(i).ok_or_else(|| bad("missing node"))?;
            if !self.opts.keep_helpers && node.name().is_some_and(crate::fbx::is_unreal_helper) {
                helpers += 1;
                continue;
            }
            info[i].parent = parent;
            order.push(i);
            for c in node.children().collect::<Vec<_>>().into_iter().rev() {
                stack.push((c.index(), Some(i)));
            }
        }
        // From here on "seen" means "in the scene": helper subtrees are not.
        let seen: Vec<bool> = {
            let mut v = vec![false; n_nodes];
            for &i in &order {
                v[i] = true;
            }
            v
        };
        if helpers > 0 {
            self.warn(format!(
                "{helpers} collision or socket helper node(s) (UCX_, UBX_, USP_, UCP_, SOCKET_) left out"
            ));
        }
        if order.is_empty() {
            return Err(bad("the scene has no nodes"));
        }
        for &i in &order {
            let node = doc.nodes().nth(i).ok_or_else(|| bad("missing node"))?;
            let ni = &mut info[i];
            ni.extras = extras_of(node.extras());
            match node.transform() {
                gltf::scene::Transform::Decomposed {
                    translation,
                    rotation,
                    scale,
                } => {
                    ni.rest_t = translation.map(f64::from);
                    ni.rest_r = rotation.map(f64::from);
                    ni.rest_s = scale.map(f64::from);
                }
                gltf::scene::Transform::Matrix { matrix } => {
                    let c: [f64; 16] = std::array::from_fn(|k| f64::from(matrix[k / 4][k % 4]));
                    ni.rest_matrix = Some(Xf::from_column_major(&c));
                    ni.rest_r = [0.0, 0.0, 0.0, 1.0];
                    ni.rest_s = [1.0; 3];
                }
            }
        }

        // The template's own settings, from the root node's extras.
        let root_extras = match scene.nodes().len() {
            1 => info[order[0]].extras.clone(),
            _ => Default::default(),
        };
        let asset_units = self
            .g
            .document
            .as_json()
            .asset
            .extras
            .as_ref()
            .and_then(|r| serde_json::from_str::<Value>(r.get()).ok())
            .and_then(|v| v.get(keys::UNITS).and_then(Value::as_f64));
        let kind = self.opts.kind.unwrap_or_else(|| {
            root_extras
                .get(keys::KIND)
                .and_then(Value::as_str)
                .and_then(Kind::parse)
                .unwrap_or_default()
        });
        let rest: [u16; 3] = root_extras
            .get(keys::REST)
            .and_then(Value::as_array)
            .filter(|a| a.len() == 3)
            .and_then(|a| {
                let v: Vec<u16> = a
                    .iter()
                    .filter_map(|x| x.as_u64().and_then(|x| u16::try_from(x).ok()))
                    .collect();
                (v.len() == 3).then(|| [v[0], v[1], v[2]])
            })
            .unwrap_or([0, 0x4000, 0]);
        let header = TemplateHeader {
            order: mm_core::ByteOrder::Little,
            rest,
            pad: 0,
            flags: ext_i64(&root_extras, keys::TEMPLATE_FLAGS)
                .and_then(|v| u32::try_from(v).ok())
                .unwrap_or(match kind {
                    Kind::Actor => FTMPL_ONLY_CUSTOM_COSTUMES,
                    Kind::Prop => FTMPL_PROP,
                }),
        };
        let rest_inv = Xf::from_mat34(&header.rest_matrix())
            .inverse()
            .ok_or_else(|| bad("rest orientation is singular"))?;
        let name = self
            .opts
            .name
            .clone()
            .or_else(|| {
                root_extras
                    .get(keys::NAME)
                    .and_then(Value::as_str)
                    .map(crate::clean_name)
                    .filter(|n| !n.is_empty())
            })
            .or_else(|| {
                // A single root node's own name (Blender: the armature or top object;
                // Unreal: the mesh, its collision hulls beside it left out).
                let keep_helpers = self.opts.keep_helpers;
                let mut roots = scene.nodes().filter(|n| {
                    keep_helpers || !n.name().is_some_and(crate::fbx::is_unreal_helper)
                });
                match (roots.next(), roots.next()) {
                    (Some(r), None) => r.name().map(crate::clean_name).filter(|n| !n.is_empty()),
                    _ => None,
                }
            })
            .unwrap_or_else(|| DEFAULT_NAME.to_string());

        // Geometry: meshes in their nodes, skinned meshes cut up into their joints.
        let variant_count = doc.variants().map_or(0, |v| v.count());
        for &i in &order {
            let node = doc.nodes().nth(i).ok_or_else(|| bad("missing node"))?;
            let Some(mesh) = node.mesh() else {
                continue;
            };
            let mut geos = Vec::new();
            for p in mesh.primitives() {
                if let Some(g) = self.primitive(&p, variant_count)? {
                    geos.push(g);
                }
            }
            match node.skin() {
                None => info[i].geos.extend(geos),
                Some(skin) => {
                    for (joint, g) in self.skin(&node, &skin, &mesh, geos, variant_count)? {
                        if !seen.get(joint).copied().unwrap_or(false) {
                            self.warn("a skin joint outside the scene: its triangles are left out");
                            continue;
                        }
                        info[joint].geos.push(g);
                    }
                }
            }
        }
        for ni in &mut info {
            let g = std::mem::take(&mut ni.geos);
            ni.geos = group(g);
        }

        // Roles.
        let mut role = vec![Role::Transform; n_nodes];
        for &i in &order {
            let e = &info[i].extras;
            let parent_is_part = info[i].parent.is_some_and(|p| role[p] == Role::Part);
            role[i] = if parent_is_part && e.contains_key(keys::MODEL) {
                Role::Model
            } else if parent_is_part
                && let Some(c) = ext_i64(e, keys::COSTUME).and_then(|c| usize::try_from(c).ok())
            {
                Role::Costume(c)
            } else if !info[i].geos.is_empty() || e.contains_key(keys::PART) {
                Role::Part
            } else {
                Role::Transform
            };
        }

        // Body parts, in preorder (or by `3dmm_part`).
        let mut part_nodes: Vec<usize> = order
            .iter()
            .copied()
            .filter(|&i| role[i] == Role::Part)
            .collect();
        if !part_nodes.is_empty()
            && part_nodes
                .iter()
                .all(|&i| info[i].extras.contains_key(keys::PART))
        {
            part_nodes.sort_by_key(|&i| ext_i64(&info[i].extras, keys::PART).unwrap_or(0));
        }
        if part_nodes.is_empty() {
            return Err(bad("nothing to import: no node has a mesh"));
        }
        let mut part_of_node: HashMap<usize, usize> = HashMap::new();
        let mut parts: Vec<Part> = Vec::new();
        // Parents may come later in `3dmm_part` order; assign indices first.
        for &i in &part_nodes {
            part_of_node.insert(i, parts.len());
            parts.push(Part {
                node: i,
                geo: (!info[i].geos.is_empty()).then_some(0),
                sub: false,
                parent: None,
                set: 0,
                variants: Vec::new(),
                costumes: Vec::new(),
                model: None,
            });
        }
        let part_parent = |i: usize| -> Option<usize> {
            let mut p = info[i].parent;
            while let Some(q) = p {
                if let Some(&pi) = part_of_node.get(&q) {
                    return Some(pi);
                }
                p = info[q].parent;
            }
            None
        };
        for p in &mut parts {
            p.parent = part_parent(p.node);
        }
        // Sets: the node's own, else inherited from the parent part.
        let mut sets_done = vec![false; parts.len()];
        for &i in &order {
            if let Some(&pi) = part_of_node.get(&i) {
                let own = ext_i64(&info[i].extras, keys::SET)
                    .and_then(|s| i16::try_from(s).ok())
                    .filter(|&s| s >= 0);
                parts[pi].set = own.unwrap_or_else(|| {
                    parts[pi]
                        .parent
                        .filter(|&p| sets_done[p])
                        .map_or(0, |p| parts[p].set)
                });
                sets_done[pi] = true;
            }
        }
        // Model variants and accessories.
        for &i in &order {
            let Some(p) = info[i].parent.and_then(|p| part_of_node.get(&p).copied()) else {
                continue;
            };
            match role[i] {
                Role::Model => parts[p].variants.push((i, None)),
                Role::Costume(c) => parts[p].costumes.push((c, i, None)),
                _ => {}
            }
        }
        // Extra materials of a node: sub-parts at identity. Oversized models split too.
        let mut extra = Vec::new();
        for (pi, p) in parts.iter().enumerate() {
            for k in 1..info[p.node].geos.len() {
                extra.push((pi, k));
            }
        }
        for (pi, k) in extra {
            let p = &parts[pi];
            parts.push(Part {
                node: p.node,
                geo: Some(k),
                sub: true,
                parent: Some(pi),
                set: p.set,
                variants: Vec::new(),
                costumes: Vec::new(),
                model: None,
            });
        }
        if parts.len() > mm_model::template::MAX_PARTS {
            return Err(Error::too_large(format!(
                "{} body parts (at most {})",
                parts.len(),
                mm_model::template::MAX_PARTS
            )));
        }

        // Scale.
        let base_scale = self
            .opts
            .scale
            .or(asset_units)
            .unwrap_or(crate::UNITS_PER_METRE);
        if !(base_scale.is_finite() && base_scale > 0.0) {
            return Err(bad("scale must be positive"));
        }

        // Animations.
        let anims: Vec<gltf::Animation> = doc.animations().collect();
        if anims.len() > MAX_ANIMATIONS {
            return Err(Error::too_large("too many animations"));
        }
        let mut samplers_per: Vec<(String, serde_json::Map<String, Value>, Vec<Sampler>)> =
            Vec::new();
        for (ai, a) in anims.iter().enumerate() {
            let mut ss = Vec::new();
            for ch in a.channels() {
                let prop = ch.target().property();
                if prop == Property::MorphTargetWeights {
                    self.warn("morph target animation is left out");
                    continue;
                }
                let node = ch.target().node().index();
                if !seen[node] {
                    continue;
                }
                let s = ch.sampler();
                let times = accessor_scalars(&self.buffers, &s.input())?;
                let vals = accessor(&self.buffers, &s.output())?;
                let comps = vals.comps;
                let want = if prop == Property::Rotation { 4 } else { 3 };
                if comps != want {
                    return Err(bad(format!(
                        "animation {ai}: output with {comps} components"
                    )));
                }
                let interp = s.interpolation();
                let per_key = if interp == Interpolation::CubicSpline {
                    3
                } else {
                    1
                };
                let keys = &times.values;
                if vals.values.len() != keys.len() * want * per_key || keys.is_empty() {
                    return Err(bad(format!(
                        "animation {ai}: {} keys but {} values",
                        keys.len(),
                        vals.values.len() / want
                    )));
                }
                if keys.iter().any(|t| !t.is_finite()) || keys.windows(2).any(|w| w[1] < w[0]) {
                    return Err(bad(format!("animation {ai}: key times not increasing")));
                }
                ss.push(Sampler {
                    node,
                    property: prop,
                    interp,
                    times,
                    values: vals,
                });
            }
            let name = a
                .name()
                .map(crate::clean_name)
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| format!("Action {}", ai + 1));
            samplers_per.push((name, extras_of(a.extras()), ss));
        }

        // Only body part nodes, their model variants and their ancestors are sampled.
        let mut needed = vec![false; n_nodes];
        let mut mark = |mut at: Option<usize>| {
            while let Some(i) = at {
                if needed[i] {
                    break;
                }
                needed[i] = true;
                at = info[i].parent;
            }
        };
        for p in &parts {
            mark(Some(p.node));
            for &(v, _) in &p.variants {
                mark(Some(v));
            }
        }
        let sampled_order: Vec<usize> = order.iter().copied().filter(|&i| needed[i]).collect();
        let mut slot = vec![usize::MAX; n_nodes];
        for (k, &i) in sampled_order.iter().enumerate() {
            slot[i] = k;
        }

        // Sample: per action, per cel, every sampled node's world matrix and visibility.
        struct Sampled {
            name: String,
            extras: serde_json::Map<String, Value>,
            world: Vec<Vec<Xf>>,
            visible: Vec<Vec<bool>>,
            /// The cel count came from the extras (keep every cel).
            counted: bool,
        }
        let mut sampled = Vec::new();
        let mut samples = 0usize;
        let actions_src: Vec<(String, serde_json::Map<String, Value>, Vec<Sampler>)> =
            if samplers_per.is_empty() {
                vec![("At Rest".to_string(), Default::default(), Vec::new())]
            } else {
                samplers_per
            };
        for (name, extras, ss) in &actions_src {
            let t0 = ss
                .iter()
                .filter_map(|s| s.times().first())
                .copied()
                .fold(f64::INFINITY, f64::min);
            let t1 = ss
                .iter()
                .filter_map(|s| s.times().last())
                .copied()
                .fold(f64::NEG_INFINITY, f64::max);
            let (t0, t1) = if t0.is_finite() && t1.is_finite() {
                (t0, t1)
            } else {
                (0.0, 0.0)
            };
            let given = ext_i64(extras, keys::CELS)
                .and_then(|c| usize::try_from(c).ok())
                .filter(|&c| c > 0);
            let mut cels = match given {
                Some(c) => c,
                // Float to int casts saturate; keep it well inside usize before adding.
                None => {
                    ((t1 - t0) * self.opts.fps)
                        .round()
                        .min(2.0 * MAX_CELS as f64) as usize
                        + 1
                }
            };
            if cels > MAX_CELS {
                self.warn(format!("{name}: cut to {MAX_CELS} cels"));
                cels = MAX_CELS;
            }
            samples =
                samples.saturating_add(cels.saturating_mul(sampled_order.len().max(parts.len())));
            if samples > MAX_SAMPLES {
                return Err(Error::too_large(format!(
                    "{} body parts in {} sampled nodes over these animations' cels are too many transforms (at most {MAX_SAMPLES})",
                    parts.len(),
                    sampled_order.len()
                )));
            }
            let mut world = Vec::with_capacity(cels);
            let mut visible = Vec::with_capacity(cels);
            for k in 0..cels {
                let t = t0 + k as f64 / self.opts.fps;
                let (w, v) = self.pose(&info, &sampled_order, &slot, ss, t);
                world.push(w);
                visible.push(v);
            }
            sampled.push(Sampled {
                name: name.clone(),
                extras: extras.clone(),
                world,
                visible,
                counted: given.is_some(),
            });
        }

        // Height: scale the first pose to it.
        let scale = match self.opts.height {
            Some(h) if h.is_finite() && h > 0.0 => {
                let w0 = &sampled[0].world[0];
                let mut lo = f64::INFINITY;
                let mut hi = f64::NEG_INFINITY;
                for p in &parts {
                    if let Some(gi) = p.geo {
                        let m = w0[slot[p.node]].then(&rest_inv);
                        for q in &info[p.node].geos[gi].positions {
                            let y = m.point(*q)[1];
                            lo = lo.min(y);
                            hi = hi.max(y);
                        }
                    }
                }
                if hi > lo { h / (hi - lo) } else { base_scale }
            }
            Some(_) => return Err(bad("height must be positive")),
            None => base_scale,
        };

        // Models.
        let mut models: Vec<Model> = Vec::new();
        let mut model_ids: HashMap<Vec<u8>, usize> = HashMap::new();
        let mut add_model = |m: Model| -> Result<usize> {
            let bytes = mm_model::write::model(&m)?;
            if let Some(&i) = model_ids.get(&bytes) {
                return Ok(i);
            }
            models.push(m);
            model_ids.insert(bytes, models.len() - 1);
            Ok(models.len() - 1)
        };
        // Split oversized geometry into more sub-parts first.
        let mut pieces: Vec<Vec<Geo>> = parts
            .iter()
            .map(|p| {
                p.geo
                    .map(|g| info[p.node].geos[g].clone().split())
                    .unwrap_or_default()
            })
            .collect();
        let n0 = parts.len();
        for pi in 0..n0 {
            while pieces[pi].len() > 1 {
                let g = pieces[pi].pop().unwrap_or_default();
                let p = parts[pi].clone();
                parts.push(Part {
                    sub: true,
                    parent: Some(pi),
                    variants: Vec::new(),
                    costumes: Vec::new(),
                    ..p
                });
                pieces.push(vec![g]);
            }
        }
        if parts.len() > mm_model::template::MAX_PARTS {
            return Err(Error::too_large(format!("{} body parts", parts.len())));
        }
        for (pi, p) in parts.iter_mut().enumerate() {
            if let Some(g) = pieces[pi].first() {
                p.model = Some(add_model(g.model(scale)?)?);
            }
            for v in &mut p.variants {
                if let Some(g) = info[v.0].geos.first() {
                    if info[v.0].geos.len() > 1 {
                        self.warn("a model variant with several materials uses the first");
                    }
                    if g.positions.len() > MAX_MODEL || g.tris.len() > MAX_MODEL {
                        return Err(Error::too_large(
                            "a model variant is too large for one BMDL",
                        ));
                    }
                    v.1 = Some(add_model(g.model(scale)?)?);
                }
            }
            for c in &mut p.costumes {
                if let Some(g) = info[c.1].geos.first() {
                    if g.positions.len() > MAX_MODEL || g.tris.len() > MAX_MODEL {
                        return Err(Error::too_large("an accessory is too large for one BMDL"));
                    }
                    c.2 = Some(add_model(g.model(scale)?)?);
                } else {
                    // An accessory node without a mesh: an empty accessory model (the
                    // shipped templates have such placeholders; glTF has no empty mesh).
                    c.2 = Some(add_model(Model::prepared(&[], &[])?)?);
                }
            }
        }
        // Hidden parts show an empty model; its chid is filled in once we know it is needed.
        let empty = i16::MAX as usize;
        // An empty model only used as a fallback is harmless; keep chids stable.
        if models.len() >= i16::MAX as usize {
            return Err(Error::too_large("too many models"));
        }

        // Actions.
        let mut actions = Vec::new();
        for s in &sampled {
            let cels_n = s.world.len();
            if parts.len().saturating_mul(cels_n) > MAX_SAMPLES {
                return Err(Error::too_large(format!(
                    "{}: {} body parts over {cels_n} cels are too many transforms",
                    s.name,
                    parts.len()
                )));
            }
            // Local matrices per cel per part (template space, 3DMM units).
            let mut local: Vec<Vec<Xf>> = Vec::with_capacity(cels_n);
            for w in &s.world {
                let mut row = Vec::with_capacity(parts.len());
                for p in &parts {
                    let m = if p.sub {
                        Xf::IDENTITY
                    } else {
                        let wp = w[slot[p.node]];
                        match p.parent {
                            Some(q) => {
                                let mut qn = q;
                                while parts[qn].sub {
                                    qn = parts[qn].parent.unwrap_or(qn);
                                    if !parts[qn].sub {
                                        break;
                                    }
                                }
                                match w[slot[parts[qn].node]].inverse() {
                                    Some(inv) => wp.then(&inv),
                                    None => {
                                        self.warn("a part's parent has a singular transform");
                                        wp
                                    }
                                }
                            }
                            None => wp.then(&rest_inv),
                        }
                    };
                    row.push(m.scale_translation(scale));
                }
                local.push(row);
            }

            // Distance per cel and flags.
            let given_dwr: Option<Vec<i32>> = s
                .extras
                .get(keys::DWR)
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_i64().and_then(|x| i32::try_from(x).ok()))
                        .collect()
                })
                .filter(|v: &Vec<i32>| v.len() == cels_n);
            let given_flags =
                ext_i64(&s.extras, keys::ACTION_FLAGS).and_then(|v| u32::try_from(v).ok());
            let (mut dwr, flags) = match (given_dwr, self.opts.step) {
                (Some(d), _) => (d, given_flags.unwrap_or(FACTN_ROTATE_Y)),
                (None, Some(step)) => {
                    let d = (step * 65536.0).round().clamp(0.0, f64::from(i32::MAX)) as i32;
                    (vec![d; cels_n], given_flags.unwrap_or(FACTN_ROTATE_Y))
                }
                (None, None) => match root_motion(&parts, &mut local) {
                    Some(d) => (d, given_flags.unwrap_or(FACTN_ROTATE_Y)),
                    None => (
                        vec![STATIC_DWR; cels_n],
                        given_flags.unwrap_or(FACTN_STATIC | FACTN_ROTATE_Y),
                    ),
                },
            };

            // A loop whose last cel repeats the first (after root motion is taken out):
            // drop it, 3DMM wraps around by itself.
            let mut visible = s.visible.clone();
            let mut cels_n = cels_n;
            if !s.counted
                && cels_n > 2
                && same_pose(&local[0], &local[cels_n - 1])
                && visible[0] == visible[cels_n - 1]
            {
                local.pop();
                visible.pop();
                dwr.pop();
                cels_n -= 1;
            }

            let mut matrices: Vec<FixedMat34> = Vec::new();
            let mut mindex: HashMap<FixedMat34, i16> = HashMap::new();
            let mut cels = Vec::with_capacity(cels_n);
            // How far posed parts reach (template space, per axis): BRender transforms
            // their bounds in 16.16 too.
            let mut posed_reach = 0.0f64;
            for k in 0..cels_n {
                let mut world: Vec<Xf> = Vec::with_capacity(parts.len());
                for (pi, p) in parts.iter().enumerate() {
                    let w = match p.parent {
                        Some(q) if q < pi => local[k][pi].then(&world[q]),
                        _ => local[k][pi],
                    };
                    world.push(w);
                    let shown = p
                        .costumes
                        .iter()
                        .filter_map(|c| c.2)
                        .chain(p.model)
                        .chain(p.variants.iter().filter_map(|v| v.1));
                    for mi in shown {
                        let m = &models[mi];
                        if m.faces.is_empty() {
                            continue;
                        }
                        let (lo, hi) = (m.bounds_min, m.bounds_max);
                        for c in 0..8 {
                            let v: [f64; 3] = std::array::from_fn(|a| {
                                f64::from(if c >> a & 1 == 0 { lo[a] } else { hi[a] }) / 65536.0
                            });
                            for j in 0..3 {
                                let x = w.m[3][j] + (0..3).map(|i| v[i] * w.m[i][j]).sum::<f64>();
                                posed_reach = posed_reach.max(x.abs());
                            }
                        }
                    }
                }
                let mut cps = Vec::with_capacity(parts.len());
                for (pi, p) in parts.iter().enumerate() {
                    let fm = local[k][pi].to_fixed().ok_or_else(|| {
                        bad(format!(
                            "{}: body part {pi} moves out of 3D Movie Maker's range (±32767 units)",
                            s.name
                        ))
                    })?;
                    let mi = match mindex.get(&fm) {
                        Some(&i) => i,
                        None => {
                            let i = i16::try_from(matrices.len()).map_err(|_| {
                                Error::too_large(format!(
                                    "{}: more than 32767 distinct matrices",
                                    s.name
                                ))
                            })?;
                            matrices.push(fm);
                            mindex.insert(fm, i);
                            i
                        }
                    };
                    let vis = &visible[k];
                    let model = if !p.costumes.is_empty() {
                        CHID_MODEL_NIL as i32
                    } else if let Some(v) = p.variants.iter().find(|v| vis[slot[v.0]]) {
                        v.1.unwrap_or(empty) as i32
                    } else if vis[slot[p.node]] {
                        p.model.unwrap_or(empty) as i32
                    } else {
                        empty as i32
                    };
                    cps.push(CelPart {
                        model: model as i16,
                        matrix: mi,
                    });
                }
                cels.push(Cel {
                    sound: 0,
                    distance: dwr[k],
                    parts: cps,
                });
            }
            if posed_reach.is_nan() || posed_reach >= mm_model::bmdl::MAX_EXTENT {
                self.warn(format!(
                    "{}: posed parts reach {posed_reach:.0} units, beyond 3D Movie Maker's 16.16 range (±{}); they may draw wrong (import with a smaller --scale or --height)",
                    s.name,
                    mm_model::bmdl::MAX_EXTENT
                ));
            }
            actions.push(NewAction {
                name: s.name.clone(),
                flags,
                cels,
                matrices,
            });
        }

        // The empty model, if a cel shows it.
        let empty_cps = || {
            actions
                .iter()
                .flat_map(|a: &NewAction| a.cels.iter())
                .flat_map(|c| c.parts.iter())
        };
        if empty_cps().any(|p| p.model == i16::MAX) {
            let m = Model::prepared(&[], &[])?;
            let bytes = mm_model::write::model(&m)?;
            let chid = match model_ids.get(&bytes) {
                Some(&i) => i,
                None => {
                    models.push(m);
                    models.len() - 1
                }
            } as i16;
            for a in &mut actions {
                for c in &mut a.cels {
                    for p in &mut c.parts {
                        if p.model == i16::MAX {
                            p.model = chid;
                        }
                    }
                }
            }
        }

        // Body part sets numbered without gaps (a set with no parts would be a CMTL
        // without slots).
        let used_sets: std::collections::BTreeSet<i16> = parts.iter().map(|p| p.set).collect();
        for p in &mut parts {
            p.set = used_sets.iter().position(|&x| x == p.set).unwrap_or(0) as i16;
        }

        // Materials and costumes.
        let mut mats = MaterialTable::default();
        let parts_mat = |p: &Part| -> Option<&Geo> {
            match p.geo {
                Some(g) => info[p.node].geos.get(g),
                None => p.variants.iter().find_map(|v| info[v.0].geos.first()),
            }
        };
        let variant_names: Vec<Option<(usize, usize)>> = doc
            .variants()
            .map(|v| v.map(|v| crate::parse_variant_name(v.name())).collect())
            .unwrap_or_default();
        if variant_names.len() > MAX_CHOICES {
            return Err(Error::too_large(format!(
                "{} material variants (at most {MAX_CHOICES})",
                variant_names.len()
            )));
        }
        let named = !variant_names.is_empty() && variant_names.iter().all(Option::is_some);
        let material_count = doc.materials().len();
        let set_count = parts.iter().map(|p| p.set as usize + 1).max().unwrap_or(1);
        // For each set: the choices, each a material per part of the set (and accessories).
        type Choice = Vec<(Option<Option<usize>>, Option<usize>)>; // (glTF material, accessory model)
        let mut choices: Vec<Vec<Choice>> = vec![Vec::new(); set_count];
        for (s, ch) in choices.iter_mut().enumerate() {
            let members: Vec<usize> = (0..parts.len())
                .filter(|&i| parts[i].set as usize == s)
                .collect();
            let material_in = |pi: usize, variant: Option<usize>| -> Option<Option<usize>> {
                let g = parts_mat(&parts[pi])?;
                Some(
                    match variant.and_then(|v| g.mappings.iter().find(|m| m.0 == v)) {
                        Some(m) => m.1,
                        None => g.material,
                    },
                )
            };
            let accessory = |pi: usize, c: usize| -> (Option<Option<usize>>, Option<usize>) {
                match parts[pi].costumes.iter().find(|x| x.0 == c) {
                    Some(&(_, node, model)) => (info[node].geos.first().map(|g| g.material), model),
                    None => (None, None),
                }
            };
            // A part without geometry of its own for this choice: the material the
            // exporter recorded (`3dmm_costume_materials`).
            let recorded = |pi: usize, c: usize| -> Option<Option<usize>> {
                info[parts[pi].node]
                    .extras
                    .get(keys::COSTUME_MATERIALS)?
                    .as_array()?
                    .get(c)?
                    .as_u64()
                    .and_then(|m| usize::try_from(m).ok())
                    .filter(|&m| m < material_count)
                    .map(Some)
            };
            let build = |variant: Option<usize>, c: usize| -> Choice {
                members
                    .iter()
                    .map(|&pi| {
                        let (m, a) = if parts[pi].costumes.is_empty() {
                            (material_in(pi, variant), None)
                        } else {
                            accessory(pi, c)
                        };
                        (m.or_else(|| recorded(pi, c)), a)
                    })
                    .collect()
            };
            ch.push(build(None, 0));
            if named {
                let max_c = variant_names
                    .iter()
                    .flatten()
                    .filter(|(vs, _)| *vs == s)
                    .map(|(_, c)| *c)
                    .chain(
                        members
                            .iter()
                            .flat_map(|&pi| parts[pi].costumes.iter().map(|c| c.0)),
                    )
                    .max()
                    .unwrap_or(0);
                if max_c >= MAX_CHOICES {
                    return Err(Error::too_large(format!(
                        "body part set {s}: costume choice {max_c} (at most {} choices)",
                        MAX_CHOICES
                    )));
                }
                for c in 1..=max_c {
                    let v = variant_names.iter().position(|n| *n == Some((s, c)));
                    ch.push(build(v, c));
                }
            } else {
                for v in 0..variant_names.len() {
                    let c = build(Some(v), 0);
                    if !ch.contains(&c) {
                        ch.push(c);
                    }
                }
            }
        }
        let mut costumes = Vec::new();
        let mut lists: Vec<Vec<u32>> = vec![Vec::new(); set_count];
        let max_choices = choices.iter().map(Vec::len).max().unwrap_or(0);
        let mut textures: Vec<Vec<u8>> = Vec::new();
        for c in 0..max_choices {
            for s in 0..set_count {
                let Some(choice) = choices[s].get(c) else {
                    continue;
                };
                let mut cparts = Vec::new();
                for (k, &(mat, acc)) in choice.iter().enumerate() {
                    // Every slot needs an MTRL (`CMTL::Pbmtl`): a part with nothing of
                    // its own wears its default choice's, else glTF's default material.
                    let mat = mat.or_else(|| choices[s][0][k].0).unwrap_or(None);
                    let material = self.material(&mut mats, &mut textures, mat)?;
                    cparts.push(NewCostumePart {
                        material: Some(material),
                        accessory: acc,
                    });
                }
                lists[s].push(costumes.len() as u32);
                costumes.push(NewCostume {
                    part_set: s as i32,
                    parts: cparts,
                });
            }
        }
        // Accessories are models under the CMTLs: move them out of the template's list.
        let mut accessories: Vec<Model> = Vec::new();
        let mut acc_ids: HashMap<usize, usize> = HashMap::new();
        for c in &mut costumes {
            for p in &mut c.parts {
                if let Some(a) = p.accessory {
                    let i = *acc_ids.entry(a).or_insert_with(|| {
                        accessories.push(models[a].clone());
                        accessories.len() - 1
                    });
                    p.accessory = Some(i);
                }
            }
        }

        let template = NewTemplate {
            name,
            header,
            parents: parts
                .iter()
                .map(|p| p.parent.map_or(-1, |q| q as i16))
                .collect(),
            part_sets: parts.iter().map(|p| p.set).collect(),
            models,
            accessories,
            textures,
            materials: mats.list,
            costumes,
            costume_lists: lists,
            actions,
        };
        template.validate()?;
        Ok(Imported {
            template,
            kind,
            warnings: std::mem::take(&mut self.warnings),
        })
    }

    /// One primitive as a [`Geo`] in its node's space (`None` for points and lines).
    pub(crate) fn primitive(
        &mut self,
        p: &gltf::Primitive<'_>,
        variant_count: usize,
    ) -> Result<Option<Geo>> {
        let mode = p.mode();
        if !matches!(
            mode,
            Mode::Triangles | Mode::TriangleStrip | Mode::TriangleFan
        ) {
            self.warn("points and lines are left out");
            return Ok(None);
        }
        let Some(pa) = p.get(&gltf::Semantic::Positions) else {
            return Ok(None);
        };
        let positions = accessor_n::<3>(&self.buffers, &pa)?;
        let n = positions.len();
        let material = p.material();
        let uv_set = material
            .pbr_metallic_roughness()
            .base_color_texture()
            .map_or(0, |t| t.tex_coord());
        let uvs = match p.get(&gltf::Semantic::TexCoords(uv_set)) {
            Some(a) => accessor_n::<2>(&self.buffers, &a)?,
            None => vec![[0.0; 2]; n],
        };
        let normals = match p.get(&gltf::Semantic::Normals) {
            Some(a) => Some(accessor_n::<3>(&self.buffers, &a)?),
            None => None,
        };
        if uvs.len() != n || normals.as_ref().is_some_and(|v| v.len() != n) {
            return Err(bad("vertex attributes of different lengths"));
        }
        let idx: Vec<u32> = match p.indices() {
            Some(a) => accessor_scalars(&self.buffers, &a)?
                .values
                .iter()
                .map(|&v| v as u32)
                .collect(),
            None => (0..n as u32).collect(),
        };
        if idx.iter().any(|&i| i as usize >= n) {
            return Err(bad("index out of range"));
        }
        let mut tris = Vec::new();
        match mode {
            Mode::Triangles => tris.extend(idx.as_chunks::<3>().0.iter().copied()),
            Mode::TriangleStrip => {
                for k in 2..idx.len() {
                    tris.push(if k % 2 == 0 {
                        [idx[k - 2], idx[k - 1], idx[k]]
                    } else {
                        [idx[k - 1], idx[k - 2], idx[k]]
                    });
                }
            }
            _ => {
                for k in 2..idx.len() {
                    tris.push([idx[0], idx[k - 1], idx[k]]);
                }
            }
        }
        tris.retain(|t| t[0] != t[1] && t[1] != t[2] && t[0] != t[2]);
        if tris.len() > MAX_ELEMENTS {
            return Err(Error::too_large("too many triangles"));
        }
        let mut mappings: Vec<(usize, Option<usize>)> = Vec::new();
        for m in p.mappings() {
            for &v in m.variants() {
                if (v as usize) < variant_count {
                    mappings.push((v as usize, m.material().index()));
                }
            }
        }
        mappings.sort_unstable();
        mappings.dedup_by_key(|m| m.0);
        // A mesh is copied into every node using it, and flat shading gives every
        // triangle its own corners: bound the total before allocating.
        let made = if normals.is_some() {
            n
        } else {
            tris.len().saturating_mul(3)
        };
        self.vertices = self.vertices.saturating_add(made);
        if self.vertices > MAX_TOTAL_VERTICES {
            return Err(Error::too_large("too much geometry in all"));
        }
        let geo = match normals {
            Some(nm) => Geo {
                positions,
                normals: nm.into_iter().map(normalize).collect(),
                uvs,
                tris,
                orig: (0..n as u32).collect(),
                material: material.index(),
                mappings,
            },
            None => {
                // Flat shading: every triangle its own vertices with the face normal.
                let mut g = Geo {
                    material: material.index(),
                    mappings,
                    ..Geo::default()
                };
                for t in &tris {
                    let [a, b, c] = t.map(|i| positions[i as usize]);
                    let u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
                    let v = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
                    let nrm = normalize([
                        u[1] * v[2] - u[2] * v[1],
                        u[2] * v[0] - u[0] * v[2],
                        u[0] * v[1] - u[1] * v[0],
                    ]);
                    let base = g.positions.len() as u32;
                    for &i in t {
                        g.positions.push(positions[i as usize]);
                        g.normals.push(nrm);
                        g.uvs.push(uvs[i as usize]);
                        g.orig.push(i);
                    }
                    g.tris.push([base, base + 1, base + 2]);
                }
                g
            }
        };
        Ok(Some(geo))
    }

    /// Cut a skinned mesh into its joints: each triangle to the joint with the largest
    /// total weight over its corners, in the joint's space (inverse bind matrix).
    fn skin(
        &mut self,
        node: &gltf::Node<'_>,
        skin: &gltf::Skin<'_>,
        mesh: &gltf::Mesh<'_>,
        geos: Vec<Geo>,
        variant_count: usize,
    ) -> Result<Vec<(usize, Geo)>> {
        let _ = (node, variant_count);
        self.warn("skinned meshes are cut into rigid pieces, one per joint (each triangle goes to its most weighted joint)");
        let joints: Vec<usize> = skin.joints().map(|j| j.index()).collect();
        let ibm: Vec<Xf> = match skin.inverse_bind_matrices() {
            Some(a) => {
                let v = accessor_n::<16>(&self.buffers, &a)?;
                v.iter().map(Xf::from_column_major).collect()
            }
            None => vec![Xf::IDENTITY; joints.len()],
        };
        if ibm.len() < joints.len() {
            return Err(bad("skin with fewer inverse bind matrices than joints"));
        }
        let mut out = Vec::new();
        let prims: Vec<gltf::Primitive> = mesh.primitives().collect();
        let mut gi = 0;
        for p in &prims {
            if !matches!(
                p.mode(),
                Mode::Triangles | Mode::TriangleStrip | Mode::TriangleFan
            ) || p.get(&gltf::Semantic::Positions).is_none()
            {
                continue;
            }
            let Some(g) = geos.get(gi).cloned() else {
                break;
            };
            gi += 1;
            // Weights per original vertex (`Geo::orig`: flat shading unwelds vertices),
            // over every JOINTS_n / WEIGHTS_n set (Unreal writes two, eight influences).
            let pos = accessor_n::<3>(
                &self.buffers,
                &p.get(&gltf::Semantic::Positions)
                    .ok_or_else(|| bad("no positions"))?,
            )?;
            // (joints, weights) per set.
            type Set = (Vec<[f64; 4]>, Vec<[f64; 4]>);
            let mut sets: Vec<Set> = Vec::new();
            for n in 0..MAX_INFLUENCE_SETS {
                let (Some(ja), Some(wa)) = (
                    p.get(&gltf::Semantic::Joints(n)),
                    p.get(&gltf::Semantic::Weights(n)),
                ) else {
                    break;
                };
                let jv = accessor_n::<4>(&self.buffers, &ja)?;
                let wv = accessor_n::<4>(&self.buffers, &wa)?;
                if jv.len() != pos.len() || wv.len() != pos.len() {
                    return Err(bad(
                        "joints or weights of a different length than positions",
                    ));
                }
                sets.push((jv, wv));
            }
            if sets.is_empty() {
                self.warn("a skinned primitive without joints or weights is left out");
                continue;
            }
            let mut per_joint: BTreeMap<usize, Vec<[u32; 3]>> = BTreeMap::new();
            for t in &g.tris {
                let mut score: BTreeMap<usize, f64> = BTreeMap::new();
                for &v in t {
                    if let Some(&o) = g.orig.get(v as usize) {
                        let o = o as usize;
                        for (jv, wv) in &sets {
                            for k in 0..4 {
                                let j = jv[o][k] as usize;
                                if wv[o][k] > 0.0 && j < joints.len() {
                                    *score.entry(j).or_default() += wv[o][k];
                                }
                            }
                        }
                    }
                }
                let best = score
                    .into_iter()
                    .max_by(|a, b| a.1.total_cmp(&b.1).then(b.0.cmp(&a.0)))
                    .map(|(j, _)| j);
                if let Some(j) = best {
                    per_joint.entry(j).or_default().push(*t);
                }
            }
            for (j, tris) in per_joint {
                let piece = g.subset(tris.into_iter()).transformed(&ibm[j]);
                out.push((joints[j], piece));
            }
        }
        Ok(out)
    }

    /// Every node's world matrix (glTF space, row form) and visibility at time `t`.
    /// World matrices and visibility of the nodes of `order` (sampled nodes, parents
    /// first), indexed by `slot[node]`.
    fn pose(
        &self,
        info: &[NodeInfo],
        order: &[usize],
        slot: &[usize],
        ss: &[Sampler],
        t: f64,
    ) -> (Vec<Xf>, Vec<bool>) {
        let n = order.len();
        let mut world = vec![Xf::IDENTITY; n];
        let mut vis = vec![true; n];
        let mut trs: HashMap<usize, Trs3> = HashMap::new();
        for s in ss.iter().filter(|s| slot[s.node] != usize::MAX) {
            let e = trs.entry(s.node).or_insert((
                info[s.node].rest_t,
                info[s.node].rest_r,
                info[s.node].rest_s,
            ));
            let v = sample(s, t);
            match s.property {
                Property::Translation => e.0 = [v[0], v[1], v[2]],
                Property::Rotation => e.1 = [v[0], v[1], v[2], v[3]],
                Property::Scale => e.2 = [v[0], v[1], v[2]],
                Property::MorphTargetWeights => {}
            }
        }
        for &i in order {
            let ni = &info[i];
            let (local, shown) = match (trs.get(&i), ni.rest_matrix) {
                (None, Some(m)) => (m, m.determinant().abs() > 1e-18),
                (got, _) => {
                    let (tt, r, s) = got.copied().unwrap_or((ni.rest_t, ni.rest_r, ni.rest_s));
                    let hidden = s.iter().any(|v| v.abs() < 1e-6);
                    // A hidden node keeps a usable matrix for its children.
                    let s = if hidden {
                        s.map(|v| if v.abs() < 1e-6 { 1.0 } else { v })
                    } else {
                        s
                    };
                    (Xf::from_trs(tt, r, s), !hidden)
                }
            };
            let (pw, pv) = match ni.parent {
                Some(p) => (world[slot[p]], vis[slot[p]]),
                None => (Xf::IDENTITY, true),
            };
            let k = slot[i];
            world[k] = local.then(&pw);
            vis[k] = pv && shown && world[k].is_finite();
        }
        (world, vis)
    }

    /// The material of a glTF material index (`None`: glTF's default material).
    fn material(
        &mut self,
        t: &mut MaterialTable,
        textures: &mut Vec<Vec<u8>>,
        m: Option<usize>,
    ) -> Result<usize> {
        if let Some(&r) = t.index.get(&m) {
            return Ok(r);
        }
        let doc = &self.g.document;
        let mat = m.and_then(|i| doc.materials().nth(i));
        let extras = mat
            .as_ref()
            .map(|m| extras_of(m.extras()))
            .unwrap_or_default();
        // `3dmm_default_material` (BRender's default, no `MTRL`) is written as a plain
        // `MTRL` of its colour: retail reads an `MTRL` in every `CMTL` slot.
        let mut record = MaterialRecord {
            order: mm_core::ByteOrder::Little,
            color: 0,
            ka: 0,
            kd: 0xFFFF,
            ks: 0,
            index_base: 0,
            index_range: 0,
            power: 50 << 16,
        };
        let given = extras
            .get(keys::MTRL)
            .and_then(Value::as_array)
            .filter(|a| a.len() == 7)
            .and_then(|a| {
                let v: Vec<i64> = a.iter().filter_map(Value::as_i64).collect();
                (v.len() == 7).then_some(v)
            });
        if let Some(v) = &given {
            record.color = v[0] as u32;
            record.ka = v[1] as u16;
            record.kd = v[2] as u16;
            record.ks = v[3] as u16;
            record.index_base = v[4] as u8;
            record.index_range = v[5] as u8;
            record.power = v[6] as i32;
        }
        let pbr = mat.as_ref().map(|m| m.pbr_metallic_roughness());
        let factor = pbr.as_ref().map_or([1.0; 4], |p| p.base_color_factor());
        let tex = pbr.as_ref().and_then(|p| p.base_color_texture());
        let mut new = NewMaterial {
            record,
            texture: None,
            transform: None,
        };
        match tex {
            Some(info) => {
                let alpha = mat
                    .as_ref()
                    .map_or(gltf::material::AlphaMode::Opaque, |m| m.alpha_mode());
                let cutoff = mat.as_ref().and_then(|m| m.alpha_cutoff()).unwrap_or(0.5);
                if alpha == gltf::material::AlphaMode::Blend {
                    self.warn("blended transparency becomes cut-out (texel 0 is a hole in 3D Movie Maker)");
                }
                let img_index = info.texture().source().index();
                let key = (
                    img_index,
                    factor.map(f32::to_bits),
                    alpha != gltf::material::AlphaMode::Opaque,
                    cutoff.to_bits(),
                );
                let ti = match t.textures.get(&key) {
                    Some(&i) => i,
                    None => {
                        let tmap = self.texture(
                            img_index,
                            factor,
                            alpha != gltf::material::AlphaMode::Opaque,
                            cutoff,
                        )?;
                        textures.push(tmap);
                        t.textures.insert(key, textures.len() - 1);
                        textures.len() - 1
                    }
                };
                new.texture = Some(ti);
                // TXXF: the exact matrix from extras, else KHR_texture_transform.
                let txxf = extras
                    .get(keys::TXXF)
                    .and_then(Value::as_array)
                    .and_then(|rows| {
                        let r: Vec<Vec<f64>> = rows
                            .iter()
                            .filter_map(|r| {
                                r.as_array()
                                    .map(|r| r.iter().filter_map(Value::as_f64).collect())
                            })
                            .collect();
                        (r.len() == 3 && r.iter().all(|x| x.len() == 2))
                            .then(|| [[r[0][0], r[0][1]], [r[1][0], r[1][1]], [r[2][0], r[2][1]]])
                    });
                let m23 = txxf.or_else(|| {
                    info.texture_transform().map(|x| {
                        let [ox, oy] = x.offset().map(f64::from);
                        let [sx, sy] = x.scale().map(f64::from);
                        let r = f64::from(x.rotation());
                        let (sn, cs) = r.sin_cos();
                        // KHR_texture_transform: uv' = T · R · S · uv, R rotating by -r.
                        [[cs * sx, -sn * sx], [sn * sy, cs * sy], [ox, oy]]
                    })
                });
                if let Some(m) = m23 {
                    let is_identity = m == [[1.0, 0.0], [0.0, 1.0], [0.0, 0.0]];
                    if !is_identity {
                        new.transform = Some(FixedMat23 {
                            m: m.map(|r| r.map(Fixed::from_f64_round)),
                        });
                    }
                }
                if info
                    .texture_transform()
                    .and_then(|x| x.tex_coord())
                    .is_some_and(|c| c != info.tex_coord())
                {
                    self.warn("KHR_texture_transform texCoord override is ignored");
                }
            }
            None => {
                if given.is_none() {
                    let rgb = [factor[0], factor[1], factor[2]].map(quant::linear_to_srgb);
                    new.record.index_base = quant::nearest_ramp(&self.palette, rgb);
                    new.record.index_range = quant::RAMP_RANGE;
                }
            }
        }
        let i = match t.list.iter().position(|x| *x == new) {
            Some(i) => i,
            None => {
                t.list.push(new);
                t.list.len() - 1
            }
        };
        t.index.insert(m, i);
        Ok(i)
    }

    /// Decode, tint, scale and quantise an image into `TMAP` bytes.
    fn texture(
        &mut self,
        image: usize,
        factor: [f32; 4],
        alpha: bool,
        cutoff: f32,
    ) -> Result<Vec<u8>> {
        let rgba = self.image_rgba(image)?;
        let tint = factor[..3].iter().any(|&f| (f - 1.0).abs() > 1e-6);
        let cut = (cutoff.clamp(0.0, 1.0) * 255.0).round() as u16;
        let px: Vec<[u8; 4]> = rgba
            .pixels()
            .map(|p| {
                let mut c = p.0;
                if tint {
                    for k in 0..3 {
                        c[k] = quant::linear_to_srgb(quant::srgb_to_linear(c[k]) * factor[k]);
                    }
                }
                let a = (f32::from(c[3]) * factor[3].clamp(0.0, 1.0)).round() as u16;
                c[3] = if !alpha || a >= cut.max(1) { 255 } else { 0 };
                c
            })
            .collect();
        let mut q = Quantizer::new(&self.palette);
        let pixels = q.quantize(&self.palette, &px, rgba.width() as usize, self.opts.dither);
        let indexed = mm_image::IndexedImage::from_pixels(rgba.width(), rgba.height(), pixels)?;
        Ok(mm_image::Tmap::from_image(&indexed)?.to_bytes())
    }

    /// Image `image` decoded to sRGB RGBA, within the size limits and scaled down to
    /// `max_texture` (with a warning).
    pub(crate) fn image_rgba(&mut self, image: usize) -> Result<image::RgbaImage> {
        let doc = &self.g.document;
        let json = doc.as_json();
        let ij = json.images.get(image).ok_or_else(|| bad("missing image"))?;
        let bytes: Vec<u8> = match (&ij.buffer_view, &ij.uri) {
            (Some(v), _) => {
                let view = doc
                    .views()
                    .nth(v.value())
                    .ok_or_else(|| bad("missing buffer view"))?;
                view_bytes(&self.buffers.data, &view)?.to_vec()
            }
            (None, Some(uri)) => fetch_uri(uri, self.resolve)?,
            (None, None) => return Err(bad("image without data")),
        };
        let mut reader = image::ImageReader::new(std::io::Cursor::new(&bytes))
            .with_guessed_format()
            .map_err(|e| bad(format!("image {image}: {e}")))?;
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(4096);
        limits.max_image_height = Some(4096);
        limits.max_alloc = Some(256 << 20);
        reader.limits(limits);
        let img = reader
            .decode()
            .map_err(|e| bad(format!("image {image}: {e}")))?;
        let mut rgba = img.to_rgba8();
        if u64::from(rgba.width()) * u64::from(rgba.height()) > MAX_TEXTURE_PIXELS
            || rgba.width() == 0
            || rgba.height() == 0
        {
            return Err(Error::too_large(format!(
                "image {image} too large or empty"
            )));
        }
        let max = self.opts.max_texture.clamp(1, 4096);
        if rgba.width() > max || rgba.height() > max {
            let k = f64::from(max) / f64::from(rgba.width().max(rgba.height()));
            let (w, h) = (
                ((f64::from(rgba.width()) * k).round() as u32).max(1),
                ((f64::from(rgba.height()) * k).round() as u32).max(1),
            );
            self.warn(format!(
                "a {}x{} texture is scaled to {w}x{h}",
                rgba.width(),
                rgba.height()
            ));
            rgba = image::imageops::resize(&rgba, w, h, image::imageops::FilterType::Triangle);
        }
        Ok(rgba)
    }
}

/// A node's translation, rotation and scale.
type Trs3 = ([f64; 3], [f64; 4], [f64; 3]);

#[derive(Default)]
struct MaterialTable {
    list: Vec<NewMaterial>,
    index: HashMap<Option<usize>, usize>,
    textures: HashMap<(usize, [u32; 4], bool, u32), usize>,
}

fn same_pose(a: &[Xf], b: &[Xf]) -> bool {
    a.iter().zip(b).all(|(x, y)| {
        x.m.iter()
            .flatten()
            .zip(y.m.iter().flatten())
            .all(|(p, q)| (p - q).abs() < 1e-5)
    })
}

/// glTF sampling at time `t` (clamped to the keys).
fn sample(s: &Sampler, t: f64) -> Vec<f64> {
    let times = s.times();
    let n = times.len();
    let per = if s.interp == Interpolation::CubicSpline {
        3
    } else {
        1
    };
    let c = s.values.comps;
    // Element `e` of the values (for cubic splines: in-tangent, value, out-tangent).
    let at = |e: usize| -> &[f64] { &s.values.values[e * c..(e + 1) * c] };
    let val = |k: usize| -> &[f64] { at(k * per + if per == 3 { 1 } else { 0 }) };
    const EPS: f64 = 1e-5;
    if t <= times[0] + EPS {
        return val(0).to_vec();
    }
    if t >= times[n - 1] - EPS {
        return val(n - 1).to_vec();
    }
    // Last key at or before t.
    let k = times.partition_point(|&x| x <= t + EPS).saturating_sub(1);
    if (times[k] - t).abs() <= EPS || k + 1 >= n {
        return val(k).to_vec();
    }
    let (ta, tb) = (times[k], times[k + 1]);
    let dt = tb - ta;
    let u = ((t - ta) / dt).clamp(0.0, 1.0);
    match s.interp {
        Interpolation::Step => val(k).to_vec(),
        Interpolation::Linear => {
            let (a, b) = (val(k), val(k + 1));
            if s.property == Property::Rotation {
                slerp([a[0], a[1], a[2], a[3]], [b[0], b[1], b[2], b[3]], u).to_vec()
            } else {
                a.iter().zip(b).map(|(x, y)| x + (y - x) * u).collect()
            }
        }
        Interpolation::CubicSpline => {
            let a = at(k * 3 + 1);
            let bt = at(k * 3 + 2);
            let b = at((k + 1) * 3 + 1);
            let atan = at((k + 1) * 3);
            let (u2, u3) = (u * u, u * u * u);
            let mut v: Vec<f64> = (0..a.len())
                .map(|i| {
                    (2.0 * u3 - 3.0 * u2 + 1.0) * a[i]
                        + (u3 - 2.0 * u2 + u) * dt * bt[i]
                        + (-2.0 * u3 + 3.0 * u2) * b[i]
                        + (u3 - u2) * dt * atan[i]
                })
                .collect();
            if s.property == Property::Rotation {
                let l = v.iter().map(|x| x * x).sum::<f64>().sqrt();
                if l > 0.0 {
                    v.iter_mut().for_each(|x| *x /= l);
                }
            }
            v
        }
    }
}

/// The horizontal distance below which a root part's travel is not root motion.
const MIN_TRAVEL: f64 = 0.5;

/// Root motion: if the first top-level part makes steady horizontal progress, the
/// per-cel distance (`dwr`, 16.16) and that progress removed from every top-level part.
///
/// Progress is the net displacement from the first frame to the last. It counts when it
/// is at least [`MIN_TRAVEL`] and at least half the distance travelled frame by frame, so
/// a sway or a step back and forth (little net displacement) stays an in-place action.
/// Only the linear part is removed (the displacement spread evenly over the frames); the
/// rest (a sway, a bob, uneven speed) stays in the animation.
fn root_motion(parts: &[Part], local: &mut [Vec<Xf>]) -> Option<Vec<i32>> {
    let n = local.len();
    let root = parts.iter().position(|p| p.parent.is_none())?;
    if n < 2 {
        return None;
    }
    let h: Vec<[f64; 2]> = local
        .iter()
        .map(|row| [row[root].m[3][0], row[root].m[3][2]])
        .collect();
    let net = [h[n - 1][0] - h[0][0], h[n - 1][1] - h[0][1]];
    let dist = net[0].hypot(net[1]);
    let path: f64 = (1..n)
        .map(|k| (h[k][0] - h[k - 1][0]).hypot(h[k][1] - h[k - 1][1]))
        .sum();
    if !(dist >= MIN_TRAVEL && dist >= 0.5 * path) {
        return None;
    }
    let step = net.map(|v| v / (n - 1) as f64);
    for (k, row) in local.iter_mut().enumerate() {
        let off = step.map(|v| v * k as f64);
        for (pi, p) in parts.iter().enumerate() {
            if p.parent.is_none() {
                row[pi].m[3][0] -= off[0];
                row[pi].m[3][2] -= off[1];
            }
        }
    }
    let d = (dist / (n - 1) as f64 * 65536.0)
        .round()
        .clamp(0.0, f64::from(i32::MAX)) as i32;
    Some(vec![d; n])
}
