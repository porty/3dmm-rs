//! `TMAP` chunks: BRender pixel maps used as textures (`BREN/INC/TMAP.H`, `BREN/TMAP.CPP`).
//!
//! Layout: a 20-byte `TMAPF` header followed by `cbRow × dyp` pixel bytes. The header
//! mirrors the fields of a `br_pixelmap` (`BREN/INC/PIXELMAP.H`); all 3DMM textures are
//! `BR_PMT_INDEX_8` indexing the studio palette ([`crate::Palette::studio`]).

use mm_core::{ByteOrder, ByteReader, ByteWriter, Error, Result};

use crate::image::{IndexedImage, checked_area};

/// Size of `TMAPF` on file.
pub const HEADER_SIZE: usize = 20;

/// `br_pixelmap.type` values (`BR_PMT_*`, `PIXELMAP.H`).
pub mod pixel_type {
    pub const INDEX_1: u8 = 0;
    pub const INDEX_2: u8 = 1;
    pub const INDEX_4: u8 = 2;
    pub const INDEX_8: u8 = 3;
    pub const RGB_555: u8 = 4;
    pub const RGB_565: u8 = 5;
    pub const RGB_888: u8 = 6;
    pub const RGBX_888: u8 = 7;
    pub const RGBA_8888: u8 = 8;
    pub const DEPTH_16: u8 = 11;
}

/// `br_pixelmap.flags` values (`BR_PMF_*`).
pub mod flags {
    pub const NO_ACCESS: u8 = 0x01;
    pub const LINEAR: u8 = 0x02;
    pub const ROW_WHOLEPIXELS: u8 = 0x04;
}

/// A parsed texture map.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tmap {
    pub order: ByteOrder,
    pub osk: u16,
    /// `row_bytes` (`cbRow`): bytes per stored row; may exceed `width`.
    pub row_bytes: u16,
    /// `type` (`BR_PMT_*`).
    pub pixel_type: u8,
    /// `flags` (`BR_PMF_*`; `PtmapNew` sets `BR_PMF_LINEAR`).
    pub flags: u8,
    /// `base_x`, `base_y`.
    pub base_x: i16,
    pub base_y: i16,
    pub width: u16,
    pub height: u16,
    /// `origin_x`, `origin_y`.
    pub origin_x: i16,
    pub origin_y: i16,
    /// `row_bytes × height` bytes.
    pub pixels: Vec<u8>,
    /// Bytes after the pixel data (ignored by `TMAP::PtmapRead`; kept for round trips).
    pub trailing: Vec<u8>,
}

impl Tmap {
    /// Parses a `TMAP` payload (`TMAP::PtmapRead`), requiring the pixel data to be present.
    pub fn parse(data: &[u8]) -> Result<Self> {
        if data.len() < HEADER_SIZE {
            return Err(Error::invalid("TMAP: shorter than its header"));
        }
        // PtmapRead swaps whenever bo != kboCur; we require a valid marker.
        let order = ByteOrder::from_bo_bytes([data[0], data[1]])
            .ok_or_else(|| Error::invalid("TMAP: bad byte-order marker"))?;
        let mut r = ByteReader::new(data, order);
        r.skip(2)?;
        let osk = r.u16()?;
        let row_bytes = r.i16()?;
        let pixel_type = r.u8()?;
        let flags = r.u8()?;
        let base_x = r.i16()?;
        let base_y = r.i16()?;
        let width = r.i16()?;
        let height = r.i16()?;
        let origin_x = r.i16()?;
        let origin_y = r.i16()?;
        let (Ok(row_bytes), Ok(width), Ok(height)) = (
            u16::try_from(row_bytes),
            u16::try_from(width),
            u16::try_from(height),
        ) else {
            return Err(Error::invalid("TMAP: negative size"));
        };
        let n = checked_area(row_bytes as u32, height as u32)?;
        let pixels = r
            .bytes(n)
            .map_err(|_| Error::invalid("TMAP: pixel data truncated"))?
            .to_vec();
        Ok(Tmap {
            order,
            osk,
            row_bytes,
            pixel_type,
            flags,
            base_x,
            base_y,
            width,
            height,
            origin_x,
            origin_y,
            pixels,
            trailing: r.rest().to_vec(),
        })
    }

    /// Serializes (`TMAP::FWrite`), including any [`Tmap::trailing`] bytes.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut w = ByteWriter::with_capacity(
            self.order,
            HEADER_SIZE + self.pixels.len() + self.trailing.len(),
        );
        w.bytes(&self.order.bo_bytes()).u16(self.osk);
        w.u16(self.row_bytes).u8(self.pixel_type).u8(self.flags);
        for v in [
            self.base_x,
            self.base_y,
            self.width as i16,
            self.height as i16,
            self.origin_x,
            self.origin_y,
        ] {
            w.u16(v as u16);
        }
        w.bytes(&self.pixels).bytes(&self.trailing);
        w.into_vec()
    }

    /// A new 8-bit texture from an image (`TMAP::PtmapNew`: `row_bytes = width`, linear,
    /// zero base and origin). Transparency is ignored.
    pub fn from_image(img: &IndexedImage) -> Result<Self> {
        let (Ok(width), Ok(height)) = (i16::try_from(img.width), i16::try_from(img.height)) else {
            return Err(Error::too_large("TMAP: dimensions exceed 32767"));
        };
        if img.pixels.len() != img.width as usize * img.height as usize {
            return Err(Error::invalid("TMAP: pixel buffer size mismatch"));
        }
        Ok(Tmap {
            order: ByteOrder::Little,
            osk: mm_core::Osk::SbWin.to_u16(),
            row_bytes: width as u16,
            pixel_type: pixel_type::INDEX_8,
            flags: flags::LINEAR,
            base_x: 0,
            base_y: 0,
            width: width as u16,
            height: height as u16,
            origin_x: 0,
            origin_y: 0,
            pixels: img.pixels.clone(),
            trailing: Vec::new(),
        })
    }

    /// Decodes an 8-bit indexed texture into a `width × height` image (fully opaque).
    pub fn to_image(&self) -> Result<IndexedImage> {
        if self.pixel_type != pixel_type::INDEX_8 {
            return Err(Error::unsupported(format!(
                "TMAP: pixel type {} (only BR_PMT_INDEX_8)",
                self.pixel_type
            )));
        }
        if self.width > self.row_bytes {
            return Err(Error::invalid("TMAP: width exceeds row bytes"));
        }
        let (w, stride) = (self.width as usize, self.row_bytes as usize);
        let mut pixels = Vec::with_capacity(w * self.height as usize);
        for row in self
            .pixels
            .chunks_exact(stride.max(1))
            .take(self.height as usize)
        {
            pixels.extend_from_slice(&row[..w]);
        }
        if stride == 0 {
            pixels.clear();
        }
        IndexedImage::from_pixels(self.width as u32, self.height as u32, pixels)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let img = IndexedImage::from_pixels(3, 2, vec![1, 2, 3, 4, 5, 6]).unwrap();
        let t = Tmap::from_image(&img).unwrap();
        let b = t.to_bytes();
        assert_eq!(b.len(), HEADER_SIZE + 6);
        let p = Tmap::parse(&b).unwrap();
        assert_eq!(p, t);
        assert_eq!(p.to_image().unwrap(), img);
        let mut be = t.clone();
        be.order = ByteOrder::Big;
        assert_eq!(Tmap::parse(&be.to_bytes()).unwrap(), be);
    }

    #[test]
    fn stride_and_errors() {
        let mut t =
            Tmap::from_image(&IndexedImage::from_pixels(2, 2, vec![1, 2, 3, 4]).unwrap()).unwrap();
        t.row_bytes = 3;
        t.pixels = vec![1, 2, 9, 3, 4, 9];
        let p = Tmap::parse(&t.to_bytes()).unwrap();
        assert_eq!(p.to_image().unwrap().pixels, vec![1, 2, 3, 4]);
        let b = t.to_bytes();
        assert!(Tmap::parse(&b[..b.len() - 1]).is_err());
        assert!(Tmap::parse(&b[..10]).is_err());
    }
}
