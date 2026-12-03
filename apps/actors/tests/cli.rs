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
    // Indexed: fewer vertices than triangle corners, one normal per vertex, and smooth
    // normals (not every face's three corners share one normal).
    let count = |p: &str| o.lines().filter(|l| l.starts_with(p)).count();
    let (v, vn, f) = (count("v "), count("vn "), count("f "));
    assert_eq!(v, vn);
    assert!(v < f * 3, "{v} vertices for {f} faces");
    let normals: Vec<&str> = o.lines().filter(|l| l.starts_with("vn ")).collect();
    let distinct: std::collections::HashSet<_> = normals.iter().collect();
    assert!(distinct.len() > f / 2, "smooth normals vary per vertex");
    // No grey placeholder: every part draws with a template material (inherited when a
    // part has none of its own).
    let mtl = std::fs::read_to_string(dir.join("car.mtl")).unwrap();
    assert!(!mtl.contains("brender_default"), "{mtl}");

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
    for args in [["--wire", "--projection=perspective"], ["--costume", "1"]] {
        assert!(
            bin()
                .args(["render", "Alexander", "--size", "48"])
                .args(args)
                .arg("-o")
                .arg(&png)
                .status()
                .unwrap()
                .success()
        );
    }
    let _ = std::fs::remove_dir_all(&dir);

    assert!(
        !bin()
            .args(["info", "no such actor"])
            .status()
            .unwrap()
            .success()
    );
}

/// `mmactor import` tells FBX by its bytes (here under a `.dat` name), and `--anim`
/// adds the animations of FBX files holding only the skeleton and a stack, as Unreal
/// exports animation sequences. Needs no content.
#[test]
fn import_fbx_by_content_and_animation_files() {
    use mm_gltf::fbx::tree::{Limits, Prop, parse, write_binary};
    let fixtures = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../crates/mm-gltf/tests/fixtures/ue_robot.fbx");
    let data = std::fs::read(&fixtures).unwrap();
    let dir = std::env::temp_dir().join(format!("mmactor-fbx-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let dat = dir.join("robot.dat");
    std::fs::write(&dat, &data).unwrap();
    let out = bin()
        .arg("import")
        .arg(&dat)
        .arg("--pack")
        .arg(dir.join("Pack"))
        .output()
        .unwrap();
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(s.contains("added actor \"UE Robot\""), "{s}");
    assert!(
        s.contains("action \"Walk\": 6 cels  moves 10.0 units"),
        "{s}"
    );

    // The mesh without animations, and each stack in a file of its own (no mesh).
    let doc = parse(&data, &Limits::default()).unwrap();
    let split = |keep: &dyn Fn(&mm_gltf::fbx::tree::Node) -> bool| {
        let mut d = doc.clone();
        let mut gone = std::collections::HashSet::new();
        for r in &mut d.roots {
            if r.name == "Objects" {
                r.children.retain(|o| {
                    let k = keep(o);
                    if !k {
                        gone.insert(o.props[0].as_i64().unwrap());
                    }
                    k
                });
            }
        }
        for r in &mut d.roots {
            if r.name == "Connections" {
                r.children.retain(|c| {
                    !gone.contains(&c.props[1].as_i64().unwrap())
                        && !gone.contains(&c.props[2].as_i64().unwrap())
                });
            }
        }
        write_binary(&d, 7500, Some(32))
    };
    let mesh = dir.join("SK_Robot.fbx");
    std::fs::write(&mesh, split(&|o| !o.name.starts_with("Animation"))).unwrap();
    let mut anims = Vec::new();
    for name in ["Walk", "Wave"] {
        let f = dir.join(format!("A_{name}.fbx"));
        let other = |o: &mm_gltf::fbx::tree::Node| {
            o.props.get(1).and_then(Prop::as_str).is_some_and(|n| {
                n.starts_with("Robot|") && !n.starts_with(&format!("Robot|{name}"))
            })
        };
        std::fs::write(
            &f,
            split(&|o| {
                o.name != "Geometry"
                    && !(o.name.starts_with("AnimationStack")
                        || o.name.starts_with("AnimationLayer"))
                    || (o.name.starts_with("Animation") && !other(o))
            }),
        )
        .unwrap();
        anims.push(f);
    }
    let out = bin()
        .arg("import")
        .arg(&mesh)
        .arg("--anim")
        .arg(&anims[0])
        .arg("--anim")
        .arg(&anims[1])
        .arg("--pack")
        .arg(dir.join("Pack2"))
        .output()
        .unwrap();
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        s.contains("action \"Walk\": 6 cels  moves 10.0 units"),
        "{s}"
    );
    assert!(s.contains("action \"Wave\": 6 cels  stationary"), "{s}");
    assert!(!s.contains("At Rest"), "{s}");
    let _ = std::fs::remove_dir_all(&dir);
}
