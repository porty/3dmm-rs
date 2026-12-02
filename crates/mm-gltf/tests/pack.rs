//! Content packs: written by `Pack`, read back by our library as an add-on product.

use std::path::PathBuf;

use mm_content::{EntryKind, Library, Tfc};
use mm_gltf::pack::{THUMB_GOKD, THUMB_SIZE, template_block};
use mm_gltf::{ImportOptions, Kind, Pack, import};
use mm_model::ActorTemplate;

fn robot() -> Vec<u8> {
    std::fs::read(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/robot.glb"))
        .expect("fixture")
}

fn fresh(name: &str) -> PathBuf {
    let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("pack-test-{name}"));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("tmp");
    root
}

#[test]
fn pack_is_an_add_on_product() {
    let root = fresh("addon");
    let dir = root.join("Robots");
    let data = robot();
    let actor = import(&data, None, &ImportOptions::default()).expect("import");
    let prop = import(
        &data,
        None,
        &ImportOptions {
            name: Some("Robot statue".into()),
            kind: Some(Kind::Prop),
            ..ImportOptions::default()
        },
    )
    .expect("import");

    let mut pack = Pack::open_or_create(&dir, Some("Robot Pack"), Some(345)).expect("pack");
    let a = pack.add(&actor.template, actor.kind).expect("add");
    let p = pack.add(&prop.template, prop.kind).expect("add");
    assert_eq!(a.0, template_block(345, 0));
    assert_eq!(p.0, template_block(345, 1));
    pack.save().expect("save");
    assert_eq!(
        std::fs::read_to_string(dir.join("products.tsv"))
            .expect("tsv")
            .lines()
            .last(),
        Some("345\tRobot Pack/Robots")
    );
    assert!(pack.reg_snippet().contains("\"345\"=\"Robot Pack/Robots\""));

    // Every chunk of a template is numbered in its block.
    let doc = mm_chunky::ChunkyDoc::open(dir.join("Robots.3cn")).expect("3cn");
    for (id, _) in doc.iter() {
        let block = if id.number.0 >= template_block(345, 1) {
            p.0
        } else {
            a.0
        };
        assert!((block..block + 0x1000).contains(&id.number.0), "{id}");
    }

    // Re-importing replaces by name and keeps the number; settings persist.
    let mut again = Pack::open_or_create(&dir, None, None).expect("reopen");
    assert_eq!(again.sid(), 345);
    assert_eq!(again.title(), "Robot Pack/Robots");
    let mut changed = actor.template.clone();
    changed.actions.truncate(1);
    assert_eq!(again.add(&changed, Kind::Actor).expect("replace"), a);
    again.save().expect("save");
    assert_eq!(again.entries().len(), 2);

    // Our library: the pack directory alone, and as extra content.
    let lib = Library::open_dir(&dir).expect("library");
    let product = &lib.products()[0];
    assert_eq!(
        (product.sid, product.registered_title()),
        (345, Some("Robot Pack/Robots"))
    );
    let e = lib.find_template("Robot").expect("listed").clone();
    assert_eq!(e.kind, EntryKind::Actor);
    assert_eq!(e.tag.sid, 345);
    assert_eq!(
        lib.find_template("Robot statue").expect("listed").kind,
        EntryKind::Prop
    );
    let r = lib.open_entry(&e).expect("open");
    let t = ActorTemplate::load(&r.file, e.tag.cno).expect("load");
    assert_eq!(t.actions.len(), 1);

    // Thumbnails as the browsers want them: TFC → GOKD (the shipped bytes) → 72×72 MBMP.
    let ths: Vec<_> = lib.thumbnails_for(&e.tag).collect();
    assert_eq!(ths.len(), 1);
    let th = ths[0];
    assert_eq!(th.id.tag, mm_core::ChunkTag::new(b"TMTH"));
    assert!(matches!(th.tfc, Tfc::Content { cno, .. } if cno == e.tag.cno));
    let gokd = th.gokd.expect("gokd");
    let f = lib.products()[0].file("Robots.3th").expect("3th");
    assert_eq!(
        &*f.data_of(mm_core::ChunkTag::new(b"GOKD"), gokd)
            .expect("gokd"),
        &THUMB_GOKD[..]
    );
    let img = th.image.expect("image");
    let mbmp =
        mm_image::Mbmp::parse(&f.data_of(img.tag, img.number).expect("mbmp")).expect("parse");
    assert_eq!((mbmp.width(), mbmp.height()), (THUMB_SIZE, THUMB_SIZE));
    let pic = mbmp.to_image();
    let colours: std::collections::BTreeSet<u8> = pic.pixels.iter().copied().collect();
    assert!(colours.len() > 4, "the thumbnail shows something");
    assert!(
        colours.iter().all(|&i| (10..=155).contains(&i)),
        "{colours:?}"
    );
    let _ = mm_image::png::save_rgba(
        root.join("thumb.png"),
        &pic.to_rgba_image(&mm_image::Palette::studio()),
    );

    // Added to a library that already has a product with that sid: a local sid, the
    // registration kept (movies bind it by name).
    let mut two = Library::open_dir(&dir).expect("library");
    let other = root.join("Other");
    let mut p2 = Pack::open_or_create(&other, None, Some(345)).expect("pack");
    p2.add(&actor.template, Kind::Actor).expect("add");
    p2.save().expect("save");
    assert_eq!(two.add_dir(&other).expect("add"), 1);
    assert_eq!(two.products()[1].sid, mm_content::SID_UNREGISTERED_BASE);
    assert_eq!(two.products()[1].registered_title(), Some("Other"));
    // Adding the same directory again does nothing.
    assert_eq!(two.add_dir(&dir).expect("again"), 0);

    // Removing.
    let mut again = Pack::open_or_create(&dir, None, None).expect("reopen");
    assert!(again.remove("robot statue").expect("remove"));
    again.save().expect("save");
    assert_eq!(
        Library::open_dir(&dir)
            .expect("library")
            .templates()
            .count(),
        1
    );
}

/// An existing pack keeps its registration: a different `--sid` or `--long-name` would
/// leave its templates in two numbering blocks (and movies looking for the old title).
#[test]
fn existing_pack_keeps_its_registration() {
    let root = fresh("rereg");
    let dir = root.join("Robots");
    let actor = import(&robot(), None, &ImportOptions::default()).expect("import");
    let mut pack = Pack::open_or_create(&dir, Some("Robot Pack"), Some(345)).expect("pack");
    pack.add(&actor.template, actor.kind).expect("add");
    pack.save().expect("save");

    for (long, sid) in [(None, Some(346)), (Some("Other Pack"), None)] {
        let Err(e) = Pack::open_or_create(&dir, long, sid) else {
            panic!("{long:?} {sid:?} accepted");
        };
        assert!(e.to_string().contains("existing pack keeps its"), "{e}");
    }
    // The same values, or none, reopen it.
    let p = Pack::open_or_create(&dir, Some("Robot Pack"), Some(345)).expect("same");
    assert_eq!((p.sid(), p.title()), (345, "Robot Pack/Robots".to_string()));
    assert_eq!(
        Pack::open_or_create(&dir, None, None)
            .expect("reopen")
            .sid(),
        345
    );

    // Without its products.tsv, the templates' numbers say which sid it has.
    std::fs::remove_file(dir.join("products.tsv")).expect("rm");
    assert!(Pack::open_or_create(&dir, None, Some(346)).is_err());
    let p = Pack::open_or_create(&dir, None, None).expect("reopen");
    assert_eq!(p.sid(), 345);
    assert_eq!(p.entries()[0].cno.0, template_block(345, 0));
}

fn room(name: &str) -> mm_gltf::ImportedRoom {
    let glb =
        std::fs::read(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/room.glb"))
            .expect("fixture");
    mm_gltf::import_room(
        &glb,
        None,
        &mm_gltf::RoomOptions {
            name: Some(name.into()),
            ss: 1,
            ..mm_gltf::RoomOptions::default()
        },
    )
    .expect("room")
}

/// A pack whose directory was renamed (a browser download's "Robots (1)") keeps its files
/// and registration: adding to it opens `Robots.3cn`/`.3th` rather than starting empty
/// `Robots (1).3cn`/`.3th` numbered over the existing chunks, and `products.tsv` keeps
/// "Robot Pack/Robots".
#[test]
fn renamed_pack_keeps_its_files_and_numbers() {
    let root = fresh("renamed");
    let dir = root.join("Robots");
    let actor = import(&robot(), None, &ImportOptions::default()).expect("import");
    let mut pack = Pack::open_or_create(&dir, Some("Robot Pack"), Some(345)).expect("pack");
    let a = pack.add(&actor.template, actor.kind).expect("add");
    let b = pack.add_background(&room("Kitchen")).expect("room");
    pack.save().expect("save");
    let renamed = root.join("Robots (1)");
    std::fs::rename(&dir, &renamed).expect("rename");

    let mut pack = Pack::open_or_create(&renamed, None, None).expect("reopen");
    assert_eq!(pack.title(), "Robot Pack/Robots");
    assert_eq!(pack.entries().len(), 1);
    assert_eq!(pack.backgrounds().len(), 1);
    let c = pack.add_background(&room("Hall")).expect("another room");
    assert!(![a.0, b.0].contains(&c.0), "{c} reuses a block");
    pack.save().expect("save");
    let mut names: Vec<String> = std::fs::read_dir(&renamed)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(names, ["Robots.3cn", "Robots.3th", "products.tsv"]);
    let tsv = std::fs::read_to_string(renamed.join("products.tsv")).unwrap();
    assert!(tsv.contains("345\tRobot Pack/Robots\n"), "{tsv}");
    // The library reads all three, with distinct numbers.
    let lib = Library::open_dir(&renamed).expect("library");
    assert_eq!(lib.entries_of(EntryKind::Background).count(), 2);
    assert_eq!(lib.entries_of(EntryKind::Actor).count(), 1);
}

/// Other content and browser files in the directory share the product's numbers: a new
/// block avoids theirs.
#[test]
fn other_files_numbers_are_taken() {
    let root = fresh("foreign");
    let dir = root.join("Mixed");
    let actor = import(&robot(), None, &ImportOptions::default()).expect("import");
    // Another file of the product, numbered in block 0 of sid 346.
    let mut other = Pack::open_or_create(root.join("Other"), Some("Mixed"), Some(346)).unwrap();
    other.add(&actor.template, actor.kind).unwrap();
    other.save().unwrap();
    // The pack's own (empty) files, then the other file copied in beside them.
    Pack::open_or_create(&dir, Some("Mixed"), Some(346))
        .unwrap()
        .save()
        .unwrap();
    std::fs::copy(other.content_path(), dir.join("Extra.3cn")).unwrap();
    std::fs::copy(other.thumbs_path(), dir.join("Extra.3th")).unwrap();
    let mut pack = Pack::open_or_create(&dir, None, None).expect("pack");
    assert!(
        pack.entries().is_empty(),
        "Extra.3cn is not the pack's own file"
    );
    let c = pack.add_background(&room("Kitchen")).expect("room");
    assert_ne!(c.0, template_block(346, 0));
    assert_eq!(c.0, template_block(346, 1));
}
