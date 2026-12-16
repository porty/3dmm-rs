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

    /// [`Self::set_fullscreen`], and `refused` on app state `S` if the browser turns the
    /// request down (no recent click or key press, a frame without `allowfullscreen`, a
    /// policy): the app can lay itself out full screen inside the page instead. Never called
    /// on the desktop.
    pub fn request_fullscreen<S: 'static>(
        &mut self,
        on: bool,
        refused: impl FnOnce(&mut S) + 'static,
    ) {
        #[cfg(target_arch = "wasm32")]
        crate::web::request_fullscreen::<S>(on, refused);
        #[cfg(not(target_arch = "wasm32"))]
        {
            let _ = refused;
            self.tx.set_full_screen(on);
        }
    }

    /// The underlying Rune transaction, for anything this wrapper doesn't cover.
    pub fn rune(&mut self) -> &mut Tx {
        self.tx
    }
}

/// What [`App::key_input`] knows about a key besides the key itself.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KeyInfo {
    /// The system's auto-repeat of a held key (not the first press): a toggle (play, mute,
    /// full screen) should ignore it; a step (an arrow, the volume) takes each one.
    pub repeat: bool,
    /// A control has keyboard focus (it passed the key on): keys it might reasonably be
    /// expected to keep, such as Page Up and Down in a text field, are better left alone.
    pub focused: bool,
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

    /// [`Self::key`] with what else is known about the key (auto-repeat, focus). Calls
    /// [`Self::key`] unless implemented.
    fn key_input(&mut self, key: &KeyEvent, _info: KeyInfo) -> bool {
        self.key(key)
    }

    /// [`Self::key_input`] with Rune's `Tx`, for keys that open a dialog (Ctrl+O, Ctrl+S on
    /// a movie that has no file yet). Calls [`Self::key_input`] unless implemented.
    fn key_tx(&mut self, key: &KeyEvent, info: KeyInfo, _tx: &mut Tx) -> bool {
        self.key_input(key, info)
    }

    /// Named initial-state tweaks for headless snapshots (`--snap out.png --scene NAME`).
    fn scenes() -> Scenes<Self> {
        &[]
    }

    /// Dark theme? Defaults to dark (the content views look best on dark chrome).
    fn dark(&self) -> bool {
        true
    }

    /// The colours and text styles its view gets ([`Theme::new`] unless the app has its own).
    fn theme(&self) -> Theme {
        Theme::new(self.dark())
    }

    /// The user asked to close the window (its close button; ignored on the web). Return
    /// true to close now, false to keep it open (to ask about unsaved changes first; close
    /// it later with [`Ticker::close_window`]).
    fn close_requested(&mut self) -> bool {
        true
    }

    /// The window is closing, or the app quitting, by any way (its close button, the
    /// system's Quit, a logout): write what must not be lost. Native windows only (a page
    /// can be closed at any moment: save as you go there).
    fn closing(&mut self) {}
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
    let theme = s.theme();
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

fn key_tramp<A: App>(s: &mut A, key: &KeyEvent, tx: &mut Tx) -> bool {
    let info = KeyInfo {
        repeat: tx.key_repeat(),
        focused: tx.focused().is_some(),
    };
    s.key_tx(key, info, tx)
}

fn closing_tramp<A: App>(s: &mut A, _tx: &mut Tx) {
    s.closing();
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
    let app = rune::App::new(spec::<A>())
        .on_close_request(close_tramp::<A>)
        .on_close(closing_tramp::<A>);
    #[cfg(not(target_arch = "wasm32"))]
    let app = app.on_quit(closing_tramp::<A>);
    #[cfg(target_arch = "wasm32")]
    crate::web::set_handle(app.handle());
    app.run();
}
