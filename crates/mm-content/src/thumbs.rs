//! Browser thumbnail files (`*.3th`).
//!
//! Each browsable item is a small chunk whose tag ends in `TH` (`TMTH`
//! actors, `PRTH` props, `MTTH` materials, `BKTH` backgrounds, `CATH`
//! cameras, `SFTH`/`SMTH`/`SVTH` sounds, `TBTH`/`TCTH`/`TZTH`/`TYTH`/
//! `TFTH`/`TSTH` text options). Its data is a `TFC` (`INC/BROWSER.H`):
//! `bo, osk` then a union of `{ctg, cno}` (the content shown), `{ctg, chid}`
//! (a child of the parent item's content, e.g. a camera of a background) or
//! `{grfontMask, grfont}`. A `GOKD` child with chid 0 is the browser frame;
//! its `MBMP` child is the thumbnail picture.

use mm_chunky::{ChunkId, ChunkyFile};
use mm_core::{ByteReader, ChildId, ChunkNumber, ChunkTag, Error, Result};

use crate::{Tag, tags};

/// Size of `TFC`.
pub const TFC_SIZE: usize = 12;

/// `'....'`: the TFC carries a plain value, not a chunk tag.
const DOTS: ChunkTag = ChunkTag::new(b"....");
/// `TYTH` (text style) thumbnails carry font flags.
const TYTH: ChunkTag = ChunkTag::new(b"TYTH");

/// The decoded union inside a `TFC`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Tfc {
    /// The content chunk `(ctg, cno)` the item shows.
    Content {
        /// Content tag.
        ctg: ChunkTag,
        /// Content number.
        cno: ChunkNumber,
    },
    /// A child of the parent item's content (`BRWN` "descend" browsers).
    Child {
        /// The child's tag.
        ctg: ChunkTag,
        /// Its chid under the parent content chunk.
        chid: u32,
    },
    /// Font style bits (`grfontMask`, `grfont`).
    Font {
        /// Which bits are affected.
        mask: u32,
        /// The bits.
        font: u32,
    },
    /// `ctg == '....'`: an option value (text box size, colour, ...).
    Value(u32),
}

/// Decode a `TFC`. `font` selects the font-flag interpretation, `child` the
/// `{ctg, chid}` one.
pub fn parse_tfc(data: &[u8], font: bool, child: bool) -> Result<Tfc> {
    if data.len() != TFC_SIZE {
        return Err(Error::invalid(format!("TFC: {} bytes", data.len())));
    }
    let order = mm_core::ByteOrder::from_bo_bytes([data[0], data[1]])
        .ok_or_else(|| Error::invalid("TFC: bad byte order"))?;
    let mut r = ByteReader::new(data, order);
    r.skip(4)?;
    let a = r.u32()?;
    let b = r.u32()?;
    Ok(if font {
        Tfc::Font { mask: a, font: b }
    } else if ChunkTag(a) == DOTS {
        Tfc::Value(b)
    } else if child {
        Tfc::Child {
            ctg: ChunkTag(a),
            chid: b,
        }
    } else {
        Tfc::Content {
            ctg: ChunkTag(a),
            cno: ChunkNumber(b),
        }
    })
}

/// One browser item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Thumbnail {
    /// Product sid of the `.3th` file.
    pub sid: i32,
    /// The `.3th` file.
    pub file_name: String,
    /// The thumbnail chunk (e.g. `TMTH 0x2010`).
    pub id: ChunkId,
    /// Its chunk name (sound thumbnails are named).
    pub name: String,
    /// The decoded `TFC`.
    pub tfc: Tfc,
    /// For [`Tfc::Child`]: the content of the parent item (e.g. the `BKGD`
    /// of a camera's `BKTH`).
    pub parent_content: Option<Tag>,
    /// The `GOKD` child (chid 0), if any.
    pub gokd: Option<ChunkNumber>,
    /// The thumbnail picture: the `GOKD`'s first `MBMP` child.
    pub image: Option<ChunkId>,
}

impl Thumbnail {
    /// The content tag for [`Tfc::Content`] items.
    pub fn content_tag(&self) -> Option<Tag> {
        match self.tfc {
            Tfc::Content { ctg, cno } => Some(Tag {
                sid: self.sid,
                ctg,
                cno,
            }),
            _ => None,
        }
    }
}

fn is_thumb_tag(t: ChunkTag) -> bool {
    let b = t.to_bytes();
    &b[2..] == b"TH" && b[..2].iter().all(u8::is_ascii_uppercase)
}

pub(crate) fn index_file(
    out: &mut Vec<Thumbnail>,
    errors: &mut Vec<String>,
    sid: i32,
    fname: &str,
    f: &ChunkyFile,
) {
    for c in f.chunks() {
        if !is_thumb_tag(c.id.tag) {
            continue;
        }
        let parent = f.parents(c.id).find(|(p, _)| is_thumb_tag(p.id.tag));
        let tfc = f
            .data(c)
            .and_then(|d| parse_tfc(&d, c.id.tag == TYTH, parent.is_some()));
        let tfc = match tfc {
            Ok(t) => t,
            Err(e) => {
                errors.push(format!("{fname} {}: {e}", c.id));
                continue;
            }
        };
        let parent_content = parent.and_then(|(p, _)| {
            let d = f.data(p).ok()?;
            match parse_tfc(&d, false, false).ok()? {
                Tfc::Content { ctg, cno } => Some(Tag { sid, ctg, cno }),
                _ => None,
            }
        });
        let gokd = f.child_by_chid(c.id, ChildId(0), tags::GOKD);
        let image = gokd.and_then(|g| g.kids.iter().find(|k| k.id.tag == tags::MBMP).map(|k| k.id));
        out.push(Thumbnail {
            sid,
            file_name: fname.to_string(),
            id: c.id,
            name: c.name.clone().unwrap_or_default(),
            tfc,
            parent_content,
            gokd: gokd.map(|g| g.id.number),
            image,
        });
    }
}
