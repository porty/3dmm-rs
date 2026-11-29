//! Shared basics used by every 3dmm-rs crate.
//!
//! * [`Error`] / [`Result`] — the common error type.
//! * [`ByteOrder`], [`ByteReader`], [`ByteWriter`] — checked, byte-order aware
//!   (de)serialization that never panics on malformed input.
//! * [`ChunkTag`] (Kauai `CTG`), [`ChunkNumber`] (`CNO`), [`ChildId`] (`CHID`).
//! * [`stn`] — Kauai `STN`/`ST` string decoding and encoding, including the
//!   single-byte (Windows-1252 / Mac Roman) and UTF-16 `osk` variants.

#![forbid(unsafe_code)]

pub mod bytes;
pub mod error;
pub mod stn;
pub mod tag;

pub use bytes::{ByteOrder, ByteReader, ByteWriter};
pub use error::{Error, Result};
pub use stn::Osk;
pub use tag::{ChildId, ChunkNumber, ChunkTag};
