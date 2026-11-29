//! Backend-neutral image buffers.

use mm_core::{Error, Result};

use crate::palette::Palette;

/// Largest width or height accepted when decoding (BRender and Kauai use 16-bit or
/// smaller sizes for everything 3DMM ships; this only bounds hostile input).
pub const MAX_DIMENSION: u32 = 16384;
/// Largest pixel count accepted when decoding (64 Mi pixels).
pub const MAX_PIXELS: usize = 1 << 26;

/// Checks `w × h` against [`MAX_DIMENSION`] / [`MAX_PIXELS`] and returns the pixel count.
pub fn checked_area(w: u32, h: u32) -> Result<usize> {
    if w > MAX_DIMENSION || h > MAX_DIMENSION {
        return Err(Error::too_large(format!(
            "image {w}x{h} exceeds size limit"
        )));
    }
    let n = w as usize * h as usize;
    if n > MAX_PIXELS {
        return Err(Error::too_large(format!(
            "image {w}x{h} exceeds pixel limit"
        )));
    }
    Ok(n)
}

/// An 8-bit palettized image, row-major, top row first, `width` bytes per row.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IndexedImage {
    pub width: u32,
    pub height: u32,
    /// Palette indices. Transparent pixels hold [`IndexedImage::fill`]-independent values
    /// (decoders write 0 there); look at `opaque` to tell them apart.
    pub pixels: Vec<u8>,
    /// Per-pixel opacity (`true` = drawn). `None` means every pixel is opaque.
    pub opaque: Option<Vec<bool>>,
}

impl IndexedImage {
    /// A fully opaque image filled with `index`.
    pub fn new(width: u32, height: u32, index: u8) -> Result<Self> {
        let n = checked_area(width, height)?;
        Ok(IndexedImage {
            width,
            height,
            pixels: vec![index; n],
            opaque: None,
        })
    }

    /// An image whose pixels are all transparent.
    pub fn transparent(width: u32, height: u32) -> Result<Self> {
        let n = checked_area(width, height)?;
        Ok(IndexedImage {
            width,
            height,
            pixels: vec![0; n],
            opaque: Some(vec![false; n]),
        })
    }

    /// Wraps existing pixels (fully opaque). Fails if the length doesn't match.
    pub fn from_pixels(width: u32, height: u32, pixels: Vec<u8>) -> Result<Self> {
        if checked_area(width, height)? != pixels.len() {
            return Err(Error::invalid(
                "pixel buffer size does not match dimensions",
            ));
        }
        Ok(IndexedImage {
            width,
            height,
            pixels,
            opaque: None,
        })
    }

    /// Treats every pixel equal to `key` as transparent (as Kauai's `bTransparent` does when
    /// building an MBMP from a bitmap).
    pub fn with_color_key(mut self, key: u8) -> Self {
        self.opaque = Some(self.pixels.iter().map(|&p| p != key).collect());
        self
    }

    /// Number of pixels.
    pub fn len(&self) -> usize {
        self.pixels.len()
    }

    /// Whether the image has no pixels.
    pub fn is_empty(&self) -> bool {
        self.pixels.is_empty()
    }

    /// Whether pixel `i` (row-major) is drawn.
    pub fn is_opaque(&self, i: usize) -> bool {
        self.opaque
            .as_ref()
            .is_none_or(|o| o.get(i).copied().unwrap_or(false))
    }

    /// Pixel `(x, y)`: `Some(index)` if opaque, `None` if transparent or out of bounds.
    pub fn get(&self, x: u32, y: u32) -> Option<u8> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let i = y as usize * self.width as usize + x as usize;
        self.is_opaque(i).then(|| self.pixels[i])
    }

    /// Straight-alpha RGBA8 (transparent pixels are `[0, 0, 0, 0]`).
    pub fn to_rgba(&self, palette: &Palette) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.pixels.len() * 4);
        for (i, &p) in self.pixels.iter().enumerate() {
            if self.is_opaque(i) {
                let [r, g, b] = palette.get(p);
                out.extend_from_slice(&[r, g, b, 255]);
            } else {
                out.extend_from_slice(&[0, 0, 0, 0]);
            }
        }
        out
    }

    /// Composites onto an RGBA buffer of the same size (transparent pixels keep `dst`).
    pub fn draw_over_rgba(&self, palette: &Palette, dst: &mut [u8]) {
        for (i, (px, &p)) in dst
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(&self.pixels)
            .enumerate()
        {
            if self.is_opaque(i) {
                let [r, g, b] = palette.get(p);
                *px = [r, g, b, 255];
            }
        }
    }

    /// Converts to an RGBA image with `palette`.
    pub fn to_rgba_image(&self, palette: &Palette) -> RgbaImage {
        RgbaImage {
            width: self.width,
            height: self.height,
            rgba: self.to_rgba(palette),
        }
    }

    /// Counts how often each index is used by opaque pixels.
    pub fn histogram(&self) -> [u64; 256] {
        let mut h = [0u64; 256];
        for (i, &p) in self.pixels.iter().enumerate() {
            if self.is_opaque(i) {
                h[p as usize] += 1;
            }
        }
        h
    }
}

/// A straight-alpha RGBA8 image, row-major, top row first.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RgbaImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// An 8-bit greyscale image (e.g. a depth visualisation).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GrayImage {
    pub width: u32,
    pub height: u32,
    pub luma: Vec<u8>,
}

#[cfg(feature = "image")]
mod image_crate {
    use super::{GrayImage, RgbaImage};

    impl RgbaImage {
        /// Converts to an `image::RgbaImage`.
        pub fn into_image(self) -> image::RgbaImage {
            image::RgbaImage::from_raw(self.width, self.height, self.rgba)
                .expect("RgbaImage buffer length matches its size")
        }
    }

    impl GrayImage {
        /// Converts to an `image::GrayImage`.
        pub fn into_image(self) -> image::GrayImage {
            image::GrayImage::from_raw(self.width, self.height, self.luma)
                .expect("GrayImage buffer length matches its size")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_and_rgba() {
        let img = IndexedImage::from_pixels(2, 1, vec![5, 0])
            .unwrap()
            .with_color_key(0);
        assert_eq!(img.get(0, 0), Some(5));
        assert_eq!(img.get(1, 0), None);
        let mut p = Palette::black();
        p.colors[5] = [1, 2, 3];
        assert_eq!(img.to_rgba(&p), vec![1, 2, 3, 255, 0, 0, 0, 0]);
    }

    #[test]
    fn limits() {
        assert!(IndexedImage::new(MAX_DIMENSION + 1, 1, 0).is_err());
        assert!(IndexedImage::new(MAX_DIMENSION, MAX_DIMENSION, 0).is_err());
        assert!(IndexedImage::from_pixels(2, 2, vec![0; 3]).is_err());
    }
}
