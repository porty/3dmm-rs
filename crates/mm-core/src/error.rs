//! The shared error type.

use std::borrow::Cow;

/// Errors produced while parsing or producing 3DMM / Kauai data.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// A read went past the end of the available data.
    #[error(
        "unexpected end of data at offset {offset:#x}: needed {needed} bytes, {available} available"
    )]
    UnexpectedEof {
        /// Offset (relative to the reader's buffer) where the read started.
        offset: usize,
        /// Number of bytes requested.
        needed: usize,
        /// Number of bytes that were actually left.
        available: usize,
    },
    /// The data is structurally invalid.
    #[error("invalid data: {0}")]
    Invalid(Cow<'static, str>),
    /// The data uses a feature or variant that is not supported.
    #[error("unsupported: {0}")]
    Unsupported(Cow<'static, str>),
    /// A requested item does not exist.
    #[error("not found: {0}")]
    NotFound(Cow<'static, str>),
    /// An arithmetic overflow or a size beyond a sanity limit.
    #[error("size limit exceeded: {0}")]
    TooLarge(Cow<'static, str>),
    /// An I/O error (only produced by the file-system helper functions).
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

impl Error {
    /// Shorthand for [`Error::Invalid`].
    pub fn invalid(msg: impl Into<Cow<'static, str>>) -> Self {
        Error::Invalid(msg.into())
    }
    /// Shorthand for [`Error::Unsupported`].
    pub fn unsupported(msg: impl Into<Cow<'static, str>>) -> Self {
        Error::Unsupported(msg.into())
    }
    /// Shorthand for [`Error::NotFound`].
    pub fn not_found(msg: impl Into<Cow<'static, str>>) -> Self {
        Error::NotFound(msg.into())
    }
    /// Shorthand for [`Error::TooLarge`].
    pub fn too_large(msg: impl Into<Cow<'static, str>>) -> Self {
        Error::TooLarge(msg.into())
    }
}

/// `Result` with [`Error`] as the error type.
pub type Result<T, E = Error> = std::result::Result<T, E>;
