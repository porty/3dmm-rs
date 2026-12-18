//! 3D Movie Maker movies (`.3mm`).
//!
//! * [`MovieFile`] — the whole movie decoded: header, roll call, scenes (background,
//!   start and frame events: camera changes, sounds, pauses), actors (template, route,
//!   every event type), text boxes (rich text runs), user sounds. Bounds checked and
//!   panic free; damaged parts become [`Warning`]s.
//! * [`encode`] — the inverse of [`MovieFile`]: every structure written back as 3DMM
//!   writes it.
//! * [`Movie`] — a movie with its content resolved in an [`mm_content::Library`]:
//!   templates (3-D text built from its font), backgrounds, sounds, materials.
//! * [`vmm`] — v3DMM movies (`.vmm`): the container, and the expansions it carries
//!   loaded as content for that movie only ([`vmm::open`]).
//! * [`Player`] — a deterministic, frame-exact reimplementation of 3DMM's playback that
//!   yields one [`FrameState`] per picture with exact durations, posed actors, text boxes
//!   and sound cues. No GUI or audio dependency; the same states drive the player app and
//!   video export.
//! * `action` (feature `render`) — an actor in any cel of any of its actions, drawn on its
//!   own (the editor's action preview).
//! * [`smooth`] — smooth motion: in-between pictures blended from consecutive
//!   [`FrameState`]s, and the mapping of the played pictures onto a constant output frame
//!   rate ([`smooth::Sampler`]).
//! * `render` (feature `render`, on by default) — draws a [`FrameState`] with
//!   `mm-render` at any output size, including approximate text boxes.
//!
//! ```no_run
//! # fn demo(lib: &mm_content::Library, bytes: Vec<u8>) -> mm_core::Result<()> {
//! use std::sync::Arc;
//! let movie = Arc::new(mm_movie::Movie::load_bytes(lib, bytes)?);
//! let mut player = mm_movie::Player::new(movie, mm_movie::PlayerOptions::default());
//! while let Some(frame) = player.next_frame() {
//!     println!("scene {} frame {} for {:.0} ms", frame.scene, frame.frame, frame.duration_ms());
//! }
//! # Ok(()) }
//! ```
//!
//! See `docs/formats/movie.md` and `docs/playback.md`.

#![forbid(unsafe_code)]

#[cfg(feature = "render")]
pub mod action;
pub mod encode;
pub mod file;
pub mod fixed;
pub mod layout;
pub mod load;
pub mod mp3;
pub mod play;
#[cfg(feature = "render")]
pub mod render;
pub mod smooth;
pub mod sound;
pub mod tdt;
pub mod text;
pub mod vmm;
pub mod winfont;

pub use file::{
    ActorEvent, ActorEventKind, ActorFile, ActorSound, MovieFile, RollCallEntry, SceneEvent,
    SceneEventKind, SceneFile, SceneSound, SoundType, TextBoxFile, Transition, Wait, Warning,
};
pub use load::{Body, LoadedBackground, Movie, ResolvedSound, Source};
pub use play::tracks::{ActorSpan, ActorTrack, Doing, SceneTracks, SoundSpan, scene_tracks};
pub use play::{
    ActorFrame, FramePart, FrameState, PartMaterial, Player, PlayerOptions, ShotKind, SoundCue,
    SoundStop, TextBoxFrame, TextMeasure, Timeline, WindowsMeasure, timeline,
};
pub use sound::SoundInfo;
pub use text::RichText;
