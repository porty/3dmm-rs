//! Rooms: a glTF scene as a 3D Movie Maker background (`BKGD`).
//!
//! A retail background is a set of pre-rendered camera views: an 8-bit picture and a
//! 16-bit Z buffer per view, with the lights actors are lit by and part of the screen
//! palette (`docs/formats/backgrounds.md`). [`import_room`] makes one from a glTF scene:
//!
//! * every perspective **camera** node becomes a view (`CAM`): its rigid transform, its
//!   vertical field of view as BRender's `field_of_view`, retail's hither and yon (1 and
//!   5000, which BRender's depth mapping and the actors' clipping use);
//! * the scene is **rendered** for each view at 544 × 306 (`kdxpWorkspace ×
//!   kdypWorkspace`, the size of every shipped picture), supersampled, in truecolor, lit
//!   by the background's own lights the way BRender lights actors;
//! * the **palette**: the pictures use indices 10..=245, as the shipped ones do. 10..=155
//!   stay the studio's colours (actors, props and thumbnails draw with them whatever the
//!   background); the 90 colours of 156..=245 are chosen for the background from all its
//!   views (median cut, refined by k-means) and written, with the shared ones, as its
//!   236-entry `GLCR`;
//! * the **depth** buffer (`ZBMP`) comes from `mm-render` drawing the same triangles with
//!   the view's camera: the very arithmetic actors are depth-tested with, so an actor
//!   behind a room object is hidden exactly where the object is;
//! * the **lights** (`GLLT`) come from `KHR_lights_punctual`, or a two-light rig like the
//!   shipped ones;
//! * the **floor** is y = 0, where 3DMM places actors and drags them: a node named
//!   `floor` or `ground` (its largest upward-facing horizontal surface), else the
//!   scene's largest upward-facing horizontal surface, is moved there. Each view gets
//!   two actor **placement points** on visible floor in front of it.
//!
//! See `docs/import.md` ("Rooms").

use std::collections::HashMap;

use mm_bkgd::build::{self as bkgd_build, NewBackground, NewView};
use mm_bkgd::{CameraRecord, Light as BkgdLight};
use mm_core::{Error, Result};
use mm_image::{ColorTable, EncodeOptions, IndexedImage, Mbmp, Palette, RgbaImage, Zbmp};
use mm_math::{Mat34, Vec3};

use crate::import::{Buffers, Cx, ImportOptions, MAX_INPUT, MAX_NODES, Resolver};
use crate::quant::{self, Quantizer};
use crate::xf::Xf;

/// The picture size of every shipped view (`kdxpWorkspace × kdypWorkspace`).
pub const VIEW_SIZE: (u32, u32) = (544, 306);
/// The size of a camera thumbnail (`CATH` → `GOKD` → `MBMP` in `bkgds.3th`).
pub const THUMB_SIZE: (u32, u32) = (128, 72);
/// The near and far planes of (almost) every shipped view.
pub const HITHER: f64 = 1.0;
pub const YON: f64 = 5000.0;
/// First and last palette index a background's pictures use (`bIndexBase` .. 245).
pub const FIRST_INDEX: u8 = 10;
pub const LAST_INDEX: u8 = 245;
/// The background's own colours: 156..=245.
pub const OWN_COLOURS: usize = 90;

/// Cameras (views) at most: the shipped backgrounds have up to 32.
pub const MAX_CAMERAS: usize = 64;
/// Lights at most.
pub const MAX_LIGHTS: usize = 64;
/// Materials at most.
pub const MAX_MATERIALS: usize = 4096;
/// Triangles at most, in all.
pub const MAX_TRIANGLES: usize = 1 << 21;
/// Texels in all the textures, by default: 16 M (64 MB as stored).
pub const MAX_TEXELS: u64 = 1 << 24;
/// Supersampling at most (per axis).
pub const MAX_SS: u32 = 8;

/// Where a colour stands on a palette ramp in the studio's usual light: two thirds up
/// (`quant::ramp_shade`). The room render maps that light level to the material's own
/// colour, so room and solid-coloured actors (which BRender lights along their ramps)
/// look alike under the same lights.
const RAMP_LEVEL: f64 = 2.0 / 3.0;

/// What [`import_room`] does.
#[derive(Debug, Clone, PartialEq)]
pub struct RoomOptions {
    /// The background's name (default "Imported Room"); " Background" is appended as
    /// on the shipped ones.
    pub name: Option<String>,
    /// 3DMM units per glTF metre (default [`crate::UNITS_PER_METRE`]).
    pub scale: Option<f64>,
    /// Supersampling per axis (1..=8).
    pub ss: u32,
    /// Floyd–Steinberg dithering of the pictures and thumbnails.
    pub dither: bool,
    /// Cameras to place when the file has none (else such a file is refused).
    pub auto_cameras: Option<usize>,
    /// The floor's height in glTF metres (default: found, see the module docs).
    pub floor: Option<f64>,
    /// Which glTF scene (default: the file's default scene, else the first).
    pub scene: Option<usize>,
    /// Textures larger than this (either side) are scaled down.
    pub max_texture: u32,
    /// Texels at most in all the scene's textures (after scaling; each image source
    /// counts once): a bound for hostile files.
    pub max_texels: u64,
    /// Where nothing is drawn (sRGB).
    pub sky: [u8; 3],
    /// The darkest a lit surface gets, as a fraction of its colour at the ramp level
    /// (the bottom shade of a palette ramp is a dark version of its colour, not black).
    pub ambient: f64,
    /// Work the rasteriser may do in all (all views, supersampled): a pixel tested is 1,
    /// a pixel shaded 1 per light, and each view's buffers count in full. A bound for
    /// hostile files.
    pub max_raster: u64,
    /// Keep nodes named as Unreal's collision hulls and sockets (`UCX_`, `UBX_`, `USP_`,
    /// `UCP_`, `SOCKET_`); by default they and their children are left out.
    pub keep_helpers: bool,
}

impl Default for RoomOptions {
    fn default() -> Self {
        RoomOptions {
            name: None,
            scale: None,
            ss: 3,
            dither: false,
            auto_cameras: None,
            floor: None,
            scene: None,
            max_texture: 1024,
            max_texels: MAX_TEXELS,
            sky: [0, 0, 0],
            ambient: 0.25,
            max_raster: 2_000_000_000,
            keep_helpers: false,
        }
    }
}

/// An imported room.
#[derive(Debug, Clone)]
pub struct ImportedRoom {
    pub background: NewBackground,
    /// Each view's name (its camera node's).
    pub view_names: Vec<String>,
    /// Each view's 128 × 72 thumbnail (studio indices 10..=155, as `bkgds.3th`'s).
    pub thumbnails: Vec<IndexedImage>,
    /// Each view as rendered, before quantising (sRGB, opaque).
    pub truecolor: Vec<RgbaImage>,
    /// Where the floor was found, in glTF metres (moved to y = 0).
    pub floor: f64,
    /// Things that were approximated or left out.
    pub warnings: Vec<String>,
}

impl ImportedRoom {
    /// The screen palette while this room is shown (the studio's with its `GLCR`).
    pub fn palette(&self) -> Palette {
        match &self.background.palette {
            Some(t) => Palette::studio().with_overlay(usize::from(FIRST_INDEX), t),
            None => Palette::studio(),
        }
    }
}

/// The name of a room imported without one.
pub const DEFAULT_NAME: &str = "Imported Room Background";
const DEFAULT_BASE: &str = "Imported Room";

/// A background's chunk name for `name`: trimmed, with " Background" appended unless it
/// ends so already, as on every shipped background ("Kitchen Background", ...; the
/// editor's browser shows the part before it).
pub fn background_name(name: &str) -> String {
    let name = name.trim();
    if name.ends_with(" Background") {
        name.to_string()
    } else {
        format!("{name} Background")
    }
}

fn bad(m: impl Into<String>) -> Error {
    Error::invalid(m.into())
}

// ---------------------------------------------------------------------------------------
// Scene

#[derive(Clone, Copy, Debug, PartialEq)]
enum Alpha {
    Opaque,
    Mask(f32),
}

/// A material for the room render (linear colours).
#[derive(Clone, Debug)]
struct Mat {
    color: [f32; 4],
    texture: Option<usize>,
    alpha: Alpha,
    double_sided: bool,
    unlit: bool,
    emissive: [f32; 3],
}

/// A decoded texture: sRGB and alpha bytes (4 bytes a texel; [`Tex::sample`] makes them
/// linear).
struct Tex {
    w: usize,
    h: usize,
    px: Vec<[u8; 4]>,
}

/// sRGB byte → linear.
fn srgb_lut() -> &'static [f32; 256] {
    static LUT: std::sync::OnceLock<[f32; 256]> = std::sync::OnceLock::new();
    LUT.get_or_init(|| std::array::from_fn(|i| quant::srgb_to_linear(i as u8)))
}

impl Tex {
    /// Texel `(i, j)` as linear RGB and alpha.
    fn texel(&self, i: usize, j: usize) -> [f32; 4] {
        let lut = srgb_lut();
        let c = self.px[j * self.w + i];
        [
            lut[usize::from(c[0])],
            lut[usize::from(c[1])],
            lut[usize::from(c[2])],
            f32::from(c[3]) / 255.0,
        ]
    }

    /// Bilinear, repeating.
    fn sample(&self, u: f64, v: f64) -> [f32; 4] {
        let x = u * self.w as f64 - 0.5;
        let y = v * self.h as f64 - 0.5;
        let (fx, fy) = (x.floor(), y.floor());
        let (tx, ty) = ((x - fx) as f32, (y - fy) as f32);
        let at = |i: f64, j: f64| {
            let i = (i as i64).rem_euclid(self.w as i64) as usize;
            let j = (j as i64).rem_euclid(self.h as i64) as usize;
            self.texel(i, j)
        };
        let (a, b, c, d) = (
            at(fx, fy),
            at(fx + 1.0, fy),
            at(fx, fy + 1.0),
            at(fx + 1.0, fy + 1.0),
        );
        std::array::from_fn(|k| {
            let top = a[k] + (b[k] - a[k]) * tx;
            let bot = c[k] + (d[k] - c[k]) * tx;
            top + (bot - top) * ty
        })
    }
}

/// A triangle in room space (scaled, floor at y = 0).
#[derive(Clone, Copy, Debug)]
struct Tri {
    p: [[f64; 3]; 3],
    n: [[f64; 3]; 3],
    uv: [[f64; 2]; 3],
    mat: usize,
}

/// A camera in room space.
struct CamNode {
    name: String,
    to_world: [[f64; 3]; 4],
    fov: f64,
}

/// A light for both the background and the room render.
#[derive(Clone, Copy, Debug)]
struct RoomLight {
    /// BRender light type (`BR_LIGHT_DIRECT` 1, `BR_LIGHT_POINT` 0).
    lt: i32,
    to_world: [[f64; 3]; 4],
}

impl RoomLight {
    fn direction(&self) -> [f64; 3] {
        let z = self.to_world[2];
        normalize([-z[0], -z[1], -z[2]])
    }
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn normalize(v: [f64; 3]) -> [f64; 3] {
    let l = dot(v, v).sqrt();
    if l > 1e-12 && l.is_finite() {
        v.map(|x| x / l)
    } else {
        [0.0, 0.0, 0.0]
    }
}

/// A rigid frame from a node's world transform (scale and shear removed), translation in
/// room space. `None` if the axes are degenerate.
fn rigid(xf: &Xf, scale: f64, floor: f64) -> Option<[[f64; 3]; 4]> {
    let z = normalize(xf.m[2]);
    let x = normalize(cross(xf.m[1], z));
    let y = cross(z, x);
    if dot(x, x) < 0.5 || dot(z, z) < 0.5 {
        return None;
    }
    let t = xf.m[3];
    let t = [t[0] * scale, t[1] * scale - floor, t[2] * scale];
    t.iter().all(|v| v.is_finite()).then_some([x, y, z, t])
}

/// A camera at `eye` looking at `target` (+Y up): BRender cameras look down −Z.
fn look_at(eye: [f64; 3], target: [f64; 3]) -> Option<[[f64; 3]; 4]> {
    let z = normalize(sub(eye, target));
    let x = normalize(cross([0.0, 1.0, 0.0], z));
    let y = cross(z, x);
    (dot(x, x) > 0.5 && dot(z, z) > 0.5).then_some([x, y, z, eye])
}

struct Scene {
    tris: Vec<Tri>,
    mats: Vec<Mat>,
    texs: Vec<Tex>,
    cams: Vec<CamNode>,
    lights: Vec<RoomLight>,
    floor: f64,
}

/// Read the glTF scene into room space.
fn read_scene(
    data: &[u8],
    resolve: Option<Resolver<'_>>,
    opts: &RoomOptions,
    warnings: &mut Vec<String>,
) -> Result<Scene> {
    if data.len() > MAX_INPUT {
        return Err(Error::too_large("glTF file larger than 512 MiB"));
    }
    let scale = opts.scale.unwrap_or(crate::UNITS_PER_METRE);
    if !(scale.is_finite() && scale > 0.0 && scale <= 1e4) {
        return Err(bad("the scale must be in (0, 10000] units per metre"));
    }
    let g = crate::import::parse(data)?;
    let buffers = crate::import::load_buffers(&g, resolve)?;
    let iopts = ImportOptions {
        max_texture: opts.max_texture,
        ..ImportOptions::default()
    };
    let mut cx = Cx::new(&g, Buffers::new(buffers), resolve, &iopts);
    let doc = &g.document;
    if doc.nodes().len() > MAX_NODES {
        return Err(Error::too_large("too many nodes"));
    }
    let scene = match opts.scene {
        Some(i) => doc
            .scenes()
            .nth(i)
            .ok_or_else(|| bad(format!("no scene {i}")))?,
        None => doc
            .default_scene()
            .or_else(|| doc.scenes().next())
            .ok_or_else(|| bad("the file has no scene"))?,
    };

    // Node world transforms, preorder from the roots.
    let n = doc.nodes().len();
    let nodes: Vec<gltf::Node<'_>> = doc.nodes().collect();
    let mut world: Vec<Option<Xf>> = vec![None; n];
    let mut order = Vec::new();
    let mut helpers = 0usize;
    let mut stack: Vec<(usize, Xf)> = scene.nodes().map(|nd| (nd.index(), Xf::IDENTITY)).collect();
    stack.reverse();
    while let Some((i, parent)) = stack.pop() {
        if world[i].is_some() {
            return Err(bad(format!("node {i} appears twice in the scene")));
        }
        let m = nodes[i].transform().matrix();
        let c: [f64; 16] = std::array::from_fn(|k| f64::from(m[k / 4][k % 4]));
        let w = Xf::from_column_major(&c).then(&parent);
        if !w.is_finite() {
            return Err(bad(format!("node {i}: a transform that is not finite")));
        }
        world[i] = Some(w);
        if !opts.keep_helpers && nodes[i].name().is_some_and(crate::fbx::is_unreal_helper) {
            helpers += 1;
            continue;
        }
        order.push(i);
        for ch in nodes[i].children().collect::<Vec<_>>().into_iter().rev() {
            stack.push((ch.index(), w));
        }
    }

    if helpers > 0 {
        warnings.push(format!(
            "{helpers} collision or socket helper node(s) (UCX_, UBX_, USP_, UCP_, SOCKET_) left out"
        ));
    }

    // Geometry, in metres (world space).
    struct Raw {
        p: [[f64; 3]; 3],
        n: [[f64; 3]; 3],
        uv: [[f64; 2]; 3],
        mat: Option<usize>,
        node: usize,
    }
    let mut raw: Vec<Raw> = Vec::new();
    for &i in &order {
        let Some(mesh) = nodes[i].mesh() else {
            continue;
        };
        let w = world[i].unwrap_or(Xf::IDENTITY);
        let nm = w
            .normal_matrix()
            .unwrap_or([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]);
        let mirrored = w.determinant() < 0.0;
        for prim in mesh.primitives() {
            let Some(geo) = cx.primitive(&prim, 0)? else {
                continue;
            };
            if raw.len().saturating_add(geo.tris.len()) > MAX_TRIANGLES {
                return Err(Error::too_large(format!(
                    "more than {MAX_TRIANGLES} triangles"
                )));
            }
            for t in &geo.tris {
                let mut t = t.map(|v| v as usize);
                if mirrored {
                    t.swap(1, 2);
                }
                let p = t.map(|v| w.point(geo.positions[v]));
                let nn = t.map(|v| {
                    let a = geo.normals[v];
                    normalize(std::array::from_fn(|c| {
                        a[0] * nm[0][c] + a[1] * nm[1][c] + a[2] * nm[2][c]
                    }))
                });
                raw.push(Raw {
                    p,
                    n: nn,
                    uv: t.map(|v| geo.uvs[v]),
                    mat: geo.material,
                    node: i,
                });
            }
        }
    }
    if raw.is_empty() {
        return Err(bad("the scene has no triangles"));
    }

    // The floor (metres).
    // Nodes named as the floor: a word of the name (split at anything but letters and
    // digits) starting with "floor" or "ground" ("Floor.001", "GroundPlane"; not
    // "Background wall").
    let named_floors: Vec<usize> = order
        .iter()
        .copied()
        .filter(|&i| {
            nodes[i].name().is_some_and(|nm| {
                nm.to_ascii_lowercase()
                    .split(|c: char| !c.is_ascii_alphanumeric())
                    .any(|w| w.starts_with("floor") || w.starts_with("ground"))
            })
        })
        .collect();
    // The largest upward-facing horizontal area of some triangles, by height (1 cm bands):
    // the band's area-weighted mean height.
    let largest_up = |node: Option<usize>| -> Option<f64> {
        let mut area: HashMap<i64, (f64, f64)> = HashMap::new();
        for r in raw.iter().filter(|r| node.is_none_or(|i| r.node == i)) {
            let c = cross(sub(r.p[1], r.p[0]), sub(r.p[2], r.p[0]));
            let len = dot(c, c).sqrt();
            if len > 0.0 && c[1] / len > 0.95 {
                let y = r.p.iter().map(|q| q[1]).sum::<f64>() / 3.0;
                let e = area.entry((y * 100.0).round() as i64).or_default();
                e.0 += len / 2.0;
                e.1 += len / 2.0 * y;
            }
        }
        area.into_iter()
            .max_by(|a, b| a.1.0.total_cmp(&b.1.0).then(b.0.cmp(&a.0)))
            .map(|(_, (a, ay))| ay / a)
    };
    let highest = |node: usize| {
        raw.iter()
            .filter(|r| r.node == node)
            .flat_map(|r| r.p.iter().map(|q| q[1]))
            .reduce(f64::max)
    };
    let floor_m = match opts.floor {
        Some(f) if f.is_finite() => f,
        Some(_) => return Err(bad("the floor height must be finite")),
        // A floor node's top (the first with upward-facing area: its largest upward
        // surface; else the first one's highest point), else the scene's largest upward
        // surface, else its lowest point.
        None => named_floors
            .iter()
            .find_map(|&i| largest_up(Some(i)))
            .or_else(|| named_floors.first().and_then(|&i| highest(i)))
            .or_else(|| largest_up(None))
            .unwrap_or_else(|| {
                raw.iter()
                    .flat_map(|r| r.p.iter().map(|q| q[1]))
                    .fold(f64::INFINITY, f64::min)
            }),
    };
    let floor = floor_m * scale;
    let to_room = |q: [f64; 3]| [q[0] * scale, q[1] * scale - floor, q[2] * scale];

    // Materials and textures.
    let mut mats: Vec<Mat> = Vec::new();
    let mut mat_index: HashMap<Option<usize>, usize> = HashMap::new();
    let mut texs: Vec<Tex> = Vec::new();
    let mut tex_index: HashMap<String, usize> = HashMap::new();
    let mut texels = 0u64;
    let mut tris = Vec::with_capacity(raw.len());
    for r in &raw {
        let mi = match mat_index.get(&r.mat) {
            Some(&k) => k,
            None => {
                let m = match r.mat.and_then(|k| doc.materials().nth(k)) {
                    None => Mat {
                        color: [0.8, 0.8, 0.8, 1.0],
                        texture: None,
                        alpha: Alpha::Opaque,
                        double_sided: false,
                        unlit: false,
                        emissive: [0.0; 3],
                    },
                    Some(m) => {
                        let pbr = m.pbr_metallic_roughness();
                        let texture = match pbr.base_color_texture() {
                            Some(info) => {
                                if info.tex_coord() != 0 {
                                    cx.warn("a texture on a second UV set uses the first");
                                }
                                // Images are decoded once per source (many image
                                // entries may name one buffer view or file).
                                // (From the JSON: the crate's `Image::source`
                                // trusts the buffer view index.)
                                let image = info.texture().source().index();
                                let key = match doc.as_json().images.get(image) {
                                    Some(ij) => match (&ij.buffer_view, &ij.uri) {
                                        (Some(v), _) => format!("view {}", v.value()),
                                        (None, Some(uri)) => format!("uri {uri}"),
                                        (None, None) => format!("image {image}"),
                                    },
                                    None => format!("image {image}"),
                                };
                                match tex_index.get(&key) {
                                    Some(&k) => Some(k),
                                    None => {
                                        let rgba = cx.image_rgba(image)?;
                                        let n = u64::from(rgba.width()) * u64::from(rgba.height());
                                        texels = texels.saturating_add(n);
                                        if texels > opts.max_texels {
                                            return Err(Error::too_large(format!(
                                                "the textures have more than {} texels in all (lower --max-texture)",
                                                opts.max_texels
                                            )));
                                        }
                                        texs.push(Tex {
                                            w: rgba.width() as usize,
                                            h: rgba.height() as usize,
                                            px: rgba.pixels().map(|p| p.0).collect(),
                                        });
                                        tex_index.insert(key, texs.len() - 1);
                                        Some(texs.len() - 1)
                                    }
                                }
                            }
                            None => None,
                        };
                        let alpha = match m.alpha_mode() {
                            gltf::material::AlphaMode::Opaque => Alpha::Opaque,
                            gltf::material::AlphaMode::Mask => {
                                Alpha::Mask(m.alpha_cutoff().unwrap_or(0.5))
                            }
                            gltf::material::AlphaMode::Blend => {
                                cx.warn("blended transparency is drawn as a mask at one half");
                                Alpha::Mask(0.5)
                            }
                        };
                        Mat {
                            color: pbr.base_color_factor(),
                            texture,
                            alpha,
                            double_sided: m.double_sided(),
                            unlit: m.unlit(),
                            emissive: m.emissive_factor(),
                        }
                    }
                };
                if mats.len() == MAX_MATERIALS {
                    return Err(Error::too_large(format!(
                        "more than {MAX_MATERIALS} materials"
                    )));
                }
                mats.push(m);
                mat_index.insert(r.mat, mats.len() - 1);
                mats.len() - 1
            }
        };
        tris.push(Tri {
            p: r.p.map(to_room),
            n: r.n,
            uv: r.uv,
            mat: mi,
        });
    }

    // Cameras and lights.
    let mut cams = Vec::new();
    let mut lights = Vec::new();
    for &i in &order {
        let w = world[i].unwrap_or(Xf::IDENTITY);
        if let Some(c) = nodes[i].camera() {
            match c.projection() {
                gltf::camera::Projection::Perspective(p) => {
                    if cams.len() == MAX_CAMERAS {
                        return Err(Error::too_large(format!("more than {MAX_CAMERAS} cameras")));
                    }
                    let name = nodes[i]
                        .name()
                        .or(c.name())
                        .map(crate::clean_name)
                        .filter(|n| !n.is_empty())
                        .unwrap_or_else(|| format!("Camera {}", cams.len() + 1));
                    let fov = f64::from(p.yfov());
                    if !(fov > 0.01 && fov < 3.1) {
                        return Err(bad(format!(
                            "camera {name:?}: a vertical field of view of {fov} radians"
                        )));
                    }
                    if let Some(a) = p.aspect_ratio()
                        && (f64::from(a) - 544.0 / 306.0).abs() > 0.01
                    {
                        cx.warn(format!(
                            "camera {name:?}: aspect ratio {a:.3}; 3D Movie Maker's views are 544x306 (1.778), the vertical field of view is kept"
                        ));
                    }
                    let to_world = rigid(&w, scale, floor)
                        .ok_or_else(|| bad(format!("camera {name:?}: a degenerate transform")))?;
                    cams.push(CamNode {
                        name,
                        to_world,
                        fov,
                    });
                }
                gltf::camera::Projection::Orthographic(_) => {
                    cx.warn("orthographic cameras are left out (3D Movie Maker's are perspective)");
                }
            }
        }
        if let Some(l) = nodes[i].light() {
            if lights.len() == MAX_LIGHTS {
                return Err(Error::too_large(format!("more than {MAX_LIGHTS} lights")));
            }
            let Some(to_world) = rigid(&w, scale, floor) else {
                cx.warn("a light with a degenerate transform is left out");
                continue;
            };
            let lt = match l.kind() {
                gltf::khr_lights_punctual::Kind::Directional => 1,
                gltf::khr_lights_punctual::Kind::Point => 0,
                gltf::khr_lights_punctual::Kind::Spot { .. } => {
                    cx.warn("a spot light becomes a point light (BKGD::_SetupLights sets no cone)");
                    0
                }
            };
            lights.push(RoomLight { lt, to_world });
        }
    }
    let has_colour = doc
        .lights()
        .into_iter()
        .flatten()
        .any(|l| l.color() != [1.0, 1.0, 1.0]);
    if has_colour {
        cx.warn("light colours are left out: background lights are white (kbrcLight)");
    }
    warnings.append(&mut cx.warnings);
    Ok(Scene {
        tris,
        mats,
        texs,
        cams,
        lights,
        floor: floor_m,
    })
}

/// Cameras for a scene without any: `n` views from around the room at eye height,
/// looking at its middle.
fn auto_cameras(tris: &[Tri], n: usize, scale: f64) -> Vec<CamNode> {
    let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
    for t in tris {
        for p in &t.p {
            for k in 0..3 {
                lo[k] = lo[k].min(p[k]);
                hi[k] = hi[k].max(p[k]);
            }
        }
    }
    let centre = [(lo[0] + hi[0]) / 2.0, 0.0, (lo[2] + hi[2]) / 2.0];
    let (rx, rz) = ((hi[0] - lo[0]) * 0.4, (hi[2] - lo[2]) * 0.4);
    let eye_y = (1.7 * scale).min((hi[1] * 0.8).max(0.5 * scale));
    let target = [centre[0], 0.5 * scale, centre[2]];
    (0..n)
        .filter_map(|k| {
            let a = std::f64::consts::FRAC_PI_4 + k as f64 * std::f64::consts::TAU / n as f64;
            let eye = [centre[0] + rx * a.cos(), eye_y, centre[2] + rz * a.sin()];
            Some(CamNode {
                name: format!("Auto {}", k + 1),
                to_world: look_at(eye, target)?,
                fov: 50f64.to_radians(),
            })
        })
        .collect()
}

/// Two direct lights like the shipped backgrounds' (from above, one on each side),
/// placed relative to the first view so its subjects are lit from the front.
fn default_lights(first: &[[f64; 3]; 4]) -> Vec<RoomLight> {
    let right = normalize([first[0][0], 0.0, first[0][2]]);
    let fwd = normalize([-first[2][0], 0.0, -first[2][2]]);
    let (right, fwd) = if dot(fwd, fwd) < 0.5 {
        ([1.0, 0.0, 0.0], [0.0, 0.0, -1.0])
    } else {
        (right, fwd)
    };
    let dir = |r: f64, u: f64, f: f64| {
        normalize(std::array::from_fn(|k| {
            r * right[k] + f * fwd[k] + u * [0.0, 1.0, 0.0][k]
        }))
    };
    [dir(0.45, -0.6, 0.65), dir(-0.6, -0.5, 0.6)]
        .into_iter()
        .filter_map(|d| {
            let z = d.map(|v| -v);
            let helper = if z[1].abs() < 0.9 {
                [0.0, 1.0, 0.0]
            } else {
                [1.0, 0.0, 0.0]
            };
            let x = normalize(cross(helper, z));
            let y = cross(z, x);
            let pos = first[3];
            let at = [
                pos[0] - d[0] * 300.0,
                pos[1] - d[1] * 300.0,
                pos[2] - d[2] * 300.0,
            ];
            (dot(x, x) > 0.5).then_some(RoomLight {
                lt: 1,
                to_world: [x, y, z, at],
            })
        })
        .collect()
}

// ---------------------------------------------------------------------------------------
// The room render (colour)

/// One view's camera as the renderers use it (from its stored `CAM` record, so they see
/// exactly what 3DMM will).
#[derive(Clone, Copy)]
struct ViewCam {
    to_world: [[f64; 3]; 4],
    world_to_view: Xf,
    scale: f64,
    aspect: f64,
    /// The planes the depth pass (`mm-render`, as BRender) clips at: z′ = 0, i.e.
    /// d = 2·yon·hither/(yon + hither) (about 2 units for 1/5000), and d = yon.
    near: f64,
    far: f64,
}

impl ViewCam {
    fn from_record(r: &CameraRecord) -> ViewCam {
        let m = r.matrix.m.map(|row| row.map(|v| v.to_f64()));
        let xf = Xf { m };
        let fov = f64::from(r.fov.0) / 65536.0 * std::f64::consts::TAU;
        ViewCam {
            to_world: m,
            world_to_view: xf.inverse().unwrap_or(Xf::IDENTITY),
            scale: (fov / 2.0).cos() / (fov / 2.0).sin(),
            aspect: 544.0 / 306.0,
            near: {
                let (h, y) = (r.hither.to_f64(), r.yon.to_f64());
                2.0 * y * h / (y + h)
            },
            far: r.yon.to_f64(),
        }
    }
}

#[derive(Clone, Copy)]
struct CV {
    v: [f64; 3],
    p: [f64; 3],
    n: [f64; 3],
    uv: [f64; 2],
}

fn lerp_cv(a: &CV, b: &CV, t: f64) -> CV {
    let l3 = |x: [f64; 3], y: [f64; 3]| std::array::from_fn(|k| x[k] + (y[k] - x[k]) * t);
    CV {
        v: l3(a.v, b.v),
        p: l3(a.p, b.p),
        n: l3(a.n, b.n),
        uv: [
            a.uv[0] + (b.uv[0] - a.uv[0]) * t,
            a.uv[1] + (b.uv[1] - a.uv[1]) * t,
        ],
    }
}

struct Shading<'a> {
    mats: &'a [Mat],
    texs: &'a [Tex],
    lights: &'a [RoomLight],
    ambient: f64,
}

impl Shading<'_> {
    /// The lit colour (linear) at a point, or `None` where an alpha mask cuts it out.
    fn shade(&self, m: &Mat, p: [f64; 3], n: [f64; 3], uv: [f64; 2]) -> Option<[f64; 3]> {
        let mut c = m.color;
        if let Some(t) = m.texture.and_then(|k| self.texs.get(k)) {
            let s = t.sample(uv[0], uv[1]);
            for k in 0..4 {
                c[k] *= s[k];
            }
        }
        if let Alpha::Mask(cut) = m.alpha
            && c[3] < cut
        {
            return None;
        }
        let albedo = [c[0], c[1], c[2]].map(f64::from);
        if m.unlit {
            return Some(albedo);
        }
        let n = normalize(n);
        // BRender's LightingIndex with ka 0, kd 1 (every shipped actor material).
        let mut l = 0.0;
        for li in self.lights {
            l += match li.lt {
                1 => dot(n, li.direction().map(|v| -v)).max(0.0),
                _ => dot(n, normalize(sub(li.to_world[3], p))).max(0.0),
            };
        }
        let l = l.clamp(0.0, 1.0);
        let lit = (self.ambient + (1.0 - self.ambient) * l)
            / (self.ambient + (1.0 - self.ambient) * RAMP_LEVEL);
        Some(std::array::from_fn(|k| {
            albedo[k] * lit + f64::from(m.emissive[k])
        }))
    }
}

/// Render one view in linear RGB at `w × h` (supersampled). Returns the pixels, or an
/// error when the raster budget runs out.
fn render_colour(
    tris: &[Tri],
    sh: &Shading<'_>,
    cam: &ViewCam,
    w: usize,
    h: usize,
    sky: [f64; 3],
    budget: &mut u64,
) -> Result<Vec<[f64; 3]>> {
    let mut col = vec![sky; w * h];
    let mut inv = vec![0.0f64; w * h];
    let eye = cam.to_world[3];
    let (wf, hf) = (w as f64, h as f64);
    let light_cost = sh.lights.len() as u64;
    for t in tris {
        let m = &sh.mats[t.mat];
        let fnrm = cross(sub(t.p[1], t.p[0]), sub(t.p[2], t.p[0]));
        let facing = dot(fnrm, sub(eye, t.p[0])) > 0.0;
        if !facing && !m.double_sided {
            continue;
        }
        let flip = if facing { 1.0 } else { -1.0 };
        let mut poly: Vec<CV> = (0..3)
            .map(|k| CV {
                v: cam.world_to_view.point(t.p[k]),
                p: t.p[k],
                n: t.n[k].map(|x| x * flip),
                uv: t.uv[k],
            })
            .collect();
        // Clip to near <= d <= far (d = −z in view space), where the depth pass clips, so
        // every pixel with colour has depth.
        for (plane, sign) in [(cam.near, 1.0), (cam.far, -1.0)] {
            let dist = |c: &CV| (-c.v[2] - plane) * sign;
            if poly.iter().all(|c| dist(c) >= 0.0) {
                continue;
            }
            let mut out = Vec::with_capacity(poly.len() + 1);
            for k in 0..poly.len() {
                let (a, b) = (&poly[k], &poly[(k + 1) % poly.len()]);
                let (da, db) = (dist(a), dist(b));
                if da >= 0.0 {
                    out.push(*a);
                }
                if (da >= 0.0) != (db >= 0.0) {
                    out.push(lerp_cv(a, b, da / (da - db)));
                }
            }
            poly = out;
            if poly.len() < 3 {
                break;
            }
        }
        if poly.len() < 3 {
            continue;
        }
        // Project: (x, y, 1/d).
        let proj: Vec<[f64; 3]> = poly
            .iter()
            .map(|c| {
                let d = -c.v[2];
                [
                    (c.v[0] * cam.scale / cam.aspect / d * 0.5 + 0.5) * wf,
                    (0.5 - c.v[1] * cam.scale / d * 0.5) * hf,
                    1.0 / d,
                ]
            })
            .collect();
        for k in 1..poly.len() - 1 {
            let (i0, i1, i2) = (0, k, k + 1);
            let (a, b, c) = (proj[i0], proj[i1], proj[i2]);
            let area = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
            if area.is_nan() || area.abs() <= 1e-12 {
                continue;
            }
            let x0 = (a[0].min(b[0]).min(c[0]) - 0.5).ceil().max(0.0);
            let x1 = (a[0].max(b[0]).max(c[0]) - 0.5).floor().min(wf - 1.0);
            let y0 = (a[1].min(b[1]).min(c[1]) - 0.5).ceil().max(0.0);
            let y1 = (a[1].max(b[1]).max(c[1]) - 0.5).floor().min(hf - 1.0);
            if !(x0 <= x1 && y0 <= y1) {
                continue;
            }
            let cost = ((x1 - x0 + 1.0) * (y1 - y0 + 1.0)) as u64;
            *budget = budget
                .checked_sub(cost)
                .ok_or_else(|| Error::too_large("the scene is too much to draw (raster budget)"))?;
            let (x0, x1, y0, y1) = (x0 as usize, x1 as usize, y0 as usize, y1 as usize);
            let inv_area = 1.0 / area;
            let mut shaded = 0u64;
            for y in y0..=y1 {
                let py = y as f64 + 0.5;
                for x in x0..=x1 {
                    let px = x as f64 + 0.5;
                    let w0 = ((b[0] - px) * (c[1] - py) - (b[1] - py) * (c[0] - px)) * inv_area;
                    let w1 = ((c[0] - px) * (a[1] - py) - (c[1] - py) * (a[0] - px)) * inv_area;
                    let w2 = 1.0 - w0 - w1;
                    if w0 < 0.0 || w1 < 0.0 || w2 < 0.0 {
                        continue;
                    }
                    let iw = w0 * a[2] + w1 * b[2] + w2 * c[2];
                    let idx = y * w + x;
                    if iw <= inv[idx] {
                        continue;
                    }
                    let (q0, q1, q2) = (w0 * a[2] / iw, w1 * b[2] / iw, w2 * c[2] / iw);
                    let (v0, v1, v2) = (&poly[i0], &poly[i1], &poly[i2]);
                    let mix3 = |f: fn(&CV) -> [f64; 3]| -> [f64; 3] {
                        let (x, y, z) = (f(v0), f(v1), f(v2));
                        std::array::from_fn(|k| q0 * x[k] + q1 * y[k] + q2 * z[k])
                    };
                    let uv = [
                        q0 * v0.uv[0] + q1 * v1.uv[0] + q2 * v2.uv[0],
                        q0 * v0.uv[1] + q1 * v1.uv[1] + q2 * v2.uv[1],
                    ];
                    shaded += 1;
                    if let Some(rgb) = sh.shade(m, mix3(|c| c.p), mix3(|c| c.n), uv) {
                        col[idx] = rgb;
                        inv[idx] = iw;
                    }
                }
            }
            // Shading costs a light evaluation per light per pixel.
            *budget = budget
                .checked_sub(shaded * light_cost)
                .ok_or_else(|| Error::too_large("the scene is too much to draw (raster budget)"))?;
        }
    }
    Ok(col)
}

/// Box-filter `src` (`sw × sh`, linear) down to `dw × dh`.
fn downsample(src: &[[f64; 3]], sw: usize, sh: usize, dw: usize, dh: usize) -> Vec<[f64; 3]> {
    let mut out = vec![[0.0; 3]; dw * dh];
    for y in 0..dh {
        let (ya, yb) = (y * sh / dh, ((y + 1) * sh / dh).max(y * sh / dh + 1));
        for x in 0..dw {
            let (xa, xb) = (x * sw / dw, ((x + 1) * sw / dw).max(x * sw / dw + 1));
            let mut acc = [0.0; 3];
            for yy in ya..yb.min(sh) {
                for xx in xa..xb.min(sw) {
                    let p = src[yy * sw + xx];
                    for k in 0..3 {
                        acc[k] += p[k];
                    }
                }
            }
            let n = ((yb.min(sh) - ya) * (xb.min(sw) - xa)).max(1) as f64;
            out[y * dw + x] = acc.map(|v| v / n);
        }
    }
    out
}

fn to_srgb(c: [f64; 3]) -> [u8; 3] {
    c.map(|v| quant::linear_to_srgb(v as f32))
}

// ---------------------------------------------------------------------------------------
// Depth (mm-render)

/// The scene as `mm-render` meshes for the depth pass: one mesh per material, built once
/// for all views. Alpha-masked textures become 0 (hole) / 1 texels; a material whose
/// colour alone is below its mask's cutoff is invisible (the colour pass draws nothing
/// of it) and writes no depth.
fn depth_meshes(scene: &Scene) -> Vec<(mm_render::Mesh, mm_render::Material)> {
    use mm_render::{Material, Mesh, MeshFace, MeshVertex, Texture};
    let mut buckets: Vec<Vec<usize>> = vec![Vec::new(); scene.mats.len()];
    for (i, t) in scene.tris.iter().enumerate() {
        if let Some(b) = buckets.get_mut(t.mat) {
            b.push(i);
        }
    }
    let mut meshes = Vec::new();
    for (m, tris) in scene.mats.iter().zip(&buckets) {
        if tris.is_empty() {
            continue;
        }
        let texture = m.texture.and_then(|k| scene.texs.get(k));
        let texture = match (m.alpha, texture) {
            (Alpha::Mask(cut), Some(t)) => {
                let px =
                    t.px.iter()
                        .map(|c| u8::from(f32::from(c[3]) / 255.0 * m.color[3] >= cut))
                        .collect();
                Texture::new(t.w as u32, t.h as u32, px).map(std::sync::Arc::new)
            }
            (Alpha::Mask(cut), None) if m.color[3] < cut => continue,
            _ => None,
        };
        let mut mesh = Mesh {
            vertices: Vec::with_capacity(tris.len() * 3),
            faces: Vec::with_capacity(tris.len()),
        };
        for &i in tris {
            let t = &scene.tris[i];
            let p =
                t.p.map(|q| Vec3::new(q[0] as f32, q[1] as f32, q[2] as f32));
            let n = (p[1] - p[0]).cross(p[2] - p[0]).normalized();
            let base = mesh.vertices.len() as u32;
            for k in 0..3 {
                mesh.vertices.push(MeshVertex {
                    position: p[k],
                    normal: n,
                    uv: [t.uv[k][0] as f32, t.uv[k][1] as f32],
                });
            }
            mesh.faces.push(MeshFace {
                vertices: [base, base + 1, base + 2],
                normal: n,
                d: n.dot(p[0]),
            });
        }
        let mut mat = Material::brender_default();
        mat.lit = false;
        mat.two_sided = m.double_sided;
        mat.texture = texture;
        meshes.push((mesh, mat));
    }
    meshes
}

/// A view's Z buffer, drawn by `mm-render` with the view's camera: the arithmetic actors
/// are depth-tested with (`floor(32768·(A − B/d))` per pixel, 0xFFFF where nothing is).
fn render_depth(
    meshes: &[(mm_render::Mesh, mm_render::Material)],
    rec: &CameraRecord,
) -> Result<Zbmp> {
    use mm_render::{Camera, Clear, ColorMode, Object, RenderOptions, Renderer, SceneDesc, Target};
    let objects: Vec<Object<'_>> = meshes
        .iter()
        .map(|(mesh, material)| Object {
            mesh,
            to_world: Mat34::IDENTITY,
            material,
        })
        .collect();
    let opts = RenderOptions {
        perspective_textures: true,
        ..RenderOptions::faithful()
    };
    let renderer = Renderer::new(Palette::studio(), opts);
    let (w, h) = VIEW_SIZE;
    let mut target = Target::new(w, h, ColorMode::Indexed).ok_or_else(|| bad("no depth target"))?;
    renderer.render(
        &SceneDesc {
            camera: Camera::from_record(rec),
            background: None,
            clear: Clear::Index(0),
            lights: &[],
            objects: &objects,
        },
        &mut target,
    )?;
    let mut z = Zbmp::new(w as u16, h as u16)?;
    for (o, &d) in z.depth.iter_mut().zip(target.depth()) {
        *o = if d.is_finite() {
            (f64::from(d) * 32768.0).floor().clamp(-32768.0, 32767.0) as i16 as u16
        } else {
            Zbmp::EMPTY
        };
    }
    Ok(z)
}

/// Actor placement points: floor (y = 0) visible in the view, near the bottom middle
/// (where the shipped ones are, around (272, 270)), then one to the side.
///
/// Returns the points and whether a fallback was needed (too little visible floor: a
/// point ahead of the camera or beside the first, checked against what hides it).
fn placement_points(rec: &CameraRecord, depth: &Zbmp) -> (Vec<[f64; 3]>, bool) {
    let cam = mm_render::Camera::from_record(rec);
    let (w, h) = VIEW_SIZE;
    let visible_floor = |x: u32, y: u32| -> Option<[f64; 3]> {
        let (o, d) = cam.ray(x as f32 + 0.5, y as f32 + 0.5, w, h);
        if d.y >= -1e-4 {
            return None;
        }
        let t = -o.y / d.y;
        if !(t > cam.hither * 2.0 && t < cam.yon * 0.5) {
            return None;
        }
        let word = cam.zbuffer_of_distance(t)?;
        let stored = depth.get(x, y)?;
        // The floor is what the view shows there (or nothing is): nothing in front.
        let seen = stored == Zbmp::EMPTY || word <= stored.saturating_add(1);
        let p = o + d * t;
        seen.then_some([f64::from(p.x), 0.0, f64::from(p.z)])
    };
    let column = |x: u32| {
        (150..=280u32)
            .rev()
            .step_by(5)
            .find_map(|y| visible_floor(x, y))
    };
    // A point of the floor plane the view shows (on screen, nothing in front of it).
    let visible = |p: [f64; 3]| -> bool {
        let wp = Vec3::new(p[0] as f32, p[1] as f32, p[2] as f32);
        let Some((x, y, _)) = cam.project(wp, w, h) else {
            return false;
        };
        if !(0.0..w as f32).contains(&x) || !(0.0..h as f32).contains(&y) {
            return false;
        }
        let d = -cam.world_to_view().transform_point(wp).z;
        let (Some(word), Some(stored)) =
            (cam.zbuffer_of_distance(d), depth.get(x as u32, y as u32))
        else {
            return false;
        };
        stored == Zbmp::EMPTY || word <= stored.saturating_add(1)
    };
    let mut out = Vec::new();
    if let Some(p) = column(272) {
        out.push(p);
    }
    for x in [170, 374, 100, 444] {
        if out.len() >= 2 {
            break;
        }
        if let Some(p) = column(x) {
            out.push(p);
        }
    }
    let mut fallback = false;
    if out.is_empty() {
        // No floor in the scanned columns: ahead of the camera on the floor plane, the
        // first distance at which nothing hides it, else 30 units.
        fallback = true;
        let pos = rec.position();
        let f = rec.forward();
        let flat = Vec3::new(f.x, 0.0, f.z).normalized();
        let flat = if flat.length() == 0.0 {
            Vec3::new(0.0, 0.0, -1.0)
        } else {
            flat
        };
        let at = |k: f32| {
            let p = pos + flat * k;
            [f64::from(p.x), 0.0, f64::from(p.z)]
        };
        let p = [30.0, 20.0, 45.0, 15.0, 60.0, 10.0, 90.0, 120.0]
            .into_iter()
            .map(at)
            .find(|&p| visible(p))
            .unwrap_or_else(|| at(30.0));
        out.push(p);
    }
    if out.len() < 2 {
        fallback = true;
        let p = out[0];
        let q = [
            (5.0, 0.0),
            (-5.0, 0.0),
            (0.0, -5.0),
            (0.0, 5.0),
            (10.0, 0.0),
            (-10.0, 0.0),
        ]
        .into_iter()
        .map(|(dx, dz)| [p[0] + dx, 0.0, p[2] + dz])
        .find(|&q| visible(q))
        .unwrap_or([p[0] + 5.0, 0.0, p[2]]);
        out.push(q);
    }
    (out, fallback)
}

// ---------------------------------------------------------------------------------------
// Palette

fn cdist(a: [f64; 3], b: [f64; 3]) -> f64 {
    let d = [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    2.0 * d[0] * d[0] + 4.0 * d[1] * d[1] + 3.0 * d[2] * d[2]
}

/// The background's 90 own colours for `pixels` (sRGB), given the studio's 146 shared
/// ones: median cut over a 5-bit histogram weighted by how badly the shared colours
/// serve each bin, then k-means with the shared colours fixed.
fn own_colours(pixels: &[[u8; 3]], fixed: &[[f64; 3]]) -> Vec<[u8; 3]> {
    // Histogram: count and sum per 5-bit bin.
    let mut bins: HashMap<u16, (f64, [f64; 3])> = HashMap::new();
    for p in pixels {
        let key = (u16::from(p[0] >> 3) << 10) | (u16::from(p[1] >> 3) << 5) | u16::from(p[2] >> 3);
        let e = bins.entry(key).or_insert((0.0, [0.0; 3]));
        e.0 += 1.0;
        for k in 0..3 {
            e.1[k] += f64::from(p[k]);
        }
    }
    let mut pts: Vec<([f64; 3], f64, f64)> = {
        let mut keys: Vec<_> = bins.into_iter().collect();
        keys.sort_by_key(|(k, _)| *k);
        keys.into_iter()
            .map(|(_, (n, s))| {
                let c = s.map(|v| v / n);
                let err = fixed
                    .iter()
                    .map(|&f| cdist(c, f))
                    .fold(f64::INFINITY, f64::min);
                (c, n, n * err.max(1.0))
            })
            .collect()
    };
    if pts.is_empty() {
        return vec![[0, 0, 0]; OWN_COLOURS];
    }
    // Median cut on the weighted points.
    let mut boxes: Vec<Vec<usize>> = vec![(0..pts.len()).collect()];
    while boxes.len() < OWN_COLOURS {
        // The box with the largest weighted spread.
        let spread = |b: &Vec<usize>| -> (f64, usize) {
            let mut best = (0.0, 0);
            for k in 0..3 {
                let lo = b.iter().map(|&i| pts[i].0[k]).fold(f64::INFINITY, f64::min);
                let hi = b
                    .iter()
                    .map(|&i| pts[i].0[k])
                    .fold(f64::NEG_INFINITY, f64::max);
                let wsum: f64 = b.iter().map(|&i| pts[i].2).sum();
                let s = (hi - lo) * wsum;
                if s > best.0 {
                    best = (s, k);
                }
            }
            best
        };
        let Some((bi, (s, axis))) = boxes
            .iter()
            .enumerate()
            .filter(|(_, b)| b.len() > 1)
            .map(|(i, b)| (i, spread(b)))
            .max_by(|a, b| a.1.0.total_cmp(&b.1.0).then(b.0.cmp(&a.0)))
        else {
            break;
        };
        if s <= 0.0 {
            break;
        }
        let mut b = boxes.swap_remove(bi);
        b.sort_by(|&x, &y| pts[x].0[axis].total_cmp(&pts[y].0[axis]).then(x.cmp(&y)));
        let total: f64 = b.iter().map(|&i| pts[i].2).sum();
        let mut acc = 0.0;
        let mut cut = 1;
        for (j, &i) in b.iter().enumerate() {
            acc += pts[i].2;
            if acc >= total / 2.0 {
                cut = (j + 1).clamp(1, b.len() - 1);
                break;
            }
        }
        let rest = b.split_off(cut);
        boxes.push(b);
        boxes.push(rest);
    }
    let mean = |b: &[usize]| -> [f64; 3] {
        let n: f64 = b.iter().map(|&i| pts[i].1).sum();
        std::array::from_fn(|k| {
            b.iter().map(|&i| pts[i].0[k] * pts[i].1).sum::<f64>() / n.max(1e-9)
        })
    };
    let mut own: Vec<[f64; 3]> = boxes.iter().map(|b| mean(b)).collect();
    while own.len() < OWN_COLOURS {
        own.push(own.last().copied().unwrap_or([0.0; 3]));
    }
    // k-means: the shared colours stay put.
    for _ in 0..8 {
        let mut acc = vec![(0.0f64, [0.0f64; 3]); own.len()];
        for (c, n, _) in &pts {
            let mut best = (f64::INFINITY, None);
            for &f in fixed {
                let d = cdist(*c, f);
                if d < best.0 {
                    best = (d, None);
                }
            }
            for (k, &o) in own.iter().enumerate() {
                let d = cdist(*c, o);
                if d < best.0 {
                    best = (d, Some(k));
                }
            }
            if let (_, Some(k)) = best {
                acc[k].0 += n;
                for j in 0..3 {
                    acc[k].1[j] += c[j] * n;
                }
            }
        }
        for (o, (n, s)) in own.iter_mut().zip(&acc) {
            if *n > 0.0 {
                *o = s.map(|v| v / n);
            }
        }
    }
    pts.clear();
    own.iter()
        .map(|c| c.map(|v| v.round().clamp(0.0, 255.0) as u8))
        .collect()
}

/// Nearest-colour lookup over palette entries `FIRST_INDEX..=LAST_INDEX`, cached per
/// exact colour.
struct Nearest {
    colors: Vec<(u8, [f64; 3])>,
    cache: HashMap<[u8; 3], u8>,
}

impl Nearest {
    fn new(p: &Palette) -> Nearest {
        Nearest {
            colors: (FIRST_INDEX..=LAST_INDEX)
                .map(|i| (i, p.get(i).map(f64::from)))
                .collect(),
            cache: HashMap::new(),
        }
    }
    fn get(&mut self, c: [u8; 3]) -> u8 {
        if let Some(&i) = self.cache.get(&c) {
            return i;
        }
        let cf = c.map(f64::from);
        let i = self
            .colors
            .iter()
            .min_by(|a, b| {
                cdist(cf, a.1)
                    .total_cmp(&cdist(cf, b.1))
                    .then(a.0.cmp(&b.0))
            })
            .map_or(FIRST_INDEX, |x| x.0);
        self.cache.insert(c, i);
        i
    }
}

fn quantize_view(
    px: &[[u8; 3]],
    w: usize,
    pal: &Palette,
    near: &mut Nearest,
    dither: bool,
) -> Vec<u8> {
    let h = px.len() / w.max(1);
    let mut out = vec![FIRST_INDEX; px.len()];
    let mut err = vec![[0i32; 3]; w + 2];
    let mut next = vec![[0i32; 3]; w + 2];
    for y in 0..h {
        for x in 0..w {
            let p = px[y * w + x];
            let want: [i32; 3] = std::array::from_fn(|k| {
                i32::from(p[k]) + if dither { err[x + 1][k] / 16 } else { 0 }
            });
            let i = near.get(want.map(|v| v.clamp(0, 255) as u8));
            out[y * w + x] = i;
            if dither {
                let got = pal.get(i);
                for k in 0..3 {
                    let e = (want[k].clamp(0, 255) - i32::from(got[k])).clamp(-255, 255);
                    err[x + 2][k] += e * 7;
                    next[x][k] += e * 3;
                    next[x + 1][k] += e * 5;
                    next[x + 2][k] += e;
                }
            }
        }
        if dither {
            std::mem::swap(&mut err, &mut next);
            next.iter_mut().for_each(|e| *e = [0; 3]);
        }
    }
    out
}

// ---------------------------------------------------------------------------------------

/// Import a glTF (or FBX, told by its bytes) scene as a background (see the module docs).
pub fn import_room(
    data: &[u8],
    resolve: Option<Resolver<'_>>,
    opts: &RoomOptions,
) -> Result<ImportedRoom> {
    if crate::fbx::is_fbx(data) {
        return crate::fbx::import_room(data, resolve, opts);
    }
    import_room_gltf(data, resolve, opts)
}

/// Import a glTF room only.
pub(crate) fn import_room_gltf(
    data: &[u8],
    resolve: Option<Resolver<'_>>,
    opts: &RoomOptions,
) -> Result<ImportedRoom> {
    if !(1..=MAX_SS).contains(&opts.ss) {
        return Err(bad(format!("supersampling must be 1..={MAX_SS}")));
    }
    if !(0.0..=1.0).contains(&opts.ambient) {
        return Err(bad("ambient must be in 0..=1"));
    }
    let mut warnings = Vec::new();
    let mut scene = read_scene(data, resolve, opts, &mut warnings)?;
    let scale = opts.scale.unwrap_or(crate::UNITS_PER_METRE);
    if scene.cams.is_empty() {
        match opts.auto_cameras {
            Some(n) if (1..=MAX_CAMERAS).contains(&n) => {
                scene.cams = auto_cameras(&scene.tris, n, scale);
                if scene.cams.is_empty() {
                    return Err(bad("no camera could be placed"));
                }
            }
            Some(_) => return Err(bad(format!("--auto-cameras must be 1..={MAX_CAMERAS}"))),
            None => {
                return Err(bad(
                    "the file has no cameras: add camera objects in Blender (each becomes a view), or pass --auto-cameras N",
                ));
            }
        }
    }
    if scene.lights.is_empty() {
        scene.lights = default_lights(&scene.cams[0].to_world);
        warnings.push(
            "no lights in the file: two direct lights like the shipped backgrounds' are used"
                .into(),
        );
    }
    // The records first: the renders use the stored (16.16) cameras.
    let mut records = Vec::with_capacity(scene.cams.len());
    for c in &scene.cams {
        let r = CameraRecord::from_fields(c.to_world, HITHER, YON, c.fov, &[[0.0; 3]]).ok_or_else(
            || {
                bad(format!(
                    "camera {:?} is out of 3D Movie Maker's range (16.16)",
                    c.name
                ))
            },
        )?;
        records.push(r);
    }
    let lights: Vec<BkgdLight> = scene
        .lights
        .iter()
        .map(|l| {
            bkgd_build::light(l.to_world, l.lt, 1.0)
                .ok_or_else(|| bad("a light is out of 3D Movie Maker's range (16.16)"))
        })
        .collect::<Result<_>>()?;
    // The lights as stored, for the room render too.
    let stored_lights: Vec<RoomLight> = lights
        .iter()
        .zip(&scene.lights)
        .map(|(b, l)| RoomLight {
            lt: l.lt,
            to_world: b.matrix.m.map(|r| r.map(|v| v.to_f64())),
        })
        .collect();

    let (w, h) = (VIEW_SIZE.0 as usize, VIEW_SIZE.1 as usize);
    let ss = opts.ss as usize;
    let sky = opts.sky.map(|v| f64::from(quant::srgb_to_linear(v)));
    let sh = Shading {
        mats: &scene.mats,
        texs: &scene.texs,
        lights: &stored_lights,
        ambient: opts.ambient,
    };
    let mut budget = opts.max_raster;
    let depth_scene = depth_meshes(&scene);
    let mut colour = Vec::with_capacity(records.len());
    let mut depths = Vec::with_capacity(records.len());
    for r in &records {
        // Each view costs its buffers whatever is in it (the colour pass, the depth pass).
        budget = budget
            .checked_sub(((w * ss) * (h * ss) + w * h) as u64)
            .ok_or_else(|| Error::too_large("the scene is too much to draw (raster budget)"))?;
        let cam = ViewCam::from_record(r);
        let big = render_colour(&scene.tris, &sh, &cam, w * ss, h * ss, sky, &mut budget)?;
        colour.push(downsample(&big, w * ss, h * ss, w, h));
        depths.push(render_depth(&depth_scene, r)?);
    }
    // Placement points, now that the depth is known.
    for ((r, c), z) in records.iter_mut().zip(&scene.cams).zip(&depths) {
        let (places, fallback) = placement_points(r, z);
        if fallback {
            warnings.push(format!(
                "view {:?}: too little floor (y = 0) in view to place actors; the placement points are guesses (check --floor)",
                c.name
            ));
        }
        *r = CameraRecord::from_fields(c.to_world, HITHER, YON, c.fov, &places)
            .ok_or_else(|| bad("a placement point is out of range"))?;
    }

    // The palette: the studio's shared colours and 90 of the background's own.
    let studio = Palette::studio();
    let srgb: Vec<Vec<[u8; 3]>> = colour
        .iter()
        .map(|v| v.iter().map(|&c| to_srgb(c)).collect())
        .collect();
    // The shared colours as every shipped background has them (the studio's, but index
    // 12 is (239, 239, 239) in all 12 shipped GLCRs).
    let shared = bkgd_build::shipped_shared_colours();
    let fixed: Vec<[f64; 3]> = shared.iter().map(|c| c.map(f64::from)).collect();
    let all: Vec<[u8; 3]> = srgb.iter().flatten().copied().collect();
    let own = own_colours(&all, &fixed);
    let table_rgb: Vec<[u8; 3]> = shared.into_iter().chain(own).collect();
    let table = ColorTable::from_rgb(&table_rgb);
    let screen = studio.with_overlay(usize::from(FIRST_INDEX), &table);
    let mut near = Nearest::new(&screen);

    let mut views = Vec::with_capacity(records.len());
    let mut truecolor = Vec::with_capacity(records.len());
    let mut thumbnails = Vec::with_capacity(records.len());
    let mut thumbq = Quantizer::new(&studio);
    for ((r, px), (lin, z)) in records.iter().zip(&srgb).zip(colour.iter().zip(depths)) {
        let idx = quantize_view(px, w, &screen, &mut near, opts.dither);
        let img = IndexedImage::from_pixels(w as u32, h as u32, idx)?;
        let picture = Mbmp::from_image(
            &img,
            EncodeOptions {
                ref_x: w as i32,
                ref_y: h as i32,
                mask: false,
                fill: 0,
                order: mm_core::ByteOrder::Little,
            },
        )?;
        views.push(NewView {
            camera: r.clone(),
            picture,
            depth: z,
        });
        truecolor.push(RgbaImage {
            width: w as u32,
            height: h as u32,
            rgba: px.iter().flat_map(|c| [c[0], c[1], c[2], 255]).collect(),
        });
        let (tw, th) = (THUMB_SIZE.0 as usize, THUMB_SIZE.1 as usize);
        let small = downsample(lin, w, h, tw, th);
        let rgba: Vec<[u8; 4]> = small
            .iter()
            .map(|&c| {
                let s = to_srgb(c);
                [s[0], s[1], s[2], 255]
            })
            .collect();
        let t = thumbq.quantize(&studio, &rgba, tw, opts.dither);
        thumbnails.push(IndexedImage::from_pixels(tw as u32, th as u32, t)?);
    }

    let name = background_name(opts.name.as_deref().unwrap_or(DEFAULT_BASE));
    if name.len() == " Background".len() {
        return Err(bad("the background's name is empty"));
    }
    let background = NewBackground {
        name,
        header: bkgd_build::shipped_header(),
        sound: None,
        lights,
        lights_osk: bkgd_build::OSK_WIN,
        palette: Some(table),
        views,
    };
    background.validate()?;
    Ok(ImportedRoom {
        background,
        view_names: scene.cams.iter().map(|c| c.name.clone()).collect(),
        thumbnails,
        truecolor,
        floor: scene.floor,
        warnings,
    })
}
