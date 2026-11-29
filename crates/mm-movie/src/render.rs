//! Drawing [`FrameState`]s (feature `render`).
//!
//! The 3-D part is exact to `mm-render`'s reproduction of BRender (see
//! `docs/rendering.md`): the background's pre-rendered view and depth for the frame's
//! camera, its lights and palette, and every posed body part. Text boxes are an
//! **approximation**: 3DMM draws them with GDI in Windows fonts (usually Comic Sans MS);
//! here they are laid out exactly as 3DMM lays them out ([`crate::layout`], with the
//! Windows fonts' metrics), and each character is drawn in its place with the bundled
//! Inter font (SIL OFL 1.1, `assets/Inter-LICENSE.txt`).

use std::collections::HashMap;
use std::sync::Arc;

use ab_glyph::{Font, FontRef, PxScale, ScaleFont};
use mm_chunky::{ChunkId, ChunkyFile};
use mm_content::Tag;
use mm_core::{Error, Result};
use mm_image::{Palette, RgbaImage};
use mm_render::{
    Backdrop, Camera, Clear, ColorMode, Light, Material, Mesh, Object, RenderOptions, Renderer,
    SceneDesc, Target, Texture,
};

use crate::file::Transition;
use crate::layout::LayoutCache;
use crate::load::Movie;
use crate::play::{FrameState, PartMaterial, text_area};
use crate::text::{Acr, RichText, style};

/// The stage size 3DMM renders at.
pub const STAGE: (u32, u32) = (544, 306);

static INTER: &[u8] = include_bytes!("../assets/Inter-Regular.ttf");

/// Faithful (8-bit, as 3DMM) or smooth (truecolor, filtered textures).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mode {
    #[default]
    Faithful,
    Smooth,
}

/// Output settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RenderSettings {
    /// Output is `544*scale x 306*scale`.
    pub scale: u32,
    pub mode: Mode,
    /// Supersampling factor for the 3-D part (rendered larger and box filtered).
    pub supersample: u32,
    /// Draw text boxes.
    pub text: bool,
}

impl RenderSettings {
    /// Largest output scale.
    pub const MAX_SCALE: u32 = 16;
    /// Largest supersampling factor.
    pub const MAX_SUPERSAMPLE: u32 = 8;

    /// The size of the 3-D render target: the output size times the supersampling.
    pub fn target_size(&self) -> (u64, u64) {
        let k = u64::from(self.scale) * u64::from(self.supersample);
        (u64::from(STAGE.0) * k, u64::from(STAGE.1) * k)
    }

    /// Checks the scale and supersampling are in range and the render target fits in
    /// [`mm_render::MAX_PIXELS`].
    pub fn validate(&self) -> Result<()> {
        if !(1..=Self::MAX_SCALE).contains(&self.scale) {
            return Err(Error::invalid(format!(
                "scale {} is not in 1..={}",
                self.scale,
                Self::MAX_SCALE
            )));
        }
        if !(1..=Self::MAX_SUPERSAMPLE).contains(&self.supersample) {
            return Err(Error::invalid(format!(
                "supersample {} is not in 1..={}",
                self.supersample,
                Self::MAX_SUPERSAMPLE
            )));
        }
        let (w, h) = self.target_size();
        if w * h > mm_render::MAX_PIXELS as u64 {
            return Err(Error::invalid(format!(
                "scale {} x supersample {} needs a {w}x{h} render target, more than {} pixels; \
                 lower one of them",
                self.scale,
                self.supersample,
                mm_render::MAX_PIXELS
            )));
        }
        Ok(())
    }
}

impl Default for RenderSettings {
    fn default() -> Self {
        RenderSettings {
            scale: 1,
            mode: Mode::Faithful,
            supersample: 1,
            text: true,
        }
    }
}

struct View {
    backdrop: Backdrop,
    camera: Camera,
    lights: Vec<Light>,
    renderer: Renderer,
}

/// Stable small ids for the files the caches key on (chunk ids are per file). Each file
/// is kept alive by the registry, so its id cannot be handed to another file the way a
/// bare pointer address could be after the file is freed.
#[derive(Default)]
struct FileIds {
    /// By address; valid because `files` keeps every file alive.
    by_ptr: HashMap<usize, usize>,
    files: Vec<Arc<ChunkyFile>>,
}

impl FileIds {
    fn id(&mut self, f: &Arc<ChunkyFile>) -> usize {
        let addr = Arc::as_ptr(f) as usize;
        if let Some(&i) = self.by_ptr.get(&addr) {
            return i;
        }
        let i = self.files.len();
        self.files.push(f.clone());
        self.by_ptr.insert(addr, i);
        i
    }
}

/// Draws frames of one movie, caching backgrounds, meshes and materials.
pub struct FrameRenderer {
    movie: Arc<Movie>,
    settings: RenderSettings,
    views: HashMap<(Tag, i32), Option<View>>,
    files: FileIds,
    meshes: HashMap<(usize, ChunkId), Mesh>,
    materials: HashMap<MatKey, Material>,
    default_material: Material,
    font: Option<FontRef<'static>>,
    layouts: LayoutCache,
    /// Problems met (missing views, textures).
    pub errors: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum MatKey {
    Mtrl(usize, u32),
    Solid(u8, u8),
}

impl std::fmt::Debug for FrameRenderer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FrameRenderer")
            .field("settings", &self.settings)
            .finish()
    }
}

impl FrameRenderer {
    /// A renderer for `movie`. Fails if the settings do not
    /// [validate](RenderSettings::validate) (e.g. a render target that would be too large).
    pub fn new(movie: Arc<Movie>, settings: RenderSettings) -> Result<FrameRenderer> {
        settings.validate()?;
        Ok(FrameRenderer {
            movie,
            settings,
            views: HashMap::new(),
            files: FileIds::default(),
            meshes: HashMap::new(),
            materials: HashMap::new(),
            default_material: Material::brender_default(),
            font: FontRef::try_from_slice(INTER).ok(),
            layouts: LayoutCache::default(),
            errors: Vec::new(),
        })
    }

    /// The settings.
    pub fn settings(&self) -> RenderSettings {
        self.settings
    }

    /// Change mode/scale (clears per-mode caches). Invalid settings are refused and the
    /// old ones kept.
    pub fn set_settings(&mut self, s: RenderSettings) -> Result<()> {
        s.validate()?;
        if s.mode != self.settings.mode {
            self.views.clear();
        }
        self.settings = s;
        Ok(())
    }

    /// Output size.
    pub fn size(&self) -> (u32, u32) {
        (STAGE.0 * self.settings.scale, STAGE.1 * self.settings.scale)
    }

    fn options(&self) -> RenderOptions {
        match self.settings.mode {
            Mode::Faithful => RenderOptions::faithful(),
            Mode::Smooth => RenderOptions::smooth(),
        }
    }

    fn view(&mut self, tag: Tag, camera: i32) -> Option<&View> {
        let opts = self.options();
        let movie = self.movie.clone();
        let errors = &mut self.errors;
        self.views
            .entry((tag, camera))
            .or_insert_with(|| {
                let b = movie
                    .scenes
                    .iter()
                    .filter_map(|s| s.background.as_ref())
                    .find(|b| b.tag == tag)?;
                let idx = usize::try_from(camera).ok()?;
                let cam = b.background.cameras.get(idx).or_else(|| {
                    errors.push(format!("background has no camera {camera}"));
                    None
                })?;
                let v = match b.background.view(&b.file, idx) {
                    Ok(v) => v,
                    Err(e) => {
                        errors.push(format!("camera {camera}: {e}"));
                        return None;
                    }
                };
                Some(View {
                    backdrop: Backdrop::from_view(&v),
                    camera: Camera::from_record(&cam.record),
                    lights: Light::from_background(&b.background),
                    renderer: Renderer::new(b.background.screen_palette(&Palette::studio()), opts),
                })
            })
            .as_ref()
    }

    /// The palette of a frame (background palette over the studio palette).
    pub fn palette(&mut self, f: &FrameState) -> Palette {
        match f.background {
            Some(t) => self
                .view(t, f.camera)
                .map(|v| v.renderer.palette().clone())
                .unwrap_or_else(Palette::studio),
            None => Palette::studio(),
        }
    }

    fn material(
        &mut self,
        f: &crate::play::FramePart,
        body: &crate::load::Body,
        shade_rows: usize,
    ) -> Option<MatKey> {
        let (file, m) = match &f.material {
            PartMaterial::None => return None,
            PartMaterial::Solid { base, range } => {
                let k = MatKey::Solid(*base, *range);
                self.materials
                    .entry(k.clone())
                    .or_insert_with(|| Material::solid(*base, *range));
                return Some(k);
            }
            PartMaterial::Custom { cmid, index } => {
                let m = body
                    .template
                    .custom_materials
                    .get(cmid)?
                    .parts
                    .get(*index)?
                    .material
                    .as_ref()?;
                (body.file.clone(), m.clone())
            }
            PartMaterial::Generic(g) => (g.file.clone(), g.material.clone()),
        };
        let k = MatKey::Mtrl(self.files.id(&file), m.cno.0);
        if !self.materials.contains_key(&k) {
            let tex = match m.load_texture(&file) {
                Ok(Some(t)) => match Texture::from_tmap(&t) {
                    Ok(t) => Some(Arc::new(t)),
                    Err(e) => {
                        self.errors.push(format!("texture of MTRL {}: {e}", m.cno));
                        None
                    }
                },
                Ok(None) => None,
                Err(e) => {
                    self.errors.push(format!("texture of MTRL {}: {e}", m.cno));
                    None
                }
            };
            self.materials
                .insert(k.clone(), Material::from_mtrl(&m, tex, shade_rows));
        }
        Some(k)
    }

    /// Draw `f` (the complete picture, after any transition).
    pub fn render(&mut self, f: &FrameState) -> RgbaImage {
        let (w, h) = self.size();
        let ss = self.settings.supersample;
        let mode = self.options().mode;
        let mut img = RgbaImage {
            width: w,
            height: h,
            rgba: vec![0; (w * h * 4) as usize],
        };
        for p in img.rgba.as_chunks_mut::<4>().0 {
            p[3] = 255;
        }
        let shade_rows = match f.background {
            Some(t) => self
                .view(t, f.camera)
                .map(|v| v.renderer.shade_table().rows())
                .unwrap_or(16),
            None => 16,
        };
        // Prepare meshes and materials.
        let mut items: Vec<(usize, ChunkId, mm_math::Mat34, Option<MatKey>)> = Vec::new();
        // BRender's world draws the most recently shown actor first (`BrActorAdd` links
        // at the head); parts come in the body's drawing order already. With `z <=
        // zbuffer`, the order decides depth ties.
        let mut actors: Vec<&crate::play::ActorFrame> = f.actors.iter().collect();
        actors.sort_by_key(|a| std::cmp::Reverse(a.shown));
        for a in actors {
            let fk = self.files.id(&a.body.file);
            for p in &a.parts {
                if let std::collections::hash_map::Entry::Vacant(e) =
                    self.meshes.entry((fk, p.model))
                {
                    match a.body.model(p.model) {
                        Some(m) => {
                            e.insert(Mesh::from_model(m));
                        }
                        None => continue,
                    }
                }
                let mk = self.material(p, &a.body, shade_rows);
                items.push((fk, p.model, p.world, mk));
            }
        }
        if let Some(tag) = f.background {
            let camera = f.camera;
            // Build objects borrowing the caches.
            let meshes = &self.meshes;
            let materials = &self.materials;
            let default = &self.default_material;
            let objects: Vec<Object<'_>> = items
                .iter()
                .filter_map(|(fk, id, world, mk)| {
                    Some(Object {
                        mesh: meshes.get(&(*fk, *id))?,
                        to_world: *world,
                        material: mk
                            .as_ref()
                            .and_then(|k| materials.get(k))
                            .unwrap_or(default),
                    })
                })
                .collect();
            let views = &mut self.views;
            if let Some(Some(v)) = views.get(&(tag, camera)) {
                let Some(mut target) = Target::new(w * ss, h * ss, mode) else {
                    self.errors.push(format!(
                        "{}x{} pixels (scale {}, supersample {ss}) is too large to render",
                        w * ss,
                        h * ss,
                        self.settings.scale
                    ));
                    return img;
                };
                {
                    let scene = SceneDesc {
                        camera: v.camera,
                        background: Some(&v.backdrop),
                        clear: Clear::Index(0),
                        lights: &v.lights,
                        objects: &objects,
                    };
                    match v.renderer.render(&scene, &mut target) {
                        Ok(_) => img = target.resolve(ss, v.renderer.palette()),
                        Err(e) => self.errors.push(format!("render: {e}")),
                    }
                }
            }
        }
        if self.settings.text && !f.text_boxes.is_empty() {
            let pal = self.palette(f);
            let movie = self.movie.clone();
            if let Some(sf) = movie.data.scenes.get(f.scene) {
                for tb in &f.text_boxes {
                    if let Some(t) = sf.text_boxes.get(tb.index) {
                        self.draw_text_box(&mut img, &t.text, tb.rect, tb.scroll, &pal);
                    }
                }
            }
        }
        img
    }

    /// Draw a text box's text (approximation, see the module docs).
    pub fn draw_text_box(
        &self,
        img: &mut RgbaImage,
        text: &RichText,
        rect: [i32; 4],
        scroll: i32,
        pal: &Palette,
    ) {
        let Some(font) = &self.font else { return };
        let s = self.settings.scale as i32;
        let colors: Vec<[u8; 3]> = pal.colors.to_vec();
        // Stay in a sane range whatever the file says.
        let [bl, bt, br, bb] = rect.map(|v| v.clamp(-4096, 4096));
        let rect = [bl, bt, br, bb];
        // Document background.
        if let Some(c) = text.background.rgb(&colors) {
            fill(img, [bl * s, bt * s, br * s, bb * s], c);
        }
        let area = text_area(rect);
        let [l, t, r, b] = area;
        let clip = [(bl + 5) * s, (bt + 5) * s, (br - 5) * s, (bb - 5) * s];
        let lines = self.layouts.get(text, r - l);
        // Glyphs come in text order, so the run of the previous glyph (or the next one) is
        // almost always the right one: start the search there.
        let mut run_ix = 0usize;
        let mut run_at = |cp: usize| {
            let runs = &text.runs;
            let hit = |x: &crate::text::TextRun| cp >= x.start && cp < x.end;
            if let Some(x) = runs.get(run_ix).filter(|x| hit(x)) {
                return Some(x);
            }
            if let Some(x) = runs.get(run_ix + 1).filter(|x| hit(x)) {
                run_ix += 1;
                return Some(x);
            }
            let i = runs.iter().position(hit)?;
            run_ix = i;
            Some(&runs[i])
        };
        let sf = s as f32;
        for line in lines.iter() {
            let y_top = t.saturating_add(line.top).saturating_sub(scroll);
            if y_top > b || y_top.saturating_add(line.height) < t - 5 {
                continue;
            }
            let baseline = y_top.saturating_add(line.ascent) as f32;
            for g in &line.glyphs {
                let Some(run) = run_at(g.cp) else { continue };
                let p = &run.props;
                let x = l.saturating_add(g.x) as f32;
                let a = g.advance as f32;
                if let Some(bg) = p.back.rgb(&colors) {
                    fill_clipped(
                        img,
                        [
                            (x * sf) as i32,
                            y_top * s,
                            ((x + a) * sf) as i32,
                            y_top.saturating_add(line.height) * s,
                        ],
                        bg,
                        clip,
                    );
                }
                if g.ch.is_whitespace() || g.ch.is_control() {
                    continue;
                }
                // Black text is drawn yellow (TBXG::_FetchChp).
                let fore = p.shown_fore();
                let Some(fg) = fore.rgb(&colors).or(match fore {
                    Acr::Clear => None,
                    _ => Some([255, 255, 0]),
                }) else {
                    continue;
                };
                if p.size <= 0 || p.size * s > 2048 {
                    continue;
                }
                // Inter in the Windows font's cell: centred, narrowed if too wide.
                let em = p.size as f32 * sf;
                let mut px = em_scale(font, em);
                let gid = font.glyph_id(g.ch);
                let inter_adv = font.as_scaled(px).h_advance(gid);
                let cell = a * sf;
                if inter_adv > cell && inter_adv > 0.0 {
                    px.x *= (cell / inter_adv).max(0.6);
                }
                let w = font.as_scaled(px).h_advance(gid);
                let gx = x * sf + (cell - w) / 2.0;
                let glyph = gid.with_scale_and_position(
                    px,
                    ab_glyph::point(gx, (baseline - p.offset as f32) * sf),
                );
                let bold = p.style & style::BOLD != 0;
                let italic = p.style & style::ITALIC != 0;
                if let Some(o) = font.outline_glyph(glyph) {
                    let bb = o.px_bounds();
                    o.draw(|gx, gy, cov| {
                        let yy = bb.min.y as i32 + gy as i32;
                        let shear = if italic {
                            ((baseline * sf - yy as f32) * 0.2) as i32
                        } else {
                            0
                        };
                        let xx = bb.min.x as i32 + gx as i32 + shear;
                        blend_clipped(img, xx, yy, fg, cov, clip);
                        if bold {
                            blend_clipped(img, xx + (em / 16.0).max(1.0) as i32, yy, fg, cov, clip);
                        }
                    });
                }
                if p.style & style::UNDERLINE != 0 {
                    let uy = (baseline as i32 + 2) * s;
                    fill_clipped(
                        img,
                        [(x * sf) as i32, uy, ((x + a) * sf) as i32, uy + s.max(1)],
                        fg,
                        clip,
                    );
                }
            }
        }
    }
}

fn em_scale(font: &FontRef<'_>, em_px: f32) -> PxScale {
    let upem = font.units_per_em().unwrap_or(2048.0);
    PxScale::from(em_px * font.height_unscaled() / upem)
}

fn fill(img: &mut RgbaImage, r: [i32; 4], c: [u8; 3]) {
    fill_clipped(img, r, c, [0, 0, img.width as i32, img.height as i32]);
}

fn fill_clipped(img: &mut RgbaImage, r: [i32; 4], c: [u8; 3], clip: [i32; 4]) {
    let x0 = r[0].max(clip[0]).max(0);
    let y0 = r[1].max(clip[1]).max(0);
    let x1 = r[2].min(clip[2]).min(img.width as i32);
    let y1 = r[3].min(clip[3]).min(img.height as i32);
    for y in y0..y1 {
        for x in x0..x1 {
            let i = ((y as u32 * img.width + x as u32) * 4) as usize;
            img.rgba[i..i + 3].copy_from_slice(&c);
            img.rgba[i + 3] = 255;
        }
    }
}

fn blend_clipped(img: &mut RgbaImage, x: i32, y: i32, c: [u8; 3], cov: f32, clip: [i32; 4]) {
    if x < clip[0].max(0)
        || y < clip[1].max(0)
        || x >= clip[2].min(img.width as i32)
        || y >= clip[3].min(img.height as i32)
    {
        return;
    }
    let a = cov.clamp(0.0, 1.0);
    let i = ((y as u32 * img.width + x as u32) * 4) as usize;
    for k in 0..3 {
        let d = img.rgba[i + k] as f32;
        img.rgba[i + k] = (d + (c[k] as f32 - d) * a).round() as u8;
    }
}

/// An intermediate picture of a transition from `from` to `to` at `progress` (0..=1),
/// approximating 3DMM's GDI dissolves (`GNV::Dissolve`): pixels switch in a fixed
/// pseudo-random order; fades go through black or white (first half to the colour,
/// second half to the new picture). Both images must have the same size.
pub fn transition_frame(
    from: &RgbaImage,
    to: &RgbaImage,
    kind: Transition,
    progress: f32,
) -> RgbaImage {
    let p = progress.clamp(0.0, 1.0);
    let mut out = to.clone();
    if from.width != to.width || from.height != to.height {
        return out;
    }
    let fill = match kind {
        Transition::FadeToWhite => Some([255u8, 255, 255]),
        Transition::FadeToBlack => Some([0, 0, 0]),
        Transition::Black => {
            for px in out.rgba.as_chunks_mut::<4>().0 {
                px[..3].fill(0);
            }
            return out;
        }
        Transition::Dissolve => None,
        _ => return out,
    };
    let n = (from.width * from.height) as usize;
    for i in 0..n {
        let r = hash01(i as u32);
        let px = i * 4;
        let (src, val): (&[u8], Option<[u8; 3]>) = match fill {
            None => {
                if r < p {
                    (&to.rgba[px..px + 4], None)
                } else {
                    (&from.rgba[px..px + 4], None)
                }
            }
            Some(c) => {
                if p < 0.5 {
                    if r < p * 2.0 {
                        (&from.rgba[px..px + 4], Some(c))
                    } else {
                        (&from.rgba[px..px + 4], None)
                    }
                } else if r < (p - 0.5) * 2.0 {
                    (&to.rgba[px..px + 4], None)
                } else {
                    (&to.rgba[px..px + 4], Some(c))
                }
            }
        };
        match val {
            Some(c) => {
                out.rgba[px..px + 3].copy_from_slice(&c);
                out.rgba[px + 3] = 255;
            }
            None => out.rgba[px..px + 4].copy_from_slice(src),
        }
    }
    out
}

fn hash01(mut x: u32) -> f32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^= x >> 16;
    (x >> 8) as f32 / (1u32 << 24) as f32
}

/// Whether two images are identical (used to skip duplicate video frames).
pub fn same_image(a: &RgbaImage, b: &RgbaImage) -> bool {
    a.width == b.width && a.height == b.height && a.rgba == b.rgba
}

/// The stage color mode for a [`Mode`].
pub fn color_mode(m: Mode) -> ColorMode {
    match m {
        Mode::Faithful => ColorMode::Indexed,
        Mode::Smooth => ColorMode::TrueColor,
    }
}
