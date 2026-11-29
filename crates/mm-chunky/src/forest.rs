//! Embedded chunk forests (chunks flagged `fcrpForest`).
//!
//! Source: `CFL::FWriteChunkTree` and `CFL::PcflReadForestFromFlo` in
//! `kauai/SRC/CHUNK.CPP`. A forest is a sequence of chunk trees written in
//! pre-order. Each node is an `ECDF` header followed by its data:
//!
//! ```text
//! bo     i16   byte order of this header
//! osk    i16
//! ctg    u32   tag of the chunk
//! chid   u32   child id of the edge from its parent (0 for roots)
//! cb     i32   size of the data that follows
//! ckid   i32   number of child trees that follow the data
//! grfcrp u32   only fcrpPacked / fcrpForest are meaningful
//! ```
//!
//! Chunk numbers are not stored: Kauai assigns fresh ones when reading.

use mm_core::{ByteOrder, ByteReader, ChildId, ChunkTag, Error, Result};

use crate::file::ChunkFlags;

/// Size of an `ECDF` header.
pub const ECDF_SIZE: usize = 24;

/// One chunk of an embedded forest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForestNode<'a> {
    /// Chunk tag.
    pub tag: ChunkTag,
    /// Child id of the edge from the parent.
    pub chid: ChildId,
    /// Flags (packed / forest).
    pub flags: ChunkFlags,
    /// Stored data (still compressed if packed).
    pub data: &'a [u8],
    /// Index of the parent node in the flat list, `None` for roots.
    pub parent: Option<usize>,
    /// Indices of the children in the flat list.
    pub children: Vec<usize>,
}

/// Parse an embedded forest into a flat, pre-ordered list of nodes.
pub fn parse_forest(data: &[u8]) -> Result<Vec<ForestNode<'_>>> {
    let mut r = ByteReader::new(data, ByteOrder::Little);
    let mut nodes: Vec<ForestNode<'_>> = Vec::new();
    // stack of (node index, children still expected)
    let mut stack: Vec<(usize, u32)> = Vec::new();
    while r.remaining() > 0 {
        let bo = r.array::<2>()?;
        let order =
            ByteOrder::from_bo_bytes(bo).ok_or_else(|| Error::invalid("forest: bad byte order"))?;
        r.set_order(order);
        let _osk = r.u16()?;
        let tag = ChunkTag(r.u32()?);
        let chid = ChildId(r.u32()?);
        let cb = r.len_i32("forest data size")?;
        let ckid = r.i32()?;
        if ckid < 0 {
            return Err(Error::invalid("forest: negative child count"));
        }
        let grfcrp = r.u32()?;
        let payload = r.bytes(cb)?;
        let me = nodes.len();
        let parent = match stack.last_mut() {
            Some((p, left)) => {
                *left -= 1;
                Some(*p)
            }
            None => None,
        };
        if let Some(p) = parent {
            nodes[p].children.push(me);
        }
        nodes.push(ForestNode {
            tag,
            chid,
            flags: ChunkFlags(grfcrp & (ChunkFlags::PACKED | ChunkFlags::FOREST)),
            data: payload,
            parent,
            children: Vec::new(),
        });
        if ckid > 0 {
            stack.push((me, ckid as u32));
        } else {
            while stack.last().is_some_and(|&(_, left)| left == 0) {
                stack.pop();
            }
        }
    }
    if !stack.is_empty() {
        return Err(Error::invalid("forest: truncated (missing child trees)"));
    }
    Ok(nodes)
}

/// Serialize one tree in the format read by [`parse_forest`] (little endian).
/// `node(i)` returns `(tag, chid, flags, data, children)` for node `i`.
pub fn write_tree<'a, F>(out: &mut Vec<u8>, root: usize, node: F) -> Result<()>
where
    F: Fn(usize) -> (ChunkTag, ChildId, ChunkFlags, &'a [u8], Vec<usize>),
{
    let mut stack = vec![root];
    while let Some(i) = stack.pop() {
        let (tag, chid, flags, data, kids) = node(i);
        let cb = i32::try_from(data.len()).map_err(|_| Error::too_large("forest node"))?;
        let ckid = i32::try_from(kids.len()).map_err(|_| Error::too_large("forest node"))?;
        out.extend_from_slice(&ByteOrder::Little.bo_bytes());
        out.extend_from_slice(&0x0303u16.to_le_bytes());
        out.extend_from_slice(&tag.0.to_le_bytes());
        out.extend_from_slice(&chid.0.to_le_bytes());
        out.extend_from_slice(&cb.to_le_bytes());
        out.extend_from_slice(&ckid.to_le_bytes());
        out.extend_from_slice(&(flags.0 & (ChunkFlags::PACKED | ChunkFlags::FOREST)).to_le_bytes());
        out.extend_from_slice(data);
        stack.extend(kids.into_iter().rev());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_tree() {
        // root(A) -> [B -> [C], D]
        let tags = [b"AAAA", b"BBBB", b"CCCC", b"DDDD"];
        let kids = [vec![1, 3], vec![2], vec![], vec![]];
        let mut out = Vec::new();
        write_tree(&mut out, 0, |i| {
            (
                ChunkTag::new(tags[i]),
                ChildId(i as u32),
                ChunkFlags(0),
                b"xy",
                kids[i].clone(),
            )
        })
        .unwrap();
        let nodes = parse_forest(&out).unwrap();
        assert_eq!(nodes.len(), 4);
        assert_eq!(nodes[0].children, vec![1, 3]);
        assert_eq!(nodes[1].children, vec![2]);
        assert_eq!(nodes[3].parent, Some(0));
        assert_eq!(nodes[2].tag, ChunkTag::new(b"CCCC"));
        for i in 0..out.len() {
            assert!(parse_forest(&out[..i]).is_err() || i == 0);
        }
    }
}
