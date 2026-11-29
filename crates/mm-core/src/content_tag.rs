//! `TAG` (`INC/TAGMAN.H`): a reference to a chunk in a content source.
//!
//! ```text
//! struct TAG { long sid; PCRF pcrf; CTG ctg; CNO cno; }   // 16 bytes on file
//! ```
//!
//! `sid` names the source (product) whose content files hold the chunk `(ctg, cno)`;
//! [`SID_USE_CRF`] (0) means "the file holding the reference" (`pcrf`), and
//! [`SID_INVALID`] (-1) an empty tag. `pcrf` is a run-time pointer and meaningless on
//! disk; [`Tag`] drops it ([`Tag::read_with_pcrf`] keeps it for byte-exact rewrites).

use crate::bytes::{ByteReader, ByteWriter};
use crate::error::Result;
use crate::tag::{ChunkNumber, ChunkTag};

/// `ksidUseCrf`: the chunk is in the referencing file, not a product.
pub const SID_USE_CRF: i32 = 0;
/// `ksidInvalid`: an empty tag.
pub const SID_INVALID: i32 = -1;

/// A cross-file chunk reference (`TAG` without the run-time `pcrf`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct Tag {
    /// Source (product) id; [`SID_USE_CRF`] means "the referencing file".
    pub sid: i32,
    /// Chunk tag.
    pub ctg: ChunkTag,
    /// Chunk number.
    pub cno: ChunkNumber,
}

impl Tag {
    /// Size of a `TAG` on file.
    pub const SIZE: usize = 16;

    /// A tag.
    pub fn new(sid: i32, ctg: ChunkTag, cno: impl Into<ChunkNumber>) -> Self {
        Tag {
            sid,
            ctg,
            cno: cno.into(),
        }
    }

    /// Whether the chunk lives in the referencing file (`sid == ksidUseCrf`).
    pub fn uses_crf(&self) -> bool {
        self.sid == SID_USE_CRF
    }

    /// Read a 16-byte on-file `TAG`, dropping `pcrf`.
    pub fn read(r: &mut ByteReader<'_>) -> Result<Self> {
        Ok(Self::read_with_pcrf(r)?.0)
    }

    /// Read a 16-byte on-file `TAG` and the stored (meaningless) `pcrf` value.
    pub fn read_with_pcrf(r: &mut ByteReader<'_>) -> Result<(Self, u32)> {
        let sid = r.i32()?;
        let pcrf = r.u32()?;
        let ctg = ChunkTag(r.u32()?);
        let cno = ChunkNumber(r.u32()?);
        Ok((Tag { sid, ctg, cno }, pcrf))
    }

    /// Write the 16-byte on-file form with the given `pcrf` value (0 for new data).
    pub fn write(&self, w: &mut ByteWriter, pcrf: u32) {
        w.i32(self.sid).u32(pcrf).u32(self.ctg.0).u32(self.cno.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ByteOrder;

    #[test]
    fn roundtrip() {
        let t = Tag::new(2, ChunkTag::new(b"TMPL"), 0x2010u32);
        for order in [ByteOrder::Little, ByteOrder::Big] {
            let mut w = ByteWriter::new(order);
            t.write(&mut w, 0xdead_beef);
            let b = w.into_vec();
            assert_eq!(b.len(), Tag::SIZE);
            let mut r = ByteReader::new(&b, order);
            assert_eq!(Tag::read_with_pcrf(&mut r).unwrap(), (t, 0xdead_beef));
            assert_eq!(Tag::read(&mut ByteReader::new(&b, order)).unwrap(), t);
        }
        assert!(Tag::read(&mut ByteReader::new(&[0; 15], ByteOrder::Little)).is_err());
        assert!(Tag::new(SID_USE_CRF, ChunkTag::new(b"MSND"), 1u32).uses_crf());
    }
}
