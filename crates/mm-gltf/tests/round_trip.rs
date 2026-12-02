//! The importer's oracle: shipped templates exported to glTF by our exporter and imported
//! back must look the same, drawn by BRender (indexed, faithful) with the same camera,
//! across several actions, cels and costumes. Skipped without `MM_CONTENT_DIR`.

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
