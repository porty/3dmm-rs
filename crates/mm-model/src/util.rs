//! Small shared helpers: the `bo`/`osk` prefix every Kauai structure starts
//! with, fixed-point conversion and the chunk tags used by this crate.

use mm_chunky::{Chunk, ChunkId, ChunkyFile};
use mm_core::{ByteOrder, ByteReader, ChildId, ChunkTag, Error, Result};

/// `'TMPL'` — actor / prop template.
pub const TMPL: ChunkTag = ChunkTag::new(b"TMPL");
/// `'ACTN'` — action.
pub const ACTN: ChunkTag = ChunkTag::new(b"ACTN");
/// `'BMDL'` — BRender model (`kctgBmdl`).
pub const BMDL: ChunkTag = ChunkTag::new(b"BMDL");
/// `'MTRL'` — material.
pub const MTRL: ChunkTag = ChunkTag::new(b"MTRL");
/// `'CMTL'` — custom material (costume piece).
pub const CMTL: ChunkTag = ChunkTag::new(b"CMTL");
/// `'TMAP'` — texture map.
pub const TMAP: ChunkTag = ChunkTag::new(b"TMAP");
/// `'TXXF'` — texture transform.
pub const TXXF: ChunkTag = ChunkTag::new(b"TXXF");
/// `'GLPI'` — body part parent indices.
pub const GLPI: ChunkTag = ChunkTag::new(b"GLPI");
/// `'GLBS'` — body part set of every body part.
pub const GLBS: ChunkTag = ChunkTag::new(b"GLBS");
/// `'GGCM'` — costume (cmid) lists per body part set.
pub const GGCM: ChunkTag = ChunkTag::new(b"GGCM");
/// `'GGCL'` — cels of an action.
pub const GGCL: ChunkTag = ChunkTag::new(b"GGCL");
/// `'GLXF'` — transformation matrices of an action.
pub const GLXF: ChunkTag = ChunkTag::new(b"GLXF");
/// `'GLMS'` — motion-match sounds of an action.
pub const GLMS: ChunkTag = ChunkTag::new(b"GLMS");
/// `'TDT '` — 3-D text object (marks a TMPL as a TDT).
pub const TDT: ChunkTag = ChunkTag::new(b"TDT ");
/// `'TDF '` — 3-D font.
pub const TDF: ChunkTag = ChunkTag::new(b"TDF ");
/// `'GLDC'` — obsolete, ignored by the original.
pub const GLDC: ChunkTag = ChunkTag::new(b"GLDC");

/// One BRender scalar unit (`BR_SCALAR(1.0)` in the fixed-point build).
pub const FIXED_ONE: f32 = 65536.0;

/// Convert a 16.16 fixed-point `br_scalar` to `f32`.
pub fn fx(v: i32) -> f32 {
    v as f32 / FIXED_ONE
}

/// Convert a 1.15 fixed-point `br_fraction` (`br_fixed_lsf`) to `f32`.
pub fn fraction(v: i16) -> f32 {
    v as f32 / 32768.0
}

/// Convert a 0.16 fixed-point `br_ufraction` (`br_fixed_luf`) to `f32`.
pub fn ufraction(v: u16) -> f32 {
    v as f32 / 65536.0
}

/// Read the `bo, osk` prefix of a Kauai structure and return a reader
/// positioned after it, using the structure's byte order.
pub(crate) fn header<'a>(data: &'a [u8], what: &'static str) -> Result<(ByteReader<'a>, u16)> {
    let b: [u8; 2] = data
        .get(0..2)
        .and_then(|s| s.try_into().ok())
        .ok_or_else(|| Error::invalid(format!("{what}: too short")))?;
    let order = ByteOrder::from_bo_bytes(b)
        .ok_or_else(|| Error::invalid(format!("{what}: bad byte order {b:02x?}")))?;
    let mut r = ByteReader::new(data, order);
    r.skip(2)?;
    let osk = r.u16()?;
    Ok((r, osk))
}

/// Require at least `n` bytes.
pub(crate) fn need(data: &[u8], n: usize, what: &'static str) -> Result<()> {
    if data.len() < n {
        Err(Error::invalid(format!(
            "{what}: {} bytes, need at least {n}",
            data.len()
        )))
    } else {
        Ok(())
    }
}

/// `FGetKidChidCtg`: the first child of `id` with child id `chid` and tag `tag`.
pub(crate) fn kid(file: &ChunkyFile, id: ChunkId, chid: u32, tag: ChunkTag) -> Option<&Chunk> {
    file.child_by_chid(id, ChildId(chid), tag)
}

/// Like [`kid`] but an error when missing.
pub(crate) fn required_kid(
    file: &ChunkyFile,
    id: ChunkId,
    chid: u32,
    tag: ChunkTag,
) -> Result<&Chunk> {
    kid(file, id, chid, tag)
        .ok_or_else(|| Error::not_found(format!("{id}: no {tag} child with chid {chid}")))
}

/// Look up a chunk, erroring when missing.
pub(crate) fn chunk(file: &ChunkyFile, id: ChunkId) -> Result<&Chunk> {
    file.get_id(id)
        .ok_or_else(|| Error::not_found(format!("chunk {id}")))
}

/// Parse a GL whose entries are `short`s (GLPI, GLBS).
pub(crate) fn gl_i16(data: &[u8], what: &'static str) -> Result<Vec<i16>> {
    let gl = mm_chunky::group::List::parse_gl(data)?;
    if gl.entry_size != 2 {
        return Err(Error::invalid(format!(
            "{what}: entry size {} (expected 2)",
            gl.entry_size
        )));
    }
    let mut out = Vec::with_capacity(gl.len());
    for e in gl.iter().flatten() {
        out.push(ByteReader::new(e, gl.order).i16()?);
    }
    Ok(out)
}
