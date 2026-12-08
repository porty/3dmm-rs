//! Actor viewer: every actor and prop of the content library, with its actions and costumes,
//! animated at 3DMM's 6 cels per second and rendered by `mm-render` — either BRender-faithful
//! 8-bit or truecolor — isolated (orbit camera) or placed in a background camera view.
//!
//! Content comes from `MM_CONTENT_DIR` or the Open folder button; in a browser from the
//! Content panel (`mm-web`: the site's original content, a zip or a picked folder). Mouse: drag to orbit (in a
//! background: to turn the actor), wheel to zoom. Keys: Space play/pause, Left/Right step a
//! cel, `,`/`.` previous/next action, C next costume, T indexed/truecolor, B background.
//! Headless: `actor-viewer --snap docs/img/actor-viewer.png --size 1400x800 --scene isolated`.

#![forbid(unsafe_code)]
// Release builds on Windows are GUI-subsystem programs: no console window opens with them.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(not(target_arch = "wasm32"))]
use std::path::{Path, PathBuf};
use std::sync::Arc;

use mm_bkgd::Background;
use mm_chunky::ChunkyFile;
use mm_content::{EntryKind, Library};
use mm_gui::widgets::{
    button, caption, heading, label, list, sidebar_layout, slider, spacer, toggle_button, toolbar,
};
use mm_gui::{
    App, Cx, El, Framebuffer, FramebufferView, Key, KeyEvent, Scaling, Scenes, Theme, Ticker,
    ViewEvent, ViewOptions, col, row,
};
use mm_image::Palette;
use mm_math::{Mat34, Vec3};
use mm_model::ActorTemplate;
use mm_render::{
    Assets, Backdrop, Camera, Clear, ColorMode, Light, RenderOptions, Renderer, STAGE_ASPECT,
    SceneDesc, Target, math, world_bounds,
};

/// 3DMM plays movies at 6 frames (cels) per second.
const CELS_PER_SECOND: f64 = 6.0;
const STAGE: (u32, u32) = (544, 306);

struct Item {
    name: String,
    kind: EntryKind,
    entry: usize,
}

struct Loaded {
    template: ActorTemplate,
    file: Arc<ChunkyFile>,
    assets: Assets,
    /// World bounds of the current action's first cel (keeps framing steady while playing).
    bounds: Option<(Vec3, Vec3)>,
}

struct Stage {
    file: Arc<ChunkyFile>,
    backgrounds: Vec<Background>,
    selected: usize,
    cam: usize,
    place: usize,
    /// `(background, camera)` the backdrop was built for.
    cached: Option<((usize, usize), Backdrop)>,
}

struct Viewer {
    lib: Option<Arc<Library>>,
    /// The first-run content picker, while there is no content (desktop).
    #[cfg(not(target_arch = "wasm32"))]
    picker: Option<mm_gui::content::ContentPicker>,
    items: Vec<Item>,
    selected: Option<usize>,
    loaded: Option<Loaded>,
    action: usize,
    cel: i64,
    costume: usize,
    playing: bool,
    speed: f32,
    next_cel_at: f64,
    yaw: f32,
    pitch: f32,
    zoom: f32,
    actor_yaw: f32,
    truecolor: bool,
    in_scene: bool,
    stage: Option<Stage>,
    redraw: bool,
    fb: Framebuffer,
    view: FramebufferView,
    status: String,
    info: String,
    /// The stage's size in device pixels as last laid out (set from `view`).
    stage_px: std::cell::Cell<(u32, u32)>,
    /// `stage_px` when the current frame was rendered.
    rendered_for: (u32, u32),
    /// The browser's content panel, the generation of it last taken over, and its status
    /// as last shown.
    #[cfg(target_arch = "wasm32")]
    web: (mm_web::Content, u64, String),
}

/// The largest 544:306 size that fits `space` (device pixels), clamped to 272×153 ..
/// 2560×1440; the 544×306 stage when `space` is unknown.
fn fit_stage(space: (u32, u32)) -> (u32, u32) {
    if space.0 < 16 || space.1 < 16 {
        return STAGE;
    }
    let k = (space.0 as f32 / STAGE.0 as f32)
        .min(space.1 as f32 / STAGE.1 as f32)
        .clamp(0.5, 2560.0 / STAGE.0 as f32);
    ((STAGE.0 as f32 * k) as u32, (STAGE.1 as f32 * k) as u32)
}

/// The content as every app finds it (`mm_content::locate`; `--content` is not parsed
/// here, `MM_CONTENT_DIR` and the settings file are).
#[cfg(not(target_arch = "wasm32"))]
fn content_dir() -> Option<PathBuf> {
    mm_content::locate::locate_known(&[]).ok().map(|l| l.path)
}

/// Places on this computer that hold the content (offered by the picker).
#[cfg(not(target_arch = "wasm32"))]
fn content_candidates() -> Vec<PathBuf> {
    use mm_content::locate;
    locate::beside_app()
        .into_iter()
        .chain(locate::detect_candidates())
        .filter(|p| locate::looks_like_content(p))
        .collect()
}

impl Viewer {
    #[cfg(not(target_arch = "wasm32"))]
    fn open(&mut self, dir: &Path) {
        match Library::open_path(dir) {
            Ok(lib) => {
                self.picker = None;
                let name = dir.file_name().map_or_else(
                    || dir.display().to_string(),
                    |n| n.to_string_lossy().into_owned(),
                );
                self.open_library(Arc::new(lib), &name);
            }
            Err(e) => {
                self.status = format!("{}: {e}", dir.display());
                if let Some(p) = self.picker.as_mut() {
                    p.error = format!(
                        "{}: {e}. Choose the CD's drive, the .iso file, or the 3D Movie Maker \
                         folder (it holds TMPLS.3CN).",
                        dir.display()
                    );
                }
            }
        }
        self.redraw = true;
    }

    /// The picker's choice: open it and, if it worked, remember it.
    #[cfg(not(target_arch = "wasm32"))]
    fn use_content(&mut self, path: PathBuf) {
        self.open(&path);
        if self.picker.is_none() {
            match mm_content::locate::Settings::remember_content(&path) {
                Ok(f) => self.status += &format!(" (remembered in {})", f.display()),
                Err(e) => self.status += &format!(" (not remembered: {e})"),
            }
        }
    }

    /// Show the actors and props of `lib` (`name` says where it came from).
    fn open_library(&mut self, lib: Arc<Library>, name: &str) {
        let mut items: Vec<Item> = lib
            .entries()
            .iter()
            .enumerate()
            .filter(|(_, e)| matches!(e.kind, EntryKind::Actor | EntryKind::Prop))
            .map(|(i, e)| Item {
                name: e.name.clone(),
                kind: e.kind,
                entry: i,
            })
            .collect();
        items.sort_by_key(|a| (a.kind, a.name.to_lowercase()));
        let stage = lib
            .default_product()
            .and_then(|p| p.file("bkgds.3cn").ok())
            .and_then(|f| {
                Background::load_all(&f).ok().map(|b| Stage {
                    file: f,
                    backgrounds: b,
                    selected: 0,
                    cam: 0,
                    place: 0,
                    cached: None,
                })
            });
        self.status = format!(
            "{name}: {} actors and props, {} backgrounds",
            items.len(),
            stage.as_ref().map_or(0, |s| s.backgrounds.len())
        );
        self.items = items;
        self.lib = Some(lib);
        self.stage = stage;
        self.selected = None;
        self.loaded = None;
        if !self.items.is_empty() {
            self.select(0);
        }
        self.redraw = true;
    }

    fn select(&mut self, i: usize) {
        if self.selected == Some(i) && self.loaded.is_some() {
            return;
        }
        self.selected = Some(i);
        self.loaded = None;
        self.action = 0;
        self.cel = 0;
        self.costume = 0;
        self.redraw = true;
        let (Some(lib), Some(item)) = (self.lib.as_ref(), self.items.get(i)) else {
            return;
        };
        let entry = &lib.entries()[item.entry];
        let loaded = lib
            .open_entry(entry)
            .map_err(|e| e.to_string())
            .and_then(|r| {
                ActorTemplate::load(&r.file, r.id.number)
                    .map(|t| (t, r.file.clone()))
                    .map_err(|e| e.to_string())
            });
        match loaded {
            Ok((template, file)) => {
                if template.actions.is_empty() {
                    self.status = format!("{}: no actions", template.name);
                    return;
                }
                self.loaded = Some(Loaded {
                    template,
                    file,
                    assets: Assets::new(16),
                    bounds: None,
                });
                self.refresh_bounds();
            }
            Err(e) => self.status = format!("{}: {e}", item.name),
        }
    }

    fn set_action(&mut self, a: usize) {
        self.action = a;
        self.cel = 0;
        self.refresh_bounds();
        self.redraw = true;
    }

    fn step_action(&mut self, d: isize) {
        if let Some(n) = self.loaded.as_ref().map(|l| l.template.actions.len()) {
            self.set_action((self.action as isize + d).rem_euclid(n as isize) as usize);
        }
    }

    fn costume_count(&self) -> usize {
        self.loaded.as_ref().map_or(1, |l| {
            (0..l.template.set_count)
                .map(|s| l.template.costume_count(s))
                .max()
                .unwrap_or(1)
                .max(1)
        })
    }

    fn step_costume(&mut self, d: isize) {
        let n = self.costume_count() as isize;
        self.costume = (self.costume as isize + d).rem_euclid(n) as usize;
        self.redraw = true;
    }

    fn step_cel(&mut self, d: i64) {
        self.cel += d;
        if let Some(n) = self.cel_count() {
            self.cel = self.cel.rem_euclid(n as i64);
        }
        self.redraw = true;
    }

    fn cel_count(&self) -> Option<usize> {
        let l = self.loaded.as_ref()?;
        Some(l.template.actions.get(self.action)?.cels.len().max(1))
    }

    /// Bounds of cel 0 of the current action at the origin (isolated framing).
    fn refresh_bounds(&mut self) {
        let (action, costume) = (self.action, self.costume);
        let Some(l) = self.loaded.as_mut() else {
            return;
        };
        let t = &l.template;
        let Ok(parts) = t.pose_with(
            action,
            0,
            &t.costume_variant(costume),
            &t.header.rest_matrix(),
        ) else {
            return;
        };
        l.assets.prepare(&l.file, &parts);
        l.bounds = world_bounds(&l.assets.objects(t, &parts));
    }

    fn step_background(&mut self, d: isize) {
        if let Some(s) = self.stage.as_mut() {
            let n = s.backgrounds.len().max(1) as isize;
            s.selected = (s.selected as isize + d).rem_euclid(n) as usize;
            s.cam = 0;
            s.place = 0;
            self.redraw = true;
        }
    }

    fn step_camera(&mut self, d: isize) {
        if let Some(s) = self.stage.as_mut() {
            let n = s
                .backgrounds
                .get(s.selected)
                .map_or(1, |b| b.cameras.len().max(1)) as isize;
            s.cam = (s.cam as isize + d).rem_euclid(n) as usize;
            s.place = 0;
            self.redraw = true;
        }
    }

    fn on_view(&mut self, e: ViewEvent) {
        match e {
            ViewEvent::DragMove { dx, dy, .. } => {
                if self.in_scene {
                    self.actor_yaw += dx * 0.01;
                } else {
                    self.yaw -= dx * 0.01;
                    self.pitch = (self.pitch + dy * 0.01).clamp(-1.5, 1.5);
                }
                self.redraw = true;
            }
            ViewEvent::Wheel { dy, notch, .. } => {
                let steps = if notch { dy.signum() } else { dy / 40.0 };
                self.zoom = (self.zoom * 1.1f32.powf(steps)).clamp(0.2, 8.0);
                self.redraw = true;
            }
            _ => {}
        }
    }

    fn render(&mut self) {
        let t0 = mm_gui::rune::time::Instant::now();
        // Faithful mode renders the 544×306 stage (scaled up with hard pixels, as 3DMM
        // showed it); truecolor renders at the stage's on-screen size, 2× supersampled.
        let (w, h) = if self.truecolor {
            self.rendered_for = self.stage_px.get();
            fit_stage(self.rendered_for)
        } else {
            STAGE
        };
        let ss = if self.truecolor { 2 } else { 1 };
        let out_scale = 1;
        let opts = if self.truecolor {
            RenderOptions::smooth()
        } else {
            RenderOptions::faithful()
        };
        let in_scene = self.in_scene && self.stage.is_some();
        let (action, cel, costume) = (self.action, self.cel, self.costume);
        let (yaw, pitch, zoom, actor_yaw) = (self.yaw, self.pitch, self.zoom, self.actor_yaw);

        // Background, camera, lights and palette.
        let mut palette = Palette::studio();
        let mut lights = Light::default_rig();
        let mut scene_cam = None;
        let mut place = Vec3::ZERO;
        let mut backdrop = None;
        let mut where_ = String::new();
        if in_scene
            && let Some(s) = self.stage.as_mut()
            && let Some(b) = s.backgrounds.get(s.selected)
            && let Some(c) = b.cameras.get(s.cam)
        {
            palette = b.screen_palette(&Palette::studio());
            lights = Light::from_background(b);
            let mut cam = Camera::from_record(&c.record);
            // Zoom narrows the field of view, like a longer lens on the same spot.
            cam.fov /= zoom.max(0.2);
            scene_cam = Some(cam);
            let places: Vec<Vec3> = std::iter::once(c.record.place)
                .chain(c.record.extra_places.iter().copied())
                .map(|p| p.to_f32())
                .collect();
            place = places[s.place % places.len()];
            where_ = format!(
                "{} · camera {}/{} · spot {}/{}",
                b.name.trim_end_matches(" Background"),
                s.cam + 1,
                b.cameras.len(),
                s.place % places.len() + 1,
                places.len()
            );
            let key = (s.selected, s.cam);
            if s.cached.as_ref().is_none_or(|(k, _)| *k != key) {
                s.cached = b
                    .view(&s.file, s.cam)
                    .ok()
                    .map(|v| (key, Backdrop::from_view(&v)));
            }
            backdrop = s.cached.as_ref().map(|(_, b)| b);
        }

        let mut target = Target::new(w * out_scale * ss, h * out_scale * ss, opts.mode)
            .unwrap_or_else(|| Target::new(1, 1, ColorMode::Indexed).expect("1x1 target"));
        let renderer = Renderer::new(palette, opts);
        let mut stats = None;
        if let Some(l) = self.loaded.as_mut() {
            let t = &l.template;
            let mut root = t.header.rest_matrix();
            if in_scene {
                root = root
                    .then(&math::rotate_y(actor_yaw))
                    .then(&Mat34::translation(place));
            }
            match t.pose_with(action, cel, &t.costume_variant(costume), &root) {
                Ok(parts) => {
                    l.assets.prepare(&l.file, &parts);
                    let objects = l.assets.objects(t, &parts);
                    let camera = scene_cam.unwrap_or_else(|| {
                        let (lo, hi) = l
                            .bounds
                            .or_else(|| world_bounds(&objects))
                            .unwrap_or((Vec3::new(-1.0, -1.0, -1.0), Vec3::new(1.0, 1.0, 1.0)));
                        Camera::framing(lo, hi, yaw, pitch, zoom, 0.7, STAGE_ASPECT)
                    });
                    let scene = SceneDesc {
                        camera,
                        background: backdrop,
                        clear: Clear::Rgba([38, 42, 50, 255]),
                        lights: &lights,
                        objects: &objects,
                    };
                    match renderer.render(&scene, &mut target) {
                        Ok(s) => stats = Some(s),
                        Err(e) => self.status = format!("render: {e}"),
                    }
                }
                Err(e) => self.status = format!("{}: {e}", t.name),
            }
        } else if let Some(b) = backdrop {
            let scene = SceneDesc {
                camera: scene_cam
                    .unwrap_or_else(|| Camera::orbit(Vec3::ZERO, 0.0, 0.0, 5.0, 0.7, STAGE_ASPECT)),
                background: Some(b),
                clear: Clear::Rgba([38, 42, 50, 255]),
                lights: &lights,
                objects: &[],
            };
            if let Err(e) = renderer.render(&scene, &mut target) {
                self.status = format!("render: {e}");
            }
        }
        let img = target.resolve(ss, renderer.palette());
        self.fb.resize(img.width, img.height);
        self.fb.rgba_mut().copy_from_slice(&img.rgba);
        // The view rebuilds after every render anyway (tick returns true).
        let _resized = self.view.present(&mut self.fb);

        let ms = t0.elapsed().as_secs_f64() * 1000.0;
        self.info = match (&self.loaded, stats) {
            (Some(l), Some(st)) => {
                let a = &l.template.actions[self.action.min(l.template.actions.len() - 1)];
                format!(
                    "{} · {} · cel {}/{} · costume {}/{} · {} tris · {}×{} {} · {ms:.1} ms{}{}",
                    l.template.name,
                    a.name,
                    self.cel.rem_euclid(a.cels.len().max(1) as i64) + 1,
                    a.cels.len(),
                    self.costume + 1,
                    self.costume_count(),
                    st.triangles_rasterised,
                    img.width,
                    img.height,
                    if self.truecolor { "truecolor" } else { "8-bit" },
                    if where_.is_empty() { "" } else { " · " },
                    where_
                )
            }
            _ => where_,
        };
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn open_folder_button(theme: &Theme) -> El {
    mm_gui::widgets::button_tx(theme, "open", "Open folder…", |tx| {
        tx.open_folder(
            mm_gui::rune::FileDialogOptions {
                title: "Open 3D Movie Maker content (the CD or its folder)".into(),
                ..Default::default()
            },
            |s: &mut Viewer, r, _| match r {
                Ok(Some(p)) => s.open(&p),
                Ok(None) => {}
                Err(e) => s.status = format!("No dialog: {e}"),
            },
        );
    })
}

impl App for Viewer {
    const TITLE: &'static str = "3DMM actors";
    const SIZE: (f32, f32) = (1400.0, 800.0);
    const APP_ID: &'static str = "3dmm-rs.actor-viewer";

    fn init() -> Self {
        let mut v = Viewer {
            lib: None,
            #[cfg(not(target_arch = "wasm32"))]
            picker: None,
            items: Vec::new(),
            selected: None,
            loaded: None,
            action: 0,
            cel: 0,
            costume: 0,
            playing: false,
            speed: 1.0,
            next_cel_at: 0.0,
            yaw: 0.5,
            pitch: 0.2,
            zoom: 1.0,
            actor_yaw: 0.0,
            truecolor: true,
            in_scene: false,
            stage: None,
            redraw: true,
            fb: Framebuffer::new(STAGE.0, STAGE.1),
            view: FramebufferView::new(),
            status: "Choose the 3D Movie Maker content".into(),
            info: String::new(),
            stage_px: std::cell::Cell::new((0, 0)),
            rendered_for: (0, 0),
            #[cfg(target_arch = "wasm32")]
            web: (mm_web::Content::new(), 0, String::new()),
        };
        #[cfg(not(target_arch = "wasm32"))]
        match content_dir() {
            Some(d) => v.open(&d),
            None => {
                v.picker = Some(mm_gui::content::ContentPicker::new(
                    content_candidates(),
                    String::new(),
                ))
            }
        }
        #[cfg(target_arch = "wasm32")]
        {
            v.status = "Load the content (left)".into();
            v.web.0.start::<Viewer>(|s| &mut s.web.0);
        }
        v
    }

    fn tick(&mut self, t: &mut Ticker) -> bool {
        let now = t.clock();
        #[allow(unused_mut)]
        let mut changed = false;
        #[cfg(target_arch = "wasm32")]
        {
            if self.web.0.generation != self.web.1 {
                self.web.1 = self.web.0.generation;
                if let Some(lib) = self.web.0.lib.clone()
                    && !self.lib.as_ref().is_some_and(|l| Arc::ptr_eq(l, &lib))
                {
                    let name = self.web.0.source.clone();
                    self.open_library(lib, &name);
                }
                changed = true;
            }
            if self.web.0.busy() {
                t.wake_after(std::time::Duration::from_millis(100));
            }
            let status = self.web.0.status();
            if status != self.web.2 {
                self.web.2 = status;
                changed = true;
            }
        }
        if self.playing {
            let period = 1.0 / (CELS_PER_SECOND * self.speed.max(0.05) as f64);
            if now >= self.next_cel_at {
                if self.next_cel_at > 0.0 {
                    self.step_cel(1);
                }
                // Don't try to catch up after a stall: schedule from now.
                self.next_cel_at = now + period;
            }
            t.wake_at(self.next_cel_at);
        }
        // Follow the stage's on-screen size (measured in `view`) for truecolor renders.
        if self.truecolor && self.stage_px.get() != self.rendered_for {
            self.redraw = true;
        }
        t.wake_after(std::time::Duration::from_millis(200));
        if self.redraw {
            self.redraw = false;
            self.render();
            return true;
        }
        changed
    }

    fn key(&mut self, e: &KeyEvent) -> bool {
        // The content picker's path field has the keyboard: no shortcuts while typing.
        #[cfg(not(target_arch = "wasm32"))]
        if self.picker.is_some() {
            return false;
        }
        match &e.key {
            Key::Left => self.step_cel(-1),
            Key::Right => self.step_cel(1),
            Key::Text(s) if s == " " => self.toggle_play(),
            Key::Text(s) if s == "," => self.step_action(-1),
            Key::Text(s) if s == "." => self.step_action(1),
            Key::Text(s) if s.eq_ignore_ascii_case("c") => self.step_costume(1),
            Key::Text(s) if s.eq_ignore_ascii_case("t") => {
                self.truecolor = !self.truecolor;
                self.redraw = true;
            }
            Key::Text(s) if s.eq_ignore_ascii_case("b") => {
                self.in_scene = !self.in_scene;
                self.redraw = true;
            }
            _ => return false,
        }
        true
    }

    fn scenes() -> Scenes<Self> {
        &[
            ("isolated", |s| {
                s.pick("Alexander");
                if let Some(a) = s.action_named("Karate Kick") {
                    s.set_action(a);
                }
                s.cel = 14;
                s.costume = 1;
                s.yaw = 0.6;
                s.redraw = true;
            }),
            ("scene", |s| {
                s.pick("Alexander");
                if let Some(a) = s.action_named("Greet") {
                    s.set_action(a);
                }
                s.cel = 8;
                s.in_scene = true;
                if let Some(st) = s.stage.as_mut() {
                    st.selected = st
                        .backgrounds
                        .iter()
                        .position(|b| b.name.starts_with("HH-Dining"))
                        .unwrap_or(0);
                    st.cam = 1;
                }
                s.redraw = true;
            }),
            ("indexed", |s| {
                s.truecolor = false;
                s.redraw = true;
            }),
        ]
    }

    fn view(&self, cx: &mut Cx<Self>, theme: &Theme) -> El {
        let count = self.items.len();
        let sidebar = col().h_full().gap(8.0);
        #[cfg(target_arch = "wasm32")]
        let sidebar = sidebar.child(self.web.0.view::<Viewer>(theme, |s| &mut s.web.0));
        let sidebar = sidebar
            .child(heading(theme, "Actors & props"))
            .child(list(
                theme,
                "templates",
                count,
                self.selected,
                |s: &Viewer, i| {
                    s.items.get(i).map_or_else(String::new, |it| match it.kind {
                        EntryKind::Prop => format!("{}  · prop", it.name),
                        _ => it.name.clone(),
                    })
                },
                |s: &mut Viewer, i| s.select(i),
            ))
            .child(caption(theme, format!("{count} templates")));

        let n_actions = self.loaded.as_ref().map_or(0, |l| l.template.actions.len());
        let mut panel = col()
            .key("panel")
            .w(250.0)
            .h_full()
            .gap(8.0)
            .child(heading(theme, "Actions"))
            .child(list(
                theme,
                "actions",
                n_actions,
                (n_actions > 0).then_some(self.action),
                |s: &Viewer, i| {
                    s.loaded
                        .as_ref()
                        .and_then(|l| l.template.actions.get(i))
                        .map_or_else(String::new, |a| format!("{}  ({})", a.name, a.cels.len()))
                },
                |s: &mut Viewer, i| s.set_action(i),
            ))
            .child(heading(theme, "Costume"))
            .child(
                row()
                    .gap(6.0)
                    .center_y()
                    .child(button(theme, "cost-prev", "◀", |s: &mut Viewer| {
                        s.step_costume(-1)
                    }))
                    .child(label(
                        theme,
                        format!("{} / {}", self.costume + 1, self.costume_count()),
                    ))
                    .child(button(theme, "cost-next", "▶", |s: &mut Viewer| {
                        s.step_costume(1)
                    })),
            );
        if let Some(st) = &self.stage {
            let bname = st
                .backgrounds
                .get(st.selected)
                .map_or("–".to_string(), |b| {
                    b.name.trim_end_matches(" Background").to_string()
                });
            panel = panel
                .child(heading(theme, "Place in background"))
                .child(toggle_button(
                    theme,
                    "in-scene",
                    "In background",
                    self.in_scene,
                    |s: &mut Viewer| {
                        s.in_scene = !s.in_scene;
                        s.redraw = true;
                    },
                ))
                .child(
                    row()
                        .gap(6.0)
                        .center_y()
                        .child(button(theme, "bk-prev", "◀", |s: &mut Viewer| {
                            s.step_background(-1)
                        }))
                        .child(label(theme, bname))
                        .child(button(theme, "bk-next", "▶", |s: &mut Viewer| {
                            s.step_background(1)
                        })),
                )
                .child(
                    row()
                        .gap(6.0)
                        .center_y()
                        .child(button(theme, "cam-prev", "◀ Cam", |s: &mut Viewer| {
                            s.step_camera(-1)
                        }))
                        .child(button(theme, "cam-next", "Cam ▶", |s: &mut Viewer| {
                            s.step_camera(1)
                        }))
                        .child(button(theme, "spot", "Spot", |s: &mut Viewer| {
                            if let Some(st) = s.stage.as_mut() {
                                st.place += 1;
                                s.redraw = true;
                            }
                        })),
                );
        }

        let controls = toolbar(
            theme,
            [
                toggle_button(
                    theme,
                    "play",
                    if self.playing {
                        "❚❚ Pause"
                    } else {
                        "▶ Play"
                    },
                    self.playing,
                    |s: &mut Viewer| s.toggle_play(),
                ),
                button(theme, "cel-prev", "◀ Cel", |s: &mut Viewer| {
                    s.step_cel(-1)
                }),
                button(theme, "cel-next", "Cel ▶", |s: &mut Viewer| s.step_cel(1)),
                caption(theme, "Speed"),
                slider(
                    theme,
                    "speed",
                    self.speed,
                    0.25,
                    4.0,
                    120.0,
                    |s: &mut Viewer, v| s.speed = v,
                ),
                label(
                    theme,
                    format!(
                        "{:.2}× ({:.1} fps)",
                        self.speed,
                        CELS_PER_SECOND as f32 * self.speed
                    ),
                ),
                toggle_button(
                    theme,
                    "truecolor",
                    "Truecolor",
                    self.truecolor,
                    |s: &mut Viewer| {
                        s.truecolor = !s.truecolor;
                        s.redraw = true;
                    },
                ),
                spacer(),
                #[cfg(not(target_arch = "wasm32"))]
                open_folder_button(theme),
            ],
        );

        if let Some([sw, sh]) = cx.layout_size("stage") {
            let k = cx.env().scale.max(0.01);
            self.stage_px.set(((sw * k) as u32, (sh * k) as u32));
        }
        let stage = self.view.element(
            cx,
            "stage",
            ViewOptions {
                scaling: Scaling::Fit,
                // Nothing is drawn over the stage.
                overlay: true,
                ..Default::default()
            },
            theme.stage,
            |s: &mut Viewer, e| s.on_view(e),
        );

        let status = row()
            .w_full()
            .h(26.0)
            .px(10.0)
            .gap(16.0)
            .center_y()
            .fill(theme.panel)
            .child(caption(theme, self.info.clone()))
            .child(spacer())
            .child(caption(theme, self.status.clone()));

        #[cfg(not(target_arch = "wasm32"))]
        let stage = match &self.picker {
            Some(p) => mm_gui::content::content_picker(
                theme,
                p,
                |s: &mut Viewer| s.picker.get_or_insert_with(Default::default),
                |s: &mut Viewer, path| s.use_content(path),
            ),
            None => stage,
        };
        let main = col()
            .w_full()
            .h_full()
            .child(controls)
            .child(stage)
            .child(status);
        let sidebar = row()
            .w_full()
            .h_full()
            .gap(10.0)
            .child(sidebar.w(210.0))
            .child(panel);
        sidebar_layout(theme, 490.0, sidebar, main)
    }
}

impl Viewer {
    fn toggle_play(&mut self) {
        self.playing = !self.playing;
        self.next_cel_at = 0.0;
    }

    fn pick(&mut self, name: &str) {
        if let Some(i) = self
            .items
            .iter()
            .position(|it| it.name.eq_ignore_ascii_case(name))
        {
            self.select(i);
        }
    }

    fn action_named(&self, name: &str) -> Option<usize> {
        self.loaded.as_ref()?.template.action_by_name(name)
    }
}

fn main() {
    mm_gui::run::<Viewer>();
}
