//! mm-gui demo: a sidebar list, playback controls and a CPU-rendered, animated framebuffer.
//!
//! `cargo run -p gui-demo` opens the window. Drag the view to orbit (left or right button),
//! wheel to zoom, Space to play/pause, arrows to orbit. Headless:
//! `cargo run -p gui-demo -- --snap docs/img/gui-demo.png --at 1.5 --size 1100x700`.

#![forbid(unsafe_code)]

mod raster;

use mm_gui::files::{self, FileRequest};
use mm_gui::widgets::{
    self, caption, heading, label, list, sidebar_layout, slider, spacer, toggle_button, toolbar,
};
use mm_gui::{
    App, Cx, El, Framebuffer, FramebufferView, Key, KeyEvent, Scaling, Scenes, Theme, Ticker,
    ViewEvent, ViewOptions, col, row,
};
use raster::{Camera, Rasterizer};

/// The stage resolution (3DMM's own stage is 544×306 inside a 640×480 window).
const STAGE: (u32, u32) = (320, 200);
const ITEMS: usize = 50;
const NAMES: [&str; 10] = [
    "Bongo", "Dawn", "Glimmer", "Hopper", "Jinx", "Lars", "Mona", "Pip", "Rex", "Zoe",
];

struct Demo {
    selected: Option<usize>,
    playing: bool,
    speed: f32,
    camera: Camera,
    spin: f32,
    scaling: Scaling,
    last_clock: Option<f64>,
    redraw: bool,
    fb: Framebuffer,
    view: FramebufferView,
    raster: Rasterizer,
    status: String,
    fps: FpsCounter,
}

#[derive(Default)]
struct FpsCounter {
    since: f64,
    frames: u32,
    shown: f32,
}

impl Demo {
    fn tint(&self) -> [f32; 3] {
        // Each list item gets its own hue.
        let hue = self.selected.map_or(0.08, |i| i as f32 / ITEMS as f32);
        hsv(hue, 0.65, 1.0)
    }

    /// Draws and presents a frame; true when the shown size changed (the view must rebuild).
    fn render(&mut self) -> bool {
        let (camera, spin, tint) = (self.camera, self.spin, self.tint());
        self.raster.draw(&mut self.fb, camera, spin, tint);
        self.view.present(&mut self.fb)
    }

    fn on_view(&mut self, e: ViewEvent) {
        match e {
            ViewEvent::DragMove { dx, dy, .. } => {
                self.camera.yaw -= dx * 0.01;
                self.camera.pitch = (self.camera.pitch + dy * 0.01).clamp(-1.4, 1.4);
                self.redraw = true;
            }
            ViewEvent::Wheel { dy, .. } => {
                self.camera.distance = (self.camera.distance * (1.0 - dy * 0.002)).clamp(3.0, 20.0);
                self.redraw = true;
            }
            _ => {}
        }
    }
}

impl App for Demo {
    const TITLE: &'static str = "mm-gui demo";
    const SIZE: (f32, f32) = (1100.0, 700.0);
    const APP_ID: &'static str = "3dmm-rs.gui-demo";

    fn init() -> Self {
        Demo {
            selected: Some(3),
            playing: true,
            speed: 1.0,
            camera: Camera {
                yaw: 0.6,
                pitch: 0.35,
                distance: 7.0,
            },
            spin: 0.0,
            scaling: Scaling::Integer,
            last_clock: None,
            redraw: true,
            fb: Framebuffer::new(STAGE.0, STAGE.1),
            view: FramebufferView::new(),
            raster: Rasterizer::default(),
            status: "No file opened".into(),
            fps: FpsCounter::default(),
        }
    }

    fn tick(&mut self, t: &mut Ticker) -> bool {
        let now = t.clock();
        let dt = self.last_clock.map_or(0.0, |last| (now - last).max(0.0)) as f32;
        self.last_clock = Some(now);
        let mut changed = false;
        if self.playing {
            self.spin += dt * self.speed;
            self.redraw = true;
            t.next_frame();
            self.fps.frames += 1;
            if now - self.fps.since >= 0.5 {
                self.fps.shown = self.fps.frames as f32 / (now - self.fps.since) as f32;
                self.fps = FpsCounter {
                    since: now,
                    frames: 0,
                    shown: self.fps.shown,
                };
                changed = true;
            }
        }
        if self.redraw {
            self.redraw = false;
            changed |= self.render();
        }
        changed
    }

    fn key(&mut self, e: &KeyEvent) -> bool {
        match &e.key {
            Key::Text(s) if s == " " => self.playing = !self.playing,
            Key::Left => self.camera.yaw += 0.1,
            Key::Right => self.camera.yaw -= 0.1,
            Key::Up => self.camera.pitch = (self.camera.pitch + 0.1).min(1.4),
            Key::Down => self.camera.pitch = (self.camera.pitch - 0.1).max(-1.4),
            _ => return false,
        }
        self.redraw = true;
        true
    }

    fn scenes() -> Scenes<Self> {
        &[
            ("paused", |s| s.playing = false),
            ("fit", |s| s.scaling = Scaling::Fit),
        ]
    }

    fn view(&self, cx: &mut Cx<Self>, theme: &Theme) -> El {
        let sidebar = col()
            .w_full()
            .h_full()
            .gap(8.0)
            .child(heading(theme, "Actors"))
            .child(list(
                theme,
                "actors",
                ITEMS,
                self.selected,
                |_: &Demo, i| format!("{:02}  {}", i + 1, NAMES[i % NAMES.len()]),
                |s: &mut Demo, i| {
                    s.selected = Some(i);
                    s.redraw = true;
                },
            ))
            .child(caption(theme, format!("{} items", ITEMS)));

        let controls = toolbar(
            theme,
            [
                toggle_button(
                    theme,
                    "play",
                    if self.playing { "Pause" } else { "Play" },
                    self.playing,
                    |s: &mut Demo| s.playing = !s.playing,
                ),
                label(theme, "Speed"),
                slider(
                    theme,
                    "speed",
                    self.speed,
                    0.0,
                    3.0,
                    160.0,
                    |s: &mut Demo, v| s.speed = v,
                ),
                caption(theme, format!("{:.2}×", self.speed)),
                toggle_button(
                    theme,
                    "scaling",
                    "Integer scale",
                    self.scaling == Scaling::Integer,
                    |s: &mut Demo| {
                        s.scaling = if s.scaling == Scaling::Integer {
                            Scaling::Fit
                        } else {
                            Scaling::Integer
                        }
                    },
                ),
                spacer(),
                files::open_file_button(
                    theme,
                    "open",
                    "Open…",
                    FileRequest::new("Open a movie")
                        .filter("3D Movie Maker movies", &["3mm", "vmm"]),
                    |s: &mut Demo, r| {
                        s.status = match r {
                            Ok(Some(f)) => format!("Read {} ({} bytes)", f.name, f.bytes.len()),
                            Ok(None) => "Cancelled".into(),
                            Err(e) => format!("Open failed: {e}"),
                        }
                    },
                ),
            ],
        );

        let stage = self.view.element(
            cx,
            "stage",
            ViewOptions {
                scaling: self.scaling,
                ..Default::default()
            },
            theme.stage,
            |s: &mut Demo, e| s.on_view(e),
        );

        let (sw, sh) = self.view.size();
        let status = row()
            .w_full()
            .h(26.0)
            .px(10.0)
            .gap(16.0)
            .center_y()
            .fill(theme.panel)
            .child(caption(theme, format!("{sw}×{sh} CPU framebuffer")))
            .child(caption(theme, format!("{:.0} fps", self.fps.shown)))
            .child(caption(
                theme,
                format!(
                    "yaw {:.2} pitch {:.2} dist {:.1}",
                    self.camera.yaw, self.camera.pitch, self.camera.distance
                ),
            ))
            .child(widgets::spacer())
            .child(caption(theme, self.status.clone()));

        let main = col()
            .w_full()
            .h_full()
            .child(controls)
            .child(stage)
            .child(status);
        sidebar_layout(theme, 220.0, sidebar, main)
    }
}

fn hsv(h: f32, s: f32, v: f32) -> [f32; 3] {
    let h6 = (h.fract() * 6.0).max(0.0);
    let i = h6.floor() as i32;
    let f = h6 - i as f32;
    let (p, q, t) = (v * (1.0 - s), v * (1.0 - s * f), v * (1.0 - s * (1.0 - f)));
    match i % 6 {
        0 => [v, t, p],
        1 => [q, v, p],
        2 => [p, v, t],
        3 => [p, q, v],
        4 => [t, p, v],
        _ => [v, p, q],
    }
}

fn main() {
    mm_gui::run::<Demo>();
}
