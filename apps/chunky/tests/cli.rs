//! End-to-end tests of the `mmchunk` binary on a hand-built fixture.

use std::path::{Path, PathBuf};
use std::process::Command;

use mm_chunky::{ChunkData, ChunkyFile, ChunkyWriter, Format};
use mm_core::ChunkTag;

fn bin() -> Command {
    Command::new(env!("CARGO_BIN_EXE_mmchunk"))
}

fn tmpdir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("mmchunk-test-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn fixture(dir: &Path) -> PathBuf {
    let mvie = ChunkTag::new(b"MVIE");
    let gst = ChunkTag::new(b"GST ");
    let odd = ChunkTag::new(b"../\0");
    let mut w = ChunkyWriter::new(ChunkTag::new(b"TEST"));
    w.add(mvie, 0, ChunkData::Raw(b"root".to_vec())).unwrap();
    w.set_name(mvie, 0, "Root \"movie\"").unwrap();
    let g = mm_chunky::group::write_gst(
        mm_core::ByteOrder::Little,
        mm_core::Osk::SbWin,
        0,
        &[("a", &[]), ("b", &[])],
    )
    .unwrap();
    w.add(gst, 1, ChunkData::Raw(g)).unwrap();
    w.add(odd, 2, ChunkData::Compress(vec![0x55; 5000], Format::Kcd2))
        .unwrap();
    w.add_child((mvie, 0), (gst, 1), 0).unwrap();
    w.add_child((mvie, 0), (odd, 2), 3).unwrap();
    let p = dir.join("fixture.chk");
    std::fs::write(&p, w.finish().unwrap()).unwrap();
    p
}

fn run(cmd: &mut Command) -> String {
    let o = cmd.output().unwrap();
    assert!(
        o.status.success(),
        "{:?}: {}",
        cmd,
        String::from_utf8_lossy(&o.stderr)
    );
    String::from_utf8(o.stdout).unwrap()
}

#[test]
fn list_info_tree_dump() {
    let d = tmpdir("basic");
    let f = fixture(&d);
    let l = run(bin().arg("list").arg(&f));
    assert!(
        l.contains("MVIE") && l.contains("Root \\\"movie\\\""),
        "{l}"
    );
    let j: serde_json::Value =
        serde_json::from_str(&run(bin().args(["list", "--json", "--ctg", "GST"]).arg(&f))).unwrap();
    assert_eq!(j.as_array().unwrap().len(), 1);
    assert!(run(bin().arg("info").arg(&f)).contains("consistency   ok"));
    let t = run(bin().arg("tree").arg(&f));
    assert!(t.contains("└── #3"), "{t}");
    assert!(run(bin().args(["tree", "--dot"]).arg(&f)).starts_with("digraph"));
    let g = run(bin().arg("dump").arg(&f).args(["GST", "1"]));
    assert!(g.contains("GST:") && g.contains("\"b\""), "{g}");
    assert!(run(bin().arg("dump").arg(&f).args(["MVIE", "0"])).contains("|root|"));
}

#[test]
fn extract_pack_roundtrip_and_safe_names() {
    let d = tmpdir("roundtrip");
    let f = fixture(&d);
    for raw in [false, true] {
        let out = d.join(if raw { "raw" } else { "dec" });
        let mut c = bin();
        c.arg("extract").arg(&f).arg("-o").arg(&out);
        if raw {
            c.arg("--raw");
        }
        run(&mut c);
        // every extracted file lies inside the output directory
        for e in walk(&out) {
            assert!(e.starts_with(&out), "{}", e.display());
        }
        assert!(out.join("%2E%2E%2F%00").is_dir());
        let packed = d.join("packed.chk");
        run(bin().arg("pack").arg(&out).arg("-o").arg(&packed));
        let a = ChunkyFile::open(&f).unwrap();
        let b = ChunkyFile::open(&packed).unwrap();
        assert_eq!(a.len(), b.len());
        for (x, y) in a.chunks().iter().zip(b.chunks()) {
            assert_eq!(
                (x.id, &x.name, &x.kids, x.flags),
                (y.id, &y.name, &y.kids, y.flags)
            );
            assert_eq!(a.data(x).unwrap(), b.data(y).unwrap());
        }
        // the original file was written by the same encoder: byte identical
        assert_eq!(std::fs::read(&f).unwrap(), std::fs::read(&packed).unwrap());
    }
}

#[test]
fn pack_refuses_path_traversal() {
    let d = tmpdir("evil");
    std::fs::write(d.join("secret"), b"x").unwrap();
    let m = d.join("m");
    std::fs::create_dir_all(&m).unwrap();
    std::fs::write(
        m.join("manifest.json"),
        r#"{"format":"mmchunk-manifest","version":1,"creator":"TEST",
            "chunks":[{"ctg":"EVIL","cno":1,"file":"../secret","storage":"raw"}]}"#,
    )
    .unwrap();
    let o = bin()
        .arg("pack")
        .arg(&m)
        .arg("-o")
        .arg(d.join("o.chk"))
        .output()
        .unwrap();
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("unsafe path"));
}

fn walk(p: &Path) -> Vec<PathBuf> {
    let mut v = Vec::new();
    for e in std::fs::read_dir(p).unwrap().flatten() {
        let path = e.path();
        if path.is_dir() {
            v.extend(walk(&path));
        }
        v.push(path);
    }
    v
}

fn fail(cmd: &mut Command) -> String {
    let o = cmd.output().unwrap();
    assert!(!o.status.success(), "{cmd:?} unexpectedly succeeded");
    String::from_utf8_lossy(&o.stderr).into_owned()
}

#[cfg(unix)]
#[test]
fn extract_never_writes_through_symlinks() {
    use std::os::unix::fs::symlink;
    let d = tmpdir("symlinks");
    let f = fixture(&d);
    let outside = d.join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("keep"), b"keep").unwrap();
    let out = d.join("out");
    std::fs::create_dir_all(&out).unwrap();
    // a planted manifest.json symlink is replaced, not followed
    symlink(outside.join("keep"), out.join("manifest.json")).unwrap();
    // a planted file symlink inside a tag directory is replaced, not followed
    std::fs::create_dir_all(out.join("MVIE")).unwrap();
    symlink(outside.join("keep"), out.join("MVIE/00000000.bin")).unwrap();
    run(bin().arg("extract").arg(&f).arg("-o").arg(&out));
    assert_eq!(std::fs::read(outside.join("keep")).unwrap(), b"keep");
    assert!(
        !std::fs::symlink_metadata(out.join("manifest.json"))
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(
        std::fs::read(out.join("MVIE/00000000.bin")).unwrap(),
        b"root"
    );
    // a planted directory symlink is refused
    let out2 = d.join("out2");
    std::fs::create_dir_all(&out2).unwrap();
    symlink(&outside, out2.join("GST_")).unwrap();
    let e = fail(bin().arg("extract").arg(&f).arg("-o").arg(&out2));
    assert!(e.contains("symbolic link"), "{e}");
    assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 1);
}

#[test]
fn filtered_extract_packs_and_output_is_capped() {
    let d = tmpdir("filtered");
    let f = fixture(&d);
    let out = d.join("mvie");
    let o = bin()
        .args(["extract", "--ctg", "MVIE"])
        .arg(&f)
        .arg("-o")
        .arg(&out)
        .output()
        .unwrap();
    assert!(o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("dropped 2 child links"));
    let packed = d.join("mvie.chk");
    run(bin().arg("pack").arg(&out).arg("-o").arg(&packed));
    let b = ChunkyFile::open(&packed).unwrap();
    assert_eq!(b.len(), 1);
    assert!(b.validate().is_empty());
    // the KCD2 chunk unpacks to 5000 bytes
    let e = fail(
        bin()
            .args(["extract", "--max-output", "4K"])
            .arg(&f)
            .arg("-o")
            .arg(d.join("capped")),
    );
    assert!(e.contains("--max-output"), "{e}");
    run(bin()
        .args(["extract", "--max-output", "8K"])
        .arg(&f)
        .arg("-o")
        .arg(d.join("ok")));
}

#[test]
fn extract_skips_duplicate_entries() {
    let d = tmpdir("dups");
    let t = ChunkTag::new(b"AAAA");
    let mut w = ChunkyWriter::new(ChunkTag::new(b"TEST"));
    w.add(t, 1, ChunkData::Raw(b"first".to_vec())).unwrap();
    w.add(t, 2, ChunkData::Raw(b"second".to_vec())).unwrap();
    let mut bytes = w.finish().unwrap();
    // renumber entry 1 to 1: two AAAA/1 entries
    let cf = ChunkyFile::from_bytes(bytes.clone()).unwrap();
    let at = cf.header().index_offset as usize + 20 + cf.index_entry_offset(1).unwrap() + 4;
    bytes[at..at + 4].copy_from_slice(&1u32.to_le_bytes());
    let p = d.join("dup.chk");
    std::fs::write(&p, &bytes).unwrap();
    let out = d.join("out");
    let o = bin()
        .arg("extract")
        .arg(&p)
        .arg("-o")
        .arg(&out)
        .output()
        .unwrap();
    assert!(o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("duplicate"));
    assert_eq!(
        std::fs::read(out.join("AAAA/00000001.bin")).unwrap(),
        b"first"
    );
    run(bin().arg("pack").arg(&out).arg("-o").arg(d.join("re.chk")));
}

#[test]
fn hex_looking_tags_roundtrip_and_deep_trees_are_capped() {
    let d = tmpdir("deep");
    let t = ChunkTag::new(b"AAAA");
    let hexish = ChunkTag::new(b"0x12");
    let mut w = ChunkyWriter::new(ChunkTag::new(b"TEST"));
    let n = 3000u32;
    for i in 0..n {
        w.add(t, i, ChunkData::Raw(Vec::new())).unwrap();
    }
    for i in 0..n - 1 {
        w.add_child((t, i), (t, i + 1), 0u32).unwrap();
    }
    w.add(hexish, 1, ChunkData::Raw(b"hex-looking".to_vec()))
        .unwrap();
    let p = d.join("deep.chk");
    std::fs::write(&p, w.finish().unwrap()).unwrap();

    let tree = run(bin().arg("tree").arg(&p));
    assert!(tree.lines().count() < 100, "default depth caps the output");
    assert!(tree.contains("past --depth 64"), "{tree}");
    let full = run(bin().args(["tree", "--depth", "5000"]).arg(&p));
    assert_eq!(full.lines().count() as u32, n + 1);
    // the prefix grows four columns per level
    assert!(full.lines().nth(n as usize - 1).unwrap().chars().count() as u32 >= 4 * (n - 2));

    let out = d.join("out");
    run(bin().arg("extract").arg(&p).arg("-o").arg(&out));
    let m = std::fs::read_to_string(out.join("manifest.json")).unwrap();
    assert!(
        m.contains("\"0x30783132\""),
        "printable 0x12 is written as hex"
    );
    let packed = d.join("re.chk");
    run(bin().arg("pack").arg(&out).arg("-o").arg(&packed));
    let b = ChunkyFile::open(&packed).unwrap();
    assert_eq!(&*b.data_of(hexish, 1).unwrap(), b"hex-looking");
    assert!(b.get(ChunkTag(0x12), 1).is_none());
    let l = run(bin().args(["list", "--ctg", "0x30783132"]).arg(&packed));
    assert!(l.contains("1 of"), "{l}");
}
