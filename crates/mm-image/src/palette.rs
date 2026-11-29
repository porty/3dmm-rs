//! Palettes: Kauai `GLCR` colour tables and the 256-entry screen palette.
//!
//! A `GLCR` chunk (`kctgColorTable`, `kauai/SRC/FRAMEDEF.H`) is a `GL` whose entries are
//! Kauai `CLR`s (`kauai/SRC/GFX.H`): `{ bBlue, bGreen, bRed, bZero }` — the same layout as
//! a Windows `RGBQUAD`. A file written on a big-endian machine stores each CLR as a swapped
//! long (`BKGD::_FInit` calls `SwapBytesRglw` when `bo == kboOther`), i.e. `zero, red, green,
//! blue`.
//!
//! Where 3DMM's palette comes from (see `docs/formats/images.md`):
//! * The studio loads the common palette, `GLCR` 0x20001 (`kidPalette`), compiled by
//!   `SRC/STUDIO/STUDIO.CHT` from `SRC/STUDIO/BMP/SOCPAL.BMP` (`STDIO::_FOpenStudio`), and
//!   its script switches the screen to it with a palette transition. [`Palette::studio`]
//!   embeds it.
//! * Each background may carry a `GLCR` child (chid 0) holding colours for indices
//!   `bIndexBase..` (`BKGDF.bIndexBase`, 10 in all shipped backgrounds, 236 entries).
//!   `MVIE::DoTrans` copies it over the system palette when the scene's background comes
//!   on screen. Entries 10..=155 equal the studio palette in all shipped backgrounds (the
//!   shared range used by actor and prop textures); 156..=245 are per-background.

use mm_chunky::group::{self, List};
use mm_core::{ByteOrder, Error, Result};

use crate::socpal::SOCPAL;

/// An RGB colour.
pub type Rgb = [u8; 3];

/// A Kauai `CLR` entry. `zero` is the fourth byte (`bZero`), kept for exact round trips:
/// it is not always zero in shipped data.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Clr {
    pub red: u8,
    pub green: u8,
    pub blue: u8,
    pub zero: u8,
}

impl Clr {
    /// The colour as RGB.
    pub fn rgb(self) -> Rgb {
        [self.red, self.green, self.blue]
    }
    /// A CLR from RGB with `zero` = 0.
    pub fn from_rgb([red, green, blue]: Rgb) -> Self {
        Clr {
            red,
            green,
            blue,
            zero: 0,
        }
    }
    fn from_bytes(b: &[u8], order: ByteOrder) -> Self {
        match order {
            ByteOrder::Little => Clr {
                blue: b[0],
                green: b[1],
                red: b[2],
                zero: b[3],
            },
            ByteOrder::Big => Clr {
                zero: b[0],
                red: b[1],
                green: b[2],
                blue: b[3],
            },
        }
    }
    fn to_bytes(self, order: ByteOrder) -> [u8; 4] {
        match order {
            ByteOrder::Little => [self.blue, self.green, self.red, self.zero],
            ByteOrder::Big => [self.zero, self.red, self.green, self.blue],
        }
    }
}

/// A parsed `GLCR` chunk: a GL of [`Clr`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ColorTable {
    /// Byte order the GL was written in.
    pub order: ByteOrder,
    /// Writer's osk.
    pub osk: u16,
    pub entries: Vec<Clr>,
}

impl ColorTable {
    /// Parses a `GLCR` payload (`GL::PglRead`; the entry size must be 4).
    pub fn parse(data: &[u8]) -> Result<Self> {
        let gl = List::parse_gl(data)?;
        if gl.entry_size != 4 {
            return Err(Error::invalid(format!(
                "GLCR: entry size {} (expected 4)",
                gl.entry_size
            )));
        }
        if gl.len() > 256 {
            return Err(Error::invalid(format!(
                "GLCR: {} entries (at most 256)",
                gl.len()
            )));
        }
        let entries = gl
            .iter()
            .map(|e| Clr::from_bytes(e.unwrap_or(&[0; 4]), gl.order))
            .collect();
        Ok(ColorTable {
            order: gl.order,
            osk: gl.osk,
            entries,
        })
    }

    /// A table from RGB colours (little endian, Windows osk, `zero` bytes 0).
    pub fn from_rgb(colors: &[Rgb]) -> Self {
        ColorTable {
            order: ByteOrder::Little,
            osk: mm_core::Osk::SbWin.to_u16(),
            entries: colors.iter().map(|&c| Clr::from_rgb(c)).collect(),
        }
    }

    /// Serializes back to a `GLCR` payload (`GL::FWrite`).
    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        let raw: Vec<[u8; 4]> = self
            .entries
            .iter()
            .map(|c| c.to_bytes(self.order))
            .collect();
        let refs: Vec<&[u8]> = raw.iter().map(|e| &e[..]).collect();
        group::write_gl(self.order, self.osk, 4, &refs)
    }

    /// The colours as RGB.
    pub fn colors(&self) -> Vec<Rgb> {
        self.entries.iter().map(|c| c.rgb()).collect()
    }

    /// The table as a full palette starting at index 0 (missing entries black).
    pub fn to_palette(&self) -> Palette {
        let mut p = Palette::black();
        p.overlay(0, self.entries.iter().map(|c| c.rgb()));
        p
    }
}

/// A 256-entry screen palette (what `GPT::SetActiveColors` installs).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Palette {
    pub colors: [Rgb; 256],
}

impl Default for Palette {
    fn default() -> Self {
        Self::studio()
    }
}

impl Palette {
    /// The 3DMM studio palette (`GLCR` 0x20001 from `SOCPAL.BMP`). This is the system
    /// palette for thumbnails, UI art and actor/prop textures; backgrounds patch it with
    /// their own `GLCR` (see [`Palette::with_overlay`]).
    pub fn studio() -> Self {
        Palette { colors: SOCPAL }
    }

    /// All black.
    pub fn black() -> Self {
        Palette {
            colors: [[0; 3]; 256],
        }
    }

    /// Entry `i` = `(i, i, i)`; useful to look at raw indices.
    pub fn grayscale() -> Self {
        let mut colors = [[0; 3]; 256];
        for (i, c) in colors.iter_mut().enumerate() {
            *c = [i as u8; 3];
        }
        Palette { colors }
    }

    /// Copies `colors` over this palette starting at index `first` (as `MVIE::DoTrans`
    /// does with a background's GLCR). Colours that would land past 255 are ignored.
    pub fn overlay(&mut self, first: usize, colors: impl IntoIterator<Item = Rgb>) {
        for (dst, c) in self.colors.iter_mut().skip(first).zip(colors) {
            *dst = c;
        }
    }

    /// A copy with `table` overlaid at `first`.
    pub fn with_overlay(&self, first: usize, table: &ColorTable) -> Palette {
        let mut p = self.clone();
        p.overlay(first, table.entries.iter().map(|c| c.rgb()));
        p
    }

    /// Colour `i`.
    pub fn get(&self, i: u8) -> Rgb {
        self.colors[i as usize]
    }

    /// The palette as opaque RGBA (handy for `mm_gui::Framebuffer::blit_indexed`).
    pub fn rgba(&self) -> [[u8; 4]; 256] {
        self.colors.map(|[r, g, b]| [r, g, b, 255])
    }

    /// Reads the colour table of an 8-bit Windows `.bmp` file (`FReadBitmap`): e.g.
    /// `SOCPAL.BMP`. Only the palette is read.
    pub fn from_bmp(data: &[u8]) -> Result<Self> {
        let rd = |at: usize, n: usize| {
            data.get(at..at + n)
                .ok_or_else(|| Error::invalid("BMP: truncated header"))
        };
        if rd(0, 2)? != b"BM" {
            return Err(Error::invalid("BMP: missing BM signature"));
        }
        let u32_at = |at: usize| -> Result<u32> {
            let b = rd(at, 4)?;
            Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        };
        let bi_size = u32_at(14)? as usize;
        let bit_count = u16::from_le_bytes(rd(28, 2)?.try_into().unwrap_or([0, 0]));
        if bi_size != 40 || bit_count != 8 {
            return Err(Error::unsupported(
                "BMP: only 8-bit BITMAPINFOHEADER bitmaps",
            ));
        }
        let used = u32_at(46)? as usize;
        let n = if used == 0 { 256 } else { used.min(256) };
        let table = rd(14 + bi_size, n * 4)?;
        let mut p = Palette::black();
        for (dst, q) in p.colors.iter_mut().zip(table.as_chunks::<4>().0) {
            *dst = [q[2], q[1], q[0]];
        }
        Ok(p)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glcr_roundtrip_both_orders() {
        for order in [ByteOrder::Little, ByteOrder::Big] {
            let t = ColorTable {
                order,
                osk: 0x0303,
                entries: vec![
                    Clr {
                        red: 1,
                        green: 2,
                        blue: 3,
                        zero: 0,
                    },
                    Clr {
                        red: 250,
                        green: 128,
                        blue: 7,
                        zero: 119,
                    },
                ],
            };
            let b = t.to_bytes().unwrap();
            assert_eq!(ColorTable::parse(&b).unwrap(), t);
        }
        let le = ColorTable::from_rgb(&[[10, 20, 30]]).to_bytes().unwrap();
        assert_eq!(&le[12..], &[30, 20, 10, 0]);
    }

    #[test]
    fn glcr_rejects_bad() {
        assert!(ColorTable::parse(&[]).is_err());
        let bad = group::write_gl(ByteOrder::Little, 0x303, 3, &[&[1, 2, 3]]).unwrap();
        assert!(ColorTable::parse(&bad).is_err());
    }

    #[test]
    fn overlay_clips() {
        let mut p = Palette::black();
        p.overlay(254, [[1, 1, 1], [2, 2, 2], [3, 3, 3]]);
        assert_eq!(p.get(254), [1, 1, 1]);
        assert_eq!(p.get(255), [2, 2, 2]);
        assert_eq!(Palette::studio().get(255), [255, 255, 255]);
    }
}
