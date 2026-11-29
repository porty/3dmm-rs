//! Building chunky files (the on-disk result of `CFL::FSave`).
//!
//! The output mirrors what Kauai writes: a 128-byte `CFP` header (version
//! 5, back-compatible to 4), the chunk data laid out in index order, the
//! index as a `GG` of `CRPSM` entries (falling back to `CRPBG` when a chunk
//! is too big or has too many children/parents for the small format), and
//! no free map. Index entries are sorted by (tag, number) and children by
//! (chid, tag, number), which Kauai's binary searches rely on.

use std::collections::{BTreeMap, BTreeSet};

use mm_core::{ByteOrder, ByteWriter, ChildId, ChunkNumber, ChunkTag, Error, Result, stn};

use crate::codec::{self, Format};
use crate::file::{
    CRPBG_SIZE, CRPSM_SIZE, ChunkFlags, ChunkId, ChunkyFile, HEADER_SIZE, IndexFormat, MAGIC,
    VERSION_BACK, VERSION_CUR,
};
use crate::group;

/// Data for a new chunk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChunkData {
    /// Store these bytes uncompressed.
    Raw(Vec<u8>),
    /// Already-packed bytes (codec header + stream); stored as-is with the
    /// packed flag. The header is validated.
    Packed(Vec<u8>),
    /// Compress with the given format if that makes the data smaller
    /// (otherwise store uncompressed, as Kauai does).
    Compress(Vec<u8>, Format),
}

#[derive(Debug, Clone)]
struct Entry {
    data: Vec<u8>,
    packed: bool,
    loner: bool,
    forest: bool,
    name: Option<String>,
    kids: BTreeSet<(ChildId, ChunkId)>,
}

/// Builder for a chunky file.
///
/// ```
/// use mm_chunky::{ChunkyWriter, ChunkData, ChunkyFile};
/// use mm_core::ChunkTag;
/// let mut w = ChunkyWriter::new(ChunkTag::new(b"CHMP"));
/// let mvie = ChunkTag::new(b"MVIE");
/// let scen = ChunkTag::new(b"SCEN");
/// w.add(mvie, 0, ChunkData::Raw(b"movie".to_vec())).unwrap();
/// w.add(scen, 1, ChunkData::Raw(b"scene".to_vec())).unwrap();
/// w.set_name(mvie, 0, "My movie").unwrap();
/// w.add_child((mvie, 0), (scen, 1), 0).unwrap();
/// let f = ChunkyFile::from_bytes(w.finish().unwrap()).unwrap();
/// assert_eq!(f.children(f.get(mvie, 0).unwrap().id).count(), 1);
/// ```
#[derive(Debug, Clone)]
pub struct ChunkyWriter {
    creator: ChunkTag,
    order: ByteOrder,
    index_format: Option<IndexFormat>,
    chunks: BTreeMap<ChunkId, Entry>,
}

fn id_of(tag: ChunkTag, number: impl Into<ChunkNumber>) -> ChunkId {
    ChunkId::new(tag, number)
}

impl ChunkyWriter {
    /// A new, empty file created by `creator` (e.g. `CHMP` for 3DMM).
    pub fn new(creator: ChunkTag) -> Self {
        Self {
            creator,
            order: ByteOrder::Little,
            index_format: None,
            chunks: BTreeMap::new(),
        }
    }

    /// Write a big-endian file (as a Macintosh Kauai would). Default: little.
    pub fn set_byte_order(&mut self, order: ByteOrder) -> &mut Self {
        self.order = order;
        self
    }

    /// Force an index format. By default the small format is used whenever
    /// every chunk fits in it.
    pub fn set_index_format(&mut self, f: Option<IndexFormat>) -> &mut Self {
        self.index_format = f;
        self
    }

    /// Number of chunks added so far.
    pub fn len(&self) -> usize {
        self.chunks.len()
    }

    /// Whether no chunks were added.
    pub fn is_empty(&self) -> bool {
        self.chunks.is_empty()
    }

    /// Add a chunk. Fails if a chunk with this tag and number already exists.
    pub fn add(
        &mut self,
        tag: ChunkTag,
        number: impl Into<ChunkNumber>,
        data: ChunkData,
    ) -> Result<()> {
        let id = id_of(tag, number);
        if self.chunks.contains_key(&id) {
            return Err(Error::invalid(format!("duplicate chunk {id}")));
        }
        let (data, packed) = match data {
            ChunkData::Raw(d) => (d, false),
            ChunkData::Packed(d) => {
                let h = codec::parse_header(&d)?;
                if h.unpacked_len == 0 {
                    return Err(Error::invalid(format!("{id}: packed data with zero size")));
                }
                (d, true)
            }
            ChunkData::Compress(d, f) => match codec::compress(f, &d) {
                Some(c) => (c, true),
                None => (d, false),
            },
        };
        if data.len() > i32::MAX as usize {
            return Err(Error::too_large(format!("{id}: chunk data too large")));
        }
        self.chunks.insert(
            id,
            Entry {
                data,
                packed,
                loner: false,
                forest: false,
                name: None,
                kids: BTreeSet::new(),
            },
        );
        Ok(())
    }

    fn entry(&mut self, id: ChunkId) -> Result<&mut Entry> {
        self.chunks
            .get_mut(&id)
            .ok_or_else(|| Error::not_found(format!("chunk {id}")))
    }

    /// Set (or clear, with an empty string) a chunk's name.
    pub fn set_name(
        &mut self,
        tag: ChunkTag,
        number: impl Into<ChunkNumber>,
        name: &str,
    ) -> Result<()> {
        if !name.is_empty() {
            stn::encode_stn(name)?;
        }
        self.entry(id_of(tag, number))?.name = (!name.is_empty()).then(|| name.to_string());
        Ok(())
    }

    /// Mark a chunk as a loner (allowed to exist without parents). Chunks
    /// without parents are always written as loners.
    pub fn set_loner(
        &mut self,
        tag: ChunkTag,
        number: impl Into<ChunkNumber>,
        loner: bool,
    ) -> Result<()> {
        self.entry(id_of(tag, number))?.loner = loner;
        Ok(())
    }

    /// Set the `fcrpForest` flag (data is an embedded forest).
    pub fn set_forest(
        &mut self,
        tag: ChunkTag,
        number: impl Into<ChunkNumber>,
        forest: bool,
    ) -> Result<()> {
        self.entry(id_of(tag, number))?.forest = forest;
        Ok(())
    }

    /// Make `child` a child of `parent` with child id `chid`. Both chunks
    /// must already exist; adding the same edge twice is a no-op (as in
    /// `CFL::FAdoptChild`).
    pub fn add_child(
        &mut self,
        parent: (ChunkTag, impl Into<ChunkNumber>),
        child: (ChunkTag, impl Into<ChunkNumber>),
        chid: impl Into<ChildId>,
    ) -> Result<()> {
        let child = id_of(child.0, child.1);
        if !self.chunks.contains_key(&child) {
            return Err(Error::not_found(format!("child chunk {child}")));
        }
        let chid = chid.into();
        self.entry(id_of(parent.0, parent.1))?
            .kids
            .insert((chid, child));
        Ok(())
    }

    /// Copy every chunk of `file` exactly (packed data stays packed,
    /// names, flags and child links are preserved).
    pub fn from_file(file: &ChunkyFile) -> Result<Self> {
        let mut w = Self::new(file.header().creator);
        for c in file.chunks() {
            let raw = file.raw_data(c)?.to_vec();
            let data = if c.flags.packed() {
                ChunkData::Packed(raw)
            } else {
                ChunkData::Raw(raw)
            };
            w.add(c.id.tag, c.id.number, data)?;
            let e = w.entry(c.id)?;
            e.loner = c.flags.loner();
            e.forest = c.flags.forest();
            e.name = c.name.clone();
        }
        for c in file.chunks() {
            for k in &c.kids {
                w.add_child((c.id.tag, c.id.number), (k.id.tag, k.id.number), k.chid)?;
            }
        }
        Ok(w)
    }

    fn check_acyclic(&self, ids: &BTreeMap<ChunkId, usize>, kids: &[Vec<usize>]) -> Result<()> {
        let n = kids.len();
        let mut state = vec![0u8; n];
        for root in 0..n {
            if state[root] != 0 {
                continue;
            }
            state[root] = 1;
            let mut stack = vec![(root, 0usize)];
            while let Some(&mut (node, ref mut next)) = stack.last_mut() {
                if let Some(&k) = kids[node].get(*next) {
                    *next += 1;
                    match state[k] {
                        0 => {
                            state[k] = 1;
                            stack.push((k, 0));
                        }
                        1 => {
                            let id = ids.iter().find(|(_, i)| **i == k).map(|(id, _)| *id);
                            return Err(Error::invalid(format!(
                                "chunk graph has a cycle through {}",
                                id.map(|i| i.to_string()).unwrap_or_default()
                            )));
                        }
                        _ => {}
                    }
                } else {
                    state[node] = 2;
                    stack.pop();
                }
            }
        }
        Ok(())
    }

    /// Produce the file bytes.
    pub fn finish(&self) -> Result<Vec<u8>> {
        let ids: BTreeMap<ChunkId, usize> = self
            .chunks
            .keys()
            .enumerate()
            .map(|(i, k)| (*k, i))
            .collect();
        let entries: Vec<(&ChunkId, &Entry)> = self.chunks.iter().collect();
        let mut kid_idx = vec![Vec::new(); entries.len()];
        let mut ref_count = vec![0u64; entries.len()];
        for (i, (_, e)) in entries.iter().enumerate() {
            for (_, k) in &e.kids {
                let ki = *ids
                    .get(k)
                    .ok_or_else(|| Error::not_found(format!("child chunk {k}")))?;
                kid_idx[i].push(ki);
                ref_count[ki] += 1;
            }
        }
        self.check_acyclic(&ids, &kid_idx)?;

        let fits_small = entries.iter().zip(&ref_count).all(|((_, e), &r)| {
            e.data.len() <= 0x00FF_FFFF && e.kids.len() <= 0xFFFF && r <= 0xFFFF
        });
        let format = match self.index_format {
            Some(IndexFormat::Small) if !fits_small => {
                return Err(Error::too_large(
                    "a chunk does not fit the small index format",
                ));
            }
            Some(f) => f,
            None if fits_small => IndexFormat::Small,
            None => IndexFormat::Big,
        };
        if ref_count.iter().any(|&r| r > i32::MAX as u64) {
            return Err(Error::too_large("too many parents"));
        }

        // data heap
        let mut out = vec![0u8; HEADER_SIZE];
        let mut fps = Vec::with_capacity(entries.len());
        for (_, e) in &entries {
            if e.data.is_empty() {
                fps.push(0u32);
            } else {
                let fp = u32::try_from(out.len())
                    .ok()
                    .filter(|&f| f <= i32::MAX as u32)
                    .ok_or_else(|| Error::too_large("chunky file larger than 2 GiB"))?;
                fps.push(fp);
                out.extend_from_slice(&e.data);
            }
        }

        // index
        let o = self.order;
        let mut fixed = Vec::with_capacity(entries.len());
        let mut vars = Vec::with_capacity(entries.len());
        for (i, (id, e)) in entries.iter().enumerate() {
            let mut grfcrp = 0u32;
            let loner = e.loner || ref_count[i] == 0;
            grfcrp |= if loner { ChunkFlags::LONER } else { 0 };
            grfcrp |= if e.packed { ChunkFlags::PACKED } else { 0 };
            grfcrp |= if e.forest { ChunkFlags::FOREST } else { 0 };
            let mut f = ByteWriter::new(o);
            f.u32(id.tag.0).u32(id.number.0).u32(fps[i]);
            match format {
                IndexFormat::Small => {
                    f.u32((e.data.len() as u32) << 8 | grfcrp);
                    f.u16(e.kids.len() as u16).u16(ref_count[i] as u16);
                    debug_assert_eq!(f.len(), CRPSM_SIZE);
                }
                IndexFormat::Big => {
                    let ckid = i32::try_from(e.kids.len())
                        .map_err(|_| Error::too_large("too many children"))?;
                    f.i32(e.data.len() as i32)
                        .i32(ckid)
                        .i32(ref_count[i] as i32);
                    f.i32(0).u32(grfcrp);
                    debug_assert_eq!(f.len(), CRPBG_SIZE);
                }
            }
            fixed.push(f.into_vec());
            let mut v = ByteWriter::new(o);
            for (chid, k) in &e.kids {
                v.u32(k.tag.0).u32(k.number.0).u32(chid.0);
            }
            if let Some(name) = &e.name {
                v.bytes(&stn::encode_stn(name)?);
            }
            vars.push(v.into_vec());
        }
        let pairs: Vec<(&[u8], &[u8])> = fixed
            .iter()
            .zip(&vars)
            .map(|(f, v)| (f.as_slice(), v.as_slice()))
            .collect();
        let fixed_size = match format {
            IndexFormat::Small => CRPSM_SIZE,
            IndexFormat::Big => CRPBG_SIZE,
        };
        let index = group::write_gg(o, 0x0303, fixed_size, &pairs)?;
        let fp_index = out.len();
        out.extend_from_slice(&index);
        let fp_mac = out.len();
        if fp_mac > i32::MAX as usize {
            return Err(Error::too_large("chunky file larger than 2 GiB"));
        }

        // header
        let mut h = ByteWriter::new(o);
        h.bytes(&MAGIC).u32(self.creator.0);
        h.u16(VERSION_CUR as u16).u16(VERSION_BACK as u16);
        h.bytes(&o.bo_bytes()).u16(0x0303);
        h.u32(fp_mac as u32) // fpMac
            .u32(fp_index as u32) // fpIndex
            .u32(index.len() as u32) // cbIndex
            .u32(fp_mac as u32) // fpMap
            .u32(0); // cbMap
        let h = h.into_vec();
        out[..h.len()].copy_from_slice(&h);
        Ok(out)
    }
}
