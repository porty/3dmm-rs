//! Sound for 3D Movie Maker movies, in pure Rust.
//!
//! - [`wave`]: RIFF WAVE decoding (PCM, MS and IMA ADPCM, GSM 6.10, MP3) to mono samples.
//! - [`mp3`]: MP3 decoding, and `.mp3` files for the sound import.
//! - [`unplayable`]: which of a movie's sounds can't be played, and why.
//! - [`adpcm`]: MS ADPCM encoding, as the Studio's sound import stores sounds.
//! - [`mids`]: Kauai midi streams (`MIDS`): timed events, standard MIDI files both
//!   ways.
//! - [`timeline`]: a movie's sound cues (from `mm_movie`'s player) with their data,
//!   which MIDI stream is heard when, and the end fade.
//! - [`mixer`]: a deterministic software mixer of a timeline, at any rate, from any
//!   position; MIDI through a SoundFont synthesizer ([`synth`], `rustysynth`).
//! - [`soundfont`]: finding and loading a General MIDI SoundFont.
//! - [`realtime`]: driving a mixer from a UI clock in an audio callback.
//! - [`output`]: [`output::AudioOut`] backends: `cpal` for speakers (feature `cpal`:
//!   WASAPI, CoreAudio, ALSA, WebAudio) and an in-memory capture for tests.
//! - [`wav`]: writing WAVE files.
//!
//! Without the `cpal` feature the crate builds for `wasm32-unknown-unknown`. The
//! engine's sound rules and how they are reproduced are in `docs/audio.md`.

pub mod adpcm;
mod gsm;
pub mod mids;
pub mod mixer;
pub mod mp3;
pub mod realtime;
pub mod resample;
pub mod soundfont;
pub mod synth;
pub mod timeline;
pub mod unplayable;
pub mod wav;
pub mod wave;

pub mod output;

pub use mixer::Mixer;
pub use realtime::{Controller, Renderer, channel_pair};
pub use timeline::{Clip, Cue, Timeline, TimelineBuilder};
