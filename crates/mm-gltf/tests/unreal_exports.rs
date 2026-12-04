//! Real Unreal Engine exports (made by `scripts/unreal/export_samples.sh` into
//! `target/unreal/out`; Epic's content under the Unreal Engine EULA, never committed):
//! each FBX imported and compared with the same asset exported by Unreal's glTF exporter.
//! Skipped without `MM_UE_EXPORTS` (the directory). Checked against UE 5.8.4.
//!
//! Where the two exporters disagree by design, the test says so: Unreal's glTF exporter
//! evaluates a sequence on its preview mesh (bone translations retargeted to that mesh's
//! proportions) with root motion locked, while its FBX exporter writes the sequence's raw
//! tracks, root motion included (which the importer turns into the action's travel).

use std::path::{Path, PathBuf};

use mm_chunky::{ChunkyDoc, ChunkyFile};
use mm_core::{ChunkNumber, ChunkTag};
use mm_gltf::fbx::Named;
use mm_gltf::render::{Shot, camera_for, pose_bounds, render_pose};
use mm_gltf::{ImportOptions, Imported, RoomOptions, import, import_room};
use mm_model::{ActorTemplate, NewTemplate, WriteOptions};

fn dir() -> Option<PathBuf> {
    std::env::var_os("MM_UE_EXPORTS").map(PathBuf::from)
}

fn load(t: &NewTemplate) -> (ChunkyFile, ActorTemplate) {
    let mut doc = ChunkyDoc::new(ChunkTag::new(b"CHMR"));
    t.write(
        &mut doc,
        ChunkNumber(0x1000),
        WriteOptions { compress: false },
    )
    .expect("writes");
    let file = ChunkyFile::from_bytes(doc.to_bytes().expect("bytes")).expect("parses");
    let a = ActorTemplate::load(&file, 0x1000).expect("loads");
    (file, a)
}

fn read(d: &Path, name: &str) -> Vec<u8> {
    std::fs::read(d.join(name)).unwrap_or_else(|e| panic!("{name}: {e}"))
}

fn summary(what: &str, imp: &Imported) {
    let t = &imp.template;
    eprintln!(
        "  {what}: {:?}, {} parts, {} actions {:?}, {} warnings",
        t.name,
        t.parents.len(),
        t.actions.len(),
        t.actions
            .iter()
            .map(|a| (a.name.as_str(), a.cels.len()))
            .collect::<Vec<_>>(),
        imp.warnings.len()
    );
    for w in &imp.warnings {
        eprintln!("    warning: {w}");
    }
}

/// Worst fraction of differing pixels over a few cels of every action, each drawn with
/// the same camera (fitted to the first template's pose).
fn render_diff(a: &NewTemplate, b: &NewTemplate) -> (usize, f64, f64) {
    let (fa, ta) = load(a);
    let (fb, tb) = load(b);
    let (w, h) = (160u32, 120u32);
    let (mut frames, mut worst, mut sum) = (0, 0.0f64, 0.0);
    for action in 0..ta.actions.len().min(tb.actions.len()) {
        let n = ta.actions[action]
            .cels
            .len()
            .min(tb.actions[action].cels.len()) as i64;
        let mut cels = vec![0, n / 2, n - 1];
        cels.dedup();
        for cel in cels {
            for yaw in [0.5f32, 2.6] {
                let shot = Shot {
                    action,
                    cel,
                    costume: 0,
                    yaw,
                    pitch: 0.25,
                };
                let Some(bx) = pose_bounds(&fa, &ta, &shot).expect("bounds") else {
                    continue;
                };
                let cam = camera_for(bx, &shot, w as f32 / h as f32);
                let x = render_pose(&fa, &ta, &shot, w, h, Some(cam)).expect("render");
                let y = render_pose(&fb, &tb, &shot, w, h, Some(cam)).expect("render");
                let (x, y) = (x.indices().expect("indexed"), y.indices().expect("indexed"));
                let d = x.iter().zip(y).filter(|(p, q)| p != q).count() as f64 / x.len() as f64;
                if std::env::var_os("MM_UE_VERBOSE").is_some() {
                    eprintln!(
                        "    {:?} cel {cel} yaw {yaw}: {:.3}%",
                        ta.actions[action].name,
                        d * 100.0
                    );
                }
                frames += 1;
                worst = worst.max(d);
                sum += d;
            }
        }
    }
    (frames, worst, sum / frames.max(1) as f64)
}

#[test]
fn unreal_fbx_matches_unreal_gltf() {
    let Some(d) = dir() else {
        eprintln!("MM_UE_EXPORTS not set; skipping");
        return;
    };
    let opts = ImportOptions::default();
    // Static meshes (props) and the skeletal mesh at rest.
    for stem in [
        "SM_ChamferCube",
        "SM_Ramp",
        "SM_Cylinder",
        "SM_Cube",
        "SM_Plane",
        "SKM_Manny_Simple",
        "SKM_Quinn_Simple",
    ] {
        eprintln!("{stem}");
        let f = import(&read(&d, &format!("{stem}.fbx")), None, &opts).expect("FBX imports");
        let g = import(&read(&d, &format!("{stem}.glb")), None, &opts).expect("glTF imports");
        summary("fbx ", &f);
        summary("gltf", &g);
        let (n, worst, mean) = render_diff(&f.template, &g.template);
        eprintln!(
            "  {n} frames: worst {:.3}%, mean {:.3}% differing pixels",
            worst * 100.0,
            mean * 100.0
        );
        assert_eq!(f.template.parents, g.template.parents, "{stem}: parts");
        assert!(worst <= 0.001, "{stem}: FBX and glTF differ");
        if stem.starts_with("SM_") {
            assert_eq!(f.template.name, stem, "the mesh names the prop");
            assert!(
                f.warnings.iter().any(|w| w.contains("collision")),
                "{stem}: Unreal's UCX_ collision hull is left out"
            );
        }
    }
    // Animation sequences: the mesh with one sequence per file (Unreal's layout), and the
    // sequence exported with its preview mesh, against the glTF export of the sequence.
    for stem in ["MM_Idle", "MF_Unarmed_Walk_Fwd", "MF_Unarmed_Jog_Fwd"] {
        eprintln!("{stem}");
        let anim = read(&d, &format!("{stem}.fbx"));
        // The sequence's preview mesh (what its glTF and "with mesh" exports hold).
        let mesh_name = std::fs::read_to_string(d.join(format!("{stem}.mesh")))
            .expect("preview mesh name")
            .trim()
            .to_string();
        let mesh = read(&d, &format!("{mesh_name}.fbx"));
        let split = mm_gltf::fbx::import_with_animations(
            Named {
                name: &mesh_name,
                data: &mesh,
            },
            &[Named {
                name: stem,
                data: &anim,
            }],
            None,
            &opts,
        )
        .expect("mesh + animation file");
        let with_mesh_data = read(&d, &format!("{stem}_with_mesh.fbx"));
        let with_mesh = mm_gltf::fbx::import_with_animations(
            Named {
                name: stem,
                data: &with_mesh_data,
            },
            &[],
            None,
            &opts,
        )
        .expect("FBX");
        let g = import(&read(&d, &format!("{stem}.glb")), None, &opts).expect("glTF");
        summary("fbx mesh + anim file", &split);
        summary("fbx with mesh       ", &with_mesh);
        summary("gltf                ", &g);
        // A mesh file plus a sequence file reads as the sequence exported with its mesh,
        // and the file names the "Unreal Take".
        let (_, worst, _) = render_diff(&split.template, &with_mesh.template);
        assert_eq!(worst, 0.0, "{stem}: mesh + animation file vs one file");
        assert_eq!(split.template.actions[0].name, stem);
        let (n, worst, mean) = render_diff(&with_mesh.template, &g.template);
        eprintln!(
            "  FBX vs glTF, {n} frames: worst {:.3}%, mean {:.3}% differing pixels",
            worst * 100.0,
            mean * 100.0
        );
        let travel = |t: &NewTemplate| {
            t.actions[0]
                .cels
                .iter()
                .map(|c| f64::from(c.distance) / 65536.0)
                .sum::<f64>()
        };
        eprintln!(
            "  travel: FBX {:.1} units, glTF {:.1}",
            travel(&with_mesh.template),
            travel(&g.template)
        );
        match stem {
            // Quinn's own sequence: the same pictures (the actor is drawn at its root).
            // The FBX's `root` moves 4.5 m forward, which becomes the action's travel
            // (about 50 units); the glTF's is locked (its 25 are the pelvis's sway).
            "MF_Unarmed_Walk_Fwd" => {
                assert!(worst <= 0.002, "{stem}: {worst}");
                let t = travel(&with_mesh.template);
                assert!((45.0..55.0).contains(&t), "{stem}: travel {t}");
            }
            // Root motion (10.6 m forward on `root` in the FBX; locked in the glTF):
            // the FBX's becomes the action's travel.
            "MF_Unarmed_Jog_Fwd" => assert!(travel(&with_mesh.template) > 100.0),
            // Manny's sequence on Quinn: the glTF's pelvis is retargeted (×1.029, Quinn's
            // pelvis height over Manny's), the FBX keeps the track as authored.
            _ => {}
        }
    }
    // The level as a room.
    eprintln!("MMRoom");
    let ropts = RoomOptions::default();
    let fbx_room = import_room(&read(&d, "MMRoom.fbx"), None, &ropts).expect("FBX room");
    let gltf_room = import_room(&read(&d, "MMRoom.glb"), None, &ropts).expect("glTF room");
    for (f, r) in [("MMRoom.fbx", &fbx_room), ("MMRoom.glb", &gltf_room)] {
        eprintln!(
            "  {f}: views {:?}, floor {:.3} m, {} warnings",
            r.view_names,
            r.floor,
            r.warnings.len()
        );
        for w in &r.warnings {
            eprintln!("    warning: {w}");
        }
        for l in &r.background.lights {
            eprintln!(
                "    light {:?} at {:?}",
                l.light_type,
                l.matrix.m[3].map(|v| v.to_f64())
            );
        }
    }
    // The cameras by their actors' names (Unreal's glTF names them after the component),
    // the collision hulls of the placed meshes left out.
    assert_eq!(fbx_room.view_names, ["Front", "Corner"]);
    assert_eq!(gltf_room.view_names.len(), 2);
    assert!(fbx_room.warnings.iter().any(|w| w.contains("collision")));
    // The same views, in the same order, and pictures.
    for i in 0..2 {
        let (va, vb) = (
            &fbx_room.background.views[i],
            &gltf_room.background.views[i],
        );
        let mut worst = 0.0f64;
        for r in 0..4 {
            for c in 0..3 {
                worst = worst.max(
                    (va.camera.matrix.m[r][c].to_f64() - vb.camera.matrix.m[r][c].to_f64()).abs(),
                );
            }
        }
        let (pa, pb) = (&fbx_room.truecolor[i], &gltf_room.truecolor[i]);
        if let Some(out) = std::env::var_os("MM_UE_SAVE") {
            for (what, p) in [("fbx", pa), ("gltf", pb)] {
                image::RgbaImage::from_raw(p.width, p.height, p.rgba.clone())
                    .expect("image")
                    .save(Path::new(&out).join(format!("room-view{i}-{what}.png")))
                    .expect("save");
            }
        }
        let n = (pa.width * pa.height) as usize;
        let differ = (0..n)
            .filter(|&k| (0..3).any(|c| pa.rgba[k * 4 + c].abs_diff(pb.rgba[k * 4 + c]) > 8))
            .count();
        eprintln!(
            "  view {i} {:?}: camera matrices differ by {worst:.4}, fov {} vs {}, {:.3}% of pixels differ",
            fbx_room.view_names[i],
            va.camera.fov.0,
            vb.camera.fov.0,
            differ as f64 * 100.0 / n as f64
        );
        assert!(worst < 2e-3, "view {i}: camera");
        assert!((i32::from(va.camera.fov.0) - i32::from(vb.camera.fov.0)).abs() <= 2);
    }
}
