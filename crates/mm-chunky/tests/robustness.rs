//! Hand-built fixtures and "malformed input never panics" property tests.

use mm_chunky::codec::{self, Format};
use mm_chunky::forest;
use mm_chunky::group::{AnyGroup, GroupKind};
use mm_chunky::{ChunkData, ChunkId, ChunkyFile, ChunkyWriter, IndexFormat, ParseLimits, Warning};
use mm_core::{ByteOrder, ChildId, ChunkTag};
use proptest::prelude::*;

const MVIE: ChunkTag = ChunkTag::new(b"MVIE");
const SCEN: ChunkTag = ChunkTag::new(b"SCEN");
const GST: ChunkTag = ChunkTag::new(b"GST ");
const THUM: ChunkTag = ChunkTag::new(b"THUM");

fn fixture(order: ByteOrder, format: Option<IndexFormat>) -> Vec<u8> {
    let mut w = ChunkyWriter::new(ChunkTag::new(b"CHMP"));
    w.set_byte_order(order).set_index_format(format);
    w.add(MVIE, 0, ChunkData::Raw(b"movie root".to_vec()))
        .unwrap();
    w.set_name(MVIE, 0, "Caf\u{e9} movie").unwrap();
    w.add(SCEN, 1, ChunkData::Compress(vec![7u8; 3000], Format::Kcdc))
        .unwrap();
    w.add(
        SCEN,
        2,
        ChunkData::Compress(b"abcabcabcabcabcabcabcabc".repeat(50), Format::Kcd2),
    )
    .unwrap();
    w.add(THUM, 9, ChunkData::Raw(Vec::new())).unwrap();
    let gst = mm_chunky::group::write_gst(
        order,
        mm_core::Osk::SbWin,
        0,
        &[("hello", &[]), ("world", &[])],
    )
    .unwrap();
    w.add(GST, 3, ChunkData::Raw(gst)).unwrap();
    w.set_name(GST, 3, "\u{65e5}\u{672c}").unwrap(); // forces a UTF-16 name
    w.add_child((MVIE, 0), (SCEN, 1), 0).unwrap();
    w.add_child((MVIE, 0), (SCEN, 2), 1).unwrap();
    w.add_child((SCEN, 1), (GST, 3), 0).unwrap();
    w.add_child((SCEN, 2), (GST, 3), 0).unwrap();
    w.add_child((MVIE, 0), (THUM, 9), 5).unwrap();
    w.finish().unwrap()
}

fn exercise(bytes: &[u8]) {
    if let Ok(f) = ChunkyFile::from_bytes(bytes.to_vec()) {
        for c in f.chunks() {
            if let Ok(d) = f.data(c) {
                let _ = AnyGroup::detect(&d, GroupKind::guess_from_tag(c.id.tag));
                let _ = forest::parse_forest(&d);
            }
            let _ = f.parents(c.id).count();
            let _ = f.children(c.id).count();
        }
        let _ = f.validate();
        if let Ok(w) = ChunkyWriter::from_file(&f) {
            let _ = w.finish();
        }
        let doc = mm_chunky::ChunkyDoc::from_file(&f);
        let _ = doc.validate();
        if let Ok(b) = doc.to_bytes() {
            ChunkyFile::from_bytes(b).expect("a saved document parses");
        }
    }
}

#[test]
fn fixture_reads_back() {
    for order in [ByteOrder::Little, ByteOrder::Big] {
        for fmt in [None, Some(IndexFormat::Big)] {
            let f = ChunkyFile::from_bytes(fixture(order, fmt)).unwrap();
            assert!(f.validate().is_empty(), "{:?}", f.validate());
            assert_eq!(f.header().order, order);
            assert_eq!(f.header().index_format, fmt.unwrap_or(IndexFormat::Small));
            assert_eq!(f.len(), 5);
            let m = f.get(MVIE, 0).unwrap();
            assert_eq!(m.name.as_deref(), Some("Caf\u{e9} movie"));
            assert!(m.flags.loner());
            assert_eq!(f.children(m.id).count(), 3);
            let s1 = f.get(SCEN, 1).unwrap();
            assert!(s1.flags.packed());
            assert_eq!(&*f.data(s1).unwrap(), &[7u8; 3000][..]);
            let g = f.get(GST, 3).unwrap();
            assert_eq!(g.ref_count, 2);
            assert!(!g.flags.loner());
            assert_eq!(g.name.as_deref(), Some("\u{65e5}\u{672c}"));
            assert_eq!(f.parents(g.id).count(), 2);
            let d = f.data(g).unwrap();
            let AnyGroup::Strings(_, t) = AnyGroup::detect(&d, Some(GroupKind::Gst)).unwrap()
            else {
                panic!("not a GST")
            };
            assert_eq!(t.get(1).unwrap().text, "world");
            assert_eq!(f.child_by_chid(m.id, ChildId(5), THUM).unwrap().size, 0);
            assert_eq!(f.roots().count(), 1);
        }
    }
}

#[test]
fn writer_rejects_cycles_and_dangling() {
    let mut w = ChunkyWriter::new(ChunkTag::new(b"TEST"));
    w.add(MVIE, 0, ChunkData::Raw(vec![1])).unwrap();
    w.add(SCEN, 0, ChunkData::Raw(vec![2])).unwrap();
    assert!(w.add(MVIE, 0, ChunkData::Raw(vec![1])).is_err());
    assert!(w.add_child((MVIE, 0), (SCEN, 7), 0).is_err());
    w.add_child((MVIE, 0), (SCEN, 0), 0).unwrap();
    w.add_child((SCEN, 0), (MVIE, 0), 0).unwrap();
    assert!(w.finish().is_err());
    assert!(w.add(THUM, 0, ChunkData::Packed(b"junk".to_vec())).is_err());
}

#[test]
fn every_truncation_and_byte_flip_is_handled() {
    let b = fixture(ByteOrder::Little, None);
    for n in 0..b.len() {
        exercise(&b[..n]);
    }
    for i in 0..b.len() {
        for x in [0x01u8, 0x80, 0xff] {
            let mut m = b.clone();
            m[i] ^= x;
            exercise(&m);
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2000))]

    #[test]
    fn random_bytes_never_panic(data in proptest::collection::vec(any::<u8>(), 0..600)) {
        exercise(&data);
        for f in [Format::Kcdc, Format::Kcd2] {
            let _ = codec::decode(f, &data, data.len().max(1) * 3);
        }
        let _ = codec::decompress(&data);
        for k in GroupKind::ALL {
            let _ = AnyGroup::parse(k, &data);
        }
        let _ = forest::parse_forest(&data);
        let _ = mm_core::stn::decode_stn(&data);
    }

    #[test]
    fn mutated_files_never_panic(edits in proptest::collection::vec((any::<prop::sample::Index>(), any::<u8>()), 1..8)) {
        let mut b = fixture(ByteOrder::Little, None);
        for (i, v) in edits {
            let at = i.index(b.len());
            b[at] = v;
        }
        exercise(&b);
    }

    #[test]
    fn codec_roundtrips(data in proptest::collection::vec(prop_oneof![Just(0u8), Just(1u8), any::<u8>()], 1..5000)) {
        for f in [Format::Kcdc, Format::Kcd2] {
            let s = codec::encode(f, &data);
            prop_assert_eq!(codec::decode(f, &s, data.len()).unwrap(), data.clone());
        }
    }

    #[test]
    fn corrupted_streams_never_panic(data in proptest::collection::vec(any::<u8>(), 1..2000), flips in proptest::collection::vec(any::<prop::sample::Index>(), 1..6)) {
        for f in [Format::Kcdc, Format::Kcd2] {
            let mut s = codec::encode(f, &data);
            for i in &flips {
                let at = i.index(s.len());
                s[at] = s[at].wrapping_add(0x5b);
            }
            let _ = codec::decode(f, &s, data.len());
        }
    }
}

/// Build a version-2 file by hand: big index with four flag bytes instead
/// of `grfcrp` and raw (pre-STN) chunk names.
fn old_v2_file() -> Vec<u8> {
    old_v2_file_named(b"Old name")
}

fn old_v2_file_named(name: &[u8]) -> Vec<u8> {
    use mm_core::ByteWriter;
    let order = ByteOrder::Little;
    let packed = codec::compress(Format::Kcdc, &[9u8; 500]).unwrap();
    let mut out = vec![0u8; 128];
    let fp_a = out.len() as u32;
    out.extend_from_slice(b"abc");
    let fp_b = out.len() as u32;
    out.extend_from_slice(&packed);
    // entry: ctg, cno, fp, cb, ckid, ccrpRef, rti, 4 flag bytes
    let mut fa = ByteWriter::new(order);
    fa.u32(MVIE.0)
        .u32(1)
        .u32(fp_a)
        .i32(3)
        .i32(1)
        .i32(0)
        .i32(0)
        .bytes(&[0, 1, 0, 0]);
    let mut va = ByteWriter::new(order);
    va.u32(SCEN.0).u32(2).u32(7).bytes(name);
    let mut fb = ByteWriter::new(order);
    fb.u32(SCEN.0)
        .u32(2)
        .u32(fp_b)
        .i32(packed.len() as i32)
        .i32(0)
        .i32(1)
        .i32(0)
        .bytes(&[0, 0, 1, 0]);
    let (fa, va, fb) = (fa.into_vec(), va.into_vec(), fb.into_vec());
    let index = mm_chunky::group::write_gg(order, 0x0303, 32, &[(&fa, &va), (&fb, &[])]).unwrap();
    let fp_index = out.len() as u32;
    out.extend_from_slice(&index);
    let end = out.len() as u32;
    let mut h = ByteWriter::new(order);
    h.bytes(b"CHN2")
        .u32(ChunkTag::new(b"OLD!").0)
        .u16(2)
        .u16(1)
        .bytes(&[1, 0])
        .u16(0x0303);
    h.u32(end)
        .u32(fp_index)
        .u32(index.len() as u32)
        .u32(end)
        .u32(0);
    out[..h.len()].copy_from_slice(h.as_slice());
    out
}

#[test]
fn reads_pre_v4_layout() {
    let f = ChunkyFile::from_bytes(old_v2_file()).unwrap();
    assert_eq!(f.header().version, 2);
    assert_eq!(f.header().index_format, IndexFormat::Big);
    let a = f.get(MVIE, 1).unwrap();
    assert!(a.flags.loner() && !a.flags.packed());
    assert_eq!(a.name.as_deref(), Some("Old name"));
    assert_eq!(a.kids[0].chid, ChildId(7));
    let b = f.get(SCEN, 2).unwrap();
    assert!(b.flags.packed());
    assert_eq!(&*f.data(b).unwrap(), &[9u8; 500][..]);
    assert!(f.validate().is_empty(), "{:?}", f.validate());
    // and it converts to a current-format file
    let g = ChunkyFile::from_bytes(ChunkyWriter::from_file(&f).unwrap().finish().unwrap()).unwrap();
    assert_eq!(g.header().version, 5);
    assert_eq!(g.get(MVIE, 1).unwrap().name.as_deref(), Some("Old name"));
}

#[test]
fn pre_v3_names_of_256_bytes_are_dropped() {
    let f = ChunkyFile::from_bytes(old_v2_file_named(&[b'n'; 255])).unwrap();
    assert_eq!(
        f.get(MVIE, 1).unwrap().name.as_deref().map(str::len),
        Some(255)
    );
    assert!(f.warnings().is_empty());
    let f = ChunkyFile::from_bytes(old_v2_file_named(&[b'n'; 256])).unwrap();
    assert_eq!(f.get(MVIE, 1).unwrap().name, None);
    let id = ChunkId::new(MVIE, 1);
    assert_eq!(f.warnings(), &[Warning::OldNameTooLong(id)]);
    assert_eq!(
        f.warnings()[0].to_string(),
        "MVIE/0x00000001: old-style name too long; name dropped"
    );
}

#[test]
fn oversized_chunks_need_the_big_index_opt_in() {
    let mut w = ChunkyWriter::new(ChunkTag::new(b"TEST"));
    w.add(MVIE, 0, ChunkData::Raw(vec![0; 0x0100_0000]))
        .unwrap();
    let e = w.finish().unwrap_err();
    assert!(e.to_string().contains("big index"), "{e}");
    w.set_index_format(Some(IndexFormat::Big));
    assert!(w.finish().is_err(), "explicit big index is not an opt-in");
    w.set_big_index_fallback(true);
    let f = ChunkyFile::from_bytes(w.finish().unwrap()).unwrap();
    assert_eq!(f.header().index_format, IndexFormat::Big);
    w.set_index_format(None);
    let f = ChunkyFile::from_bytes(w.finish().unwrap()).unwrap();
    assert_eq!(f.header().index_format, IndexFormat::Big);
    w.set_index_format(Some(IndexFormat::Small));
    assert!(w.finish().is_err());
}

#[test]
fn kid_budget_is_enforced() {
    let b = fixture(ByteOrder::Little, None);
    let mut l = ParseLimits::default();
    assert!(ChunkyFile::from_bytes_with_limits(b.clone(), &l).is_ok());
    l.max_total_kids = 4;
    assert!(ChunkyFile::from_bytes_with_limits(b.clone(), &l).is_err());
    l = ParseLimits::default();
    l.max_chunks = 4;
    assert!(ChunkyFile::from_bytes_with_limits(b, &l).is_err());
}

#[test]
fn overlapping_chunk_data_is_reported() {
    let mut w = ChunkyWriter::new(ChunkTag::new(b"TEST"));
    w.add(MVIE, 0, ChunkData::Raw(b"aaaa".to_vec())).unwrap();
    w.add(MVIE, 1, ChunkData::Raw(b"bbbb".to_vec())).unwrap();
    let mut b = w.finish().unwrap();
    let f = ChunkyFile::from_bytes(b.clone()).unwrap();
    assert!(f.warnings().is_empty());
    // point chunk 1 at chunk 0's data
    let fp0 = f.chunks()[0].offset;
    let at = f.header().index_offset as usize + 20 + f.index_entry_offset(1).unwrap() + 8;
    b[at..at + 4].copy_from_slice(&fp0.to_le_bytes());
    let f = ChunkyFile::from_bytes(b).unwrap();
    assert_eq!(&*f.data_of(MVIE, 1).unwrap(), b"aaaa");
    assert!(
        f.warnings()
            .iter()
            .any(|w| matches!(w, Warning::DataOverlap { .. })),
        "{:?}",
        f.warnings()
    );
}
