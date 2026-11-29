//! Kauai groups: `GL`, `AL`, `GG`, `AG`, `GST` and `AST` as stored on disk.
//!
//! Sources: `kauai/SRC/GROUPS.H`, `GROUPS.CPP` (GL, AL, GGB/GG/AG) and
//! `GROUPS2.CPP` (GSTB/GST/AST). Every group starts with `bo` and `osk`
//! shorts; `bo` says which byte order the header (and, for GG/AG, the
//! location table, for GST/AST the string offsets) is stored in. The
//! client-defined entry data is *not* swapped by Kauai: clients swap it
//! themselves, so views expose [`ByteOrder`] for parsing entries.
//!
//! | kind | header (after bo, osk)                         | then |
//! |------|-----------------------------------------------|------|
//! | GL   | cbEntry, ivMac                                 | ivMac × cbEntry |
//! | AL   | cbEntry, ivMac, cvFree                         | ivMac × cbEntry, ⌈ivMac/8⌉ in-use bits |
//! | GG   | ilocMac, bvMac, clocFree (= −1), cbFixed       | bvMac data bytes, ilocMac × LOC {bv, cb} |
//! | AG   | same as GG with clocFree ≥ 0                   | as GG; free LOCs have bv = −1 |
//! | GST  | cbEntry, ibstMac, bstMac, cbstFree (= −1)      | bstMac string bytes, ibstMac × cbEntry |
//! | AST  | same as GST with cbstFree ≥ 0                  | as GST; free entries have bst = −1 |
//!
//! All header fields are 32-bit. In GG/AG each LOC's `cb` includes the
//! fixed part. In GST/AST each entry starts with a 32-bit `bst` (offset of
//! the string) followed by `cbEntry − 4` bytes of client "extra" data;
//! strings are `ST`s (length prefix, no terminator) in the header's osk.

use mm_core::stn::{self, Osk};
use mm_core::{ByteOrder, ByteReader, ByteWriter, Error, Result};

/// The kinds of Kauai group.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GroupKind {
    /// General list (fixed-size entries).
    Gl,
    /// Allocated list (GL with free slots).
    Al,
    /// General group (fixed + variable sized entries).
    Gg,
    /// Allocated group (GG with free slots).
    Ag,
    /// String table.
    Gst,
    /// Allocated string table.
    Ast,
}

impl GroupKind {
    /// All kinds.
    pub const ALL: [GroupKind; 6] = [
        GroupKind::Gl,
        GroupKind::Al,
        GroupKind::Gg,
        GroupKind::Ag,
        GroupKind::Gst,
        GroupKind::Ast,
    ];

    /// Name as used in Kauai (`"GL"`, `"GST"`, ...).
    pub fn name(self) -> &'static str {
        match self {
            GroupKind::Gl => "GL",
            GroupKind::Al => "AL",
            GroupKind::Gg => "GG",
            GroupKind::Ag => "AG",
            GroupKind::Gst => "GST",
            GroupKind::Ast => "AST",
        }
    }

    /// Guess the group kind from a chunk tag, following the 3DMM naming
    /// convention (`GL..`, `GG..`, `GST.`, `AST.`, ...). This is only a hint.
    pub fn guess_from_tag(tag: mm_core::ChunkTag) -> Option<Self> {
        let b = tag.to_bytes();
        match &b {
            [b'G', b'S', b'T', _] => Some(GroupKind::Gst),
            [b'A', b'S', b'T', _] => Some(GroupKind::Ast),
            [b'G', b'L', _, _] => Some(GroupKind::Gl),
            [b'A', b'L', _, _] => Some(GroupKind::Al),
            [b'G', b'G', _, _] => Some(GroupKind::Gg),
            [b'A', b'G', _, _] => Some(GroupKind::Ag),
            _ => None,
        }
    }
}

impl std::fmt::Display for GroupKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

fn read_prefix(data: &[u8]) -> Result<(ByteReader<'_>, u16)> {
    let bo = data
        .get(..2)
        .ok_or_else(|| Error::invalid("group: too short"))?;
    let order = ByteOrder::from_bo_bytes([bo[0], bo[1]])
        .ok_or_else(|| Error::invalid("group: bad byte-order marker"))?;
    let mut r = ByteReader::new(data, order);
    r.skip(2)?;
    let osk = r.u16()?;
    Ok((r, osk))
}

fn need(cond: bool, msg: &'static str) -> Result<()> {
    if cond {
        Ok(())
    } else {
        Err(Error::invalid(msg))
    }
}

fn mul(a: usize, b: usize) -> Result<usize> {
    a.checked_mul(b)
        .ok_or_else(|| Error::too_large("group size overflow"))
}

/// A `GL` (or the entry part of an `AL`): fixed-size entries.
#[derive(Debug, Clone)]
pub struct List<'a> {
    /// Byte order the group was written in (entries use it too).
    pub order: ByteOrder,
    /// Raw osk of the writer.
    pub osk: u16,
    /// Size of each entry.
    pub entry_size: usize,
    entries: &'a [u8],
    /// For an AL: in-use bitmap (bit set = in use). `None` for a GL.
    in_use: Option<&'a [u8]>,
    /// For an AL: the stored free count.
    pub free_count: Option<usize>,
}

impl<'a> List<'a> {
    /// Parse a `GL` (`GL::_FRead`).
    pub fn parse_gl(data: &'a [u8]) -> Result<Self> {
        let (mut r, osk) = read_prefix(data)?;
        let cb_entry = r.i32()?;
        let iv_mac = r.i32()?;
        need(cb_entry > 0, "GL: entry size must be positive")?;
        need(iv_mac >= 0, "GL: negative count")?;
        let n = mul(cb_entry as usize, iv_mac as usize)?;
        need(r.remaining() == n, "GL: size mismatch")?;
        Ok(Self {
            order: r.order(),
            osk,
            entry_size: cb_entry as usize,
            entries: r.rest(),
            in_use: None,
            free_count: None,
        })
    }

    /// Parse an `AL` (`AL::_FRead`).
    pub fn parse_al(data: &'a [u8]) -> Result<Self> {
        let (mut r, osk) = read_prefix(data)?;
        let cb_entry = r.i32()?;
        let iv_mac = r.i32()?;
        let cv_free = r.i32()?;
        need(cb_entry > 0, "AL: entry size must be positive")?;
        need(iv_mac >= 0, "AL: negative count")?;
        need(
            cv_free >= 0 && cv_free < iv_mac.max(1),
            "AL: bad free count",
        )?;
        let n = mul(cb_entry as usize, iv_mac as usize)?;
        let nbits = (iv_mac as usize).div_ceil(8);
        need(
            Some(r.remaining()) == n.checked_add(nbits),
            "AL: size mismatch",
        )?;
        let entries = r.bytes(n)?;
        Ok(Self {
            order: r.order(),
            osk,
            entry_size: cb_entry as usize,
            entries,
            in_use: Some(r.rest()),
            free_count: Some(cv_free as usize),
        })
    }

    /// Number of slots.
    pub fn len(&self) -> usize {
        self.entries.len() / self.entry_size
    }

    /// Whether there are no slots.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Whether slot `i` is free (always false for a GL).
    pub fn is_free(&self, i: usize) -> bool {
        match self.in_use {
            None => i >= self.len(),
            Some(bits) => bits.get(i / 8).is_none_or(|b| b & (1 << (i % 8)) == 0),
        }
    }

    /// Entry `i`, or `None` if out of range or free.
    pub fn get(&self, i: usize) -> Option<&'a [u8]> {
        if self.is_free(i) {
            return None;
        }
        let start = i.checked_mul(self.entry_size)?;
        self.entries.get(start..start.checked_add(self.entry_size)?)
    }

    /// Iterate over all slots (`None` for free ones).
    pub fn iter(&self) -> impl Iterator<Item = Option<&'a [u8]>> + '_ {
        (0..self.len()).map(|i| self.get(i))
    }
}

/// One element of a GG/AG.
#[derive(Debug, Clone, Copy)]
pub struct GroupEntry<'a> {
    /// The fixed-size part.
    pub fixed: &'a [u8],
    /// The variable-size part.
    pub var: &'a [u8],
}

/// A `GG` or `AG`: entries with a fixed part and a variable part.
#[derive(Debug, Clone)]
pub struct Group<'a> {
    /// Byte order of the header and the location table.
    pub order: ByteOrder,
    /// Raw osk of the writer.
    pub osk: u16,
    /// Size of the fixed part of each entry.
    pub fixed_size: usize,
    /// For an AG, the stored number of free slots; `None` for a GG.
    pub free_count: Option<usize>,
    data: &'a [u8],
    locs: Vec<Option<(usize, usize)>>,
}

impl<'a> Group<'a> {
    /// Parse a `GG` (`GGB::_FRead` with `clocFree == cvNil`).
    pub fn parse_gg(data: &'a [u8]) -> Result<Self> {
        Self::parse(data, false)
    }

    /// Parse an `AG` (`GGB::_FRead` with `clocFree != cvNil`).
    pub fn parse_ag(data: &'a [u8]) -> Result<Self> {
        Self::parse(data, true)
    }

    fn parse(data: &'a [u8], allocated: bool) -> Result<Self> {
        let (mut r, osk) = read_prefix(data)?;
        let iloc_mac = r.i32()?;
        let bv_mac = r.i32()?;
        let cloc_free = r.i32()?;
        let cb_fixed = r.i32()?;
        need(iloc_mac >= 0 && bv_mac >= 0, "GG: negative size")?;
        need((0..i32::MAX).contains(&cb_fixed), "GG: bad fixed size")?;
        if allocated {
            need(
                cloc_free >= 0 && cloc_free < iloc_mac.max(1),
                "AG: bad free count",
            )?;
            // Kauai checks clocFree < ilocMac (so an empty AG must be... odd).
        } else {
            need(cloc_free == -1, "GG: free count must be -1 (not an AG?)")?;
        }
        let n_locs = iloc_mac as usize;
        let bv_mac = bv_mac as usize;
        let loc_bytes = mul(n_locs, 8)?;
        need(
            Some(r.remaining()) == loc_bytes.checked_add(bv_mac),
            "GG: size mismatch",
        )?;
        let body = r.bytes(bv_mac)?;
        let cb_fixed = cb_fixed as usize;
        let mut locs = Vec::with_capacity(n_locs);
        for _ in 0..n_locs {
            let bv = r.i32()?;
            let cb = r.i32()?;
            if bv == -1 {
                need(cb == 0, "GG: free entry with nonzero size")?;
                locs.push(None);
                continue;
            }
            need(bv >= 0 && cb >= 0, "GG: negative location")?;
            let (bv, cb) = (bv as usize, cb as usize);
            need(cb >= cb_fixed, "GG: entry smaller than fixed part")?;
            need(
                bv.checked_add(cb).is_some_and(|e| e <= bv_mac),
                "GG: entry out of range",
            )?;
            locs.push(Some((bv, cb)));
        }
        Ok(Self {
            order: r.order(),
            osk,
            fixed_size: cb_fixed,
            free_count: allocated.then_some(cloc_free as usize),
            data: body,
            locs,
        })
    }

    /// Number of slots (including free ones).
    pub fn len(&self) -> usize {
        self.locs.len()
    }

    /// Whether there are no slots.
    pub fn is_empty(&self) -> bool {
        self.locs.is_empty()
    }

    /// Entry `i`, or `None` if out of range or free.
    pub fn get(&self, i: usize) -> Option<GroupEntry<'a>> {
        let (bv, cb) = (*self.locs.get(i)?)?;
        let all = self.data.get(bv..bv + cb)?;
        let (fixed, var) = all.split_at(self.fixed_size);
        Some(GroupEntry { fixed, var })
    }

    /// Iterate over all slots (`None` for free ones).
    pub fn iter(&self) -> impl Iterator<Item = Option<GroupEntry<'a>>> + '_ {
        (0..self.len()).map(|i| self.get(i))
    }
}

/// One string of a GST/AST.
#[derive(Debug, Clone)]
pub struct StringEntry<'a> {
    /// The string.
    pub text: String,
    /// The client "extra" data stored with it (`cbEntry - 4` bytes).
    pub extra: &'a [u8],
}

/// A `GST` or `AST` string table.
#[derive(Debug, Clone)]
pub struct StringTable<'a> {
    /// Byte order of the header and the string offsets (extra data too).
    pub order: ByteOrder,
    /// Character set of the strings.
    pub osk: Osk,
    /// Bytes of extra data per string.
    pub extra_size: usize,
    /// For an AST, the stored free count; `None` for a GST.
    pub free_count: Option<usize>,
    entries: Vec<Option<StringEntry<'a>>>,
}

impl<'a> StringTable<'a> {
    /// Parse a `GST`.
    pub fn parse_gst(data: &'a [u8]) -> Result<Self> {
        Self::parse(data, false)
    }

    /// Parse an `AST`.
    pub fn parse_ast(data: &'a [u8]) -> Result<Self> {
        Self::parse(data, true)
    }

    fn parse(data: &'a [u8], allocated: bool) -> Result<Self> {
        let (mut r, raw_osk) = read_prefix(data)?;
        let osk = Osk::from_u16(raw_osk)
            .ok_or_else(|| Error::invalid(format!("GST: unknown osk {raw_osk:#06x}")))?;
        let cb_entry = r.i32()?;
        let ibst_mac = r.i32()?;
        let bst_mac = r.i32()?;
        let cbst_free = r.i32()?;
        need(cb_entry >= 4 && cb_entry % 4 == 0, "GST: bad entry size")?;
        need(ibst_mac >= 0, "GST: negative count")?;
        need(
            bst_mac >= 0 && (bst_mac as i64) >= ibst_mac as i64 - cbst_free.max(0) as i64,
            "GST: string area too small",
        )?;
        if allocated {
            need(
                cbst_free >= 0 && cbst_free < ibst_mac.max(1),
                "AST: bad free count",
            )?;
        } else {
            need(cbst_free == -1, "GST: free count must be -1 (not an AST?)")?;
        }
        let n = ibst_mac as usize;
        let cb_entry = cb_entry as usize;
        let entry_bytes = mul(n, cb_entry)?;
        need(
            Some(r.remaining()) == entry_bytes.checked_add(bst_mac as usize),
            "GST: size mismatch",
        )?;
        let strings = r.bytes(bst_mac as usize)?;
        let mut entries = Vec::with_capacity(n);
        for _ in 0..n {
            let bst = r.i32()?;
            let extra = r.bytes(cb_entry - 4)?;
            if bst == -1 {
                need(allocated, "GST: free entry in non-allocated table")?;
                entries.push(None);
                continue;
            }
            let at = usize::try_from(bst).map_err(|_| Error::invalid("GST: negative offset"))?;
            let s = strings
                .get(at..)
                .ok_or_else(|| Error::invalid("GST: string offset out of range"))?;
            let (text, _) = stn::decode_st(s, osk)?;
            entries.push(Some(StringEntry { text, extra }));
        }
        Ok(Self {
            order: r.order(),
            osk,
            extra_size: cb_entry - 4,
            free_count: allocated.then_some(cbst_free as usize),
            entries,
        })
    }

    /// Number of slots (including free ones).
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether there are no slots.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Entry `i`, or `None` if out of range or free.
    pub fn get(&self, i: usize) -> Option<&StringEntry<'a>> {
        self.entries.get(i)?.as_ref()
    }

    /// Iterate over all slots (`None` for free ones).
    pub fn iter(&self) -> impl Iterator<Item = Option<&StringEntry<'a>>> + '_ {
        self.entries.iter().map(|e| e.as_ref())
    }
}

/// Any parsed group.
#[derive(Debug, Clone)]
pub enum AnyGroup<'a> {
    /// A GL or AL.
    List(GroupKind, List<'a>),
    /// A GG or AG.
    Group(GroupKind, Group<'a>),
    /// A GST or AST.
    Strings(GroupKind, StringTable<'a>),
}

impl<'a> AnyGroup<'a> {
    /// Parse `data` as a group of the given kind.
    pub fn parse(kind: GroupKind, data: &'a [u8]) -> Result<Self> {
        Ok(match kind {
            GroupKind::Gl => AnyGroup::List(kind, List::parse_gl(data)?),
            GroupKind::Al => AnyGroup::List(kind, List::parse_al(data)?),
            GroupKind::Gg => AnyGroup::Group(kind, Group::parse_gg(data)?),
            GroupKind::Ag => AnyGroup::Group(kind, Group::parse_ag(data)?),
            GroupKind::Gst => AnyGroup::Strings(kind, StringTable::parse_gst(data)?),
            GroupKind::Ast => AnyGroup::Strings(kind, StringTable::parse_ast(data)?),
        })
    }

    /// Try `hint` first, then every other kind; returns the first that parses.
    pub fn detect(data: &'a [u8], hint: Option<GroupKind>) -> Option<Self> {
        hint.into_iter()
            .chain(GroupKind::ALL)
            .find_map(|k| Self::parse(k, data).ok())
    }

    /// The kind that was parsed.
    pub fn kind(&self) -> GroupKind {
        match self {
            AnyGroup::List(k, _) | AnyGroup::Group(k, _) | AnyGroup::Strings(k, _) => *k,
        }
    }
}

// ---------------------------------------------------------------------------
// Writers
// ---------------------------------------------------------------------------

fn i32_len(n: usize, what: &'static str) -> Result<i32> {
    i32::try_from(n).map_err(|_| Error::too_large(what))
}

/// Serialize a `GL` (`GL::FWrite`). All entries must be `entry_size` long.
pub fn write_gl(
    order: ByteOrder,
    osk: u16,
    entry_size: usize,
    entries: &[&[u8]],
) -> Result<Vec<u8>> {
    need(entry_size > 0, "GL: entry size must be positive")?;
    need(
        entries.iter().all(|e| e.len() == entry_size),
        "GL: entry of wrong size",
    )?;
    let mut w = ByteWriter::new(order);
    w.bytes(&order.bo_bytes()).u16(osk);
    w.i32(i32_len(entry_size, "GL entry size")?);
    w.i32(i32_len(entries.len(), "GL count")?);
    for e in entries {
        w.bytes(e);
    }
    i32_len(w.len(), "GL size")?;
    Ok(w.into_vec())
}

/// Serialize a `GG` (`GGB::FWrite`) from `(fixed, var)` pairs. The entries
/// are laid out contiguously in order, as Kauai does after compaction.
pub fn write_gg(
    order: ByteOrder,
    osk: u16,
    fixed_size: usize,
    entries: &[(&[u8], &[u8])],
) -> Result<Vec<u8>> {
    need(
        entries.iter().all(|(f, _)| f.len() == fixed_size),
        "GG: fixed part of wrong size",
    )?;
    let mut bv_mac = 0usize;
    for (f, v) in entries {
        bv_mac = bv_mac
            .checked_add(f.len() + v.len())
            .ok_or_else(|| Error::too_large("GG size"))?;
    }
    let mut w = ByteWriter::with_capacity(order, 20 + bv_mac + entries.len() * 8);
    w.bytes(&order.bo_bytes()).u16(osk);
    w.i32(i32_len(entries.len(), "GG count")?);
    w.i32(i32_len(bv_mac, "GG data size")?);
    w.i32(-1);
    w.i32(i32_len(fixed_size, "GG fixed size")?);
    for (f, v) in entries {
        w.bytes(f).bytes(v);
    }
    let mut bv = 0usize;
    for (f, v) in entries {
        let cb = f.len() + v.len();
        w.i32(bv as i32).i32(cb as i32);
        bv += cb;
    }
    i32_len(w.len(), "GG size")?;
    Ok(w.into_vec())
}

/// Serialize a `GST` (`GSTB::FWrite`) from `(text, extra)` pairs, storing
/// strings in `osk` (single byte means Windows-1252).
pub fn write_gst(
    order: ByteOrder,
    osk: Osk,
    extra_size: usize,
    entries: &[(&str, &[u8])],
) -> Result<Vec<u8>> {
    need(
        extra_size.is_multiple_of(4),
        "GST: extra size must be a multiple of 4",
    )?;
    need(
        entries.iter().all(|(_, e)| e.len() == extra_size),
        "GST: extra data of wrong size",
    )?;
    let mut strings = Vec::new();
    let mut bsts = Vec::with_capacity(entries.len());
    for (t, _) in entries {
        bsts.push(i32_len(strings.len(), "GST string area")?);
        strings.extend(stn::encode_st(t, osk)?);
    }
    let mut w = ByteWriter::new(order);
    w.bytes(&order.bo_bytes()).u16(osk.to_u16());
    w.i32(i32_len(extra_size + 4, "GST entry size")?);
    w.i32(i32_len(entries.len(), "GST count")?);
    w.i32(i32_len(strings.len(), "GST string area")?);
    w.i32(-1);
    w.bytes(&strings);
    for ((_, extra), bst) in entries.iter().zip(bsts) {
        w.i32(bst).bytes(extra);
    }
    i32_len(w.len(), "GST size")?;
    Ok(w.into_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gl_roundtrip() {
        for order in [ByteOrder::Little, ByteOrder::Big] {
            let b = write_gl(order, 0x0303, 4, &[&[1, 2, 3, 4], &[5, 6, 7, 8]]).unwrap();
            let gl = List::parse_gl(&b).unwrap();
            assert_eq!(gl.order, order);
            assert_eq!(gl.len(), 2);
            assert_eq!(gl.get(1), Some(&[5u8, 6, 7, 8][..]));
            assert_eq!(gl.get(2), None);
            assert!(List::parse_al(&b).is_err());
        }
    }

    #[test]
    fn al_parse() {
        // AL with 3 entries of 2 bytes, entry 1 free
        let mut b = vec![1, 0, 3, 3];
        b.extend(2i32.to_le_bytes());
        b.extend(3i32.to_le_bytes());
        b.extend(1i32.to_le_bytes());
        b.extend([1, 1, 0, 0, 3, 3]);
        b.push(0b101);
        let al = List::parse_al(&b).unwrap();
        assert_eq!(al.len(), 3);
        assert_eq!(al.get(0), Some(&[1u8, 1][..]));
        assert_eq!(al.get(1), None);
        assert!(al.is_free(1));
        assert_eq!(al.get(2), Some(&[3u8, 3][..]));
    }

    #[test]
    fn gg_roundtrip() {
        for order in [ByteOrder::Little, ByteOrder::Big] {
            let b = write_gg(order, 0x0303, 2, &[(&[1, 2], b"hello"), (&[3, 4], b"")]).unwrap();
            let gg = Group::parse_gg(&b).unwrap();
            assert_eq!(gg.len(), 2);
            let e = gg.get(0).unwrap();
            assert_eq!((e.fixed, e.var), (&[1u8, 2][..], &b"hello"[..]));
            assert_eq!(gg.get(1).unwrap().var, b"");
            assert!(Group::parse_ag(&b).is_err());
            assert_eq!(AnyGroup::detect(&b, None).unwrap().kind(), GroupKind::Gg);
        }
    }

    #[test]
    fn gst_roundtrip() {
        for osk in [Osk::SbWin, Osk::UniWin] {
            let b = write_gst(
                ByteOrder::Little,
                osk,
                4,
                &[("one", &[1, 0, 0, 0]), ("two", &[2, 0, 0, 0])],
            )
            .unwrap();
            let t = StringTable::parse_gst(&b).unwrap();
            assert_eq!(t.len(), 2);
            assert_eq!(t.get(1).unwrap().text, "two");
            assert_eq!(t.get(0).unwrap().extra, &[1, 0, 0, 0]);
            assert_eq!(AnyGroup::detect(&b, None).unwrap().kind(), GroupKind::Gst);
        }
    }

    #[test]
    fn rejects_corrupt() {
        let b = write_gg(ByteOrder::Little, 0x0303, 2, &[(&[1, 2], b"hello")]).unwrap();
        for i in 0..b.len() {
            let _ = Group::parse_gg(&b[..i]);
            assert!(Group::parse_gg(&b[..i]).is_err());
        }
        let mut bad = b.clone();
        bad[4] = 0xff; // huge count
        bad[7] = 0x7f;
        assert!(Group::parse_gg(&bad).is_err());
        let mut neg = b;
        neg[8..12].copy_from_slice(&(-5i32).to_le_bytes());
        assert!(Group::parse_gg(&neg).is_err());
    }
}
