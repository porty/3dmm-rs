//! A CPU-side RGBA framebuffer that software renderers draw into. Nothing here depends on the
//! GUI backend.

/// Straight-alpha sRGB RGBA8 pixels, row-major, top row first, `width * 4` bytes per row.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Framebuffer {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl Framebuffer {
    /// A buffer of the given size filled with opaque black.
    pub fn new(width: u32, height: u32) -> Self {
        let mut fb = Framebuffer {
            width,
            height,
            rgba: Vec::new(),
        };
        fb.ensure_len();
        fb
    }

    /// Bytes the buffer must hold for its size.
    pub fn byte_len(&self) -> usize {
        self.width as usize * self.height as usize * 4
    }

    /// Resizes `rgba` to match `width`/`height` (new bytes are opaque black). Cheap when the
    /// length already matches, which is the steady state when the buffer is recycled through
    /// [`crate::FramebufferView::present`].
    pub fn ensure_len(&mut self) {
        let len = self.byte_len();
        if self.rgba.len() != len {
            self.rgba.clear();
            self.rgba.resize(len, 0);
            for px in self.rgba.as_chunks_mut::<4>().0 {
                px[3] = 255;
            }
        }
    }

    /// Changes the size, keeping the allocation where possible. Contents are undefined
    /// afterwards (callers redraw the whole frame).
    pub fn resize(&mut self, width: u32, height: u32) {
        self.width = width;
        self.height = height;
        self.ensure_len();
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
            self.rgba[i..i + 4].copy_from_slice(&rgba);
        }
    }

    /// Reads one pixel, or `None` out of bounds.
    pub fn get(&self, x: u32, y: u32) -> Option<[u8; 4]> {
        if x < self.width && y < self.height {
            let i = (y as usize * self.width as usize + x as usize) * 4;
            Some([
                self.rgba[i],
                self.rgba[i + 1],
                self.rgba[i + 2],
                self.rgba[i + 3],
            ])
        } else {
            None
        }
    }

    /// Expands an 8-bit palettized image (as 3DMM's renderer produces) into this buffer,
    /// resizing it to `width`×`height`. `palette` maps each index to RGBA; indices past its end
    /// draw transparent black.
    pub fn blit_indexed(&mut self, width: u32, height: u32, indices: &[u8], palette: &[[u8; 4]]) {
        self.resize(width, height);
        for (dst, &i) in self.rgba.as_chunks_mut::<4>().0.iter_mut().zip(indices) {
            *dst = *palette.get(i as usize).unwrap_or(&[0, 0, 0, 0]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_is_opaque_black_and_sized() {
        let fb = Framebuffer::new(3, 2);
        assert_eq!(fb.rgba.len(), 24);
        assert_eq!(fb.get(2, 1), Some([0, 0, 0, 255]));
        assert_eq!(fb.get(3, 0), None);
    }

    #[test]
    fn put_ignores_out_of_bounds() {
        let mut fb = Framebuffer::new(2, 2);
        fb.put(-1, 0, [1, 2, 3, 4]);
        fb.put(2, 0, [1, 2, 3, 4]);
        fb.put(1, 1, [9, 8, 7, 6]);
        assert_eq!(fb.get(1, 1), Some([9, 8, 7, 6]));
    }

    #[test]
    fn indexed_blit_uses_palette() {
        let mut fb = Framebuffer::default();
        fb.blit_indexed(2, 1, &[1, 7], &[[0, 0, 0, 255], [10, 20, 30, 255]]);
        assert_eq!(fb.get(0, 0), Some([10, 20, 30, 255]));
        assert_eq!(fb.get(1, 0), Some([0, 0, 0, 0]));
    }
}
