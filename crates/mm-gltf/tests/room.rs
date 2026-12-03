//! Rooms: `tests/fixtures/room.glb` (generated here; `MM_REGEN_FIXTURES=1` rewrites it)
//! imported as a background, and the oracle for what a retail background cannot give us
//! (they are pre-rendered pictures without geometry, so no round trip exists): a room
//! whose geometry is known, checked point by point against our camera mapping and our
//! actor renderer.
//!
//! The room (metres): an 8 × 3 × 8 box seen from inside (a checkered floor, coloured
//! walls), a red 1 m cube in the middle to stand behind, two grey pillars, two cameras
//! ("Front", "Corner") and one directional light.

use std::path::PathBuf;

use mm_gltf::glb::{ARRAY_BUFFER, GlbBuilder};
use mm_gltf::room::{VIEW_SIZE, import_room};
use mm_gltf::{ImportOptions, RoomOptions, import};
use mm_image::Zbmp;
use mm_math::{Mat34, Vec3};
use mm_render::{
    Backdrop, Camera, Clear, ColorMode, Material, Mesh, MeshFace, MeshVertex, Object,
    RenderOptions, Renderer, SceneDesc, Target,
};
use serde_json::json;

fn fixture_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

type Mesh4 = (Vec<[f32; 3]>, Vec<[f32; 3]>, Vec<[f32; 2]>, Vec<u32>);

/// A box from `lo` to `hi`, faces outward (`inward`: seen from inside), UVs in metres
/// (`tile` metres per texture repeat).
fn cuboid(lo: [f32; 3], hi: [f32; 3], inward: bool, tile: f32) -> Mesh4 {
    let (mut p, mut n, mut uv, mut ix) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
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
            uv.push([q[u] / tile, q[v] / tile]);
            p.push(q);
            let mut nn = [0.0f32; 3];
            nn[axis] = if inward { -sign } else { sign };
            n.push(nn);
        }
        let e1: [f32; 3] = std::array::from_fn(|k| p[base as usize + 1][k] - p[base as usize][k]);
        let e2: [f32; 3] = std::array::from_fn(|k| p[base as usize + 2][k] - p[base as usize][k]);
        let cr = [
            e1[1] * e2[2] - e1[2] * e2[1],
            e1[2] * e2[0] - e1[0] * e2[2],
            e1[0] * e2[1] - e1[1] * e2[0],
        ];
        let out = cr[axis] * sign > 0.0;
        if out != inward {
            ix.extend([base, base + 1, base + 2, base, base + 2, base + 3]);
        } else {
            ix.extend([base, base + 2, base + 1, base, base + 3, base + 2]);
        }
    }
    (p, n, uv, ix)
}

fn checker_png() -> Vec<u8> {
    let img = image::RgbaImage::from_fn(16, 16, |x, y| {
        if (x / 8 + y / 8) % 2 == 0 {
            image::Rgba([200, 190, 160, 255])
        } else {
            image::Rgba([120, 90, 60, 255])
        }
    });
    let mut out = Vec::new();
    img.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
        .expect("png");
    out
}

/// A glTF rotation (x, y, z, w) turning −Z towards `dir` with +Y up.
fn look(dir: [f64; 3]) -> [f64; 4] {
    let n = |v: [f64; 3]| {
        let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
        v.map(|x| x / l)
    };
    let cross = |a: [f64; 3], b: [f64; 3]| {
        [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ]
    };
    let z = n(dir.map(|v| -v));
    let x = n(cross([0.0, 1.0, 0.0], z));
    let y = cross(z, x);
    mm_gltf::xf::rows_to_quat(&[x, y, z])
}

/// The cameras: (name, position, looking at).
pub const CAMERAS: [(&str, [f64; 3], [f64; 3]); 2] = [
    ("Front", [0.0, 1.6, 3.6], [0.0, 0.6, -1.0]),
    ("Corner", [3.2, 2.2, 3.2], [-0.5, 0.4, -0.5]),
];

/// The red cube: 1 m, centred on the floor at the origin.
pub const CUBE: ([f32; 3], [f32; 3]) = ([-0.5, 0.0, -0.5], [0.5, 1.0, 0.5]);

/// Build the room.
pub fn room() -> Vec<u8> {
    let mut b = GlbBuilder::default();
    let mut meshes = Vec::new();
    let mut mesh = |b: &mut GlbBuilder, m: Mesh4, material: usize| {
        let (p, n, uv, ix) = m;
        let pa = b.floats(&p, Some(ARRAY_BUFFER), true);
        let na = b.floats(&n, Some(ARRAY_BUFFER), false);
        let ua = b.floats(&uv, Some(ARRAY_BUFFER), false);
        let ia = b.indices(&ix);
        meshes.push(json!({"primitives": [{"attributes": {"POSITION": pa, "NORMAL": na, "TEXCOORD_0": ua}, "indices": ia, "material": material}]}));
        meshes.len() - 1
    };
    // The walls and ceiling: the inside of a box whose bottom is under the floor slab.
    let walls = mesh(
        &mut b,
        cuboid([-4.0, -0.2, -4.0], [4.0, 3.0, 4.0], true, 1.0),
        1,
    );
    // The floor: a thin slab whose top is at y = 0.
    let floor = mesh(
        &mut b,
        cuboid([-4.0, -0.1, -4.0], [4.0, 0.0, 4.0], false, 1.0),
        0,
    );
    let cube = mesh(&mut b, cuboid(CUBE.0, CUBE.1, false, 1.0), 2);
    let pillar = mesh(
        &mut b,
        cuboid([-0.2, 0.0, -0.2], [0.2, 3.0, 0.2], false, 1.0),
        3,
    );
    let png = checker_png();
    let img = b.view(&png, None);
    let mut nodes = vec![
        json!({"name": "Walls", "mesh": walls}),
        json!({"name": "Floor", "mesh": floor}),
        json!({"name": "Cube", "mesh": cube}),
        json!({"name": "Pillar L", "mesh": pillar, "translation": [-2.5, 0.0, -2.5]}),
        json!({"name": "Pillar R", "mesh": pillar, "translation": [2.5, 0.0, -2.5]}),
    ];
    for (name, pos, at) in CAMERAS {
        let dir = [at[0] - pos[0], at[1] - pos[1], at[2] - pos[2]];
        nodes.push(json!({"name": name, "camera": 0, "translation": pos, "rotation": look(dir)}));
    }
    nodes.push(json!({"name": "Sun", "rotation": look([0.4, -1.0, -0.6]),
        "extensions": {"KHR_lights_punctual": {"light": 0}}}));
    let all: Vec<usize> = (0..nodes.len()).collect();
    let doc = json!({
        "asset": {"version": "2.0", "generator": "3dmm-rs tests/room.rs"},
        "extensionsUsed": ["KHR_lights_punctual"],
        "extensions": {"KHR_lights_punctual": {"lights": [{"type": "directional", "intensity": 3.0}]}},
        "scene": 0,
        "scenes": [{"name": "Test Room", "nodes": all}],
        "nodes": nodes,
        "meshes": meshes,
        "cameras": [{"type": "perspective", "perspective": {"yfov": 0.8, "aspectRatio": 1.7778, "znear": 0.05}}],
        "materials": [
            {"name": "Floor", "pbrMetallicRoughness": {"baseColorTexture": {"index": 0}, "metallicFactor": 0.0}},
            {"name": "Wall", "pbrMetallicRoughness": {"baseColorFactor": [0.35, 0.55, 0.75, 1.0], "metallicFactor": 0.0}},
            {"name": "Red", "pbrMetallicRoughness": {"baseColorFactor": [0.8, 0.05, 0.03, 1.0], "metallicFactor": 0.0}},
            {"name": "Grey", "pbrMetallicRoughness": {"baseColorFactor": [0.4, 0.4, 0.4, 1.0], "metallicFactor": 0.0}}
        ],
        "textures": [{"source": 0}],
        "images": [{"bufferView": img, "mimeType": "image/png"}]
    });
    b.finish(doc).expect("glb")
}

#[test]
fn room_fixture_is_current() {
    let bytes = room();
    let path = fixture_path("room.glb");
    if std::env::var_os("MM_REGEN_FIXTURES").is_some() {
        std::fs::write(&path, &bytes).expect("write fixture");
    }
    let on_disk =
        std::fs::read(&path).expect("tests/fixtures/room.glb (MM_REGEN_FIXTURES=1 writes it)");
    assert!(
        on_disk == bytes,
        "room.glb is stale: MM_REGEN_FIXTURES=1 cargo test -p mm-gltf --test room"
    );
}

fn imported() -> mm_gltf::ImportedRoom {
    import_room(
        &room(),
        None,
        &RoomOptions {
            name: Some("Test Room".into()),
            ss: 2,
            ..RoomOptions::default()
        },
    )
    .expect("import")
}

/// Metres to room units (the importer's default 10 per metre; the floor is at 0).
fn units(p: [f64; 3]) -> Vec3 {
    Vec3::new(
        (p[0] * 10.0) as f32,
        (p[1] * 10.0) as f32,
        (p[2] * 10.0) as f32,
    )
}

#[test]
fn room_imports_as_a_background() {
    let r = imported();
    let b = &r.background;
    assert_eq!(b.name, "Test Room Background");
    assert_eq!(r.view_names, ["Front", "Corner"]);
    assert_eq!(b.views.len(), 2);
    assert_eq!(r.floor, 0.0);
    // One directional light from the file (BR_LIGHT_DIRECT), white, intensity 1.
    assert_eq!(b.lights.len(), 1);
    assert_eq!(b.lights[0].light_type, 1);
    let d = b.lights[0].direction();
    assert!(d.y < -0.8 && d.x > 0.0 && d.z < 0.0, "{d:?}");
    // The palette: 236 colours from index 10, the shared ones as every shipped GLCR has
    // them: the studio's, except (239, 239, 239) at index 12 (SOCPAL: (254, 255, 255)).
    let table = b.palette.as_ref().expect("GLCR");
    assert_eq!(table.entries.len(), 236);
    assert_eq!(b.header.index_base, 10);
    let studio = mm_image::Palette::studio();
    for i in 10..=155u8 {
        let want = if i == 12 {
            [239, 239, 239]
        } else {
            studio.get(i)
        };
        assert_eq!(table.colors()[usize::from(i) - 10], want, "index {i}");
    }
    for (i, v) in b.views.iter().enumerate() {
        assert_eq!((v.picture.width(), v.picture.height()), VIEW_SIZE);
        assert_eq!(
            (u32::from(v.depth.width), u32::from(v.depth.height)),
            VIEW_SIZE
        );
        assert_eq!(
            v.picture.rect().left,
            -544,
            "reference point bottom right, as shipped"
        );
        let img = v.picture.to_image();
        assert!(
            img.pixels.iter().all(|&p| (10..=245).contains(&p)),
            "view {i}"
        );
        // A closed room: every pixel has depth.
        assert!(v.depth.depth.iter().all(|&w| w != Zbmp::EMPTY), "view {i}");
        // Retail's planes, two placement points on the floor.
        let c = &v.camera;
        assert_eq!((c.hither.to_f32(), c.yon.to_f32()), (1.0, 5000.0));
        let places: Vec<_> = c.placement_points().collect();
        assert_eq!(places.len(), 2);
        assert!(places.iter().all(|p| p.y.0 == 0));
        assert!((c.fov.to_radians() - 0.8).abs() < 1e-3);
    }
    // Thumbnails: 128 × 72 in the shared range.
    for t in &r.thumbnails {
        assert_eq!((t.width, t.height), (128, 72));
        assert!(t.pixels.iter().all(|&p| (10..=155).contains(&p)));
    }
}

/// The camera of view `i` as 3DMM sets it up from the stored `CAM`.
fn camera(r: &mm_gltf::ImportedRoom, i: usize) -> Camera {
    Camera::from_record(&r.background.views[i].camera)
}

/// Known points of the room's surfaces project where our renderer puts them, with the
/// depth BRender would store for them: the camera mapping and the `ZBMP` agree with the
/// geometry to within one word.
#[test]
fn camera_mapping_and_depth_match_the_geometry() {
    let r = imported();
    let (w, h) = VIEW_SIZE;
    let mut checked = 0;
    for (i, (_, pos, at)) in mm_gltf_room_cameras().iter().enumerate() {
        let cam = camera(&r, i);
        // The camera is where the file put it, looking the same way.
        let p = cam.position();
        assert!((p - units(*pos)).length() < 1e-3, "{p:?}");
        let fwd = (units(*at) - units(*pos)).normalized();
        assert!((-cam.to_world.row(2)).dot(fwd) > 0.9999);
        let depth = &r.background.views[i].depth;
        // Points on the cube's front and top, the back wall, the floor and the right wall,
        // each with the plane it lies on (axis, coordinate in metres).
        let points = [
            ([0.0, 0.5, 0.5], 2, 0.5),
            ([0.2, 0.8, 0.5], 2, 0.5),
            ([0.0, 1.0, 0.0], 1, 1.0),
            ([-1.5, 2.0, -4.0], 2, -4.0),
            ([1.0, 1.0, -4.0], 2, -4.0),
            ([0.0, 0.0, 2.0], 1, 0.0),
            ([-2.0, 0.0, 1.0], 1, 0.0),
            ([3.9, 1.5, -1.0], 0, 4.0),
        ];
        for (q, axis, at) in points {
            let Some((x, y, _)) = cam.project(units(q), w, h) else {
                continue;
            };
            if !(2.0..w as f32 - 2.0).contains(&x) || !(2.0..h as f32 - 2.0).contains(&y) {
                continue;
            }
            // The surface at the pixel's centre: where the pixel's ray meets the plane,
            // its distance along the view axis and the word BRender stores for it.
            let (px, py) = (x.floor(), y.floor());
            let (o, dir) = cam.ray(px + 0.5, py + 0.5, w, h);
            let c = |v: Vec3| [v.x, v.y, v.z][axis];
            let t = (at as f32 * 10.0 - c(o)) / c(dir);
            let want = cam.zbuffer_of_distance(t).expect("in front");
            let got = depth.get(px as u32, py as u32).expect("in the picture");
            // Hidden behind something nearer (the cube hides some of the floor)?
            let hidden = got < want.saturating_sub(1);
            if q == [0.0, 0.5, 0.5] || q == [0.2, 0.8, 0.5] || q == [0.0, 0.0, 2.0] {
                assert!(!hidden, "view {i}: {q:?} should be visible");
            }
            if !hidden {
                assert!(
                    got.abs_diff(want) <= 1,
                    "view {i}: {q:?} at ({px}, {py}): ZBMP {got}, geometry {want}"
                );
                checked += 1;
            }
        }
        // The cube's front face shows red in the picture.
        let (x, y, _) = cam.project(units([0.0, 0.5, 0.5]), w, h).unwrap();
        let pal = r.palette();
        let img = r.background.views[i].picture.to_image();
        let c = pal.get(img.pixels[y as usize * w as usize + x as usize]);
        assert!(
            c[0] > 2 * c[1].max(c[2]) && c[0] > 60,
            "view {i}: cube colour {c:?}"
        );
    }
    assert!(checked >= 10, "{checked}");
    eprintln!("{checked} surface points within one word");
}

fn mm_gltf_room_cameras() -> [(&'static str, [f64; 3], [f64; 3]); 2] {
    CAMERAS
}

/// A flat "actor" laid on the cube's front face, drawn by our actor renderer (faithful:
/// 16-bit depth) without the background, has the depth the `ZBMP` holds there: within one
/// word at every pixel it covers.
#[test]
fn actor_depth_matches_the_zbmp() {
    let r = imported();
    let cam = camera(&r, 0);
    let (x0, x1, y0, y1, z) = (-4.0f32, 4.0, 1.0, 9.0, 5.0);
    let v = |x: f32, y: f32| MeshVertex {
        position: Vec3::new(x, y, z),
        normal: Vec3::new(0.0, 0.0, 1.0),
        uv: [0.0, 0.0],
    };
    let mesh = Mesh {
        vertices: vec![v(x0, y0), v(x1, y0), v(x1, y1), v(x0, y1)],
        faces: [[0u32, 1, 2], [0, 2, 3]]
            .into_iter()
            .map(|f| MeshFace {
                vertices: f,
                normal: Vec3::new(0.0, 0.0, 1.0),
                d: z,
            })
            .collect(),
    };
    let mat = Material::solid(63, 7);
    let objects = [Object {
        mesh: &mesh,
        to_world: Mat34::IDENTITY,
        material: &mat,
    }];
    let renderer = Renderer::new(r.palette(), RenderOptions::faithful());
    let (w, h) = VIEW_SIZE;
    let mut t = Target::new(w, h, ColorMode::Indexed).unwrap();
    renderer
        .render(
            &SceneDesc {
                camera: cam,
                background: None,
                clear: Clear::Index(0),
                lights: &[],
                objects: &objects,
            },
            &mut t,
        )
        .unwrap();
    let zb = &r.background.views[0].depth;
    let (mut n, mut worst) = (0, 0u16);
    for (i, &d) in t.depth().iter().enumerate() {
        if !d.is_finite() {
            continue;
        }
        let word = (d * 32768.0).floor() as i32 as u16;
        let stored = zb.depth[i];
        worst = worst.max(word.abs_diff(stored));
        n += 1;
    }
    assert!(n > 500, "{n} pixels");
    assert!(worst <= 1, "worst difference {worst} words over {n} pixels");
    eprintln!("actor quad: worst difference {worst} words over {n} pixels");
}

/// The robot placed behind the cube, drawn over the background by our actor renderer: the
/// cube hides its lower part exactly where the cube is nearer, the rest shows.
#[test]
fn actor_behind_the_cube_is_occluded() {
    let r = imported();
    let glb = std::fs::read(fixture_path("robot.glb")).expect("robot fixture");
    let robot = import(&glb, None, &ImportOptions::default()).expect("robot");
    let mut doc = mm_chunky::ChunkyDoc::new(mm_core::ChunkTag::new(b"CHMR"));
    robot
        .template
        .write(
            &mut doc,
            mm_core::ChunkNumber(1),
            mm_model::WriteOptions::default(),
        )
        .unwrap();
    let file = mm_chunky::ChunkyFile::from_bytes(doc.to_bytes().unwrap()).unwrap();
    let t = mm_model::ActorTemplate::load(&file, 1u32).unwrap();
    let draw = |place: Vec3, with_room: bool| -> (Target, Vec<f32>) {
        let mut body: mm_model::Body = mm_model::Body::new(&t).unwrap();
        body.set_action_cel(&t, 0, 0).unwrap();
        body.locate(t.header.rest_matrix().then(&Mat34::translation(place)));
        let parts: Vec<_> = body.parts(&t).unwrap().collect();
        let renderer = Renderer::new(r.palette(), RenderOptions::faithful());
        let mut assets = mm_render::Assets::new(renderer.shade_table().rows());
        assets.prepare_body(&file, &parts);
        let objects = assets.body_objects(&parts, |_| None);
        let v = &r.background.views[0];
        let view = mm_bkgd::View {
            picture: v.picture.clone(),
            depth: v.depth.clone(),
        };
        let backdrop = Backdrop::from_view(&view);
        let lights: Vec<mm_render::Light> = r
            .background
            .lights
            .iter()
            .filter_map(mm_render::Light::from_bkgd)
            .collect();
        let (w, h) = VIEW_SIZE;
        let mut target = Target::new(w, h, ColorMode::Indexed).unwrap();
        renderer
            .render(
                &SceneDesc {
                    camera: camera(&r, 0),
                    background: with_room.then_some(&backdrop),
                    clear: Clear::Index(0),
                    lights: &lights,
                    objects: &objects,
                },
                &mut target,
            )
            .unwrap();
        let depth = target.depth().to_vec();
        (target, depth)
    };
    // Behind the cube (from the front camera): 1.5 m further back.
    let behind = units([0.0, 0.0, -1.5]);
    let (alone, alone_depth) = draw(behind, false);
    let (over, _) = draw(behind, true);
    let zb = &r.background.views[0].depth;
    let backdrop = r.background.views[0].picture.to_image();
    let (alone, over) = (alone.indices().unwrap(), over.indices().unwrap());
    let (mut hidden, mut shown) = (0, 0);
    for i in 0..alone.len() {
        if !alone_depth[i].is_finite() {
            assert_eq!(over[i], backdrop.pixels[i], "pixel {i}: no robot, the room");
            continue;
        }
        let robot_word = (alone_depth[i] * 32768.0).floor() as i32 as u16;
        if robot_word <= zb.depth[i] {
            assert_eq!(over[i], alone[i], "pixel {i}: the robot is nearer");
            shown += 1;
        } else {
            assert_eq!(over[i], backdrop.pixels[i], "pixel {i}: the room is nearer");
            hidden += 1;
        }
    }
    assert!(
        hidden > 100 && shown > 100,
        "hidden {hidden}, shown {shown}"
    );
    // The hidden pixels are where the cube is: below the top face's far edge on screen.
    let cam = camera(&r, 0);
    let (_, top, _) = cam
        .project(units([0.0, 1.0, -0.5]), VIEW_SIZE.0, VIEW_SIZE.1)
        .unwrap();
    let w = VIEW_SIZE.0 as usize;
    for i in 0..alone.len() {
        if alone_depth[i].is_finite() && over[i] != alone[i] {
            assert!(
                (i / w) as f32 >= top - 1.0,
                "pixel {i} hidden above the cube"
            );
        }
    }
    eprintln!("robot behind the cube: {hidden} pixels hidden, {shown} shown");
}

/// The fuzz seed with every light type: a spot and a point light become point lights
/// (BRender type 0; `BKGD::_SetupLights` sets no cone), the directional one a direct light;
/// the "Floor" node, which also holds an upright triangle 2 m tall, puts the floor at its
/// largest upward surface (y = 0), not its top.
#[test]
fn light_types_and_floor_node() {
    let gltf = std::fs::read(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("fuzz/seeds/room_import/lights.gltf"),
    )
    .unwrap();
    let r = import_room(
        &gltf,
        None,
        &RoomOptions {
            ss: 1,
            ..RoomOptions::default()
        },
    )
    .unwrap();
    assert_eq!(r.floor, 0.0);
    let types: Vec<i32> = r.background.lights.iter().map(|l| l.light_type).collect();
    assert_eq!(types, [0, 0, 1]);
    assert!(
        r.warnings.iter().any(|w| w.contains("spot")),
        "{:?}",
        r.warnings
    );
    assert!(
        r.warnings.iter().any(|w| w.contains("aspect")),
        "{:?}",
        r.warnings
    );
    // No cameras and no --auto-cameras: refused with advice.
    let mut v: serde_json::Value = serde_json::from_slice(&gltf).unwrap();
    v["nodes"][1].as_object_mut().unwrap().remove("camera");
    let bytes = serde_json::to_vec(&v).unwrap();
    let e = import_room(&bytes, None, &RoomOptions::default()).unwrap_err();
    assert!(e.to_string().contains("--auto-cameras"), "{e}");
    let r = import_room(
        &bytes,
        None,
        &RoomOptions {
            ss: 1,
            auto_cameras: Some(3),
            ..RoomOptions::default()
        },
    )
    .unwrap();
    assert_eq!(r.background.views.len(), 3);
}

/// Re-importing a room replaces it in place (same number, no leftover chunks), and rooms
/// and templates share the pack's blocks without colliding.
#[test]
fn reimport_replaces_in_place() {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("room-pack-test");
    let _ = std::fs::remove_dir_all(&dir);
    let pack_dir = dir.join("Rooms");
    let r = imported();
    let glb = std::fs::read(fixture_path("robot.glb")).unwrap();
    let robot = import(&glb, None, &ImportOptions::default()).unwrap();
    let mut pack = mm_gltf::Pack::open_or_create(&pack_dir, None, Some(348)).unwrap();
    let a = pack.add_background(&r).unwrap();
    let t = pack.add(&robot.template, robot.kind).unwrap();
    assert_ne!(a.0 & !0xFFF, t.0 & !0xFFF, "separate blocks");
    pack.save().unwrap();
    let sizes = |d: &std::path::Path| {
        ["Rooms.3cn", "Rooms.3th"].map(|f| std::fs::metadata(d.join(f)).unwrap().len())
    };
    // What `BKGD::FAddTagsToTagl` asks for when a movie with the background is opened: without
    // any of them (even a BDS for no sound), retail 1.0 doesn't open the movie.
    let content = mm_chunky::ChunkyFile::open(pack_dir.join("Rooms.3cn")).unwrap();
    let id = mm_chunky::ChunkId::new(mm_bkgd::tags::BKGD, a);
    for tag in [b"BDS ", b"GLLT", b"GLCR", b"CAM "] {
        let tag = mm_core::ChunkTag::new(tag);
        let kid = content.child_by_chid(id, mm_core::ChildId(0), tag);
        assert!(kid.is_some(), "no {tag}");
    }
    let stored = mm_bkgd::Background::load(&content, a).unwrap();
    assert!(stored.sound.unwrap().is_none());
    let before = sizes(&pack_dir);
    let mut pack = mm_gltf::Pack::open_or_create(&pack_dir, None, None).unwrap();
    assert_eq!(pack.add_background(&r).unwrap(), a);
    pack.save().unwrap();
    assert_eq!(sizes(&pack_dir), before);
    let bs = pack.backgrounds();
    assert_eq!(bs.len(), 1);
    assert_eq!(
        (bs[0].name.as_str(), bs[0].views),
        ("Test Room Background", 2)
    );
    assert!(pack.remove_background("test room background").unwrap());
    assert!(pack.backgrounds().is_empty());
    assert_eq!(pack.entries().len(), 1);
    pack.save().unwrap();
    // The thumbnails went with it: only the robot's TMTH → GOKD → MBMP are left.
    let th = mm_chunky::ChunkyFile::open(pack_dir.join("Rooms.3th")).unwrap();
    let tags: Vec<String> = th.chunks().iter().map(|c| c.id.tag.to_string()).collect();
    assert_eq!(tags.len(), 3, "{tags:?}");
    assert!(!tags.iter().any(|t| t == "BKTH" || t == "CATH"), "{tags:?}");
    std::fs::remove_dir_all(&dir).ok();
}

/// A quad with `n` textured materials whose images all hold one big PNG, through one
/// buffer view (`shared`) or a view each.
fn many_textures(n: usize, shared: bool) -> Vec<u8> {
    let img = image::RgbaImage::from_pixel(2048, 2048, image::Rgba([90, 120, 200, 255]));
    let mut png = Vec::new();
    img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    let mut b = GlbBuilder::default();
    let mut views = vec![b.view(&png, None)];
    if !shared {
        for _ in 1..n {
            views.push(b.view(&png, None));
        }
    }
    let mut prims = Vec::new();
    for k in 0..n {
        let x = k as f32 * 0.1;
        let p = [
            [x, 0.0, 0.0],
            [x + 0.1, 0.0, 0.0],
            [x + 0.1, 1.0, 0.0],
            [x, 1.0, 0.0],
        ];
        let pa = b.floats(&p, Some(ARRAY_BUFFER), true);
        let ua = b.floats(
            &[[0.0f32, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]],
            Some(ARRAY_BUFFER),
            false,
        );
        let ia = b.indices(&[0, 1, 2, 0, 2, 3]);
        prims.push(
            json!({"attributes": {"POSITION": pa, "TEXCOORD_0": ua}, "indices": ia, "material": k}),
        );
    }
    let doc = json!({
        "asset": {"version": "2.0"},
        "scene": 0,
        "scenes": [{"nodes": [0, 1]}],
        "nodes": [{"mesh": 0}, {"camera": 0, "translation": [0.0, 0.5, 3.0]}],
        "cameras": [{"type": "perspective", "perspective": {"yfov": 0.8, "znear": 0.1}}],
        "meshes": [{"primitives": prims}],
        "materials": (0..n).map(|k| json!({"pbrMetallicRoughness": {"baseColorTexture": {"index": k}}})).collect::<Vec<_>>(),
        "textures": (0..n).map(|k| json!({"source": k})).collect::<Vec<_>>(),
        "images": (0..n).map(|k| json!({"bufferView": views[if shared { 0 } else { k }], "mimeType": "image/png"})).collect::<Vec<_>>(),
    });
    b.finish(doc).unwrap()
}

/// Texture memory is bounded: image entries naming one buffer view are decoded once
/// (200 of them fit a one-texture budget), and distinct big images stop at the texel
/// budget with an error instead of gigabytes of texels.
#[test]
fn texture_memory_is_bounded() {
    let opts = RoomOptions {
        ss: 1,
        max_texels: 1024 * 1024,
        ..RoomOptions::default()
    };
    import_room(&many_textures(200, true), None, &opts).expect("one shared image");
    let e = import_room(&many_textures(8, false), None, &opts).unwrap_err();
    assert!(e.to_string().contains("texels"), "{e}");
}

type TriM = ([[f32; 3]; 3], usize);

/// A small scene: triangles (metres) with a material index each, the materials' JSON, and
/// one camera at `cam` looking down −Z.
fn scene(tris: &[TriM], materials: serde_json::Value, cam: [f32; 3]) -> Vec<u8> {
    lit_scene(&[("Room", tris.to_vec())], materials, cam, 0)
}

/// [`named_scene`] with `lights` point lights.
fn lit_scene(
    parts: &[(&str, Vec<TriM>)],
    materials: serde_json::Value,
    cam: [f32; 3],
    lights: usize,
) -> Vec<u8> {
    named_scene_with(parts, materials, cam, lights)
}

/// [`scene`] with a node per named part.
fn named_scene(
    parts: &[(&str, Vec<TriM>)],
    materials: serde_json::Value,
    cam: [f32; 3],
) -> Vec<u8> {
    named_scene_with(parts, materials, cam, 0)
}

fn named_scene_with(
    parts: &[(&str, Vec<TriM>)],
    materials: serde_json::Value,
    cam: [f32; 3],
    lights: usize,
) -> Vec<u8> {
    let mut b = GlbBuilder::default();
    let nmat = materials.as_array().map_or(0, Vec::len);
    let mut meshes = Vec::new();
    let mut nodes = Vec::new();
    for (name, tris) in parts {
        let mut prims = Vec::new();
        for m in 0..nmat {
            let p: Vec<[f32; 3]> = tris.iter().filter(|t| t.1 == m).flat_map(|t| t.0).collect();
            if p.is_empty() {
                continue;
            }
            let pa = b.floats(&p, Some(ARRAY_BUFFER), true);
            prims.push(json!({"attributes": {"POSITION": pa}, "material": m}));
        }
        nodes.push(json!({"name": name, "mesh": meshes.len()}));
        meshes.push(json!({"primitives": prims}));
    }
    nodes.push(json!({"name": "Cam", "camera": 0, "translation": cam}));
    for k in 0..lights {
        nodes.push(json!({"translation": [k as f32 * 0.1, 2.5, 0.0],
            "extensions": {"KHR_lights_punctual": {"light": 0}}}));
    }
    let mut doc = json!({
        "asset": {"version": "2.0"},
        "scene": 0,
        "scenes": [{"nodes": (0..nodes.len()).collect::<Vec<_>>()}],
        "nodes": nodes,
        "cameras": [{"type": "perspective", "perspective": {"yfov": 0.8, "znear": 0.01}}],
        "meshes": meshes,
        "materials": materials,
    });
    if lights > 0 {
        doc["extensionsUsed"] = json!(["KHR_lights_punctual"]);
        doc["extensions"] = json!({"KHR_lights_punctual": {"lights": [{"type": "point"}]}});
    }
    b.finish(doc).unwrap()
}

/// Two triangles: an upward floor square `±s` at height `y`.
fn floor_quad(s: f32, y: f32, mat: usize) -> [TriM; 2] {
    [
        ([[-s, y, s], [s, y, s], [s, y, -s]], mat),
        ([[-s, y, s], [s, y, -s], [-s, y, -s]], mat),
    ]
}

/// A wall facing +Z at `z`, `±s` wide, from `y0` to `y1`.
fn wall_quad(s: f32, y0: f32, y1: f32, z: f32, mat: usize) -> [TriM; 2] {
    [
        ([[-s, y0, z], [s, y0, z], [s, y1, z]], mat),
        ([[-s, y0, z], [s, y1, z], [-s, y1, z]], mat),
    ]
}

const MAGENTA: [u8; 3] = [255, 0, 255];

/// Pixels where the picture and the depth buffer disagree about whether anything is
/// there (sky magenta, which no material here is).
fn colour_without_depth(r: &mm_gltf::ImportedRoom) -> usize {
    let mut bad = 0;
    for (v, tc) in r.background.views.iter().zip(&r.truecolor) {
        for (i, &d) in v.depth.depth.iter().enumerate() {
            let px = &tc.rgba[i * 4..i * 4 + 3];
            if (px == MAGENTA) != (d == Zbmp::EMPTY) {
                bad += 1;
            }
        }
    }
    bad
}

fn sky_opts() -> RoomOptions {
    RoomOptions {
        ss: 1,
        sky: MAGENTA,
        ..RoomOptions::default()
    }
}

/// An untextured MASK or BLEND material whose alpha is below the cutoff is invisible in
/// the picture and writes no depth either: an actor behind a glass pane shows.
#[test]
fn invisible_glass_writes_no_depth() {
    let mats = json!([
        {"pbrMetallicRoughness": {"baseColorFactor": [0.5, 0.5, 0.5, 1.0]}},
        {"alphaMode": "BLEND", "pbrMetallicRoughness": {"baseColorFactor": [0.8, 0.9, 1.0, 0.2]}},
        {"alphaMode": "MASK", "pbrMetallicRoughness": {"baseColorFactor": [1.0, 0.0, 0.0, 0.2]}}
    ]);
    let mut tris: Vec<_> = floor_quad(4.0, 0.0, 0).to_vec();
    tris.extend(wall_quad(1.0, 0.0, 3.0, 0.0, 1));
    tris.extend(wall_quad(1.0, 0.0, 3.0, -1.0, 2));
    let r = import_room(&scene(&tris, mats, [0.0, 1.6, 5.0]), None, &sky_opts()).unwrap();
    assert_eq!(colour_without_depth(&r), 0);
    // Above the floor's horizon behind the panes: nothing at all.
    let cam = camera(&r, 0);
    let (x, y, _) = cam
        .project(units([0.0, 2.5, 0.0]), VIEW_SIZE.0, VIEW_SIZE.1)
        .unwrap();
    assert_eq!(
        r.background.views[0].depth.get(x as u32, y as u32),
        Some(Zbmp::EMPTY)
    );
}

/// Geometry nearer than BRender's hither clip (z′ = 0, about 2 units for 1/5000) or
/// beyond yon is cut from the picture as from the depth buffer: no pixel has colour
/// without depth.
#[test]
fn colour_and_depth_clip_alike() {
    let mats = json!([
        {"pbrMetallicRoughness": {"baseColorFactor": [0.5, 0.5, 0.5, 1.0]}},
        {"pbrMetallicRoughness": {"baseColorFactor": [0.2, 0.7, 0.2, 1.0]}}
    ]);
    // A wall 0.15 m (1.5 units) in front of the camera, a floor reaching past yon.
    let mut tris: Vec<_> = floor_quad(1000.0, 0.0, 0).to_vec();
    tris.extend(wall_quad(0.1, 1.5, 1.7, 4.85, 1));
    let r = import_room(&scene(&tris, mats, [0.0, 1.6, 5.0]), None, &sky_opts()).unwrap();
    assert_eq!(colour_without_depth(&r), 0);
}

/// More materials than the importer handles are refused (the depth meshes are built
/// once per material).
#[test]
fn too_many_materials_are_refused() {
    let n = mm_gltf::room::MAX_MATERIALS + 1;
    let tris: Vec<_> = (0..n)
        .map(|k| {
            let x = k as f32 * 0.01;
            ([[x, 0.0, 0.0], [x + 0.01, 0.0, 0.0], [x, 0.0, -0.01]], k)
        })
        .collect();
    let mats = serde_json::Value::Array(vec![json!({}); n]);
    let e = import_room(&scene(&tris, mats, [0.0, 1.6, 5.0]), None, &sky_opts()).unwrap_err();
    assert!(e.to_string().contains("materials"), "{e}");
}

fn grey() -> serde_json::Value {
    json!([{"pbrMetallicRoughness": {"baseColorFactor": [0.5, 0.5, 0.5, 1.0]}}])
}

/// The floor is found at its exact height (the area-weighted mean of the winning 1 cm
/// band, not the band's centre), so the placement points are on floor the view shows.
#[test]
fn floor_height_is_exact() {
    let tris = floor_quad(4.0, 1.2345, 0).to_vec();
    let r = import_room(&scene(&tris, grey(), [0.0, 2.8, 5.0]), None, &sky_opts()).unwrap();
    assert!((r.floor - 1.2345).abs() < 1e-6, "{}", r.floor);
    assert!(
        !r.warnings.iter().any(|w| w.contains("placement")),
        "{:?}",
        r.warnings
    );
}

/// Floor nodes are named by a word starting with "floor" or "ground", and one with
/// upward-facing area wins: "Background wall" is not a floor, "Floor.001" is.
#[test]
fn floor_node_names() {
    let wall = |z| wall_quad(4.0, 0.0, 3.0, z, 0).to_vec();
    // Old rule: "Background wall" matched "ground" and put the floor at its top (3 m).
    let r = import_room(
        &named_scene(
            &[
                ("Background wall", wall(-4.0)),
                ("Tiles", floor_quad(4.0, 0.0, 0).to_vec()),
            ],
            grey(),
            [0.0, 1.6, 5.0],
        ),
        None,
        &sky_opts(),
    )
    .unwrap();
    assert_eq!(r.floor, 0.0);
    // "Ground" without upward area loses to "Floor.001" with some.
    let r = import_room(
        &named_scene(
            &[
                ("Ground", wall(-4.0)),
                ("Floor.001", floor_quad(1.0, 0.5, 0).to_vec()),
                ("Big", floor_quad(4.0, 0.0, 0).to_vec()),
            ],
            grey(),
            [0.0, 1.6, 5.0],
        ),
        None,
        &sky_opts(),
    )
    .unwrap();
    assert!((r.floor - 0.5).abs() < 1e-6, "{}", r.floor);
}

/// A view that shows no floor gets placement points that something does not hide where
/// possible, and a warning.
#[test]
fn placement_fallback_warns_and_avoids_occluders() {
    let mut tris = floor_quad(8.0, 0.0, 0).to_vec();
    // A wall 1.5 m ahead hiding the whole floor in view; another floor beyond it.
    tris.extend(wall_quad(20.0, -1.0, 20.0, 3.5, 0));
    let r = import_room(&scene(&tris, grey(), [0.0, 1.6, 5.0]), None, &sky_opts()).unwrap();
    assert!(
        r.warnings.iter().any(|w| w.contains("placement")),
        "{:?}",
        r.warnings
    );
    // Floor visible only off to the side: the fallback searches for a seen spot.
    let mut tris = floor_quad(8.0, 0.0, 0).to_vec();
    tris.extend(wall_quad(0.3, 0.0, 0.2, 4.5, 0));
    let r = import_room(&scene(&tris, grey(), [0.0, 0.3, 5.0]), None, &sky_opts()).unwrap();
    let cam = camera(&r, 0);
    let depth = &r.background.views[0].depth;
    for p in r.background.views[0].camera.placement_points() {
        let wp = Vec3::new(p.x.to_f32(), p.y.to_f32(), p.z.to_f32());
        let (x, y, _) = cam.project(wp, VIEW_SIZE.0, VIEW_SIZE.1).expect("in front");
        let d = -cam.world_to_view().transform_point(wp).z;
        let word = cam.zbuffer_of_distance(d).unwrap();
        let stored = depth.get(x as u32, y as u32).expect("on screen");
        assert!(
            stored == Zbmp::EMPTY || word <= stored + 1,
            "{p:?} is hidden"
        );
    }
}

/// The raster budget charges each shaded pixel once per light: a scene that fits it with
/// one light does not with 60 (a small file with many lights and layers took minutes).
#[test]
fn raster_budget_counts_lights() {
    let mut tris = floor_quad(8.0, 0.0, 0).to_vec();
    for k in 0..10 {
        tris.extend(wall_quad(8.0, 0.0, 6.0, -4.0 + k as f32 * 0.1, 0));
    }
    let parts = [("Room", tris)];
    let opts = RoomOptions {
        max_raster: 8_000_000,
        ..sky_opts()
    };
    import_room(&lit_scene(&parts, grey(), [0.0, 1.6, 5.0], 1), None, &opts).expect("one light");
    let e = import_room(&lit_scene(&parts, grey(), [0.0, 1.6, 5.0], 60), None, &opts).unwrap_err();
    assert!(e.to_string().contains("raster budget"), "{e}");
}

/// An image naming a buffer view that does not exist is an error, not a panic inside the
/// `gltf` crate (found by the `room_import` fuzz target once it saw full-size textures).
#[test]
fn image_with_a_missing_buffer_view_is_an_error() {
    let mut v: serde_json::Value = serde_json::from_slice(
        &std::fs::read(
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("fuzz/seeds/room_import/lights.gltf"),
        )
        .unwrap(),
    )
    .unwrap();
    v["materials"][0]["pbrMetallicRoughness"]["baseColorTexture"] = json!({"index": 0});
    v["textures"] = json!([{"source": 0}]);
    v["images"] = json!([{"bufferView": 99, "mimeType": "image/png"}]);
    let bytes = serde_json::to_vec(&v).unwrap();
    assert!(import_room(&bytes, None, &sky_opts()).is_err());
}
