//! Kauai rich text (`RTXT`), as used by 3DMM text boxes (`kauai/SRC/RTXT.CPP`,
//! `TXRD::_FReadChunk` / `FetchChp` / `FetchPap`).
//!
//! ```text
//! RTXT   RDOP {bo, oskFont, dxpDef, dypFont, lwAcrBack} + STN default font name
//!  +--TEXT chid 0   osk (short) + the characters (1 or 2 bytes each by osk)
//!  +--GLMP chid 0   GL of MPE {spcp = sprm << 24 | cp, lw}, sorted by spcp
//!  +--AGPA chid 0   AG of arguments too big for an MPE (fonts: onn, osk, STN name)
//! ```
//!
//! A property applies from its MPE's cp up to the next MPE of the same sprm. Character
//! sprms: 1 style (`lw` byte 0 = font style bits, byte 1 = signed baseline offset, high
//! word = size delta from the default), 2 font (1-based AGPA index), 3 foreground and
//! 4 background colour (`ACR` relative to black / clear). Paragraph sprms: 128 alignment
//! and indent, 129 line spacing, 130 spacing after.

use mm_chunky::group::{Group, List};
use mm_chunky::{ChunkId, ChunkyFile};
use mm_core::stn::{Osk, decode_single_byte, decode_stn};
use mm_core::{ByteReader, ChildId, ChunkTag, Error, Result};

/// `kctgText`.
pub const TEXT: ChunkTag = ChunkTag::new(b"TEXT");
/// `kctgTxtProps`.
pub const GLMP: ChunkTag = ChunkTag::new(b"GLMP");
/// `kctgTxtPropArgs`.
pub const AGPA: ChunkTag = ChunkTag::new(b"AGPA");

/// Font style bits (`fontBold`, ...).
pub mod style {
    pub const BOLD: u32 = 1;
    pub const ITALIC: u32 = 2;
    pub const UNDERLINE: u32 = 4;
    pub const BOXED: u32 = 8;
}

/// A Kauai colour (`ACR`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Acr {
    /// An RGB colour.
    Rgb([u8; 3]),
    /// A palette index (3DMM text colours are indices into the studio palette).
    Index(u8),
    /// Transparent (`kacrClear`).
    Clear,
    /// `kacrInvert`.
    Invert,
    /// Anything else (raw value).
    Other(u32),
}

impl Acr {
    /// `kacrBlack`.
    pub const BLACK: Acr = Acr::Rgb([0, 0, 0]);
    /// `kacrYellow`.
    pub const YELLOW: Acr = Acr::Rgb([255, 255, 0]);
    /// Decode the 32-bit value.
    pub fn from_lw(v: u32) -> Acr {
        match v >> 24 {
            0x01 => Acr::Rgb([(v >> 16) as u8, (v >> 8) as u8, v as u8]),
            0xFE => Acr::Index(v as u8),
            0xFF if v == 0xFFFF_FFFF => Acr::Clear,
            0xFF if v == 0xFF00_0000 => Acr::Invert,
            _ => Acr::Other(v),
        }
    }
    /// The colour with the given palette, if opaque.
    pub fn rgb(self, palette: &[[u8; 3]]) -> Option<[u8; 3]> {
        match self {
            Acr::Rgb(c) => Some(c),
            Acr::Index(i) => palette.get(i as usize).copied(),
            _ => None,
        }
    }
}

/// Character properties (`CHP`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CharProps {
    /// [`style`] bits.
    pub style: u32,
    /// Font name.
    pub font: String,
    /// Font height in pixels (`dypFont`).
    pub size: i32,
    /// Baseline offset (sub/superscript).
    pub offset: i32,
    pub fore: Acr,
    pub back: Acr,
}

impl CharProps {
    /// The text colour 3DMM draws: a text box shows black text in yellow
    /// (`TBXG::_FetchChp`), so the default colour of every text box is yellow.
    pub fn shown_fore(&self) -> Acr {
        if self.fore == Acr::BLACK {
            Acr::YELLOW
        } else {
            self.fore
        }
    }
}

/// A run of characters `start..end` with the same properties.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextRun {
    pub start: usize,
    pub end: usize,
    pub props: CharProps,
}

/// Paragraph alignment (`jc`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Justify {
    Left,
    Right,
    Center,
}

/// Paragraph properties (`PAP`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParaProps {
    pub justify: Justify,
    /// `nd`: indent kind.
    pub indent: u8,
    /// `dxpTab`.
    pub tab: i32,
    /// Line height = `line_num / 256 * natural + line_extra`.
    pub line_num: i32,
    pub line_extra: i32,
    pub after_num: i32,
    pub after_extra: i32,
}

impl Default for ParaProps {
    fn default() -> Self {
        ParaProps {
            justify: Justify::Left,
            indent: 0,
            tab: 72 / 4,
            line_num: 256,
            line_extra: 0,
            after_num: 256,
            after_extra: 0,
        }
    }
}

/// A paragraph `start..end` (end excludes the paragraph mark).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paragraph {
    pub start: usize,
    pub end: usize,
    pub props: ParaProps,
}

/// A decoded rich text document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RichText {
    /// The characters (paragraphs separated by `\r`).
    pub text: String,
    /// Default font name (`stnFontDef`).
    pub default_font: String,
    /// Default font height in pixels.
    pub default_size: i32,
    /// `dxpDef`: the document's default width.
    pub default_width: i32,
    /// Document background (`lwAcrBack`).
    pub background: Acr,
    /// Character runs covering the whole text.
    pub runs: Vec<TextRun>,
    pub paragraphs: Vec<Paragraph>,
    /// sprms that were present but not understood (object sprms, client sprms).
    pub unknown_sprms: Vec<u8>,
}

impl RichText {
    /// The plain text with paragraph marks as `\n`.
    pub fn plain(&self) -> String {
        self.text.replace("\r\n", "\n").replace('\r', "\n")
    }

    /// Load the RTXT chunk `id` and its children.
    pub fn load(file: &ChunkyFile, id: ChunkId) -> Result<RichText> {
        let c = file
            .get_id(id)
            .ok_or_else(|| Error::not_found(format!("{id}")))?;
        let data = file.data(c)?;
        let text_data = match file.child_by_chid(id, ChildId(0), TEXT) {
            Some(t) => file.data(t)?.into_owned(),
            None => return Err(Error::invalid("RTXT without TEXT")),
        };
        let props = match file.child_by_chid(id, ChildId(0), GLMP) {
            Some(t) => file.data(t)?.into_owned(),
            None => return Err(Error::invalid("RTXT without GLMP")),
        };
        let args = match file.child_by_chid(id, ChildId(0), AGPA) {
            Some(t) => Some(file.data(t)?.into_owned()),
            None => None,
        };
        RichText::parse(&data, &text_data, &props, args.as_deref())
    }

    /// Decode from the RTXT, TEXT, GLMP and (optional) AGPA payloads.
    pub fn parse(rdop: &[u8], text: &[u8], glmp: &[u8], agpa: Option<&[u8]>) -> Result<RichText> {
        let (mut r, _osk_font) = ByteReader::with_bo_osk(rdop, "RDOP")?;
        let default_width = r.i32()?;
        let default_size = r.i32()?;
        let background = Acr::from_lw(r.u32()?);
        if !(4..=256).contains(&default_size) {
            return Err(Error::invalid(format!(
                "RDOP: default font size {default_size}"
            )));
        }
        let default_font = decode_stn(r.rest())
            .map(|(s, _)| s.text)
            .unwrap_or_default();

        // TEXT: osk then characters.
        let tosk = text
            .get(..2)
            .map(|b| u16::from_le_bytes([b[0], b[1]]))
            .and_then(Osk::from_u16)
            .ok_or_else(|| Error::invalid("TEXT: bad osk"))?;
        let body = &text[2..];
        let string = match tosk.char_size() {
            1 => decode_single_byte(body, tosk),
            _ => {
                let be = tosk == Osk::UniMac;
                let units: Vec<u16> = body
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|c| {
                        if be {
                            u16::from_be_bytes([c[0], c[1]])
                        } else {
                            u16::from_le_bytes([c[0], c[1]])
                        }
                    })
                    .collect();
                String::from_utf16_lossy(&units)
            }
        };
        let chars: Vec<char> = string.chars().collect();

        // GLMP.
        let gl = List::parse_gl(glmp)?;
        if gl.entry_size != 8 {
            return Err(Error::invalid(format!(
                "GLMP: entry size {} (expected 8)",
                gl.entry_size
            )));
        }
        let mut mpes = Vec::with_capacity(gl.len());
        for e in gl.iter().flatten() {
            let mut r = ByteReader::new(e, gl.order);
            let spcp = r.u32()?;
            let lw = r.i32()?;
            mpes.push(((spcp >> 24) as u8, (spcp & 0x00FF_FFFF) as usize, lw));
        }

        // AGPA: fonts.
        let mut fonts: Vec<Option<String>> = Vec::new();
        if let Some(a) = agpa {
            let ag = Group::parse_ag(a)?;
            for e in ag.iter() {
                fonts.push(e.and_then(|e| {
                    let name = e.var.get(6..)?;
                    decode_stn(name).ok().map(|(s, _)| s.text)
                }));
            }
        }

        // Value of sprm at cp: the MPE with the largest cp <= cp.
        let find = |sprm: u8, cp: usize| -> Option<i32> {
            mpes.iter()
                .filter(|(s, c, _)| *s == sprm && *c <= cp)
                .max_by_key(|(_, c, _)| *c)
                .map(|&(_, _, lw)| lw)
        };
        let chp_at = |cp: usize| -> CharProps {
            let mut p = CharProps {
                style: 0,
                font: default_font.clone(),
                size: default_size,
                offset: 0,
                fore: Acr::BLACK,
                back: Acr::Clear,
            };
            if let Some(lw) = find(1, cp) {
                p.style = (lw & 0xFF) as u32;
                p.offset = i32::from(((lw >> 8) & 0xFF) as u8 as i8);
                p.size = default_size.saturating_add(i32::from((lw >> 16) as i16));
            }
            if let Some(lw) = find(2, cp)
                && lw > 0
                && let Some(Some(f)) = fonts.get((lw - 1) as usize)
            {
                p.font = f.clone();
            }
            if let Some(lw) = find(3, cp)
                && lw != 0
            {
                p.fore = Acr::from_lw(0x0100_0000u32.wrapping_add(lw as u32));
            }
            if let Some(lw) = find(4, cp)
                && lw != 0
            {
                p.back = Acr::from_lw(0xFFFF_FFFFu32.wrapping_add(lw as u32));
            }
            p
        };

        // Runs: split where any character property changes.
        let mut bounds: Vec<usize> = mpes
            .iter()
            .filter(|(s, _, _)| (1..=4).contains(s))
            .map(|&(_, c, _)| c.min(chars.len()))
            .collect();
        bounds.push(0);
        bounds.push(chars.len());
        bounds.sort_unstable();
        bounds.dedup();
        let mut runs: Vec<TextRun> = Vec::new();
        for w in bounds.windows(2) {
            let (start, end) = (w[0], w[1]);
            if start >= end {
                continue;
            }
            let props = chp_at(start);
            match runs.last_mut() {
                Some(last) if last.props == props && last.end == start => last.end = end,
                _ => runs.push(TextRun { start, end, props }),
            }
        }

        // Paragraphs.
        let pap_at = |cp: usize| -> ParaProps {
            let mut p = ParaProps::default();
            if let Some(lw) = find(128, cp) {
                p.justify = match (lw as u32 >> 24) as u8 {
                    1 => Justify::Right,
                    2 => Justify::Center,
                    _ => Justify::Left,
                };
                p.indent = (lw as u32 >> 16) as u8;
                p.tab += i32::from(lw as i16);
            }
            if let Some(lw) = find(129, cp) {
                p.line_num += i32::from((lw >> 16) as i16);
                p.line_extra = i32::from(lw as i16);
            }
            if let Some(lw) = find(130, cp) {
                p.after_num += i32::from((lw >> 16) as i16);
                p.after_extra = i32::from(lw as i16);
            }
            p
        };
        let mut paragraphs = Vec::new();
        let mut start = 0usize;
        for (i, &ch) in chars.iter().enumerate() {
            if ch == '\r' || ch == '\n' {
                // "\r\n" is one paragraph mark.
                if ch == '\n' && i > 0 && chars[i - 1] == '\r' {
                    start = i + 1;
                    continue;
                }
                paragraphs.push(Paragraph {
                    start,
                    end: i,
                    props: pap_at(start),
                });
                start = i + 1;
            }
        }
        if start < chars.len() || paragraphs.is_empty() {
            paragraphs.push(Paragraph {
                start,
                end: chars.len(),
                props: pap_at(start),
            });
        }

        let mut unknown_sprms: Vec<u8> = mpes
            .iter()
            .map(|&(s, _, _)| s)
            .filter(|s| !matches!(s, 1..=4 | 128..=130))
            .collect();
        unknown_sprms.sort_unstable();
        unknown_sprms.dedup();

        Ok(RichText {
            text: string,
            default_font,
            default_size,
            default_width,
            background,
            runs,
            paragraphs,
            unknown_sprms,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn acr() {
        assert_eq!(Acr::from_lw(0xFFFF_FFFF), Acr::Clear);
        assert_eq!(Acr::from_lw(0x0100_0000), Acr::BLACK);
        assert_eq!(Acr::from_lw(0xFE00_0023), Acr::Index(0x23));
    }

    #[test]
    fn black_text_is_shown_yellow() {
        let mut p = CharProps {
            style: 0,
            font: String::new(),
            size: 14,
            offset: 0,
            fore: Acr::BLACK,
            back: Acr::Clear,
        };
        assert_eq!(p.shown_fore(), Acr::Rgb([255, 255, 0]));
        p.fore = Acr::Index(35);
        assert_eq!(p.shown_fore(), Acr::Index(35));
        p.fore = Acr::Rgb([1, 0, 0]);
        assert_eq!(p.shown_fore(), Acr::Rgb([1, 0, 0]));
    }

    proptest! {
        #[test]
        fn parse_never_panics(a in proptest::collection::vec(any::<u8>(), 0..64),
                              b in proptest::collection::vec(any::<u8>(), 0..64),
                              c in proptest::collection::vec(any::<u8>(), 0..64),
                              d in proptest::collection::vec(any::<u8>(), 0..64)) {
            let _ = RichText::parse(&a, &b, &c, Some(&d));
        }
    }
}
