//! `ZBMP` chunks: pre-rendered 16-bit Z buffers for backgrounds (`BREN/INC/ZBMP.H`,
//! `BREN/ZBMP.CPP`).
//!
//! Layout: a 12-byte `ZBMPF` header (`bo, osk, xpLeft, ypTop, dxp, dyp`, all `short`)
//! followed by exactly `dxp × dyp` 16-bit depth values. `ZBMP::PzbmpRead` never byte-swaps
//! (it was only ever used with little-endian data); we honour `bo` for both header and
//! pixels. Depths are BRender Z-buffer values: smaller is nearer, `0xFFFF` is the far plane
//! (`ZBMP::PzbmpNew` clears to `0xFF` bytes).

use mm_core::{ByteOrder, ByteReader, ByteWriter, Error, Result};

use crate::image::{GrayImage, checked_area};

/// Size of `ZBMPF` on file.
pub const HEADER_SIZE: usize = 12;

/// A parsed depth buffer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Zbmp {
    pub order: ByteOrder,
    pub osk: u16,
    pub left: i16,
    pub top: i16,
    pub width: u16,
    pub height: u16,
    /// `width × height` depths, row-major, top row first.
    pub depth: Vec<u16>,
}

impl Zbmp {
    /// The far-plane value (empty depth).
    pub const FAR: u16 = 0xFFFF;

    /// Parses a `ZBMP` payload; the size must match the header exactly (`PzbmpRead`).
    pub fn parse(data: &[u8]) -> Result<Self> {
        if data.len() < HEADER_SIZE {
            return Err(Error::invalid("ZBMP: shorter than its header"));
        }
        let order = ByteOrder::from_bo_bytes([data[0], data[1]])
            .ok_or_else(|| Error::invalid("ZBMP: bad byte-order marker"))?;
        let mut r = ByteReader::new(data, order);
        r.skip(2)?;
        let osk = r.u16()?;
        let left = r.i16()?;
        let top = r.i16()?;
        let (Ok(width), Ok(height)) = (u16::try_from(r.i16()?), u16::try_from(r.i16()?)) else {
            return Err(Error::invalid("ZBMP: negative size"));
        };
        let n = checked_area(width as u32, height as u32)?;
        if r.remaining() != n * 2 {
            return Err(Error::invalid(format!(
                "ZBMP: {width}x{height} needs {} data bytes, chunk has {}",
                n * 2,
                r.remaining()
            )));
        }
        let depth = r
            .rest()
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&b| order.u16(b))
            .collect();
        Ok(Zbmp {
            order,
            osk,
            left,
            top,
            width,
            height,
            depth,
        })
    }

    /// A buffer of the given size cleared to [`Zbmp::FAR`] (`ZBMP::PzbmpNew`).
    pub fn new(width: u16, height: u16) -> Result<Self> {
        let n = checked_area(width as u32, height as u32)?;
        Ok(Zbmp {
            order: ByteOrder::Little,
            osk: mm_core::Osk::SbWin.to_u16(),
            left: 0,
            top: 0,
            width,
            height,
            depth: vec![Self::FAR; n],
        })
    }

    /// Serializes (`ZBMP::FWrite`).
    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        if self.depth.len() != self.width as usize * self.height as usize {
            return Err(Error::invalid("ZBMP: depth buffer size mismatch"));
        }
        if self.width > i16::MAX as u16 || self.height > i16::MAX as u16 {
            return Err(Error::too_large("ZBMP: dimensions exceed 32767"));
        }
        let mut w = ByteWriter::with_capacity(self.order, HEADER_SIZE + self.depth.len() * 2);
        w.bytes(&self.order.bo_bytes()).u16(self.osk);
        for v in [self.left as u16, self.top as u16, self.width, self.height] {
            w.u16(v);
        }
        for &d in &self.depth {
            w.u16(d);
        }
        Ok(w.into_vec())
    }

    /// Depth at `(x, y)`.
    pub fn get(&self, x: u32, y: u32) -> Option<u16> {
        (x < self.width as u32 && y < self.height as u32)
            .then(|| self.depth[y as usize * self.width as usize + x as usize])
    }

    /// Smallest and largest depth that isn't [`Zbmp::FAR`], if any.
    pub fn range(&self) -> Option<(u16, u16)> {
        let mut it = self.depth.iter().copied().filter(|&d| d != Self::FAR);
        let first = it.next()?;
        Some(it.fold((first, first), |(lo, hi), d| (lo.min(d), hi.max(d))))
    }

    /// A greyscale visualisation: near is bright, far is dark, [`Zbmp::FAR`] is black.
    /// With `normalize`, the used depth range is stretched to the full grey scale.
    pub fn to_gray(&self, normalize: bool) -> GrayImage {
        let (lo, hi) = if normalize {
            self.range().unwrap_or((0, Self::FAR - 1))
        } else {
            (0, Self::FAR - 1)
        };
        let span = (hi - lo).max(1) as f32;
        let luma = self
            .depth
            .iter()
            .map(|&d| {
                if d == Self::FAR {
                    0
                } else {
                    let t = (d.saturating_sub(lo)) as f32 / span;
                    (255.0 - t.clamp(0.0, 1.0) * 223.0).round() as u8
                }
            })
            .collect();
        GrayImage {
            width: self.width as u32,
            height: self.height as u32,
            luma,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_and_viz() {
        let mut z = Zbmp::new(3, 2).unwrap();
        z.depth = vec![100, 200, 300, Zbmp::FAR, 150, 250];
        let b = z.to_bytes().unwrap();
        assert_eq!(b.len(), HEADER_SIZE + 12);
        assert_eq!(Zbmp::parse(&b).unwrap(), z);
        z.order = ByteOrder::Big;
        assert_eq!(Zbmp::parse(&z.to_bytes().unwrap()).unwrap(), z);
        assert_eq!(z.range(), Some((100, 300)));
        let g = z.to_gray(true);
        assert_eq!(g.luma[0], 255);
        assert_eq!(g.luma[2], 32);
        assert_eq!(g.luma[3], 0);
        assert!(Zbmp::parse(&b[..b.len() - 2]).is_err());
    }
}
