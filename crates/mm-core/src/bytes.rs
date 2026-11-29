//! Checked, byte-order aware reading and writing.
//!
//! Kauai files record the byte order of the machine that wrote them in a
//! 16-bit `bo` field (`kboCur = 0x0001`, see `kauai/SRC/UTILINT.H`). A file
//! written on a little-endian machine therefore stores the bytes `01 00`,
//! a big-endian (68k / PowerPC Mac) file stores `00 01`.

use crate::error::{Error, Result};

/// Byte order of multi-byte integers in a Kauai structure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ByteOrder {
    /// Little endian (Intel; every Windows 3DMM file).
    #[default]
    Little,
    /// Big endian (Motorola / PowerPC Macintosh).
    Big,
}

impl ByteOrder {
    /// The `bo` marker value as written by Kauai (`kboCur`).
    pub const KBO_CUR: u16 = 0x0001;

    /// Determine the byte order from the two raw bytes of a `bo` field.
    pub fn from_bo_bytes(b: [u8; 2]) -> Option<Self> {
        match b {
            [0x01, 0x00] => Some(ByteOrder::Little),
            [0x00, 0x01] => Some(ByteOrder::Big),
            _ => None,
        }
    }

    /// The two bytes of a `bo` field written in this byte order.
    pub fn bo_bytes(self) -> [u8; 2] {
        match self {
            ByteOrder::Little => [0x01, 0x00],
            ByteOrder::Big => [0x00, 0x01],
        }
    }

    /// Decode a `u16`.
    pub fn u16(self, b: [u8; 2]) -> u16 {
        match self {
            ByteOrder::Little => u16::from_le_bytes(b),
            ByteOrder::Big => u16::from_be_bytes(b),
        }
    }

    /// Decode a `u32`.
    pub fn u32(self, b: [u8; 4]) -> u32 {
        match self {
            ByteOrder::Little => u32::from_le_bytes(b),
            ByteOrder::Big => u32::from_be_bytes(b),
        }
    }

    /// Encode a `u16`.
    pub fn u16_bytes(self, v: u16) -> [u8; 2] {
        match self {
            ByteOrder::Little => v.to_le_bytes(),
            ByteOrder::Big => v.to_be_bytes(),
        }
    }

    /// Encode a `u32`.
    pub fn u32_bytes(self, v: u32) -> [u8; 4] {
        match self {
            ByteOrder::Little => v.to_le_bytes(),
            ByteOrder::Big => v.to_be_bytes(),
        }
    }
}

/// A cursor over a byte slice whose reads are all bounds checked.
///
/// Every read returns [`Error::UnexpectedEof`] instead of panicking when the
/// data runs out; the position is left unchanged on failure.
#[derive(Debug, Clone)]
pub struct ByteReader<'a> {
    data: &'a [u8],
    pos: usize,
    order: ByteOrder,
}

impl<'a> ByteReader<'a> {
    /// Create a reader over `data` using byte order `order`.
    pub fn new(data: &'a [u8], order: ByteOrder) -> Self {
        Self {
            data,
            pos: 0,
            order,
        }
    }

    /// Start reading a Kauai structure that begins with the 16-bit `bo`
    /// (byte order) and `osk` (character set) shorts, as every group, bitmap
    /// and most 3DMM records do. Returns a reader in the structure's byte
    /// order positioned after the prefix, and the raw `osk`. `what` names the
    /// structure in error messages.
    pub fn with_bo_osk(data: &'a [u8], what: &str) -> Result<(Self, u16)> {
        let b: [u8; 2] = data
            .get(..2)
            .and_then(|s| s.try_into().ok())
            .ok_or_else(|| Error::invalid(format!("{what}: too short")))?;
        let order = ByteOrder::from_bo_bytes(b)
            .ok_or_else(|| Error::invalid(format!("{what}: bad byte-order marker {b:02x?}")))?;
        let mut r = Self::new(data, order);
        r.pos = 2;
        let osk = r.u16()?;
        Ok((r, osk))
    }

    /// The byte order used for multi-byte reads.
    pub fn order(&self) -> ByteOrder {
        self.order
    }

    /// Change the byte order used for subsequent reads.
    pub fn set_order(&mut self, order: ByteOrder) {
        self.order = order;
    }

    /// Current offset from the start of the buffer.
    pub fn position(&self) -> usize {
        self.pos
    }

    /// Total length of the underlying buffer.
    pub fn len(&self) -> usize {
        self.data.len()
    }

    /// Whether the underlying buffer is empty.
    pub fn is_empty(&self) -> bool {
        self.data.is_empty()
    }

    /// Number of bytes left after the current position.
    pub fn remaining(&self) -> usize {
        self.data.len().saturating_sub(self.pos)
    }

    /// The unread part of the buffer.
    pub fn rest(&self) -> &'a [u8] {
        self.data.get(self.pos..).unwrap_or(&[])
    }

    /// Move to an absolute offset (which may equal the length).
    pub fn seek(&mut self, pos: usize) -> Result<()> {
        if pos > self.data.len() {
            return Err(Error::UnexpectedEof {
                offset: pos,
                needed: 0,
                available: 0,
            });
        }
        self.pos = pos;
        Ok(())
    }

    /// Skip `n` bytes.
    pub fn skip(&mut self, n: usize) -> Result<()> {
        self.bytes(n).map(|_| ())
    }

    /// Read `n` raw bytes.
    pub fn bytes(&mut self, n: usize) -> Result<&'a [u8]> {
        let end = self.pos.checked_add(n).filter(|&e| e <= self.data.len());
        match end {
            Some(end) => {
                let s = &self.data[self.pos..end];
                self.pos = end;
                Ok(s)
            }
            None => Err(Error::UnexpectedEof {
                offset: self.pos,
                needed: n,
                available: self.remaining(),
            }),
        }
    }

    /// Read a fixed-size array.
    pub fn array<const N: usize>(&mut self) -> Result<[u8; N]> {
        let s = self.bytes(N)?;
        let mut a = [0u8; N];
        a.copy_from_slice(s);
        Ok(a)
    }

    /// Read one byte.
    pub fn u8(&mut self) -> Result<u8> {
        Ok(self.array::<1>()?[0])
    }

    /// Read a `u16` in the reader's byte order.
    pub fn u16(&mut self) -> Result<u16> {
        let a = self.array()?;
        Ok(self.order.u16(a))
    }

    /// Read an `i16` in the reader's byte order.
    pub fn i16(&mut self) -> Result<i16> {
        Ok(self.u16()? as i16)
    }

    /// Read a `u32` in the reader's byte order.
    pub fn u32(&mut self) -> Result<u32> {
        let a = self.array()?;
        Ok(self.order.u32(a))
    }

    /// Read an `i32` in the reader's byte order.
    pub fn i32(&mut self) -> Result<i32> {
        Ok(self.u32()? as i32)
    }

    /// Read a `u32` in big-endian order regardless of the reader's order.
    pub fn u32_be(&mut self) -> Result<u32> {
        Ok(u32::from_be_bytes(self.array()?))
    }

    /// Read an `i32` and require it to be non-negative, returning it as `usize`.
    pub fn len_i32(&mut self, what: &'static str) -> Result<usize> {
        let v = self.i32()?;
        usize::try_from(v).map_err(|_| Error::invalid(format!("negative {what}: {v}")))
    }
}

/// A growable byte buffer with byte-order aware writes.
#[derive(Debug, Clone, Default)]
pub struct ByteWriter {
    buf: Vec<u8>,
    order: ByteOrder,
}

impl ByteWriter {
    /// New empty writer.
    pub fn new(order: ByteOrder) -> Self {
        Self {
            buf: Vec::new(),
            order,
        }
    }

    /// New writer with capacity.
    pub fn with_capacity(order: ByteOrder, cap: usize) -> Self {
        Self {
            buf: Vec::with_capacity(cap),
            order,
        }
    }

    /// The byte order used for multi-byte writes.
    pub fn order(&self) -> ByteOrder {
        self.order
    }

    /// Number of bytes written so far.
    pub fn len(&self) -> usize {
        self.buf.len()
    }

    /// Whether nothing has been written.
    pub fn is_empty(&self) -> bool {
        self.buf.is_empty()
    }

    /// Append raw bytes.
    pub fn bytes(&mut self, b: &[u8]) -> &mut Self {
        self.buf.extend_from_slice(b);
        self
    }

    /// Append one byte.
    pub fn u8(&mut self, v: u8) -> &mut Self {
        self.buf.push(v);
        self
    }

    /// Append a `u16`.
    pub fn u16(&mut self, v: u16) -> &mut Self {
        let b = self.order.u16_bytes(v);
        self.bytes(&b)
    }

    /// Append a `u32`.
    pub fn u32(&mut self, v: u32) -> &mut Self {
        let b = self.order.u32_bytes(v);
        self.bytes(&b)
    }

    /// Append an `i32`.
    pub fn i32(&mut self, v: i32) -> &mut Self {
        self.u32(v as u32)
    }

    /// Append a big-endian `u32`.
    pub fn u32_be(&mut self, v: u32) -> &mut Self {
        self.bytes(&v.to_be_bytes())
    }

    /// Overwrite a `u32` at `pos` (which must already have been written).
    pub fn patch_u32(&mut self, pos: usize, v: u32) -> Result<()> {
        let b = self.order.u32_bytes(v);
        let dst = pos
            .checked_add(4)
            .and_then(|end| self.buf.get_mut(pos..end))
            .ok_or_else(|| Error::invalid("patch position out of range"))?;
        dst.copy_from_slice(&b);
        Ok(())
    }

    /// Borrow the written bytes.
    pub fn as_slice(&self) -> &[u8] {
        &self.buf
    }

    /// Take the written bytes.
    pub fn into_vec(self) -> Vec<u8> {
        self.buf
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_both_orders() {
        let d = [0x01, 0x02, 0x03, 0x04];
        assert_eq!(
            ByteReader::new(&d, ByteOrder::Little).u32().unwrap(),
            0x0403_0201
        );
        assert_eq!(
            ByteReader::new(&d, ByteOrder::Big).u32().unwrap(),
            0x0102_0304
        );
        assert_eq!(ByteReader::new(&d, ByteOrder::Big).u16().unwrap(), 0x0102);
    }

    #[test]
    fn eof_is_error_and_keeps_position() {
        let d = [1u8, 2, 3];
        let mut r = ByteReader::new(&d, ByteOrder::Little);
        assert!(r.u32().is_err());
        assert_eq!(r.position(), 0);
        assert_eq!(r.u16().unwrap(), 0x0201);
        assert!(r.u16().is_err());
        assert_eq!(r.u8().unwrap(), 3);
        assert!(r.u8().is_err());
        assert!(r.bytes(usize::MAX).is_err());
        assert!(r.seek(4).is_err());
    }

    #[test]
    fn negative_len_rejected() {
        let d = (-1i32).to_le_bytes();
        assert!(ByteReader::new(&d, ByteOrder::Little).len_i32("x").is_err());
    }

    #[test]
    fn bo_osk_prefix() {
        let (mut r, osk) = ByteReader::with_bo_osk(&[0, 1, 3, 3, 0, 9], "T").unwrap();
        assert_eq!((r.order(), osk, r.position()), (ByteOrder::Big, 0x0303, 4));
        assert_eq!(r.u16().unwrap(), 9);
        let (r, osk) = ByteReader::with_bo_osk(&[1, 0, 5, 1], "T").unwrap();
        assert_eq!((r.order(), osk), (ByteOrder::Little, 0x0105));
        assert!(ByteReader::with_bo_osk(&[1, 0, 5], "T").is_err());
        assert!(ByteReader::with_bo_osk(&[1], "T").is_err());
        let e = ByteReader::with_bo_osk(&[2, 2, 0, 0], "THING").unwrap_err();
        assert!(e.to_string().contains("THING"), "{e}");
    }

    #[test]
    fn bo_marker() {
        assert_eq!(ByteOrder::from_bo_bytes([1, 0]), Some(ByteOrder::Little));
        assert_eq!(ByteOrder::from_bo_bytes([0, 1]), Some(ByteOrder::Big));
        assert_eq!(ByteOrder::from_bo_bytes([1, 1]), None);
        assert_eq!(ByteOrder::Big.bo_bytes(), [0, 1]);
    }

    #[test]
    fn writer_roundtrip() {
        let mut w = ByteWriter::new(ByteOrder::Big);
        w.u16(0x0102).u32(0x0304_0506).u8(7);
        w.patch_u32(2, 0xAABB_CCDD).unwrap();
        assert!(w.patch_u32(5, 0).is_err());
        assert_eq!(w.as_slice(), &[1, 2, 0xAA, 0xBB, 0xCC, 0xDD, 7]);
    }
}
