//! The framebuffer view: shows a CPU-rendered [`Framebuffer`] inside the UI, scaled, and turns
//! pointer drags and wheel turns over it into [`ViewEvent`]s.
//!
//! Rune mechanism: a [`rune::Pixels`] handle drawn with [`El::pixels`]. Handing a new frame to
//! the handle (`Pixels::replace`) wakes only the windows that show it and re-uploads the texels;
//! the view function does not re-run. See docs/rune.md.

use std::cell::Cell;
use std::rc::Rc;

use rune::{Cx, Drag, El, ImageFilter, Phase, Pixels, PointerButton, WheelEvent, el};

use crate::Framebuffer;

/// How the framebuffer is scaled into the space the layout gives it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Scaling {
    /// The largest whole multiple of the framebuffer's size (in device pixels) that fits,
    /// centred, so every source pixel becomes an exact k×k block. Falls back to [`Self::Fit`]
    /// when even 1× doesn't fit.
    #[default]
    Integer,
    /// The largest size that fits while keeping the aspect ratio (letterboxed).
    Fit,
    /// Fill the whole space, ignoring the aspect ratio.
    Stretch,
}

/// Texel sampling when the drawn size differs from the source.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Filter {
    /// Hard pixel edges (nearest neighbour), as the original 3DMM showed its 640×480 stage.
    #[default]
    Nearest,
    /// Bilinear.
    Linear,
}

/// Which mouse button drives a drag.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
}

/// Modifier keys held during an event.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Modifiers {
    pub shift: bool,
    /// Ctrl off macOS, ⌘ on macOS.
    pub command: bool,
    pub alt: bool,
}

/// Input over a framebuffer view. Positions are in framebuffer pixels (may lie outside it
/// during a drag); deltas are in UI points (logical pixels) so camera speed doesn't depend on
/// the zoom factor.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ViewEvent {
    DragStart {
        button: MouseButton,
        x: f32,
        y: f32,
    },
    /// `dx`/`dy`: movement since the previous `DragStart`/`DragMove`.
    DragMove {
        button: MouseButton,
        x: f32,
        y: f32,
        dx: f32,
        dy: f32,
    },
    /// `cancelled`: the gesture was taken away (Escape, focus loss) rather than released.
    DragEnd {
        button: MouseButton,
        cancelled: bool,
    },
    /// Scroll wheel / trackpad. Positive `dy` means the content should move down (wheel
    /// turned towards the user on a "natural" setup); `notch` marks a stepped mouse wheel.
    Wheel {
        x: f32,
        y: f32,
        dx: f32,
        dy: f32,
        notch: bool,
        mods: Modifiers,
    },
}

/// When and with which modifier keys a [`ViewEvent`] happened
/// ([`FramebufferView::element_with`]).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ViewInput {
    /// The window's clock in seconds (the one [`crate::Ticker::clock`] reads; stepped
    /// virtually in headless runs).
    pub time: f64,
    /// The modifier keys held.
    pub mods: Modifiers,
}

/// Display options for [`FramebufferView::element`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ViewOptions {
    pub scaling: Scaling,
    pub filter: Filter,
    /// On the web, while Rune draws the page on its CPU canvas (the browser has neither
    /// WebGPU nor WebGL2 on a GPU), show the frames in a canvas of their own laid over the
    /// view and scaled by the browser, instead of having Rune repaint every scaled pixel of
    /// each frame in wasm (tens of milliseconds a frame for a large view). For views with
    /// nothing drawn over the image: the overlay covers whatever Rune draws there. Ignored
    /// elsewhere.
    pub overlay: bool,
    /// Keys of elements drawn over the view (a menu, controls laid over a full-screen
    /// stage): the overlay leaves their places uncovered, so they show. Rune draws the view
    /// empty under them, so they should be opaque. Elements not in the window are skipped.
    pub covers: &'static [&'static str],
}

/// Owns the GPU-facing image handle for one framebuffer view. Keep it in app state; it is
/// cheap to clone (all clones show the same image).
#[derive(Clone, Default)]
pub struct FramebufferView {
    pixels: Pixels,
    frames: u64,
    /// Drag travel already reported in the current gesture of each button (left, right,
    /// middle). Lives here, not in the handler closure, because the view (and so the closure)
    /// is rebuilt after every drag event.
    drag_reported: Rc<[Cell<(f32, f32)>; 3]>,
    /// The web overlay ([`ViewOptions::overlay`]).
    overlay: Rc<Overlay>,
}

/// The state of a view's web overlay, shared by its clones.
#[derive(Default)]
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
struct Overlay {
    /// The overlay's id in `web.js`, 0 before it is first needed.
    id: Cell<u32>,
    /// The last element allowed an overlay ...
    wanted: Cell<bool>,
    /// ... and was built to use one (no image drawn by Rune).
    active: Cell<bool>,
    /// Frames presented by the view and its clones ...
    frame: Cell<u64>,
    /// ... and `frame` when the overlay was last given the shown one.
    put: Cell<u64>,
}

#[cfg(target_arch = "wasm32")]
impl Drop for Overlay {
    fn drop(&mut self) {
        if self.id.get() != 0 {
            crate::web::overlay_remove(self.id.get());
        }
    }
}

#[cfg(target_arch = "wasm32")]
impl Overlay {
    fn id(&self) -> u32 {
        thread_local! {
            static NEXT: Cell<u32> = const { Cell::new(1) };
        }
        if self.id.get() == 0 {
            self.id.set(NEXT.with(|n| n.replace(n.get() + 1)));
        }
        self.id.get()
    }
}

fn button_slot(b: MouseButton) -> usize {
    match b {
        MouseButton::Left => 0,
        MouseButton::Right => 1,
        MouseButton::Middle => 2,
    }
}

/// A position in points over an image drawn `w`×`h` points large, in pixels of a `fw`×`fh`
/// framebuffer. Without a drawn size it maps 1:1.
fn to_fb_pixels(x: f32, y: f32, (w, h): (f32, f32), (fw, fh): (u32, u32)) -> (f32, f32) {
    if w > 0.0 && h > 0.0 {
        (x * fw as f32 / w, y * fh as f32 / h)
    } else {
        (x, y)
    }
}

impl FramebufferView {
    pub fn new() -> Self {
        Self::default()
    }

    /// Shows `fb` from the next drawn frame, without copying it: the buffer's `Vec` moves into
    /// the view and `fb` receives the previously shown frame's `Vec` back (resized if the
    /// size changed, or freshly allocated on the first frames), so a render loop that redraws
    /// every pixel each frame reuses two allocations forever. **The contents of `fb` after
    /// this call are an older frame, not the one just shown.** Use [`Self::present_copy`] for
    /// renderers that draw incrementally.
    ///
    /// Returns true when the shown size changed. The layout of [`Self::element`] depends on
    /// the size, so return true from [`crate::App::tick`] then (a same-size frame needs no
    /// view rebuild: the image updates by itself).
    pub fn present(&mut self, fb: &mut Framebuffer) -> bool {
        let before = self.size();
        // Framebuffer keeps rgba.len() == width * height * 4, which is what Pixels::replace
        // asserts; the buffer handed back is fitted to the size again.
        let (w, h) = fb.size();
        let shown = fb.swap_rgba(Vec::new());
        let recycled = self.pixels.replace(w, h, shown);
        fb.swap_rgba(recycled);
        self.frames += 1;
        let switch = self.update_overlay();
        before != (w, h) || switch
    }

    /// After a new frame: gives it to the web overlay when one shows the frames. Returns
    /// true when the view should be rebuilt to start or stop using the overlay (Rune went
    /// to or from its CPU canvas).
    fn update_overlay(&self) -> bool {
        #[cfg(target_arch = "wasm32")]
        {
            let o = &self.overlay;
            o.frame.set(o.frame.get() + 1);
            if !o.wanted.get() {
                return false;
            }
            let cpu = crate::web::cpu_canvas();
            if cpu && o.active.get() {
                self.put_overlay();
            }
            cpu != o.active.get()
        }
        #[cfg(not(target_arch = "wasm32"))]
        false
    }

    #[cfg(target_arch = "wasm32")]
    fn put_overlay(&self) {
        let o = &self.overlay;
        if o.put.get() != o.frame.get() {
            o.put.set(o.frame.get());
            self.pixels
                .with_rgba(|w, h, rgba| crate::web::overlay_put(o.id(), w, h, rgba));
        }
    }

    /// Shows a copy of `fb` (one `memcpy` of the frame plus the upload). Returns true when the
    /// shown size changed, as [`Self::present`] does.
    pub fn present_copy(&mut self, fb: &Framebuffer) -> bool {
        let before = self.size();
        self.pixels.set(fb.width(), fb.height(), fb.rgba().to_vec());
        self.frames += 1;
        let switch = self.update_overlay();
        before != fb.size() || switch
    }

    /// Size of the frame currently shown, `(0, 0)` before the first present.
    pub fn size(&self) -> (u32, u32) {
        self.pixels.size()
    }

    /// How many frames have been presented.
    pub fn frames_presented(&self) -> u64 {
        self.frames
    }

    /// Calls `f` with the frame currently shown (no copy), e.g. to save a screenshot.
    pub fn with_shown<R>(&self, f: impl FnOnce(u32, u32, &[u8]) -> R) -> Option<R> {
        self.pixels.with_rgba(f)
    }

    /// The view element: fills the space its parent gives it (it grows), paints `background`
    /// around the image and routes input over the image to `on_event`. `key` must be unique in
    /// the window; it is how the view learns the space it was given last frame (the image
    /// itself is keyed `"{key}-image"`).
    ///
    /// Event positions are computed when the event arrives, from the size of the frame shown
    /// then and the image's laid-out size, so they stay right even if a frame of a new size
    /// was presented since the view was built.
    pub fn element<S: 'static>(
        &self,
        cx: &mut Cx<S>,
        key: &str,
        options: ViewOptions,
        background: rune::Color,
        on_event: impl Fn(&mut S, ViewEvent) + 'static,
    ) -> El {
        self.element_with(cx, key, options, background, move |s: &mut S, e, _| {
            on_event(s, e)
        })
    }

    /// [`Self::element`], with the time and modifier keys of each event.
    pub fn element_with<S: 'static>(
        &self,
        cx: &mut Cx<S>,
        key: &str,
        options: ViewOptions,
        background: rune::Color,
        on_event: impl Fn(&mut S, ViewEvent, ViewInput) + 'static,
    ) -> El {
        let (fw, fh) = self.size();
        // No minimum size: the image is sized from the space the view had last frame, and
        // must not hold the view at that size when the space shrinks (leaving full screen,
        // a smaller window), or the view never learns it has less.
        let outer = el()
            .key(key)
            .grow(1.0)
            .w_full()
            .h_full()
            .min_w(0.0)
            .min_h(0.0)
            .fill(background)
            .center();
        if fw == 0 || fh == 0 {
            return outer;
        }
        let scale = cx.env().scale.max(0.01);
        let (iw, ih) = match cx.layout_size(key) {
            Some([w, h]) if w > 0.0 && h > 0.0 => {
                image_size(options.scaling, (fw, fh), (w, h), scale)
            }
            // First frame: nothing laid out yet. Fill the width at the image's aspect ratio.
            _ => (0.0, 0.0),
        };
        let image_key = format!("{key}-image");
        // The image's own laid-out size: what wheel positions are relative to. Reading it here
        // also rebuilds the view when it changes.
        let drawn = cx
            .layout_size(&image_key)
            .filter(|&[w, h]| w > 0.0 && h > 0.0)
            .map(|[w, h]| (w, h))
            .unwrap_or((iw, ih));
        // The web overlay instead of Rune's image while Rune draws on the CPU.
        #[cfg(target_arch = "wasm32")]
        let overlaid = options.overlay && crate::web::cpu_canvas();
        #[cfg(not(target_arch = "wasm32"))]
        let overlaid = false;
        self.overlay.wanted.set(options.overlay);
        self.overlay.active.set(overlaid);
        #[cfg(target_arch = "wasm32")]
        if overlaid {
            // Where the image was laid out last (reading it rebuilds the view when it moves).
            if let Some(rect) = cx.window_layout(&image_key) {
                let covers: Vec<[f32; 4]> = options
                    .covers
                    .iter()
                    .filter_map(|k| cx.window_layout(k))
                    .collect();
                let holes = disjoint_holes(rect, &covers);
                crate::web::overlay_place(
                    self.overlay.id(),
                    rect,
                    options.filter == Filter::Linear,
                    &holes,
                );
                self.put_overlay();
            }
        }
        let mut image = el().key(&image_key);
        if !overlaid {
            image = image.pixels(&self.pixels);
        }
        image = if iw > 0.0 {
            image.size(iw, ih)
        } else {
            image.aspect_fit(fw as f32 / fh as f32)
        };
        image = match options.filter {
            Filter::Nearest => image.image_filter(ImageFilter::Nearest),
            Filter::Linear => image.image_filter(ImageFilter::Linear),
        };

        let on_event = Rc::new(on_event);
        let (drag_pixels, wheel_pixels) = (self.pixels.clone(), self.pixels.clone());
        let last = self.drag_reported.clone();
        let drag_event = on_event.clone();
        image = image
            .pointer_buttons([
                PointerButton::Primary,
                PointerButton::Secondary,
                PointerButton::Middle,
            ])
            .cursor(rune::Cursor::Grab)
            .on_drag(move |s: &mut S, d: &mut Drag, tx| {
                let m = tx.mods();
                let input = ViewInput {
                    time: tx.clock(),
                    mods: Modifiers {
                        shift: m.shift,
                        command: m.cmd,
                        alt: m.alt,
                    },
                };
                let drag_event = |s: &mut S, e: ViewEvent| drag_event(s, e, input);
                let button = match tx.button() {
                    PointerButton::Secondary => MouseButton::Right,
                    PointerButton::Middle => MouseButton::Middle,
                    _ => MouseButton::Left,
                };
                let size = if d.w > 0.0 && d.h > 0.0 {
                    (d.w, d.h)
                } else {
                    drawn
                };
                let (x, y) = to_fb_pixels(d.x, d.y, size, drag_pixels.size());
                let last = &last[button_slot(button)];
                match d.phase {
                    Phase::Down => {
                        last.set((0.0, 0.0));
                        drag_event(s, ViewEvent::DragStart { button, x, y });
                    }
                    Phase::Move => {
                        let (lx, ly) = last.replace((d.dx, d.dy));
                        let (dx, dy) = (d.dx - lx, d.dy - ly);
                        if dx != 0.0 || dy != 0.0 {
                            drag_event(
                                s,
                                ViewEvent::DragMove {
                                    button,
                                    x,
                                    y,
                                    dx,
                                    dy,
                                },
                            );
                        }
                    }
                    Phase::Up => drag_event(
                        s,
                        ViewEvent::DragEnd {
                            button,
                            cancelled: d.cancelled(),
                        },
                    ),
                }
            })
            .on_wheel(move |s: &mut S, e: WheelEvent, tx| {
                let input = ViewInput {
                    time: tx.clock(),
                    mods: Modifiers {
                        shift: e.mods.shift,
                        command: e.mods.cmd,
                        alt: e.mods.alt,
                    },
                };
                let (x, y) = to_fb_pixels(e.x, e.y, drawn, wheel_pixels.size());
                let mods = input.mods;
                on_event(
                    s,
                    ViewEvent::Wheel {
                        x,
                        y,
                        dx: e.dx,
                        dy: e.dy,
                        notch: e.notch,
                        mods,
                    },
                    input,
                );
                true
            });
        outer.child(image)
    }
}

/// The drawn image size in points for a framebuffer of `fb` pixels in a `space` of points at
/// `scale` device pixels per point.
pub fn image_size(scaling: Scaling, fb: (u32, u32), space: (f32, f32), scale: f32) -> (f32, f32) {
    let (fw, fh) = (fb.0 as f32, fb.1 as f32);
    let (sw, sh) = space;
    let fit = || {
        let k = (sw / fw).min(sh / fh);
        (fw * k, fh * k)
    };
    match scaling {
        Scaling::Stretch => (sw, sh),
        Scaling::Fit => fit(),
        Scaling::Integer => {
            // Whole device pixels per source pixel. Snap the available device pixels down so a
            // float error (e.g. 1279.9999) can't lose a whole step.
            let k = ((sw * scale + 0.01) / fw)
                .min((sh * scale + 0.01) / fh)
                .floor();
            if k >= 1.0 {
                (fw * k / scale, fh * k / scale)
            } else {
                fit()
            }
        }
    }
}

/// The parts of `rect` (`x, y, w, h`) that `covers` cover, as rectangles that don't overlap
/// (flattened, four numbers each): the overlay cuts them out with an even-odd clip path,
/// where two holes overlapping would cover their overlap again. The covered area is split
/// along every cover's edges; each band's covered cells are merged into runs.
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
fn disjoint_holes(rect: [f32; 4], covers: &[[f32; 4]]) -> Vec<f32> {
    let [rx, ry, rw, rh] = rect;
    let clipped: Vec<[f32; 4]> = covers
        .iter()
        .filter_map(|&[x, y, w, h]| {
            let (x0, y0) = (x.max(rx), y.max(ry));
            let (x1, y1) = ((x + w).min(rx + rw), (y + h).min(ry + rh));
            (x1 > x0 && y1 > y0).then_some([x0, y0, x1, y1])
        })
        .collect();
    let edges = |a: usize, b: usize| {
        let mut v: Vec<f32> = clipped.iter().flat_map(|c| [c[a], c[b]]).collect();
        v.sort_by(f32::total_cmp);
        v.dedup();
        v
    };
    let (xs, ys) = (edges(0, 2), edges(1, 3));
    let mut out = Vec::new();
    for band in ys.windows(2) {
        let (y0, y1) = (band[0], band[1]);
        let mut run: Option<f32> = None;
        for (i, cell) in xs.windows(2).enumerate() {
            let covered = clipped
                .iter()
                .any(|c| c[0] <= cell[0] && cell[1] <= c[2] && c[1] <= y0 && y1 <= c[3]);
            match (covered, run) {
                (true, None) => run = Some(cell[0]),
                (false, Some(x0)) => {
                    out.extend([x0, y0, cell[0] - x0, y1 - y0]);
                    run = None;
                }
                _ => {}
            }
            if i + 2 == xs.len()
                && let Some(x0) = run.take()
            {
                out.extend([x0, y0, cell[1] - x0, y1 - y0]);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlay_holes_never_overlap() {
        let area = |v: &[f32]| v.chunks(4).map(|c| c[2] * c[3]).sum::<f32>();
        let stage = [0.0, 0.0, 1280.0, 800.0];
        // The full-screen controls and a menu over them (overlapping by 34 points).
        let fs = [0.0, 722.0, 1280.0, 78.0];
        let menu = [208.0, 625.0, 120.0, 131.0];
        let h = disjoint_holes(stage, &[fs, menu]);
        assert_eq!(area(&h), 1280.0 * 78.0 + 120.0 * (722.0 - 625.0));
        let rects: Vec<&[f32]> = h.chunks(4).collect();
        for (i, a) in rects.iter().enumerate() {
            for b in &rects[i + 1..] {
                let ox = (a[0] + a[2]).min(b[0] + b[2]) - a[0].max(b[0]);
                let oy = (a[1] + a[3]).min(b[1] + b[3]) - a[1].max(b[1]);
                assert!(ox <= 0.0 || oy <= 0.0, "{a:?} overlaps {b:?}");
            }
        }
        // Every point of both covers is in a hole.
        for (x, y) in [
            (10.0, 790.0),
            (300.0, 740.0),
            (210.0, 630.0),
            (1270.0, 723.0),
        ] {
            assert!(
                rects
                    .iter()
                    .any(|r| r[0] <= x && x < r[0] + r[2] && r[1] <= y && y < r[1] + r[3])
            );
        }
        // Clipped to the stage; outside it, nothing; none, none.
        assert_eq!(
            disjoint_holes(
                [100.0, 100.0, 100.0, 100.0],
                &[[150.0, 150.0, 500.0, 500.0]]
            ),
            vec![150.0, 150.0, 50.0, 50.0]
        );
        assert!(disjoint_holes(stage, &[[2000.0, 0.0, 10.0, 10.0]]).is_empty());
        assert!(disjoint_holes(stage, &[]).is_empty());
        // The same cover twice is one hole.
        assert_eq!(disjoint_holes(stage, &[fs, fs]), fs.to_vec());
    }

    #[test]
    fn integer_scaling_picks_largest_whole_factor() {
        // 640x480 into 1400x1000 points at 1x: 2x.
        assert_eq!(
            image_size(Scaling::Integer, (640, 480), (1400.0, 1000.0), 1.0),
            (1280.0, 960.0)
        );
        // At 2x device scale the same space holds 4x in device pixels: 2x in points.
        assert_eq!(
            image_size(Scaling::Integer, (640, 480), (1400.0, 1000.0), 2.0),
            (1280.0, 960.0)
        );
        // 1.5x display scale: 2100 device px wide -> 3x -> 1280 points.
        assert_eq!(
            image_size(Scaling::Integer, (640, 480), (1400.0, 1000.0), 1.5),
            (1280.0, 960.0)
        );
    }

    #[test]
    fn positions_map_to_framebuffer_pixels() {
        // 320x200 drawn at 640x400 points: half
        assert_eq!(
            to_fb_pixels(100.0, 50.0, (640.0, 400.0), (320, 200)),
            (50.0, 25.0)
        );
        // the frame was replaced by a 160x100 one since the view was built
        assert_eq!(
            to_fb_pixels(100.0, 50.0, (640.0, 400.0), (160, 100)),
            (25.0, 12.5)
        );
        // nothing laid out: no division by zero
        assert_eq!(to_fb_pixels(3.0, 4.0, (0.0, 0.0), (320, 200)), (3.0, 4.0));
    }

    #[test]
    fn present_reports_size_changes_and_keeps_buffers_sized() {
        let mut v = FramebufferView::new();
        let mut fb = Framebuffer::new(4, 2);
        assert!(v.present(&mut fb));
        assert_eq!(fb.byte_len(), 32);
        assert!(!v.present(&mut fb));
        fb.resize(8, 8);
        assert!(v.present(&mut fb));
        assert_eq!(fb.byte_len(), 256);
        assert_eq!(v.size(), (8, 8));
        assert!(!v.present_copy(&fb));
        assert!(v.present_copy(&Framebuffer::new(1, 1)));
        assert_eq!(v.frames_presented(), 5);
    }

    #[test]
    fn drag_travel_is_tracked_per_button() {
        let v = FramebufferView::new();
        v.drag_reported[button_slot(MouseButton::Left)].set((5.0, 5.0));
        assert_eq!(
            v.drag_reported[button_slot(MouseButton::Right)].get(),
            (0.0, 0.0)
        );
    }

    #[test]
    fn integer_scaling_falls_back_to_fit_when_too_small() {
        assert_eq!(
            image_size(Scaling::Integer, (640, 480), (320.0, 480.0), 1.0),
            (320.0, 240.0)
        );
    }

    #[test]
    fn fit_and_stretch() {
        assert_eq!(
            image_size(Scaling::Fit, (100, 50), (300.0, 300.0), 1.0),
            (300.0, 150.0)
        );
        assert_eq!(
            image_size(Scaling::Stretch, (100, 50), (300.0, 300.0), 1.0),
            (300.0, 300.0)
        );
    }
}
