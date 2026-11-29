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
    ByteReader::with_bo_osk(data, "group")
}

/// Round up to a multiple of 4 (Kauai `CbRoundToLong`).
fn round4(n: usize) -> Option<usize> {
    n.checked_add(3).map(|n| n & !3)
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
            // GGB::_FRead: clocFree must lie in [0, ilocMac), so an empty AG
            // is refused (Kauai writes clocFree = cvNil for those... as a GG).
            need(cloc_free >= 0 && cloc_free < iloc_mac, "AG: bad free count")?;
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
        // Kauai never lets entries share bytes (its debug AssertValid checks
        // that the rounded entries tile bvMac exactly); the release reader
        // does not check. Overlaps would let a small file describe huge
        // amounts of entry data, so refuse them.
        let mut spans: Vec<(usize, usize)> = locs
            .iter()
            .flatten()
            .filter(|&&(_, cb)| cb > 0)
            .copied()
            .collect();
        spans.sort_unstable();
        need(
            spans.windows(2).all(|w| w[0].0 + w[0].1 <= w[1].0),
            "GG: overlapping entries",
        )?;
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

    /// The stored location `(bv, cb)` of entry `i` (offset into the data
    /// area and unrounded size), or `None` if out of range or free.
    pub fn location(&self, i: usize) -> Option<(usize, usize)> {
        *self.locs.get(i)?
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
        // Kauai stores every string once, so the strings referenced add up to
        // at most bstMac bytes. Entries pointing at the same bytes would let a
        // small table decode to far more text than it holds; allow some slack
        // but refuse that.
        let mut budget = strings.len().saturating_mul(2).saturating_add(1024);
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
            let (text, used) = stn::decode_st(s, osk)?;
            budget = budget.checked_sub(used).ok_or_else(|| {
                Error::too_large("GST: strings overlap (decoded text exceeds the string area)")
            })?;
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

/// Serialize a `GG` (`GGB::FWrite`) from `(fixed, var)` pairs, laid out in
/// order as Kauai's `GG::FInsert` builds it: each entry occupies its size
/// rounded up to a multiple of 4 (`CbRoundToLong`; the padding is zeroed)
/// while its `LOC.cb` keeps the exact size, and an empty entry gets
/// `bv = 0` and no bytes.
pub fn write_gg(
    order: ByteOrder,
    osk: u16,
    fixed_size: usize,
    entries: &[(&[u8], &[u8])],
) -> Result<Vec<u8>> {
    let layout: Vec<usize> = (0..entries.len()).collect();
    write_gg_with_layout(order, osk, fixed_size, entries, &layout)
}

/// [`write_gg`] with the entries' data placed in the order `layout` gives
/// (a permutation of the entry indices) instead of entry order; the
/// location table stays in entry order. Kauai's data area is in insertion
/// order, so this reproduces a group whose entries were inserted out of
/// order.
pub fn write_gg_with_layout(
    order: ByteOrder,
    osk: u16,
    fixed_size: usize,
    entries: &[(&[u8], &[u8])],
    layout: &[usize],
) -> Result<Vec<u8>> {
    need(
        entries.iter().all(|(f, _)| f.len() == fixed_size),
        "GG: fixed part of wrong size",
    )?;
    let mut seen = vec![false; entries.len()];
    need(
        layout.len() == entries.len()
            && layout
                .iter()
                .all(|&i| i < seen.len() && !std::mem::replace(&mut seen[i], true)),
        "GG: layout is not a permutation of the entries",
    )?;
    let mut locs = vec![(0i32, 0i32); entries.len()];
    let mut bv_mac = 0usize;
    for &i in layout {
        let (f, v) = entries[i];
        let cb = f
            .len()
            .checked_add(v.len())
            .ok_or_else(|| Error::too_large("GG size"))?;
        let bv = if cb == 0 { 0 } else { bv_mac };
        locs[i] = (i32_len(bv, "GG data size")?, i32_len(cb, "GG entry size")?);
        bv_mac = round4(cb)
            .and_then(|r| bv_mac.checked_add(r))
            .ok_or_else(|| Error::too_large("GG size"))?;
    }
    let total = mul(entries.len(), 8)?
        .checked_add(20 + bv_mac)
        .ok_or_else(|| Error::too_large("GG size"))?;
    i32_len(total, "GG size")?;
    let mut w = ByteWriter::with_capacity(order, total);
    w.bytes(&order.bo_bytes()).u16(osk);
    w.i32(i32_len(entries.len(), "GG count")?);
    w.i32(i32_len(bv_mac, "GG data size")?);
    w.i32(-1);
    w.i32(i32_len(fixed_size, "GG fixed size")?);
    for &i in layout {
        let (f, v) = entries[i];
        let cb = f.len() + v.len();
        w.bytes(f).bytes(v);
        w.bytes(&[0; 3][..round4(cb).unwrap_or(cb) - cb]);
    }
    for (bv, cb) in locs {
        w.i32(bv).i32(cb);
    }
    debug_assert_eq!(w.len(), total);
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
    fn gg_entries_are_padded_like_kauai() {
        // fixed 2 + var 5 = 7 -> padded to 8; empty entry -> bv 0; 2+2 = 4.
        let b = write_gg(
            ByteOrder::Little,
            0x0303,
            0,
            &[(&[], b"1234567"), (&[], b""), (&[], b"ab")],
        )
        .unwrap();
        let rd = |o: usize| i32::from_le_bytes(b[o..o + 4].try_into().unwrap());
        assert_eq!(rd(4), 3); // ilocMac
        assert_eq!(rd(8), 12); // bvMac: 8 + 0 + 4
        assert_eq!(&b[20..32], b"1234567\0ab\0\0");
        let locs: Vec<i32> = (0..6).map(|i| rd(32 + 4 * i)).collect();
        assert_eq!(locs, [0, 7, 0, 0, 8, 2]);
        let gg = Group::parse_gg(&b).unwrap();
        assert_eq!(gg.get(0).unwrap().var, b"1234567");
        assert_eq!(gg.get(1).unwrap().var, b"");
        assert_eq!(gg.get(2).unwrap().var, b"ab");
        assert_eq!(gg.location(2), Some((8, 2)));
    }

    /// A GG header followed by `body` and the given locations.
    fn raw_gg(fixed: i32, cloc_free: i32, body: &[u8], locs: &[(i32, i32)]) -> Vec<u8> {
        let mut b = vec![1, 0, 3, 3];
        for v in [locs.len() as i32, body.len() as i32, cloc_free, fixed] {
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
    fn gg_custom_layout() {
        let e: [(&[u8], &[u8]); 3] = [(&[], b"aa"), (&[], b"bbbbb"), (&[], b"c")];
        let b = write_gg_with_layout(ByteOrder::Big, 0x0303, 0, &e, &[2, 0, 1]).unwrap();
        let gg = Group::parse_gg(&b).unwrap();
        assert_eq!(gg.location(2), Some((0, 1)));
        assert_eq!(gg.location(0), Some((4, 2)));
        assert_eq!(gg.location(1), Some((8, 5)));
        assert_eq!(gg.get(1).unwrap().var, b"bbbbb");
        assert!(write_gg_with_layout(ByteOrder::Big, 0x0303, 0, &e, &[0, 0, 1]).is_err());
        assert!(write_gg_with_layout(ByteOrder::Big, 0x0303, 0, &e, &[0, 1]).is_err());
    }

    #[test]
    fn overlapping_entries_rejected() {
        let body = [7u8; 64];
        let ok = raw_gg(0, -1, &body, &[(0, 32), (32, 32), (0, 0)]);
        assert!(Group::parse_gg(&ok).is_ok());
        // a thousand entries all naming the same 64 bytes
        let locs = vec![(0, 64); 1000];
        let bad = raw_gg(0, -1, &body, &locs);
        assert!(Group::parse_gg(&bad).is_err());
        let partial = raw_gg(0, -1, &body, &[(0, 33), (32, 32)]);
        assert!(Group::parse_gg(&partial).is_err());
    }

    #[test]
    fn empty_ag_with_zero_free_rejected() {
        // GGB::_FRead requires clocFree < ilocMac.
        assert!(Group::parse_ag(&raw_gg(0, 0, &[], &[])).is_err());
        assert!(Group::parse_ag(&raw_gg(0, 0, &[1, 2, 3, 4], &[(0, 4)])).is_ok());
        assert!(Group::parse_ag(&raw_gg(0, 1, &[1, 2, 3, 4], &[(0, 4)])).is_err());
    }

    #[test]
    fn gst_shared_strings_budgeted() {
        // one 255-character string referenced by 100_000 entries
        let mut b = vec![1, 0, 3, 3];
        let n = 100_000i32;
        for v in [4, n, 256, -1] {
            b.extend(v.to_le_bytes());
        }
        b.push(255);
        b.extend([b'x'; 255]);
        for _ in 0..n {
            b.extend(0i32.to_le_bytes());
        }
        assert!(StringTable::parse_gst(&b).is_err());
        // a few shared references are tolerated
        let mut small = vec![1, 0, 3, 3];
        for v in [4i32, 2, 4, -1] {
            small.extend(v.to_le_bytes());
        }
        small.extend([3, b'a', b'b', b'c']);
        small.extend([0u8; 8]);
        let t = StringTable::parse_gst(&small).unwrap();
        assert_eq!(t.get(1).unwrap().text, "abc");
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
