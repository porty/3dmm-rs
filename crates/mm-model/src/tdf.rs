//! `TDF `: 3-D fonts (`SRC/ENGINE/TDF.CPP`).
//!
//! ```text
//! TDF  - TDFF {bo i16, osk i16, cch i32, dyrMax i32}, then rgdxr[cch], rgdyr[cch] (16.16)
//!  +--BMDL (chid = character code) one model per character
//! ```
//!
//! `TDF::_FInit` requires the chunk to be exactly `12 + 8 * cch` bytes.

use std::collections::BTreeMap;

use mm_chunky::{ChunkId, ChunkyFile};
use mm_core::{ChunkNumber, Error, Result};

use crate::bmdl::Model;
use crate::util::{self, BMDL, TDF, fx, header};

/// Size of `TDFF`.
pub const TDFF_SIZE: usize = 12;

/// The header and metrics of a 3-D font.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FontMetrics {
    /// Maximum character height (16.16).
    pub max_height: i32,
    /// Width of every character (16.16), indexed by character code.
    pub widths: Vec<i32>,
    /// Height of every character (16.16), indexed by character code.
    pub heights: Vec<i32>,
}

impl FontMetrics {
    /// Decode a `TDF ` chunk's data.
    pub fn parse(data: &[u8]) -> Result<Self> {
        util::need(data, TDFF_SIZE, "TDF")?;
        let (mut r, _) = header(data, "TDF")?;
        let cch = r.len_i32("TDF character count")?;
        let max_height = r.i32()?;
        let expect = cch
            .checked_mul(8)
            .and_then(|n| n.checked_add(TDFF_SIZE))
            .ok_or_else(|| Error::too_large("TDF character count"))?;
        if data.len() != expect {
            return Err(Error::invalid(format!(
                "TDF: {} bytes for {cch} characters (expected {expect})",
                data.len()
            )));
        }
        let mut widths = Vec::with_capacity(cch);
        for _ in 0..cch {
            widths.push(r.i32()?);
        }
        let mut heights = Vec::with_capacity(cch);
        for _ in 0..cch {
            heights.push(r.i32()?);
        }
        Ok(FontMetrics {
            max_height,
            widths,
            heights,
        })
    }

    /// Number of character slots.
    pub fn len(&self) -> usize {
        self.widths.len()
    }

    /// Whether the font has no characters.
    pub fn is_empty(&self) -> bool {
        self.widths.is_empty()
    }

    /// `(width, height)` of character `ch` as floats.
    pub fn size_of(&self, ch: usize) -> Option<(f32, f32)> {
        Some((fx(*self.widths.get(ch)?), fx(*self.heights.get(ch)?)))
    }
}

/// A 3-D font with its character models.
#[derive(Debug, Clone)]
pub struct Font {
    /// The `TDF ` chunk number.
    pub cno: ChunkNumber,
    /// The font's name (chunk name).
    pub name: String,
    /// Metrics.
    pub metrics: FontMetrics,
    /// Character models by character code (chid).
    pub glyphs: BTreeMap<u32, Model>,
}

impl Font {
    /// Load `TDF ` chunk `cno` and its character models.
    pub fn load(file: &ChunkyFile, cno: impl Into<ChunkNumber>) -> Result<Self> {
        let id = ChunkId::new(TDF, cno);
        let c = util::chunk(file, id)?;
        let metrics = FontMetrics::parse(&file.data(c)?)?;
        let mut glyphs = BTreeMap::new();
        for k in c.kids.iter().filter(|k| k.id.tag == BMDL) {
            if glyphs.contains_key(&k.chid.0) {
                continue;
            }
            let kc = util::chunk(file, k.id)?;
            let m = Model::parse(&file.data(kc)?)
                .map_err(|e| Error::invalid(format!("{}: {e}", k.id)))?;
            glyphs.insert(k.chid.0, m);
        }
        Ok(Font {
            cno: id.number,
            name: c.name.clone().unwrap_or_default(),
            metrics,
            glyphs,
        })
    }
}
