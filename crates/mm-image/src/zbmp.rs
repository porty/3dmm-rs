//! `ZBMP` chunks: pre-rendered 16-bit Z buffers for backgrounds (`BREN/INC/ZBMP.H`,
//! `BREN/ZBMP.CPP`).
//!
//! Layout: a 12-byte `ZBMPF` header (`bo, osk, xpLeft, ypTop, dxp, dyp`, all `short`)
//! followed by exactly `dxp × dyp` 16-bit depth values. `ZBMP::PzbmpRead` never byte-swaps
//! (it was only ever used with little-endian data); we honour `bo` for both header and
//! pixels.
//!
//! # Depth values
//!
//! The words are BRender Z-buffer values exactly as the fixed-point Z-buffer renderer
//! writes them, so `BWLD::FSetBackground` can copy them straight into its Z buffer. They
//! are **not linear in distance**: for a point `d` units in front of a camera with planes
//! `hither`/`yon`, BRender's perspective divide (`PERSP_DIV_Z`, a 1.31 fraction whose top
//! 16 bits are stored) gives
//!
//! ```text
//! word = floor(32768 · ndc_z),   ndc_z = A − B/d,
//! A = (yon + hither) / (yon − hither),   B = 2 · yon · hither / (yon − hither)
//! ```
//!
//! i.e. −32768 at `hither`, 0 at `d = 2·yon·hither/(yon+hither)` (≈ 2 units for 3DMM's
//! 1 / 5000 planes) and +32768 (saturating to 0x7FFF) at `yon`. Words are compared
//! unsigned, smaller is nearer. (BRender's floating-point build scales by 32767 instead;
//! 3DMM uses the fixed-point build.) [`Zbmp::EMPTY`] (`0xFFFF`, what
//! `ZBMP::PzbmpNew` clears to) is a sentinel for "nothing here", not the far plane, which
//! is 0x7FFF. Every shipped value lies in 14775..=32660. [`depth_constants`],
//! [`Zbmp::depth_for`] and [`Zbmp::distance_for`] convert between distance and words.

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

/// `(A, B)` of BRender's depth mapping `ndc_z = A − B/d` for the given planes (see the
/// module docs). Computed in `f64` and rounded once, so renderers sharing it agree bit
/// for bit.
pub fn depth_constants(hither: f32, yon: f32) -> (f32, f32) {
    let (h, y) = (hither as f64, yon as f64);
    let span = (y - h).max(1e-9);
    (((y + h) / span) as f32, (2.0 * y * h / span) as f32)
}

impl Zbmp {
    /// The "empty" sentinel (`ZBMP::PzbmpNew` clears to `0xFF` bytes). Not a depth: the
    /// far plane is 0x7FFF.
    pub const EMPTY: u16 = 0xFFFF;
    /// Older name of [`Zbmp::EMPTY`] (it is a sentinel, not the far plane).
    pub const FAR: u16 = Self::EMPTY;

    /// The Z-buffer word BRender stores for a point `d` units in front of a camera with
    /// planes `hither`/`yon`: `floor(32768 · (A − B/d))`, saturated to the 16-bit range and
    /// stored as two's complement (points nearer than ≈ 2 units get words ≥ 0x8000, as in
    /// BRender). `None` if `d` is not a positive finite number or the planes are invalid.
    pub fn depth_for(d: f32, hither: f32, yon: f32) -> Option<u16> {
        if !(d > 0.0 && d.is_finite() && hither > 0.0 && yon > hither) {
            return None;
        }
        let (a, b) = depth_constants(hither, yon);
        let w = ((a - b / d) * 32768.0).floor().clamp(-32768.0, 32767.0);
        Some(w as i16 as u16)
    }

    /// The normalised depth `ndc_z = word / 32768` of a stored word, or `None` for
    /// [`Zbmp::EMPTY`] and other words ≥ 0x8000 (empty, or nearer than ≈ 2 units).
    pub fn ndc_of(word: u16) -> Option<f32> {
        (word < 0x8000).then(|| word as f32 / 32768.0)
    }

    /// The inverse of [`depth_for`](Self::depth_for): the distance in front of the camera
    /// of a stored word (to within one word's quantisation), or `None` where
    /// [`ndc_of`](Self::ndc_of) is `None` or the word maps beyond `yon`.
    pub fn distance_for(word: u16, hither: f32, yon: f32) -> Option<f32> {
        let ndc = Self::ndc_of(word)?;
        let (a, b) = depth_constants(hither, yon);
        let den = a - ndc;
        (den > 1e-9).then(|| b / den)
    }

    /// Parses a `ZBMP` payload; the size must match the header exactly (`PzbmpRead`).
    pub fn parse(data: &[u8]) -> Result<Self> {
        if data.len() < HEADER_SIZE {
            return Err(Error::invalid("ZBMP: shorter than its header"));
        }
        let (mut r, osk) = ByteReader::with_bo_osk(data, "ZBMP")?;
        let order = r.order();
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

    /// A buffer of the given size cleared to [`Zbmp::EMPTY`] (`ZBMP::PzbmpNew`).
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
        if x >= self.width as u32 || y >= self.height as u32 {
            return None;
        }
        // `depth` is a public field: tolerate one shorter than `width × height`.
        self.depth
            .get(y as usize * self.width as usize + x as usize)
            .copied()
    }

    /// Smallest and largest depth that isn't [`Zbmp::EMPTY`], if any.
    pub fn range(&self) -> Option<(u16, u16)> {
        let mut it = self.depth.iter().copied().filter(|&d| d != Self::EMPTY);
        let first = it.next()?;
        Some(it.fold((first, first), |(lo, hi), d| (lo.min(d), hi.max(d))))
    }

    /// A greyscale visualisation: near is bright, far is dark, [`Zbmp::EMPTY`] is black.
    /// With `normalize`, the used depth range is stretched to the full grey scale. The
    /// grey is linear in the stored word, which is not linear in distance.
    pub fn to_gray(&self, normalize: bool) -> GrayImage {
        let (lo, hi) = if normalize {
            self.range().unwrap_or((0, Self::EMPTY - 1))
        } else {
            (0, Self::EMPTY - 1)
        };
        let span = (hi - lo).max(1) as f32;
        let luma = self
            .depth
            .iter()
            .map(|&d| {
                if d == Self::EMPTY {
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

    #[test]
    fn depth_mapping_is_brenders() {
        let (h, y) = (1.0, 5000.0);
        // Endpoints: hither is the most negative word, yon saturates, ~2 units is 0.
        assert_eq!(Zbmp::depth_for(1.0, h, y), Some(0x8000));
        assert_eq!(Zbmp::depth_for(5000.0, h, y), Some(0x7FFF));
        assert_eq!(Zbmp::depth_for(2.0 * y * h / (y + h), h, y), Some(0));
        // Non-linear: most of the word range is spent close to the camera.
        let w10 = Zbmp::depth_for(10.0, h, y).unwrap();
        let w100 = Zbmp::depth_for(100.0, h, y).unwrap();
        assert!(
            w10 > 26_000 && w100 > 32_000 && w100 < 0x7FFF,
            "{w10} {w100}"
        );
        for d in [3.0f32, 10.0, 30.0, 100.0, 1000.0] {
            let w = Zbmp::depth_for(d, h, y).unwrap();
            let back = Zbmp::distance_for(w, h, y).unwrap();
            let next = Zbmp::distance_for(w + 1, h, y).unwrap();
            assert!(
                back <= d * 1.0001 && d <= next * 1.0001,
                "{d}: {back}..{next}"
            );
        }
        assert_eq!(Zbmp::distance_for(Zbmp::EMPTY, h, y), None);
        assert_eq!(Zbmp::ndc_of(0x8000), None);
        assert_eq!(Zbmp::ndc_of(16384), Some(0.5));
        assert_eq!(Zbmp::depth_for(0.0, h, y), None);
        assert_eq!(Zbmp::depth_for(f32::NAN, h, y), None);
        assert_eq!(Zbmp::depth_for(5.0, 2.0, 1.0), None);
    }
}
