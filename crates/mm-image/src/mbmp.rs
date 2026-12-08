//! `MBMP` (and `MASK`) chunks: Kauai masked bitmaps (`kauai/SRC/MBMP.H`, `MBMP.CPP`,
//! `MBMPGUI.CPP`).
//!
//! Layout: a 28-byte `MBMPH` header, then one `short` per row giving the byte length of that
//! row's RLE data, then the rows. Each row is a sequence of `(transparent count, opaque
//! count, opaque pixels…)` groups; for a *mask* MBMP (`fMask`) the opaque pixels are not
//! stored and all draw as `bFill`. The rectangle is relative to the bitmap's reference point
//! (`MBMP::_FInit` offsets it by `-xpRef, -ypRef`).

use mm_core::{ByteOrder, ByteReader, ByteWriter, Error, Result};

use crate::image::{IndexedImage, checked_area};

/// Size of `MBMPH` on file.
pub const HEADER_SIZE: usize = 28;

/// Kauai `RC`: a rectangle `[left, right) × [top, bottom)`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Rect {
    pub const fn new(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Rect {
            left,
            top,
            right,
            bottom,
        }
    }
    /// `RC::FEmpty`.
    pub fn is_empty(&self) -> bool {
        self.left >= self.right || self.top >= self.bottom
    }
    /// Width (0 when empty).
    pub fn width(&self) -> u32 {
        if self.is_empty() {
            0
        } else {
            (self.right as i64 - self.left as i64) as u32
        }
    }
    /// Height (0 when empty).
    pub fn height(&self) -> u32 {
        if self.is_empty() {
            0
        } else {
            (self.bottom as i64 - self.top as i64) as u32
        }
    }
    /// Whether `(x, y)` is inside.
    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.left && x < self.right && y >= self.top && y < self.bottom
    }
}

/// Options for [`Mbmp::from_image`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EncodeOptions {
    /// Reference point within the source image (`xpRef`, `ypRef`).
    pub ref_x: i32,
    pub ref_y: i32,
    /// Build a mask MBMP (`fmbmpMask`): opaque pixel values are dropped.
    pub mask: bool,
    /// `bFill`: the colour every opaque pixel of a mask draws with.
    pub fill: u8,
    /// Byte order to write (Kauai writes `kboCur`, little endian on Windows).
    pub order: ByteOrder,
}

/// A parsed masked bitmap. The RLE rows are kept as stored, so [`Mbmp::to_bytes`]
/// reproduces the chunk exactly; [`Mbmp::to_image`] decodes the pixels.
///
/// The fields are private: [`Mbmp::parse`] validates the rows against the rectangle and
/// the mask flag, and the decoders index the rows on that basis. Use the accessors, or
/// [`Mbmp::from_image`] to build a different bitmap.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mbmp {
    order: ByteOrder,
    osk: u16,
    mask: bool,
    mask_raw: u8,
    fill: u8,
    rect: Rect,
    row_lens: Vec<u16>,
    rows: Vec<u8>,
}

impl Mbmp {
    /// Parses an MBMP payload, validating it as Kauai's debug build does
    /// (`MBMP::PmbmpRead`): header, total size, every row's run structure and width.
    pub fn parse(data: &[u8]) -> Result<Self> {
        if data.len() < HEADER_SIZE {
            return Err(Error::invalid("MBMP: shorter than its header"));
        }
        let (mut r, osk) = ByteReader::with_bo_osk(data, "MBMP")?;
        let order = r.order();
        let mask_raw = r.u8()?;
        let fill = r.u8()?;
        let reserved = r.i16()?;
        let rect = Rect::new(r.i32()?, r.i32()?, r.i32()?, r.i32()?);
        let cb = r.i32()?;
        if reserved != 0 {
            return Err(Error::invalid("MBMP: reserved field is not zero"));
        }
        if usize::try_from(cb).ok() != Some(data.len()) {
            return Err(Error::invalid(format!(
                "MBMP: header size {cb} does not match chunk size {}",
                data.len()
            )));
        }
        let mask = mask_raw != 0;
        if rect.is_empty() {
            if data.len() != HEADER_SIZE {
                return Err(Error::invalid("MBMP: empty rectangle with pixel data"));
            }
            return Ok(Mbmp {
                order,
                osk,
                mask,
                mask_raw,
                fill,
                rect,
                row_lens: Vec::new(),
                rows: Vec::new(),
            });
        }
        let (w, h) = (rect.width(), rect.height());
        checked_area(w, h)?;
        let table = (h as usize)
            .checked_mul(2)
            .filter(|&n| n <= r.remaining())
            .ok_or_else(|| Error::invalid("MBMP: row table exceeds chunk"))?;
        let mut row_lens = Vec::with_capacity(h as usize);
        for _ in 0..h {
            let n = r.i16()?;
            let n = u16::try_from(n).map_err(|_| Error::invalid("MBMP: negative row length"))?;
            row_lens.push(n);
        }
        debug_assert_eq!(r.position(), HEADER_SIZE + table);
        let rows = r.rest();
        let total: usize = row_lens.iter().map(|&n| n as usize).sum();
        if total != rows.len() {
            return Err(Error::invalid(format!(
                "MBMP: rows hold {total} bytes, chunk has {}",
                rows.len()
            )));
        }
        let mut at = 0;
        for (y, &n) in row_lens.iter().enumerate() {
            let row = &rows[at..at + n as usize];
            at += n as usize;
            check_row(row, mask, w).map_err(|e| Error::invalid(format!("MBMP row {y}: {e}")))?;
        }
        Ok(Mbmp {
            order,
            osk,
            mask,
            mask_raw,
            fill,
            rect,
            row_lens,
            rows: rows.to_vec(),
        })
    }

    /// Byte order of the header and the row-length table.
    pub fn order(&self) -> ByteOrder {
        self.order
    }

    /// Write the bitmap in another byte order (the rows are byte-order independent).
    pub fn set_order(&mut self, order: ByteOrder) {
        self.order = order;
    }

    /// Writer's osk.
    pub fn osk(&self) -> u16 {
        self.osk
    }

    /// `fMask`: opaque pixels are not stored and draw as [`Mbmp::fill`].
    pub fn is_mask(&self) -> bool {
        self.mask
    }

    /// `bFill`: the index mask pixels draw with.
    pub fn fill(&self) -> u8 {
        self.fill
    }

    /// Change `bFill` (only used by masks).
    pub fn set_fill(&mut self, fill: u8) {
        self.fill = fill;
    }

    /// Bounding rectangle relative to the reference point.
    pub fn rect(&self) -> Rect {
        self.rect
    }

    /// Width of the bitmap (its rectangle).
    pub fn width(&self) -> u32 {
        self.rect.width()
    }

    /// Height of the bitmap.
    pub fn height(&self) -> u32 {
        self.rect.height()
    }

    /// The reference point's position within the decoded image (`-rect.left, -rect.top`).
    pub fn reference_point(&self) -> (i32, i32) {
        (self.rect.left.wrapping_neg(), self.rect.top.wrapping_neg())
    }

    /// Size in bytes of the serialized chunk (`MBMP::CbOnFile`).
    pub fn byte_len(&self) -> usize {
        HEADER_SIZE + self.row_lens.len() * 2 + self.rows.len()
    }

    /// Serializes the bitmap (`MBMP::FWrite`), in [`Mbmp::order`] (the stored byte order).
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut w = ByteWriter::with_capacity(self.order, self.byte_len());
        w.bytes(&self.order.bo_bytes()).u16(self.osk);
        w.u8(self.mask_raw).u8(self.fill).u16(0);
        for v in [
            self.rect.left,
            self.rect.top,
            self.rect.right,
            self.rect.bottom,
        ] {
            w.i32(v);
        }
        w.i32(self.byte_len() as i32);
        for &n in &self.row_lens {
            w.u16(n);
        }
        w.bytes(&self.rows);
        w.into_vec()
    }

    fn for_each_row(&self, mut f: impl FnMut(usize, &[u8])) {
        let mut at = 0;
        for (y, &n) in self.row_lens.iter().enumerate() {
            f(y, &self.rows[at..at + n as usize]);
            at += n as usize;
        }
    }

    /// Calls `f(x, y, index)` for every opaque pixel, in bitmap coordinates (`0..width`).
    pub fn for_each_opaque(&self, mut f: impl FnMut(u32, u32, u8)) {
        let (mask, fill) = (self.mask, self.fill);
        self.for_each_row(|y, row| {
            let mut x = 0u32;
            let mut i = 0;
            while i < row.len() {
                x += row[i] as u32;
                i += 1;
                if i >= row.len() {
                    break;
                }
                let n = row[i] as usize;
                i += 1;
                for k in 0..n {
                    let v = if mask { fill } else { row[i + k] };
                    f(x + k as u32, y as u32, v);
                }
                x += n as u32;
                if !mask {
                    i += n;
                }
            }
        });
    }

    /// Decodes to an image the size of [`Mbmp::rect`]. Transparent pixels are index 0 with
    /// `opaque[i] == false`.
    pub fn to_image(&self) -> IndexedImage {
        let (w, h) = (self.width(), self.height());
        let n = w as usize * h as usize; // validated by parse
        let mut img = IndexedImage {
            width: w,
            height: h,
            pixels: vec![0; n],
            opaque: Some(vec![false; n]),
        };
        let stride = w as usize;
        let opaque = img.opaque.as_mut().expect("set above");
        self.for_each_opaque(|x, y, v| {
            let i = y as usize * stride + x as usize;
            img.pixels[i] = v;
            opaque[i] = true;
        });
        img
    }

    /// Draws onto an 8-bit canvas (`MBMP::Draw`): the reference point goes to
    /// `(x_ref, y_ref)`; everything outside the canvas is clipped.
    pub fn draw(&self, canvas: &mut IndexedImage, x_ref: i32, y_ref: i32) {
        let (cw, ch) = (canvas.width as i64, canvas.height as i64);
        let (ox, oy) = (
            self.rect.left as i64 + x_ref as i64,
            self.rect.top as i64 + y_ref as i64,
        );
        let IndexedImage { pixels, opaque, .. } = canvas;
        self.for_each_opaque(|x, y, v| {
            let (cx, cy) = (ox + x as i64, oy + y as i64);
            if cx >= 0 && cy >= 0 && cx < cw && cy < ch {
                let i = (cy * cw + cx) as usize;
                pixels[i] = v;
                if let Some(o) = opaque.as_mut() {
                    o[i] = true;
                }
            }
        });
    }

    /// `MBMP::FPtIn`: whether `(x, y)` (relative to the reference point) is an opaque pixel.
    pub fn hit_test(&self, x: i32, y: i32) -> bool {
        if !self.rect.contains(x, y) {
            return false;
        }
        let (tx, ty) = ((x - self.rect.left) as u32, (y - self.rect.top) as u32);
        let mut hit = false;
        // Rows are short; a full walk is simpler than skipping and is cheap enough.
        self.for_each_row(|row_y, row| {
            if row_y as u32 != ty || hit {
                return;
            }
            let mut x = 0u32;
            let mut i = 0;
            while i < row.len() {
                x += row[i] as u32;
                i += 1;
                if i >= row.len() {
                    break;
                }
                let n = row[i] as u32;
                i += 1;
                if tx >= x && tx < x + n {
                    hit = true;
                    return;
                }
                x += n;
                if !self.mask {
                    i += n as usize;
                }
            }
        });
        hit
    }

    /// Builds a masked bitmap from an image (`MBMP::_FInit`). Transparent pixels are those
    /// with `opaque[i] == false` (use [`IndexedImage::with_color_key`] for a key colour).
    /// Like Kauai, the result is cropped to the bounding box of the opaque pixels, runs are
    /// split at 255, and rows never end with a transparent run; the rectangle is made
    /// relative to `(ref_x, ref_y)`. Bit-exact with the original encoder.
    pub fn from_image(img: &IndexedImage, opts: EncodeOptions) -> Result<Self> {
        let (w, h) = (img.width as usize, img.height as usize);
        if checked_area(img.width, img.height)? != img.pixels.len()
            || img
                .opaque
                .as_ref()
                .is_some_and(|o| o.len() != img.pixels.len())
        {
            return Err(Error::invalid("MBMP encode: buffer size mismatch"));
        }
        let opaque_at = |x: usize, y: usize| img.is_opaque(y * w + x);
        // Pass 1: bounding box of the opaque pixels.
        let (mut x_min, mut x_lim, mut y_top, mut y_lim) = (w, 0usize, None, 0usize);
        for y in 0..h {
            let mut any = false;
            for x in 0..w {
                if opaque_at(x, y) {
                    any = true;
                    x_min = x_min.min(x);
                    x_lim = x_lim.max(x + 1);
                }
            }
            if any {
                y_top.get_or_insert(y);
                y_lim = y + 1;
            }
        }
        let mut rect = Rect::default();
        let mut row_lens = Vec::new();
        let mut rows = Vec::new();
        if let Some(y_top) = y_top {
            rect = Rect::new(x_min as i32, y_top as i32, x_lim as i32, y_lim as i32);
            // Pass 2: encode (literal port of the second loop of _FInit).
            for y in y_top..y_lim {
                let start = rows.len();
                if (x_min..x_lim).any(|x| opaque_at(x, y)) {
                    let mut x = x_min;
                    let mut run = 0usize;
                    let mut trans = true;
                    loop {
                        let at_end = x == x_lim;
                        if at_end || trans == opaque_at(x, y) || run == 255 {
                            if trans && at_end {
                                break;
                            }
                            rows.push(run as u8);
                            if !trans {
                                if !opts.mask {
                                    rows.extend_from_slice(&img.pixels[y * w + x - run..y * w + x]);
                                }
                                if at_end {
                                    break;
                                }
                            }
                            run = 0;
                            trans = !trans;
                        } else {
                            run += 1;
                            x += 1;
                        }
                    }
                }
                let n = rows.len() - start;
                let n = i16::try_from(n)
                    .map_err(|_| Error::too_large("MBMP encode: row longer than 32767 bytes"))?;
                row_lens.push(n as u16);
            }
        }
        // As `_FInit`, an empty bitmap's rectangle too (`rc.Zero()` then `rc.Offset`): the
        // shipped empty bitmaps have it at minus the reference point.
        rect = Rect::new(
            rect.left.wrapping_sub(opts.ref_x),
            rect.top.wrapping_sub(opts.ref_y),
            rect.right.wrapping_sub(opts.ref_x),
            rect.bottom.wrapping_sub(opts.ref_y),
        );
        let m = Mbmp {
            order: opts.order,
            osk: mm_core::Osk::SbWin.to_u16(),
            mask: opts.mask,
            mask_raw: opts.mask as u8,
            fill: opts.fill,
            rect,
            row_lens,
            rows,
        };
        if i32::try_from(m.byte_len()).is_err() {
            return Err(Error::too_large("MBMP encode: bitmap too large"));
        }
        Ok(m)
    }
}

/// The debug-build row check of `MBMP::PmbmpRead`.
fn check_row(row: &[u8], mask: bool, width: u32) -> Result<(), &'static str> {
    let mut x = 0u32;
    let mut i = 0usize;
    while i < row.len() {
        x += row[i] as u32;
        i += 1;
        if i >= row.len() {
            break;
        }
        let n = row[i] as usize;
        x += n as u32;
        i += if mask { 1 } else { n + 1 };
    }
    if x > width {
        return Err("runs exceed the bitmap width");
    }
    if i != row.len() {
        return Err("pixel run overruns the row");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn img(w: u32, h: u32, f: impl Fn(u32, u32) -> u8) -> IndexedImage {
        let mut px = Vec::new();
        for y in 0..h {
            for x in 0..w {
                px.push(f(x, y));
            }
        }
        IndexedImage::from_pixels(w, h, px)
            .unwrap()
            .with_color_key(0)
    }

    #[test]
    fn encode_crops_and_roundtrips() {
        let src = img(10, 6, |x, y| {
            if (2..7).contains(&x) && (1..4).contains(&y) {
                (x + y) as u8
            } else {
                0
            }
        });
        let m = Mbmp::from_image(
            &src,
            EncodeOptions {
                ref_x: 1,
                ref_y: 1,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(m.rect, Rect::new(1, 0, 6, 3));
        let bytes = m.to_bytes();
        let p = Mbmp::parse(&bytes).unwrap();
        assert_eq!(p, m);
        let dec = p.to_image();
        assert_eq!((dec.width, dec.height), (5, 3));
        assert_eq!(dec.get(0, 0), Some(3));
        assert!(p.hit_test(1, 0));
        assert!(!p.hit_test(0, 0));
        let mut canvas = IndexedImage::new(10, 6, 0).unwrap().with_color_key(0);
        p.draw(&mut canvas, 1, 1);
        for y in 0..6 {
            for x in 0..10 {
                assert_eq!(canvas.get(x, y), src.get(x, y), "{x},{y}");
            }
        }
    }

    #[test]
    fn long_runs_split_at_255() {
        let src = img(600, 1, |x, _| if x < 300 { 0 } else { 7 });
        let m = Mbmp::from_image(&src, EncodeOptions::default()).unwrap();
        assert_eq!(m.rect, Rect::new(300, 0, 600, 1));
        // 0 transparent, 255 opaque + pixels, then 0 transparent, 45 opaque + pixels
        assert_eq!(m.rows.len(), 2 + 255 + 2 + 45);
        assert_eq!(m.rows[0], 0);
        assert_eq!(m.rows[1], 255);
        assert_eq!(m.to_image().pixels, vec![7; 300]);
    }

    #[test]
    fn mask_bitmaps() {
        let src = img(4, 2, |x, y| if x == y { 9 } else { 0 });
        let m = Mbmp::from_image(
            &src,
            EncodeOptions {
                mask: true,
                fill: 42,
                ..Default::default()
            },
        )
        .unwrap();
        let p = Mbmp::parse(&m.to_bytes()).unwrap();
        assert!(p.mask);
        let d = p.to_image();
        assert_eq!(d.get(0, 0), Some(42));
        assert_eq!(d.get(1, 0), None);
        assert_eq!(d.get(1, 1), Some(42));
    }

    #[test]
    fn empty_bitmap() {
        let src = img(3, 3, |_, _| 0);
        let m = Mbmp::from_image(&src, EncodeOptions::default()).unwrap();
        assert_eq!(m.byte_len(), HEADER_SIZE);
        let p = Mbmp::parse(&m.to_bytes()).unwrap();
        assert_eq!(p.to_image().len(), 0);
        // With a reference point, the empty rectangle is moved by it, as `_FInit` does
        // (the shipped empty bitmaps hold `-1, -1, -1, -1`), and found again.
        let m = Mbmp::from_image(
            &src,
            EncodeOptions {
                ref_x: 1,
                ref_y: 1,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(m.rect, Rect::new(-1, -1, -1, -1));
        assert_eq!(m.reference_point(), (1, 1));
        let again = Mbmp::from_image(
            &m.to_image(),
            EncodeOptions {
                ref_x: 1,
                ref_y: 1,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(again.to_bytes(), m.to_bytes());
    }

    #[test]
    fn big_endian_header() {
        let src = img(3, 2, |x, _| x as u8);
        let m = Mbmp::from_image(
            &src,
            EncodeOptions {
                order: ByteOrder::Big,
                ..Default::default()
            },
        )
        .unwrap();
        let b = m.to_bytes();
        assert_eq!(&b[..2], &[0, 1]);
        assert_eq!(Mbmp::parse(&b).unwrap().to_image(), m.to_image());
    }

    #[test]
    fn rejects_malformed() {
        let src = img(3, 2, |x, _| x as u8 + 1);
        let good = Mbmp::from_image(&src, EncodeOptions::default())
            .unwrap()
            .to_bytes();
        assert!(Mbmp::parse(&good[..good.len() - 1]).is_err());
        let mut bad = good.clone();
        bad[6] = 1; // reserved
        assert!(Mbmp::parse(&bad).is_err());
        let mut bad = good.clone();
        bad[HEADER_SIZE + 4 + 1] = 200; // opaque count overruns the row
        assert!(Mbmp::parse(&bad).is_err());
        let mut bad = good;
        bad[12..16].copy_from_slice(&i32::MAX.to_le_bytes()); // huge width
        assert!(Mbmp::parse(&bad).is_err());
    }
}
