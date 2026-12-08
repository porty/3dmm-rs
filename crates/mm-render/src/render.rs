//! The renderer: BRender's Z-buffer pipeline (`BrZbSceneRender`) for 3DMM's materials.
//!
//! Per object (one posed body part), following `zb/zbmesh.c` and `fw/surface.c`:
//!
//! 1. lights are brought into the model's space (`SurfacePerModel`);
//! 2. faces with `n · eye_model < d` are culled (`ZbFindVisibleFaces`) unless two-sided;
//! 3. vertices are lit (`LightingIndex`: `l = ka + Σ lights`, clamped to 0..1, then
//!    `i = index_base + ½ + index_range · l`) — per vertex for `BR_MATF_SMOOTH`, once per face
//!    otherwise (`LightingFaceIndex` truncates to an integer);
//! 4. triangles are clipped to the hither/yon planes (and a guard band) in homogeneous space,
//!    projected, and scan-converted with screen-linear (affine) Z, intensity and UV — the
//!    "PIZ2TIA" family — testing `z <= zbuffer` (later writes win ties);
//! 5. the pixel is `shade_table[floor(i)][texel]` for textured materials (texel 0 is a hole)
//!    or palette index `floor(i)` for ramp materials.

use mm_bkgd::View;
use mm_core::{Error, Result};
use mm_image::{IndexedImage, Palette, RgbaImage, Zbmp};
use mm_math::{Mat34, Vec3};

use crate::camera::Camera;
use crate::light::{Light, LightKind};
use crate::material::{Material, Texture};
use crate::math::{column, mat_finite, sin_cos, t_apply_v};
use crate::mesh::Mesh;
use crate::shade::ShadeTable;
use crate::target::{ColorMode, Target};

/// `SPECULARPOW_CUTOFF` (`fw/fw.h`).
const SPECULAR_CUTOFF: f32 = 0.6172;
/// `BR_SCALAR_EPSILON` in 16.16.
const SCALAR_EPSILON: f32 = 1.0 / 65536.0;
/// x/y guard band, in multiples of the viewport half-size, before triangles get clipped.
const GUARD: f32 = 2.0;
/// Sub-pixel precision of the rasteriser (8 bits).
const SUB: f32 = 256.0;

/// A pre-rendered background: picture (palette indices) and Z buffer.
#[derive(Clone, Debug, PartialEq)]
pub struct Backdrop {
    pub image: IndexedImage,
    /// `ZBMP` words (`image` sized; may be empty = everything far).
    pub depth: Zbmp,
    /// Truecolor targets: the picture already resampled (e.g. upscaled with
    /// [`mm_image::scale`]) to any size, used for colour instead of `image` (sampled
    /// nearest, so at the target's size, or a whole fraction of it, pixel for pixel).
    /// Coverage and depth still come from `image` and `depth`, nearest, so actors are
    /// hidden by the scenery exactly as at the original size.
    pub color: Option<std::sync::Arc<RgbaImage>>,
}

impl Backdrop {
    /// The picture and depth of a background view, aligned as `BWLD::FSetBackground` does.
    pub fn from_view(view: &View) -> Backdrop {
        Backdrop {
            image: view.indexed(),
            depth: view.depth.clone(),
            color: None,
        }
    }

    /// The picture in the palette's colours (holes transparent), for resampling into
    /// [`color`](Self::color).
    pub fn to_rgba(&self, palette: &Palette) -> RgbaImage {
        let (w, h) = (self.image.width, self.image.height);
        let n = (w as usize) * (h as usize);
        let mut rgba = Vec::with_capacity(n * 4);
        for i in 0..n {
            match self.image.pixels.get(i) {
                Some(&p) if self.image.is_opaque(i) => {
                    let c = palette.get(p);
                    rgba.extend_from_slice(&[c[0], c[1], c[2], 255]);
                }
                _ => rgba.extend_from_slice(&[0, 0, 0, 0]),
            }
        }
        RgbaImage {
            width: w,
            height: h,
            rgba,
        }
    }

    /// Background depth at stage pixel `(x, y)` in the renderer's normalised space.
    #[inline]
    fn depth_at(&self, x: u32, y: u32) -> f32 {
        self.depth
            .get(x, y)
            .and_then(mm_image::Zbmp::ndc_of)
            .unwrap_or(f32::INFINITY)
    }
}

/// What uncovered pixels become when there is no backdrop (or the picture has holes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Clear {
    /// Fully transparent.
    Transparent,
    /// An opaque palette index.
    Index(u8),
    /// An opaque colour (truecolor), or the nearest palette entry (indexed).
    Rgba([u8; 4]),
}

/// One thing to draw: a mesh, its model-to-world matrix and its material.
#[derive(Clone, Copy, Debug)]
pub struct Object<'a> {
    pub mesh: &'a Mesh,
    pub to_world: Mat34,
    pub material: &'a Material,
}

/// Everything one frame needs.
#[derive(Clone, Copy, Debug)]
pub struct SceneDesc<'a> {
    pub camera: Camera,
    /// Composite over this background (scaled to the target with nearest sampling).
    pub background: Option<&'a Backdrop>,
    /// Fill for pixels the background doesn't cover (or all pixels without one).
    pub clear: Clear,
    pub lights: &'a [Light],
    pub objects: &'a [Object<'a>],
}

/// Rendering switches. [`RenderOptions::faithful`] reproduces 3DMM; the rest are
/// enhancements for higher-quality export.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RenderOptions {
    pub mode: ColorMode,
    /// Perspective-correct UVs (BRender in 3DMM: affine).
    pub perspective_textures: bool,
    /// Bilinear texture filtering (truecolor mode only).
    pub bilinear: bool,
    /// Light textures with a generated shade table (3DMM's table is the identity, so
    /// textures are unlit).
    pub lit_textures: bool,
    /// Quantise actor depth to 16 bits like BRender's Z buffer before testing.
    pub quantize_depth: bool,
    /// Back-face culling as BRender (off = draw every face).
    pub cull: bool,
}

impl Default for RenderOptions {
    fn default() -> Self {
        RenderOptions::faithful()
    }
}

impl RenderOptions {
    /// What 3DMM shows: indexed, affine textures, unlit textures, 16-bit depth.
    pub const fn faithful() -> Self {
        RenderOptions {
            mode: ColorMode::Indexed,
            perspective_textures: false,
            bilinear: false,
            lit_textures: false,
            quantize_depth: true,
            cull: true,
        }
    }

    /// Truecolor with the same lighting, perspective-correct and bilinear textures.
    pub const fn smooth() -> Self {
        RenderOptions {
            mode: ColorMode::TrueColor,
            perspective_textures: true,
            bilinear: true,
            lit_textures: false,
            quantize_depth: false,
            cull: true,
        }
    }
}

/// Counters from one [`Renderer::render`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RenderStats {
    pub objects: usize,
    /// Objects skipped (singular or non-finite matrices).
    pub objects_skipped: usize,
    pub faces: usize,
    pub faces_culled: usize,
    /// Faces skipped because they name a vertex the mesh does not have.
    pub faces_invalid: usize,
    /// Faces entirely outside the view volume.
    pub faces_clipped_away: usize,
    pub triangles_rasterised: usize,
    pub pixels_written: usize,
}

/// The renderer: palette, shade tables and options. Cheap to keep around.
#[derive(Clone, Debug)]
pub struct Renderer {
    palette: Palette,
    pal_f: [[f32; 3]; 256],
    shade: ShadeTable,
    lit_shade: ShadeTable,
    pub options: RenderOptions,
}

impl Default for Renderer {
    fn default() -> Self {
        Renderer::new(Palette::studio(), RenderOptions::faithful())
    }
}

impl Renderer {
    /// A renderer for `palette` (normally [`Background::screen_palette`] of
    /// [`Palette::studio`]) with the studio shade table.
    ///
    /// [`Background::screen_palette`]: mm_bkgd::Background::screen_palette
    pub fn new(palette: Palette, options: RenderOptions) -> Renderer {
        let mut r = Renderer {
            pal_f: [[0.0; 3]; 256],
            shade: ShadeTable::studio(),
            lit_shade: ShadeTable::identity(16),
            palette,
            options,
        };
        r.set_palette(r.palette.clone());
        r
    }

    /// The palette colours are computed with and indexed targets resolve through.
    pub fn palette(&self) -> &Palette {
        &self.palette
    }

    /// Changes the palette (e.g. when the background changes).
    pub fn set_palette(&mut self, palette: Palette) {
        for (i, c) in palette.colors.iter().enumerate() {
            self.pal_f[i] = c.map(|v| v as f32);
        }
        self.lit_shade = ShadeTable::generate(&palette, self.shade.rows(), 10..=155);
        self.palette = palette;
    }

    /// Replaces the shade table used for textured materials (default: the studio's).
    pub fn set_shade_table(&mut self, table: ShadeTable) {
        self.lit_shade = ShadeTable::generate(&self.palette, table.rows(), 10..=155);
        self.shade = table;
    }

    /// The shade table textured materials use.
    pub fn shade_table(&self) -> &ShadeTable {
        &self.shade
    }

    /// Renders `scene` into `target` (cleared first: background or `scene.clear`).
    ///
    /// Fails, drawing nothing, if the target's colour mode is not `options.mode`.
    pub fn render(&self, scene: &SceneDesc<'_>, target: &mut Target) -> Result<RenderStats> {
        if target.mode() != self.options.mode {
            return Err(Error::invalid(format!(
                "target is {:?} but the renderer's options are {:?}",
                target.mode(),
                self.options.mode
            )));
        }
        self.clear(scene, target);
        self.draw_objects(scene, target)
    }

    /// [`render`](Self::render) without clearing: draws `scene.objects` over what `target`
    /// holds. A target cleared once by rendering a scene without objects, and copied
    /// ([`Target::copy_from`]) before each frame, gives the same pixels as `render` with the
    /// same background, clear, size and palette, without redoing the background per frame.
    ///
    /// Fails, drawing nothing, if the target's colour mode is not `options.mode`.
    pub fn draw(&self, scene: &SceneDesc<'_>, target: &mut Target) -> Result<RenderStats> {
        if target.mode() != self.options.mode {
            return Err(Error::invalid(format!(
                "target is {:?} but the renderer's options are {:?}",
                target.mode(),
                self.options.mode
            )));
        }
        self.draw_objects(scene, target)
    }

    fn draw_objects(&self, scene: &SceneDesc<'_>, target: &mut Target) -> Result<RenderStats> {
        let mut stats = RenderStats::default();
        let mut frame = Frame::new(self, scene, target);
        for obj in scene.objects {
            stats.objects += 1;
            if !frame.draw_object(obj, target, &mut stats) {
                stats.objects_skipped += 1;
            }
        }
        Ok(stats)
    }

    /// Convenience: renders at `factor`× the given size and box-filters down to RGBA.
    pub fn render_rgba(
        &self,
        scene: &SceneDesc<'_>,
        width: u32,
        height: u32,
        factor: u32,
    ) -> Option<(mm_image::RgbaImage, RenderStats)> {
        let f = factor.max(1);
        let mut t = Target::new(
            width.checked_mul(f)?,
            height.checked_mul(f)?,
            self.options.mode,
        )?;
        let stats = self.render(scene, &mut t).ok()?;
        Some((t.resolve(f, &self.palette), stats))
    }

    fn nearest_index(&self, c: [u8; 4]) -> u8 {
        let mut best = (u32::MAX, 0u8);
        for (i, p) in self.palette.colors.iter().enumerate() {
            let d: u32 = (0..3)
                .map(|k| (p[k] as i32 - c[k] as i32).pow(2) as u32)
                .sum();
            if d < best.0 {
                best = (d, i as u8);
            }
        }
        best.1
    }

    fn clear(&self, scene: &SceneDesc<'_>, t: &mut Target) {
        let (w, h) = (t.width(), t.height());
        let fill = match scene.clear {
            Clear::Transparent => (0u8, [0u8; 4]),
            Clear::Index(i) => {
                let c = self.palette.get(i);
                (i, [c[0], c[1], c[2], 255])
            }
            Clear::Rgba(c) => (self.nearest_index(c), c),
        };
        let indexed = t.mode() == ColorMode::Indexed;
        let bg = scene
            .background
            .filter(|b| b.image.width > 0 && b.image.height > 0);
        let (bw, bh) = bg.map_or((1, 1), |b| (b.image.width, b.image.height));
        let cols: Vec<u32> = (0..w)
            .map(|x| ((x as u64 * bw as u64) / w as u64) as u32)
            .collect();
        // A resampled colour picture (truecolor only).
        let color = bg
            .and_then(|b| b.color.as_deref())
            .filter(|c| !indexed && c.width > 0 && c.height > 0)
            .filter(|c| c.rgba.len() >= (c.width as usize) * (c.height as usize) * 4);
        let ccols: Vec<usize> = match color {
            Some(c) => (0..w)
                .map(|x| ((x as u64 * c.width as u64) / w as u64) as usize)
                .collect(),
            None => Vec::new(),
        };
        for y in 0..h {
            let by = ((y as u64 * bh as u64) / h as u64) as u32;
            let crow = color.map(|c| ((y as u64 * c.height as u64) / h as u64) as usize);
            let (by, bw) = (by as u64, bw as u64);
            for x in 0..w {
                let i = (y * w + x) as usize;
                let mut px = None;
                let mut depth = f32::INFINITY;
                if let Some(b) = bg {
                    let bx = cols[x as usize];
                    let bi = (by * bw + bx as u64) as usize;
                    // The fields are public: a short pixel vector leaves those pixels clear.
                    if b.image.is_opaque(bi) {
                        px = b.image.pixels.get(bi).copied();
                    }
                    depth = b.depth_at(bx, by as u32);
                }
                t.depth[i] = depth;
                if indexed {
                    match px {
                        Some(p) => {
                            t.index[i] = p;
                            t.alpha[i] = 255;
                        }
                        None => {
                            t.index[i] = fill.0;
                            t.alpha[i] = fill.1[3];
                        }
                    }
                } else {
                    t.rgba[i] = match (px, color, crow) {
                        (Some(_), Some(c), Some(cy)) => {
                            let ci = (cy * c.width as usize + ccols[x as usize]) * 4;
                            let p = &c.rgba[ci..ci + 3];
                            [p[0], p[1], p[2], 255]
                        }
                        (Some(p), _, _) => {
                            let c = self.palette.get(p);
                            [c[0], c[1], c[2], 255]
                        }
                        (None, _, _) => fill.1,
                    };
                }
            }
        }
    }
}

/// A light after `SurfacePerScene`: in view space.
#[derive(Clone, Copy, Debug)]
struct SceneLight {
    kind: LightKind,
    view_space: bool,
    intensity: f32,
    attenuation: [f32; 3],
    /// Column 2 of view→light: the light's +Z axis in view space.
    view_direction: Vec3,
    /// The light's origin in view space.
    view_position: Vec3,
    cos_inner: f32,
    cos_outer: f32,
}

/// A light ready for evaluation in some space (model, or view for `BR_LIGHT_VIEW`).
#[derive(Clone, Copy, Debug)]
struct ActiveLight {
    kind: LightKind,
    attenuated: bool,
    intensity: f32,
    attenuation: [f32; 3],
    /// Direct: unit direction × intensity; spot: unit direction.
    direction: Vec3,
    half: Vec3,
    position: Vec3,
    cos_inner: f32,
    cos_outer: f32,
}

struct Frame<'r> {
    r: &'r Renderer,
    world_to_view: Mat34,
    scale_x: f32,
    scale_y: f32,
    depth_a: f32,
    depth_b: f32,
    lights: Vec<SceneLight>,
    width: f32,
    height: f32,
    /// Per-object buffers, kept between objects (no allocation per object).
    scratch: Scratch,
}

#[derive(Default)]
struct Scratch {
    model_lights: Vec<ActiveLight>,
    view_lights: Vec<ActiveLight>,
    verts: Vec<ClipVert>,
}

/// Per-pixel shading of one triangle.
#[derive(Clone, Copy)]
struct Shading<'a> {
    texture: Option<&'a Texture>,
    lit: bool,
    index_base: u8,
    index_range: u8,
    /// Constant intensity for flat faces.
    flat: Option<f32>,
}

#[derive(Clone, Copy, Debug, Default)]
struct ClipVert {
    /// `(x·s/aspect, y·s, −sz, w)`: `z' = p[2]/p[3]`.
    p: [f32; 4],
    /// `(u, v, intensity)`, u/v in texels.
    a: [f32; 3],
}

#[derive(Clone, Copy, Debug, Default)]
struct ScreenVert {
    x: f32,
    y: f32,
    z: f32,
    inv_w: f32,
    a: [f32; 3],
}

impl<'r> Frame<'r> {
    fn new(r: &'r Renderer, scene: &SceneDesc<'_>, t: &Target) -> Frame<'r> {
        let cam = &scene.camera;
        let world_to_view = cam.world_to_view();
        let s = cam.projection_scale();
        let (depth_a, depth_b) = cam.depth_constants();
        let mut lights = Vec::new();
        for l in scene.lights {
            if !mat_finite(&l.to_world) {
                continue;
            }
            let to_view = l.to_world.then(&world_to_view);
            let Some(view_to_light) = to_view.inverse() else {
                continue;
            };
            let (cos_inner, cos_outer) = match l.kind {
                LightKind::Spot { inner, outer } => (
                    sin_cos(inner as f64).1 as f32,
                    sin_cos(outer as f64).1 as f32,
                ),
                _ => (1.0, 1.0),
            };
            lights.push(SceneLight {
                kind: l.kind,
                view_space: l.view_space,
                intensity: l.intensity(),
                attenuation: l.attenuation,
                view_direction: column(&view_to_light, 2),
                view_position: to_view.row(3),
                cos_inner,
                cos_outer,
            });
        }
        Frame {
            r,
            world_to_view,
            scale_x: s / cam.aspect.max(1e-6),
            scale_y: s,
            depth_a,
            depth_b,
            lights,
            width: t.width() as f32,
            height: t.height() as f32,
            scratch: Scratch::default(),
        }
    }

    /// `SurfacePerModel`: lights into model space (model lights) or as they are (view lights).
    fn activate(
        &self,
        model_to_view: &Mat34,
        view_to_model: &Mat34,
        eye_norm: Vec3,
        model: &mut Vec<ActiveLight>,
        view: &mut Vec<ActiveLight>,
    ) {
        model.clear();
        view.clear();
        for l in &self.lights {
            let attenuated = l.attenuation[1] != 0.0 || l.attenuation[2] != 0.0;
            let mut a = ActiveLight {
                kind: l.kind,
                attenuated,
                intensity: l.intensity,
                attenuation: l.attenuation,
                direction: l.view_direction,
                half: Vec3::ZERO,
                position: l.view_position,
                cos_inner: l.cos_inner,
                cos_outer: l.cos_outer,
            };
            if l.view_space {
                // SurfacePerScene copies the unscaled view direction over the scaled one.
                if l.kind == LightKind::Direct {
                    let mut h = l.view_direction;
                    h.z += 1.0;
                    a.half = h.normalized();
                }
                view.push(a);
                continue;
            }
            match l.kind {
                LightKind::Direct => {
                    let d = t_apply_v(model_to_view, l.view_direction).normalized();
                    a.half = (d + eye_norm).normalized();
                    a.direction = d * l.intensity;
                }
                LightKind::Spot { .. } => {
                    a.direction = t_apply_v(model_to_view, l.view_direction).normalized();
                    a.position = view_to_model.transform_point(l.view_position);
                }
                LightKind::Point => {
                    a.position = view_to_model.transform_point(l.view_position);
                }
            }
            model.push(a);
        }
    }

    fn draw_object(&mut self, obj: &Object<'_>, t: &mut Target, stats: &mut RenderStats) -> bool {
        let mut scratch = std::mem::take(&mut self.scratch);
        let drawn = self.draw_object_with(obj, t, stats, &mut scratch);
        self.scratch = scratch;
        drawn
    }

    fn draw_object_with(
        &self,
        obj: &Object<'_>,
        t: &mut Target,
        stats: &mut RenderStats,
        scratch: &mut Scratch,
    ) -> bool {
        if !mat_finite(&obj.to_world) {
            return false;
        }
        let model_to_view = obj.to_world.then(&self.world_to_view);
        let Some(view_to_model) = model_to_view.inverse() else {
            return false;
        };
        if !mat_finite(&view_to_model) {
            return false;
        }
        let mat = obj.material;
        let mesh = obj.mesh;
        let eye_m = view_to_model.row(3);
        let eye_norm = eye_m.normalized();
        let Scratch {
            model_lights,
            view_lights,
            verts,
        } = scratch;
        self.activate(
            &model_to_view,
            &view_to_model,
            eye_norm,
            model_lights,
            view_lights,
        );
        let (model_lights, view_lights) = (&*model_lights, &*view_lights);

        let textured = mat.texture.as_deref();
        // fw.index_base / fw.index_range (SurfacePerMaterial): +½ so truncation rounds.
        let (base, range) = match textured {
            Some(_) => (0.5, self.r.shade.rows().saturating_sub(1) as f32),
            None => (mat.index_base as f32 + 0.5, mat.index_range as f32),
        };
        let light_fn = |p: Vec3, n: Vec3| -> f32 {
            if !mat.lit {
                return match textured {
                    Some(_) => base + range,
                    None => mat.index_base as f32,
                };
            }
            let mut l = mat.ka;
            for a in model_lights {
                l += light_index(a, mat, p, n, eye_norm);
            }
            if !view_lights.is_empty() {
                let vp = model_to_view.transform_point(p);
                let vn = t_apply_v(&view_to_model, n).normalized();
                for a in view_lights {
                    l += light_index(a, mat, vp, vn, Vec3::new(0.0, 0.0, 1.0));
                }
            }
            if l >= 1.0 {
                base + range - SCALAR_EPSILON
            } else if l <= 0.0 {
                base
            } else {
                range * l + base
            }
        };

        // Vertex stage: clip coordinates, texel coordinates, Gouraud intensity.
        let (tw, th) = textured.map_or((1.0, 1.0), |t| (t.width as f32, t.height as f32));
        let mt = &mat.map_transform.m;
        verts.clear();
        verts.extend(mesh.vertices.iter().map(|v| {
            let pv = model_to_view.transform_point(v.position);
            let [u0, v0] = v.uv;
            let u = (u0 * mt[0][0] + v0 * mt[1][0] + mt[2][0]) * tw;
            let vv = (u0 * mt[0][1] + v0 * mt[1][1] + mt[2][1]) * th;
            let i = if mat.smooth {
                light_fn(v.position, v.normal)
            } else {
                0.0
            };
            ClipVert {
                p: [
                    pv.x * self.scale_x,
                    pv.y * self.scale_y,
                    -(self.depth_a * pv.z + self.depth_b),
                    -pv.z,
                ],
                a: [u, vv, i],
            }
        }));
        let verts = &*verts;

        let indexed = t.mode() == ColorMode::Indexed;
        for f in &mesh.faces {
            stats.faces += 1;
            if self.r.options.cull && !mat.two_sided && f.normal.dot(eye_m) < f.d {
                stats.faces_culled += 1;
                continue;
            }
            // `Mesh` fields are public: skip faces with out-of-range indices.
            let (Some(&a), Some(&b), Some(&c)) = (
                verts.get(f.vertices[0] as usize),
                verts.get(f.vertices[1] as usize),
                verts.get(f.vertices[2] as usize),
            ) else {
                stats.faces_invalid += 1;
                continue;
            };
            let flat = (!mat.smooth).then(|| {
                let i = light_fn(mesh.vertices[f.vertices[0] as usize].position, f.normal);
                // LightingFaceIndex returns BrScalarToInt(comp[C_I]).
                if indexed { i.floor() } else { i }
            });
            let shading = Shading {
                texture: textured,
                lit: mat.lit,
                index_base: mat.index_base,
                index_range: mat.index_range,
                flat,
            };
            let mut poly = [ClipVert::default(); 16];
            let n = clip_triangle([a, b, c], &mut poly);
            if n < 3 {
                stats.faces_clipped_away += 1;
                continue;
            }
            let mut sv = [ScreenVert::default(); 16];
            for (s, v) in sv.iter_mut().zip(&poly[..n]) {
                *s = self.project(v);
            }
            for k in 1..n - 1 {
                stats.triangles_rasterised += 1;
                stats.pixels_written += self.raster([sv[0], sv[k], sv[k + 1]], &shading, t);
            }
        }
        true
    }

    fn project(&self, v: &ClipVert) -> ScreenVert {
        let iw = 1.0 / v.p[3];
        ScreenVert {
            x: (v.p[0] * iw * 0.5 + 0.5) * self.width,
            y: (0.5 - v.p[1] * iw * 0.5) * self.height,
            z: v.p[2] * iw,
            inv_w: iw,
            a: v.a,
        }
    }

    /// Scan-converts one triangle; returns the number of pixels written.
    fn raster(&self, v: [ScreenVert; 3], sh: &Shading<'_>, t: &mut Target) -> usize {
        let fix = |f: f32| (f * SUB).round() as i64;
        let mut p = v.map(|s| (fix(s.x), fix(s.y)));
        let mut v = v;
        let edge = |a: (i64, i64), b: (i64, i64), c: (i64, i64)| {
            (b.0 - a.0) * (c.1 - a.1) - (b.1 - a.1) * (c.0 - a.0)
        };
        let mut area = edge(p[0], p[1], p[2]);
        if area == 0 {
            return 0;
        }
        if area < 0 {
            p.swap(1, 2);
            v.swap(1, 2);
            area = -area;
        }
        let (w, h) = (t.width() as i64, t.height() as i64);
        let sub = SUB as i64;
        let half = sub / 2;
        let minx = p.iter().map(|q| q.0).min().unwrap_or(0);
        let maxx = p.iter().map(|q| q.0).max().unwrap_or(0);
        let miny = p.iter().map(|q| q.1).min().unwrap_or(0);
        let maxy = p.iter().map(|q| q.1).max().unwrap_or(0);
        // Pixels whose centre (x·256 + 128) lies inside the box.
        let x0 = (minx - half).div_euclid(sub).max(0);
        let x1 = (maxx - half).div_euclid(sub).min(w - 1);
        let y0 = (miny - half).div_euclid(sub).max(0);
        let y1 = (maxy - half).div_euclid(sub).min(h - 1);
        if x0 > x1 || y0 > y1 {
            return 0;
        }
        // Edge k is opposite vertex k: e0 = E(v1, v2), e1 = E(v2, v0), e2 = E(v0, v1).
        let pairs = [(1usize, 2usize), (2, 0), (0, 1)];
        let mut e_row = [0i64; 3];
        let mut step_x = [0i64; 3];
        let mut step_y = [0i64; 3];
        let mut bias = [0i64; 3];
        let (cx0, cy0) = (x0 * sub + half, y0 * sub + half);
        for (k, &(ia, ib)) in pairs.iter().enumerate() {
            let (a, b) = (p[ia], p[ib]);
            let (dx, dy) = (b.0 - a.0, b.1 - a.1);
            e_row[k] = dx * (cy0 - a.1) - dy * (cx0 - a.0);
            step_x[k] = -dy * sub;
            step_y[k] = dx * sub;
            // Top-left fill rule: pixels exactly on a top or left edge belong to the triangle.
            let top_left = (dy == 0 && dx > 0) || dy < 0;
            bias[k] = if top_left { 0 } else { -1 };
        }
        let inv_area = 1.0 / area as f64;
        let opts = &self.r.options;
        let persp = opts.perspective_textures && sh.texture.is_some();
        let indexed = t.mode() == ColorMode::Indexed;
        let width = t.width() as usize;
        let mut written = 0;
        for y in y0..=y1 {
            // The row's run inside all three edges (`e + bias >= 0`, each edge linear in
            // x): only those pixels are visited, with the same edge values as stepping
            // from x0.
            let (mut lo, mut hi) = (0i64, x1 - x0);
            for k in 0..3 {
                let (a, st) = (e_row[k] + bias[k], step_x[k]);
                if st > 0 {
                    // a + st·j >= 0  ⇔  j >= ceil(-a / st)
                    lo = lo.max(-(a.div_euclid(st)));
                } else if st < 0 {
                    // a + st·j >= 0  ⇔  j <= floor(a / -st)
                    hi = hi.min(a.div_euclid(-st));
                } else if a < 0 {
                    hi = -1;
                }
            }
            if lo > hi {
                for k in 0..3 {
                    e_row[k] += step_y[k];
                }
                continue;
            }
            let mut e = [0i64; 3];
            for k in 0..3 {
                e[k] = e_row[k] + step_x[k] * lo;
            }
            for x in x0 + lo..=x0 + hi {
                if e[0] + bias[0] >= 0 && e[1] + bias[1] >= 0 && e[2] + bias[2] >= 0 {
                    let b0 = (e[0] as f64 * inv_area) as f32;
                    let b1 = (e[1] as f64 * inv_area) as f32;
                    let b2 = 1.0 - b0 - b1;
                    let mut z = b0 * v[0].z + b1 * v[1].z + b2 * v[2].z;
                    if opts.quantize_depth {
                        z = (z * 32768.0).floor() / 32768.0;
                    }
                    let idx = y as usize * width + x as usize;
                    if z <= t.depth[idx] {
                        let i = sh
                            .flat
                            .unwrap_or(b0 * v[0].a[2] + b1 * v[1].a[2] + b2 * v[2].a[2]);
                        let (u, vv) = if persp {
                            let iw = b0 * v[0].inv_w + b1 * v[1].inv_w + b2 * v[2].inv_w;
                            let q = |k: usize| {
                                b0 * v[0].a[k] * v[0].inv_w
                                    + b1 * v[1].a[k] * v[1].inv_w
                                    + b2 * v[2].a[k] * v[2].inv_w
                            };
                            (q(0) / iw, q(1) / iw)
                        } else {
                            (
                                b0 * v[0].a[0] + b1 * v[1].a[0] + b2 * v[2].a[0],
                                b0 * v[0].a[1] + b1 * v[1].a[1] + b2 * v[2].a[1],
                            )
                        };
                        if self.shade_pixel(sh, i, u, vv, indexed, idx, t) {
                            t.depth[idx] = z;
                            written += 1;
                        }
                    }
                }
                for k in 0..3 {
                    e[k] += step_x[k];
                }
            }
            for k in 0..3 {
                e_row[k] += step_y[k];
            }
        }
        written
    }

    /// Computes and stores the colour; false for a transparent texel (nothing written).
    #[allow(clippy::too_many_arguments)]
    #[inline]
    fn shade_pixel(
        &self,
        sh: &Shading<'_>,
        i: f32,
        u: f32,
        v: f32,
        indexed: bool,
        idx: usize,
        t: &mut Target,
    ) -> bool {
        let r = self.r;
        let table = if r.options.lit_textures {
            &r.lit_shade
        } else {
            &r.shade
        };
        if indexed {
            let c = match sh.texture {
                Some(tex) => {
                    let texel = tex.texel(
                        wrap_coord(u, tex.width).floor() as i32,
                        wrap_coord(v, tex.height).floor() as i32,
                    );
                    if texel == 0 && tex.has_zeros {
                        return false;
                    }
                    if sh.lit {
                        table.lookup(i.max(0.0) as usize, texel)
                    } else {
                        texel
                    }
                }
                None => i.clamp(0.0, 255.0) as u8,
            };
            t.index[idx] = c;
            t.alpha[idx] = 255;
            return true;
        }
        let rgb = match sh.texture {
            Some(tex) => {
                let shade = |texel: u8| -> [f32; 3] {
                    if !sh.lit {
                        return r.pal_f[texel as usize];
                    }
                    let f = (i - 0.5).clamp(0.0, (table.rows() - 1) as f32);
                    let r0 = f.floor() as usize;
                    let r1 = (r0 + 1).min(table.rows() - 1);
                    lerp3(
                        r.pal_f[table.lookup(r0, texel) as usize],
                        r.pal_f[table.lookup(r1, texel) as usize],
                        f - r0 as f32,
                    )
                };
                if r.options.bilinear {
                    let (fu, fv) = (
                        wrap_coord(u - 0.5, tex.width),
                        wrap_coord(v - 0.5, tex.height),
                    );
                    let (iu, iv) = (fu.floor(), fv.floor());
                    let (tu, tv) = (fu - iu, fv - iv);
                    let (iu, iv) = (iu as i32, iv as i32);
                    let mut acc = [0.0f32; 3];
                    let mut wsum = 0.0;
                    for (du, dv, wt) in [
                        (0, 0, (1.0 - tu) * (1.0 - tv)),
                        (1, 0, tu * (1.0 - tv)),
                        (0, 1, (1.0 - tu) * tv),
                        (1, 1, tu * tv),
                    ] {
                        let texel = tex.texel(iu + du, iv + dv);
                        if texel == 0 && tex.has_zeros {
                            continue;
                        }
                        let c = shade(texel);
                        for k in 0..3 {
                            acc[k] += c[k] * wt;
                        }
                        wsum += wt;
                    }
                    if wsum < 0.5 {
                        return false;
                    }
                    acc.map(|c| c / wsum)
                } else {
                    let texel = tex.texel(
                        wrap_coord(u, tex.width).floor() as i32,
                        wrap_coord(v, tex.height).floor() as i32,
                    );
                    if texel == 0 && tex.has_zeros {
                        return false;
                    }
                    shade(texel)
                }
            }
            None => {
                let lo = sh.index_base as f32;
                let hi = (sh.index_base as f32 + sh.index_range as f32).min(255.0);
                if !sh.lit {
                    r.pal_f[sh.index_base as usize]
                } else {
                    let f = (i - 0.5).clamp(lo, hi.max(lo));
                    let c0 = f.floor();
                    let c1 = (c0 + 1.0).min(hi.max(lo));
                    lerp3(r.pal_f[c0 as usize], r.pal_f[c1 as usize], f - c0)
                }
            }
        };
        t.rgba[idx] = [
            (rgb[0] + 0.5) as u8,
            (rgb[1] + 0.5) as u8,
            (rgb[2] + 0.5) as u8,
            255,
        ];
        true
    }
}

/// Texture coordinates far outside the texture are wrapped by the texture size while still
/// in floating point, so converting them to `i32` (and stepping to the next texel) cannot
/// saturate or overflow; non-finite ones become 0. Ordinary coordinates (|c| < 2²³, where
/// `f32` still has whole texels) are returned unchanged, so results there are bit-exact.
#[inline]
fn wrap_coord(c: f32, size: u32) -> f32 {
    const EXACT: f32 = 8_388_608.0; // 2^23
    if c.abs() < EXACT {
        return c;
    }
    if !c.is_finite() || size == 0 {
        return 0.0;
    }
    // Beyond 2^23 an f32 is a whole number, so the remainder is exact and in [0, size).
    let r = c.rem_euclid(size as f32);
    if r >= size as f32 { 0.0 } else { r }
}

#[inline]
fn lerp3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

/// Phong approximation from Graphics Gems IV p. 385, as BRender uses it.
#[inline]
fn spec_term(c: f32, k: f32, power: f32) -> f32 {
    let den = power - power * c + c;
    if den.abs() < 1e-9 { 0.0 } else { c * k / den }
}

/// One light's contribution (`LightingIndex_Dirn`, `_Point`, `_PointAttn`, `_Spot`,
/// `_SpotAttn` in `fw/light8.c`). `eye` is `fw.eye_l`.
fn light_index(a: &ActiveLight, m: &Material, p: Vec3, n: Vec3, eye: Vec3) -> f32 {
    match a.kind {
        LightKind::Direct => {
            let c = n.dot(a.direction);
            if c <= 0.0 {
                return 0.0;
            }
            let mut d = c * m.kd;
            if m.ks != 0.0 {
                let c = n.dot(a.half);
                if c > SPECULAR_CUTOFF {
                    d += spec_term(c, m.ks * a.intensity, m.power);
                }
            }
            d
        }
        LightKind::Point | LightKind::Spot { .. } => {
            let dirn = a.position - p;
            let dist = dirn.length();
            if dist == 0.0 {
                return 0.0;
            }
            let dn = dirn * (1.0 / dist);
            let mut scale = if a.attenuated {
                let d2 = if dist >= 180.0 { 32767.0 } else { dist * dist };
                let i = a.attenuation[0] + dist * a.attenuation[1] + d2 * a.attenuation[2];
                if i == 0.0 { 0.0 } else { 1.0 / i }
            } else {
                a.intensity
            };
            if matches!(a.kind, LightKind::Spot { .. }) {
                let c = dn.dot(a.direction);
                if c < a.cos_outer {
                    return 0.0;
                }
                if c < a.cos_inner {
                    let span = a.cos_outer - a.cos_inner;
                    scale = if span == 0.0 {
                        0.0
                    } else {
                        scale * (a.cos_outer - c) / span
                    };
                }
            }
            let c = n.dot(dn);
            if c <= 0.0 {
                return 0.0;
            }
            let mut d = c * m.kd;
            if m.ks != 0.0 {
                let r = n * (2.0 * dn.dot(n)) - dn;
                let c = eye.dot(r);
                if c > SPECULAR_CUTOFF {
                    d += spec_term(c, m.ks, m.power);
                }
            }
            d * scale
        }
    }
}

/// Clips a triangle to the view volume (z' >= 0 as BRender's hither, yon, guard band) in
/// homogeneous space;
/// returns the polygon's vertex count (0 if outside).
fn clip_triangle(tri: [ClipVert; 3], out: &mut [ClipVert; 16]) -> usize {
    type Plane = fn(&[f32; 4]) -> f32;
    const PLANES: [Plane; 6] = [
        // Hither: BRender's outcode is `screen z > 0` (`OUTCODE_POINT`, `fw/fw.h`), with
        // its screen z the negation of ours, and `ZbClipFaceToZero` clips to z' = 0, i.e.
        // d = 2·yon·hither/(yon+hither) (≈ 2 units for 3DMM's 1/5000), not d = hither.
        |p| p[2],
        |p| p[3] - p[2], // yon: z' <= 1
        |p| GUARD * p[3] + p[0],
        |p| GUARD * p[3] - p[0],
        |p| GUARD * p[3] + p[1],
        |p| GUARD * p[3] - p[1],
    ];
    let finite = tri
        .iter()
        .all(|v| v.p.iter().chain(&v.a).all(|c| c.is_finite()));
    if !finite {
        return 0;
    }
    let mut mask_all = 0u8;
    let mut mask_any = 0u8;
    for (i, v) in tri.iter().enumerate() {
        let mut m = 0u8;
        for (k, pl) in PLANES.iter().enumerate() {
            if pl(&v.p) < 0.0 {
                m |= 1 << k;
            }
        }
        mask_any |= m;
        mask_all = if i == 0 { m } else { mask_all & m };
    }
    if mask_all != 0 {
        return 0;
    }
    out[..3].copy_from_slice(&tri);
    if mask_any == 0 {
        return 3;
    }
    let mut n = 3;
    let mut tmp = [ClipVert::default(); 16];
    for (k, pl) in PLANES.iter().enumerate() {
        if mask_any & (1 << k) == 0 {
            continue;
        }
        let mut m = 0;
        for i in 0..n {
            let a = out[i];
            let b = out[(i + 1) % n];
            let (da, db) = (pl(&a.p), pl(&b.p));
            if da >= 0.0 && m < 16 {
                tmp[m] = a;
                m += 1;
            }
            if (da >= 0.0) != (db >= 0.0) && m < 16 {
                let t = da / (da - db);
                let mut v = ClipVert::default();
                for c in 0..4 {
                    v.p[c] = a.p[c] + (b.p[c] - a.p[c]) * t;
                }
                for c in 0..3 {
                    v.a[c] = a.a[c] + (b.a[c] - a.a[c]) * t;
                }
                tmp[m] = v;
                m += 1;
            }
        }
        n = m;
        out[..n].copy_from_slice(&tmp[..n]);
        if n < 3 {
            return 0;
        }
    }
    // Guard against w <= 0 after numerical slop.
    if out[..n].iter().any(|v| v.p[3] <= 0.0) {
        return 0;
    }
    n
}
