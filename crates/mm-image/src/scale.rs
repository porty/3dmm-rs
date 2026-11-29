//! Resampling RGBA images: nearest, bilinear, Lanczos-3 and an xBRZ-style edge-aware
//! upscaler, for drawing 3DMM's 544×306 pre-rendered backgrounds at video resolutions.
//!
//! [`xbrz`] follows Zenju's xBRZ: every 2×2 block of source pixels is examined in its 4×4
//! neighbourhood (with xBRZ's perceptual YCbCr distance and its thresholds) to decide
//! whether one of its diagonals is an edge, and each output block then blends the
//! neighbouring colour into its corners along a shallow, steep or 45° line, or rounds the
//! corner, using xBRZ's rules. The blend weights are not xBRZ's hand-written per-scale
//! tables but the area of each output sub-pixel the line (or the rounded corner) covers,
//! computed for any factor; for 2× and 3× this gives xBRZ's own weights. [`resize`] with
//! [`Filter::Xbrz`] scales by the next integer factor (2–6) and resamples to the exact size
//! with Lanczos-3.
//!
//! All filters work on straight (not premultiplied) 8-bit channels in sRGB space, are
//! deterministic and need no platform maths beyond `f64` arithmetic. Fully transparent
//! pixels (a background's holes) are first given the colours of the opaque pixels next to
//! them ([`bleed`]), so the filters, which mix neighbouring pixels, never darken the edge
//! of a hole with the black the hole holds. Sizes are checked ([`checked_area`]): the
//! functions return an error, never panic, on sizes too large or pictures too short.

use mm_core::{Error, Result};

use crate::RgbaImage;
use crate::image::checked_area;

/// A resampling filter.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Filter {
    /// Nearest neighbour (each output pixel takes the source pixel it falls in).
    #[default]
    Nearest,
    /// Bilinear between the four nearest pixel centres.
    Bilinear,
    /// Separable Lanczos (a = 3), widened when shrinking.
    Lanczos3,
    /// xBRZ-style edge-aware upscaling, then Lanczos-3 to the exact size.
    Xbrz,
}

impl Filter {
    /// Short lower-case name (`nearest`, `bilinear`, `lanczos`, `xbrz`).
    pub fn name(self) -> &'static str {
        match self {
            Filter::Nearest => "nearest",
            Filter::Bilinear => "bilinear",
            Filter::Lanczos3 => "lanczos",
            Filter::Xbrz => "xbrz",
        }
    }
}

/// The source pixels of `img`, checked: its size within the limits and its data long
/// enough. `None` for an empty picture.
fn source(img: &RgbaImage) -> Result<Option<usize>> {
    if img.width == 0 || img.height == 0 {
        return Ok(None);
    }
    let n = checked_area(img.width, img.height)?;
    if img.rgba.len() / 4 < n {
        return Err(Error::invalid(format!(
            "{}x{} picture with {} bytes of pixels",
            img.width,
            img.height,
            img.rgba.len()
        )));
    }
    Ok(Some(n))
}

/// The xBRZ factor [`resize`] uses for `src → dst`, or `None` (Lanczos alone).
fn xbrz_factor(src: (u32, u32), dst: (u32, u32)) -> Option<u32> {
    let k = (f64::from(dst.0) / f64::from(src.0.max(1)))
        .max(f64::from(dst.1) / f64::from(src.1.max(1)))
        .ceil();
    (k >= 2.0).then(|| (k.min(6.0)) as u32)
}

/// `img` resampled to `w × h` (at least 1×1). Fails if either size is beyond
/// [`checked_area`]'s limits or `img`'s pixel data is short.
pub fn resize(img: &RgbaImage, w: u32, h: u32, filter: Filter) -> Result<RgbaImage> {
    let (w, h) = (w.max(1), h.max(1));
    let out = checked_area(w, h)?;
    if source(img)?.is_none() {
        return Ok(RgbaImage {
            width: w,
            height: h,
            rgba: vec![0; out * 4],
        });
    }
    if w == img.width && h == img.height {
        return Ok(img.clone());
    }
    let bled;
    let img = if filter != Filter::Nearest && img.rgba.as_chunks::<4>().0.iter().any(|p| p[3] == 0)
    {
        bled = bleed(img, BLEED);
        &bled
    } else {
        img
    };
    Ok(match filter {
        Filter::Nearest => nearest(img, w, h),
        Filter::Bilinear => bilinear(img, w, h),
        Filter::Lanczos3 => lanczos(img, w, h),
        Filter::Xbrz => match xbrz_factor((img.width, img.height), (w, h)) {
            None => lanczos(img, w, h),
            Some(k) => lanczos(&xbrz(img, k)?, w, h),
        },
    })
}

/// The most memory [`resize`] takes for a `src → dst` resize besides its input
/// (intermediate pictures and the result), in bytes; `None` if a size is out of range.
pub fn resize_bytes(src: (u32, u32), dst: (u32, u32), filter: Filter) -> Option<u64> {
    let area = |w: u32, h: u32| checked_area(w, h).ok().map(|n| n as u64);
    let s = area(src.0, src.1)?;
    let out = area(dst.0.max(1), dst.1.max(1))? * 4;
    // A copy with the holes bled, then the filter's own pictures.
    let bleed = s * 4;
    let lanczos = |sh: u32| u64::from(dst.0.max(1)) * u64::from(sh) * 16 + out;
    let own = match filter {
        Filter::Nearest => out,
        Filter::Bilinear => out,
        Filter::Lanczos3 => lanczos(src.1),
        Filter::Xbrz => match xbrz_factor(src, dst) {
            None => lanczos(src.1),
            Some(k) => s * u64::from(k * k) * 4 + lanczos(src.1.checked_mul(k)?),
        },
    };
    Some(bleed + own)
}

/// Passes of [`bleed`] before resampling: enough for every filter's reach when
/// enlarging (Lanczos-3: 3 source pixels; xBRZ: 2, then Lanczos at the larger size).
const BLEED: usize = 4;

/// `img` with each fully transparent pixel next to a coloured one (8-connected) given the
/// average colour of those neighbours, `passes` times outwards; alpha is kept. Pixels
/// further from any opaque one keep their colour.
pub fn bleed(img: &RgbaImage, passes: usize) -> RgbaImage {
    let (w, h) = (img.width as usize, img.height as usize);
    let n = w * h;
    let mut out = img.clone();
    if out.rgba.len() < n * 4 {
        return out;
    }
    // Pixels with a colour to give: opaque (any alpha), then those filled.
    let mut known: Vec<bool> = out.rgba.as_chunks::<4>().0[..n]
        .iter()
        .map(|p| p[3] != 0)
        .collect();
    let mut frontier: Vec<usize> = Vec::new();
    for _ in 0..passes {
        frontier.clear();
        for y in 0..h {
            for x in 0..w {
                let i = y * w + x;
                if known[i] {
                    continue;
                }
                let mut acc = [0u32; 3];
                let mut cnt = 0u32;
                for dy in -1i64..=1 {
                    for dx in -1i64..=1 {
                        let (nx, ny) = (x as i64 + dx, y as i64 + dy);
                        if (dx, dy) == (0, 0)
                            || nx < 0
                            || ny < 0
                            || nx >= w as i64
                            || ny >= h as i64
                        {
                            continue;
                        }
                        let j = ny as usize * w + nx as usize;
                        if known[j] {
                            for c in 0..3 {
                                acc[c] += u32::from(out.rgba[j * 4 + c]);
                            }
                            cnt += 1;
                        }
                    }
                }
                if let Some(d) = std::num::NonZeroU32::new(cnt) {
                    for c in 0..3 {
                        out.rgba[i * 4 + c] = ((acc[c] + cnt / 2) / d) as u8;
                    }
                    frontier.push(i);
                }
            }
        }
        if frontier.is_empty() {
            break;
        }
        for &i in &frontier {
            known[i] = true;
        }
    }
    out
}

fn nearest(img: &RgbaImage, w: u32, h: u32) -> RgbaImage {
    let (sw, sh) = (img.width as u64, img.height as u64);
    let cols: Vec<usize> = (0..w as u64)
        .map(|x| (x * sw / w as u64) as usize)
        .collect();
    let mut out = Vec::with_capacity(w as usize * h as usize * 4);
    for y in 0..h as u64 {
        let row = (y * sh / h as u64) as usize * sw as usize;
        for &c in &cols {
            let i = (row + c) * 4;
            out.extend_from_slice(&img.rgba[i..i + 4]);
        }
    }
    RgbaImage {
        width: w,
        height: h,
        rgba: out,
    }
}

fn bilinear(img: &RgbaImage, w: u32, h: u32) -> RgbaImage {
    let (sw, sh) = (img.width as usize, img.height as usize);
    let map = |n: u32, src: usize| -> Vec<(usize, usize, f32)> {
        (0..n)
            .map(|x| {
                let f = ((f64::from(x) + 0.5) * src as f64 / f64::from(n) - 0.5)
                    .clamp(0.0, (src - 1) as f64);
                let i = f.floor() as usize;
                (i, (i + 1).min(src - 1), (f - i as f64) as f32)
            })
            .collect()
    };
    let xs = map(w, sw);
    let ys = map(h, sh);
    let px = |x: usize, y: usize| -> [f32; 4] {
        let i = (y * sw + x) * 4;
        let p = &img.rgba[i..i + 4];
        [p[0] as f32, p[1] as f32, p[2] as f32, p[3] as f32]
    };
    let mut out = Vec::with_capacity(w as usize * h as usize * 4);
    for &(y0, y1, fy) in &ys {
        for &(x0, x1, fx) in &xs {
            let (a, b, c, d) = (px(x0, y0), px(x1, y0), px(x0, y1), px(x1, y1));
            for k in 0..4 {
                let top = a[k] + (b[k] - a[k]) * fx;
                let bot = c[k] + (d[k] - c[k]) * fx;
                out.push((top + (bot - top) * fy).round().clamp(0.0, 255.0) as u8);
            }
        }
    }
    RgbaImage {
        width: w,
        height: h,
        rgba: out,
    }
}

fn sinc(x: f64) -> f64 {
    if x.abs() < 1e-9 {
        1.0
    } else {
        let p = std::f64::consts::PI * x;
        p.sin() / p
    }
}

/// Per output index: first source index and normalised weights.
fn lanczos_weights(n: u32, src: usize) -> Vec<(usize, Vec<f32>)> {
    const A: f64 = 3.0;
    let scale = src as f64 / f64::from(n);
    let widen = scale.max(1.0);
    let support = A * widen;
    (0..n)
        .map(|x| {
            let c = (f64::from(x) + 0.5) * scale - 0.5;
            let lo = (c - support).floor().max(0.0) as usize;
            let hi = ((c + support).ceil() as usize).min(src - 1);
            let mut w: Vec<f64> = (lo..=hi)
                .map(|i| {
                    let d = (i as f64 - c) / widen;
                    if d.abs() >= A {
                        0.0
                    } else {
                        sinc(d) * sinc(d / A)
                    }
                })
                .collect();
            let sum: f64 = w.iter().sum();
            if sum.abs() > 1e-12 {
                w.iter_mut().for_each(|v| *v /= sum);
            }
            (lo, w.into_iter().map(|v| v as f32).collect())
        })
        .collect()
}

fn lanczos(img: &RgbaImage, w: u32, h: u32) -> RgbaImage {
    let (sw, sh) = (img.width as usize, img.height as usize);
    let xs = lanczos_weights(w, sw);
    let ys = lanczos_weights(h, sh);
    // Horizontal pass into f32 rows, then vertical.
    let mut tmp = vec![0f32; w as usize * sh * 4];
    for y in 0..sh {
        let row = &img.rgba[y * sw * 4..(y + 1) * sw * 4];
        for (x, (lo, ws)) in xs.iter().enumerate() {
            let mut acc = [0f32; 4];
            for (k, &wt) in ws.iter().enumerate() {
                let p = &row[(lo + k) * 4..(lo + k) * 4 + 4];
                for c in 0..4 {
                    acc[c] += p[c] as f32 * wt;
                }
            }
            tmp[(y * w as usize + x) * 4..(y * w as usize + x) * 4 + 4].copy_from_slice(&acc);
        }
    }
    let mut out = vec![0u8; w as usize * h as usize * 4];
    let wu = w as usize;
    for (y, (lo, ws)) in ys.iter().enumerate() {
        for x in 0..wu {
            let mut acc = [0f32; 4];
            for (k, &wt) in ws.iter().enumerate() {
                let i = ((lo + k) * wu + x) * 4;
                for c in 0..4 {
                    acc[c] += tmp[i + c] * wt;
                }
            }
            let o = (y * wu + x) * 4;
            for c in 0..4 {
                out[o + c] = acc[c].round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    RgbaImage {
        width: w,
        height: h,
        rgba: out,
    }
}

// ---- xBRZ -----------------------------------------------------------------------------

const EQUAL_COLOR_TOLERANCE: f64 = 30.0;
const DOMINANT_DIRECTION_THRESHOLD: f64 = 3.6;
const STEEP_DIRECTION_THRESHOLD: f64 = 2.2;

const NONE: u8 = 0;
const NORMAL: u8 = 1;
const DOMINANT: u8 = 2;

/// xBRZ's colour distance: Euclidean in YCbCr (BT.2020 weights), luminance weight 1.
fn dist(a: u32, b: u32) -> f64 {
    if a == b {
        return 0.0;
    }
    let ch = |v: u32, s: u32| f64::from(((v >> s) & 0xff) as u8);
    let r = ch(a, 16) - ch(b, 16);
    let g = ch(a, 8) - ch(b, 8);
    let bl = ch(a, 0) - ch(b, 0);
    const KB: f64 = 0.0593;
    const KR: f64 = 0.2627;
    const KG: f64 = 1.0 - KB - KR;
    let y = KR * r + KG * g + KB * bl;
    let cb = 0.5 / (1.0 - KB) * (bl - y);
    let cr = 0.5 / (1.0 - KR) * (r - y);
    (y * y + cb * cb + cr * cr).sqrt()
}

/// The blend lines of xBRZ, in the canonical orientation (blending the bottom-right
/// corner of the output block).
#[derive(Clone, Copy)]
enum Line {
    Shallow,
    Steep,
    SteepAndShallow,
    Diagonal,
    Corner,
}

/// Coverage of each sub-pixel of an `n × n` block (row-major) by a line's region.
fn coverage(n: u32, line: Line) -> Vec<f32> {
    // Sample positions off the half-pixel grid, so none lies exactly on a 45° line.
    const SS: u32 = 64;
    const OFF: f64 = 0.37;
    let nf = f64::from(n);
    let inside = |x: f64, y: f64| -> bool {
        let shallow = y > nf - x / 2.0;
        let steep = x > nf - y / 2.0;
        match line {
            Line::Shallow => shallow,
            Line::Steep => steep,
            Line::SteepAndShallow => shallow || steep,
            Line::Diagonal => x + y > 1.5 * nf,
            Line::Corner => {
                let (cx, cy) = (x - nf / 2.0, y - nf / 2.0);
                cx > 0.0 && cy > 0.0 && cx * cx + cy * cy > (nf / 2.0) * (nf / 2.0)
            }
        }
    };
    let mut v = Vec::with_capacity((n * n) as usize);
    for i in 0..n {
        for j in 0..n {
            let mut hits = 0u32;
            for sy in 0..SS {
                for sx in 0..SS {
                    let x = f64::from(j) + (f64::from(sx) + OFF) / f64::from(SS);
                    let y = f64::from(i) + (f64::from(sy) + OFF) / f64::from(SS);
                    if inside(x, y) {
                        hits += 1;
                    }
                }
            }
            v.push(hits as f32 / (SS * SS) as f32);
        }
    }
    v
}

/// Rotate an offset 90° clockwise `r` times.
fn rot(dx: i32, dy: i32, r: u32) -> (i32, i32) {
    let (mut x, mut y) = (dx, dy);
    for _ in 0..r {
        (x, y) = (-y, x);
    }
    (x, y)
}

/// Corner indices of [`BlendInfo`].
const TL: usize = 0;
const TR: usize = 1;
const BR: usize = 2;
const BL: usize = 3;

fn corner_of(dx: i32, dy: i32) -> usize {
    match (dx > 0, dy > 0) {
        (false, false) => TL,
        (true, false) => TR,
        (true, true) => BR,
        (false, true) => BL,
    }
}

/// xBRZ-style upscaling by an integer `factor` (clamped to 2..=6). Alpha is copied from
/// the nearest source pixel. An empty picture gives an empty one; fails if the result
/// would be beyond [`checked_area`]'s limits or `img`'s pixel data is short.
pub fn xbrz(img: &RgbaImage, factor: u32) -> Result<RgbaImage> {
    let n = factor.clamp(2, 6);
    if source(img)?.is_none() {
        return Ok(RgbaImage::default());
    }
    checked_area(img.width.saturating_mul(n), img.height.saturating_mul(n))?;
    // Both sides are at most MAX_DIMENSION / 2 now, so every product below fits.
    let (w, h) = (img.width as i32, img.height as i32);
    let src: Vec<u32> = img
        .rgba
        .as_chunks::<4>()
        .0
        .iter()
        .take((w * h) as usize)
        .map(|p| (u32::from(p[0]) << 16) | (u32::from(p[1]) << 8) | u32::from(p[2]))
        .collect();
    let at = |x: i32, y: i32| src[(y.clamp(0, h - 1) * w + x.clamp(0, w - 1)) as usize];
    // Corner blend types per pixel.
    let mut blend = vec![[NONE; 4]; (w * h) as usize];
    for y in -1..h {
        for x in -1..w {
            let k = |dx: i32, dy: i32| at(x + dx, y + dy);
            let (a, b, c, _d) = (k(-1, -1), k(0, -1), k(1, -1), k(2, -1));
            let (e, f, g, hh) = (k(-1, 0), k(0, 0), k(1, 0), k(2, 0));
            let (i, j, kk, l) = (k(-1, 1), k(0, 1), k(1, 1), k(2, 1));
            let (_m, nn, o, _p) = (k(-1, 2), k(0, 2), k(1, 2), k(2, 2));
            let _ = a;
            if (f == g && j == kk) || (f == j && g == kk) {
                continue;
            }
            let jg = dist(i, f) + dist(f, c) + dist(nn, kk) + dist(kk, hh) + 4.0 * dist(j, g);
            let fk = dist(e, j) + dist(j, o) + dist(b, g) + dist(g, l) + 4.0 * dist(f, kk);
            let mut set = |px: i32, py: i32, corner: usize, v: u8| {
                if px >= 0 && py >= 0 && px < w && py < h {
                    blend[(py * w + px) as usize][corner] = v;
                }
            };
            if jg < fk {
                let t = if DOMINANT_DIRECTION_THRESHOLD * jg < fk {
                    DOMINANT
                } else {
                    NORMAL
                };
                if f != g && f != j {
                    set(x, y, BR, t);
                }
                if kk != j && kk != g {
                    set(x + 1, y + 1, TL, t);
                }
            } else if fk < jg {
                let t = if DOMINANT_DIRECTION_THRESHOLD * fk < jg {
                    DOMINANT
                } else {
                    NORMAL
                };
                if j != f && j != kk {
                    set(x, y + 1, TR, t);
                }
                if g != f && g != kk {
                    set(x + 1, y, BL, t);
                }
            }
        }
    }
    let lines = [
        Line::Shallow,
        Line::Steep,
        Line::SteepAndShallow,
        Line::Diagonal,
        Line::Corner,
    ];
    let tables: Vec<Vec<f32>> = lines.iter().map(|&l| coverage(n, l)).collect();
    // Sub-pixel index maps for the four rotations.
    let nn = n as i32;
    let sub_map: Vec<Vec<usize>> = (0..4)
        .map(|r| {
            (0..nn * nn)
                .map(|idx| {
                    let (i, j) = (idx / nn, idx % nn);
                    // Doubled offsets from the block centre keep it integral.
                    let (dx, dy) = rot(2 * j + 1 - nn, 2 * i + 1 - nn, r);
                    let (jj, ii) = ((dx + nn - 1) / 2, (dy + nn - 1) / 2);
                    (ii * nn + jj) as usize
                })
                .collect()
        })
        .collect();
    let (ow, oh) = (w as u32 * n, h as u32 * n);
    let mut out = vec![0u8; ow as usize * oh as usize * 4];
    let mut block = vec![[0f32; 3]; (n * n) as usize];
    let rgb = |c: u32| {
        [
            ((c >> 16) & 0xff) as f32,
            ((c >> 8) & 0xff) as f32,
            (c & 0xff) as f32,
        ]
    };
    let eq = |a: u32, b: u32| dist(a, b) < EQUAL_COLOR_TOLERANCE;
    for y in 0..h {
        for x in 0..w {
            let e = at(x, y);
            block.iter_mut().for_each(|p| *p = rgb(e));
            let bi = blend[(y * w + x) as usize];
            if bi.iter().any(|&v| v != NONE) {
                for r in 0..4u32 {
                    let k = |dx: i32, dy: i32| {
                        let (rx, ry) = rot(dx, dy, r);
                        at(x + rx, y + ry)
                    };
                    let corner = |dx: i32, dy: i32| {
                        let (rx, ry) = rot(dx, dy, r);
                        bi[corner_of(rx, ry)]
                    };
                    let bottom_r = corner(1, 1);
                    if bottom_r == NONE {
                        continue;
                    }
                    let (b, c) = (k(0, -1), k(1, -1));
                    let (d, f) = (k(-1, 0), k(1, 0));
                    let (g, hh, i) = (k(-1, 1), k(0, 1), k(1, 1));
                    // A neighbouring corner blending across a different colour, or an
                    // "L" of equal colours around a different corner, stops a line.
                    let blocked = (corner(1, -1) != NONE && !eq(e, g))
                        || (corner(-1, 1) != NONE && !eq(e, c))
                        || (!eq(e, i) && eq(g, hh) && eq(hh, i) && eq(i, f) && eq(f, c));
                    let do_line = bottom_r >= DOMINANT || !blocked;
                    let px = if dist(e, f) <= dist(e, hh) { f } else { hh };
                    let line = if do_line {
                        let fg = dist(f, g);
                        let hc = dist(hh, c);
                        let shallow = STEEP_DIRECTION_THRESHOLD * fg <= hc && e != g && d != g;
                        let steep = STEEP_DIRECTION_THRESHOLD * hc <= fg && e != c && b != c;
                        match (shallow, steep) {
                            (true, true) => 2,
                            (true, false) => 0,
                            (false, true) => 1,
                            _ => 3,
                        }
                    } else {
                        4
                    };
                    let col = rgb(px);
                    for (idx, &cov) in tables[line].iter().enumerate() {
                        if cov <= 0.0 {
                            continue;
                        }
                        let p = &mut block[sub_map[r as usize][idx]];
                        for ch in 0..3 {
                            p[ch] += (col[ch] - p[ch]) * cov;
                        }
                    }
                }
            }
            let alpha = img.rgba[((y * w + x) * 4 + 3) as usize];
            for i in 0..n {
                for j in 0..n {
                    let p = block[(i * n + j) as usize];
                    let o = (((y as u32 * n + i) * ow + x as u32 * n + j) * 4) as usize;
                    for ch in 0..3 {
                        out[o + ch] = p[ch].round().clamp(0.0, 255.0) as u8;
                    }
                    out[o + 3] = alpha;
                }
            }
        }
    }
    Ok(RgbaImage {
        width: ow,
        height: oh,
        rgba: out,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn img(w: u32, h: u32, f: impl Fn(u32, u32) -> [u8; 4]) -> RgbaImage {
        let mut rgba = Vec::new();
        for y in 0..h {
            for x in 0..w {
                rgba.extend_from_slice(&f(x, y));
            }
        }
        RgbaImage {
            width: w,
            height: h,
            rgba,
        }
    }

    #[test]
    fn coverage_matches_xbrz_tables() {
        let close = |a: f32, b: f32| (a - b).abs() < 0.02;
        // Scale2x: shallow 1/4 + 3/4 on the bottom row; both lines 1/4, 1/4, 5/6;
        // diagonal 1/2; corner 1 - pi/4 (xBRZ: 21/100).
        let s = coverage(2, Line::Shallow);
        assert!(close(s[2], 0.25) && close(s[3], 0.75) && s[0] == 0.0 && s[1] == 0.0);
        let b = coverage(2, Line::SteepAndShallow);
        assert!(close(b[1], 0.25) && close(b[2], 0.25) && close(b[3], 5.0 / 6.0));
        let d = coverage(2, Line::Diagonal);
        assert!(close(d[3], 0.5) && d[0] == 0.0);
        let c = coverage(2, Line::Corner);
        assert!(close(c[3], 1.0 - std::f32::consts::FRAC_PI_4));
        // Scale3x diagonal: 1/8, 1/8, 7/8.
        let d3 = coverage(3, Line::Diagonal);
        assert!(close(d3[5], 0.125) && close(d3[7], 0.125) && close(d3[8], 0.875));
        // Scale3x shallow: 1/4 at (1,2) and (2,0), 3/4 at (2,1), full at (2,2).
        let s3 = coverage(3, Line::Shallow);
        assert!(close(s3[5], 0.25) && close(s3[6], 0.25) && close(s3[7], 0.75));
        assert!(close(s3[8], 1.0));
    }

    #[test]
    fn flat_images_stay_flat() {
        let src = img(7, 5, |_, _| [10, 200, 30, 255]);
        for f in [
            Filter::Nearest,
            Filter::Bilinear,
            Filter::Lanczos3,
            Filter::Xbrz,
        ] {
            let out = resize(&src, 31, 17, f).unwrap();
            assert_eq!((out.width, out.height), (31, 17));
            assert!(
                out.rgba.chunks(4).all(|p| p == [10, 200, 30, 255]),
                "{}",
                f.name()
            );
        }
    }

    #[test]
    fn nearest_is_exact_at_integer_scales() {
        let src = img(4, 3, |x, y| [(x * 50) as u8, (y * 80) as u8, 7, 255]);
        let out = resize(&src, 12, 9, Filter::Nearest).unwrap();
        for y in 0..9 {
            for x in 0..12 {
                let o = ((y * 12 + x) * 4) as usize;
                let s = (((y / 3) * 4 + x / 3) * 4) as usize;
                assert_eq!(out.rgba[o..o + 4], src.rgba[s..s + 4]);
            }
        }
    }

    #[test]
    fn xbrz_smooths_a_diagonal_edge() {
        // A hard staircase: black above the diagonal, white below.
        let src = img(8, 8, |x, y| {
            if y > x {
                [255, 255, 255, 255]
            } else {
                [0, 0, 0, 255]
            }
        });
        let out = xbrz(&src, 4).unwrap();
        assert_eq!((out.width, out.height), (32, 32));
        // Some output pixels are blends (neither black nor white) along the edge, and
        // the far corners keep their colours.
        let mixed = out
            .rgba
            .chunks(4)
            .filter(|p| p[0] > 20 && p[0] < 235)
            .count();
        assert!(mixed > 0);
        assert_eq!(&out.rgba[0..3], &[0, 0, 0]);
        let last = out.rgba.len() - 4;
        assert_eq!(
            &out.rgba[(31 * 32) * 4..(31 * 32) * 4 + 3],
            &[255, 255, 255]
        );
        assert_eq!(&out.rgba[last..last + 3], &[0, 0, 0]);
    }

    #[test]
    fn holes_do_not_darken_edges() {
        // Red on the left, a transparent (black) hole on the right: after resampling,
        // no visible pixel is darker than the red (no black fringe at the hole).
        let src = img(8, 6, |x, _| {
            if x < 4 {
                [200, 0, 0, 255]
            } else {
                [0, 0, 0, 0]
            }
        });
        for f in [Filter::Bilinear, Filter::Lanczos3, Filter::Xbrz] {
            let out = resize(&src, 40, 30, f).unwrap();
            for (i, p) in out.rgba.chunks(4).enumerate() {
                if p[3] > 0 {
                    assert!(
                        p[0] >= 199 && p[1] <= 1 && p[2] <= 1,
                        "{}: pixel {} is {p:?}",
                        f.name(),
                        i
                    );
                }
            }
        }
        // Bleeding fills the hole's first columns with the edge's colour, keeps alpha.
        let b = bleed(&src, 2);
        assert_eq!(&b.rgba[4 * 4..4 * 4 + 4], &[200, 0, 0, 0]);
        assert_eq!(&b.rgba[5 * 4..5 * 4 + 4], &[200, 0, 0, 0]);
        assert_eq!(&b.rgba[6 * 4..6 * 4 + 4], &[0, 0, 0, 0]);
    }

    #[test]
    fn sizes_are_checked() {
        let src = img(4, 4, |_, _| [1, 2, 3, 255]);
        // Too large an output, a short picture, a huge xBRZ result: errors, no panic.
        assert!(resize(&src, 100_000, 100_000, Filter::Lanczos3).is_err());
        assert!(resize(&src, u32::MAX, 2, Filter::Xbrz).is_err());
        let short = RgbaImage {
            width: 1000,
            height: 1000,
            rgba: vec![0; 16],
        };
        assert!(resize(&short, 10, 10, Filter::Bilinear).is_err());
        assert!(xbrz(&short, 2).is_err());
        let wide = RgbaImage {
            width: u32::MAX,
            height: u32::MAX,
            rgba: Vec::new(),
        };
        assert!(resize(&wide, 10, 10, Filter::Nearest).is_err());
        assert!(xbrz(&wide, 6).is_err());
        let big = img(5000, 1, |_, _| [0, 0, 0, 255]);
        assert!(xbrz(&big, 6).is_err());
        assert_eq!(xbrz(&RgbaImage::default(), 3).unwrap().width, 0);
        // The memory estimate covers the xBRZ intermediate.
        let m = resize_bytes((544, 306), (3840, 2160), Filter::Xbrz).unwrap();
        assert!(m > 544 * 306 * 36 * 4 + 3840 * 2160 * 4);
        assert!(resize_bytes((544, 306), (u32::MAX, 1), Filter::Xbrz).is_none());
    }
}
