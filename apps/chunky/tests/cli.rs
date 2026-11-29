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
