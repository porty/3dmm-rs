//! Kauai chunky files: the container format behind every 3D Movie Maker
//! data file (`.chk`, `.3cn`, `.3th`, `.3mm`, ...).
//!
//! * [`ChunkyFile`] parses a file: header, index, names, child links, flags,
//!   with transparent decompression via [`ChunkyFile::data`].
//! * [`ChunkyWriter`] builds files that Kauai can load.
//! * [`ChunkyDoc`] is an editable file: load (tolerating damage), add,
//!   replace, delete, rename and re-link chunks like Kauai's `CFL`, save.
//! * [`codec`] implements the `KCDC` / `KCD2` compressors.
//! * [`group`] parses the generic Kauai group payloads (GL, AL, GG, AG, GST, AST).
//! * [`forest`] parses embedded chunk forests.
//!
//! All parsing is bounds checked and never panics on malformed input. The
//! library performs no file-system access except in [`ChunkyFile::open`].
//!
//! See `docs/formats/chunky.md` for the format description.

#![forbid(unsafe_code)]

pub mod codec;
pub mod doc;
pub mod file;
pub mod forest;
pub mod group;
pub mod warning;
pub mod writer;

pub use codec::Format;
pub use doc::{ChunkyDoc, DocChunk, save_atomic};
pub use file::{Chunk, ChunkFlags, ChunkId, ChunkyFile, Header, IndexFormat, Kid, ParseLimits};
pub use warning::Warning;
pub use writer::{ChunkData, ChunkyWriter};
