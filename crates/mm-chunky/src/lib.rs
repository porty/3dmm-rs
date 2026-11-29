//! Kauai chunky files: the container format behind every 3D Movie Maker
//! data file (`.chk`, `.3cn`, `.3th`, `.3mm`, ...).
//!
//! * [`codec`] implements the `KCDC` / `KCD2` compressors.
//! * [`group`] parses the generic Kauai group payloads (GL, AL, GG, AG, GST, AST).

#![forbid(unsafe_code)]

pub mod codec;
pub mod group;

pub use codec::Format;
