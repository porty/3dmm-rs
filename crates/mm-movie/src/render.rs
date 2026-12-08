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
use std::sync::{Arc, Mutex};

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

/// How the 544×306 stage (16:9) is fitted into an output of another shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub enum Fit {
    /// Scaled to fit inside, black bars on the sides left over (letterbox or pillarbox).
    #[default]
    Letterbox,
    /// Scaled to cover the whole output, the overflow cut off.
    Crop,
    /// Stretched to the output's shape.
    Stretch,
}

impl Fit {
    pub fn name(self) -> &'static str {
        match self {
            Fit::Letterbox => "letterbox",
            Fit::Crop => "crop",
            Fit::Stretch => "stretch",
        }
    }
}

pub use mm_image::scale::Filter as Upscale;

/// Output settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RenderSettings {
    /// Output is `544*scale x 306*scale` (when [`size`](Self::size) is `None`).
    pub scale: u32,
    pub mode: Mode,
    /// Supersampling factor for the 3-D part (rendered larger and box filtered).
    pub supersample: u32,
    /// Draw text boxes.
    pub text: bool,
    /// Any output size (overrides `scale`); the stage is placed in it by `fit`.
    pub size: Option<(u32, u32)>,
    pub fit: Fit,
    /// How the pre-rendered background is resampled to the stage's output size. Smooth
    /// mode only (faithful frames are palette indices and always nearest); depth is
    /// always nearest so occlusion is as at 544×306.
    pub upscale: Upscale,
}

/// Where the stage goes in the output picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Layout {
    /// The output picture.
    pub width: u32,
    pub height: u32,
    /// The stage's rectangle in it (may extend past it with [`Fit::Crop`]).
    pub x: i32,
    pub y: i32,
    pub stage_width: u32,
    pub stage_height: u32,
}

impl Layout {
    /// Stage pixels per 3DMM pixel, horizontally and vertically.
    pub fn stage_scale(&self) -> (f32, f32) {
        (
            self.stage_width as f32 / STAGE.0 as f32,
            self.stage_height as f32 / STAGE.1 as f32,
        )
    }

    /// Whether the stage is the whole output.
    pub fn is_full(&self) -> bool {
        self.x == 0
            && self.y == 0
            && self.stage_width == self.width
            && self.stage_height == self.height
    }
}

impl RenderSettings {
    /// Largest output scale.
    pub const MAX_SCALE: u32 = 16;
    /// Largest supersampling factor.
    pub const MAX_SUPERSAMPLE: u32 = 8;
    /// Largest output side.
    pub const MAX_SIDE: u32 = 8192;

    /// The output size and where the stage goes in it.
    pub fn layout(&self) -> Layout {
        let Some((w, h)) = self.size else {
            let (w, h) = (STAGE.0 * self.scale, STAGE.1 * self.scale);
            return Layout {
                width: w,
                height: h,
                x: 0,
                y: 0,
                stage_width: w,
                stage_height: h,
            };
        };
        let (w, h) = (w.max(1), h.max(1));
        let (sw, sh) = match self.fit {
            Fit::Stretch => (w, h),
            Fit::Letterbox | Fit::Crop => {
                let kx = f64::from(w) / f64::from(STAGE.0);
                let ky = f64::from(h) / f64::from(STAGE.1);
                let k = if self.fit == Fit::Letterbox {
                    kx.min(ky)
                } else {
                    kx.max(ky)
                };
                // Exactly the output's side on the fitted axis.
                let sw = if (k - kx).abs() < 1e-12 {
                    w
                } else {
                    (f64::from(STAGE.0) * k).round().max(1.0) as u32
                };
                let sh = if (k - ky).abs() < 1e-12 {
                    h
                } else {
                    (f64::from(STAGE.1) * k).round().max(1.0) as u32
                };
                (sw, sh)
            }
        };
        Layout {
            width: w,
            height: h,
            x: (i64::from(w) - i64::from(sw)).div_euclid(2) as i32,
            y: (i64::from(h) - i64::from(sh)).div_euclid(2) as i32,
            stage_width: sw,
            stage_height: sh,
        }
    }

    /// The size of the 3-D render target: the stage's output size times the
    /// supersampling.
    pub fn target_size(&self) -> (u64, u64) {
        let l = self.layout();
        let k = u64::from(self.supersample);
        (u64::from(l.stage_width) * k, u64::from(l.stage_height) * k)
    }

    /// Checks the scale, size and supersampling are in range and the render target fits
    /// in [`mm_render::MAX_PIXELS`].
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
        if let Some((w, h)) = self.size
            && !((16..=Self::MAX_SIDE).contains(&w) && (16..=Self::MAX_SIDE).contains(&h))
        {
            return Err(Error::invalid(format!(
                "output size {w}x{h}: each side must be in 16..={}",
                Self::MAX_SIDE
            )));
        }
        let l = self.layout();
        if l.stage_width > 4 * Self::MAX_SIDE || l.stage_height > 4 * Self::MAX_SIDE {
            return Err(Error::invalid(format!(
                "output size {}x{} crops the stage to {}x{}; too large",
                l.width, l.height, l.stage_width, l.stage_height
            )));
        }
        let (w, h) = self.target_size();
        if w * h > mm_render::MAX_PIXELS as u64 {
            return Err(Error::invalid(format!(
                "a {}x{} stage x supersample {} needs a {w}x{h} render target, more than {} \
                 pixels; lower one of them",
                l.stage_width,
                l.stage_height,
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
            size: None,
            fit: Fit::Letterbox,
            upscale: Upscale::Nearest,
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

/// A view being made or made (`None`: it cannot be). The first thread to need it makes
/// it; the others wait for it rather than upscaling the same picture again.
type ViewSlot = Arc<std::sync::OnceLock<Option<Arc<View>>>>;

/// Camera views (background picture, depth, upscaled colour, lights), shared by a
/// renderer and its [forks](FrameRenderer::fork). Upscaled pictures are large (32 MB at
/// 4K), so only the [`VIEW_CACHE`] most recently used are kept.
#[derive(Default)]
struct ViewCache {
    map: HashMap<(Tag, i32), ViewSlot>,
    order: std::collections::VecDeque<(Tag, i32)>,
}

/// Views kept by [`ViewCache`].
pub const VIEW_CACHE: usize = 8;

impl ViewCache {
    /// The slot of `key`, made if needed, now the most recently used. Beyond
    /// [`VIEW_CACHE`] slots, the least recently used views that are made are dropped; a
    /// view still being made stays, so that the threads asking for it meanwhile wait for
    /// it instead of making it again.
    fn slot(&mut self, key: (Tag, i32)) -> ViewSlot {
        let s = match self.map.get(&key) {
            Some(s) => {
                let s = s.clone();
                if let Some(i) = self.order.iter().position(|k| *k == key) {
                    self.order.remove(i);
                }
                s
            }
            None => {
                let s = ViewSlot::default();
                self.map.insert(key, s.clone());
                s
            }
        };
        self.order.push_back(key);
        while self.order.len() > VIEW_CACHE {
            let made = self
                .order
                .iter()
                .position(|k| self.map.get(k).is_none_or(|s| s.get().is_some()));
            let Some(i) = made else { break };
            if let Some(old) = self.order.remove(i) {
                self.map.remove(&old);
            }
        }
        s
    }
}

/// Draws frames of one movie, caching backgrounds, meshes and materials.
pub struct FrameRenderer {
    movie: Arc<Movie>,
    settings: RenderSettings,
    views: Arc<Mutex<ViewCache>>,
    files: FileIds,
    meshes: HashMap<(usize, ChunkId), Mesh>,
    materials: HashMap<MatKey, Material>,
    default_material: Material,
    font: Option<FontRef<'static>>,
    layouts: LayoutCache,
    /// Buffers kept between frames: the render target, the background already drawn
    /// into one (per view and target size), the stage picture and the draw lists.
    reuse: Reuse,
    /// Problems met (missing views, textures).
    pub errors: Vec<String>,
}

#[derive(Default)]
struct Reuse {
    target: Option<Target>,
    /// The view whose background `cleared` holds, and that target. A weak reference: it
    /// doesn't keep a view the cache dropped, yet its allocation stays, so no new view can
    /// take the same address and be mistaken for it.
    cleared: Option<(std::sync::Weak<View>, Target)>,
    stage: RgbaImage,
    items: Vec<(usize, ChunkId, mm_math::Mat34, Option<MatKey>)>,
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
            views: Arc::default(),
            files: FileIds::default(),
            meshes: HashMap::new(),
            materials: HashMap::new(),
            default_material: Material::brender_default(),
            font: FontRef::try_from_slice(INTER).ok(),
            layouts: LayoutCache::default(),
            reuse: Reuse::default(),
            errors: Vec::new(),
        })
    }

    /// Another renderer with the same settings that shares this one's camera views (the
    /// background pictures, upscaled once), for rendering on several threads. Meshes,
    /// materials and errors are its own.
    pub fn fork(&self) -> FrameRenderer {
        FrameRenderer {
            movie: self.movie.clone(),
            settings: self.settings,
            views: self.views.clone(),
            files: FileIds::default(),
            meshes: HashMap::new(),
            materials: HashMap::new(),
            default_material: Material::brender_default(),
            font: FontRef::try_from_slice(INTER).ok(),
            layouts: LayoutCache::default(),
            reuse: Reuse::default(),
            errors: Vec::new(),
        }
    }

    /// The settings.
    pub fn settings(&self) -> RenderSettings {
        self.settings
    }

    /// Change the settings (clears the view cache when the views depend on them). Invalid
    /// settings are refused and the old ones kept.
    pub fn set_settings(&mut self, s: RenderSettings) -> Result<()> {
        s.validate()?;
        let o = self.settings;
        if s.mode != o.mode || s.upscale != o.upscale || s.layout() != o.layout() {
            // A fresh cache: forks keep the old one with the old settings.
            self.views = Arc::default();
        }
        self.settings = s;
        // Targets of the old size or mode would only be dropped on the next frame.
        self.reuse = Reuse::default();
        Ok(())
    }

    /// Output size.
    pub fn size(&self) -> (u32, u32) {
        let l = self.settings.layout();
        (l.width, l.height)
    }

    fn options(&self) -> RenderOptions {
        match self.settings.mode {
            Mode::Faithful => RenderOptions::faithful(),
            Mode::Smooth => RenderOptions::smooth(),
        }
    }

    fn view(&mut self, tag: Tag, camera: i32) -> Option<Arc<View>> {
        let key = (tag, camera);
        let slot = self.views.lock().ok()?.slot(key);
        // Made outside the cache's lock (upscaling takes a while); threads needing the
        // same view wait on its slot.
        slot.get_or_init(|| self.make_view(tag, camera).map(Arc::new))
            .clone()
    }

    /// Bytes a view's colour picture takes, and the most the upscaling takes meanwhile
    /// (intermediate pictures), with these settings.
    pub fn view_bytes(settings: &RenderSettings) -> (u64, u64) {
        let l = settings.layout();
        let stage = u64::from(l.stage_width) * u64::from(l.stage_height) * 4;
        if settings.mode != Mode::Smooth || settings.upscale == Upscale::Nearest {
            return (0, 0);
        }
        let src = (STAGE.0, STAGE.1);
        let temp =
            mm_image::scale::resize_bytes(src, (l.stage_width, l.stage_height), settings.upscale)
                .unwrap_or(u64::MAX / 4);
        (stage, temp)
    }

    fn make_view(&mut self, tag: Tag, camera: i32) -> Option<View> {
        let opts = self.options();
        let movie = self.movie.clone();
        let b = movie
            .scenes
            .iter()
            .filter_map(|s| s.background.as_ref())
            .find(|b| b.tag == tag)?;
        let idx = usize::try_from(camera).ok()?;
        let Some(cam) = b.background.cameras.get(idx) else {
            self.errors
                .push(format!("background has no camera {camera}"));
            return None;
        };
        let v = match b.background.view(&b.file, idx) {
            Ok(v) => v,
            Err(e) => {
                self.errors.push(format!("camera {camera}: {e}"));
                return None;
            }
        };
        let renderer = Renderer::new(b.background.screen_palette(&Palette::studio()), opts);
        let mut backdrop = Backdrop::from_view(&v);
        let l = self.settings.layout();
        if self.settings.mode == Mode::Smooth && self.settings.upscale != Upscale::Nearest {
            let rgba = backdrop.to_rgba(renderer.palette());
            match mm_image::scale::resize(
                &rgba,
                l.stage_width,
                l.stage_height,
                self.settings.upscale,
            ) {
                Ok(c) => backdrop.color = Some(Arc::new(c)),
                // Drawn from the palette pixels instead (nearest).
                Err(e) => self
                    .errors
                    .push(format!("upscaling camera {camera}'s view: {e}")),
            }
        }
        Some(View {
            backdrop,
            camera: Camera::from_record(&cam.record),
            lights: Light::from_background(&b.background),
            renderer,
        })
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

    /// Draw `f` (the complete picture, after any transition) at the output size: the
    /// stage where [`RenderSettings::layout`] puts it, black around it.
    pub fn render(&mut self, f: &FrameState) -> RgbaImage {
        let mut img = RgbaImage::default();
        self.render_into(f, &mut img);
        img
    }

    /// [`render`](Self::render) into `out`, reusing its pixel buffer (and this renderer's
    /// own buffers): what a player that draws every frame wants.
    pub fn render_into(&mut self, f: &FrameState, out: &mut RgbaImage) {
        let l = self.settings.layout();
        if l.is_full() {
            self.render_stage(f, l.stage_width, l.stage_height, out);
            return;
        }
        let mut stage = std::mem::take(&mut self.reuse.stage);
        self.render_stage(f, l.stage_width, l.stage_height, &mut stage);
        out.width = l.width;
        out.height = l.height;
        black(&mut out.rgba, (l.width as usize) * (l.height as usize));
        // Copy the visible rows and columns of the stage.
        let x0 = l.x.max(0) as usize;
        let sx0 = (-l.x).max(0) as usize;
        let cols = (l.stage_width as usize - sx0).min(l.width as usize - x0);
        for sy in 0..l.stage_height as usize {
            let y = sy as i64 + i64::from(l.y);
            if y < 0 || y >= i64::from(l.height) {
                continue;
            }
            let d = (y as usize * l.width as usize + x0) * 4;
            let s = (sy * l.stage_width as usize + sx0) * 4;
            out.rgba[d..d + cols * 4].copy_from_slice(&stage.rgba[s..s + cols * 4]);
        }
        self.reuse.stage = stage;
    }

    /// The stage alone, `w × h`, into `img`.
    fn render_stage(&mut self, f: &FrameState, w: u32, h: u32, img: &mut RgbaImage) {
        let ss = self.settings.supersample;
        let mode = self.options().mode;
        // Black unless the 3-D render below covers it.
        let mut covered = false;
        let shade_rows = match f.background {
            Some(t) => self
                .view(t, f.camera)
                .map(|v| v.renderer.shade_table().rows())
                .unwrap_or(16),
            None => 16,
        };
        // Prepare meshes and materials.
        let mut items = std::mem::take(&mut self.reuse.items);
        items.clear();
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
        let view = f.background.and_then(|tag| self.view(tag, f.camera));
        if let Some(v) = view {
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
            let (tw, th) = (w * ss, h * ss);
            let scene = SceneDesc {
                camera: v.camera,
                background: Some(&v.backdrop),
                clear: Clear::Index(0),
                lights: &v.lights,
                objects: &objects,
            };
            // The view's background, drawn once into a target of this size and copied
            // for every frame (`Renderer::draw`): what `render` would clear it to.
            let reuse = &mut self.reuse;
            let cached = reuse.cleared.as_ref().is_some_and(|(cv, t)| {
                std::ptr::eq(cv.as_ptr(), Arc::as_ptr(&v))
                    && (t.width(), t.height(), t.mode()) == (tw, th, mode)
            });
            if !cached {
                reuse.cleared = None;
                match Target::new(tw, th, mode) {
                    Some(mut t) => {
                        let empty = SceneDesc {
                            objects: &[],
                            ..scene
                        };
                        if let Err(e) = v.renderer.render(&empty, &mut t) {
                            self.errors.push(format!("render: {e}"));
                        } else {
                            reuse.cleared = Some((Arc::downgrade(&v), t));
                        }
                    }
                    None => {
                        self.errors.push(format!(
                            "{}x{} pixels (supersample {ss}) is too large to render",
                            w * ss,
                            h * ss,
                        ));
                        // Black, without text boxes either.
                        drop(objects);
                        self.reuse.items = items;
                        black_image(img, w, h);
                        return;
                    }
                }
            }
            if let Some((_, cleared)) = &reuse.cleared {
                let target = reuse.target.get_or_insert_with(|| cleared.clone());
                target.copy_from(cleared);
                match v.renderer.draw(&scene, target) {
                    Ok(_) => {
                        target.resolve_into(ss, v.renderer.palette(), img);
                        covered = (img.width, img.height) == (w, h);
                    }
                    Err(e) => self.errors.push(format!("render: {e}")),
                }
            }
        }
        self.reuse.items = items;
        if !covered {
            black_image(img, w, h);
        }
        if self.settings.text && !f.text_boxes.is_empty() {
            let pal = self.palette(f);
            let movie = self.movie.clone();
            if let Some(sf) = movie.data.scenes.get(f.scene) {
                for tb in &f.text_boxes {
                    if let Some(t) = sf.text_boxes.get(tb.index) {
                        self.draw_text_box(img, &t.text, tb.rect, tb.scroll, &pal);
                    }
                }
            }
        }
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
        // 3DMM pixels to stage pixels (GDI's positions and sizes, scaled).
        let (sx, sy) = self.settings.layout().stage_scale();
        let px = |v: i32| (v as f32 * sx).round() as i32;
        let py = |v: i32| (v as f32 * sy).round() as i32;
        let colors: Vec<[u8; 3]> = pal.colors.to_vec();
        // Stay in a sane range whatever the file says.
        let [bl, bt, br, bb] = rect.map(|v| v.clamp(-4096, 4096));
        let rect = [bl, bt, br, bb];
        // Inside the 5 px border: the text's view (`TBXG`) is that much smaller than the box,
        // and fills only itself with the document background.
        let clip = [px(bl + 5), py(bt + 5), px(br - 5), py(bb - 5)];
        if let Some(c) = text.background.rgb(&colors) {
            fill(img, clip, c);
        }
        let area = text_area(rect);
        let [l, t, r, b] = area;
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
                            (x * sx) as i32,
                            py(y_top),
                            ((x + a) * sx) as i32,
                            py(y_top.saturating_add(line.height)),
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
                if p.size <= 0 || p.size as f32 * sy > 2048.0 {
                    continue;
                }
                // Inter in the Windows font's cell: centred, narrowed if too wide.
                let em = p.size as f32 * sy;
                let mut scale = em_scale(font, em);
                // Stretched output: glyphs stretch with it.
                scale.x *= sx / sy;
                let gid = font.glyph_id(g.ch);
                let inter_adv = font.as_scaled(scale).h_advance(gid);
                let cell = a * sx;
                if inter_adv > cell && inter_adv > 0.0 {
                    scale.x *= (cell / inter_adv).max(0.6);
                }
                let w = font.as_scaled(scale).h_advance(gid);
                let gx = x * sx + (cell - w) / 2.0;
                let glyph = gid.with_scale_and_position(
                    scale,
                    ab_glyph::point(gx, (baseline - p.offset as f32) * sy),
                );
                let bold = p.style & style::BOLD != 0;
                let italic = p.style & style::ITALIC != 0;
                if let Some(o) = font.outline_glyph(glyph) {
                    let bb = o.px_bounds();
                    o.draw(|gx, gy, cov| {
                        let yy = bb.min.y as i32 + gy as i32;
                        let shear = if italic {
                            ((baseline * sy - yy as f32) * 0.2) as i32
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
                    let uy = py(baseline as i32 + 2);
                    fill_clipped(
                        img,
                        [
                            (x * sx) as i32,
                            uy,
                            ((x + a) * sx) as i32,
                            uy + (sy.round() as i32).max(1),
                        ],
                        fg,
                        clip,
                    );
                }
            }
        }
    }
}

/// Makes `img` an opaque black `w × h` picture.
fn black_image(img: &mut RgbaImage, w: u32, h: u32) {
    img.width = w;
    img.height = h;
    black(&mut img.rgba, (w as usize) * (h as usize));
}

/// Makes `rgba` hold `n` opaque black pixels.
fn black(rgba: &mut Vec<u8>, n: usize) {
    rgba.clear();
    rgba.resize(n * 4, 0);
    for p in rgba.as_chunks_mut::<4>().0 {
        p[3] = 255;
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
    let mut out = RgbaImage::default();
    transition_into(from, to, kind, progress, &mut out);
    out
}

/// [`transition_frame`] into `out`, reusing its pixel buffer (a player shows one of these
/// every display frame while a transition runs).
pub fn transition_into(
    from: &RgbaImage,
    to: &RgbaImage,
    kind: Transition,
    progress: f32,
    out: &mut RgbaImage,
) {
    let p = progress.clamp(0.0, 1.0);
    out.width = to.width;
    out.height = to.height;
    out.rgba.clone_from(&to.rgba);
    if from.width != to.width || from.height != to.height {
        return;
    }
    if kind == Transition::Black {
        for px in out.rgba.as_chunks_mut::<4>().0 {
            px[..3].fill(0);
        }
        return;
    }
    // A pixel switches when its rank `k / 2^24` (`k = rank(i)`) is below a threshold `t`
    // (an f32 in 0..=2). `k < t · 2^24` is exact in f32 (a power-of-two scale), and for a
    // whole number k that is `k < ceil(t · 2^24)`: integer compares, same pixels.
    let n = (from.width as usize) * (from.height as usize);
    let n = n.min(from.rgba.len() / 4).min(to.rgba.len() / 4);
    fn src(img: &RgbaImage, n: usize) -> &[[u8; 4]] {
        &img.rgba.as_chunks::<4>().0[..n]
    }
    let dst = &mut out.rgba.as_chunks_mut::<4>().0[..n];
    match kind {
        Transition::Dissolve => {
            // Pixels ranked below p show the new picture (already in `out`), the rest the old.
            let t = below(p);
            for (i, (d, f)) in dst.iter_mut().zip(src(from, n)).enumerate() {
                if rank(i as u32) >= t {
                    *d = *f;
                }
            }
        }
        Transition::FadeToWhite | Transition::FadeToBlack => {
            let c = if kind == Transition::FadeToWhite {
                255
            } else {
                0
            };
            let fill = [c, c, c, 255];
            if p < 0.5 {
                // The old picture, pixels ranked below 2p in the colour.
                let t = below(p * 2.0);
                for (i, (d, f)) in dst.iter_mut().zip(src(from, n)).enumerate() {
                    *d = if rank(i as u32) < t { fill } else { *f };
                }
            } else {
                // The colour, pixels ranked below 2(p - ½) showing the new picture.
                let t = below((p - 0.5) * 2.0);
                for (i, d) in dst.iter_mut().enumerate() {
                    if rank(i as u32) >= t {
                        *d = fill;
                    }
                }
            }
        }
        _ => {}
    }
}

/// Plays a transition step after step, changing only the pixels whose side of the
/// threshold moved since the previous step: a 4 s dissolve shown at 60 Hz switches
/// 1/240 of the pixels per step, so this costs a fraction of [`transition_into`]'s
/// whole-picture pass. Each step's picture is exactly [`transition_into`]'s.
#[derive(Debug, Default)]
pub struct Dissolver {
    /// Pixel indices ordered by [`rank`], and those ranks (for `order.len()` pixels).
    order: Vec<u32>,
    ranks: Vec<u32>,
    /// What the last step left in its `out`: kind, second half of a fade, threshold.
    last: Option<(Transition, bool, u32)>,
}

impl Dissolver {
    /// Forget the last step (its pictures or its output changed): the next step draws
    /// the whole picture.
    pub fn reset(&mut self) {
        self.last = None;
    }

    /// [`transition_into`]`(from, to, kind, progress, out)`. Unless [`reset`](Self::reset)
    /// since, `from`, `to` and `out` must be those of the previous step, `out` untouched
    /// since.
    pub fn step(
        &mut self,
        from: &RgbaImage,
        to: &RgbaImage,
        kind: Transition,
        progress: f32,
        out: &mut RgbaImage,
    ) {
        let p = progress.clamp(0.0, 1.0);
        let n = (to.width as usize) * (to.height as usize);
        let fade = matches!(kind, Transition::FadeToBlack | Transition::FadeToWhite);
        let ok = (fade || kind == Transition::Dissolve)
            && (from.width, from.height) == (to.width, to.height)
            && from.rgba.len() == n * 4
            && to.rgba.len() == n * 4;
        if !ok {
            self.last = None;
            transition_into(from, to, kind, progress, out);
            return;
        }
        // As transition_into: the threshold and which half of a fade.
        let (second, t) = match kind {
            Transition::Dissolve => (false, below(p)),
            _ if p < 0.5 => (false, below(p * 2.0)),
            _ => (true, below((p - 0.5) * 2.0)),
        };
        if self.order.len() != n {
            self.order_pixels(n);
            self.last = None;
        }
        let same = self.last.filter(|&(k, h, _)| (k, h) == (kind, second));
        let Some((_, _, t0)) = same.filter(|_| out.rgba.len() == n * 4) else {
            transition_into(from, to, kind, progress, out);
            self.last = Some((kind, second, t));
            return;
        };
        // Only ranks in lo..hi are on different sides of t0 and t.
        let (lo, hi) = (t0.min(t), t0.max(t));
        let a = self.ranks.partition_point(|&r| r < lo);
        let b = self.ranks.partition_point(|&r| r < hi);
        let c = if kind == Transition::FadeToWhite {
            255
        } else {
            0
        };
        let fill = [c, c, c, 255];
        let (f, d) = (from.rgba.as_chunks::<4>().0, to.rgba.as_chunks::<4>().0);
        let o = out.rgba.as_chunks_mut::<4>().0;
        for (&i, &r) in self.order[a..b].iter().zip(&self.ranks[a..b]) {
            let i = i as usize;
            let switched = r < t;
            o[i] = match (kind, second) {
                (Transition::Dissolve, _) => {
                    if switched {
                        d[i]
                    } else {
                        f[i]
                    }
                }
                (_, false) => {
                    if switched {
                        fill
                    } else {
                        f[i]
                    }
                }
                (_, true) => {
                    if switched {
                        d[i]
                    } else {
                        fill
                    }
                }
            };
        }
        self.last = Some((kind, second, t));
    }

    /// Orders pixels `0..n` by rank: a two-pass radix sort on the 24-bit ranks (linear;
    /// a comparison sort of a 1080p picture's 2 million pixels would stall the frame).
    /// Pixels of equal rank switch together, so their order does not matter. At most two
    /// `n`-long `u32` arrays exist at a time (8 bytes per pixel, as kept after), plus 16
    /// KiB of counts.
    fn order_pixels(&mut self, n: usize) {
        const BITS: u32 = 12;
        const MASK: u32 = (1 << BITS) - 1;
        // A stable counting pass: the `n` pixels `item(0..n)` into `out` by one digit.
        fn pass(n: usize, item: impl Fn(usize) -> u32, shift: u32, out: &mut Vec<u32>) {
            let mut start = vec![0usize; 1 << BITS];
            for k in 0..n {
                start[((rank(item(k)) >> shift) & MASK) as usize] += 1;
            }
            let mut sum = 0;
            for c in &mut start {
                (*c, sum) = (sum, sum + *c);
            }
            out.clear();
            out.resize(n, 0);
            for k in 0..n {
                let i = item(k);
                let d = ((rank(i) >> shift) & MASK) as usize;
                out[start[d]] = i;
                start[d] += 1;
            }
        }
        // Buffers of another size are not kept through the sort.
        self.order = Vec::new();
        self.ranks = Vec::new();
        let mut low = Vec::new();
        pass(n, |k| k as u32, 0, &mut low);
        pass(n, |k| low[k], BITS, &mut self.order);
        drop(low);
        self.ranks.extend(self.order.iter().map(|&i| rank(i)));
    }
}

/// The whole number of ranks (`rank(i)`, 24 bits) below which a pixel switches at
/// threshold `t` (0..=2): `rank / 2^24 < t` exactly, as an integer compare.
fn below(t: f32) -> u32 {
    (t * (1u32 << 24) as f32)
        .ceil()
        .clamp(0.0, (1u64 << 25) as f32) as u32
}

/// The dissolve order of pixel `i`, 24 bits (a pixel's rank in 0..1 is this over 2^24).
#[inline]
fn rank(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^= x >> 16;
    x >> 8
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

#[cfg(test)]
mod view_cache_tests {
    use super::*;

    fn key(n: u32) -> (Tag, i32) {
        (Tag::new(2, crate::file::tags::BKGD, n), 0)
    }

    #[test]
    fn views_are_evicted_least_recently_used_and_never_while_being_made() {
        let mut c = ViewCache::default();
        for n in 0..VIEW_CACHE as u32 {
            let _ = c.slot(key(n)).set(None); // made
        }
        // using view 0 again keeps it: view 1 is the least recently used
        let _ = c.slot(key(0));
        let _ = c.slot(key(100)).set(None);
        assert!(c.map.contains_key(&key(0)));
        assert!(!c.map.contains_key(&key(1)));
        assert_eq!(c.map.len(), VIEW_CACHE);
        // a view being made (its slot not set yet) is not dropped: whoever asks for it
        // gets the same slot and waits for it
        let making = c.slot(key(200));
        for n in 300..300 + 2 * VIEW_CACHE as u32 {
            let _ = c.slot(key(n)).set(None);
        }
        assert!(Arc::ptr_eq(&making, &c.slot(key(200))));
        assert_eq!(c.map.len(), VIEW_CACHE);
        let _ = making.set(None);
        assert_eq!(c.order.len(), c.map.len());
    }
}

#[cfg(test)]
mod transition_tests {
    use super::*;

    /// The float implementation `transition_into` replaced, kept as the reference.
    fn reference(from: &RgbaImage, to: &RgbaImage, kind: Transition, progress: f32) -> RgbaImage {
        fn hash01(mut x: u32) -> f32 {
            x ^= x >> 16;
            x = x.wrapping_mul(0x7feb_352d);
            x ^= x >> 15;
            x = x.wrapping_mul(0x846c_a68b);
            x ^= x >> 16;
            (x >> 8) as f32 / (1u32 << 24) as f32
        }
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

    fn image(w: u32, h: u32, seed: u32) -> RgbaImage {
        let rgba = (0..w * h * 4)
            .map(|i| (i.wrapping_mul(2_654_435_761).wrapping_add(seed) >> 13) as u8)
            .collect();
        RgbaImage {
            width: w,
            height: h,
            rgba,
        }
    }

    #[test]
    fn same_pixels_as_the_float_implementation() {
        let (a, b) = (image(544, 306, 1), image(544, 306, 7));
        let kinds = [
            Transition::Dissolve,
            Transition::FadeToBlack,
            Transition::FadeToWhite,
            Transition::Black,
            Transition::Cut,
        ];
        // Every step a player shows (step / 1000), plus edges and out-of-range values.
        let mut ps: Vec<f32> = (0..=1000).map(|s| s as f32 / 1000.0).collect();
        ps.extend([
            -1.0,
            2.0,
            f32::NAN,
            0.499_999_97,
            0.5,
            0.500_000_06,
            1e-8,
            1.0 - 1e-7,
        ]);
        let mut out = RgbaImage::default();
        for kind in kinds {
            for &p in &ps {
                transition_into(&a, &b, kind, p, &mut out);
                assert!(out == reference(&a, &b, kind, p), "{kind:?} at {p}");
            }
        }
        // Step by step, forwards, backwards and across a fade's halves, as transition_into.
        let mut d = Dissolver::default();
        let mut stepped = RgbaImage::default();
        let mut seq: Vec<f32> = (0..=240).map(|s| s as f32 / 240.0).collect();
        seq.extend([
            0.7,
            0.2,
            0.9,
            0.5,
            0.49,
            0.51,
            1.0,
            0.0,
            f32::NAN,
            0.3,
            2.0,
            -1.0,
        ]);
        for kind in kinds {
            for &p in &seq {
                d.step(&a, &b, kind, p, &mut stepped);
                transition_into(&a, &b, kind, p, &mut out);
                assert!(stepped == out, "stepped {kind:?} at {p}");
            }
        }
        // Different sizes: the new picture.
        let c = image(3, 2, 5);
        assert_eq!(transition_frame(&c, &b, Transition::Dissolve, 0.5), b);
    }
}
