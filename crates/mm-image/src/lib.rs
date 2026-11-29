//! 3D Movie Maker image formats.
//!
//! * [`Palette`] / [`ColorTable`] — the 256-colour screen palette and `GLCR` chunks
//!   ([`Palette::studio`] is the studio's system palette from `SOCPAL.BMP`).
//! * [`IndexedImage`] — 8-bit pixels plus per-pixel opacity; [`RgbaImage`], [`GrayImage`].
//! * [`Mbmp`] — `MBMP`/`MASK` masked RLE bitmaps (backgrounds, thumbnails, UI art), decode
//!   and bit-exact encode.
//! * [`Tmap`] — `TMAP` BRender pixel-map textures.
//! * [`Zbmp`] — `ZBMP` 16-bit depth buffers.
//! * [`decode_chunk`] — decode any of the above from a chunk tag and payload.
//! * [`scale`] — resampling: nearest, bilinear, Lanczos-3 and an xBRZ-style upscaler.
//! * `png` (feature `png`) — PNG writers; `image` feature — `image` crate conversions.
//!
//! All parsing is bounds checked, size limited ([`image::MAX_PIXELS`]) and never panics on
//! malformed input. Nothing here touches the file system except `png::save_*`.
//! See `docs/formats/images.md`.

#![forbid(unsafe_code)]

pub mod image;
pub mod mbmp;
pub mod palette;
#[cfg(feature = "png")]
pub mod png;
pub mod scale;
mod socpal;
pub mod tmap;
pub mod zbmp;

pub use image::{GrayImage, IndexedImage, RgbaImage};
pub use mbmp::{EncodeOptions, Mbmp, Rect};
pub use palette::{Clr, ColorTable, Palette, Rgb};
pub use tmap::Tmap;
pub use zbmp::Zbmp;

use mm_core::{ChunkTag, Error, Result};

/// Chunk tags this crate decodes.
pub mod tags {
    use mm_core::ChunkTag;
    /// `kctgMbmp`.
    pub const MBMP: ChunkTag = ChunkTag::new(b"MBMP");
    /// `kctgMask` (an MBMP, usually with `fMask` set).
    pub const MASK: ChunkTag = ChunkTag::new(b"MASK");
    /// `kctgTmap`.
    pub const TMAP: ChunkTag = ChunkTag::new(b"TMAP");
    /// `kctgZbmp`.
    pub const ZBMP: ChunkTag = ChunkTag::new(b"ZBMP");
    /// `kctgColorTable`.
    pub const GLCR: ChunkTag = ChunkTag::new(b"GLCR");
}

/// Any image-like chunk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImageChunk {
    Mbmp(Mbmp),
    Tmap(Tmap),
    Zbmp(Zbmp),
    Palette(ColorTable),
}

impl ImageChunk {
    /// Serializes back to the chunk payload.
    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        match self {
            ImageChunk::Mbmp(m) => Ok(m.to_bytes()),
            ImageChunk::Tmap(t) => Ok(t.to_bytes()),
            ImageChunk::Zbmp(z) => z.to_bytes(),
            ImageChunk::Palette(c) => c.to_bytes(),
        }
    }
}

/// Whether [`decode_chunk`] understands `tag`.
pub fn is_image_tag(tag: ChunkTag) -> bool {
    [tags::MBMP, tags::MASK, tags::TMAP, tags::ZBMP, tags::GLCR].contains(&tag)
}

/// Decodes an (already decompressed) chunk payload by tag.
pub fn decode_chunk(tag: ChunkTag, data: &[u8]) -> Result<ImageChunk> {
    Ok(match tag {
        t if t == tags::MBMP || t == tags::MASK => ImageChunk::Mbmp(Mbmp::parse(data)?),
        t if t == tags::TMAP => ImageChunk::Tmap(Tmap::parse(data)?),
        t if t == tags::ZBMP => ImageChunk::Zbmp(Zbmp::parse(data)?),
        t if t == tags::GLCR => ImageChunk::Palette(ColorTable::parse(data)?),
        t => return Err(Error::unsupported(format!("not an image chunk: {t}"))),
    })
}
