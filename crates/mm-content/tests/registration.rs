//! A content pack's registration comes from its own `products.tsv`, whatever its
//! directory is called and however it is opened.

use std::path::{Path, PathBuf};

use mm_content::Library;

fn tmp(name: &str) -> PathBuf {
    let d = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("registration-{name}"));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// A pack directory: a content file and its registration.
fn pack(dir: &Path, sid: i32, title: &str) {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join("x.3cn"), b"not opened").unwrap();
    std::fs::write(
        dir.join("products.tsv"),
        format!("# a pack\n{sid}\t{title}\n"),
    )
    .unwrap();
}

fn titles(lib: &Library) -> Vec<(i32, Option<String>)> {
    lib.products()
        .iter()
        .map(|p| (p.sid, p.registered_title().map(str::to_string)))
        .collect()
}

#[test]
fn renamed_pack_keeps_its_registration() {
    let root = tmp("renamed");
    let dir = root.join("Robots copy");
    pack(&dir, 345, "Robot Pack/Robots");
    let lib = Library::open_dir(&dir).unwrap();
    assert_eq!(titles(&lib), [(345, Some("Robot Pack/Robots".into()))]);
    assert_eq!(lib.products()[0].name, "Robot Pack");
    // Added as extra content, too.
    let mut base = Library::new();
    assert_eq!(base.add_dir(&dir).unwrap(), 1);
    assert_eq!(titles(&base), [(345, Some("Robot Pack/Robots".into()))]);
}

#[test]
fn packs_side_by_side_in_a_tree() {
    let root = tmp("tree");
    let kids = root.join("Microsoft Kids");
    pack(&kids.join("Robots"), 345, "Robot Pack/Robots");
    pack(&kids.join("Renamed"), 346, "Cat Pack/Cats");
    let lib = Library::open_dir(&root).unwrap();
    let mut t = titles(&lib);
    t.sort();
    assert_eq!(
        t,
        [
            (345, Some("Robot Pack/Robots".into())),
            (346, Some("Cat Pack/Cats".into()))
        ]
    );
}

#[test]
fn pack_from_memory_with_another_folder_name() {
    let files = vec![
        ("Downloaded/x.3cn".to_string(), b"x".to_vec()),
        (
            "Downloaded/products.tsv".to_string(),
            b"345\tRobot Pack/Robots\n".to_vec(),
        ),
    ];
    let lib = Library::from_files(files).unwrap();
    assert_eq!(titles(&lib), [(345, Some("Robot Pack/Robots".into()))]);
    // The manifest is not a content file of the product.
    assert!(lib.products()[0].files().all(|(n, _)| n != "products.tsv"));
}

#[test]
fn colliding_registration_keeps_its_title() {
    let root = tmp("collide");
    pack(&root.join("A"), 345, "Robot Pack/Robots");
    pack(&root.join("B"), 345, "Other Pack/Other");
    let mut lib = Library::open_dir(root.join("A")).unwrap();
    lib.add_dir(root.join("B")).unwrap();
    let t = titles(&lib);
    assert_eq!(t[0], (345, Some("Robot Pack/Robots".into())));
    assert!(
        t[1].0 != 345 && t[1].1.as_deref() == Some("Other Pack/Other"),
        "{t:?}"
    );
}
