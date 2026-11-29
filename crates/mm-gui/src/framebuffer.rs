//! A CPU-side RGBA framebuffer that software renderers draw into. Nothing here depends on the
//! GUI backend.

use std::fmt;

/// A size [`Framebuffer`] refuses: a side over [`Framebuffer::MAX_SIDE`], or a pixel buffer
/// whose length does not match the size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SizeError {
    pub width: u32,
    pub height: u32,
    /// The buffer length offered, for [`Framebuffer::from_rgba`].
    pub len: Option<usize>,
}

impl fmt::Display for SizeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.len {
            Some(len) => write!(
                f,
                "{len} bytes do not hold a {}x{} RGBA framebuffer",
                self.width, self.height
            ),
            None => write!(
                f,
                "framebuffer size {}x{} exceeds {} pixels per side",
                self.width,
                self.height,
                Framebuffer::MAX_SIDE
            ),
        }
    }
}

impl std::error::Error for SizeError {}

/// Straight-alpha sRGB RGBA8 pixels, row-major, top row first, `width * 4` bytes per row.
///
/// The pixel buffer always holds exactly `width * height * 4` bytes: the fields are private
/// and every constructor and resize checks the size, so indexing by `(x, y)` can never go out
/// of bounds and [`crate::FramebufferView::present`] can hand the buffer to the GPU as is.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Framebuffer {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

fn byte_len(width: u32, height: u32) -> Result<usize, SizeError> {
    if width > Framebuffer::MAX_SIDE || height > Framebuffer::MAX_SIDE {
        return Err(SizeError {
            width,
            height,
            len: None,
        });
    }
    // At most 16384² × 4 = 1 GiB, which fits usize on every supported target (wasm32 too).
    Ok(width as usize * height as usize * 4)
}

impl Framebuffer {
    /// Largest width or height (16384). The GUI shows at most 8192 per side; larger buffers are
    /// for offscreen rendering.
    pub const MAX_SIDE: u32 = 16384;

    /// A buffer of the given size filled with opaque black.
    ///
    /// # Panics
    /// If a side exceeds [`Self::MAX_SIDE`]; use [`Self::try_new`] for untrusted sizes.
    pub fn new(width: u32, height: u32) -> Self {
        Self::try_new(width, height).unwrap_or_else(|e| panic!("{e}"))
    }

    /// A buffer of the given size filled with opaque black, or an error when a side exceeds
    /// [`Self::MAX_SIDE`].
    pub fn try_new(width: u32, height: u32) -> Result<Self, SizeError> {
        let mut fb = Framebuffer::default();
        fb.try_resize(width, height)?;
        Ok(fb)
    }

    /// Wraps existing pixels; `rgba` must hold exactly `width * height * 4` bytes.
    pub fn from_rgba(width: u32, height: u32, rgba: Vec<u8>) -> Result<Self, SizeError> {
        let n = byte_len(width, height)?;
        if rgba.len() != n {
            return Err(SizeError {
                width,
                height,
                len: Some(rgba.len()),
            });
        }
        Ok(Framebuffer {
            width,
            height,
            rgba,
        })
    }

    /// Width in pixels.
    pub fn width(&self) -> u32 {
        self.width
    }

    /// Height in pixels.
    pub fn height(&self) -> u32 {
        self.height
    }

    /// `(width, height)`.
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Bytes the buffer holds (`width * height * 4`).
    pub fn byte_len(&self) -> usize {
        self.rgba.len()
    }

    /// The pixels, `width * 4` bytes per row.
    pub fn rgba(&self) -> &[u8] {
        &self.rgba
    }

    /// The pixels, mutably (the length cannot change).
    pub fn rgba_mut(&mut self) -> &mut [u8] {
        &mut self.rgba
    }

    /// The pixels as `[r, g, b, a]` quads, row-major.
    pub fn pixels_mut(&mut self) -> &mut [[u8; 4]] {
        self.rgba.as_chunks_mut::<4>().0
    }

    /// One row of pixels as bytes, or `None` past the bottom.
    pub fn row_mut(&mut self, y: u32) -> Option<&mut [u8]> {
        if y >= self.height {
            return None;
        }
        let w = self.width as usize * 4;
        let start = y as usize * w;
        self.rgba.get_mut(start..start + w)
    }

    /// Takes the pixels out.
    pub fn into_rgba(self) -> Vec<u8> {
        self.rgba
    }

    /// Changes the size, keeping the allocation where possible. Contents are undefined
    /// afterwards (callers redraw the whole frame).
    ///
    /// # Panics
    /// If a side exceeds [`Self::MAX_SIDE`]; see [`Self::try_resize`].
    pub fn resize(&mut self, width: u32, height: u32) {
        self.try_resize(width, height)
            .unwrap_or_else(|e| panic!("{e}"))
    }

    /// [`Self::resize`], failing (and leaving the buffer unchanged) when a side exceeds
    /// [`Self::MAX_SIDE`].
    pub fn try_resize(&mut self, width: u32, height: u32) -> Result<(), SizeError> {
        let len = byte_len(width, height)?;
        self.width = width;
        self.height = height;
        self.fit_vec(len);
        Ok(())
    }

    /// Makes `rgba` hold `len` bytes; new bytes are opaque black. Cheap when it already does.
    fn fit_vec(&mut self, len: usize) {
        if self.rgba.len() != len {
            self.rgba.clear();
            self.rgba.resize(len, 0);
            for px in self.rgba.as_chunks_mut::<4>().0 {
                px[3] = 255;
            }
        }
    }

    /// Swaps in another pixel buffer of any length, returning the current one; the new buffer
    /// is fitted to the size (recycled frames from the GPU side may be empty or stale).
    pub(crate) fn swap_rgba(&mut self, other: Vec<u8>) -> Vec<u8> {
        let shown = std::mem::replace(&mut self.rgba, other);
        self.fit_vec(shown.len());
        shown
    }

    /// Fills every pixel with one colour.
    pub fn clear(&mut self, rgba: [u8; 4]) {
        for px in self.rgba.as_chunks_mut::<4>().0 {
            *px = rgba;
        }
    }

    /// Writes one pixel; out-of-bounds coordinates are ignored.
    #[inline]
    pub fn put(&mut self, x: i32, y: i32, rgba: [u8; 4]) {
        if x >= 0 && y >= 0 && (x as u32) < self.width && (y as u32) < self.height {
            let i = (y as usize * self.width as usize + x as usize) * 4;
            if let Some(px) = self.rgba.get_mut(i..i + 4) {
                px.copy_from_slice(&rgba);
            }
        }
    }

    /// Reads one pixel, or `None` out of bounds.
    pub fn get(&self, x: u32, y: u32) -> Option<[u8; 4]> {
        if x < self.width && y < self.height {
            let i = (y as usize * self.width as usize + x as usize) * 4;
            self.rgba.get(i..i + 4)?.try_into().ok()
        } else {
            None
        }
    }

    /// Expands an 8-bit palettized image (as 3DMM's renderer produces) into this buffer,
    /// resizing it to `width`×`height`. `palette` maps each index to RGBA; indices past its end
    /// draw transparent black, and so do pixels past the end of a short `indices` (extra
    /// indices are ignored).
    pub fn blit_indexed(
        &mut self,
        width: u32,
        height: u32,
        indices: &[u8],
        palette: &[[u8; 4]],
    ) -> Result<(), SizeError> {
        self.try_resize(width, height)?;
        let mut src = indices.iter();
        for dst in self.rgba.as_chunks_mut::<4>().0 {
            *dst = src
                .next()
                .and_then(|&i| palette.get(i as usize))
                .copied()
                .unwrap_or([0, 0, 0, 0]);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_is_opaque_black_and_sized() {
        let fb = Framebuffer::new(3, 2);
        assert_eq!(fb.rgba().len(), 24);
        assert_eq!(fb.get(2, 1), Some([0, 0, 0, 255]));
        assert_eq!(fb.get(3, 0), None);
        assert_eq!(Framebuffer::new(0, 0).byte_len(), 0);
    }

    #[test]
    fn put_ignores_out_of_bounds() {
        let mut fb = Framebuffer::new(2, 2);
        fb.put(-1, 0, [1, 2, 3, 4]);
        fb.put(2, 0, [1, 2, 3, 4]);
        fb.put(1, 1, [9, 8, 7, 6]);
        assert_eq!(fb.get(1, 1), Some([9, 8, 7, 6]));
        fb.row_mut(0).unwrap().fill(5);
        assert_eq!(fb.get(1, 0), Some([5; 4]));
        assert!(fb.row_mut(2).is_none());
    }

    #[test]
    fn sizes_are_checked() {
        assert!(Framebuffer::try_new(u32::MAX, 1).is_err());
        assert!(Framebuffer::try_new(1, Framebuffer::MAX_SIDE + 1).is_err());
        assert!(Framebuffer::try_new(Framebuffer::MAX_SIDE, 1).is_ok());
        let mut fb = Framebuffer::new(4, 4);
        assert!(fb.try_resize(u32::MAX, u32::MAX).is_err());
        assert_eq!(fb.size(), (4, 4), "a failed resize changes nothing");
        assert_eq!(fb.byte_len(), 64);
        assert!(Framebuffer::from_rgba(2, 2, vec![0; 15]).is_err());
        let fb = Framebuffer::from_rgba(2, 2, vec![7; 16]).unwrap();
        assert_eq!(fb.get(1, 1), Some([7; 4]));
        assert!(
            Framebuffer::from_rgba(u32::MAX, 2, Vec::new())
                .unwrap_err()
                .to_string()
                .contains("exceeds")
        );
    }

    #[test]
    #[should_panic(expected = "exceeds")]
    fn new_panics_clearly_on_huge_sizes() {
        let _ = Framebuffer::new(u32::MAX, u32::MAX);
    }

    #[test]
    fn swap_keeps_length_invariant() {
        let mut fb = Framebuffer::new(2, 1);
        let old = fb.swap_rgba(Vec::new());
        assert_eq!(old.len(), 8);
        assert_eq!(fb.rgba(), &[0, 0, 0, 255, 0, 0, 0, 255]);
        let old = fb.swap_rgba(vec![1; 100]);
        assert_eq!(old.len(), 8);
        assert_eq!(fb.byte_len(), 8);
    }

    #[test]
    fn indexed_blit_uses_palette() {
        let mut fb = Framebuffer::default();
        fb.blit_indexed(2, 1, &[1, 7], &[[0, 0, 0, 255], [10, 20, 30, 255]])
            .unwrap();
        assert_eq!(fb.get(0, 0), Some([10, 20, 30, 255]));
        assert_eq!(fb.get(1, 0), Some([0, 0, 0, 0]));
    }

    #[test]
    fn indexed_blit_clears_what_short_input_does_not_cover() {
        let mut fb = Framebuffer::new(3, 1);
        fb.clear([9; 4]);
        fb.blit_indexed(3, 1, &[0], &[[1, 1, 1, 255]]).unwrap();
        assert_eq!(fb.get(0, 0), Some([1, 1, 1, 255]));
        assert_eq!(fb.get(1, 0), Some([0, 0, 0, 0]), "no stale pixels");
        assert_eq!(fb.get(2, 0), Some([0, 0, 0, 0]));
        assert!(fb.blit_indexed(u32::MAX, 1, &[], &[]).is_err());
    }
}
