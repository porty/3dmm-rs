//! Rich text as stored (`TXRD::FSaveToChunk`, `kauai/SRC/RTXT.CPP`).
//!
//! [`crate::RichText`] is a view for display: runs and paragraphs with resolved
//! properties. Kauai stores the *property map* instead: a sorted list of `MPE {spcp, lw}`
//! entries (each "from this cp on, this sprm has this value") and, for fonts, an `AG` of
//! arguments with reference counts. Two documents that display the same can be stored
//! differently, depending on their edit history. [`RichTextRecord`] keeps the stored
//! form exactly, so an unedited text box can be written back byte for byte, and
//! [`RichTextRecord::from_rich_text`] builds the stored form Kauai would produce for a
//! document typed afresh (one MPE wherever a property changes).
//!
//! ```text
//! RTXT   RDOP {bo, oskFont, dxpDef, dypFont, lwAcrBack} + STN default font name
//!  +--TEXT chid 0   osk (short) + the characters, no terminator
//!  +--GLMP chid 0   GL of MPE {spcp = sprm << 24 | cp, lw}, sorted by spcp
//!  +--AGPA chid 0   AG: fixed cact = sprm << 24 | references; var = onn, osk, STN
//!                   (only written when the AG has entries)
//! ```

use mm_chunky::group::{Group, List};
use mm_chunky::{ChunkId, ChunkyFile};
use mm_core::stn::{self, Osk, Stn};
use mm_core::{ByteOrder, ByteReader, ByteWriter, ChildId, Error, Result};

use super::{Format, Layout, stored_layout};
use crate::text::{AGPA, Acr, GLMP, Justify, RichText, TEXT};

/// `sprmStyle`: font style bits, baseline offset, size delta.
pub const SPRM_STYLE: u8 = 1;
/// `sprmFont`: 1-based index of a font argument (0 = default font).
pub const SPRM_FONT: u8 = 2;
/// `sprmForeColor`: `ACR` minus `kacrBlack`.
pub const SPRM_FORE: u8 = 3;
/// `sprmBackColor`: `ACR` minus `kacrClear`.
pub const SPRM_BACK: u8 = 4;
/// `sprmHorz`: justification, indent, tab width.
pub const SPRM_HORZ: u8 = 128;
/// `sprmVert`: line spacing.
pub const SPRM_VERT: u8 = 129;
/// `sprmAfter`: spacing after the paragraph.
pub const SPRM_AFTER: u8 = 130;
/// `kdxpTabDef` (`kdzpInch / 4`).
const TAB_DEFAULT: i32 = 72 / 4;
/// `kdenLine`, `kdenAfter`.
const DEN: i32 = 256;
/// Size of `MPE`.
const MPE_SIZE: usize = 8;
/// `RDOP` without the font name.
const RDOP_SIZE: usize = 16;

impl Acr {
    /// The 32-bit value (`ACR::LwGet`, inverse of [`Acr::from_lw`]).
    pub fn to_lw(self) -> u32 {
        match self {
            Acr::Rgb([r, g, b]) => {
                0x0100_0000 | u32::from(r) << 16 | u32::from(g) << 8 | u32::from(b)
            }
            Acr::Index(i) => 0xFE00_0000 | u32::from(i),
            Acr::Clear => 0xFFFF_FFFF,
            Acr::Invert => 0xFF00_0000,
            Acr::Other(v) => v,
        }
    }
}

/// One property map entry (`MPE`): from character `cp` on, `sprm` has the value `lw`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Mpe {
    pub sprm: u8,
    /// Character position (24 bits).
    pub cp: u32,
    pub lw: i32,
}

impl Mpe {
    /// `spcp`: the sort key.
    pub fn spcp(&self) -> u32 {
        u32::from(self.sprm) << 24 | (self.cp & 0x00FF_FFFF)
    }
}

/// A font argument (`sprmFont` entry of the `AGPA`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FontArg {
    /// `cact`: `sprm << 24` | number of MPEs referring to it.
    pub cact: u32,
    /// `onn`: the font number on the machine that saved the text. Meaningless on disk
    /// (Kauai maps the name to a font on load, `TXRD::_FOpenArg`); written as stored, 0
    /// for new text.
    pub onn: i32,
    /// The `osk` short before the name.
    pub osk: u16,
    /// The font name.
    pub name: Stn,
}

/// An entry of the property-argument `AG`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PropArg {
    Font(FontArg),
    /// Anything that does not parse as a font argument (never written by 3DMM).
    Raw {
        cact: u32,
        data: Vec<u8>,
    },
}

impl PropArg {
    fn cact(&self) -> u32 {
        match self {
            PropArg::Font(f) => f.cact,
            PropArg::Raw { cact, .. } => *cact,
        }
    }
    /// The entry's variable part in `order` (`onn` and `osk` are stored in the group's
    /// byte order, as the `AG` was written on the machine that made it).
    fn data(&self, order: ByteOrder) -> Result<Vec<u8>> {
        match self {
            PropArg::Font(f) => {
                let mut w = ByteWriter::new(order);
                w.i32(f.onn).u16(f.osk);
                let mut v = w.into_vec();
                v.extend(stn::encode_stn_osk(&f.name.text, f.name.osk)?);
                Ok(v)
            }
            PropArg::Raw { data, .. } => Ok(data.clone()),
        }
    }
}

/// The property-argument `AG` (`AGPA`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PropArgs {
    pub osk: u16,
    /// Entries by index (`None` = free slot); MPEs refer to index + 1.
    pub entries: Vec<Option<PropArg>>,
    /// Data order of the entries.
    pub layout: Layout,
}

/// The four payloads of a rich text document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RtxtChunks {
    /// `RTXT`: `RDOP` + default font name.
    pub rtxt: Vec<u8>,
    /// `TEXT` (chid 0).
    pub text: Vec<u8>,
    /// `GLMP` (chid 0).
    pub glmp: Vec<u8>,
    /// `AGPA` (chid 0), only when there are font arguments.
    pub agpa: Option<Vec<u8>>,
}

/// A rich text document exactly as stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RichTextRecord {
    /// Byte order of `RDOP`, `GLMP` and `AGPA`.
    pub order: ByteOrder,
    /// `RDOP.oskFont`.
    pub font_osk: u16,
    /// `dxpDef`.
    pub default_width: i32,
    /// `dypFont`.
    pub default_size: i32,
    /// `lwAcrBack`.
    pub background: u32,
    /// `stnFontDef`.
    pub default_font: Stn,
    /// The `osk` of `TEXT`.
    pub text_osk: u16,
    /// The characters (paragraphs end in CR LF in 3DMM text boxes).
    pub text: String,
    /// The `osk` of the `GLMP` group.
    pub props_osk: u16,
    /// The property map, sorted by [`Mpe::spcp`].
    pub props: Vec<Mpe>,
    /// The font arguments, if an `AGPA` is stored.
    pub args: Option<PropArgs>,
}

fn text_chars(text: &[u8]) -> Result<(u16, String)> {
    let osk_raw = text
        .get(..2)
        .map(|b| u16::from_le_bytes([b[0], b[1]]))
        .ok_or_else(|| Error::invalid("TEXT: no osk"))?;
    let osk = Osk::from_u16(osk_raw).ok_or_else(|| Error::invalid("TEXT: bad osk"))?;
    let body = &text[2..];
    let s = match osk.char_size() {
        1 => stn::decode_single_byte(body, osk),
        _ => {
            if !body.len().is_multiple_of(2) {
                return Err(Error::invalid("TEXT: odd length"));
            }
            let units: Vec<u16> = body
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| {
                    if osk == Osk::UniMac {
                        u16::from_be_bytes(*c)
                    } else {
                        u16::from_le_bytes(*c)
                    }
                })
                .collect();
            String::from_utf16(&units).map_err(|_| Error::invalid("TEXT: bad UTF-16"))?
        }
    };
    Ok((osk_raw, s))
}

fn encode_text(osk_raw: u16, s: &str) -> Result<Vec<u8>> {
    let osk = Osk::from_u16(osk_raw).ok_or_else(|| Error::invalid("TEXT: bad osk"))?;
    let mut out = osk_raw.to_le_bytes().to_vec();
    match osk {
        Osk::SbWin => out.extend(stn::encode_cp1252(s).ok_or_else(|| {
            Error::invalid("text is not representable in Windows-1252 (3DMM is an ANSI build)")
        })?),
        Osk::SbMac => return Err(Error::unsupported("writing Mac Roman text")),
        Osk::UniWin => out.extend(s.encode_utf16().flat_map(u16::to_le_bytes)),
        Osk::UniMac => out.extend(s.encode_utf16().flat_map(u16::to_be_bytes)),
    }
    Ok(out)
}

fn parse_font_arg(cact: u32, var: &[u8], order: ByteOrder) -> Option<FontArg> {
    let mut r = ByteReader::new(var.get(..6)?, order);
    let onn = r.i32().ok()?;
    let osk = r.u16().ok()?;
    let (name, used) = stn::decode_stn(var.get(6..)?).ok()?;
    let f = FontArg {
        cact,
        onn,
        osk,
        name,
    };
    // Only accept it if it writes back the same (no trailing bytes, canonical STN).
    (used == var.len() - 6 && PropArg::Font(f.clone()).data(order).ok()? == var).then_some(f)
}

impl RichTextRecord {
    /// Decode the `RTXT`, `TEXT`, `GLMP` and (optional) `AGPA` payloads.
    pub fn parse(rdop: &[u8], text: &[u8], glmp: &[u8], agpa: Option<&[u8]>) -> Result<Self> {
        let (mut r, font_osk) = ByteReader::with_bo_osk(rdop, "RDOP")?;
        let order = r.order();
        let default_width = r.i32()?;
        let default_size = r.i32()?;
        let background = r.u32()?;
        let (default_font, used) = stn::decode_stn(r.rest())?;
        if used != r.remaining() {
            return Err(Error::invalid("RDOP: bytes after the font name"));
        }
        let (text_osk, text) = text_chars(text)?;

        let gl = List::parse_gl(glmp)?;
        if gl.entry_size != MPE_SIZE {
            return Err(Error::invalid(format!(
                "GLMP: entry size {} (expected 8)",
                gl.entry_size
            )));
        }
        let mut props = Vec::with_capacity(gl.len());
        for e in gl.iter().flatten() {
            let mut r = ByteReader::new(e, gl.order);
            let spcp = r.u32()?;
            props.push(Mpe {
                sprm: (spcp >> 24) as u8,
                cp: spcp & 0x00FF_FFFF,
                lw: r.i32()?,
            });
        }

        let args = match agpa {
            None => None,
            Some(a) => {
                let ag = Group::parse_ag(a)?;
                if ag.fixed_size != 4 {
                    return Err(Error::invalid("AGPA: fixed part is not a long"));
                }
                let mut entries = Vec::with_capacity(ag.len());
                for e in ag.iter() {
                    entries.push(e.map(|e| {
                        let cact = ByteReader::new(e.fixed, ag.order).u32().unwrap_or(0);
                        match parse_font_arg(cact, e.var, ag.order) {
                            Some(f) if (cact >> 24) as u8 == SPRM_FONT => PropArg::Font(f),
                            _ => PropArg::Raw {
                                cact,
                                data: e.var.to_vec(),
                            },
                        }
                    }));
                }
                Some(PropArgs {
                    osk: ag.osk,
                    entries,
                    layout: stored_layout(a).unwrap_or_default(),
                })
            }
        };
        Ok(RichTextRecord {
            order,
            font_osk,
            default_width,
            default_size,
            background,
            default_font,
            text_osk,
            text,
            props_osk: gl.osk,
            props,
            args,
        })
    }

    /// Read the `RTXT` chunk `id` and its children from a file.
    pub fn load(file: &ChunkyFile, id: ChunkId) -> Result<Self> {
        let c = file
            .get_id(id)
            .ok_or_else(|| Error::not_found(format!("{id}")))?;
        let kid = |tag| -> Result<Option<Vec<u8>>> {
            match file.child_by_chid(id, ChildId(0), tag) {
                Some(k) => Ok(Some(file.data(k)?.into_owned())),
                None => Ok(None),
            }
        };
        let rdop = file.data(c)?;
        let text = kid(TEXT)?.ok_or_else(|| Error::invalid("RTXT without TEXT"))?;
        let glmp = kid(GLMP)?.ok_or_else(|| Error::invalid("RTXT without GLMP"))?;
        let agpa = kid(AGPA)?;
        Self::parse(&rdop, &text, &glmp, agpa.as_deref())
    }

    /// The payloads, laid out as `TXRD::FSaveToChunk` writes them.
    pub fn encode(&self) -> Result<RtxtChunks> {
        let fmt = Format {
            order: self.order,
            osk: self.font_osk,
        };
        let mut w = fmt.header(RDOP_SIZE + 4 + self.default_font.text.len());
        w.i32(self.default_width)
            .i32(self.default_size)
            .u32(self.background);
        w.bytes(&stn::encode_stn_osk(
            &self.default_font.text,
            self.default_font.osk,
        )?);
        let rtxt = w.into_vec();

        let text = encode_text(self.text_osk, &self.text)?;

        let rows: Vec<[u8; MPE_SIZE]> = self
            .props
            .iter()
            .map(|m| {
                let mut w = ByteWriter::with_capacity(self.order, MPE_SIZE);
                w.u32(m.spcp()).i32(m.lw);
                let v = w.into_vec();
                let mut a = [0u8; MPE_SIZE];
                a.copy_from_slice(&v);
                a
            })
            .collect();
        let refs: Vec<&[u8]> = rows.iter().map(|r| r.as_slice()).collect();
        let glmp = mm_chunky::group::write_gl(self.order, self.props_osk, MPE_SIZE, &refs)?;

        let agpa = match &self.args {
            Some(a) if !a.entries.is_empty() => Some(write_ag(self.order, a)?),
            _ => None,
        };
        Ok(RtxtChunks {
            rtxt,
            text,
            glmp,
            agpa,
        })
    }

    /// The display view (exactly what [`RichText::parse`] makes of the stored form).
    pub fn to_rich_text(&self) -> Result<RichText> {
        let c = self.encode()?;
        RichText::parse(&c.rtxt, &c.text, &c.glmp, c.agpa.as_deref())
    }

    /// The stored form Kauai writes for `rt` typed into a new document: header fields
    /// from `rt`, `koskCur` (`fmt.osk`) everywhere, one MPE per property change (none
    /// for default values at the start; character properties return to the defaults at
    /// the end of the text), and one font argument per non-default font in
    /// order of first use, counting the MPEs that use it. Paragraph properties are
    /// stored at each paragraph's first character. `rt.unknown_sprms` carry no values
    /// and are dropped.
    ///
    /// `RichText::parse` of the result gives `rt` back for any `rt` that
    /// `RichText::parse` produced.
    pub fn from_rich_text(rt: &RichText, fmt: Format) -> Result<Self> {
        let osk = Osk::from_u16(fmt.osk)
            .ok_or_else(|| Error::invalid(format!("unknown osk {:#06x}", fmt.osk)))?;
        let mut props = Vec::new();
        let mut fonts: Vec<FontArg> = Vec::new();
        let push = |props: &mut Vec<Mpe>, prev: &mut i32, sprm, cp: usize, lw: i32| {
            if lw != *prev {
                props.push(Mpe {
                    sprm,
                    cp: cp as u32,
                    lw,
                });
                *prev = lw;
            }
        };
        let mut runs: Vec<_> = rt.runs.iter().collect();
        runs.sort_by_key(|r| r.start);
        let mut prev = [0i32; 4];
        for run in &runs {
            let p = &run.props;
            let style = (p.style & 0xFF) as i32
                | i32::from(p.offset as i8 as u8) << 8
                | i32::from(p.size.wrapping_sub(rt.default_size) as i16 as u16) << 16;
            push(&mut props, &mut prev[0], SPRM_STYLE, run.start, style);
            let font = if p.font == rt.default_font {
                0
            } else {
                let i = match fonts.iter().position(|f| f.name.text == p.font) {
                    Some(i) => i,
                    None => {
                        fonts.push(FontArg {
                            cact: u32::from(SPRM_FONT) << 24,
                            onn: 0,
                            osk: fmt.osk,
                            name: Stn {
                                osk,
                                text: p.font.clone(),
                            },
                        });
                        fonts.len() - 1
                    }
                };
                i as i32 + 1
            };
            let before = props.len();
            push(&mut props, &mut prev[1], SPRM_FONT, run.start, font);
            if props.len() > before && font > 0 {
                fonts[font as usize - 1].cact += 1;
            }
            let fore = p.fore.to_lw().wrapping_sub(Acr::BLACK.to_lw()) as i32;
            push(&mut props, &mut prev[2], SPRM_FORE, run.start, fore);
            let back = p.back.to_lw().wrapping_sub(Acr::Clear.to_lw()) as i32;
            push(&mut props, &mut prev[3], SPRM_BACK, run.start, back);
        }
        // A Kauai document ends in a paragraph mark that is not saved (`CpMac` is one
        // past the text) and keeps the default character properties, so formatting that
        // reaches the end is closed by an MPE at the text length.
        let end = rt.text.chars().count();
        for (i, sprm) in [SPRM_STYLE, SPRM_FONT, SPRM_FORE, SPRM_BACK]
            .into_iter()
            .enumerate()
        {
            push(&mut props, &mut prev[i], sprm, end, 0);
        }
        let mut paras: Vec<_> = rt.paragraphs.iter().collect();
        paras.sort_by_key(|p| p.start);
        let mut prev = [0i32; 3];
        for para in &paras {
            let p = &para.props;
            let jc = match p.justify {
                Justify::Left => 0,
                Justify::Right => 1,
                Justify::Center => 2,
            };
            let horz = jc << 24
                | i32::from(p.indent) << 16
                | i32::from(p.tab.wrapping_sub(TAB_DEFAULT) as i16 as u16);
            push(&mut props, &mut prev[0], SPRM_HORZ, para.start, horz);
            let vert = i32::from(p.line_num.wrapping_sub(DEN) as i16) << 16
                | i32::from(p.line_extra as i16 as u16);
            push(&mut props, &mut prev[1], SPRM_VERT, para.start, vert);
            let after = i32::from(p.after_num.wrapping_sub(DEN) as i16) << 16
                | i32::from(p.after_extra as i16 as u16);
            push(&mut props, &mut prev[2], SPRM_AFTER, para.start, after);
        }
        props.sort_by_key(Mpe::spcp);
        Ok(RichTextRecord {
            order: fmt.order,
            font_osk: fmt.osk,
            default_width: rt.default_width,
            default_size: rt.default_size,
            background: rt.background.to_lw(),
            default_font: Stn {
                osk,
                text: rt.default_font.clone(),
            },
            text_osk: fmt.osk,
            text: rt.text.clone(),
            props_osk: fmt.osk,
            props,
            args: (!fonts.is_empty()).then(|| PropArgs {
                osk: fmt.osk,
                entries: fonts.into_iter().map(|f| Some(PropArg::Font(f))).collect(),
                layout: Layout::Index,
            }),
        })
    }
}

/// Serialize an `AG` (`GGB::FWrite` with `clocFree` ≥ 0): free slots have `bv = -1`,
/// `cb = 0`; data in `layout` order, each entry rounded up to 4 bytes with zeros.
fn write_ag(order: ByteOrder, a: &PropArgs) -> Result<Vec<u8>> {
    let n = a.entries.len();
    let datas: Vec<Option<(u32, Vec<u8>)>> = a
        .entries
        .iter()
        .map(|e| {
            e.as_ref()
                .map(|p| Ok((p.cact(), p.data(order)?)))
                .transpose()
        })
        .collect::<Result<_>>()?;
    let order_v: Vec<usize> = match &a.layout {
        Layout::Index => (0..n).filter(|&i| datas[i].is_some()).collect(),
        Layout::Order(v) => v.clone(),
    };
    let mut seen = vec![false; n];
    let ok = order_v.len() == datas.iter().flatten().count()
        && order_v
            .iter()
            .all(|&i| i < n && datas[i].is_some() && !std::mem::replace(&mut seen[i], true));
    if !ok {
        return Err(Error::invalid(
            "AGPA: layout is not a permutation of the entries",
        ));
    }
    let too_large = || Error::too_large("AGPA size");
    let mut locs = vec![(-1i32, 0i32); n];
    let mut body = ByteWriter::new(order);
    for &i in &order_v {
        let Some((cact, data)) = &datas[i] else {
            continue;
        };
        let cb = 4 + data.len();
        let bv = body.len();
        locs[i] = (
            i32::try_from(bv).map_err(|_| too_large())?,
            i32::try_from(cb).map_err(|_| too_large())?,
        );
        body.u32(*cact).bytes(data);
        body.bytes(&[0u8; 3][..(4 - cb % 4) % 4]);
    }
    let free = datas.iter().filter(|d| d.is_none()).count();
    let mut w = ByteWriter::new(order);
    w.bytes(&order.bo_bytes()).u16(a.osk);
    w.i32(i32::try_from(n).map_err(|_| too_large())?)
        .i32(i32::try_from(body.len()).map_err(|_| too_large())?)
        .i32(free as i32)
        .i32(4);
    w.bytes(body.as_slice());
    for (bv, cb) in locs {
        w.i32(bv).i32(cb);
    }
    Ok(w.into_vec())
}
