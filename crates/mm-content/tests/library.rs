//! Library tests: an in-memory product, and (with `MM_CONTENT_DIR`) the
//! original content.

use mm_chunky::{ChunkData, ChunkyWriter};
use mm_content::{
    ContentSource, EntryKind, FileKind, Library, MemorySource, SID_3DMM, Tag, Tfc, parse_tfc,
};
use mm_core::{ByteOrder, ByteWriter, ChunkTag};

fn t(s: &[u8; 4]) -> ChunkTag {
    ChunkTag::new(s)
}

fn tfc(ctg: ChunkTag, v: u32) -> Vec<u8> {
    let mut w = ByteWriter::new(ByteOrder::Little);
    w.bytes(&[1, 0]).u16(0x0303).u32(ctg.0).u32(v);
    w.into_vec()
}

fn memory_product() -> MemorySource {
    let mut c = ChunkyWriter::new(t(b"CHMP"));
    let mut tm = ByteWriter::new(ByteOrder::Little);
    tm.bytes(&[1, 0]).u16(0x0303).bytes(&[0; 8]).u32(4); // prop
    c.add(t(b"TMPL"), 0x1010u32, ChunkData::Raw(tm.into_vec()))
        .unwrap();
    c.set_name(t(b"TMPL"), 0x1010u32, "Rubber Duck").unwrap();
    c.add(
        t(b"BKGD"),
        3u32,
        ChunkData::Raw(vec![1, 0, 3, 3, 0, 0, 0, 0]),
    )
    .unwrap();
    c.set_name(t(b"BKGD"), 3u32, "Pond").unwrap();
    c.add(t(b"CAM "), 9u32, ChunkData::Raw(vec![0; 4])).unwrap();
    c.add_child((t(b"BKGD"), 3u32), (t(b"CAM "), 9u32), 2)
        .unwrap();
    for (tag, n) in [(b"TMPL", 0x1010u32), (b"BKGD", 3)] {
        c.set_loner(t(tag), n, true).unwrap();
    }
    let content = c.finish().unwrap();

    let mut th = ChunkyWriter::new(t(b"CHMP"));
    th.add(
        t(b"PRTH"),
        0x1010u32,
        ChunkData::Raw(tfc(t(b"TMPL"), 0x1010)),
    )
    .unwrap();
    th.add(t(b"GOKD"), 0x1000u32, ChunkData::Raw(vec![0; 52]))
        .unwrap();
    th.add(t(b"MBMP"), 0x1001u32, ChunkData::Raw(vec![0; 4]))
        .unwrap();
    th.add_child((t(b"PRTH"), 0x1010u32), (t(b"GOKD"), 0x1000u32), 0)
        .unwrap();
    th.add_child((t(b"GOKD"), 0x1000u32), (t(b"MBMP"), 0x1001u32), 0x10000)
        .unwrap();
    th.add(t(b"BKTH"), 3u32, ChunkData::Raw(tfc(t(b"BKGD"), 3)))
        .unwrap();
    th.add(t(b"CATH"), 7u32, ChunkData::Raw(tfc(t(b"CAM "), 2)))
        .unwrap();
    th.add_child((t(b"BKTH"), 3u32), (t(b"CATH"), 7u32), 0)
        .unwrap();
    for (tag, n) in [(b"PRTH", 0x1010u32), (b"BKTH", 3)] {
        th.set_loner(t(tag), n, true).unwrap();
    }
    MemorySource::new("test")
        .with("TMPLS.3CN", content)
        .with("prop.3th", th.finish().unwrap())
        .with("readme.txt", b"hi".to_vec())
}

#[test]
fn memory_library_indexes_and_resolves() {
    let mut lib = Library::new();
    lib.add_product(SID_3DMM, "3D Movie Maker", memory_product())
        .unwrap();
    assert!(
        lib.add_product(SID_3DMM, "dup", MemorySource::new("x"))
            .is_err()
    );
    let p = lib.product(SID_3DMM).unwrap();
    let kinds: Vec<_> = p.files().map(|(_, k)| k).collect();
    assert!(kinds.contains(&FileKind::Content) && kinds.contains(&FileKind::Other));
    assert!(p.file("tmpls.3cn").is_ok(), "case-insensitive file lookup");
    assert!(p.file("readme.txt").is_err(), "not a chunky file");

    let e = lib.find_template("rubber DUCK").unwrap();
    assert_eq!(e.kind, EntryKind::Prop);
    assert_eq!(lib.find_template("0x1010").unwrap().name, "Rubber Duck");
    assert_eq!(lib.find_by_name("pond", &[]).len(), 1);
    assert_eq!(lib.entries_of(EntryKind::Background).count(), 1);

    let r = lib
        .resolve(&Tag::new(SID_3DMM, t(b"TMPL"), 0x1010u32))
        .unwrap()
        .unwrap();
    assert_eq!(r.file_name, "TMPLS.3CN");
    assert_eq!(r.name(), Some("Rubber Duck"));
    assert!(
        lib.resolve(&Tag::new(5, t(b"TMPL"), 0x1010u32))
            .unwrap()
            .is_none()
    );
    assert!(
        lib.resolve(&Tag::new(SID_3DMM, t(b"TMPL"), 1u32))
            .unwrap()
            .is_none()
    );

    let ths = lib.thumbnails();
    assert_eq!(ths.len(), 3, "{ths:?}");
    let duck = lib.thumbnails_for(&e.tag).next().unwrap();
    assert_eq!(duck.gokd.map(|g| g.0), Some(0x1000));
    assert_eq!(duck.image.map(|i| i.number.0), Some(0x1001));
    let cam = ths
        .iter()
        .find(|t| t.id.tag == ChunkTag::new(b"CATH"))
        .unwrap();
    assert_eq!(
        cam.tfc,
        Tfc::Child {
            ctg: ChunkTag::new(b"CAM "),
            chid: 2
        }
    );
    let r = lib.resolve_thumbnail(cam).unwrap().unwrap();
    assert_eq!(r.id.number.0, 9);
}

#[test]
fn tfc_variants() {
    assert_eq!(
        parse_tfc(&tfc(t(b"...."), 7), false, false).unwrap(),
        Tfc::Value(7)
    );
    assert!(matches!(
        parse_tfc(&tfc(ChunkTag(3), 1), true, false).unwrap(),
        Tfc::Font { mask: 3, font: 1 }
    ));
    assert!(parse_tfc(&[1, 0, 3, 3], false, false).is_err());
    for n in 0..40 {
        let _ = parse_tfc(&vec![0xAB; n], false, n % 2 == 0);
    }
}

#[test]
fn source_trait_is_object_safe() {
    let s: Box<dyn ContentSource> = Box::new(MemorySource::new("x").with("a.3cn", vec![]));
    assert_eq!(s.list().unwrap(), vec!["a.3cn".to_string()]);
    assert!(s.read("b").is_err());
}

#[test]
fn real_content() {
    let Some(dir) = std::env::var_os("MM_CONTENT_DIR") else {
        eprintln!("MM_CONTENT_DIR not set; skipping");
        return;
    };
    let lib = Library::open_dir(&dir).unwrap();
    assert!(lib.index_errors().is_empty(), "{:?}", lib.index_errors());
    let count = |k| lib.entries_of(k).count();
    eprintln!(
        "actors {} props {} text {} backgrounds {} sounds {} materials {} fonts {} thumbnails {}",
        count(EntryKind::Actor),
        count(EntryKind::Prop),
        count(EntryKind::Text),
        count(EntryKind::Background),
        count(EntryKind::Sound),
        count(EntryKind::Material),
        count(EntryKind::Font),
        lib.thumbnails().len()
    );
    assert!(count(EntryKind::Actor) > 0);
    let alex = lib.find_template("alexander").unwrap();
    let r = lib.open_entry(alex).unwrap();
    let tpl = mm_model::ActorTemplate::load(&r.file, alex.tag.cno).unwrap();
    assert!(!tpl.actions.is_empty());

    // Every thumbnail that names content resolves (TMTH -> TMPL etc.).
    assert!(
        lib.thumbnail_errors().is_empty(),
        "{:?}",
        lib.thumbnail_errors()
    );
    let mut resolved = 0;
    let mut unresolved = Vec::new();
    for th in lib.thumbnails() {
        let wants = th.content_tag().is_some() || matches!(th.tfc, Tfc::Child { .. });
        if !wants {
            continue;
        }
        match lib.resolve_thumbnail(th).unwrap() {
            Some(_) => resolved += 1,
            None => unresolved.push(format!("{} {} {:?}", th.file_name, th.id, th.tfc)),
        }
    }
    eprintln!(
        "thumbnails resolved: {resolved}, unresolved: {}",
        unresolved.len()
    );
    for u in unresolved.iter().take(20) {
        eprintln!("  unresolved {u}");
    }
    assert!(unresolved.is_empty());
}
