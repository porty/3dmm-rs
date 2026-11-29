//! Render targets: colour (8-bit indexed or RGBA), coverage and depth.

use mm_image::{Palette, RgbaImage};

/// How colours are computed and stored.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ColorMode {
    /// BRender's 8-bit output: one palette index per pixel (faithful).
    #[default]
    Indexed,
    /// The same lighting evaluated continuously in RGB: shade-ramp and shade-table steps are
    /// blended instead of truncated, optional bilinear texturing.
    TrueColor,
}

/// The largest target in pixels (keeps buffers well under 2 GiB).
pub const MAX_PIXELS: usize = 1 << 26;

/// A colour + depth buffer pair.
#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    width: u32,
    height: u32,
    mode: ColorMode,
    /// Indexed colour (indexed mode only).
    pub(crate) index: Vec<u8>,
    /// Straight-alpha RGBA (truecolor mode only).
    pub(crate) rgba: Vec<[u8; 4]>,
    /// Coverage for indexed mode: 0 = transparent (nothing drawn, no background).
    pub(crate) alpha: Vec<u8>,
    /// Normalised BRender depth (`32768 · depth` is the Z-buffer word); +∞ = empty.
    pub(crate) depth: Vec<f32>,
}

impl Target {
    /// A target of `width × height`, or `None` if a side is 0 or it exceeds [`MAX_PIXELS`].
    pub fn new(width: u32, height: u32, mode: ColorMode) -> Option<Target> {
        let n = (width as usize).checked_mul(height as usize)?;
        if n == 0 || n > MAX_PIXELS {
            return None;
        }
        let (index, alpha, rgba) = match mode {
            ColorMode::Indexed => (vec![0; n], vec![0; n], Vec::new()),
            ColorMode::TrueColor => (Vec::new(), Vec::new(), vec![[0; 4]; n]),
        };
        Some(Target {
            width,
            height,
            mode,
            index,
            rgba,
            alpha,
            depth: vec![f32::INFINITY; n],
        })
    }

    pub fn width(&self) -> u32 {
        self.width
    }
    pub fn height(&self) -> u32 {
        self.height
    }
    pub fn mode(&self) -> ColorMode {
        self.mode
    }

    /// Palette indices (indexed mode), row-major.
    pub fn indices(&self) -> Option<&[u8]> {
        (self.mode == ColorMode::Indexed).then_some(&self.index[..])
    }

    /// RGBA pixels (truecolor mode), row-major.
    pub fn rgba_pixels(&self) -> Option<&[[u8; 4]]> {
        (self.mode == ColorMode::TrueColor).then_some(&self.rgba[..])
    }

    /// The depth buffer: BRender's normalised depth `A − B/d` per pixel (+∞ where empty).
    pub fn depth(&self) -> &[f32] {
        &self.depth
    }

    /// Pixel `i` as straight-alpha RGBA.
    #[inline]
    fn pixel(&self, i: usize, pal: &[[u8; 4]; 256]) -> [u8; 4] {
        match self.mode {
            ColorMode::Indexed => {
                let mut c = pal[self.index[i] as usize];
                c[3] = self.alpha[i];
                c
            }
            ColorMode::TrueColor => self.rgba[i],
        }
    }

    /// Writes the target as straight-alpha RGBA8 into `out` (`width · height · 4` bytes;
    /// extra bytes are left alone). Indexed targets are expanded through `palette`.
    pub fn write_rgba(&self, palette: &Palette, out: &mut [u8]) {
        let pal = palette.rgba();
        for (i, px) in out
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .take(self.depth.len())
            .enumerate()
        {
            *px = self.pixel(i, &pal);
        }
    }

    /// The target as an RGBA image.
    pub fn to_rgba(&self, palette: &Palette) -> RgbaImage {
        let mut rgba = vec![0u8; self.depth.len() * 4];
        self.write_rgba(palette, &mut rgba);
        RgbaImage {
            width: self.width,
            height: self.height,
            rgba,
        }
    }

    /// Box-filters `factor × factor` blocks into one pixel (supersampling resolve), averaging
    /// premultiplied colour so transparent samples don't darken edges. `factor` 0 or 1 is a
    /// plain conversion; sizes that don't divide evenly drop the remainder.
    pub fn resolve(&self, factor: u32, palette: &Palette) -> RgbaImage {
        let f = factor.max(1);
        if f == 1 {
            return self.to_rgba(palette);
        }
        let pal = palette.rgba();
        let (w, h) = ((self.width / f).max(1), (self.height / f).max(1));
        let mut rgba = Vec::with_capacity(w as usize * h as usize * 4);
        for y in 0..h {
            for x in 0..w {
                let mut acc = [0u32; 4];
                let mut n = 0u32;
                for sy in y * f..((y + 1) * f).min(self.height) {
                    for sx in x * f..((x + 1) * f).min(self.width) {
                        let c = self.pixel((sy * self.width + sx) as usize, &pal);
                        let a = c[3] as u32;
                        for k in 0..3 {
                            acc[k] += c[k] as u32 * a;
                        }
                        acc[3] += a;
                        n += 1;
                    }
                }
                let n = n.max(1);
                let a = acc[3];
                for &v in &acc[..3] {
                    rgba.push((v + a / 2).checked_div(a).unwrap_or(0).min(255) as u8);
                }
                rgba.push(((a + n / 2) / n) as u8);
            }
        }
        RgbaImage {
            width: w,
            height: h,
            rgba,
        }
    }

    /// A stable 64-bit FNV-1a hash of the colour and coverage (for golden tests).
    pub fn content_hash(&self) -> u64 {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        let mut eat = |b: u8| {
            h ^= b as u64;
            h = h.wrapping_mul(0x0100_0000_01b3);
        };
        match self.mode {
            ColorMode::Indexed => {
                for (&i, &a) in self.index.iter().zip(&self.alpha) {
                    eat(i);
                    eat(a);
                }
            }
            ColorMode::TrueColor => {
                for px in &self.rgba {
                    px.iter().for_each(|&b| eat(b));
                }
            }
        }
        h
    }
}
