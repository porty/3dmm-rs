//! Typed, non-fatal problems found while reading or validating a chunky file.

use std::fmt;

use crate::file::ChunkId;

/// A non-fatal problem in a chunky file: reported by [`crate::ChunkyFile::warnings`] (found
/// while parsing) and [`crate::ChunkyFile::validate`] (graph-level checks). `Display` gives a
/// one-line human description.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Warning {
    /// A chunk with no parents is not marked loner (Kauai refuses such small-index files).
    ParentlessNotLoner(ChunkId),
    /// The name blob has bytes after the `STN`; the name was dropped.
    NameTrailingBytes(ChunkId),
    /// The name blob does not decode; the name was dropped.
    BadName {
        /// The chunk.
        id: ChunkId,
        /// Why decoding failed.
        reason: String,
    },
    /// A pre-version-3 (zero-terminated) name of 256 bytes or more; Kauai drops these.
    OldNameTooLong(ChunkId),
    /// The chunk's data runs past the end of the file.
    DataPastEnd(ChunkId),
    /// The chunk's data lies outside the chunk heap (in the header or index).
    DataOutsideHeap(ChunkId),
    /// The chunk's data overlaps the data of another chunk (Kauai never writes this).
    DataOverlap {
        /// The chunk.
        id: ChunkId,
        /// A chunk whose data it overlaps.
        other: ChunkId,
    },
    /// The index lists this chunk more than once; lookups find the first entry.
    DuplicateEntry(ChunkId),
    /// A child reference names a chunk that is not in the file.
    MissingChild {
        /// The parent.
        parent: ChunkId,
        /// The missing child.
        child: ChunkId,
    },
    /// The free map does not parse; it is ignored (as Kauai does).
    FreeMapUnreadable,
    /// The index is not sorted by (tag, number) at this pair.
    IndexNotSorted(ChunkId, ChunkId),
    /// The stored parent count (`ccrpRef`) disagrees with the references found.
    RefCountMismatch {
        /// The chunk.
        id: ChunkId,
        /// The stored count.
        stored: u32,
        /// References actually found.
        found: usize,
    },
    /// The children of a chunk are not sorted by (chid, tag, number) or repeat.
    KidsNotSorted(ChunkId),
    /// The sum of the stored parent counts differs from the number of child references.
    TotalRefMismatch {
        /// Sum of the stored parent counts.
        refs: u64,
        /// Number of child references.
        kids: u64,
    },
    /// The chunk graph has a cycle through this chunk.
    Cycle(ChunkId),
}

impl Warning {
    /// The chunk the warning is about, if any.
    pub fn chunk(&self) -> Option<ChunkId> {
        use Warning::*;
        match self {
            ParentlessNotLoner(id)
            | NameTrailingBytes(id)
            | BadName { id, .. }
            | OldNameTooLong(id)
            | DataPastEnd(id)
            | DataOutsideHeap(id)
            | DataOverlap { id, .. }
            | DuplicateEntry(id)
            | MissingChild { parent: id, .. }
            | IndexNotSorted(id, _)
            | RefCountMismatch { id, .. }
            | KidsNotSorted(id)
            | Cycle(id) => Some(*id),
            FreeMapUnreadable | TotalRefMismatch { .. } => None,
        }
    }
}

impl fmt::Display for Warning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        use Warning::*;
        match self {
            ParentlessNotLoner(id) => write!(f, "{id}: parentless chunk not marked loner"),
            NameTrailingBytes(id) => write!(f, "{id}: trailing bytes after name; name dropped"),
            BadName { id, reason } => write!(f, "{id}: bad name ({reason}); name dropped"),
            OldNameTooLong(id) => write!(f, "{id}: old-style name too long; name dropped"),
            DataPastEnd(id) => write!(f, "{id}: data extends past end of file"),
            DataOutsideHeap(id) => write!(f, "{id}: data lies outside the chunk heap"),
            DataOverlap { id, other } => write!(f, "{id}: data overlaps {other}"),
            DuplicateEntry(id) => write!(f, "{id}: duplicate index entry"),
            MissingChild { parent, child } => {
                write!(f, "{parent}: child {child} does not exist")
            }
            FreeMapUnreadable => f.write_str("free map is unreadable (ignored)"),
            IndexNotSorted(a, b) => write!(f, "index not sorted at {a} / {b}"),
            RefCountMismatch { id, stored, found } => write!(
                f,
                "{id}: stored parent count {stored} but {found} references found"
            ),
            KidsNotSorted(id) => write!(f, "{id}: children not sorted/unique"),
            TotalRefMismatch { refs, kids } => write!(
                f,
                "total parent counts {refs} != total child references {kids}"
            ),
            Cycle(id) => write!(f, "chunk graph has a cycle through {id}"),
        }
    }
}
