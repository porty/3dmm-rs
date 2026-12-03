//! The importer's oracle: shipped templates exported to glTF by our exporter and imported
//! back must look the same, drawn by BRender (indexed, faithful) with the same camera,
//! across several actions, cels and costumes. Skipped without `MM_CONTENT_DIR`.

use mm_gltf::fbx::Named;
use mm_gltf::render::{Shot, camera_for, pose_bounds, render_pose};
use mm_gltf::{ImportOptions, export_template, import};
use mm_model::ActorTemplate;

fn library() -> Option<mm_content::Library> {
    std::env::var_os("MM_CONTENT_DIR")?;
    Some(mm_content::Library::from_env().expect("MM_CONTENT_DIR opens"))
}

/// Pixels that may differ per frame (of 160×120 = 19,200): edge pixels where a vertex
/// moved by a 16.16 rounding step flip between two faces.
const MAX_DIFF_FRACTION: f64 = 0.002;

struct Outcome {
    frames: usize,
    worst: f64,
    total_diff: usize,
    total_px: usize,
    worst_matrix: f64,
}

fn round_trip(lib: &mm_content::Library, name: &str) -> Outcome {
    let e = lib
        .find_template(name)
        .unwrap_or_else(|| panic!("{name}"))
        .clone();
    let r = lib.open_entry(&e).expect("open");
    let t = ActorTemplate::load(&r.file, e.tag.cno).expect("load");
    let glb = export_template(&t, &r.file).expect("export");
    let imp = import(&glb, None, &ImportOptions::default()).expect("import");
    assert_eq!(imp.template.name, t.name);
    // Through a content pack, read back by the library as an add-on product.
    let dir = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("round-trip")
        .join("RoundTrip");
    let mut pack = mm_gltf::Pack::open_or_create(&dir, None, Some(900)).expect("pack");
    pack.add(&imp.template, imp.kind).expect("add to pack");
    pack.save().expect("save pack");
    let packed = mm_content::Library::open_dir(&dir).expect("pack library");
    let pe = packed.find_template(&t.name).expect("in the pack").clone();
    assert_eq!(pe.tag.sid, 900);
    let pr = packed.open_entry(&pe).expect("open");
    let file = (*pr.file).clone();
    let u = ActorTemplate::load(&file, pe.tag.cno).expect("load imported");

    assert_eq!(u.header.flags, t.header.flags, "{name}: flags");
    assert_eq!(u.header.rest, t.header.rest, "{name}: rest");
    assert_eq!(u.actions.len(), t.actions.len(), "{name}: actions");
    for (a, b) in t.actions.iter().zip(&u.actions) {
        assert_eq!(a.name, b.name);
        assert_eq!(a.flags, b.flags, "{name}/{}: flags", a.name);
        assert_eq!(a.cels.len(), b.cels.len(), "{name}/{}: cels", a.name);
        for (x, y) in a.cels.iter().zip(&b.cels) {
            assert_eq!(x.distance, y.distance, "{name}/{}: dwr", a.name);
        }
    }
    assert_eq!(u.set_count, t.set_count, "{name}: sets");
    assert_eq!(u.part_sets, t.part_sets, "{name}: part sets");
    for s in 0..t.set_count {
        assert_eq!(
            u.costume_count(s),
            t.costume_count(s),
            "{name}: costumes of set {s}"
        );
        // CMTL by CMTL: a slot for every part of the set (retail's CMTL::Pbmtl reads each
        // one unchecked), each with the same MTRL, texture and accessory.
        let members = t.part_sets.iter().filter(|&&p| p as usize == s).count();
        for c in 0..t.costume_count(s) {
            let a = &t.custom_materials[&t.costumes[s][c]];
            let b = &u.custom_materials[&u.costumes[s][c]];
            assert_eq!(b.parts.len(), members, "{name}: set {s} choice {c}: slots");
            for (k, (x, y)) in a.parts.iter().zip(&b.parts).take(members).enumerate() {
                let at = format!("{name}: set {s} choice {c} slot {k}");
                let (Some(xm), Some(ym)) = (&x.material, &y.material) else {
                    panic!(
                        "{at}: MTRL {:?} became {:?}",
                        x.material.is_some(),
                        y.material.is_some()
                    );
                };
                assert_eq!(xm.record, ym.record, "{at}: MTRLF");
                assert_eq!(xm.texture.is_some(), ym.texture.is_some(), "{at}: TMAP");
                if let (Some(tx), Some(ty)) = (xm.texture, ym.texture) {
                    let pixels = |f: &mm_chunky::ChunkyFile, id: mm_chunky::ChunkId| {
                        let t = mm_image::Tmap::parse(&f.data_of(id.tag, id.number).expect("TMAP"))
                            .expect("TMAP");
                        let i = t.to_image().expect("TMAP");
                        (i.width, i.height, i.pixels)
                    };
                    // Texels in the shared range (and holes) come back exactly; the few
                    // shipped texels outside it are remapped into it by design.
                    let (pa, pb) = (pixels(&r.file, tx), pixels(&file, ty));
                    assert_eq!((pa.0, pa.1), (pb.0, pb.1), "{at}: TMAP size");
                    let kept = |i: u8| i == 0 || (10..=155).contains(&i);
                    let bad =
                        pa.2.iter()
                            .zip(&pb.2)
                            .filter(|&(a, b)| kept(*a) && a != b)
                            .count();
                    assert_eq!(bad, 0, "{at}: TMAP texels");
                }
                assert_eq!(xm.texture_transform, ym.texture_transform, "{at}: TXXF");
                // Accessories come back prepared (the renders compare their geometry).
                assert_eq!(x.model.is_some(), y.model.is_some(), "{at}: accessory");
                if let (Some(xa), Some(ya)) = (&x.model, &y.model) {
                    assert_eq!(xa.1.faces.len(), ya.1.faces.len(), "{at}: accessory faces");
                }
            }
        }
    }

    // Body part matrices (template space) at every cel of every action.
    let mut worst_matrix = 0.0f64;
    for ai in 0..t.actions.len() {
        for cel in 0..t.actions[ai].cels.len() as i64 {
            let pa = t.pose(ai, cel).expect("pose");
            let pb = u.pose(ai, cel).expect("pose");
            // Imported parts may be more (split shear frames are not parts, so equal).
            for p in &pa {
                if let Some(q) = pb.iter().find(|q| q.part == p.part) {
                    for (x, y) in p.world.m.iter().flatten().zip(q.world.m.iter().flatten()) {
                        worst_matrix = worst_matrix.max(f64::from((x - y).abs()));
                    }
                }
            }
        }
    }

    let (w, h) = (160u32, 120u32);
    let mut out = Outcome {
        frames: 0,
        worst: 0.0,
        total_diff: 0,
        total_px: 0,
        worst_matrix,
    };
    let n_actions = t.actions.len();
    let mut actions: Vec<usize> = vec![0, n_actions / 2, n_actions - 1];
    actions.dedup();
    let costumes: Vec<usize> = {
        let c = t.costume_count(0).max(1);
        let mut v = vec![0, c - 1];
        v.dedup();
        v
    };
    for &action in &actions {
        let n = t.actions[action].cels.len() as i64;
        let mut cels = vec![0, n / 2, n - 1];
        cels.dedup();
        for &cel in &cels {
            for &costume in &costumes {
                for yaw in [0.5f32, 2.6] {
                    let shot = Shot {
                        action,
                        cel,
                        costume,
                        yaw,
                        pitch: 0.25,
                    };
                    let Some(b) = pose_bounds(&r.file, &t, &shot).expect("bounds") else {
                        continue;
                    };
                    let cam = camera_for(b, &shot, w as f32 / h as f32);
                    let a = render_pose(&r.file, &t, &shot, w, h, Some(cam)).expect("render");
                    let c = render_pose(&file, &u, &shot, w, h, Some(cam)).expect("render");
                    let (a, c) = (a.indices().expect("indexed"), c.indices().expect("indexed"));
                    let diff = a.iter().zip(c).filter(|(x, y)| x != y).count();
                    let f = diff as f64 / a.len() as f64;
                    out.frames += 1;
                    out.total_diff += diff;
                    out.total_px += a.len();
                    out.worst = out.worst.max(f);
                    assert!(
                        f <= MAX_DIFF_FRACTION,
                        "{name}: action {action} cel {cel} costume {costume} yaw {yaw}: {diff} pixels differ"
                    );
                }
            }
        }
    }
    out
}

#[test]
fn shipped_templates_survive_gltf() {
    let Some(lib) = library() else {
        eprintln!("MM_CONTENT_DIR not set; skipping");
        return;
    };
    let _ = std::fs::remove_dir_all(
        std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("round-trip"),
    );
    let all_names: Vec<String> = lib.templates().map(|e| e.name.clone()).collect();
    let names: Vec<&str> = if std::env::var_os("MM_ROUND_TRIP_ALL").is_some() {
        all_names.iter().map(String::as_str).collect()
    } else {
        vec![
            "Airplane",
            "Cube",
            "Explosio",
            "Gabriel",
            "Wanda",
            "Henry",
            "S'kelly",
            "Sasha the Dog",
            "Car",
        ]
    };
    let mut all = (0usize, 0usize, 0usize);
    for name in names {
        if lib.find_template(name).is_none() {
            continue;
        }
        let o = round_trip(&lib, name);
        eprintln!(
            "{name:16} {:3} frames, worst {:.4}% differing pixels, mean {:.4}%, worst matrix error {:.2e}",
            o.frames,
            o.worst * 100.0,
            o.total_diff as f64 * 100.0 / o.total_px.max(1) as f64,
            o.worst_matrix
        );
        all.0 += o.frames;
        all.1 += o.total_diff;
        all.2 += o.total_px;
    }
    eprintln!(
        "all: {} frames, {:.4}% differing pixels",
        all.0,
        all.1 as f64 * 100.0 / all.2.max(1) as f64
    );
}

/// Pixels that may differ per frame between the FBX and Blender's own glTF export of the
/// same scene: single precision, and a frame's own axes chosen differently.
const MAX_FBX_VS_BLENDER_GLTF: f64 = 0.005;

/// How much more the FBX may differ from the shipped template, on average, than Blender's
/// own glTF of the scene does. Blender's glTF importer loses some of the original by
/// itself (single precision; a few sheared poses, as Gabriel's Faint), and the FBX must
/// lose nothing more.
const MAX_FBX_LOSS_OVER_BLENDER: f64 = 0.005;

/// Rendered differences of `u` (in `fu`) from `t` (in `ft`) over cels of every action:
/// (frames, worst fraction, mean fraction), and each frame over 1% when verbose.
fn diff_frames(
    label: &str,
    ft: &mm_chunky::ChunkyFile,
    t: &ActorTemplate,
    fu: &mm_chunky::ChunkyFile,
    u: &ActorTemplate,
) -> (usize, f64, f64) {
    let (w, h) = (160u32, 120u32);
    let (mut frames, mut diff_all, mut px_all, mut worst) = (0, 0, 0, 0.0f64);
    for action in 0..t.actions.len() {
        // The same action by name (exporters may order them differently).
        let Some(other) = u
            .actions
            .iter()
            .position(|a| a.name == t.actions[action].name)
        else {
            panic!("{label}: no action {:?}", t.actions[action].name);
        };
        let n = t.actions[action]
            .cels
            .len()
            .min(u.actions[other].cels.len()) as i64;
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
                let Some(b) = pose_bounds(ft, t, &shot).expect("bounds") else {
                    continue;
                };
                let cam = camera_for(b, &shot, w as f32 / h as f32);
                let a = render_pose(ft, t, &shot, w, h, Some(cam)).expect("render");
                let c = render_pose(
                    fu,
                    u,
                    &Shot {
                        action: other,
                        ..shot
                    },
                    w,
                    h,
                    Some(cam),
                )
                .expect("render");
                let (a, c) = (a.indices().expect("indexed"), c.indices().expect("indexed"));
                let d = a.iter().zip(c).filter(|(x, y)| x != y).count();
                if std::env::var_os("MM_FBX_VERBOSE").is_some() && d * 100 > a.len() {
                    eprintln!(
                        "  {label}: {:?} cel {cel} yaw {yaw}: {:.2}%",
                        t.actions[action].name,
                        d as f64 * 100.0 / a.len() as f64
                    );
                }
                frames += 1;
                diff_all += d;
                px_all += a.len();
                worst = worst.max(d as f64 / a.len() as f64);
            }
        }
    }
    (frames, worst, diff_all as f64 / px_all.max(1) as f64)
}

fn written(t: &mm_model::NewTemplate) -> (mm_chunky::ChunkyFile, ActorTemplate) {
    let mut doc = mm_chunky::ChunkyDoc::new(mm_core::ChunkTag::new(b"CHMR"));
    t.write(
        &mut doc,
        mm_core::ChunkNumber(0x1000),
        mm_model::WriteOptions { compress: false },
    )
    .expect("write");
    let file = mm_chunky::ChunkyFile::from_bytes(doc.to_bytes().expect("bytes")).expect("parse");
    let u = ActorTemplate::load(&file, 0x1000).expect("load");
    (file, u)
}

/// Shipped templates exported to glTF, brought through Blender into FBX with Unreal's
/// settings and layout (`scripts/blender/gltf_to_fbx.py`: a mesh file and a file per
/// animation) as an artist would, and imported back from the FBX. The FBX must import as
/// Blender's own glTF export of the same scene does, and close to the original.
/// Skipped without `MM_CONTENT_DIR` and `MM_BLENDER` (the Blender to run).
#[test]
fn shipped_templates_survive_blender_fbx() {
    let (Some(lib), Some(blender)) = (library(), std::env::var_os("MM_BLENDER")) else {
        eprintln!("MM_CONTENT_DIR or MM_BLENDER not set; skipping");
        return;
    };
    let dir = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("fbx-round-trip");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("dir");
    let names: Vec<String> = match std::env::var("MM_FBX_RT_NAMES") {
        Ok(v) => v.split(',').map(str::to_string).collect(),
        Err(_) => ["Cube", "Airplane", "Gabriel", "Wanda", "Sasha the Dog"]
            .map(String::from)
            .to_vec(),
    };
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let mut args: Vec<std::ffi::OsString> = Vec::new();
    let mut found = Vec::new();
    for name in names {
        let Some(e) = lib.find_template(name).cloned() else {
            continue;
        };
        let r = lib.open_entry(&e).expect("open");
        let t = ActorTemplate::load(&r.file, e.tag.cno).expect("load");
        let glb = export_template(&t, &r.file).expect("export");
        let stem = name.replace(|c: char| !c.is_ascii_alphanumeric(), "_");
        let (g, f) = (
            dir.join(format!("{stem}.glb")),
            dir.join(format!("{stem}.fbx")),
        );
        std::fs::write(&g, glb).expect("write glb");
        args.push(g.into());
        args.push(f.clone().into());
        found.push((name, e, r, t, f));
    }
    let script = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../scripts/blender/gltf_to_fbx.py");
    let status = std::process::Command::new(blender)
        .args(["-b", "--factory-startup", "--python"])
        .arg(&script)
        .arg("--")
        .args(&args)
        .stdout(std::process::Stdio::null())
        .status()
        .expect("run Blender");
    assert!(status.success(), "Blender failed");

    for (name, _e, r, t, f) in found {
        let fbx = std::fs::read(&f).expect("read fbx");
        let mut anim_files: Vec<_> = std::fs::read_dir(f.with_extension("anims"))
            .expect("animations")
            .map(|e| e.expect("entry").path())
            .collect();
        anim_files.sort();
        let anims: Vec<Vec<u8>> = anim_files
            .iter()
            .map(|p| std::fs::read(p).expect("read"))
            .collect();
        let anims: Vec<Named<'_>> = anims.iter().map(|d| Named { name: "", data: d }).collect();
        let imp = mm_gltf::fbx::import_with_animations(
            Named {
                name: "",
                data: &fbx,
            },
            &anims,
            None,
            &ImportOptions::default(),
        )
        .expect("import fbx");
        // Blender's own glTF export of the scene it exported the FBX from.
        let blender_glb = std::fs::read(f.with_extension("blender.glb")).expect("Blender's glb");
        let bl = import(&blender_glb, None, &ImportOptions::default()).expect("import glb");
        let (file, u) = written(&imp.template);
        let (blfile, blu) = written(&bl.template);
        // What Blender keeps: the hierarchy, the parts' sets, the template's custom
        // properties, every animation with its cels. (Material variants, so costumes
        // beyond the first, and the actions' 3dmm extras do not go through FBX.)
        assert_eq!(u.name, t.name);
        assert_eq!(u.header.flags, t.header.flags, "{name}: flags");
        assert_eq!(u.part_sets, t.part_sets, "{name}: part sets");
        assert_eq!(u.actions.len(), t.actions.len(), "{name}: actions");
        for (a, b) in t.actions.iter().zip(&u.actions) {
            assert_eq!(a.name, b.name, "{name}: action names");
            assert_eq!(a.cels.len(), b.cels.len(), "{name}/{}: cels", a.name);
        }
        let (frames, worst_bl, _) = diff_frames(name, &blfile, &blu, &file, &u);
        let (_, worst, mean) = diff_frames(name, &r.file, &t, &file, &u);
        let (_, _, mean_bl_orig) = diff_frames(name, &r.file, &t, &blfile, &blu);
        eprintln!(
            "{name:16} {frames:3} frames: FBX vs Blender's glTF worst {:.3}%; vs the original worst {:.3}%, mean {:.3}% (Blender's glTF: mean {:.3}%)",
            worst_bl * 100.0,
            worst * 100.0,
            mean * 100.0,
            mean_bl_orig * 100.0
        );
        assert!(
            worst_bl <= MAX_FBX_VS_BLENDER_GLTF,
            "{name}: {:.3}% of pixels differ from Blender's glTF",
            worst_bl * 100.0
        );
        assert!(
            mean <= mean_bl_orig + MAX_FBX_LOSS_OVER_BLENDER,
            "{name}: {:.3}% of pixels differ from the original, Blender's glTF {:.3}%",
            mean * 100.0,
            mean_bl_orig * 100.0
        );
    }
}
