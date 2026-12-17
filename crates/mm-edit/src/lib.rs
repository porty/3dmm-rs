//! Editing 3D Movie Maker movies (`.3mm`): the working document, saving the way
//! 3D Movie Maker 1.0 saves, and semantic comparison of movie files.
//!
//! * [`MovieDoc`] mirrors retail's split between its working chunky file and the scene
//!   open in memory (`MVIE` + `SCEN`, `SRC/ENGINE/MOVIE.CPP`), except that any scene can
//!   be decoded on demand. Opening reads only the movie-level parts (title, roll call,
//!   sources, scene list, user sounds); every scene stays a [`SceneSlot::Stored`] chunk
//!   subtree until it is opened ([`MovieDoc::open_scene`]).
//! * Saving ([`MovieDoc::to_bytes`]) writes an untouched document back exactly as loaded,
//!   and otherwise replays what retail does: each dirty scene is rewritten by a port of
//!   `SCEN::FWrite` (new chunks numbered by `CFL::_GetUniqueCno` while the old scene
//!   still exists), then `MVIE::FAutoSave` writes a new roll call and source list and
//!   deletes the old chunks, `_FDoMtrlTmplGC` collects unused embedded materials and
//!   templates, and `CFL::FSave` lays the file out (data in index order, no free map,
//!   the index's data area in creation order). Scenes nobody touched keep their chunks.
//! * [`ops`] ports retail's scene operations (`MVIE::FAddScen`, `FRemScenCore`,
//!   `SCEN::FSetBkgdCore`, `FChangeCamCore`, `FPauseCore`, `FChopCore`, ...), and
//!   [`history`] runs them as [`Command`]s in an [`Editor`] with multi-level undo made of
//!   retail-style snapshots, exact down to the saved bytes.
//! * [`sound`] adds and removes scene and actor sounds and imports WAVE files as user
//!   sounds.
//! * [`text`] creates and edits text boxes: text, formatting, alignment, type,
//!   lifetime.
//! * [`text3d`] makes 3-D text templates for new and changed 3-D text actors
//!   ([`ActorOp::AddText`], [`ActorOp::EditText`]).
//! * `thumb` (feature `render`) draws scene thumbnails as `SCEN::_UpdateThumbnail` does.
//! * [`diff`] compares two movies semantically: decoded structures with chunk numbers
//!   and child ids factored out, and the bytes of every chunk the decoder does not
//!   interpret, found by `(ctg, chid)` paths from `MVIE`.
//!
//! The crate does no I/O and builds for wasm32. See `docs/editor-design.md` and
//! `docs/edit.md`.

#![forbid(unsafe_code)]

pub mod actor;
pub mod clip;
pub mod diff;
pub mod doc;
pub mod history;
pub mod ops;
pub mod path;
mod save;
pub mod sound;
mod sources;
pub mod text;
pub mod text3d;
#[cfg(feature = "render")]
pub mod thumb;

pub use actor::{ActorCommand, ActorEnv, ActorOp, ActorTrial, Costume, Place};
pub use clip::{Clip, CutCommand, CutWhat, PasteCommand, Pasted};
pub use diff::{Difference, playback_diff, semantic_diff};
pub use doc::{
    ActorDoc, MovieDoc, Problem, SceneDoc, SceneInfo, SceneSlot, StartEvent, StartKind, TboxDoc,
    Thumb, UserSound,
};
pub use history::{
    Command, Cursor, Edit, Editor, Effect, Follow, SavePoint, SceneCommand, check_camera,
};
pub use ops::{BackgroundInfo, DefaultSound};
pub use path::{Drag, MouseSample, PathCommand, PathInput, PathOp, PathPoint, RecordPress};
pub use save::{SaveOptions, blank_thumbnail};
pub use sound::{SoundCommand, SoundHere, SoundOp, SoundTarget, convert_wave, find_sound};
pub use sources::LibrarySounds;
pub use text::{CharChange, TextCommand, TextOp, TypingCommand};
pub use text3d::TextTemplate;
