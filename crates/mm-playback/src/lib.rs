//! The movie player's core, without GUI: a [`Session`] is one open movie (player,
//! renderer, precomputed timeline) that the app drives with a movie clock in milliseconds.
//! `cargo bench -p mm-playback` plays movies through it frame by frame (see
//! docs/performance.md).

pub mod session;

pub use session::{
    AudioSpec, CLICK_PAUSE_MS, CUE_SHOWN_MS, Cue, Pausing, Pic, SceneRow, Session, Shown, guarded,
};
