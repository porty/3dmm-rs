//! Low-level decoders for the chunks under a `TMPL` (`SRC/ENGINE/TMPL.CPP`,
//! `INC/TMPL.H`).
//!
//! ```text
//! TMPL - TMPLF (16 bytes)
//!  +--GLPI (chid 0) GL of i16: parent body part of each part (-1 = root)
//!  +--GLBS (chid 0) GL of i16: body part set of each part
//!  +--GGCM (chid 0) GG, per body part set: fixed i32 count, var i32[count] cmids
//!  +--CMTL* (chid = cmid)
//!  +--BMDL* (chid = chidModl referenced by CPS)
//!  +--ACTN* (chid = anid, 0..cactn contiguous) - ACTNF (8 bytes)
//!      +--GGCL (chid 0) GG: fixed CEL {chidSnd i32, dwr i32}, var CPS[] {chidModl i16, imat34 i16}
//!      +--GLXF (chid 0) GL of br_matrix34 (48 bytes)
//!      +--GLMS (chid 0, optional) GL of TAG (16 bytes)
//! ```

use mm_chunky::group::{Group, List};
use mm_core::{ByteOrder, ByteReader, Error, Result};

use mm_math::FixedMat34;

use crate::util::{self, header};

/// Size of `TMPLF`.
pub const TMPLF_SIZE: usize = 16;
/// Size of `ACTNF`.
pub const ACTNF_SIZE: usize = 8;
/// Size of `CEL` (fixed part of a GGCL entry).
pub const CEL_SIZE: usize = 8;
/// Size of `CPS`.
pub const CPS_SIZE: usize = 4;
/// Size of `BMAT34`.
pub const MAT34_SIZE: usize = 48;
/// Size of a `TAG` on file (`sid`, `pcrf`, `ctg`, `cno`).
pub const TAG_SIZE: usize = 16;

/// `ftmplOnlyCustomCostumes`: generic materials may not be applied.
pub const FTMPL_ONLY_CUSTOM_COSTUMES: u32 = 1;
/// `ftmplTdt`: the template is 3-D text.
pub const FTMPL_TDT: u32 = 2;
/// `ftmplProp`: the template is a prop.
pub const FTMPL_PROP: u32 = 4;

/// `factnRotateX`.
pub const FACTN_ROTATE_X: u32 = 1;
/// `factnRotateY`.
pub const FACTN_ROTATE_Y: u32 = 2;
/// `factnRotateZ`.
pub const FACTN_ROTATE_Z: u32 = 4;
/// `factnStatic`: a stationary action.
pub const FACTN_STATIC: u32 = 8;

/// `chidNil` as stored in a 16-bit `CPS::chidModl`.
pub const CHID_MODEL_NIL: i16 = -1;

/// A decoded `TMPLF`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TemplateHeader {
    /// Byte order of the chunk.
    pub order: ByteOrder,
    /// Rest orientation `(xa, ya, za)` as BRender angles (`BRA`, a full turn
    /// is 0x10000).
    pub rest: [u16; 3],
    /// `swPad` (garbage in the shipped data).
    pub pad: i16,
    /// `grftmpl` flags (`FTMPL_*`).
    pub flags: u32,
}

impl TemplateHeader {
    /// Decode a `TMPL` chunk's data.
    pub fn parse(data: &[u8]) -> Result<Self> {
        util::need(data, TMPLF_SIZE, "TMPL")?;
        let (mut r, _) = header(data, "TMPL")?;
        Ok(TemplateHeader {
            order: r.order(),
            rest: [r.u16()?, r.u16()?, r.u16()?],
            pad: r.i16()?,
            flags: r.u32()?,
        })
    }

    /// `FIsProp`.
    pub fn is_prop(&self) -> bool {
        self.flags & FTMPL_PROP != 0
    }
    /// `FIsTdt`.
    pub fn is_tdt(&self) -> bool {
        self.flags & FTMPL_TDT != 0
    }
    /// `ftmplOnlyCustomCostumes`.
    pub fn only_custom_costumes(&self) -> bool {
        self.flags & FTMPL_ONLY_CUSTOM_COSTUMES != 0
    }
    /// The rest orientation as a matrix, built like `ACTR::_MatrixRotUpdate`:
    /// `BrMatrix34PostRotateX(xa)`, then `PostRotateY(ya)`, then
    /// `PostRotateZ(za)` on the identity (row vectors: rotate about X first).
    pub fn rest_matrix(&self) -> mm_math::Mat34 {
        use mm_math::{Angle, Mat34};
        let [x, y, z] = self.rest.map(|a| Angle(a).to_radians());
        Mat34::rotate_x(x)
            .then(&Mat34::rotate_y(y))
            .then(&Mat34::rotate_z(z))
    }

    /// Rest orientation in radians.
    pub fn rest_radians(&self) -> [f32; 3] {
        self.rest
            .map(|a| a as f32 * (std::f32::consts::TAU / 65536.0))
    }
}

/// A decoded `ACTNF`; returns `grfactn`.
pub fn parse_action_header(data: &[u8]) -> Result<u32> {
    util::need(data, ACTNF_SIZE, "ACTN")?;
    let (mut r, _) = header(data, "ACTN")?;
    r.u32()
}

/// `CPS`: which model and matrix a body part uses in one cel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CelPart {
    /// Chid of the `BMDL` under the `TMPL`, or [`CHID_MODEL_NIL`] to keep
    /// the current (accessory) model.
    pub model: i16,
    /// Index into the action's matrices.
    pub matrix: i16,
}

/// `CEL` plus its `CPS` list.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Cel {
    /// `chidSnd` (a `CHID`, unsigned): index into the action's
    /// motion-match sounds (`GLMS`). `ACTN::GetSnd` only skips the sound
    /// when the action has no `GLMS` (its `chidSnd >= 0` test is always
    /// true for the unsigned type).
    pub sound: u32,
    /// `dwr`: distance from the previous cel (16.16).
    pub distance: i32,
    /// One entry per body part (at least).
    pub parts: Vec<CelPart>,
}

/// Reject a group whose entries decode to more bytes than the chunk holds.
///
/// `Group::parse_gg` already refuses entries that share bytes, which bounds the decoded
/// size by the chunk size; this keeps the guarantee local to the decoders below so that
/// many locations naming one body can never multiply the allocation (a 40 KB chunk
/// decoding to tens of megabytes).
fn budget(total: &mut usize, add: usize, limit: usize, what: &str) -> Result<()> {
    *total = total.saturating_add(add);
    if *total > limit {
        return Err(Error::too_large(format!(
            "{what}: entries decode to more than the chunk's {limit} bytes"
        )));
    }
    Ok(())
}

/// Parse a `GGCL`.
///
/// The decoded size is bounded by the chunk size: entries may not overlap and the
/// cumulative fixed + variable bytes may not exceed `data.len()`.
pub fn parse_cels(data: &[u8]) -> Result<Vec<Cel>> {
    let gg = Group::parse_gg(data)?;
    let mut total = 0usize;
    if gg.fixed_size != CEL_SIZE {
        return Err(Error::invalid(format!(
            "GGCL: fixed size {} (expected {CEL_SIZE})",
            gg.fixed_size
        )));
    }
    let mut out = Vec::with_capacity(gg.len());
    for (i, e) in gg.iter().enumerate() {
        let e = e.ok_or_else(|| Error::invalid(format!("GGCL: entry {i} is free")))?;
        budget(&mut total, e.fixed.len() + e.var.len(), data.len(), "GGCL")?;
        let mut r = ByteReader::new(e.fixed, gg.order);
        let sound = r.u32()?;
        let distance = r.i32()?;
        if e.var.len() % CPS_SIZE != 0 {
            return Err(Error::invalid(format!(
                "GGCL: cel {i} has {} CPS bytes",
                e.var.len()
            )));
        }
        let mut r = ByteReader::new(e.var, gg.order);
        let mut parts = Vec::with_capacity(e.var.len() / CPS_SIZE);
        while r.remaining() > 0 {
            parts.push(CelPart {
                model: r.i16()?,
                matrix: r.i16()?,
            });
        }
        out.push(Cel {
            sound,
            distance,
            parts,
        });
    }
    Ok(out)
}

/// Parse a `GLXF`: the action's `br_matrix34`s in 16.16 fixed point.
pub fn parse_matrices(data: &[u8]) -> Result<Vec<FixedMat34>> {
    let gl = List::parse_gl(data)?;
    if gl.entry_size != MAT34_SIZE {
        return Err(Error::invalid(format!(
            "GLXF: entry size {} (expected {MAT34_SIZE})",
            gl.entry_size
        )));
    }
    let mut out = Vec::with_capacity(gl.len());
    for e in gl.iter().flatten() {
        out.push(FixedMat34::read(&mut ByteReader::new(e, gl.order))?);
    }
    Ok(out)
}

/// A `TAG` as stored on file (the `pcrf` pointer is dropped); the shared
/// [`mm_core::Tag`].
pub use mm_core::Tag;

/// Parse a `GLMS` (GL of TAGs).
pub fn parse_sound_tags(data: &[u8]) -> Result<Vec<Tag>> {
    let gl = List::parse_gl(data)?;
    if gl.entry_size != TAG_SIZE {
        return Err(Error::invalid(format!(
            "GLMS: entry size {} (expected {TAG_SIZE})",
            gl.entry_size
        )));
    }
    let mut out = Vec::with_capacity(gl.len());
    for e in gl.iter().flatten() {
        out.push(Tag::read(&mut ByteReader::new(e, gl.order))?);
    }
    Ok(out)
}

/// Parse a `GLPI` (body part parents) or `GLBS` (body part sets).
pub fn parse_i16_list(data: &[u8], what: &'static str) -> Result<Vec<i16>> {
    util::gl_i16(data, what)
}

/// Parse a `GGCM`: for each body part set, the cmids (chids of `CMTL`
/// children) available; the first is the default. Like [`parse_cels`], the decoded size
/// is bounded by the chunk size.
pub fn parse_costume_lists(data: &[u8]) -> Result<Vec<Vec<u32>>> {
    let gg = Group::parse_gg(data)?;
    let mut total = 0usize;
    if gg.fixed_size != 4 {
        return Err(Error::invalid(format!(
            "GGCM: fixed size {} (expected 4)",
            gg.fixed_size
        )));
    }
    let mut out = Vec::with_capacity(gg.len());
    for (i, e) in gg.iter().enumerate() {
        let e = e.ok_or_else(|| Error::invalid(format!("GGCM: entry {i} is free")))?;
        budget(&mut total, e.fixed.len() + e.var.len(), data.len(), "GGCM")?;
        let count = ByteReader::new(e.fixed, gg.order).len_i32("GGCM count")?;
        if count.checked_mul(4).is_none_or(|n| n > e.var.len()) {
            return Err(Error::invalid(format!(
                "GGCM: set {i} claims {count} cmids in {} bytes",
                e.var.len()
            )));
        }
        let mut r = ByteReader::new(e.var, gg.order);
        let mut v = Vec::with_capacity(count);
        for _ in 0..count {
            v.push(r.u32()?);
        }
        out.push(v);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A little-endian GG whose `locs` all point into `body`.
    fn raw_gg(fixed: i32, body: &[u8], locs: &[(i32, i32)]) -> Vec<u8> {
        let mut b = vec![1, 0, 3, 3];
        for v in [locs.len() as i32, body.len() as i32, -1, fixed] {
            b.extend(v.to_le_bytes());
        }
        b.extend(body);
        for (bv, cb) in locs {
            b.extend(bv.to_le_bytes());
            b.extend(cb.to_le_bytes());
        }
        b
    }

    #[test]
    fn shared_cel_bodies_are_refused() {
        // One 40 KB cel (8 fixed bytes + 10,000 CPS) named by 800 locations would decode to
        // 32 MB of CPS.
        let body = vec![0u8; 8 + 4 * 10_000];
        let one = raw_gg(8, &body, &[(0, body.len() as i32)]);
        assert_eq!(parse_cels(&one).unwrap()[0].parts.len(), 10_000);
        let many = raw_gg(8, &body, &vec![(0, body.len() as i32); 800]);
        assert!(parse_cels(&many).is_err());
        // Distinct, adjacent entries are fine.
        let two = raw_gg(8, &[0u8; 24], &[(0, 12), (12, 12)]);
        assert_eq!(parse_cels(&two).unwrap().len(), 2);
    }

    #[test]
    fn shared_costume_lists_are_refused() {
        let mut body = 10_000i32.to_le_bytes().to_vec();
        body.resize(4 + 4 * 10_000, 0);
        let one = raw_gg(4, &body, &[(0, body.len() as i32)]);
        assert_eq!(parse_costume_lists(&one).unwrap()[0].len(), 10_000);
        let many = raw_gg(4, &body, &vec![(0, body.len() as i32); 800]);
        assert!(parse_costume_lists(&many).is_err());
    }

    #[test]
    fn budget_counts_cumulatively() {
        let mut t = 0;
        assert!(budget(&mut t, 10, 16, "x").is_ok());
        assert!(budget(&mut t, 6, 16, "x").is_ok());
        assert!(budget(&mut t, 1, 16, "x").is_err());
        let mut t = 0;
        assert!(budget(&mut t, usize::MAX, 16, "x").is_err());
    }
}
