//! Background viewer: lists every background of a `bkgds.3cn`, shows each camera's
//! pre-rendered picture (or its depth buffer) with the right palette, and the palette itself.
//!
//! The file comes from `MM_BKGD_FILE`, else the content's `bkgds.3cn` (found as every app
//! finds it, `mm_content::locate`; a first-run picker asks for it), or the Open button.
//! In a browser the site's original `bkgds.3cn` (30 MB) is downloaded, and cached, when
//! "Load original backgrounds" is pressed; at start only when it is cached already (or
//! the page asks, `?content=original`).
//! Keys: Left/Right camera, Up/Down background (when the list isn't focused), D depth,
//! P palette. Headless: `bkgd-viewer --snap docs/img/bkgd-viewer.png --size 1200x720`.

#![forbid(unsafe_code)]
// Release builds on Windows are GUI-subsystem programs: no console window opens with them.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(not(target_arch = "wasm32"))]
use std::path::Path;
use std::path::PathBuf;

use mm_bkgd::Background;
use mm_chunky::ChunkyFile;
use mm_gui::files::{self, FileRequest};
use mm_gui::widgets::{
    self, button, caption, heading, label, list, sidebar_layout, spacer, toggle_button, toolbar,
};
use mm_gui::{
    App, Cx, El, Framebuffer, FramebufferView, Key, KeyEvent, Scaling, Scenes, Theme, Ticker,
    ViewOptions, col, el, row,
};
use mm_image::Palette;

struct Viewer {
    file: Option<std::sync::Arc<ChunkyFile>>,
    /// The first-run content picker, while there is nothing to show (desktop).
    #[cfg(not(target_arch = "wasm32"))]
    picker: Option<mm_gui::content::ContentPicker>,
    path: Option<PathBuf>,
    backgrounds: Vec<Background>,
    selected: Option<usize>,
    cam: usize,
    depth: bool,
    show_palette: bool,
    redraw: bool,
    fb: Framebuffer,
    view: FramebufferView,
    pal_fb: Framebuffer,
    pal_view: FramebufferView,
    status: String,
    /// The download of the site's `bkgds.3cn`, while it runs.
    #[cfg(target_arch = "wasm32")]
    download: Option<mm_gui::web::Progress>,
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
    /// The backgrounds of the content at `path` (a folder or an ISO image).
    #[cfg(not(target_arch = "wasm32"))]
    fn load_content(&mut self, path: &Path) -> Result<(), String> {
        let lib = mm_content::Library::open_path(path).map_err(|e| e.to_string())?;
        let f = lib
            .default_product()
            .ok_or("no 3D Movie Maker product")?
            .file("bkgds.3cn")
            .map_err(|e| format!("bkgds.3cn: {e}"))?;
        let b = Background::load_all(&f).map_err(|e| e.to_string())?;
        self.status = format!("{}: {} backgrounds", path.display(), b.len());
        self.selected = (!b.is_empty()).then_some(0);
        self.file = Some(f);
        self.backgrounds = b;
        self.path = None;
        self.cam = 0;
        self.picker = None;
        self.redraw = true;
        Ok(())
    }

    /// The picker's choice: open it and, if it worked, remember it.
    #[cfg(not(target_arch = "wasm32"))]
    fn use_content(&mut self, path: PathBuf) {
        match self.load_content(&path) {
            Ok(()) => match mm_content::locate::Settings::remember_content(&path) {
                Ok(f) => self.status += &format!(" (remembered in {})", f.display()),
                Err(e) => self.status += &format!(" (not remembered: {e})"),
            },
            Err(e) => {
                if let Some(p) = self.picker.as_mut() {
                    p.error = format!(
                        "{}: {e}. Choose the CD's drive, the .iso file, or the 3D Movie Maker \
                         folder (it holds BKGDS.3CN).",
                        path.display()
                    );
                }
            }
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn load(&mut self, path: &Path) {
        let name = path.file_name().map_or_else(
            || path.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
        match std::fs::read(path) {
            Ok(bytes) => self.load_bytes(name, Some(path.to_path_buf()), bytes),
            Err(e) => self.status = format!("{}: {e}", path.display()),
        }
    }

    fn load_bytes(&mut self, name: String, path: Option<PathBuf>, bytes: Vec<u8>) {
        let loaded = ChunkyFile::from_bytes(bytes)
            .map_err(|e| e.to_string())
            .and_then(|f| {
                Background::load_all(&f)
                    .map(|b| (f, b))
                    .map_err(|e| e.to_string())
            });
        match loaded {
            Ok((f, b)) => {
                self.status = format!("{name}: {} backgrounds", b.len());
                self.selected = (!b.is_empty()).then_some(0);
                self.file = Some(std::sync::Arc::new(f));
                self.backgrounds = b;
                self.path = path;
                #[cfg(not(target_arch = "wasm32"))]
                {
                    self.picker = None;
                }
                self.cam = 0;
            }
            Err(e) => self.status = format!("{name}: {e}"),
        }
        self.redraw = true;
    }

    /// Download the site's `bkgds.3cn` (or take it from the browser's cache).
    #[cfg(target_arch = "wasm32")]
    fn download_original(&mut self) {
        if self.download.is_some() {
            return;
        }
        let progress = mm_gui::web::Progress::new();
        self.download = Some(progress.clone());
        mm_web::fetch_content_file::<Viewer>("bkgds.3cn", progress, |s, r| {
            s.download = None;
            match r {
                Ok((name, bytes)) => s.load_bytes(name, None, bytes),
                Err(e) => s.status = format!("{e} (Open… a bkgds.3cn instead)"),
            }
        });
    }

    fn current(&self) -> Option<&Background> {
        self.backgrounds.get(self.selected?)
    }

    fn select(&mut self, i: usize) {
        if self.selected != Some(i) {
            self.selected = Some(i);
            self.cam = 0;
            self.redraw = true;
        }
    }

    fn step_cam(&mut self, d: isize) {
        if let Some(n) = self.current().map(|b| b.cameras.len()).filter(|&n| n > 0) {
            self.cam = (self.cam as isize + d).rem_euclid(n as isize) as usize;
            self.redraw = true;
        }
    }

    fn step_bkgd(&mut self, d: isize) {
        let n = self.backgrounds.len();
        if n > 0 {
            let i = self
                .selected
                .map_or(0, |i| (i as isize + d).rem_euclid(n as isize) as usize);
            self.select(i);
        }
    }

    fn palette(&self) -> Palette {
        self.current()
            .map_or_else(Palette::studio, |b| b.screen_palette(&Palette::studio()))
    }

    fn render(&mut self) {
        let pal = self.palette();
        let shown = match (self.file.as_ref(), self.current()) {
            (Some(f), Some(b)) => match b.view(f, self.cam) {
                Ok(v) => {
                    if self.depth {
                        let g = v.depth_gray();
                        match self.fb.try_resize(g.width, g.height) {
                            Ok(()) => {
                                for (px, &l) in self.fb.pixels_mut().iter_mut().zip(&g.luma) {
                                    *px = [l, l, l, 255];
                                }
                                true
                            }
                            Err(e) => {
                                self.status = e.to_string();
                                false
                            }
                        }
                    } else {
                        let img = v.rgba(&pal);
                        match Framebuffer::from_rgba(img.width, img.height, img.rgba) {
                            Ok(fb) => {
                                self.fb = fb;
                                true
                            }
                            Err(e) => {
                                self.status = e.to_string();
                                false
                            }
                        }
                    }
                }
                Err(e) => {
                    self.status = e.to_string();
                    false
                }
            },
            _ => false,
        };
        if !shown {
            self.fb.resize(544, 306);
            self.fb.clear([0, 0, 0, 255]);
        }
        self.view.present(&mut self.fb);

        // 16×16 palette swatch, 6 px per entry
        let cell = 6;
        self.pal_fb.resize(16 * cell, 16 * cell);
        for y in 0..16 * cell {
            for x in 0..16 * cell {
                let [r, g, b] = pal.get(((y / cell) * 16 + x / cell) as u8);
                self.pal_fb.put(x as i32, y as i32, [r, g, b, 255]);
            }
        }
        self.pal_view.present(&mut self.pal_fb);
    }

    fn camera_summary(&self) -> String {
        let Some(b) = self.current() else {
            return "No background".into();
        };
        let Some(c) = b.cameras.get(self.cam) else {
            return b.name.clone();
        };
        let p = c.record.position();
        format!(
            "{} · {} · pos ({:.0}, {:.0}, {:.0}) · fov {:.1}° · {} light{}",
            b.name,
            c.id,
            p.x,
            p.y,
            p.z,
            c.record.fov.to_degrees(),
            b.lights.len(),
            if b.lights.len() == 1 { "" } else { "s" }
        )
    }
}

impl App for Viewer {
    const TITLE: &'static str = "3DMM backgrounds";
    const SIZE: (f32, f32) = (1200.0, 720.0);
    const APP_ID: &'static str = "3dmm-rs.bkgd-viewer";

    fn init() -> Self {
        let mut v = Viewer {
            file: None,
            #[cfg(not(target_arch = "wasm32"))]
            picker: None,
            path: None,
            backgrounds: Vec::new(),
            selected: None,
            cam: 0,
            depth: false,
            show_palette: true,
            redraw: true,
            fb: Framebuffer::new(544, 306),
            view: FramebufferView::new(),
            pal_fb: Framebuffer::new(96, 96),
            pal_view: FramebufferView::new(),
            status: "Choose the 3D Movie Maker content, or Open… a bkgds.3cn".into(),
            #[cfg(target_arch = "wasm32")]
            download: None,
        };
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(p) = std::env::var_os("MM_BKGD_FILE") {
            v.load(Path::new(&p));
        } else {
            let found = mm_content::locate::locate_known(&[]).map_err(|_| String::new());
            if let Err(e) = found.and_then(|l| v.load_content(&l.path)) {
                v.picker = Some(mm_gui::content::ContentPicker::new(content_candidates(), e));
            }
        }
        #[cfg(target_arch = "wasm32")]
        {
            v.status = "Load the original backgrounds (30 MB), or Open… a bkgds.3cn".into();
            let asked = mm_gui::web::query("content").is_some_and(|c| c == "original");
            mm_gui::web::spawn::<Viewer, _, _>(async move {
                let cached = mm_web::content_file_cached("bkgds.3cn").await;
                move |s: &mut Viewer| {
                    if (cached || asked) && s.file.is_none() {
                        s.download_original();
                    }
                }
            });
        }
        v
    }

    fn tick(&mut self, _t: &mut Ticker) -> bool {
        #[cfg(target_arch = "wasm32")]
        if let Some(p) = &self.download {
            let (done, total) = p.get();
            self.status = format!(
                "Downloading the original backgrounds (bkgds.3cn): {} of {}",
                mm_web::mb(done),
                mm_web::mb(total)
            );
            _t.wake_after(std::time::Duration::from_millis(100));
            if !self.redraw {
                return true;
            }
        }
        if self.redraw {
            self.redraw = false;
            self.render();
            return true;
        }
        false
    }

    fn key(&mut self, e: &KeyEvent) -> bool {
        // The content picker's path field has the keyboard: no shortcuts while typing.
        #[cfg(not(target_arch = "wasm32"))]
        if self.picker.is_some() {
            return false;
        }
        match &e.key {
            Key::Left => self.step_cam(-1),
            Key::Right => self.step_cam(1),
            Key::Up => self.step_bkgd(-1),
            Key::Down => self.step_bkgd(1),
            Key::Text(s) if s.eq_ignore_ascii_case("d") => {
                self.depth = !self.depth;
                self.redraw = true;
            }
            Key::Text(s) if s.eq_ignore_ascii_case("p") => self.show_palette = !self.show_palette,
            _ => return false,
        }
        true
    }

    fn scenes() -> Scenes<Self> {
        &[
            ("depth", |s| {
                s.depth = true;
                s.redraw = true;
            }),
            ("interior", |s| {
                s.select(7.min(s.backgrounds.len().saturating_sub(1)));
                s.step_cam(5);
            }),
            ("nopalette", |s| s.show_palette = false),
        ]
    }

    fn view(&self, cx: &mut Cx<Self>, theme: &Theme) -> El {
        let count = self.backgrounds.len();
        let mut sidebar = col()
            .w_full()
            .h_full()
            .gap(8.0)
            .child(heading(theme, "Backgrounds"))
            .child(list(
                theme,
                "backgrounds",
                count,
                self.selected,
                |s: &Viewer, i| {
                    s.backgrounds.get(i).map_or_else(String::new, |b| {
                        let name = b.name.trim_end_matches(" Background");
                        format!("{name}  ({})", b.cameras.len())
                    })
                },
                |s: &mut Viewer, i| s.select(i),
            ))
            .child(caption(
                theme,
                format!(
                    "{count} backgrounds, {} views",
                    self.backgrounds
                        .iter()
                        .map(|b| b.cameras.len())
                        .sum::<usize>()
                ),
            ));
        if self.show_palette {
            let base = self.current().map_or(0, |b| b.header.index_base);
            sidebar = sidebar
                .child(heading(theme, "Palette"))
                .child(
                    el().key("palette-box")
                        .w_full()
                        .h(200.0)
                        .child(self.pal_view.element(
                            cx,
                            "palette",
                            ViewOptions::default(),
                            theme.panel,
                            |_: &mut Viewer, _| {},
                        )),
                )
                .child(caption(theme, format!("GLCR overlay from index {base}")));
        }

        let ncam = self.current().map_or(0, |b| b.cameras.len());
        let controls = toolbar(
            theme,
            [
                button(theme, "prev", "◀ Camera", |s: &mut Viewer| s.step_cam(-1)),
                label(
                    theme,
                    if ncam > 0 {
                        format!("{} / {ncam}", self.cam + 1)
                    } else {
                        "– / –".into()
                    },
                ),
                button(theme, "next", "Camera ▶", |s: &mut Viewer| s.step_cam(1)),
                toggle_button(theme, "depth", "Depth", self.depth, |s: &mut Viewer| {
                    s.depth = !s.depth;
                    s.redraw = true;
                }),
                toggle_button(
                    theme,
                    "palette-toggle",
                    "Palette",
                    self.show_palette,
                    |s: &mut Viewer| s.show_palette = !s.show_palette,
                ),
                spacer(),
                #[cfg(target_arch = "wasm32")]
                button(
                    theme,
                    "original",
                    "Load original backgrounds",
                    |s: &mut Viewer| s.download_original(),
                ),
                files::open_file_button(
                    theme,
                    "open",
                    "Open…",
                    FileRequest::new("Open backgrounds").filter("3DMM content", &["3cn", "chk"]),
                    |s: &mut Viewer, r| match r {
                        Ok(Some(f)) => {
                            s.load_bytes(f.name, f.path, f.bytes);
                            s.redraw = true;
                        }
                        Ok(None) => {}
                        Err(e) => s.status = format!("Open failed: {e}"),
                    },
                ),
            ],
        );

        let stage = self.view.element(
            cx,
            "stage",
            ViewOptions {
                scaling: Scaling::Integer,
                ..Default::default()
            },
            theme.stage,
            |_: &mut Viewer, _| {},
        );

        let status = row()
            .w_full()
            .h(26.0)
            .px(10.0)
            .gap(16.0)
            .center_y()
            .fill(theme.panel)
            .child(caption(theme, self.camera_summary()))
            .child(widgets::spacer())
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
        sidebar_layout(theme, 260.0, sidebar, main)
    }
}

fn main() {
    mm_gui::run::<Viewer>();
}
