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

/// Display options for [`FramebufferView::element`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ViewOptions {
    pub scaling: Scaling,
    pub filter: Filter,
}

/// Owns the GPU-facing image handle for one framebuffer view. Keep it in app state; it is
/// cheap to clone (all clones show the same image).
#[derive(Clone, Default)]
pub struct FramebufferView {
    pixels: Pixels,
    frames: u64,
    /// Drag travel already reported in the current gesture. Lives here, not in the handler
    /// closure, because the view (and so the closure) is rebuilt after every drag event.
    drag_reported: Rc<Cell<(f32, f32)>>,
}

impl FramebufferView {
    pub fn new() -> Self {
        Self::default()
    }

    /// Shows `fb` from the next drawn frame, without copying it: the buffer's `Vec` moves into
    /// the view and `fb.rgba` receives the previously shown frame's `Vec` back (resized if the
    /// size changed, or freshly allocated on the first frames), so a render loop that redraws
    /// every pixel each frame reuses two allocations forever. **The contents of `fb.rgba` after
    /// this call are an older frame, not the one just shown.** Use [`Self::present_copy`] for
    /// renderers that draw incrementally.
    pub fn present(&mut self, fb: &mut Framebuffer) {
        debug_assert_eq!(
            fb.rgba.len(),
            fb.byte_len(),
            "framebuffer size and byte length disagree"
        );
        let shown = std::mem::take(&mut fb.rgba);
        fb.rgba = self.pixels.replace(fb.width, fb.height, shown);
        fb.ensure_len();
        self.frames += 1;
    }

    /// Shows a copy of `fb` (one `memcpy` of the frame plus the upload).
    pub fn present_copy(&mut self, fb: &Framebuffer) {
        self.pixels.set(fb.width, fb.height, fb.rgba.clone());
        self.frames += 1;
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
    /// the window; it is how the view learns the space it was given last frame.
    pub fn element<S: 'static>(
        &self,
        cx: &mut Cx<S>,
        key: &str,
        options: ViewOptions,
        background: rune::Color,
        on_event: impl Fn(&mut S, ViewEvent) + 'static,
    ) -> El {
        let (fw, fh) = self.size();
        let outer = el()
            .key(key)
            .grow(1.0)
            .w_full()
            .h_full()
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
        let mut image = el().key("image").pixels(&self.pixels);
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
        // Points per framebuffer pixel, to report positions in framebuffer pixels.
        let to_fb = move |x: f32, y: f32, w: f32, h: f32| {
            let (w, h) = if w > 0.0 && h > 0.0 {
                (w, h)
            } else {
                (iw.max(1.0), ih.max(1.0))
            };
            (x * fw as f32 / w, y * fh as f32 / h)
        };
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
                let button = match tx.button() {
                    PointerButton::Secondary => MouseButton::Right,
                    PointerButton::Middle => MouseButton::Middle,
                    _ => MouseButton::Left,
                };
                let (x, y) = to_fb(d.x, d.y, d.w, d.h);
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
            .on_wheel(move |s: &mut S, e: WheelEvent, _tx| {
                let (x, y) = to_fb(e.x, e.y, 0.0, 0.0);
                let mods = Modifiers {
                    shift: e.mods.shift,
                    command: e.mods.cmd,
                    alt: e.mods.alt,
                };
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

#[cfg(test)]
mod tests {
    use super::*;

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
