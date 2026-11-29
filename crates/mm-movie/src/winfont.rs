//! GDI text metrics of the Windows fonts 3DMM text boxes use.
//!
//! 3DMM lays text out with GDI (`kauai/SRC/RTXT2.CPP`, `GFXWIN.CPP`): a line is as wide as
//! the sum of the characters' hinted advance widths (`GetTextExtentPoint32`) and as tall
//! as `tmAscent + tmDescent + tmExternalLeading`. How long a credits box scrolls depends
//! on both, to the pixel. The fonts (Comic Sans MS, Arial, Times New Roman, Courier New)
//! are not redistributable, so `data/win_fonts.bin` keeps only their metrics, generated
//! by `data/gen_win_fonts.py`: per face, the advance widths of the cp1252 characters in
//! font units, the hinted pixel widths of the font's `hdmx` table for the sizes it lists,
//! and the `VDMX` ascent and descent per pixel size (what GDI reports as `tmAscent` and
//! `tmDescent`). Other sizes use the linear widths, rounded.
//!
//! Fonts are created with `lfHeight = -dypFont`, so a size is the em height in pixels
//! (the ppem).

use std::sync::OnceLock;

use crate::text::style;

static DATA: &[u8] = include_bytes!("../data/win_fonts.bin");

/// A font family 3DMM text boxes use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Family {
    ComicSans,
    Arial,
    TimesNewRoman,
    CourierNew,
}

impl Family {
    /// The family for a font name. Unknown fonts are measured as Arial (Windows'
    /// usual substitute for a missing TrueType face).
    pub fn for_name(name: &str) -> Family {
        let n = name.trim().to_ascii_lowercase();
        if n.starts_with("comic") {
            Family::ComicSans
        } else if n.starts_with("times") {
            Family::TimesNewRoman
        } else if n.starts_with("courier") {
            Family::CourierNew
        } else {
            Family::Arial
        }
    }

    fn code(self) -> u8 {
        match self {
            Family::ComicSans => 0,
            Family::Arial => 1,
            Family::TimesNewRoman => 2,
            Family::CourierNew => 3,
        }
    }
}

/// One face's metrics.
#[derive(Debug)]
pub struct Face {
    family: u8,
    style: u8,
    upem: u16,
    win_ascent: u16,
    win_descent: u16,
    external_leading: u16,
    default_advance: u16,
    advances: Vec<u16>,
    vdmx: Vec<(u8, u8)>,
    hdmx: Vec<(u8, Vec<u8>)>,
}

/// GDI's text metrics of a face at a size, in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PixelMetrics {
    pub ascent: i32,
    pub descent: i32,
    pub external_leading: i32,
}

impl PixelMetrics {
    /// `tmHeight + tmExternalLeading`.
    pub fn line_height(&self) -> i32 {
        self.ascent + self.descent + self.external_leading
    }
}

fn scale(units: u16, size: i32, upem: u16) -> i32 {
    // Round half up, like the fonts' own rounding of linear widths.
    ((i64::from(units) * i64::from(size) * 2 + i64::from(upem)) / (2 * i64::from(upem.max(1))))
        as i32
}

impl Face {
    /// The advance width of `ch` at `size` px.
    pub fn advance(&self, fonts: &WinFonts, ch: char, size: i32) -> i32 {
        let size = size.max(1);
        let Some(i) = fonts.index(ch).filter(|&i| self.advances[i] != 0) else {
            return scale(self.default_advance, size, self.upem);
        };
        if let Ok(ppem) = u8::try_from(size)
            && let Ok(k) = self.hdmx.binary_search_by_key(&ppem, |(p, _)| *p)
        {
            return i32::from(self.hdmx[k].1[i]);
        }
        scale(self.advances[i], size, self.upem)
    }

    /// `tmAscent`, `tmDescent` and `tmExternalLeading` at `size` px.
    pub fn metrics(&self, size: i32) -> PixelMetrics {
        let size = size.max(1);
        let ext = scale(self.external_leading, size, self.upem);
        if let Some(&(a, d)) = usize::try_from(size).ok().and_then(|s| self.vdmx.get(s))
            && (a, d) != (0, 0)
        {
            return PixelMetrics {
                ascent: i32::from(a),
                descent: i32::from(d),
                external_leading: ext,
            };
        }
        PixelMetrics {
            ascent: scale(self.win_ascent, size, self.upem),
            descent: scale(self.win_descent, size, self.upem),
            external_leading: ext,
        }
    }
}

/// All faces.
#[derive(Debug)]
pub struct WinFonts {
    /// (Unicode, index) sorted by Unicode.
    chars: Vec<(u16, usize)>,
    faces: Vec<Face>,
}

struct Rd<'a>(&'a [u8]);

impl Rd<'_> {
    fn take(&mut self, n: usize) -> Option<&[u8]> {
        if self.0.len() < n {
            return None;
        }
        let (a, b) = self.0.split_at(n);
        self.0 = b;
        Some(a)
    }
    fn u8(&mut self) -> Option<u8> {
        self.take(1).map(|b| b[0])
    }
    fn u16(&mut self) -> Option<u16> {
        self.take(2).map(|b| u16::from_le_bytes([b[0], b[1]]))
    }
}

impl WinFonts {
    fn parse(data: &[u8]) -> Option<WinFonts> {
        let mut r = Rd(data);
        if r.take(4)? != b"MMWF" || r.u16()? != 1 {
            return None;
        }
        let nchars = usize::from(r.u16()?);
        let nfaces = usize::from(r.u16()?);
        let mut chars = Vec::with_capacity(nchars);
        for i in 0..nchars {
            chars.push((r.u16()?, i));
        }
        chars.sort_unstable();
        let mut faces = Vec::with_capacity(nfaces);
        for _ in 0..nfaces {
            let family = r.u8()?;
            let style = r.u8()?;
            let upem = r.u16()?;
            let win_ascent = r.u16()?;
            let win_descent = r.u16()?;
            let external_leading = r.u16()?;
            let default_advance = r.u16()?;
            let advances = (0..nchars).map(|_| r.u16()).collect::<Option<Vec<_>>>()?;
            let vdmx = (0..256)
                .map(|_| Some((r.u8()?, r.u8()?)))
                .collect::<Option<Vec<_>>>()?;
            let n = usize::from(r.u8()?);
            let mut hdmx = Vec::with_capacity(n);
            for _ in 0..n {
                let ppem = r.u8()?;
                hdmx.push((ppem, r.take(nchars)?.to_vec()));
            }
            hdmx.sort_by_key(|(p, _)| *p);
            faces.push(Face {
                family,
                style,
                upem,
                win_ascent,
                win_descent,
                external_leading,
                default_advance,
                advances,
                vdmx,
                hdmx,
            });
        }
        (!faces.is_empty()).then_some(WinFonts { chars, faces })
    }

    /// The bundled metrics.
    pub fn get() -> &'static WinFonts {
        static FONTS: OnceLock<WinFonts> = OnceLock::new();
        FONTS.get_or_init(|| WinFonts::parse(DATA).expect("bundled win_fonts.bin is valid"))
    }

    fn index(&self, ch: char) -> Option<usize> {
        let c = u16::try_from(u32::from(ch)).ok()?;
        self.chars
            .binary_search_by_key(&c, |(u, _)| *u)
            .ok()
            .map(|k| self.chars[k].1)
    }

    /// The face GDI picks for a font name and [`style`] bits: the family's bold and/or
    /// italic face, or the closest one it has (Comic Sans MS has no italic: Windows
    /// slants the upright face, with the same widths).
    pub fn face(&self, name: &str, style_bits: u32) -> &Face {
        let fam = Family::for_name(name).code();
        let want = u8::from(style_bits & style::BOLD != 0)
            | (u8::from(style_bits & style::ITALIC != 0) << 1);
        [want, want & 1, 0]
            .iter()
            .find_map(|&s| self.faces.iter().find(|f| f.family == fam && f.style == s))
            .unwrap_or(&self.faces[0])
    }

    /// Advance width of `ch` in a font at `size` px.
    pub fn advance(&self, name: &str, style_bits: u32, size: i32, ch: char) -> i32 {
        self.face(name, style_bits).advance(self, ch, size)
    }

    /// Vertical metrics of a font at `size` px.
    pub fn metrics(&self, name: &str, style_bits: u32, size: i32) -> PixelMetrics {
        self.face(name, style_bits).metrics(size)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_metrics() {
        let f = WinFonts::get();
        assert_eq!(f.faces.len(), 14);
        // GDI: Comic Sans MS at lfHeight -24 is 26 + 7 px tall; at -14, 15 + 4.
        let m = f.metrics("Comic Sans MS", 0, 24);
        assert_eq!((m.ascent, m.descent, m.external_leading), (26, 7, 0));
        assert_eq!(f.metrics("Comic Sans MS", 0, 14).line_height(), 19);
        // Arial has external leading.
        assert!(f.metrics("Arial", 0, 24).external_leading > 0);
        // Hinted widths: 'm' is wider than 'i'; Courier is monospaced.
        assert!(f.advance("Comic Sans MS", 0, 24, 'm') > f.advance("Comic Sans MS", 0, 24, 'i'));
        assert_eq!(
            f.advance("Courier New", 0, 20, 'm'),
            f.advance("Courier New", 0, 20, 'i')
        );
        // Bold is wider; italic Comic falls back to the upright face.
        assert!(
            f.advance("Comic Sans MS", style::BOLD, 24, 'W')
                >= f.advance("Comic Sans MS", 0, 24, 'W')
        );
        assert_eq!(
            f.advance("Comic Sans MS", style::ITALIC, 24, 'W'),
            f.advance("Comic Sans MS", 0, 24, 'W')
        );
        // Unknown fonts and characters still measure.
        assert!(f.advance("Futura", 0, 24, 'a') > 0);
        assert!(f.advance("Arial", 0, 24, '\u{4e00}') > 0);
        assert!(f.advance("Arial", 0, 1000, 'a') > 0);
    }

    #[test]
    fn rejects_bad_data() {
        assert!(WinFonts::parse(b"").is_none());
        assert!(WinFonts::parse(b"MMWF\x01\x00").is_none());
        assert!(WinFonts::parse(&DATA[..DATA.len() / 2]).is_none());
    }
}
