//! Colours into the studio palette, the way the shipped actors use it.
//!
//! * **Textures** are 8-bit `TMAP`s indexing the studio palette. Texel 0 is a hole (no
//!   material sets `BR_MATF_MAP_OPAQUE`, see `docs/rendering.md`), so transparent pixels
//!   (alpha below one half) become 0. Everything else is mapped into the **shared range
//!   10..=155**: the colours every background leaves as the studio's (`MVIE::DoTrans`
//!   copies a background's palette over 10..=245, and 10..=155 equal SOCPAL in all of them,
//!   `docs/formats/images.md`). Indices 156..=245 change with the background and 1..=9 and
//!   246..=255 are the Windows static colours; shipped thumbnails and `mtrls.3cn`'s
//!   textures avoid them, and so do we. Optional Floyd–Steinberg dithering.
//! * **Solid colours** become a palette *ramp* (`MTRLF.bIndexBase`, `cIndexRange`): every
//!   solid `MTRL` of the shipped actors uses one of the 17 ramps of 8 shades at 15, 23,
//!   …, 143 (`cIndexRange` 7). BRender picks the shade from the lighting
//!   (`base + ½ + range · l`), so a colour is matched against the ramp's upper six shades
//!   (the lit ones) with the redmean distance; the shade two thirds of the way up, where a
//!   part in the studio's usual light lands, breaks ties (and is the colour our exporter
//!   writes).

use mm_image::Palette;

/// First index of the shared range.
pub const SHARED_MIN: u8 = 10;
/// Last index of the shared range.
pub const SHARED_MAX: u8 = 155;
/// `cIndexRange` of every shipped solid actor material.
pub const RAMP_RANGE: u8 = 7;
/// `bIndexBase` of the ramps the shipped actors use.
pub const RAMP_BASES: [u8; 17] = [
    15, 23, 31, 39, 47, 55, 63, 71, 79, 87, 95, 103, 111, 119, 127, 135, 143,
];

/// The shade of a ramp that stands for its colour.
pub fn ramp_shade(base: u8, range: u8) -> u8 {
    base.saturating_add((u16::from(range) * 2 / 3) as u8)
}

/// "Redmean" weighted RGB distance (×256), a cheap perceptual approximation.
fn dist(a: [i32; 3], b: [u8; 3]) -> i64 {
    let d = [
        a[0] - i32::from(b[0]),
        a[1] - i32::from(b[1]),
        a[2] - i32::from(b[2]),
    ]
    .map(i64::from);
    let rmean = (i64::from(a[0].clamp(0, 255)) + i64::from(b[0])) / 2;
    (512 + rmean) * d[0] * d[0] + 1024 * d[1] * d[1] + (767 - rmean) * d[2] * d[2]
}

/// The ramp (`bIndexBase`) closest to an sRGB colour: the one with the nearest shade
/// among its upper six (lighting moves a part up and down its ramp, the two darkest are
/// shadow), its representative shade ([`ramp_shade`]) winning ties.
pub fn nearest_ramp(palette: &Palette, rgb: [u8; 3]) -> u8 {
    let c = rgb.map(i32::from);
    let score = |b: u8| {
        let best = (2..=RAMP_RANGE)
            .map(|k| dist(c, palette.get(b + k)))
            .min()
            .unwrap_or(i64::MAX);
        (best, dist(c, palette.get(ramp_shade(b, RAMP_RANGE))))
    };
    *RAMP_BASES
        .iter()
        .min_by_key(|&&b| score(b))
        .unwrap_or(&RAMP_BASES[0])
}

/// Maps colours to the shared range, exact matches first.
pub struct Quantizer {
    colors: Vec<(u8, [u8; 3])>,
    cache: std::collections::HashMap<[u8; 3], u8>,
}

impl Quantizer {
    pub fn new(palette: &Palette) -> Quantizer {
        Quantizer {
            colors: (SHARED_MIN..=SHARED_MAX)
                .map(|i| (i, palette.get(i)))
                .collect(),
            cache: std::collections::HashMap::new(),
        }
    }

    /// The nearest index for a colour given as possibly out-of-range integers (dithering
    /// carries errors). Exact matches always win, lowest index first.
    pub fn nearest(&mut self, c: [i32; 3]) -> u8 {
        let key = c.map(|v| v.clamp(0, 255) as u8);
        if let Some(&i) = self.cache.get(&key) {
            return i;
        }
        let i = self
            .colors
            .iter()
            .min_by_key(|(_, p)| dist(key.map(i32::from), *p))
            .map_or(SHARED_MIN, |(i, _)| *i);
        self.cache.insert(key, i);
        i
    }

    /// Quantize straight-alpha RGBA pixels (`width × height`). Pixels with alpha below 128
    /// become 0 (holes).
    pub fn quantize(
        &mut self,
        palette: &Palette,
        rgba: &[[u8; 4]],
        width: usize,
        dither: bool,
    ) -> Vec<u8> {
        let mut out = vec![0u8; rgba.len()];
        if width == 0 {
            return out;
        }
        let height = rgba.len() / width;
        // Floyd–Steinberg error rows (current and next), per channel.
        let mut err = vec![[0i32; 3]; width + 2];
        let mut next = vec![[0i32; 3]; width + 2];
        for y in 0..height {
            for x in 0..width {
                let px = rgba[y * width + x];
                if px[3] < 128 {
                    continue;
                }
                let want: [i32; 3] = std::array::from_fn(|k| {
                    i32::from(px[k]) + if dither { err[x + 1][k] / 16 } else { 0 }
                });
                let i = self.nearest(want);
                out[y * width + x] = i;
                if dither {
                    let got = palette.get(i);
                    for k in 0..3 {
                        let e = (want[k].clamp(0, 255) - i32::from(got[k])).clamp(-255, 255);
                        err[x + 2][k] += e * 7;
                        next[x][k] += e * 3;
                        next[x + 1][k] += e * 5;
                        next[x + 2][k] += e;
                    }
                }
            }
            if dither {
                std::mem::swap(&mut err, &mut next);
                next.iter_mut().for_each(|e| *e = [0; 3]);
            }
        }
        out
    }
}

/// glTF colour factors are linear; the palette is sRGB.
pub fn linear_to_srgb(v: f32) -> u8 {
    let v = v.clamp(0.0, 1.0);
    let s = if v <= 0.003_130_8 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    };
    (s * 255.0).round() as u8
}

/// An sRGB byte as a linear factor.
pub fn srgb_to_linear(v: u8) -> f32 {
    let s = f32::from(v) / 255.0;
    if s <= 0.040_45 {
        s / 12.92
    } else {
        ((s + 0.055) / 1.055).powf(2.4)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_colours_and_ramps_round_trip() {
        let p = Palette::studio();
        let mut q = Quantizer::new(&p);
        for i in SHARED_MIN..=SHARED_MAX {
            let c = p.get(i);
            assert_eq!(p.get(q.nearest(c.map(i32::from))), c, "index {i}");
        }
        for b in RAMP_BASES {
            let c = p.get(ramp_shade(b, RAMP_RANGE));
            assert_eq!(nearest_ramp(&p, c), b);
        }
        // Greys stay grey, primaries keep their hue.
        assert!([15, 23].contains(&nearest_ramp(&p, [170, 170, 170])));
        assert_eq!(nearest_ramp(&p, [231, 63, 63]), 63);
        assert_eq!(nearest_ramp(&p, [40, 160, 60]), 127);
        for v in 0..=255u8 {
            assert_eq!(linear_to_srgb(srgb_to_linear(v)), v);
        }
        // Holes and dithering stay in range.
        let px = [
            [255, 0, 0, 255],
            [0, 0, 0, 0],
            [12, 200, 90, 255],
            [255, 255, 255, 200],
        ];
        for dither in [false, true] {
            let out = q.quantize(&p, &px, 2, dither);
            assert_eq!(out[1], 0);
            assert!(
                out.iter()
                    .enumerate()
                    .all(|(i, &v)| i == 1 || (SHARED_MIN..=SHARED_MAX).contains(&v))
            );
        }
    }
}
