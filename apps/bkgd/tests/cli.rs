//! End-to-end checks of `mmbkgd` against the original data (skipped unless
//! `MM_CONTENT_DIR` is set).

use std::process::Command;

fn mmbkgd() -> Command {
    Command::new(env!("CARGO_BIN_EXE_mmbkgd"))
}

#[test]
fn list_and_render() {
    if std::env::var_os("MM_CONTENT_DIR").is_none() {
        eprintln!("skipping: set MM_CONTENT_DIR to run");
        return;
    }
    let out = mmbkgd().arg("list").output().unwrap();
    assert!(out.status.success());
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("Background"), "{text}");

    let dir = std::env::temp_dir().join(format!("mmbkgd-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let png = dir.join("view.png");
    let st = mmbkgd()
        .args(["render", "0", "--cam", "1", "-o"])
        .arg(&png)
        .status()
        .unwrap();
    assert!(st.success());
    let bytes = std::fs::read(&png).unwrap();
    assert!(bytes.starts_with(b"\x89PNG"));
    let st = mmbkgd()
        .args(["render", "no-such-background", "-o"])
        .arg(&png)
        .status()
        .unwrap();
    assert!(!st.success());
    std::fs::remove_dir_all(&dir).ok();
}

/// `mmbkgd pack` lists a pack's rooms and warns about one packed before every background
/// got a `BDS` (retail opens no movie using it: `BKGD::FAddTagsToTagl`).
#[test]
fn pack_warns_about_rooms_without_a_bds() {
    let dir = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("mmbkgd-pack-bds");
    let _ = std::fs::remove_dir_all(&dir);
    let room = std::fs::read(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../crates/mm-gltf/tests/fixtures/room.glb"),
    )
    .unwrap();
    let room = mm_gltf::import_room(
        &room,
        None,
        &mm_gltf::RoomOptions {
            name: Some("Old Room".into()),
            ss: 1,
            ..mm_gltf::RoomOptions::default()
        },
    )
    .unwrap();
    let mut pack = mm_gltf::Pack::open_or_create(&dir, Some("Room Pack"), Some(347)).unwrap();
    pack.add_background(&room).unwrap();
    pack.save().unwrap();
    let listed = |dir: &std::path::Path| {
        let out = mmbkgd().arg("pack").arg(dir).output().unwrap();
        assert!(out.status.success());
        String::from_utf8_lossy(&out.stderr).into_owned()
    };
    assert!(!listed(&dir).contains("warning"));

    let cn = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .find(|p| p.extension().is_some_and(|e| e == "3cn"))
        .unwrap();
    let mut doc = mm_chunky::ChunkyDoc::open(&cn).unwrap();
    let (bkgd, kids) = doc
        .chunks_with_tag(mm_core::ChunkTag::new(b"BKGD"))
        .map(|(id, c)| (id, c.kids.clone()))
        .next()
        .unwrap();
    let bds = kids
        .iter()
        .find(|k| k.id.tag == mm_core::ChunkTag::new(b"BDS "))
        .unwrap();
    doc.delete_child(bkgd, bds.id, bds.chid).unwrap();
    doc.save(&cn).unwrap();
    let err = listed(&dir);
    assert!(err.contains("\"Old Room Background\" has no BDS"), "{err}");
    let pack = mm_gltf::Pack::open_or_create(&dir, None, None).unwrap();
    assert_eq!(pack.backgrounds()[0].missing, ["BDS"]);
    std::fs::remove_dir_all(&dir).ok();
}
