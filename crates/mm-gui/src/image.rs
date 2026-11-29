//! Still pictures (thumbnails, icons) drawn from CPU RGBA pixels.
//!
//! Rune mechanism: one [`rune::Pixels`] handle per picture, set once. The atlas keeps a
//! slot for each picture shown, so a few hundred thumbnails cost one or two atlas pages.

use rune::{El, ImageFilter, Pixels, el};

/// A picture to show in the UI. Cheap to clone (clones share the pixels).
#[derive(Clone, Default)]
pub struct Image {
    pixels: Pixels,
}

impl std::fmt::Debug for Image {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Image").field("size", &self.size()).finish()
    }
}

impl Image {
    /// A picture of `width × height` straight-alpha sRGB RGBA pixels; `None` if `rgba` does
    /// not hold exactly that many pixels or a side is 0 or over 16384.
    pub fn from_rgba(width: u32, height: u32, rgba: Vec<u8>) -> Option<Image> {
        let ok = (1..=16384).contains(&width)
            && (1..=16384).contains(&height)
            && rgba.len() as u64 == u64::from(width) * u64::from(height) * 4;
        if !ok {
            return None;
        }
        let pixels = Pixels::new();
        pixels.set(width, height, rgba);
        Some(Image { pixels })
    }

    /// Size in pixels (`(0, 0)` for the default, empty picture).
    pub fn size(&self) -> (u32, u32) {
        self.pixels.size()
    }

    /// The picture drawn `w × h` points large with hard pixel edges.
    pub fn element(&self, w: f32, h: f32) -> El {
        el().pixels(&self.pixels)
            .size(w, h)
            .image_filter(ImageFilter::Nearest)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_are_checked() {
        assert!(Image::from_rgba(2, 2, vec![0; 16]).is_some());
        assert_eq!(Image::from_rgba(2, 3, vec![0; 24]).unwrap().size(), (2, 3));
        assert!(Image::from_rgba(2, 2, vec![0; 15]).is_none());
        assert!(Image::from_rgba(0, 2, Vec::new()).is_none());
        assert_eq!(Image::default().size(), (0, 0));
    }
}
