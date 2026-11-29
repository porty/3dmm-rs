//! Reading chunky files (`CFL` in `kauai/SRC/CHUNK.CPP`).

use std::borrow::Cow;
use std::collections::HashMap;

use mm_core::stn::{self, Osk};
use mm_core::{ByteOrder, ByteReader, ChildId, ChunkNumber, ChunkTag, Error, Result};

use crate::codec;
use crate::group::{Group, List};
use crate::warning::Warning;

/// Size of the file header (`CFP`).
pub const HEADER_SIZE: usize = 128;
/// The magic bytes at the start of every chunky file (`klwMagicChunky`).
pub const MAGIC: [u8; 4] = *b"CHN2";
/// Size of a big index entry (`CRPBG`).
pub const CRPBG_SIZE: usize = 32;
/// Size of a small index entry (`CRPSM`).
pub const CRPSM_SIZE: usize = 20;
/// Size of a child reference (`KID`).
pub const KID_SIZE: usize = 12;
/// Largest name blob Kauai accepts (`kcbMaxDataStn`).
pub const MAX_NAME_BYTES: usize = 2 + (255 + 2) * 2;
/// Longest pre-version-3 (zero-terminated) name Kauai keeps (`size(SZS) - 1`).
pub const MAX_OLD_NAME_BYTES: usize = 255;
/// Version written by the last Kauai (`kcvnCur`).
pub const VERSION_CUR: i16 = 5;
/// Oldest reader version able to read current files (`kcvnBack`).
pub const VERSION_BACK: i16 = 4;

/// A chunk identifier: tag + number (Kauai `CKI`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ChunkId {
    /// The chunk tag.
    pub tag: ChunkTag,
    /// The chunk number.
    pub number: ChunkNumber,
}

impl ChunkId {
    /// Build an id.
    pub fn new(tag: ChunkTag, number: impl Into<ChunkNumber>) -> Self {
        Self {
            tag,
            number: number.into(),
        }
    }
}

impl std::fmt::Display for ChunkId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}/{}", self.tag, self.number)
    }
}

/// A parent → child reference (Kauai `KID`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Kid {
    /// The child chunk.
    pub id: ChunkId,
    /// The child id attached to this edge.
    pub chid: ChildId,
}

/// Chunk flags (`grfcrp`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct ChunkFlags(pub u32);

impl ChunkFlags {
    /// `fcrpOnExtra`: data lives in the scratch file (never meaningful on disk; cleared on read).
    pub const ON_EXTRA: u32 = 0x01;
    /// `fcrpLoner`: the chunk may exist without a parent.
    pub const LONER: u32 = 0x02;
    /// `fcrpPacked`: the data is compressed (see [`crate::codec`]).
    pub const PACKED: u32 = 0x04;
    /// `fcrpMarkT`: scratch bit used for consistency checks.
    pub const MARK_T: u32 = 0x08;
    /// `fcrpForest`: the data is an embedded chunk forest (see [`crate::forest`]).
    pub const FOREST: u32 = 0x10;

    /// Whether `fcrpLoner` is set.
    pub fn loner(self) -> bool {
        self.0 & Self::LONER != 0
    }
    /// Whether `fcrpPacked` is set.
    pub fn packed(self) -> bool {
        self.0 & Self::PACKED != 0
    }
    /// Whether `fcrpForest` is set.
    pub fn forest(self) -> bool {
        self.0 & Self::FOREST != 0
    }
    /// Return a copy with `bit` set or cleared.
    pub fn with(self, bit: u32, on: bool) -> Self {
        if on {
            Self(self.0 | bit)
        } else {
            Self(self.0 & !bit)
        }
    }
}

/// Which index entry layout a file uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IndexFormat {
    /// `CRPSM` (20 bytes; 24-bit sizes, 16-bit counts). Version ≥ 4; what 3DMM writes.
    Small,
    /// `CRPBG` (32 bytes). All versions; versions < 4 store flags as 4 bytes.
    Big,
}

/// The parsed file header (`CFP`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Header {
    /// Program that created the file (`ctgCreator`, e.g. `CHMP`).
    pub creator: ChunkTag,
    /// Version of the writer (`dver._swCur`).
    pub version: i16,
    /// Oldest reader version that can read it (`dver._swBack`).
    pub version_back: i16,
    /// Byte order of the header.
    pub order: ByteOrder,
    /// Raw osk of the writer.
    pub osk: u16,
    /// Logical end of file (`fpMac`).
    pub file_end: u32,
    /// Offset of the index (`fpIndex`).
    pub index_offset: u32,
    /// Size of the index (`cbIndex`).
    pub index_size: u32,
    /// Offset of the free map (`fpMap`).
    pub map_offset: u32,
    /// Size of the free map (`cbMap`), possibly 0.
    pub map_size: u32,
    /// Index entry layout.
    pub index_format: IndexFormat,
    /// Byte order of the index group.
    pub index_order: ByteOrder,
}

/// One chunk's index entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chunk {
    /// Tag and number.
    pub id: ChunkId,
    /// Offset of the data in the file.
    pub offset: u32,
    /// Size of the data in the file (compressed size if packed).
    pub size: u32,
    /// Flags (`fcrpOnExtra` and `fcrpMarkT` are cleared on read).
    pub flags: ChunkFlags,
    /// Number of parent references stored in the index (`ccrpRef`).
    pub ref_count: u32,
    /// The chunk's name, if any.
    pub name: Option<String>,
    /// Child references, in stored order (Kauai keeps them sorted by chid, tag, number).
    pub kids: Vec<Kid>,
}

/// Resource limits for [`ChunkyFile::from_bytes_with_limits`].
///
/// The index of a well-formed file can only describe as many chunks and child references as
/// fit in it, so memory use is proportional to the file; these caps bound it further for
/// untrusted input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct ParseLimits {
    /// Most chunks (index entries) accepted.
    pub max_chunks: usize,
    /// Most child references accepted, summed over all chunks.
    pub max_total_kids: usize,
}

impl Default for ParseLimits {
    /// 1 Mi chunks and 4 Mi child references (the largest 3DMM file, `tmpls.3cn`, has about
    /// 17 000 chunks).
    fn default() -> Self {
        Self {
            max_chunks: 1 << 20,
            max_total_kids: 1 << 22,
        }
    }
}

impl ParseLimits {
    /// No caps beyond what the file's size implies.
    pub fn unlimited() -> Self {
        Self {
            max_chunks: usize::MAX,
            max_total_kids: usize::MAX,
        }
    }
}

/// A parsed chunky file.
#[derive(Debug, Clone)]
pub struct ChunkyFile {
    data: Vec<u8>,
    header: Header,
    chunks: Vec<Chunk>,
    lookup: HashMap<ChunkId, usize>,
    parents: Vec<Vec<(usize, ChildId)>>,
    free_map: Vec<(u32, u32)>,
    warnings: Vec<Warning>,
    /// Offset of each index entry in the index group's data area.
    index_bv: Vec<usize>,
}

trait InsertFirst {
    /// Insert unless present; returns true if the key was already present.
    fn try_insert_first(&mut self, k: ChunkId, v: usize) -> bool;
}

impl InsertFirst for HashMap<ChunkId, usize> {
    fn try_insert_first(&mut self, k: ChunkId, v: usize) -> bool {
        match self.entry(k) {
            std::collections::hash_map::Entry::Occupied(_) => true,
            std::collections::hash_map::Entry::Vacant(e) => {
                e.insert(v);
                false
            }
        }
    }
}

fn bad(msg: impl Into<Cow<'static, str>>) -> Error {
    Error::Invalid(msg.into())
}

fn parse_header(data: &[u8]) -> Result<(Header, ByteOrder)> {
    if data.len() < HEADER_SIZE {
        return Err(bad("file too small to be a chunky file"));
    }
    if data[..4] != MAGIC {
        return Err(bad("not a chunky file (missing CHN2 signature)"));
    }
    let order = ByteOrder::from_bo_bytes([data[12], data[13]])
        .ok_or_else(|| bad("chunky header: bad byte-order marker"))?;
    let mut r = ByteReader::new(data, order);
    r.skip(4)?;
    let creator = ChunkTag(r.u32()?);
    let version = r.i16()?;
    let version_back = r.i16()?;
    r.skip(2)?;
    let osk = r.u16()?;
    let fp_mac = r.i32()?;
    let fp_index = r.i32()?;
    let cb_index = r.i32()?;
    let fp_map = r.i32()?;
    let cb_map = r.i32()?;

    // DVER::FReadable(kcvnCur = 5, kcvnMin = 1)
    if version < 1 || !(0..=VERSION_CUR).contains(&version_back) || version_back > version {
        return Err(Error::unsupported(format!(
            "chunky version {version} (back {version_back})"
        )));
    }
    let len = data.len() as i64;
    let (fp_mac, fp_index, cb_index, fp_map, cb_map) = (
        fp_mac as i64,
        fp_index as i64,
        cb_index as i64,
        fp_map as i64,
        cb_map as i64,
    );
    let hs = HEADER_SIZE as i64;
    if !(hs..=len).contains(&fp_mac)
        || !(hs..=fp_mac).contains(&fp_index)
        || !(1..=fp_mac - fp_index).contains(&cb_index)
        || fp_map != fp_index + cb_index
        || fp_map + cb_map != fp_mac
        || cb_map < 0
    {
        return Err(bad("chunky header: inconsistent index/map location"));
    }
    Ok((
        Header {
            creator,
            version,
            version_back,
            order,
            osk,
            file_end: fp_mac as u32,
            index_offset: fp_index as u32,
            index_size: cb_index as u32,
            map_offset: fp_map as u32,
            map_size: cb_map as u32,
            index_format: IndexFormat::Big,
            index_order: order,
        },
        order,
    ))
}

impl ChunkyFile {
    /// Read and parse a chunky file from disk.
    pub fn open(path: impl AsRef<std::path::Path>) -> Result<Self> {
        Self::from_bytes(std::fs::read(path)?)
    }

    /// Parse a chunky file held in memory.
    ///
    /// Structural problems (bad header, index out of bounds, malformed
    /// entries) are errors. Graph-level inconsistencies that Kauai would also
    /// reject (see [`ChunkyFile::validate`]) are reported as warnings.
    pub fn from_bytes(data: impl Into<Vec<u8>>) -> Result<Self> {
        Self::from_bytes_with_limits(data, &ParseLimits::default())
    }

    /// [`ChunkyFile::from_bytes`] with explicit resource limits.
    pub fn from_bytes_with_limits(data: impl Into<Vec<u8>>, limits: &ParseLimits) -> Result<Self> {
        let data = data.into();
        let (mut header, _) = parse_header(&data)?;
        let ix_start = header.index_offset as usize;
        let ix_end = ix_start + header.index_size as usize;
        let gg = Group::parse_gg(&data[ix_start..ix_end])
            .map_err(|e| bad(format!("chunky index: {e}")))?;
        let old_names = header.version < 3;
        let old_index = header.version < 4;
        header.index_order = gg.order;
        header.index_format = match gg.fixed_size {
            CRPBG_SIZE => IndexFormat::Big,
            CRPSM_SIZE if !old_index => IndexFormat::Small,
            n => return Err(bad(format!("chunky index: unsupported entry size {n}"))),
        };
        let order = gg.order;
        if gg.len() > limits.max_chunks {
            return Err(Error::too_large(format!(
                "chunky index: {} chunks exceed the limit of {}",
                gg.len(),
                limits.max_chunks
            )));
        }
        let mut kids_left = limits.max_total_kids;
        let mut warnings = Vec::new();
        let mut chunks = Vec::with_capacity(gg.len());
        let mut index_bv = Vec::with_capacity(gg.len());
        for i in 0..gg.len() {
            let e = gg
                .get(i)
                .ok_or_else(|| bad(format!("chunky index: entry {i} is free")))?;
            index_bv.push(gg.location(i).map_or(0, |(bv, _)| bv));
            let mut r = ByteReader::new(e.fixed, order);
            let tag = ChunkTag(r.u32()?);
            let number = ChunkNumber(r.u32()?);
            let offset = r.u32()?;
            let (size, ckid, ref_count, mut flags) = match header.index_format {
                IndexFormat::Big => {
                    let cb = r.i32()?;
                    let ckid = r.i32()?;
                    let ccrp_ref = r.i32()?;
                    let _rti = r.i32()?;
                    let flags = if old_index {
                        let b = r.array::<4>()?;
                        (if b[1] != 0 { ChunkFlags::LONER } else { 0 })
                            | (if b[2] != 0 { ChunkFlags::PACKED } else { 0 })
                    } else {
                        r.u32()?
                    };
                    if cb < 0 || ckid < 0 || ccrp_ref < 0 {
                        return Err(bad(format!("chunky index: entry {i} has negative fields")));
                    }
                    (cb as u32, ckid as usize, ccrp_ref as u32, flags)
                }
                IndexFormat::Small => {
                    let lu = r.u32()?;
                    let ckid = r.u16()? as usize;
                    let ccrp_ref = r.u16()? as u32;
                    (lu >> 8, ckid, ccrp_ref, lu & 0xFF)
                }
            };
            let kid_bytes = ckid
                .checked_mul(KID_SIZE)
                .filter(|&n| n <= e.var.len())
                .ok_or_else(|| bad(format!("chunky index: entry {i} claims {ckid} kids")))?;
            kids_left = kids_left.checked_sub(ckid).ok_or_else(|| {
                Error::too_large(format!(
                    "chunky index: more than {} child references",
                    limits.max_total_kids
                ))
            })?;
            let name_bytes = &e.var[kid_bytes..];
            if name_bytes.len() > MAX_NAME_BYTES {
                return Err(bad(format!("chunky index: entry {i} name too long")));
            }
            let mut kr = ByteReader::new(&e.var[..kid_bytes], order);
            let mut kids = Vec::with_capacity(ckid);
            for _ in 0..ckid {
                let tag = ChunkTag(kr.u32()?);
                let number = ChunkNumber(kr.u32()?);
                let chid = ChildId(kr.u32()?);
                kids.push(Kid {
                    id: ChunkId { tag, number },
                    chid,
                });
            }
            flags &= !(ChunkFlags::ON_EXTRA | ChunkFlags::MARK_T);
            let id = ChunkId { tag, number };
            if ref_count == 0 && flags & ChunkFlags::LONER == 0 {
                if header.index_format == IndexFormat::Small {
                    warnings.push(Warning::ParentlessNotLoner(id));
                }
                flags |= ChunkFlags::LONER;
            }
            let name = if name_bytes.is_empty() {
                None
            } else if old_names && name_bytes.len() > MAX_OLD_NAME_BYTES {
                // CFL::_FReadIndex: "just nuke the name"
                warnings.push(Warning::OldNameTooLong(id));
                None
            } else if old_names {
                let end = name_bytes
                    .iter()
                    .position(|&b| b == 0)
                    .unwrap_or(name_bytes.len());
                Some(stn::decode_single_byte(&name_bytes[..end], Osk::SbWin))
            } else {
                match stn::decode_stn(name_bytes) {
                    Ok((s, n)) if n == name_bytes.len() => Some(s.text),
                    Ok(_) => {
                        warnings.push(Warning::NameTrailingBytes(id));
                        None
                    }
                    Err(err) => {
                        warnings.push(Warning::BadName {
                            id,
                            reason: err.to_string(),
                        });
                        None
                    }
                }
            };
            let name = name.filter(|s| !s.is_empty());
            if size > 0 {
                let end = offset as u64 + size as u64;
                if end > data.len() as u64 {
                    warnings.push(Warning::DataPastEnd(id));
                } else if (offset as usize) < HEADER_SIZE || end > header.index_offset as u64 {
                    warnings.push(Warning::DataOutsideHeap(id));
                }
            }
            chunks.push(Chunk {
                id,
                offset,
                size,
                flags: ChunkFlags(flags),
                ref_count,
                name,
                kids,
            });
        }

        // Overlapping data (never written by Kauai) would let a small file
        // expand into far more output when every chunk is extracted.
        let mut spans: Vec<(u32, u32, usize)> = chunks
            .iter()
            .enumerate()
            .filter(|(_, c)| c.size > 0)
            .map(|(i, c)| (c.offset, c.size, i))
            .collect();
        spans.sort_unstable();
        let mut reach: Option<(u64, usize)> = None;
        for &(off, size, i) in &spans {
            if let Some((end, j)) = reach
                && (off as u64) < end
            {
                warnings.push(Warning::DataOverlap {
                    id: chunks[i].id,
                    other: chunks[j].id,
                });
            }
            let e = off as u64 + size as u64;
            if reach.is_none_or(|(end, _)| e > end) {
                reach = Some((e, i));
            }
        }

        let mut lookup = HashMap::with_capacity(chunks.len());
        for (i, c) in chunks.iter().enumerate() {
            // Keep the first of any duplicates (Kauai's binary search would
            // find an arbitrary one; first is at least deterministic).
            if lookup.try_insert_first(c.id, i) {
                warnings.push(Warning::DuplicateEntry(c.id));
            }
        }
        let mut parents = vec![Vec::new(); chunks.len()];
        for (pi, c) in chunks.iter().enumerate() {
            for k in &c.kids {
                match lookup.get(&k.id) {
                    Some(&ci) => parents[ci].push((pi, k.chid)),
                    None => warnings.push(Warning::MissingChild {
                        parent: c.id,
                        child: k.id,
                    }),
                }
            }
        }

        let mut free_map = Vec::new();
        if header.map_size > 0 {
            let s = header.map_offset as usize;
            let m = &data[s..s + header.map_size as usize];
            // Kauai ignores a bad free map ("it failed, but so what").
            if let Ok(gl) = List::parse_gl(m)
                && gl.entry_size == 8
            {
                for e in gl.iter().flatten() {
                    let mut r = ByteReader::new(e, gl.order);
                    if let (Ok(fp), Ok(cb)) = (r.u32(), r.u32()) {
                        free_map.push((fp, cb));
                    }
                }
            } else {
                warnings.push(Warning::FreeMapUnreadable);
            }
        }

        Ok(Self {
            data,
            header,
            chunks,
            lookup,
            parents,
            free_map,
            warnings,
            index_bv,
        })
    }

    /// Where index entry `i` (the chunk at `chunks()[i]`) is stored in the index group's data
    /// area. Kauai lays the area out in insertion order, so this preserves the order in which
    /// the chunks were created; [`crate::ChunkyWriter::from_file`] uses it to reproduce the
    /// original layout.
    pub fn index_entry_offset(&self, i: usize) -> Option<usize> {
        self.index_bv.get(i).copied()
    }

    /// The file header.
    pub fn header(&self) -> &Header {
        &self.header
    }

    /// The raw file bytes.
    pub fn bytes(&self) -> &[u8] {
        &self.data
    }

    /// All chunks in index order (sorted by tag, number in well-formed files).
    pub fn chunks(&self) -> &[Chunk] {
        &self.chunks
    }

    /// Number of chunks.
    pub fn len(&self) -> usize {
        self.chunks.len()
    }

    /// Whether the file has no chunks.
    pub fn is_empty(&self) -> bool {
        self.chunks.is_empty()
    }

    /// Non-fatal problems found while parsing.
    pub fn warnings(&self) -> &[Warning] {
        &self.warnings
    }

    /// The free map entries `(offset, size)` (unused heap ranges).
    pub fn free_map(&self) -> &[(u32, u32)] {
        &self.free_map
    }

    /// Look up a chunk.
    pub fn get(&self, tag: ChunkTag, number: impl Into<ChunkNumber>) -> Option<&Chunk> {
        self.get_id(ChunkId::new(tag, number))
    }

    /// Look up a chunk by id.
    pub fn get_id(&self, id: ChunkId) -> Option<&Chunk> {
        self.lookup.get(&id).map(|&i| &self.chunks[i])
    }

    /// Index of a chunk in [`ChunkyFile::chunks`].
    pub fn index_of(&self, id: ChunkId) -> Option<usize> {
        self.lookup.get(&id).copied()
    }

    /// Chunks with the given tag, in index order.
    pub fn chunks_with_tag(&self, tag: ChunkTag) -> impl Iterator<Item = &Chunk> {
        self.chunks.iter().filter(move |c| c.id.tag == tag)
    }

    /// The children of a chunk, resolved (missing children are skipped).
    pub fn children(&self, id: ChunkId) -> impl Iterator<Item = (&Chunk, ChildId)> {
        self.get_id(id)
            .map(|c| c.kids.as_slice())
            .unwrap_or(&[])
            .iter()
            .filter_map(|k| self.get_id(k.id).map(|c| (c, k.chid)))
    }

    /// The first child with the given child id and tag (`FGetKidChidCtg`).
    pub fn child_by_chid(&self, id: ChunkId, chid: ChildId, tag: ChunkTag) -> Option<&Chunk> {
        let c = self.get_id(id)?;
        let k = c.kids.iter().find(|k| k.chid == chid && k.id.tag == tag)?;
        self.get_id(k.id)
    }

    /// The parents of a chunk with the child id of each edge.
    pub fn parents(&self, id: ChunkId) -> impl Iterator<Item = (&Chunk, ChildId)> {
        self.lookup
            .get(&id)
            .map(|&i| self.parents[i].as_slice())
            .unwrap_or(&[])
            .iter()
            .map(|&(p, chid)| (&self.chunks[p], chid))
    }

    /// Chunks that have no parents (the roots of the chunk graph).
    pub fn roots(&self) -> impl Iterator<Item = &Chunk> {
        self.chunks
            .iter()
            .enumerate()
            .filter(|(i, _)| self.parents[*i].is_empty())
            .map(|(_, c)| c)
    }

    /// The chunk's bytes as stored in the file (still compressed if packed).
    pub fn raw_data(&self, chunk: &Chunk) -> Result<&[u8]> {
        if chunk.size == 0 {
            return Ok(&[]);
        }
        let start = chunk.offset as usize;
        start
            .checked_add(chunk.size as usize)
            .and_then(|end| self.data.get(start..end))
            .ok_or_else(|| bad(format!("{}: data out of range", chunk.id)))
    }

    /// The chunk's data, decompressed if it is packed.
    pub fn data(&self, chunk: &Chunk) -> Result<Cow<'_, [u8]>> {
        let raw = self.raw_data(chunk)?;
        if chunk.flags.packed() {
            codec::decompress(raw)
                .map(Cow::Owned)
                .map_err(|e| bad(format!("{}: {e}", chunk.id)))
        } else {
            Ok(Cow::Borrowed(raw))
        }
    }

    /// Look up a chunk and return its (decompressed) data.
    pub fn data_of(&self, tag: ChunkTag, number: impl Into<ChunkNumber>) -> Result<Cow<'_, [u8]>> {
        let id = ChunkId::new(tag, number);
        let c = self
            .get_id(id)
            .ok_or_else(|| Error::not_found(format!("chunk {id}")))?;
        self.data(c)
    }

    /// Check the chunk graph the way Kauai's `CFL::_TValidIndex` (and the
    /// debug `AssertValid`) would. Returns a list of problems; empty when
    /// the file is consistent. Includes the parse [`ChunkyFile::warnings`].
    pub fn validate(&self) -> Vec<Warning> {
        let mut issues = self.warnings.clone();
        for w in self.chunks.windows(2) {
            if w[0].id >= w[1].id {
                issues.push(Warning::IndexNotSorted(w[0].id, w[1].id));
            }
        }
        let mut total_refs = 0u64;
        let mut total_kids = 0u64;
        for (i, c) in self.chunks.iter().enumerate() {
            total_refs += c.ref_count as u64;
            total_kids += c.kids.len() as u64;
            if self.parents[i].len() as u64 != c.ref_count as u64 {
                issues.push(Warning::RefCountMismatch {
                    id: c.id,
                    stored: c.ref_count,
                    found: self.parents[i].len(),
                });
            }
            for w in c.kids.windows(2) {
                let key = |k: &Kid| (k.chid, k.id);
                if key(&w[0]) >= key(&w[1]) {
                    issues.push(Warning::KidsNotSorted(c.id));
                    break;
                }
            }
        }
        if total_refs != total_kids {
            issues.push(Warning::TotalRefMismatch {
                refs: total_refs,
                kids: total_kids,
            });
        }
        if let Some(c) = self.find_cycle() {
            issues.push(Warning::Cycle(c));
        }
        issues
    }

    /// Find a chunk that is part of a cycle, if any (iterative DFS).
    fn find_cycle(&self) -> Option<ChunkId> {
        let n = self.chunks.len();
        let mut state = vec![0u8; n]; // 0 new, 1 on stack, 2 done
        for root in 0..n {
            if state[root] != 0 {
                continue;
            }
            let mut stack = vec![(root, 0usize)];
            state[root] = 1;
            while let Some(&mut (node, ref mut next)) = stack.last_mut() {
                let kids = &self.chunks[node].kids;
                if *next < kids.len() {
                    let k = kids[*next];
                    *next += 1;
                    if let Some(&ci) = self.lookup.get(&k.id) {
                        match state[ci] {
                            0 => {
                                state[ci] = 1;
                                stack.push((ci, 0));
                            }
                            1 => return Some(self.chunks[ci].id),
                            _ => {}
                        }
                    }
                } else {
                    state[node] = 2;
                    stack.pop();
                }
            }
        }
        None
    }
}
