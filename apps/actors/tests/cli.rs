//! End-to-end CLI checks against the original content (`MM_CONTENT_DIR`);
//! skipped when unset.

use std::process::Command;

fn bin() -> Command {
    Command::new(env!("CARGO_BIN_EXE_mmactor"))
}

#[test]
fn list_info_export_render() {
    if std::env::var_os("MM_CONTENT_DIR").is_none() {
        eprintln!("MM_CONTENT_DIR not set; skipping");
        return;
    }
    let out = bin().arg("list").output().unwrap();
    assert!(out.status.success());
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(s.contains("Alexander") && s.contains("Car"));

    let out = bin().args(["info", "car"]).output().unwrap();
    assert!(out.status.success());

    let dir = std::env::temp_dir().join(format!("mmactor-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let glb = dir.join("a.glb");
    let st = bin()
        .args([
            "export",
            "Alexander",
            "--action",
            "Walk Fast *",
            "--cel",
            "3",
            "--costume",
            "1",
            "--rest",
            "-o",
        ])
        .arg(&glb)
        .status()
        .unwrap();
    assert!(st.success());
    let d = std::fs::read(&glb).unwrap();
    assert_eq!(&d[..4], b"glTF");
    assert_eq!(
        u32::from_le_bytes(d[8..12].try_into().unwrap()) as usize,
        d.len()
    );

    let obj = dir.join("car.obj");
    assert!(
        bin()
            .args(["export", "Car", "-o"])
            .arg(&obj)
            .status()
            .unwrap()
            .success()
    );
    let o = std::fs::read_to_string(&obj).unwrap();
    assert!(o.contains("mtllib car.mtl") && o.lines().any(|l| l.starts_with("f ")));

    let png = dir.join("r.png");
    assert!(
        bin()
            .args(["render", "Earth", "--size", "64", "-o"])
            .arg(&png)
            .status()
            .unwrap()
            .success()
    );
    assert_eq!(&std::fs::read(&png).unwrap()[1..4], b"PNG");
    let _ = std::fs::remove_dir_all(&dir);

    assert!(
        !bin()
            .args(["info", "no such actor"])
            .status()
            .unwrap()
            .success()
    );
}
