//! An editable chunky file: load, change chunks and links, save.
//!
//! [`ChunkyDoc`] is the mutable counterpart of [`ChunkyFile`], modelled on the
//! editing half of Kauai's `CFL` (`kauai/SRC/CHUNK.CPP`): [`ChunkyDoc::add`]
//! picks a free chunk number like `CFL::FAdd`, [`ChunkyDoc::adopt_child`],
//! [`ChunkyDoc::delete_child`], [`ChunkyDoc::delete`] and
//! [`ChunkyDoc::move_chunk`] follow `FAdoptChild`, `DeleteChild`, `Delete` and
//! `Move`, including their reference-count driven cascades.
//!
//! Loading is tolerant: duplicate index entries and child references to
//! missing chunks are kept as they are and written back on save, so a file
//! with such damage survives a load/save cycle unchanged (see
//! [`ChunkyDoc::validate`] to find them). Saving preserves the order of the
//! data heap and the index layout of loaded chunks, so an unmodified
//! document saves (nearly) byte-identically; new chunks go at the end.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::sync::OnceLock;

use mm_core::{ByteOrder, ChildId, ChunkNumber, ChunkTag, Error, Result, stn};

use crate::codec;
use crate::file::{ChunkId, ChunkyFile, IndexFormat, Kid};
use crate::warning::Warning;
use crate::writer::{ChunkData, FileOptions, OutEntry, find_cycle, write_entries};

/// One chunk of a [`ChunkyDoc`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocChunk {
    data: Vec<u8>,
    packed: bool,
    /// `fcrpLoner`: the chunk may exist without a parent. Chunks without
    /// parents are always saved as loners.
    pub loner: bool,
    /// `fcrpForest`: the data is an embedded chunk forest.
    pub forest: bool,
    name: Option<String>,
    /// Child references in stored order. Edit them through [`ChunkyDoc`] to keep them sorted
    /// and acyclic; editing directly is allowed (they are saved as given).
    pub kids: Vec<Kid>,
    heap_rank: u64,
    index_rank: u64,
}

impl DocChunk {
    fn new(data: ChunkData, id: ChunkId) -> Result<Self> {
        let (data, packed) = stored(data, id)?;
        Ok(Self {
            data,
            packed,
            loner: false,
            forest: false,
            name: None,
            kids: Vec::new(),
            heap_rank: u64::MAX,
            index_rank: u64::MAX,
        })
    }

    /// The bytes as stored (compressed if [`DocChunk::packed`]).
    pub fn raw_data(&self) -> &[u8] {
        &self.data
    }

    /// Whether the stored bytes are compressed.
    pub fn packed(&self) -> bool {
        self.packed
    }

    /// The data, decompressed if packed.
    pub fn data(&self) -> Result<Cow<'_, [u8]>> {
        if self.packed {
            codec::decompress(&self.data).map(Cow::Owned)
        } else {
            Ok(Cow::Borrowed(&self.data))
        }
    }

    /// The chunk's name, if any.
    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }
}

fn stored(data: ChunkData, id: ChunkId) -> Result<(Vec<u8>, bool)> {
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
    Ok((data, packed))
}

fn sort_key(k: &Kid) -> (ChildId, ChunkId) {
    (k.chid, k.id)
}

/// An editable chunky file. See the [module docs](self).
///
/// ```
/// use mm_chunky::{ChunkData, ChunkyDoc, ChunkyFile};
/// use mm_core::ChunkTag;
/// let (mvie, scen) = (ChunkTag::new(b"MVIE"), ChunkTag::new(b"SCEN"));
/// let mut doc = ChunkyDoc::new(ChunkTag::new(b"CHMP"));
/// let m = doc.add(mvie, ChunkData::Raw(b"movie".to_vec())).unwrap();
/// let s = doc.add(scen, ChunkData::Raw(b"scene".to_vec())).unwrap();
/// doc.set_loner(m, true).unwrap();
/// doc.adopt_child(m, s, 0).unwrap();
/// doc.set_name(m, "My movie").unwrap();
/// let f = ChunkyFile::from_bytes(doc.to_bytes().unwrap()).unwrap();
/// assert_eq!(f.get_id(m).unwrap().name.as_deref(), Some("My movie"));
/// // deleting the movie deletes the scene it alone referenced
/// doc.delete(m).unwrap();
/// assert!(doc.is_empty());
/// ```
#[derive(Debug, Clone)]
pub struct ChunkyDoc {
    creator: ChunkTag,
    order: ByteOrder,
    index_format: Option<IndexFormat>,
    big_fallback: bool,
    chunks: BTreeMap<ChunkId, DocChunk>,
    /// Second and later index entries with an id already in `chunks`.
    duplicates: Vec<(ChunkId, DocChunk)>,
    /// Reverse index: references to each chunk from all entries (duplicates included),
    /// built on first use, kept up to date by the edge edits here and dropped by anything
    /// that may change `kids` wholesale (e.g. [`ChunkyDoc::get_mut`]).
    refs: OnceLock<HashMap<ChunkId, usize>>,
}

impl ChunkyDoc {
    /// A new, empty document created by `creator` (e.g. `CHMP` for 3DMM).
    pub fn new(creator: ChunkTag) -> Self {
        Self {
            creator,
            order: ByteOrder::Little,
            index_format: None,
            big_fallback: false,
            chunks: BTreeMap::new(),
            duplicates: Vec::new(),
            refs: OnceLock::new(),
        }
    }

    /// Forget the reverse index (after an edit it does not track).
    fn invalidate_refs(&mut self) {
        self.refs = OnceLock::new();
    }

    fn refs(&self) -> &HashMap<ChunkId, usize> {
        self.refs.get_or_init(|| {
            let mut refs: HashMap<ChunkId, usize> = HashMap::new();
            for (_, c) in self.all_entries() {
                for k in &c.kids {
                    *refs.entry(k.id).or_default() += 1;
                }
            }
            refs
        })
    }

    /// Adjust the reverse index, if built, for one added (`+1`) or removed edge.
    fn count_ref(&mut self, id: ChunkId, added: bool) {
        if let Some(refs) = self.refs.get_mut() {
            let r = refs.entry(id).or_default();
            *r = if added { *r + 1 } else { r.saturating_sub(1) };
        }
    }

    /// Load every chunk of `file`, keeping duplicates and dangling child references.
    pub fn from_file(file: &ChunkyFile) -> Self {
        let mut doc = Self::new(file.header().creator);
        doc.order = file.header().index_order;
        for (i, c) in file.chunks().iter().enumerate() {
            let chunk = DocChunk {
                data: file.raw_data(c).map(<[u8]>::to_vec).unwrap_or_default(),
                packed: c.flags.packed() && c.size > 0,
                loner: c.flags.loner(),
                forest: c.flags.forest(),
                name: c.name.clone(),
                kids: c.kids.clone(),
                heap_rank: c.offset as u64,
                index_rank: file.index_entry_offset(i).unwrap_or(usize::MAX) as u64,
            };
            match doc.chunks.entry(c.id) {
                std::collections::btree_map::Entry::Occupied(_) => {
                    doc.duplicates.push((c.id, chunk))
                }
                std::collections::btree_map::Entry::Vacant(v) => {
                    v.insert(chunk);
                }
            }
        }
        doc
    }

    /// Parse and load a chunky file held in memory.
    pub fn from_bytes(data: impl Into<Vec<u8>>) -> Result<Self> {
        Ok(Self::from_file(&ChunkyFile::from_bytes(data)?))
    }

    /// Read and load a chunky file from disk.
    pub fn open(path: impl AsRef<std::path::Path>) -> Result<Self> {
        Ok(Self::from_file(&ChunkyFile::open(path)?))
    }

    /// The creator tag written into the header.
    pub fn creator(&self) -> ChunkTag {
        self.creator
    }

    /// Change the creator tag.
    pub fn set_creator(&mut self, creator: ChunkTag) -> &mut Self {
        self.creator = creator;
        self
    }

    /// Byte order used when saving (that of the loaded file, else little endian).
    pub fn byte_order(&self) -> ByteOrder {
        self.order
    }

    /// Change the byte order used when saving.
    pub fn set_byte_order(&mut self, order: ByteOrder) -> &mut Self {
        self.order = order;
        self
    }

    /// Force an index format (default: small); see [`crate::ChunkyWriter::set_index_format`].
    pub fn set_index_format(&mut self, f: Option<IndexFormat>) -> &mut Self {
        self.index_format = f;
        self
    }

    /// Allow chunks the shipped game rejects; see
    /// [`crate::ChunkyWriter::set_big_index_fallback`].
    pub fn set_big_index_fallback(&mut self, allow: bool) -> &mut Self {
        self.big_fallback = allow;
        self
    }

    /// Number of distinct chunks (duplicates not counted).
    pub fn len(&self) -> usize {
        self.chunks.len()
    }

    /// Whether there are no chunks.
    pub fn is_empty(&self) -> bool {
        self.chunks.is_empty()
    }

    /// Whether a chunk exists.
    pub fn contains(&self, id: ChunkId) -> bool {
        self.chunks.contains_key(&id)
    }

    /// A chunk.
    pub fn get(&self, id: ChunkId) -> Option<&DocChunk> {
        self.chunks.get(&id)
    }

    /// A chunk, mutably (flags and kids can be edited directly).
    pub fn get_mut(&mut self, id: ChunkId) -> Option<&mut DocChunk> {
        self.invalidate_refs();
        self.chunks.get_mut(&id)
    }

    fn chunk_mut(&mut self, id: ChunkId) -> Result<&mut DocChunk> {
        self.chunks
            .get_mut(&id)
            .ok_or_else(|| Error::not_found(format!("chunk {id}")))
    }

    /// All chunks, sorted by id.
    pub fn iter(&self) -> impl Iterator<Item = (ChunkId, &DocChunk)> {
        self.chunks.iter().map(|(id, c)| (*id, c))
    }

    /// All chunk ids, sorted.
    pub fn ids(&self) -> impl Iterator<Item = ChunkId> + '_ {
        self.chunks.keys().copied()
    }

    /// Chunks with the given tag, by number.
    pub fn chunks_with_tag(&self, tag: ChunkTag) -> impl Iterator<Item = (ChunkId, &DocChunk)> {
        self.chunks
            .range(ChunkId::new(tag, 0)..=ChunkId::new(tag, u32::MAX))
            .map(|(id, c)| (*id, c))
    }

    /// Index entries that repeat an id (kept from a damaged file; saved after the first).
    pub fn duplicates(&self) -> &[(ChunkId, DocChunk)] {
        &self.duplicates
    }

    /// Drop the duplicate index entries.
    pub fn clear_duplicates(&mut self) {
        self.invalidate_refs();
        self.duplicates.clear();
    }

    /// The decompressed data of a chunk.
    pub fn data(&self, id: ChunkId) -> Result<Cow<'_, [u8]>> {
        self.get(id)
            .ok_or_else(|| Error::not_found(format!("chunk {id}")))?
            .data()
    }

    /// The lowest unused number for `tag` (`CFL::_GetUniqueCno`: 0 if free, else the first
    /// gap in the run 0, 1, 2, ...).
    pub fn free_number(&self, tag: ChunkTag) -> ChunkNumber {
        let mut next = 0u32;
        for (id, _) in self.chunks_with_tag(tag) {
            if id.number.0 != next {
                break;
            }
            next = next.wrapping_add(1);
        }
        ChunkNumber(next)
    }

    /// Add a chunk under the first free number for `tag` (`CFL::FAdd`). The new chunk has no
    /// parents and is not a loner: give it a parent, or [`ChunkyDoc::set_loner`].
    pub fn add(&mut self, tag: ChunkTag, data: ChunkData) -> Result<ChunkId> {
        let id = ChunkId::new(tag, self.free_number(tag));
        if self.chunks.contains_key(&id) {
            return Err(Error::too_large(format!("no free chunk number for {tag}")));
        }
        self.insert(id, data)?;
        Ok(id)
    }

    /// Add a chunk with a given id; fails if it exists (`CFL::FPutPv` on a new chunk).
    pub fn insert(&mut self, id: ChunkId, data: ChunkData) -> Result<()> {
        if self.chunks.contains_key(&id) {
            return Err(Error::invalid(format!("duplicate chunk {id}")));
        }
        let c = DocChunk::new(data, id)?;
        self.chunks.insert(id, c);
        Ok(())
    }

    /// Replace a chunk's data, keeping its name, flags and links (`CFL::FPut`).
    pub fn replace_data(&mut self, id: ChunkId, data: ChunkData) -> Result<()> {
        let (data, packed) = stored(data, id)?;
        let c = self.chunk_mut(id)?;
        c.data = data;
        c.packed = packed;
        // changed data goes to the end of the heap, as Kauai appends rewritten chunks
        c.heap_rank = u64::MAX;
        Ok(())
    }

    /// Set (or clear, with an empty string) a chunk's name (`CFL::FSetName`).
    pub fn set_name(&mut self, id: ChunkId, name: &str) -> Result<()> {
        if !name.is_empty() {
            stn::encode_stn(name)?;
        }
        let c = self.chunk_mut(id)?;
        c.name = (!name.is_empty()).then(|| name.to_string());
        Ok(())
    }

    /// Set or clear the loner flag. Unlike `CFL::SetLoner`, clearing it never deletes the
    /// chunk; [`ChunkyDoc::delete`] does that.
    pub fn set_loner(&mut self, id: ChunkId, loner: bool) -> Result<()> {
        self.chunk_mut(id)?.loner = loner;
        Ok(())
    }

    /// Set or clear the forest flag.
    pub fn set_forest(&mut self, id: ChunkId, forest: bool) -> Result<()> {
        self.chunk_mut(id)?.forest = forest;
        Ok(())
    }

    /// Number of references to `id` from other chunks (`ccrpRef`). Uses a reverse index,
    /// so repeated calls are cheap.
    pub fn parent_count(&self, id: ChunkId) -> usize {
        self.refs().get(&id).copied().unwrap_or(0)
    }

    /// The parents of a chunk with the child id of each edge.
    pub fn parents(&self, id: ChunkId) -> Vec<(ChunkId, ChildId)> {
        self.chunks
            .iter()
            .flat_map(|(pid, c)| {
                c.kids
                    .iter()
                    .filter(move |k| k.id == id)
                    .map(move |k| (*pid, k.chid))
            })
            .collect()
    }

    fn all_entries(&self) -> impl Iterator<Item = (ChunkId, &DocChunk)> {
        self.chunks
            .iter()
            .map(|(id, c)| (*id, c))
            .chain(self.duplicates.iter().map(|(id, c)| (*id, c)))
    }

    /// Whether `id` is `of` or reachable from it through child links.
    pub fn is_descendant(&self, id: ChunkId, of: ChunkId) -> bool {
        let mut seen = std::collections::HashSet::new();
        let mut todo = vec![of];
        while let Some(n) = todo.pop() {
            if n == id {
                return true;
            }
            if seen.insert(n)
                && let Some(c) = self.chunks.get(&n)
            {
                todo.extend(c.kids.iter().map(|k| k.id));
            }
        }
        false
    }

    /// Make `child` a child of `parent` with child id `chid` (`CFL::FAdoptChild`). Both must
    /// exist; adopting an existing edge again is a no-op; an edge that would close a cycle is
    /// refused. The edge is inserted in (chid, tag, number) order. Like Kauai's default
    /// (`fClearLoner = fTrue`), a new edge clears the child's loner flag, so deleting the
    /// parent later deletes the child with it; see
    /// [`adopt_child_keep_loner`](Self::adopt_child_keep_loner).
    pub fn adopt_child(
        &mut self,
        parent: ChunkId,
        child: ChunkId,
        chid: impl Into<ChildId>,
    ) -> Result<()> {
        self.adopt_child_with(parent, child, chid.into(), true)
    }

    /// [`adopt_child`](Self::adopt_child) with `fClearLoner = fFalse`: the child keeps its
    /// loner flag (it survives its parents' deletion).
    pub fn adopt_child_keep_loner(
        &mut self,
        parent: ChunkId,
        child: ChunkId,
        chid: impl Into<ChildId>,
    ) -> Result<()> {
        self.adopt_child_with(parent, child, chid.into(), false)
    }

    fn adopt_child_with(
        &mut self,
        parent: ChunkId,
        child: ChunkId,
        chid: ChildId,
        clear_loner: bool,
    ) -> Result<()> {
        let kid = Kid { id: child, chid };
        if !self.chunks.contains_key(&child) {
            return Err(Error::not_found(format!("child chunk {child}")));
        }
        let p = self
            .chunks
            .get(&parent)
            .ok_or_else(|| Error::not_found(format!("chunk {parent}")))?;
        if p.kids.contains(&kid) {
            return Ok(());
        }
        if self.is_descendant(parent, child) {
            return Err(Error::invalid(format!(
                "adopting {child} under {parent} would create a cycle"
            )));
        }
        let p = self.chunk_mut(parent)?;
        let at = p.kids.partition_point(|k| sort_key(k) < sort_key(&kid));
        p.kids.insert(at, kid);
        self.count_ref(child, true);
        if clear_loner {
            self.chunk_mut(child)?.loner = false;
        }
        Ok(())
    }

    /// Remove the edge `parent → child (chid)` only; returns whether it existed. The child
    /// stays even if nothing references it any more (see [`ChunkyDoc::delete_child`]).
    pub fn remove_kid(
        &mut self,
        parent: ChunkId,
        child: ChunkId,
        chid: impl Into<ChildId>,
    ) -> bool {
        let kid = Kid {
            id: child,
            chid: chid.into(),
        };
        let removed = match self.chunks.get_mut(&parent) {
            Some(p) => match p.kids.iter().position(|k| *k == kid) {
                Some(i) => {
                    p.kids.remove(i);
                    true
                }
                None => false,
            },
            None => false,
        };
        if removed {
            self.count_ref(child, false);
        }
        removed
    }

    /// Remove the edge `parent → child (chid)` and, if the child is then unreferenced and not
    /// a loner, delete it and the subtree only it kept alive (`CFL::DeleteChild`).
    pub fn delete_child(
        &mut self,
        parent: ChunkId,
        child: ChunkId,
        chid: impl Into<ChildId>,
    ) -> Result<()> {
        if !self.remove_kid(parent, child, chid) {
            return Err(Error::not_found(format!(
                "{child} is not a child of {parent}"
            )));
        }
        if self.parent_count(child) == 0 && self.chunks.get(&child).is_some_and(|c| !c.loner) {
            self.cascade_delete(child);
        }
        Ok(())
    }

    /// Delete a chunk the way `CFL::Delete` does: clear its loner flag; if it still has
    /// parents nothing else happens. Otherwise it is removed, and so is every descendant whose
    /// last reference that removes, unless it is a loner.
    pub fn delete(&mut self, id: ChunkId) -> Result<()> {
        let c = self.chunk_mut(id)?;
        c.loner = false;
        if self.parent_count(id) == 0 {
            self.cascade_delete(id);
        }
        Ok(())
    }

    fn cascade_delete(&mut self, root: ChunkId) {
        let mut refs = self.refs().clone();
        let mut todo = vec![root];
        while let Some(id) = todo.pop() {
            let Some(c) = self.chunks.remove(&id) else {
                continue;
            };
            for k in c.kids {
                let r = refs.entry(k.id).or_default();
                *r = r.saturating_sub(1);
                if *r == 0 && self.chunks.get(&k.id).is_some_and(|c| !c.loner) {
                    todo.push(k.id);
                }
            }
        }
        // `refs` now counts what is left.
        self.refs = OnceLock::from(refs);
    }

    /// Remove a chunk outright, any duplicate entries with its id, and every reference to it
    /// (from duplicate entries too); returns it. No cascade.
    pub fn remove(&mut self, id: ChunkId) -> Option<DocChunk> {
        let c = self.chunks.remove(&id)?;
        self.invalidate_refs();
        self.duplicates.retain(|(d, _)| *d != id);
        let all = self
            .chunks
            .values_mut()
            .chain(self.duplicates.iter_mut().map(|(_, c)| c));
        for p in all {
            p.kids.retain(|k| k.id != id);
        }
        Some(c)
    }

    /// Give a chunk a new id, updating every reference to it (`CFL::Move`). Fails if `to`
    /// exists.
    pub fn move_chunk(&mut self, from: ChunkId, to: ChunkId) -> Result<()> {
        if from == to {
            return Ok(());
        }
        if self.chunks.contains_key(&to) {
            return Err(Error::invalid(format!("chunk {to} already exists")));
        }
        let c = self
            .chunks
            .remove(&from)
            .ok_or_else(|| Error::not_found(format!("chunk {from}")))?;
        self.chunks.insert(to, c);
        self.invalidate_refs();
        // Duplicate entries of the chunk move with it.
        for (d, _) in &mut self.duplicates {
            if *d == from {
                *d = to;
            }
        }
        let all = self
            .chunks
            .values_mut()
            .chain(self.duplicates.iter_mut().map(|(_, c)| c));
        for p in all {
            if p.kids.iter().any(|k| k.id == from) {
                for k in &mut p.kids {
                    if k.id == from {
                        k.id = to;
                    }
                }
                p.kids.sort_by_key(sort_key);
            }
        }
        Ok(())
    }

    /// Change the child id of an edge (`CFL::ChangeChid`).
    pub fn change_chid(
        &mut self,
        parent: ChunkId,
        child: ChunkId,
        old: impl Into<ChildId>,
        new: impl Into<ChildId>,
    ) -> Result<()> {
        let (old, new) = (old.into(), new.into());
        let p = self.chunk_mut(parent)?;
        if p.kids.contains(&Kid {
            id: child,
            chid: new,
        }) {
            return Err(Error::invalid(format!(
                "{child} #{} is already a child",
                new.0
            )));
        }
        let k = p
            .kids
            .iter_mut()
            .find(|k| k.id == child && k.chid == old)
            .ok_or_else(|| Error::not_found(format!("{child} is not a child of {parent}")))?;
        k.chid = new;
        p.kids.sort_by_key(sort_key);
        Ok(())
    }

    /// Lay the file out as `CFL::FSave` does when it copies a file to a new one: the data
    /// heap in index order with no gaps (so no free map), and the index's data area in the
    /// order of `index_data_order`. Kauai's index is a GG whose data area keeps the order
    /// in which the entries were created (`GG::FInsert` appends), across sessions; chunks
    /// not listed keep their current relative order after the listed ones. Takes effect in
    /// [`ChunkyDoc::to_bytes`]; later edits rank changed data last again.
    pub fn set_compact_layout(&mut self, index_data_order: &[ChunkId]) {
        let listed: HashMap<ChunkId, u64> = index_data_order
            .iter()
            .enumerate()
            .map(|(i, id)| (*id, i as u64))
            .collect();
        let base = listed.len() as u64;
        let mut rest: Vec<(u64, ChunkId)> = self
            .chunks
            .iter()
            .filter(|(id, _)| !listed.contains_key(id))
            .map(|(id, c)| (c.index_rank, *id))
            .collect();
        rest.sort();
        let rest: HashMap<ChunkId, u64> = rest
            .into_iter()
            .enumerate()
            .map(|(i, (_, id))| (id, base + i as u64))
            .collect();
        for (id, c) in &mut self.chunks {
            c.heap_rank = u64::MAX;
            c.index_rank = listed
                .get(id)
                .or_else(|| rest.get(id))
                .copied()
                .unwrap_or(u64::MAX);
        }
        for (_, c) in &mut self.duplicates {
            c.heap_rank = u64::MAX;
        }
    }

    /// Problems Kauai would object to: duplicate entries, dangling child references,
    /// unsorted or repeated children, and cycles.
    pub fn validate(&self) -> Vec<Warning> {
        let mut out: Vec<Warning> = self
            .duplicates
            .iter()
            .map(|(id, _)| Warning::DuplicateEntry(*id))
            .collect();
        for (id, c) in &self.chunks {
            for k in &c.kids {
                if !self.chunks.contains_key(&k.id) {
                    out.push(Warning::MissingChild {
                        parent: *id,
                        child: k.id,
                    });
                }
            }
            if c.kids
                .windows(2)
                .any(|w| sort_key(&w[0]) >= sort_key(&w[1]))
            {
                out.push(Warning::KidsNotSorted(*id));
            }
        }
        let index: HashMap<ChunkId, usize> = self
            .chunks
            .keys()
            .enumerate()
            .map(|(i, id)| (*id, i))
            .collect();
        let graph: Vec<Vec<usize>> = self
            .chunks
            .values()
            .map(|c| {
                c.kids
                    .iter()
                    .filter_map(|k| index.get(&k.id).copied())
                    .collect()
            })
            .collect();
        if let Some(i) = find_cycle(&graph) {
            out.push(Warning::Cycle(
                *self.chunks.keys().nth(i).expect("in range"),
            ));
        }
        out
    }

    /// Serialize. Damage kept from loading (duplicates, dangling references) is written back
    /// as is; nothing is checked except the size limits of the format.
    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        let mut entries: Vec<OutEntry<'_>> = self
            .chunks
            .iter()
            .map(|(id, c)| out_entry(*id, c))
            .collect();
        if !self.duplicates.is_empty() {
            // each duplicate right after the entries with the same id, in load order
            for (id, c) in &self.duplicates {
                let at = entries.partition_point(|e| e.id <= *id);
                entries.insert(at, out_entry(*id, c));
            }
        }
        write_entries(
            &FileOptions {
                creator: self.creator,
                order: self.order,
                index_format: self.index_format,
                big_fallback: self.big_fallback,
            },
            &entries,
        )
    }

    /// Serialize and write to `path` atomically: the bytes go to a new temporary file next
    /// to it, which then replaces `path` (a failure leaves `path` as it was).
    pub fn save(&self, path: impl AsRef<std::path::Path>) -> Result<()> {
        save_atomic(path.as_ref(), &self.to_bytes()?)
    }
}

/// Write `bytes` to `path` through a uniquely named temporary file in the same directory
/// (created exclusively, so an existing file or symlink there is never written through,
/// and concurrent writers never share one), synced, then renamed over `path`. A failure
/// leaves `path` as it was and removes the temporary file.
///
/// * If `path` is a symbolic link, the file it leads to is replaced (the link stays); a
///   link to nowhere is refused.
/// * A read-only file is refused (an error of kind `PermissionDenied`), although the
///   rename could replace it: read-only says "don't change this".
/// * The replaced file's permission bits are kept (on Unix): the temporary file is
///   created readable by its owner only (0600) and given them once written, so the
///   bytes are never readable by more people than the old file was. A new file gets the
///   usual default (0666 less the umask).
/// * The result is a new file: its owner and group are the saving user's (the old
///   file's are not kept, nor are ACLs or extended attributes), and other hard links to
///   the old file keep the old contents.
/// * Long names: the temporary name is the target's (shortened to fit the 255-byte name
///   limit) with a short suffix, or, if the file system refuses it, a short name of its
///   own.
///
/// The directory is synced after the rename so the new name survives a crash.
pub fn save_atomic(path: &std::path::Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write as _;
    let resolved;
    let path = match std::fs::symlink_metadata(path) {
        Ok(m) if m.file_type().is_symlink() => {
            resolved = std::fs::canonicalize(path).map_err(|e| {
                Error::invalid(format!(
                    "{} is a link to a file that can't be reached ({e})",
                    path.display()
                ))
            })?;
            resolved.as_path()
        }
        _ => path,
    };
    // The permissions of the file replaced.
    let perms = std::fs::metadata(path).ok().map(|m| m.permissions());
    // (WASI has no permission bits: every file reads as read-only there.)
    if !cfg!(target_os = "wasi") && perms.as_ref().is_some_and(|p| p.readonly()) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            format!(
                "{} is read-only: not replaced (make it writable or save under another name)",
                path.display()
            ),
        )
        .into());
    }
    let dir = match path.parent() {
        Some(d) if !d.as_os_str().is_empty() => d.to_path_buf(),
        _ => std::path::PathBuf::from("."),
    };
    let name = path
        .file_name()
        .ok_or_else(|| Error::invalid(format!("{}: not a file name", path.display())))?
        .to_string_lossy()
        .into_owned();
    let (tmp, mut f) = create_temp(&dir, &name, perms.is_some())?;
    let res = f
        .write_all(bytes)
        .and_then(|()| keep_permissions(&f, perms.as_ref()))
        .and_then(|()| f.sync_all())
        .and_then(|()| {
            // Closed before the rename (Windows refuses to rename open files). On
            // wasm32-unknown-unknown `File` is an uninhabited stub without `Drop`.
            #[allow(clippy::drop_non_drop)]
            drop(f);
            std::fs::rename(&tmp, path)
        });
    if let Err(e) = res {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.into());
    }
    // The rename is durable once the directory is (best effort: not every file system
    // can sync a directory).
    #[cfg(unix)]
    if let Ok(d) = std::fs::File::open(&dir) {
        let _ = d.sync_all();
    }
    Ok(())
}

/// The longest file name most file systems take, in bytes.
const NAME_MAX: usize = 255;

/// A temporary name for saving `name`: `.NAME.PID-SEQ.tmp`, with `NAME` shortened (at a
/// character boundary) so the whole fits [`NAME_MAX`] bytes; with `short`, `.mm-PID-SEQ.tmp`.
fn temp_name(name: &str, pid: u32, seq: u64, short: bool) -> String {
    let suffix = format!(".{pid:x}-{seq:x}.tmp");
    if short {
        return format!(".mm{suffix}");
    }
    let mut end = name.len().min(NAME_MAX - 1 - suffix.len());
    while !name.is_char_boundary(end) {
        end -= 1;
    }
    format!(".{}{suffix}", &name[..end])
}

/// Create a new temporary file in `dir` for saving `name` (never an existing one); when
/// it will replace a file (`replacing`), readable by its owner only until its
/// permissions are set.
fn create_temp(
    dir: &std::path::Path,
    name: &str,
    replacing: bool,
) -> std::io::Result<(std::path::PathBuf, std::fs::File)> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    // No process ids on wasm (and no files either on wasm32-unknown-unknown).
    let pid = if cfg!(target_arch = "wasm32") {
        0
    } else {
        std::process::id()
    };
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    if replacing {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.mode(0o600);
    }
    #[cfg(not(unix))]
    let _ = replacing;
    let (mut attempt, mut short) = (0, false);
    loop {
        let tmp = dir.join(temp_name(
            name,
            pid,
            SEQ.fetch_add(1, Ordering::Relaxed),
            short,
        ));
        match opts.open(&tmp) {
            Ok(f) => return Ok((tmp, f)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && attempt < 100 => {
                attempt += 1;
            }
            // A name the file system can't take (shorter limits than 255 bytes): the
            // short name.
            Err(e)
                if !short
                    && matches!(
                        e.kind(),
                        std::io::ErrorKind::InvalidFilename | std::io::ErrorKind::InvalidInput
                    ) =>
            {
                short = true;
            }
            Err(e) => return Err(e),
        }
    }
}

/// Give the new file the permissions of the one it replaces (on Unix; elsewhere the
/// rename keeps what matters).
fn keep_permissions(f: &std::fs::File, p: Option<&std::fs::Permissions>) -> std::io::Result<()> {
    #[cfg(unix)]
    if let Some(p) = p {
        return f.set_permissions(p.clone());
    }
    #[cfg(not(unix))]
    let _ = (f, p);
    Ok(())
}

fn out_entry(id: ChunkId, c: &DocChunk) -> OutEntry<'_> {
    OutEntry {
        id,
        data: &c.data,
        packed: c.packed,
        loner: c.loner,
        forest: c.forest,
        name: c.name.as_deref(),
        kids: &c.kids,
        heap_rank: c.heap_rank,
        index_rank: c.index_rank,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MVIE: ChunkTag = ChunkTag::new(b"MVIE");
    const SCEN: ChunkTag = ChunkTag::new(b"SCEN");
    const GST: ChunkTag = ChunkTag::new(b"GST ");

    fn raw(b: &[u8]) -> ChunkData {
        ChunkData::Raw(b.to_vec())
    }

    #[test]
    fn free_numbers_like_cfl_fadd() {
        let mut d = ChunkyDoc::new(ChunkTag::new(b"TEST"));
        assert_eq!(d.add(SCEN, raw(b"a")).unwrap(), ChunkId::new(SCEN, 0));
        assert_eq!(d.add(SCEN, raw(b"b")).unwrap(), ChunkId::new(SCEN, 1));
        d.insert(ChunkId::new(SCEN, 3), raw(b"d")).unwrap();
        assert_eq!(d.add(SCEN, raw(b"c")).unwrap(), ChunkId::new(SCEN, 2));
        assert_eq!(d.free_number(SCEN), ChunkNumber(4));
        assert_eq!(d.free_number(MVIE), ChunkNumber(0));
        assert!(d.insert(ChunkId::new(SCEN, 3), raw(b"x")).is_err());
    }

    #[test]
    fn compact_layout_is_index_order_with_index_data_in_given_order() {
        let mut d = ChunkyDoc::new(ChunkTag::new(b"TEST"));
        let s1 = d.add(SCEN, raw(b"one")).unwrap();
        let g = d.add(GST, raw(b"gst")).unwrap();
        let s0 = ChunkId::new(SCEN, 0);
        d.move_chunk(s1, ChunkId::new(SCEN, 1)).unwrap();
        let s1 = ChunkId::new(SCEN, 1);
        d.insert(s0, raw(b"zero")).unwrap();
        d.set_name(s0, "first").unwrap();
        d.replace_data(g, raw(b"GST!")).unwrap(); // would go last in the heap
        d.set_compact_layout(&[s1, s0]);
        let f = ChunkyFile::from_bytes(d.to_bytes().unwrap()).unwrap();
        assert!(f.free_map().is_empty());
        // index: GST, SCEN 0, SCEN 1; data heap in that order, without gaps
        let offsets: Vec<u32> = f.chunks().iter().map(|c| c.offset).collect();
        assert!(offsets.windows(2).all(|w| w[0] < w[1]), "{offsets:?}");
        assert_eq!(f.chunks()[0].offset, 128);
        // index data area: SCEN 1, SCEN 0, then the unlisted GST
        let mut by_data: Vec<(usize, ChunkId)> = (0..3)
            .map(|i| (f.index_entry_offset(i).unwrap(), f.chunks()[i].id))
            .collect();
        by_data.sort();
        assert_eq!(by_data.iter().map(|x| x.1).collect::<Vec<_>>(), [s1, s0, g]);
    }

    #[test]
    fn links_and_cascading_delete() {
        let mut d = ChunkyDoc::new(ChunkTag::new(b"TEST"));
        let m = d.add(MVIE, raw(b"m")).unwrap();
        let s0 = d.add(SCEN, raw(b"s0")).unwrap();
        let s1 = d.add(SCEN, raw(b"s1")).unwrap();
        let g = d.add(GST, raw(b"g")).unwrap();
        d.set_loner(m, true).unwrap();
        d.adopt_child(m, s1, 1).unwrap();
        d.adopt_child(m, s0, 0).unwrap();
        d.adopt_child(m, s0, 0).unwrap(); // no-op
        d.adopt_child(s0, g, 0).unwrap();
        d.adopt_child(s1, g, 0).unwrap();
        assert_eq!(
            d.get(m)
                .unwrap()
                .kids
                .iter()
                .map(|k| k.id)
                .collect::<Vec<_>>(),
            [s0, s1]
        );
        assert!(d.adopt_child(g, m, 0).is_err(), "cycle");
        assert!(d.adopt_child(m, ChunkId::new(SCEN, 9), 0).is_err());
        assert_eq!(d.parent_count(g), 2);
        assert!(d.validate().is_empty(), "{:?}", d.validate());

        // removing s0's edge deletes s0 but not the GST that s1 still references
        d.delete_child(m, s0, 0).unwrap();
        assert!(!d.contains(s0) && d.contains(g));
        assert_eq!(d.parent_count(g), 1);
        // deleting the root takes everything it alone kept
        d.delete(m).unwrap();
        assert!(d.is_empty(), "{:?}", d.ids().collect::<Vec<_>>());
    }

    #[test]
    fn delete_keeps_loners_and_referenced_chunks() {
        let mut d = ChunkyDoc::new(ChunkTag::new(b"TEST"));
        let m = d.add(MVIE, raw(b"m")).unwrap();
        let s = d.add(SCEN, raw(b"s")).unwrap();
        d.adopt_child(m, s, 0).unwrap();
        d.set_loner(s, true).unwrap();
        // s has a parent: delete only clears its loner flag
        d.delete(s).unwrap();
        assert!(d.contains(s) && !d.get(s).unwrap().loner);
        d.set_loner(s, true).unwrap();
        d.delete(m).unwrap();
        assert!(!d.contains(m) && d.contains(s), "loner child survives");
    }

    #[test]
    fn move_and_change_chid_update_references() {
        let mut d = ChunkyDoc::new(ChunkTag::new(b"TEST"));
        let m = d.add(MVIE, raw(b"m")).unwrap();
        let a = d.add(SCEN, raw(b"a")).unwrap();
        let b = d.add(SCEN, raw(b"b")).unwrap();
        d.adopt_child(m, a, 0).unwrap();
        d.adopt_child(m, b, 0).unwrap();
        let z = ChunkId::new(SCEN, 50);
        d.move_chunk(a, z).unwrap();
        assert!(!d.contains(a) && d.contains(z));
        assert_eq!(
            d.get(m)
                .unwrap()
                .kids
                .iter()
                .map(|k| k.id)
                .collect::<Vec<_>>(),
            [b, z]
        );
        assert!(d.move_chunk(b, z).is_err());
        d.change_chid(m, z, 0, 7).unwrap();
        assert_eq!(d.parents(z), [(m, ChildId(7))]);
        assert!(d.change_chid(m, b, 0, 0).is_err());
        assert!(d.validate().is_empty());
    }

    #[test]
    fn save_roundtrip_with_names_and_data() {
        let mut d = ChunkyDoc::new(ChunkTag::new(b"CHMP"));
        let m = d.add(MVIE, raw(b"movie")).unwrap();
        d.set_loner(m, true).unwrap();
        d.set_name(m, "Caf\u{e9}").unwrap();
        let s = d
            .add(
                SCEN,
                ChunkData::Compress(vec![3; 4000], codec::Format::Kcd2),
            )
            .unwrap();
        d.adopt_child(m, s, 2).unwrap();
        let f = ChunkyFile::from_bytes(d.to_bytes().unwrap()).unwrap();
        assert!(f.validate().is_empty(), "{:?}", f.validate());
        assert_eq!(&*f.data_of(SCEN, 0).unwrap(), &[3u8; 4000][..]);
        let back = ChunkyDoc::from_file(&f);
        assert_eq!(back.get(m).unwrap().name(), Some("Caf\u{e9}"));
        assert_eq!(&*back.data(s).unwrap(), &[3u8; 4000][..]);
        d.replace_data(s, raw(b"new")).unwrap();
        assert_eq!(&*d.data(s).unwrap(), b"new");
        assert!(!d.get(s).unwrap().packed());
    }

    #[test]
    fn tolerant_load_keeps_dangling_kids_and_duplicates() {
        // hand-build: MVIE 0 -> SCEN 9 (missing); MVIE 0 twice
        let mut d = ChunkyDoc::new(ChunkTag::new(b"TEST"));
        let m = d.add(MVIE, raw(b"m")).unwrap();
        d.get_mut(m).unwrap().kids.push(Kid {
            id: ChunkId::new(SCEN, 9),
            chid: ChildId(0),
        });
        let mut dup = d.get(m).unwrap().clone();
        dup.data = b"second".to_vec();
        d.duplicates.push((m, dup));
        let bytes = d.to_bytes().unwrap();
        let f = ChunkyFile::from_bytes(bytes.clone()).unwrap();
        assert_eq!(f.len(), 2);
        assert!(f.warnings().contains(&Warning::DuplicateEntry(m)));
        let e = d.validate();
        assert!(e.contains(&Warning::DuplicateEntry(m)));
        assert!(e.contains(&Warning::MissingChild {
            parent: m,
            child: ChunkId::new(SCEN, 9)
        }));
        // load/save cycle keeps both
        let again = ChunkyDoc::from_file(&f);
        assert_eq!(again.duplicates().len(), 1);
        assert_eq!(again.get(m).unwrap().kids.len(), 1);
        assert_eq!(again.to_bytes().unwrap(), bytes);
    }

    #[test]
    fn adoption_clears_the_loner_flag_unless_asked_not_to() {
        let mut d = ChunkyDoc::new(ChunkTag::new(b"TEST"));
        let m = d.add(MVIE, raw(b"m")).unwrap();
        let a = d.add(SCEN, raw(b"a")).unwrap();
        let b = d.add(SCEN, raw(b"b")).unwrap();
        for id in [m, a, b] {
            d.set_loner(id, true).unwrap();
        }
        d.adopt_child(m, a, 0).unwrap();
        d.adopt_child_keep_loner(m, b, 1).unwrap();
        assert!(!d.get(a).unwrap().loner);
        assert!(d.get(b).unwrap().loner);
        // Re-adopting an existing edge changes nothing (CFL::FAdoptChild returns early).
        d.set_loner(a, true).unwrap();
        d.adopt_child(m, a, 0).unwrap();
        assert!(d.get(a).unwrap().loner);
        d.set_loner(a, false).unwrap();
        // Deleting the parent takes the adopted child, keeps the loner.
        d.delete(m).unwrap();
        assert!(!d.contains(a) && d.contains(b));
    }

    #[test]
    fn remove_and_move_update_duplicate_entries() {
        let mut d = ChunkyDoc::new(ChunkTag::new(b"TEST"));
        let m = d.add(MVIE, raw(b"m")).unwrap();
        let s = d.add(SCEN, raw(b"s")).unwrap();
        let t = d.add(SCEN, raw(b"t")).unwrap();
        d.set_loner(m, true).unwrap();
        d.adopt_child(m, s, 0).unwrap();
        d.adopt_child(m, t, 1).unwrap();
        let dup = d.get(m).unwrap().clone();
        d.duplicates.push((m, dup));
        d.invalidate_refs();
        assert_eq!(d.parent_count(s), 2);
        let z = ChunkId::new(SCEN, 40);
        d.move_chunk(s, z).unwrap();
        assert_eq!(d.parent_count(s), 0);
        assert_eq!(d.parent_count(z), 2);
        assert!(d.duplicates()[0].1.kids.iter().any(|k| k.id == z));
        d.remove(t);
        assert!(d.duplicates()[0].1.kids.iter().all(|k| k.id != t));
        assert_eq!(d.parent_count(t), 0);
        // A removed chunk's duplicate entries go too (they would come back on reload).
        d.remove(m);
        assert!(d.duplicates().is_empty());
        assert_eq!(d.parent_count(z), 0);
        assert!(d.validate().is_empty(), "{:?}", d.validate());
    }

    #[test]
    fn parent_counts_follow_edits() {
        let mut d = ChunkyDoc::new(ChunkTag::new(b"TEST"));
        let m = d.add(MVIE, raw(b"m")).unwrap();
        d.set_loner(m, true).unwrap();
        let kids: Vec<ChunkId> = (0..2000).map(|_| d.add(SCEN, raw(b"s")).unwrap()).collect();
        let g = d.add(GST, raw(b"g")).unwrap();
        for (i, &k) in kids.iter().enumerate() {
            d.adopt_child(m, k, i as u32).unwrap();
            d.adopt_child(k, g, 0).unwrap();
            assert_eq!(d.parent_count(g), i + 1);
        }
        for (i, &k) in kids.iter().enumerate() {
            d.delete_child(m, k, i as u32).unwrap();
            assert_eq!(d.parent_count(g), kids.len() - i - 1);
        }
        assert!(!d.contains(g));
        // Direct edits through get_mut are seen too.
        let a = d.add(SCEN, raw(b"a")).unwrap();
        d.get_mut(m).unwrap().kids.push(Kid {
            id: a,
            chid: ChildId(0),
        });
        assert_eq!(d.parent_count(a), 1);
    }

    #[test]
    fn save_is_atomic_and_leaves_no_temporary_files() {
        // WASI has neither `temp_dir` nor process ids (both panic); the runner maps /tmp.
        let dir = if cfg!(target_os = "wasi") {
            std::path::PathBuf::from("/tmp/mm-chunky-save")
        } else {
            std::env::temp_dir().join(format!("mm-chunky-save-{}", std::process::id()))
        };
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("out.chk");
        std::fs::write(&path, b"old").unwrap();
        let mut d = ChunkyDoc::new(ChunkTag::new(b"TEST"));
        let m = d.add(MVIE, raw(b"m")).unwrap();
        d.set_loner(m, true).unwrap();
        d.save(&path).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), d.to_bytes().unwrap());
        let names: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert_eq!(names, [std::ffi::OsString::from("out.chk")]);
        // A failing save (directory in the way) leaves nothing behind.
        assert!(d.save(dir.join("missing/x.chk")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Read-only files are refused, long names save, and the temporary file of a save
    /// that replaces a file is private until it gets that file's permissions.
    #[test]
    fn save_refuses_read_only_and_takes_long_names() {
        let dir = if cfg!(target_os = "wasi") {
            std::path::PathBuf::from("/tmp/mm-chunky-save2")
        } else {
            std::env::temp_dir().join(format!("mm-chunky-save2-{}", std::process::id()))
        };
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let ro = dir.join("ro.chk");
        std::fs::write(&ro, b"keep").unwrap();
        // WASI has no permission bits.
        let wasi = cfg!(target_os = "wasi");
        if !wasi {
            let mut p = std::fs::metadata(&ro).unwrap().permissions();
            p.set_readonly(true);
            std::fs::set_permissions(&ro, p).unwrap();
            let e = save_atomic(&ro, b"new").unwrap_err().to_string();
            assert!(e.contains("read-only"), "{e}");
            assert_eq!(std::fs::read(&ro).unwrap(), b"keep");
        }

        // A 250-byte name (and one of multi-byte characters) saves; nothing is left over.
        for long in ["n".repeat(246) + ".chk", "é".repeat(123) + ".chk"] {
            assert!(long.len() <= 255);
            save_atomic(&dir.join(&long), b"long").unwrap();
            assert_eq!(std::fs::read(dir.join(&long)).unwrap(), b"long");
            save_atomic(&dir.join(&long), b"again").unwrap();
            assert_eq!(std::fs::read(dir.join(&long)).unwrap(), b"again");
        }
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 3);
        for (name, short) in [("é".repeat(200), false), ("x".into(), true)] {
            let t = temp_name(&name, u32::MAX, u64::MAX, short);
            assert!(t.len() <= NAME_MAX, "{t}");
            assert!(t.ends_with(".tmp"));
        }

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let (tmp, f) = create_temp(&dir, "x.chk", true).unwrap();
            let mode = f.metadata().unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
            drop(f);
            std::fs::remove_file(tmp).unwrap();
        }
        if !wasi {
            let mut p = std::fs::metadata(&ro).unwrap().permissions();
            #[allow(clippy::permissions_set_readonly_false)]
            p.set_readonly(false);
            std::fs::set_permissions(&ro, p).unwrap();
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
