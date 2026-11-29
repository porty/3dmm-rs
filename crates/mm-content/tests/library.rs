//! Library tests: an in-memory product, and (with `MM_CONTENT_DIR`) the
//! original content.

use mm_chunky::{ChunkData, ChunkyWriter};
use std::sync::Arc;

use mm_chunky::ChunkyFile;
use mm_content::{
    ContentSource, Crf, EntryKind, FileKind, Library, MemorySource, SID_3DMM, SID_USE_CRF,
    SourceTable, Tag, Tfc, parse_tfc,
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

/// A "movie" holding its own BKGD 3 (with a CAM child) that differs from the product's.
fn movie_file() -> Arc<ChunkyFile> {
    let mut c = ChunkyWriter::new(t(b"MVIE"));
    c.add(
        t(b"BKGD"),
        3u32,
        ChunkData::Raw(vec![1, 0, 3, 3, 9, 9, 9, 9]),
    )
    .unwrap();
    c.add(t(b"CAM "), 0x50u32, ChunkData::Raw(vec![0; 4]))
        .unwrap();
    c.add_child((t(b"BKGD"), 3u32), (t(b"CAM "), 0x50u32), 2)
        .unwrap();
    c.add(t(b"MSND"), 0x77u32, ChunkData::Raw(vec![0; 4]))
        .unwrap();
    Arc::new(ChunkyFile::from_bytes(c.finish().unwrap()).unwrap())
}

#[test]
fn sid0_tags_resolve_only_in_the_referencing_file() {
    let mut lib = Library::new();
    lib.add_product(SID_3DMM, "3D Movie Maker", memory_product())
        .unwrap();
    let crf = Crf::new("movie.3mm", movie_file());
    let own = Tag::new(SID_USE_CRF, t(b"MSND"), 0x77u32);
    // Without the referencing file a sid-0 tag cannot be resolved (it used to be
    // searched for in every product).
    assert!(lib.resolve(&own).is_err());
    let r = lib.resolve_in(&own, &crf).unwrap().unwrap();
    assert_eq!((r.sid, r.file_name.as_str()), (SID_USE_CRF, "movie.3mm"));
    // A sid-0 tag never falls back to the products, even when one holds the chunk...
    let bkgd0 = Tag::new(SID_USE_CRF, t(b"BKGD"), 3u32);
    let r = lib.resolve_in(&bkgd0, &crf).unwrap().unwrap();
    assert_eq!(r.data().unwrap()[4..], [9, 9, 9, 9]);
    let missing = Tag::new(SID_USE_CRF, t(b"TMPL"), 0x1010u32);
    assert!(lib.resolve_in(&missing, &crf).unwrap().is_none());
    // ...and product tags ignore the referencing file.
    let bkgd2 = Tag::new(SID_3DMM, t(b"BKGD"), 3u32);
    let r = lib.resolve_in(&bkgd2, &crf).unwrap().unwrap();
    assert_eq!((r.sid, r.file_name.as_str()), (SID_3DMM, "TMPLS.3CN"));
    // Children keep the context: the sid-0 BKGD's camera is the movie's.
    let cam = lib
        .child_tag_in(&bkgd0, 2, t(b"CAM "), &crf)
        .unwrap()
        .unwrap();
    assert_eq!(cam, Tag::new(SID_USE_CRF, t(b"CAM "), 0x50u32));
    assert!(lib.resolve_in(&cam, &crf).unwrap().is_some());
    assert!(lib.child_tag(&bkgd0, 2, t(b"CAM ")).is_err());
    let cam2 = lib.child_tag(&bkgd2, 2, t(b"CAM ")).unwrap().unwrap();
    assert_eq!(cam2, Tag::new(SID_3DMM, t(b"CAM "), 9u32));
    // Any resolved chunk's file can serve as the context.
    let r = lib
        .resolve_child_with(&bkgd0, 2, t(b"CAM "), Some(&Crf::from(&r)))
        .unwrap()
        .unwrap();
    assert_eq!((r.sid, r.id.number.0), (SID_USE_CRF, 9));
}

#[test]
fn movie_sid_bindings_stay_with_the_movie() {
    let mut lib = Library::new();
    lib.add_product(SID_3DMM, "3D Movie Maker", memory_product())
        .unwrap();
    let addon = Tag::new(42, t(b"BKGD"), 3u32);
    let plain = Crf::new("a.3mm", movie_file());
    let bound = plain
        .clone()
        .with_sources(Arc::new(mm_content::SourceOverlay::from_sources(
            &lib,
            [(42, "3D Movie Maker/3DMOVIE")],
        )));
    assert!(lib.resolve_in(&addon, &bound).unwrap().is_some());
    // Neither the library nor another movie learns sid 42.
    assert!(lib.resolve(&addon).unwrap().is_none());
    assert!(lib.resolve_in(&addon, &plain).unwrap().is_none());
    // Children of a bound tag resolve with the same bindings.
    let cam = lib.child_tag_in(&addon, 2, t(b"CAM "), &bound).unwrap();
    assert_eq!(cam, Some(Tag::new(42, t(b"CAM "), 9u32)));
}

#[test]
fn sids_come_from_registrations_not_directory_order() {
    // Not `temp_dir()`/`process::id()`: both panic on WASI.
    let root = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("mm-content-sids");
    let _ = std::fs::remove_dir_all(&root);
    let kids = root.join("Microsoft Kids");
    // "AAA" sorts before "3DMOVIE"'s siblings and "Playdo" after: order must not matter.
    for d in ["AAA Unknown", "3DMOVIE", "Playdo", "N3DMMExp"] {
        std::fs::create_dir_all(kids.join(d)).unwrap();
        std::fs::write(kids.join(d).join("x.3cn"), b"").unwrap();
    }
    let lib = Library::open_dir(&root).unwrap();
    let sid_of = |lib: &Library, name: &str| {
        lib.products()
            .iter()
            .find(|p| p.describe().ends_with(name))
            .map(|p| p.sid)
    };
    assert_eq!(sid_of(&lib, "3DMOVIE"), Some(SID_3DMM));
    assert_eq!(sid_of(&lib, "N3DMMExp"), Some(3));
    assert_eq!(lib.product(3).unwrap().name, "N3DMM EXPANSION");
    let local = sid_of(&lib, "Playdo").unwrap();
    assert!(local >= mm_content::SID_UNREGISTERED_BASE);
    assert!(sid_of(&lib, "AAA Unknown").unwrap() >= mm_content::SID_UNREGISTERED_BASE);
    // A movie's source list binds its sid to the directory with that name.
    assert!(lib.product(12).is_none());
    let mut ov = mm_content::SourceOverlay::new();
    assert!(ov.bind(&lib, 12, "The Playdo/Playdo").is_some());
    assert_eq!(lib.product_in(12, Some(&ov)).unwrap().sid, local);
    // The library itself is unchanged: another movie does not see sid 12.
    assert!(lib.product(12).is_none());
    assert!(
        lib.product_in(12, Some(&mm_content::SourceOverlay::new()))
            .is_none()
    );
    assert!(ov.bind(&lib, 13, "Nowhere/NOWHERE").is_none());
    // Known sids are not rebound (TAGM::FAddStnSource).
    ov.bind(&lib, SID_3DMM, "Playdo/Playdo");
    assert_eq!(sid_of(&lib, "3DMOVIE"), Some(SID_3DMM));
    assert!(
        lib.product_in(SID_3DMM, Some(&ov))
            .unwrap()
            .describe()
            .ends_with("3DMOVIE")
    );
    // A second movie binding the same sid elsewhere does not disturb the first.
    let mut ov2 = mm_content::SourceOverlay::new();
    let unknown = sid_of(&lib, "AAA Unknown").unwrap();
    assert!(ov2.bind(&lib, 12, "AAA Unknown/AAA Unknown").is_some());
    assert_eq!(lib.product_in(12, Some(&ov2)).unwrap().sid, unknown);
    assert_eq!(lib.product_in(12, Some(&ov)).unwrap().sid, local);

    // products.tsv overrides the built-in table.
    std::fs::write(
        root.join("products.tsv"),
        "3\tPlaydo/Playdo\n7\tN3DMM EXPANSION/N3DMMExp\n",
    )
    .unwrap();
    let lib = Library::open_dir(&root).unwrap();
    assert_eq!(sid_of(&lib, "Playdo"), Some(3));
    assert_eq!(sid_of(&lib, "N3DMMExp"), Some(7));
    // Explicit tables too.
    let mut table = SourceTable::builtin();
    table.insert(40, "AAA Unknown/AAA");
    let lib = Library::open_dir_with(&root, &table).unwrap();
    assert_eq!(sid_of(&lib, "AAA Unknown"), Some(40));
    // A bare product directory that no registration names is 3D Movie Maker.
    let lib = Library::open_dir(kids.join("AAA Unknown")).unwrap();
    assert_eq!(lib.products()[0].sid, SID_3DMM);
    let _ = std::fs::remove_dir_all(&root);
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

#[test]
fn real_content_from_memory() {
    let Some(dir) = std::env::var_os("MM_CONTENT_DIR") else {
        eprintln!("MM_CONTENT_DIR not set; skipping");
        return;
    };
    let disk = Library::open_dir(&dir).unwrap();
    // As a zip or a browser folder pick delivers them: under the folder's own name, with
    // the videos and other files too.
    let files: Vec<(String, Vec<u8>)> = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let keep = mm_content::memory::is_content_file(&name);
            let bytes = if keep {
                std::fs::read(e.path()).unwrap()
            } else {
                Vec::new()
            };
            (format!("content-files/{name}"), bytes)
        })
        .collect();
    let mem = Library::from_files(files).unwrap();
    assert_eq!(mem.products().len(), 1);
    let (d, m) = (&disk.products()[0], &mem.products()[0]);
    assert_eq!(m.sid, SID_3DMM);
    let names = |p: &mm_content::Product| {
        p.files()
            .map(|(n, _)| n.to_lowercase())
            .filter(|n| mm_content::memory::is_content_file(n))
            .collect::<Vec<_>>()
    };
    assert_eq!(names(m), names(d));
    assert_eq!(mem.entries().len(), disk.entries().len());
    let alex = mem.find_template("alexander").unwrap();
    assert!(mem.open_entry(alex).is_ok());
    assert_eq!(mem.thumbnails().len(), disk.thumbnails().len());
}
