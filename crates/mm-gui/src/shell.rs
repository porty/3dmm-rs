//! The standard app shell: an [`App`] trait the apps implement, run through Rune.
//!
//! Rune takes plain `fn` pointers for its hooks; the trampolines below are generic functions,
//! so each app type gets its own monomorphized copy and no closure or global is needed.

use std::time::Duration;

use rune::{AppSpec, Cx, El, KeyEvent, Tx};

use crate::theme::Theme;

/// Named initial-state tweaks: `(name, apply)`.
pub type Scenes<S> = &'static [(&'static str, fn(&mut S))];

/// What a [`App::tick`] can ask of the event loop.
pub struct Ticker<'a> {
    tx: &'a mut Tx,
    clock: f64,
}

impl Ticker<'_> {
    /// Seconds since the app started (virtual, fixed-step time in headless runs).
    pub fn clock(&self) -> f64 {
        self.clock
    }

    /// Run `tick` again after `d`. Wakes coalesce; asking every tick costs one tick a frame.
    pub fn wake_after(&mut self, d: Duration) {
        self.tx.wake_after(d);
    }

    /// Run `tick` again when the clock reaches `t` seconds (a past time means next frame).
    pub fn wake_at(&mut self, t: f64) {
        self.tx.wake_at(t);
    }

    /// Run `tick` again on the next display frame (vsync-paced; ~60 Hz when unpaced).
    pub fn next_frame(&mut self) {
        self.tx.wake_after(Duration::ZERO);
    }

    /// Close the window (and quit), e.g. after [`App::close_requested`] kept it open.
    pub fn close_window(&mut self) {
        self.tx.close_window();
    }

    /// Takes the window full screen (`true`) or back: on the desktop a borderless window over
    /// its display (Rune, winit); in a browser the whole page, through the Fullscreen API
    /// (allowed only shortly after a click or key press). Read the state with
    /// [`is_fullscreen`]. Does nothing in headless runs.
    pub fn set_fullscreen(&mut self, on: bool) {
        #[cfg(target_arch = "wasm32")]
        crate::web::set_fullscreen(on);
        #[cfg(not(target_arch = "wasm32"))]
        self.tx.set_full_screen(on);
    }

    /// The underlying Rune transaction, for anything this wrapper doesn't cover.
    pub fn rune(&mut self) -> &mut Tx {
        self.tx
    }
}

/// A GUI app. Implement this and call [`run`].
pub trait App: Sized + 'static {
    /// Window title.
    const TITLE: &'static str;
    /// Initial window size in points.
    const SIZE: (f32, f32) = (1024.0, 700.0);
    /// Smallest window size in points.
    const MIN_SIZE: (f32, f32) = (480.0, 360.0);
    /// Desktop application id (Wayland `app_id`, X11 `WM_CLASS`) for `.desktop` matching and
    /// window rules.
    const APP_ID: &'static str = "3dmm-rs";

    fn init() -> Self;

    /// Builds the UI from state. Called whenever state changed after input or a tick.
    fn view(&self, ui: &mut Cx<Self>, theme: &Theme) -> El;

    /// Called at the start of frames (always the first, then whenever a wake asked by
    /// [`Ticker`] is due, and after input handlers). Step animation/playback here and present
    /// new framebuffers. Return true when state the view reads changed.
    fn tick(&mut self, _ticker: &mut Ticker) -> bool {
        false
    }

    /// Keys nothing focused took. Return true to consume.
    fn key(&mut self, _key: &KeyEvent) -> bool {
        false
    }

    /// Named initial-state tweaks for headless snapshots (`--snap out.png --scene NAME`).
    fn scenes() -> Scenes<Self> {
        &[]
    }

    /// Dark theme? Defaults to dark (the content views look best on dark chrome).
    fn dark(&self) -> bool {
        true
    }

    /// The user asked to close the window (its close button; ignored on the web). Return
    /// true to close now, false to keep it open (to ask about unsaved changes first; close
    /// it later with [`Ticker::close_window`]).
    fn close_requested(&mut self) -> bool {
        true
    }
}

/// Whether the window is full screen ([`Ticker::set_fullscreen`], or the system's own way on
/// the desktop). A view that reads it is rebuilt when it changes.
pub fn is_fullscreen<S>(cx: &Cx<S>) -> bool {
    #[cfg(target_arch = "wasm32")]
    {
        let _ = cx;
        crate::web::is_fullscreen()
    }
    #[cfg(not(target_arch = "wasm32"))]
    cx.is_full_screen()
}

/// Whether [`Ticker::set_fullscreen`] can do anything here (a browser may refuse: iPhone
/// Safari, a frame without `allowfullscreen`).
pub fn fullscreen_available() -> bool {
    #[cfg(target_arch = "wasm32")]
    {
        crate::web::fullscreen_available()
    }
    #[cfg(not(target_arch = "wasm32"))]
    true
}

fn view_tramp<A: App>(s: &A, cx: &mut Cx<A>) -> El {
    let theme = Theme::new(s.dark());
    // Framebuffer views' overlays (web, CPU canvas) that this view no longer places hide.
    #[cfg(target_arch = "wasm32")]
    crate::web::overlays_begin();
    let el = s.view(cx, &theme);
    #[cfg(target_arch = "wasm32")]
    crate::web::overlays_end();
    el
}

fn poll_tramp<A: App>(s: &mut A, clock: f64, tx: &mut Tx) -> bool {
    let changed = s.tick(&mut Ticker { tx, clock });
    // Rune moved to the GPU while overlays show (and no new frame noticed): rebuild.
    #[cfg(target_arch = "wasm32")]
    let changed = crate::web::overlays_stale() || changed;
    // The page entered or left full screen (Esc, the browser's own controls): rebuild.
    #[cfg(target_arch = "wasm32")]
    let changed = {
        thread_local! {
            static FLIPS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
        }
        let flips = crate::web::fullscreen_flips();
        FLIPS.with(|f| f.replace(flips)) != flips || changed
    };
    changed
}

fn key_tramp<A: App>(s: &mut A, key: &KeyEvent, _tx: &mut Tx) -> bool {
    s.key(key)
}

fn close_tramp<A: App>(s: &mut A, _tx: &mut Tx) -> rune::CloseResponse {
    if s.close_requested() {
        rune::CloseResponse::Close
    } else {
        rune::CloseResponse::Defer
    }
}

/// The Rune spec for an app, for callers that want to customise it further (or drive it in a
/// headless `rune::Runtime` test).
pub fn spec<A: App>() -> AppSpec<A> {
    AppSpec {
        min_size: Some(A::MIN_SIZE),
        scenes: A::scenes(),
        poll: Some(poll_tramp::<A>),
        on_key: Some(key_tramp::<A>),
        ..AppSpec::new(A::TITLE, A::SIZE, A::init, view_tramp::<A>)
    }
}

/// Opens the app's window and runs until it closes. In debug builds (or with Rune's `tooling`
/// feature) this also understands Rune's headless flags: `--snap out.png`, `--tree`,
/// `--script`, `--video`, `--size WxH`, `--scale N`, `--scene NAME`.
pub fn run<A: App>() {
    rune::set_app_id(A::APP_ID);
    let app = rune::App::new(spec::<A>()).on_close_request(close_tramp::<A>);
    #[cfg(target_arch = "wasm32")]
    crate::web::set_handle(app.handle());
    app.run();
}
