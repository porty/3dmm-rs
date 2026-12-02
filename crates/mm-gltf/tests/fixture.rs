//! `tests/fixtures/robot.glb`: a small hand-made glTF the way Blender writes one (no
//! `3dmm_*` extras), generated here. `MM_REGEN_FIXTURES=1 cargo test -p mm-gltf --test
//! fixture` rewrites it; otherwise the checked-in file must match the generator.
//!
//! The robot: a body with a head (textured face, one transparent texel), two arms and two
//! legs, three materials, a `KHR_materials_variants` variant "Blue suit", and two
//! animations: "Wave" (an arm swings up and back, stationary) and "Walk" (the root moves
//! 1 m forward in 1 s while the legs swing).

use std::path::PathBuf;

use mm_chunky::{ChunkyDoc, ChunkyFile};
use mm_core::{ChunkNumber, ChunkTag};
use mm_gltf::glb::{ARRAY_BUFFER, GlbBuilder};
use mm_gltf::{ImportOptions, Kind, import};
use mm_model::tmpl::{FACTN_ROTATE_Y, FACTN_STATIC};
use mm_model::{ActorTemplate, WriteOptions};
use serde_json::{Value, json};

fn fixture_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/robot.glb")
}

/// Positions, normals, UVs and indices.
type Cuboid = (Vec<[f32; 3]>, Vec<[f32; 3]>, Vec<[f32; 2]>, Vec<u32>);

/// A box from `lo` to `hi`: 24 vertices (flat faces), 12 triangles, UVs per face.
fn cuboid(lo: [f32; 3], hi: [f32; 3]) -> Cuboid {
    let (mut p, mut n, mut uv, mut ix) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    // (normal axis, sign)
    for (axis, sign) in [
        (0, 1.0f32),
        (0, -1.0),
        (1, 1.0),
        (1, -1.0),
        (2, 1.0),
        (2, -1.0),
    ] {
        let (u, v) = match axis {
            0 => (2, 1),
            1 => (0, 2),
            _ => (0, 1),
        };
        let base = p.len() as u32;
        for (a, b) in [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)] {
            let mut q = [0.0f32; 3];
            q[axis] = if sign > 0.0 { hi[axis] } else { lo[axis] };
            q[u] = lo[u] + (hi[u] - lo[u]) * a;
            q[v] = lo[v] + (hi[v] - lo[v]) * b;
            p.push(q);
            let mut nn = [0.0f32; 3];
            nn[axis] = sign;
            n.push(nn);
            uv.push([a, 1.0 - b]);
        }
        let tri = |a: u32, b: u32, c: u32| [base + a, base + b, base + c];
        // Counter-clockwise seen from outside: check the corner order's normal.
        let e1: [f32; 3] = std::array::from_fn(|k| p[base as usize + 1][k] - p[base as usize][k]);
        let e2: [f32; 3] = std::array::from_fn(|k| p[base as usize + 2][k] - p[base as usize][k]);
        let cr = [
            e1[1] * e2[2] - e1[2] * e2[1],
            e1[2] * e2[0] - e1[0] * e2[2],
            e1[0] * e2[1] - e1[1] * e2[0],
        ];
        if cr[axis] * sign > 0.0 {
            ix.extend(tri(0, 1, 2));
            ix.extend(tri(0, 2, 3));
        } else {
            ix.extend(tri(0, 2, 1));
            ix.extend(tri(0, 3, 2));
        }
    }
    (p, n, uv, ix)
}

fn face_png() -> Vec<u8> {
    // 8×8: yellow skin, two dark eyes, a red mouth, one transparent corner texel.
    let mut img = image::RgbaImage::from_pixel(8, 8, image::Rgba([240, 200, 120, 255]));
    for (x, y) in [(2, 2), (5, 2)] {
        img.put_pixel(x, y, image::Rgba([20, 20, 40, 255]));
    }
    for x in 2..6 {
        img.put_pixel(x, 5, image::Rgba([200, 30, 30, 255]));
    }
    img.put_pixel(0, 0, image::Rgba([0, 0, 0, 0]));
    let mut out = Vec::new();
    img.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
        .expect("png");
    out
}

fn quat_axis(axis: [f32; 3], deg: f32) -> [f32; 4] {
    let (s, c) = (deg.to_radians() / 2.0).sin_cos();
    [axis[0] * s, axis[1] * s, axis[2] * s, c]
}

/// Build the robot.
pub fn robot() -> Vec<u8> {
    let mut b = GlbBuilder::default();
    let mut meshes = Vec::new();
    let mut mesh = |b: &mut GlbBuilder,
                    lo: [f32; 3],
                    hi: [f32; 3],
                    material: usize,
                    mappings: Option<Value>| {
        let (p, n, uv, ix) = cuboid(lo, hi);
        let pa = b.floats(&p, Some(ARRAY_BUFFER), true);
        let na = b.floats(&n, Some(ARRAY_BUFFER), false);
        let ua = b.floats(&uv, Some(ARRAY_BUFFER), false);
        let ia = b.indices(&ix);
        let mut prim = json!({"attributes": {"POSITION": pa, "NORMAL": na, "TEXCOORD_0": ua}, "indices": ia, "material": material});
        if let Some(m) = mappings {
            prim["extensions"] = json!({"KHR_materials_variants": {"mappings": m}});
        }
        meshes.push(json!({"primitives": [prim]}));
        meshes.len() - 1
    };
    // Materials: 0 red, 1 face (textured), 2 grey, 3 blue.
    let body = mesh(
        &mut b,
        [-0.25, -0.35, -0.15],
        [0.25, 0.35, 0.15],
        0,
        Some(json!([{"material": 3, "variants": [0]}])),
    );
    let head = mesh(&mut b, [-0.17, 0.0, -0.17], [0.17, 0.34, 0.17], 1, None);
    let arm = mesh(&mut b, [-0.06, -0.6, -0.06], [0.06, 0.0, 0.06], 2, None);
    let leg = mesh(&mut b, [-0.08, -0.5, -0.08], [0.08, 0.0, 0.08], 3, None);
    let png = face_png();
    let img_view = b.view(&png, None);

    // Animations: times, then values.
    let t3 = b.floats(&[[0.0f32], [0.5], [1.0]], None, true);
    let wave = b.floats(
        &[
            quat_axis([0.0, 0.0, 1.0], 0.0),
            quat_axis([0.0, 0.0, 1.0], 150.0),
            quat_axis([0.0, 0.0, 1.0], 0.0),
        ],
        None,
        false,
    );
    let walk_t = b.floats(
        &[[0.0f32, 0.0, 0.0], [0.0, 0.0, 0.5], [0.0, 0.0, 1.0]],
        None,
        false,
    );
    let swing_a = b.floats(
        &[
            quat_axis([1.0, 0.0, 0.0], -30.0),
            quat_axis([1.0, 0.0, 0.0], 30.0),
            quat_axis([1.0, 0.0, 0.0], -30.0),
        ],
        None,
        false,
    );
    let swing_b = b.floats(
        &[
            quat_axis([1.0, 0.0, 0.0], 30.0),
            quat_axis([1.0, 0.0, 0.0], -30.0),
            quat_axis([1.0, 0.0, 0.0], 30.0),
        ],
        None,
        false,
    );

    let doc = json!({
        "asset": {"version": "2.0", "generator": "mm-gltf tests/fixture.rs"},
        "extensionsUsed": ["KHR_materials_variants"],
        "extensions": {"KHR_materials_variants": {"variants": [{"name": "Blue suit"}]}},
        "scene": 0,
        "scenes": [{"nodes": [0]}],
        "nodes": [
            {"name": "Robot", "children": [1]},
            {"name": "Body", "mesh": body, "translation": [0.0, 1.0, 0.0], "children": [2, 3, 4, 5, 6]},
            {"name": "Head", "mesh": head, "translation": [0.0, 0.36, 0.0]},
            {"name": "ArmL", "mesh": arm, "translation": [0.32, 0.33, 0.0]},
            {"name": "ArmR", "mesh": arm, "translation": [-0.32, 0.33, 0.0]},
            {"name": "LegL", "mesh": leg, "translation": [0.13, -0.35, 0.0]},
            {"name": "LegR", "mesh": leg, "translation": [-0.13, -0.35, 0.0]}
        ],
        "meshes": meshes,
        "materials": [
            {"name": "Red", "pbrMetallicRoughness": {"baseColorFactor": [0.8, 0.05, 0.05, 1.0], "metallicFactor": 0.0}},
            {"name": "Face", "alphaMode": "MASK", "pbrMetallicRoughness": {"baseColorTexture": {"index": 0}, "metallicFactor": 0.0}},
            {"name": "Grey", "pbrMetallicRoughness": {"baseColorFactor": [0.4, 0.4, 0.4, 1.0], "metallicFactor": 0.0}},
            {"name": "Blue", "pbrMetallicRoughness": {"baseColorFactor": [0.05, 0.1, 0.7, 1.0], "metallicFactor": 0.0}}
        ],
        "textures": [{"source": 0, "sampler": 0}],
        "samplers": [{"magFilter": 9728, "minFilter": 9728}],
        "images": [{"bufferView": img_view, "mimeType": "image/png"}],
        "animations": [
            {"name": "Wave", "channels": [{"sampler": 0, "target": {"node": 4, "path": "rotation"}}],
             "samplers": [{"input": t3, "output": wave}]},
            {"name": "Walk", "channels": [
                {"sampler": 0, "target": {"node": 0, "path": "translation"}},
                {"sampler": 1, "target": {"node": 5, "path": "rotation"}},
                {"sampler": 2, "target": {"node": 6, "path": "rotation"}}],
             "samplers": [{"input": t3, "output": walk_t}, {"input": t3, "output": swing_a}, {"input": t3, "output": swing_b}]}
        ]
    });
    b.finish(doc).expect("glb")
}

#[test]
fn fixture_is_current() {
    let bytes = robot();
    let path = fixture_path();
    if std::env::var_os("MM_REGEN_FIXTURES").is_some() {
        std::fs::create_dir_all(path.parent().expect("dir")).expect("mkdir");
        std::fs::write(&path, &bytes).expect("write fixture");
    }
    let on_disk =
        std::fs::read(&path).expect("tests/fixtures/robot.glb (MM_REGEN_FIXTURES=1 writes it)");
    assert!(
        on_disk == bytes,
        "robot.glb is stale: run with MM_REGEN_FIXTURES=1"
    );
}

#[test]
fn robot_imports() {
    let data = std::fs::read(fixture_path()).expect("fixture");
    let imp = import(
        &data,
        None,
        &ImportOptions {
            name: Some("Robot".into()),
            ..ImportOptions::default()
        },
    )
    .expect("import");
    assert_eq!(imp.kind, Kind::Actor);
    let t = &imp.template;
    // Six meshes, the root is only a transform.
    assert_eq!(t.parents, vec![-1, 0, 0, 0, 0, 0]);
    assert_eq!(t.part_sets, vec![0; 6]);
    assert_eq!(t.textures.len(), 1);
    // Two costumes: the default and "Blue suit".
    assert_eq!(t.costume_lists, vec![vec![0, 1]]);
    let names: Vec<&str> = t.actions.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(names, ["Wave", "Walk"]);
    let (wave, walk) = (&t.actions[0], &t.actions[1]);
    // 1 s at 6 cels/s is 7 samples; the last repeats the first and is dropped.
    assert_eq!(wave.cels.len(), 6);
    assert_eq!(wave.flags, FACTN_STATIC | FACTN_ROTATE_Y);
    assert_eq!(walk.cels.len(), 6);
    assert_eq!(walk.flags, FACTN_ROTATE_Y);
    // 1 m over 6 cels at 10 units per metre.
    for c in &walk.cels {
        assert!(
            (f64::from(c.distance) / 65536.0 - 10.0 / 6.0).abs() < 1e-3,
            "{}",
            c.distance
        );
    }

    // It loads and draws.
    let mut doc = ChunkyDoc::new(ChunkTag::new(b"CHMR"));
    t.write(
        &mut doc,
        ChunkNumber(0x1000),
        WriteOptions { compress: true },
    )
    .expect("write");
    let file = ChunkyFile::from_bytes(doc.to_bytes().expect("bytes")).expect("parse");
    let u = ActorTemplate::load(&file, 0x1000).expect("load");
    assert_eq!(u.costume_count(0), 2);
    // Standing on the floor, 2.0 m tall at 10 units per metre (head top at 1.0 + 0.36 + 0.34
    // = 1.7 m, feet at 1.0 - 0.35 - 0.5 = 0.15 m).
    let shot = mm_gltf::render::Shot::default();
    let (lo, hi) = mm_gltf::render::pose_bounds(&file, &u, &shot)
        .expect("bounds")
        .expect("drawn");
    assert!(
        (hi.y - 17.0).abs() < 0.01 && (lo.y - 1.5).abs() < 0.01,
        "{lo:?} {hi:?}"
    );
    let target = mm_gltf::render::render_pose(&file, &u, &shot, 64, 64, None).expect("render");
    let drawn = target
        .indices()
        .expect("indexed")
        .iter()
        .filter(|&&i| i != 0)
        .count();
    assert!(drawn > 400, "{drawn} pixels drawn");

    // `--height` rescales; `--step` makes every animation move.
    let tall = import(
        &data,
        None,
        &ImportOptions {
            height: Some(20.0),
            step: Some(2.0),
            ..ImportOptions::default()
        },
    )
    .expect("import");
    assert!(
        tall.template
            .actions
            .iter()
            .all(|a| a.flags == FACTN_ROTATE_Y && a.cels.iter().all(|c| c.distance == 2 << 16))
    );
}
