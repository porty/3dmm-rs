//! Thin GUI layer for 3dmm-rs apps, currently backed by [Rune](https://github.com/anomalyco/rune).
//!
//! - [`Framebuffer`]: CPU RGBA pixels a software renderer draws into (backend independent).
//! - [`FramebufferView`]: shows a framebuffer scaled (integer / fit / stretch, nearest or
//!   linear) and reports drags and wheel turns as [`ViewEvent`]s.
//! - [`App`] + [`run`]: the app shell (title, size, theme, per-frame [`App::tick`], keys).
//! - [`Image`]: a still picture (thumbnails) from RGBA pixels.
//! - [`widgets`]: buttons, icon buttons, menus, sliders, virtualized selectable list,
//!   picture tiles, sidebar/toolbar layout; [`icons`] for the icon buttons.
//! - [`is_fullscreen`] / [`Ticker::set_fullscreen`]: full screen on the desktop and the web.
//! - [`files`]: Open/Save dialogs; [`files::open_file_button`] hands over bytes + name and
//!   works on the web too (in every browser; no JSPI needed).
//! - `web` (wasm32 only): async work landing in app state, downloads with progress and
//!   Cache Storage, folder picks, query parameters, user activation for sound.
//!
//! Views are written with Rune's element builders ([`El`], [`col`], [`row`], [`text`]),
//! re-exported here so apps depend on `mm-gui` only. See `docs/rune.md` for the design and
//! for what a backend swap would involve.

#![forbid(unsafe_code)]

#[cfg(not(target_arch = "wasm32"))]
pub mod content;
pub mod files;
mod framebuffer;
pub mod icons;
mod image;
mod shell;
mod theme;
mod view;
#[cfg(target_arch = "wasm32")]
pub mod web;
pub mod widgets;

pub use framebuffer::{Framebuffer, SizeError};
pub use image::Image;
pub use shell::{App, KeyInfo, Scenes, Ticker, fullscreen_available, is_fullscreen, run, spec};
pub use theme::Theme;
pub use view::{
    Filter, FramebufferView, Modifiers, MouseButton, Scaling, ViewEvent, ViewInput, ViewOptions,
    image_size,
};

/// The Rune crate itself, for anything the helpers don't cover.
pub use rune;
/// Element builders and types used to write views.
pub use rune::{Color, Cx, El, Key, KeyEvent, col, el, row, text};
