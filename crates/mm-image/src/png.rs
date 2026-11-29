//! PNG export (feature `png`). Writes to any `std::io::Write`; no file-system access
//! except in the `*_file` helpers.

use std::io::Write;

use mm_core::{Error, Result};

use crate::image::{GrayImage, IndexedImage, RgbaImage};
use crate::palette::Palette;

fn enc_err(e: impl std::fmt::Display) -> Error {
    Error::invalid(format!("PNG encode: {e}"))
}

fn write_raw<W: Write>(
    out: W,
    w: u32,
    h: u32,
    color: png::ColorType,
    setup: impl FnOnce(&mut png::Encoder<'_, W>),
    data: &[u8],
) -> Result<()> {
    let mut enc = png::Encoder::new(out, w, h);
    enc.set_color(color);
    enc.set_depth(png::BitDepth::Eight);
    setup(&mut enc);
    let mut wr = enc.write_header().map_err(enc_err)?;
    wr.write_image_data(data).map_err(enc_err)?;
    wr.finish().map_err(enc_err)
}

/// Writes an RGBA image as PNG.
pub fn write_rgba<W: Write>(out: W, img: &RgbaImage) -> Result<()> {
    write_raw(
        out,
        img.width,
        img.height,
        png::ColorType::Rgba,
        |_| {},
        &img.rgba,
    )
}

/// Writes a greyscale image as PNG.
pub fn write_gray<W: Write>(out: W, img: &GrayImage) -> Result<()> {
    write_raw(
        out,
        img.width,
        img.height,
        png::ColorType::Grayscale,
        |_| {},
        &img.luma,
    )
}

/// Writes an indexed image as RGBA PNG with `palette` (transparent pixels get alpha 0).
pub fn write_indexed<W: Write>(out: W, img: &IndexedImage, palette: &Palette) -> Result<()> {
    write_rgba(out, &img.to_rgba_image(palette))
}

/// Writes an indexed image as a palettized (8-bit, PLTE) PNG, preserving the raw
/// indices. Transparent pixels are written as index `transparent_index`, which is made
/// fully transparent with a `tRNS` chunk; pass `None` to write them as index 0, opaque.
pub fn write_paletted<W: Write>(
    out: W,
    img: &IndexedImage,
    palette: &Palette,
    transparent_index: Option<u8>,
) -> Result<()> {
    let plte: Vec<u8> = palette.colors.iter().flatten().copied().collect();
    let mut px = img.pixels.clone();
    if let Some(t) = transparent_index {
        for (i, p) in px.iter_mut().enumerate() {
            if !img.is_opaque(i) {
                *p = t;
            }
        }
    }
    let trns = transparent_index.map(|t| {
        let mut a = vec![255u8; t as usize + 1];
        a[t as usize] = 0;
        a
    });
    write_raw(
        out,
        img.width,
        img.height,
        png::ColorType::Indexed,
        |enc| {
            enc.set_palette(plte);
            if let Some(a) = trns {
                enc.set_trns(a);
            }
        },
        &px,
    )
}

/// Encodes an RGBA image to PNG bytes.
pub fn rgba_to_vec(img: &RgbaImage) -> Result<Vec<u8>> {
    let mut v = Vec::new();
    write_rgba(&mut v, img)?;
    Ok(v)
}

/// Encodes a video frame to PNG bytes quickly: an opaque image as RGB (alpha dropped),
/// with fast compression (`fdeflate`; a few times faster than the default level, files
/// somewhat larger).
pub fn frame_to_vec(img: &RgbaImage) -> Result<Vec<u8>> {
    let n = (img.width as usize) * (img.height as usize);
    let px = img
        .rgba
        .get(..n * 4)
        .ok_or_else(|| enc_err("short pixel data"))?;
    let opaque = px.as_chunks::<4>().0.iter().all(|p| p[3] == 255);
    let mut v = Vec::new();
    if opaque {
        let rgb: Vec<u8> = px
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[1], p[2]])
            .collect();
        write_raw(
            &mut v,
            img.width,
            img.height,
            png::ColorType::Rgb,
            |e| e.set_compression(png::Compression::Fast),
            &rgb,
        )?;
    } else {
        write_raw(
            &mut v,
            img.width,
            img.height,
            png::ColorType::Rgba,
            |e| e.set_compression(png::Compression::Fast),
            px,
        )?;
    }
    Ok(v)
}

/// Writes an RGBA image to a PNG file.
pub fn save_rgba(path: impl AsRef<std::path::Path>, img: &RgbaImage) -> Result<()> {
    let f = std::io::BufWriter::new(std::fs::File::create(path)?);
    write_rgba(f, img)
}

/// Writes a greyscale image to a PNG file.
pub fn save_gray(path: impl AsRef<std::path::Path>, img: &GrayImage) -> Result<()> {
    let f = std::io::BufWriter::new(std::fs::File::create(path)?);
    write_gray(f, img)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_and_decodes() {
        let img = IndexedImage::from_pixels(2, 2, vec![0, 1, 2, 3])
            .unwrap()
            .with_color_key(0);
        let rgba = img.to_rgba_image(&Palette::studio());
        let bytes = rgba_to_vec(&rgba).unwrap();
        let dec = png::Decoder::new(std::io::Cursor::new(&bytes));
        let mut r = dec.read_info().unwrap();
        let mut buf = vec![0; r.output_buffer_size().unwrap()];
        let info = r.next_frame(&mut buf).unwrap();
        assert_eq!((info.width, info.height), (2, 2));
        assert_eq!(&buf[..16], &rgba.rgba[..]);
        let mut v = Vec::new();
        write_paletted(&mut v, &img, &Palette::studio(), Some(0)).unwrap();
        assert!(v.starts_with(b"\x89PNG"));
    }

    #[test]
    fn frames_round_trip() {
        let dec = |bytes: &[u8]| {
            let mut r = png::Decoder::new(std::io::Cursor::new(bytes))
                .read_info()
                .unwrap();
            let mut buf = vec![0; r.output_buffer_size().unwrap()];
            let info = r.next_frame(&mut buf).unwrap();
            buf.truncate(info.buffer_size());
            (info.color_type, buf)
        };
        let mut img = RgbaImage {
            width: 3,
            height: 2,
            rgba: (0..24)
                .map(|i| if i % 4 == 3 { 255 } else { i * 10 })
                .collect(),
        };
        let (ct, px) = dec(&frame_to_vec(&img).unwrap());
        assert_eq!(ct, png::ColorType::Rgb);
        let rgb: Vec<u8> = img
            .rgba
            .chunks(4)
            .flat_map(|p| [p[0], p[1], p[2]])
            .collect();
        assert_eq!(px, rgb);
        img.rgba[3] = 7;
        let (ct, px) = dec(&frame_to_vec(&img).unwrap());
        assert_eq!(ct, png::ColorType::Rgba);
        assert_eq!(px, img.rgba);
    }
}
