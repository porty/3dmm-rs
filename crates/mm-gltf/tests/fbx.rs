//! FBX import, checked against glTF: Blender scenes made the Unreal way
//! (`scripts/blender/unreal_fixtures.py`) exported both as FBX (Unreal's settings: cm,
//! Z up, X forward) and as glTF must import to the same template and the same room.
//! Then the FBX-only parts on small files built here: ASCII and 64-bit binary files,
//! animation files beside a mesh file (as Unreal exports sequences), LOD groups,
//! pivots and pre-rotations, curve interpolation, and hostile files.
//!
//! Blender's glTF exporter ignores the scene's unit scale, so the glTF twins of these cm
//! scenes are 100 times too large: they are imported at a tenth of the default scale (1
//! unit per "metre") to compare.

use std::path::PathBuf;

use mm_chunky::{ChunkyDoc, ChunkyFile};
use mm_core::{ChunkNumber, ChunkTag};
use mm_gltf::fbx::Named;
use mm_gltf::fbx::tree::{Document, Limits, Node, Prop, write_ascii, write_binary};
use mm_gltf::render::{Shot, camera_for, pose_bounds, render_pose};
use mm_gltf::{ImportOptions, RoomOptions, import, import_room};
use mm_model::{ActorTemplate, NewTemplate, WriteOptions};

fn fixture(name: &str) -> Vec<u8> {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name);
    std::fs::read(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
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

/// Glb twin options: 1 unit per (Blender-cm-as-glTF-) metre.
fn glb_opts() -> ImportOptions {
    ImportOptions {
        scale: Some(0.1),
        ..ImportOptions::default()
    }
}

struct Compared {
    worst_matrix: f64,
    frames: usize,
    worst_pixels: f64,
    mean_pixels: f64,
}

/// Same template: structure exactly, matrices within `tol` units, renders within
/// `max_px` of their pixels.
fn compare(a: &NewTemplate, b: &NewTemplate, tol: f64, max_px: f64) -> Compared {
    assert_eq!(a.name, b.name, "name");
    assert_eq!(a.parents, b.parents, "body part tree");
    assert_eq!(a.part_sets, b.part_sets, "sets");
    assert_eq!(a.costumes.len(), b.costumes.len(), "costume sets");
    assert_eq!(a.actions.len(), b.actions.len(), "actions");
    for (x, y) in a.actions.iter().zip(&b.actions) {
        assert_eq!(x.name, y.name);
        assert_eq!(x.flags, y.flags, "{}: flags", x.name);
        assert_eq!(x.cels.len(), y.cels.len(), "{}: cels", x.name);
        for (c, d) in x.cels.iter().zip(&y.cels) {
            assert!(
                (c.distance - d.distance).abs() <= 2,
                "{}: dwr {} vs {}",
                x.name,
                c.distance,
                d.distance
            );
        }
    }
    let (fa, ta) = load(a);
    let (fb, tb) = load(b);
    // Posed geometry: each part's vertices in template space (their bounds). The parts'
    // own frames may differ (a joint's axes are the exporter's choice; the inverse bind
    // matrices make up for them), so the frames themselves are not compared.
    let mut worst_matrix = 0.0f64;
    let posed_bounds = |pp: &mm_model::PosedPart<'_>| {
        let mut lo = [f32::INFINITY; 3];
        let mut hi = [f32::NEG_INFINITY; 3];
        for v in &pp.model.vertices {
            let p = pp.world.transform_point(mm_math::Vec3::new(
                v.position[0] as f32 / 65536.0,
                v.position[1] as f32 / 65536.0,
                v.position[2] as f32 / 65536.0,
            ));
            for (k, c) in [p.x, p.y, p.z].into_iter().enumerate() {
                lo[k] = lo[k].min(c);
                hi[k] = hi[k].max(c);
            }
        }
        [lo, hi]
    };
    for ai in 0..ta.actions.len() {
        for cel in 0..ta.actions[ai].cels.len() as i64 {
            let pa = ta.pose(ai, cel).expect("pose");
            let pb = tb.pose(ai, cel).expect("pose");
            assert_eq!(pa.len(), pb.len());
            for (pi, (p, q)) in pa.iter().zip(&pb).enumerate() {
                let (x, y) = (posed_bounds(p), posed_bounds(q));
                for (u, v) in x.iter().flatten().zip(y.iter().flatten()) {
                    let d = f64::from((u - v).abs());
                    if d > tol {
                        eprintln!("action {ai} cel {cel} part {pi}: {x:?} vs {y:?}");
                    }
                    if d.is_finite() {
                        worst_matrix = worst_matrix.max(d);
                    }
                }
            }
        }
    }
    assert!(
        worst_matrix <= tol,
        "posed parts differ by {worst_matrix} units"
    );
    let (w, h) = (160u32, 120u32);
    let (mut frames, mut worst, mut total) = (0usize, 0.0f64, 0.0f64);
    for action in 0..ta.actions.len() {
        let n = ta.actions[action].cels.len() as i64;
        for cel in [0, n / 2, n - 1] {
            for yaw in [0.5f32, 2.6, 4.2] {
                let shot = Shot {
                    action,
                    cel,
                    costume: 0,
                    yaw,
                    pitch: 0.25,
                };
                let bounds = pose_bounds(&fa, &ta, &shot)
                    .expect("bounds")
                    .expect("drawn");
                let cam = camera_for(bounds, &shot, w as f32 / h as f32);
                let x = render_pose(&fa, &ta, &shot, w, h, Some(cam)).expect("render");
                let y = render_pose(&fb, &tb, &shot, w, h, Some(cam)).expect("render");
                let (x, y) = (x.indices().expect("indexed"), y.indices().expect("indexed"));
                let diff = x.iter().zip(y).filter(|(p, q)| p != q).count() as f64 / x.len() as f64;
                if std::env::var_os("MM_FBX_VERBOSE").is_some() {
                    eprintln!("action {action} cel {cel} yaw {yaw}: {:.3}%", diff * 100.0);
                }
                frames += 1;
                worst = worst.max(diff);
                total += diff;
                assert!(
                    diff <= max_px,
                    "action {action} cel {cel} yaw {yaw}: {:.3}% of pixels differ",
                    diff * 100.0
                );
            }
        }
    }
    Compared {
        worst_matrix,
        frames,
        worst_pixels: worst,
        mean_pixels: total / frames as f64,
    }
}

#[test]
fn unreal_style_robot_fbx_matches_its_gltf() {
    let fbx = import(&fixture("ue_robot.fbx"), None, &ImportOptions::default()).expect("fbx");
    let glb = import(&fixture("ue_robot.glb"), None, &glb_opts()).expect("glb");
    let t = &fbx.template;
    // The custom property names it; eight parts from the skin (the head's two
    // materials make two), root bone folded into the pelvis.
    assert_eq!(t.name, "UE Robot");
    assert_eq!(t.parents, vec![-1, 0, 1, 1, 1, 0, 0, 2]);
    let names: Vec<&str> = t.actions.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(names, ["Walk", "Wave"]);
    // cm read as cm: 100 cm of root motion over the walk is 10 units at 10 units/m.
    let walk = &t.actions[0];
    let dist: f64 = walk
        .cels
        .iter()
        .map(|c| f64::from(c.distance) / 65536.0)
        .sum();
    assert_eq!(walk.cels.len(), 6);
    assert!((dist - 10.0).abs() < 1e-3, "walk moves {dist}");
    assert!(
        t.actions[1].flags & mm_model::tmpl::FACTN_STATIC != 0,
        "wave stays put"
    );
    let c = compare(t, &glb.template, 2e-3, 0.002);
    eprintln!(
        "robot: FBX vs glTF: posed parts within {:.2e} units, {} frames, worst {:.3}% / mean {:.4}% of pixels differ",
        c.worst_matrix,
        c.frames,
        c.worst_pixels * 100.0,
        c.mean_pixels * 100.0
    );
    // `--height` gives the same in both.
    let h = |data: &[u8]| {
        import(
            data,
            None,
            &ImportOptions {
                height: Some(17.0),
                ..ImportOptions::default()
            },
        )
        .expect("import")
        .template
    };
    compare(
        &h(&fixture("ue_robot.fbx")),
        &h(&fixture("ue_robot.glb")),
        2e-3,
        0.002,
    );
}

#[test]
fn ascii_and_64_bit_fbx_read_the_same() {
    let data = fixture("ue_robot.fbx");
    let doc = mm_gltf::fbx::tree::parse(&data, &Limits::default()).expect("parses");
    assert_eq!(doc.version, 7400);
    let base = import(&data, None, &ImportOptions::default()).expect("binary 7400");
    for (what, bytes) in [
        ("7500, compressed", write_binary(&doc, 7500, Some(16))),
        ("7700, raw", write_binary(&doc, 7700, None)),
        ("ascii", write_ascii(&doc).into_bytes()),
    ] {
        let imp = import(&bytes, None, &ImportOptions::default())
            .unwrap_or_else(|e| panic!("{what}: {e}"));
        let c = compare(&base.template, &imp.template, 1e-4, 0.0);
        assert_eq!(c.worst_pixels, 0.0, "{what}");
    }
}

/// Split a document: everything but the objects `drop` names (and their connections).
fn without(doc: &Document, drop: impl Fn(&Node) -> bool) -> Document {
    let mut d = doc.clone();
    let mut gone = std::collections::HashSet::new();
    for r in &mut d.roots {
        if r.name == "Objects" {
            r.children.retain(|o| {
                let keep = !drop(o);
                if !keep && let Some(id) = o.props.first().and_then(Prop::as_i64) {
                    gone.insert(id);
                }
                keep
            });
        }
    }
    for r in &mut d.roots {
        if r.name == "Connections" {
            r.children.retain(|c| {
                let id = |i| c.props.get(i).and_then(Prop::as_i64);
                !id(1).is_some_and(|x| gone.contains(&x))
                    && !id(2).is_some_and(|x| gone.contains(&x))
            });
        }
    }
    d
}

#[test]
fn animations_from_separate_files_as_unreal_exports_them() {
    let data = fixture("ue_robot.fbx");
    let doc = mm_gltf::fbx::tree::parse(&data, &Limits::default()).expect("parses");
    let is_anim = |o: &Node| o.name.starts_with("Animation");
    let mesh = write_binary(&without(&doc, is_anim), 7400, None);
    // An animation file per stack: the skeleton and one stack, no mesh.
    let stack_names: Vec<String> = doc
        .root("Objects")
        .expect("objects")
        .children
        .iter()
        .filter(|o| o.name == "AnimationStack")
        .filter_map(|o| o.props.get(1).and_then(Prop::as_str).map(str::to_string))
        .collect();
    assert_eq!(stack_names.len(), 2);
    let mut files = Vec::new();
    for keep in &stack_names {
        let d = without(&doc, |o| {
            o.name == "Geometry"
                || (o.name == "AnimationStack" || o.name == "AnimationLayer")
                    && o.props
                        .get(1)
                        .and_then(Prop::as_str)
                        .is_some_and(|n| n.split('\0').next() != keep.split('\0').next())
        });
        files.push(write_binary(&d, 7500, Some(64)));
    }
    let refs: Vec<Named<'_>> = files.iter().map(|d| Named { name: "", data: d }).collect();
    let only_mesh = import(&mesh, None, &ImportOptions::default()).expect("mesh");
    assert_eq!(
        only_mesh.template.actions.len(),
        1,
        "no animations: At Rest"
    );
    let split = mm_gltf::fbx::import_with_animations(
        Named {
            name: "",
            data: &mesh,
        },
        &refs,
        None,
        &ImportOptions::default(),
    )
    .expect("mesh and animations");
    let whole = import(&data, None, &ImportOptions::default()).expect("whole");
    let mut a = whole.template.clone();
    let mut b = split.template.clone();
    // Stacks come in file order; sort to compare.
    a.actions.sort_by(|x, y| x.name.cmp(&y.name));
    b.actions.sort_by(|x, y| x.name.cmp(&y.name));
    compare(&a, &b, 1e-4, 0.0);
}

// --- Rooms ----------------------------------------------------------------------------------

#[test]
fn unreal_style_room_fbx_matches_its_gltf() {
    let opts = RoomOptions {
        ss: 1,
        ..RoomOptions::default()
    };
    // The glTF twin keeps its `UCX_Crate` hull (only an FBX's helpers are left out):
    // compared with the FBX read with its hull kept.
    let fbx_default = import_room(&fixture("ue_room.fbx"), None, &opts).expect("fbx room");
    let fbx = import_room(
        &fixture("ue_room.fbx"),
        None,
        &RoomOptions {
            keep_helpers: true,
            ..opts.clone()
        },
    )
    .expect("fbx room with its hull");
    let glb = import_room(
        &fixture("ue_room.glb"),
        None,
        &RoomOptions {
            scale: Some(0.1),
            ..opts.clone()
        },
    )
    .expect("glb room");
    let mut names_a = fbx.view_names.clone();
    let mut names_b = glb.view_names.clone();
    names_a.sort();
    names_b.sort();
    assert_eq!(names_a, ["Corner", "Front"]);
    assert_eq!(names_a, names_b);
    assert!(
        fbx_default
            .warnings
            .iter()
            .any(|w| w.contains("helper node")),
        "the UCX_ hull is left out: {:?}",
        fbx_default.warnings
    );
    assert!(!glb.warnings.iter().any(|w| w.contains("helper node")));
    assert!((fbx.floor - 0.0).abs() < 1e-6);
    assert_eq!(fbx.background.lights.len(), 1);
    // Lights: same type and direction.
    let (la, lb) = (&fbx.background.lights[0], &glb.background.lights[0]);
    assert_eq!(la.light_type, lb.light_type);
    for r in 0..3 {
        for c in 0..3 {
            let d = (la.matrix.m[r][c].to_f64() - lb.matrix.m[r][c].to_f64()).abs();
            assert!(d < 1e-3, "light matrix [{r}][{c}] differs by {d}");
        }
    }
    let mut worst_rgb = 0.0f64;
    let mut worst_z = 0.0f64;
    for (i, name) in fbx.view_names.iter().enumerate() {
        let j = glb
            .view_names
            .iter()
            .position(|n| n == name)
            .expect("same view");
        let (va, vb) = (&fbx.background.views[i], &glb.background.views[j]);
        // Cameras: the same place (16.16 rounding) and field of view.
        for r in 0..4 {
            for c in 0..3 {
                let d =
                    (va.camera.matrix.m[r][c].to_f64() - vb.camera.matrix.m[r][c].to_f64()).abs();
                assert!(d < 2e-3, "{name}: camera [{r}][{c}] differs by {d}");
            }
        }
        assert!(
            (i32::from(va.camera.fov.0) - i32::from(vb.camera.fov.0)).abs() <= 2,
            "{name}: fov"
        );
        // Pictures (before the palette) and depth.
        let (pa, pb) = (&fbx.truecolor[i], &glb.truecolor[j]);
        let n = (pa.width * pa.height) as usize;
        let differ = (0..n)
            .filter(|&k| (0..3).any(|c| pa.rgba[k * 4 + c].abs_diff(pb.rgba[k * 4 + c]) > 8))
            .count();
        let z = va
            .depth
            .depth
            .iter()
            .zip(&vb.depth.depth)
            .filter(|(a, b)| a.abs_diff(**b) > 1)
            .count();
        let fr = differ as f64 / n as f64;
        let fz = z as f64 / n as f64;
        eprintln!(
            "room view {name}: {:.3}% of picture pixels differ, {:.3}% of depth words differ by more than 1",
            fr * 100.0,
            fz * 100.0
        );
        assert!(fr < 0.002, "{name}: pictures differ in {differ} pixels");
        assert!(fz < 0.002, "{name}: depth differs in {z} pixels");
        worst_rgb = worst_rgb.max(fr);
        worst_z = worst_z.max(fz);
        // Placement points on the floor.
        assert!(va.camera.place.y.to_f64().abs() < 1e-3);
    }
    // Without the hull the crate is no longer hidden in a grey box: the pictures change.
    assert_ne!(fbx_default.truecolor[0].rgba, fbx.truecolor[0].rgba);
    let _ = (worst_rgb, worst_z);
}

// --- Small files built here -----------------------------------------------------------------

/// A tiny FBX document builder.
struct Fbx {
    objects: Vec<Node>,
    conns: Vec<Node>,
    settings: Vec<Node>,
    next: i64,
}

fn n(name: &str, props: Vec<Prop>, children: Vec<Node>) -> Node {
    Node {
        name: name.into(),
        props,
        children,
    }
}

fn s(v: &str) -> Prop {
    Prop::Str(v.into())
}

fn p70(props: &[(&str, &str, Vec<Prop>)]) -> Node {
    n(
        "Properties70",
        vec![],
        props
            .iter()
            .map(|(name, ty, vals)| {
                let mut v = vec![s(name), s(ty), s(""), s("A")];
                v.extend(vals.iter().cloned());
                n("P", v, vec![])
            })
            .collect(),
    )
}

fn d3(v: [f64; 3]) -> Vec<Prop> {
    v.iter().map(|&x| Prop::F64(x)).collect()
}

impl Fbx {
    fn new(up: i64, front: (i64, i64), coord: (i64, i64), unit: f64) -> Fbx {
        let settings = vec![p70(&[
            ("UpAxis", "int", vec![Prop::I32(up as i32)]),
            ("UpAxisSign", "int", vec![Prop::I32(1)]),
            ("FrontAxis", "int", vec![Prop::I32(front.0 as i32)]),
            ("FrontAxisSign", "int", vec![Prop::I32(front.1 as i32)]),
            ("CoordAxis", "int", vec![Prop::I32(coord.0 as i32)]),
            ("CoordAxisSign", "int", vec![Prop::I32(coord.1 as i32)]),
            ("UnitScaleFactor", "double", vec![Prop::F64(unit)]),
        ])];
        Fbx {
            objects: vec![],
            conns: vec![],
            settings,
            next: 1000,
        }
    }

    fn id(&mut self) -> i64 {
        self.next += 1;
        self.next
    }

    fn connect(&mut self, child: i64, parent: i64, prop: Option<&str>) {
        let mut v = vec![
            s(if prop.is_some() { "OP" } else { "OO" }),
            Prop::I64(child),
            Prop::I64(parent),
        ];
        if let Some(p) = prop {
            v.push(s(p));
        }
        self.conns.push(n("C", v, vec![]));
    }

    fn model(
        &mut self,
        name: &str,
        sub: &str,
        parent: i64,
        props: &[(&str, &str, Vec<Prop>)],
    ) -> i64 {
        let id = self.id();
        self.objects.push(n(
            "Model",
            vec![Prop::I64(id), s(&format!("{name}\0\u{1}Model")), s(sub)],
            vec![p70(props)],
        ));
        self.connect(id, parent, None);
        id
    }

    /// A box mesh `size` units wide around `center`, on `model`, in one material.
    fn cube(&mut self, model: i64, center: [f64; 3], size: f64, rgb: [f64; 3]) -> i64 {
        let h = size / 2.0;
        let mut v = Vec::new();
        for x in [-h, h] {
            for y in [-h, h] {
                for z in [-h, h] {
                    v.extend([center[0] + x, center[1] + y, center[2] + z]);
                }
            }
        }
        // Quads, outward (vertex index = x*4 + y*2 + z).
        let quads = [
            [0, 1, 3, 2],
            [4, 6, 7, 5],
            [0, 4, 5, 1],
            [2, 3, 7, 6],
            [0, 2, 6, 4],
            [1, 5, 7, 3],
        ];
        let mut idx = Vec::new();
        for q in quads {
            idx.extend([q[0], q[1], q[2], !q[3]]);
        }
        let g = self.id();
        self.objects.push(n(
            "Geometry",
            vec![Prop::I64(g), s("Box\0\u{1}Geometry"), s("Mesh")],
            vec![
                n("Vertices", vec![Prop::F64Array(v)], vec![]),
                n("PolygonVertexIndex", vec![Prop::I32Array(idx)], vec![]),
                n(
                    "LayerElementMaterial",
                    vec![Prop::I32(0)],
                    vec![
                        n("MappingInformationType", vec![s("AllSame")], vec![]),
                        n("ReferenceInformationType", vec![s("IndexToDirect")], vec![]),
                        n("Materials", vec![Prop::I32Array(vec![0])], vec![]),
                    ],
                ),
            ],
        ));
        self.connect(g, model, None);
        let m = self.id();
        self.objects.push(n(
            "Material",
            vec![Prop::I64(m), s("Paint\0\u{1}Material"), s("")],
            vec![p70(&[("DiffuseColor", "Color", d3(rgb))])],
        ));
        self.connect(m, model, None);
        g
    }

    /// An animation stack `name` animating `model`'s `prop` axis `axis` through `keys`
    /// (seconds, value) with key attribute flags `flags` and data `data`.
    #[allow(clippy::too_many_arguments)]
    fn anim(
        &mut self,
        name: &str,
        model: i64,
        prop: &str,
        axis: &str,
        keys: &[(f64, f64)],
        flags: i32,
        data: [f32; 4],
    ) {
        let layer = self.stack(name, keys.last().map_or(0.0, |k| k.0));
        self.curve(layer, model, prop, axis, keys, flags, data);
    }

    /// A stack and its layer; returns the layer.
    fn stack(&mut self, name: &str, seconds: f64) -> i64 {
        let stack = self.id();
        let stop = (seconds * 46_186_158_000.0) as i64;
        self.objects.push(n(
            "AnimationStack",
            vec![
                Prop::I64(stack),
                s(&format!("{name}\0\u{1}AnimStack")),
                s(""),
            ],
            vec![p70(&[
                ("LocalStart", "KTime", vec![Prop::I64(0)]),
                ("LocalStop", "KTime", vec![Prop::I64(stop)]),
            ])],
        ));
        let layer = self.id();
        self.objects.push(n(
            "AnimationLayer",
            vec![Prop::I64(layer), s("Layer\0\u{1}AnimLayer"), s("")],
            vec![],
        ));
        self.connect(layer, stack, None);
        layer
    }

    #[allow(clippy::too_many_arguments)]
    fn curve(
        &mut self,
        layer: i64,
        model: i64,
        prop: &str,
        axis: &str,
        keys: &[(f64, f64)],
        flags: i32,
        data: [f32; 4],
    ) {
        let cn = self.id();
        self.objects.push(n(
            "AnimationCurveNode",
            vec![Prop::I64(cn), s("T\0\u{1}AnimCurveNode"), s("")],
            vec![],
        ));
        self.connect(cn, layer, None);
        self.connect(cn, model, Some(prop));
        let c = self.id();
        self.objects.push(n(
            "AnimationCurve",
            vec![Prop::I64(c), s("\0\u{1}AnimCurve"), s("")],
            vec![
                n("Default", vec![Prop::F64(0.0)], vec![]),
                n(
                    "KeyTime",
                    vec![Prop::I64Array(
                        keys.iter()
                            .map(|k| (k.0 * 46_186_158_000.0) as i64)
                            .collect(),
                    )],
                    vec![],
                ),
                n(
                    "KeyValueFloat",
                    vec![Prop::F32Array(keys.iter().map(|k| k.1 as f32).collect())],
                    vec![],
                ),
                n("KeyAttrFlags", vec![Prop::I32Array(vec![flags])], vec![]),
                n(
                    "KeyAttrDataFloat",
                    vec![Prop::F32Array(data.to_vec())],
                    vec![],
                ),
                n(
                    "KeyAttrRefCount",
                    vec![Prop::I32Array(vec![keys.len() as i32])],
                    vec![],
                ),
            ],
        ));
        self.connect(c, cn, Some(axis));
    }

    fn doc(&self) -> Document {
        Document {
            version: 7400,
            binary: true,
            roots: vec![
                n("GlobalSettings", vec![], self.settings.clone()),
                n("Objects", vec![], self.objects.clone()),
                n("Connections", vec![], self.conns.clone()),
            ],
        }
    }

    fn bytes(&self) -> Vec<u8> {
        write_binary(&self.doc(), 7400, Some(32))
    }
}

/// The world-space (template) bounds of a template's first pose.
fn bounds(t: &NewTemplate) -> ([f64; 3], [f64; 3]) {
    let (f, a) = load(t);
    let b = pose_bounds(&f, &a, &Shot::default())
        .expect("bounds")
        .expect("drawn");
    (
        [b.0.x, b.0.y, b.0.z].map(f64::from),
        [b.1.x, b.1.y, b.1.z].map(f64::from),
    )
}

#[test]
fn axes_and_units_from_global_settings() {
    // A 1 m cube 2 m up: in a Y-up metre file, a Z-up cm file and a left-handed file
    // (the same up and front, mirrored right axis) it stands in the same place.
    let mut boxes = Vec::new();
    for (up, front, coord, unit, center) in [
        (1, (2, 1), (0, 1), 100.0, [0.0, 2.0, 0.0]),
        (2, (1, -1), (0, 1), 1.0, [0.0, 0.0, 200.0]),
        (1, (2, 1), (0, -1), 100.0, [0.0, 2.0, 0.0]),
    ] {
        let mut f = Fbx::new(up, front, coord, unit);
        let size = if unit == 1.0 { 100.0 } else { 1.0 };
        let m = f.model("Box", "Mesh", 0, &[]);
        f.cube(m, center, size, [0.8, 0.2, 0.2]);
        let imp = import(&f.bytes(), None, &ImportOptions::default()).expect("import");
        boxes.push(bounds(&imp.template));
    }
    for b in &boxes {
        // 10 units per metre: 10 wide, from 15 to 25 up.
        assert!(
            (b.1[1] - 25.0).abs() < 0.01 && (b.0[1] - 15.0).abs() < 0.01,
            "{b:?}"
        );
        assert!((b.1[0] - b.0[0] - 10.0).abs() < 0.01, "{b:?}");
    }
}

#[test]
fn lod_groups_keep_lod0() {
    let mut f = Fbx::new(1, (2, 1), (0, 1), 100.0);
    let g = f.model("Chair", "LodGroup", 0, &[]);
    let l1 = f.model("Chair_LOD1", "Mesh", g, &[]);
    f.cube(l1, [0.0, 0.5, 0.0], 3.0, [0.2, 0.8, 0.2]);
    let l0 = f.model("Chair_LOD0", "Mesh", g, &[]);
    f.cube(l0, [0.0, 0.5, 0.0], 1.0, [0.2, 0.2, 0.8]);
    let imp = import(&f.bytes(), None, &ImportOptions::default()).expect("import");
    assert_eq!(imp.template.parents.len(), 1, "one LOD");
    let b = bounds(&imp.template);
    assert!(
        (b.1[1] - b.0[1] - 10.0).abs() < 0.01,
        "LOD0 is the 1 m one: {b:?}"
    );
    assert!(imp.warnings.iter().any(|w| w.contains("LOD0 kept")));
}

#[test]
fn collision_and_socket_helpers_are_left_out() {
    let mut f = Fbx::new(1, (2, 1), (0, 1), 100.0);
    let m = f.model("Crate", "Mesh", 0, &[]);
    f.cube(m, [0.0, 0.5, 0.0], 1.0, [0.8, 0.2, 0.2]);
    for name in [
        "UCX_Crate_00",
        "UBX_Crate",
        "USP_Crate",
        "UCP_Crate",
        "SOCKET_Top",
    ] {
        let h = f.model(name, "Mesh", 0, &[]);
        f.cube(h, [0.0, 0.5, 0.0], 3.0, [0.5, 0.5, 0.5]);
    }
    let imp = import(&f.bytes(), None, &ImportOptions::default()).expect("import");
    assert_eq!(imp.template.parents.len(), 1);
    let kept = import(
        &f.bytes(),
        None,
        &ImportOptions {
            keep_helpers: true,
            ..ImportOptions::default()
        },
    )
    .expect("import");
    assert_eq!(kept.template.parents.len(), 6);
    // Review: the names are Unreal's FBX convention; a glTF's "Socket_Wrench" is a
    // body part like any other.
    let glb = mm_gltf::fbx::convert(
        Named {
            name: "",
            data: &f.bytes(),
        },
        &[],
        None,
        &mm_gltf::fbx::ConvertOptions {
            keep_helpers: true,
            ..mm_gltf::fbx::ConvertOptions::default()
        },
    )
    .expect("converts")
    .glb;
    let gltf = import(&glb, None, &ImportOptions::default()).expect("glTF import");
    assert_eq!(gltf.template.parents.len(), 6);
    assert!(!gltf.warnings.iter().any(|w| w.contains("helper")));
}

#[test]
fn names_with_control_characters_are_cleaned() {
    // Found by fuzzing: a NUL in the template's name made the template unwritable, and
    // a name cut inside a multi-byte character panicked the helper check.
    let mut f = Fbx::new(1, (2, 1), (0, 1), 100.0);
    let m = f.model("Ro\0b\u{7}ot\u{e9}", "Mesh", 0, &[]);
    f.cube(m, [0.0, 0.5, 0.0], 1.0, [0.8, 0.2, 0.2]);
    let imp = import(&f.bytes(), None, &ImportOptions::default()).expect("import");
    assert_eq!(imp.template.name, "Robot\u{e9}");
    load(&imp.template);
}

#[test]
fn stacks_of_one_name_are_one_action() {
    // Blender's "All Actions" FBX export: a stack per object and action, each animating
    // only its object ("A|Spin", "B|Spin"), reads as one action, as the same curves in
    // one stack do.
    let build = |split: bool| {
        let mut f = Fbx::new(1, (2, 1), (0, 1), 100.0);
        let a = f.model("A", "Mesh", 0, &[]);
        f.cube(a, [0.0; 3], 0.5, [0.8, 0.2, 0.2]);
        let b = f.model(
            "B",
            "Mesh",
            a,
            &[("Lcl Translation", "Lcl Translation", d3([1.0, 0.0, 0.0]))],
        );
        f.cube(b, [0.0; 3], 0.5, [0.2, 0.8, 0.2]);
        let la = f.stack(if split { "A|Spin" } else { "Spin" }, 1.0);
        let lb = if split { f.stack("B|Spin", 1.0) } else { la };
        f.curve(
            la,
            a,
            "Lcl Rotation",
            "d|Y",
            &[(0.0, 0.0), (1.0, 90.0)],
            0x4,
            [0.0; 4],
        );
        f.curve(
            lb,
            b,
            "Lcl Translation",
            "d|Y",
            &[(0.0, 0.0), (1.0, 1.0)],
            0x4,
            [0.0; 4],
        );
        import(&f.bytes(), None, &ImportOptions::default()).expect("import")
    };
    let (one, split) = (build(false), build(true));
    let names = |i: &mm_gltf::Imported| {
        i.template
            .actions
            .iter()
            .map(|a| a.name.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(names(&split), ["Spin"]);
    let (_, x) = load(&one.template);
    let (_, y) = load(&split.template);
    for cel in 0..x.actions[0].cels.len() as i64 {
        let (p, q) = (x.pose(0, cel).expect("pose"), y.pose(0, cel).expect("pose"));
        assert_eq!(
            p.iter().map(|p| p.world.m).collect::<Vec<_>>(),
            q.iter().map(|p| p.world.m).collect::<Vec<_>>()
        );
    }
}

#[test]
fn unreal_take_is_named_by_its_file() {
    let mut f = Fbx::new(2, (1, -1), (0, 1), 1.0);
    let m = f.model("Box", "Mesh", 0, &[]);
    f.cube(m, [0.0; 3], 50.0, [0.8, 0.2, 0.2]);
    f.anim(
        "Unreal Take",
        m,
        "Lcl Translation",
        "d|Z",
        &[(0.0, 0.0), (1.0, 10.0)],
        0x4,
        [0.0; 4],
    );
    let data = f.bytes();
    let action = |name: &str| {
        let imp = mm_gltf::fbx::import_with_animations(
            Named { name, data: &data },
            &[],
            None,
            &ImportOptions::default(),
        )
        .expect("import");
        imp.template.actions[0].name.clone()
    };
    assert_eq!(action("MF_Unarmed_Walk_Fwd"), "MF_Unarmed_Walk_Fwd");
    assert_eq!(action(""), "Unreal Take");
}

/// A box whose material's texture has the placement `props`, converted: the
/// glTF's first material. `app` names the writer (`SceneInfo`).
fn textured(props: &[(&str, &str, Vec<Prop>)], app: Option<&str>) -> serde_json::Value {
    let mut png = Vec::new();
    image::RgbImage::from_pixel(2, 2, image::Rgb([200, 40, 40]))
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .expect("png");
    let mut f = Fbx::new(1, (2, 1), (0, 1), 100.0);
    let m = f.model("Box", "Mesh", 0, &[]);
    f.cube(m, [0.0; 3], 1.0, [1.0; 3]);
    let tex = f.id();
    f.objects.push(n(
        "Texture",
        vec![Prop::I64(tex), s("t\0\u{1}Texture"), s("")],
        vec![p70(props)],
    ));
    let video = f.id();
    f.objects.push(n(
        "Video",
        vec![Prop::I64(video), s("v\0\u{1}Video"), s("Clip")],
        vec![n("Content", vec![Prop::Raw(png)], vec![])],
    ));
    f.connect(video, tex, None);
    let mat = f
        .objects
        .iter()
        .find(|o| o.name == "Material")
        .and_then(|o| o.props[0].as_i64())
        .expect("material");
    f.connect(tex, mat, Some("DiffuseColor"));
    let mut doc = f.doc();
    if let Some(app) = app {
        doc.roots.insert(
            0,
            n(
                "FBXHeaderExtension",
                vec![],
                vec![n(
                    "SceneInfo",
                    vec![],
                    vec![p70(&[(
                        "Original|ApplicationName",
                        "KString",
                        vec![s(app)],
                    )])],
                )],
            ),
        );
    }
    let bytes = write_binary(&doc, 7400, None);
    let c = mm_gltf::fbx::convert(
        Named {
            name: "",
            data: &bytes,
        },
        &[],
        None,
        &mm_gltf::fbx::ConvertOptions::default(),
    )
    .expect("converts");
    let len = u32::from_le_bytes(c.glb[12..16].try_into().expect("4")) as usize;
    let j: serde_json::Value = serde_json::from_slice(&c.glb[20..20 + len]).expect("json");
    let imp = import(&bytes, None, &ImportOptions::default()).expect("imports");
    assert!(
        !imp.warnings.iter().any(|w| w.contains("UV")),
        "{:?}",
        imp.warnings
    );
    assert_eq!(
        j["extensionsUsed"],
        serde_json::json!(["KHR_texture_transform"])
    );
    j["materials"][0].clone()
}

fn khr(mat: &serde_json::Value) -> &serde_json::Value {
    &mat["pbrMetallicRoughness"]["baseColorTexture"]["extensions"]["KHR_texture_transform"]
}

fn close(v: &serde_json::Value, want: &[f64]) -> bool {
    (0..want.len()).all(|k| (v[k].as_f64().expect("number") - want[k]).abs() < 1e-6)
}

#[test]
fn texture_uv_transforms_become_khr_texture_transform() {
    // FBX placement is the inverse ("Texture") mapping: uv' = S·R(θ)·(uv − t) with v
    // up, so a scaling of 2 repeats the texture twice (the FBX SDK: "a scale value
    // greater than 1 compresses the texture"). Expected values are Blender's: its FBX
    // importer and glTF exporter on the same placement (Blender 5.2).
    let m = textured(
        &[
            ("Translation", "Vector", d3([0.1, 0.2, 0.0])),
            ("Scaling", "Vector", d3([2.0, 4.0, 1.0])),
        ],
        None,
    );
    let x = khr(&m);
    assert!(close(&x["scale"], &[2.0, 4.0]), "{x}");
    assert!(close(&x["offset"], &[-0.2, -2.2]), "{x}");
    assert_eq!(x["rotation"].as_f64(), Some(0.0));
}

#[test]
fn texture_rotations_turn_the_way_blender_reads_them() {
    // Review: the rotation's sign was the wrong way round. 0.5 rad about W (written in
    // degrees, as the FBX SDK has it): Blender gives rotation 0.5 and these offsets.
    let deg = 0.5f64.to_degrees();
    let m = textured(&[("Rotation", "Vector", d3([0.0, 0.0, deg]))], None);
    let x = khr(&m);
    assert!(
        (x["rotation"].as_f64().expect("r") - 0.5).abs() < 1e-9,
        "{x}"
    );
    assert!(
        close(
            &x["offset"],
            &[-0.479_425_538_604_203, 0.122_417_438_109_627_24]
        ),
        "{x}"
    );
    let m = textured(
        &[
            ("Translation", "Vector", d3([0.1, 0.2, 0.0])),
            ("Rotation", "Vector", d3([0.0, 0.0, deg])),
            ("Scaling", "Vector", d3([2.0, 2.0, 1.0])),
        ],
        None,
    );
    let x = khr(&m);
    assert!(
        close(
            &x["offset"],
            &[-0.942_597_367_415_315_2, -0.308_246_993_859_786]
        ),
        "{x}"
    );
    assert!(close(&x["scale"], &[2.0, 2.0]), "{x}");
    // Blender writes (and reads) radians there.
    let m = textured(
        &[("Rotation", "Vector", d3([0.0, 0.0, 0.5]))],
        Some("Blender (stable FBX IO)"),
    );
    assert!((khr(&m)["rotation"].as_f64().expect("r") - 0.5).abs() < 1e-9);
    // A non-uniform scale with a rotation, which KHR_texture_transform cannot hold:
    // the exact matrix goes in the material's 3dmm_txxf (rows of uv' = uv · M).
    let m = textured(
        &[
            ("Rotation", "Vector", d3([0.0, 0.0, 90.0])),
            ("Scaling", "Vector", d3([2.0, 4.0, 1.0])),
        ],
        None,
    );
    let t = &m["extras"]["3dmm_txxf"];
    let rows: Vec<f64> = t
        .as_array()
        .expect("rows")
        .iter()
        .flat_map(|r| {
            r.as_array()
                .expect("row")
                .iter()
                .map(|v| v.as_f64().expect("n"))
        })
        .collect();
    // S·R(−90°) = [[0, 2], [−4, 0]]: uv' = (2v, −4u) + b, b = (0,1) + F·S·R(90°)·(0, 1).
    let want = [0.0, -4.0, 2.0, 0.0, -2.0, 1.0];
    assert!(
        rows.iter().zip(want).all(|(a, b)| (a - b).abs() < 1e-9),
        "{rows:?}"
    );
}

#[test]
fn pivots_and_pre_rotation_place_geometry_as_the_fbx_sdk_does() {
    // A cube at the origin, rotated 90° about Z around a pivot at (1, 0, 0) (metres):
    // its centre goes to (1, -1, 0). A pre-rotation of 90° about Z then the same on X
    // composes as Rpre · R.
    let mut f = Fbx::new(1, (2, 1), (0, 1), 100.0);
    let m = f.model(
        "Box",
        "Mesh",
        0,
        &[
            ("Lcl Rotation", "Lcl Rotation", d3([0.0, 0.0, 90.0])),
            ("RotationPivot", "Vector3D", d3([1.0, 0.0, 0.0])),
            ("Lcl Translation", "Lcl Translation", d3([0.0, 5.0, 0.0])),
        ],
    );
    f.cube(m, [0.0, 0.0, 0.0], 0.5, [0.8, 0.2, 0.2]);
    let imp = import(&f.bytes(), None, &ImportOptions::default()).expect("import");
    let (lo, hi) = bounds(&imp.template);
    let c: Vec<f64> = (0..3).map(|k| (lo[k] + hi[k]) / 2.0).collect();
    // Template space turns glTF +Z to -X (rest ya = 90°) and scales by 10: glTF
    // (1, 4, 0) m is template (0, 40, ±10)… check height and distance from the axis.
    assert!((c[1] - 40.0).abs() < 0.01, "{c:?}");
    assert!(
        ((c[0] * c[0] + c[2] * c[2]).sqrt() - 10.0).abs() < 0.01,
        "{c:?}"
    );
}

#[test]
fn curve_interpolation_modes() {
    // A box moved up 1 m over 1 s: constant holds, linear is halfway at 0.5 s, cubic
    // with flat tangents is the smoothstep.
    let at_half = |flags: i32, data: [f32; 4]| {
        let mut f = Fbx::new(1, (2, 1), (0, 1), 100.0);
        let m = f.model("Box", "Mesh", 0, &[]);
        f.cube(m, [0.0, 0.0, 0.0], 0.5, [0.8, 0.2, 0.2]);
        f.anim(
            "Lift",
            m,
            "Lcl Translation",
            "d|Y",
            &[(0.0, 0.0), (1.0, 1.0)],
            flags,
            data,
        );
        let imp = import(
            &f.bytes(),
            None,
            &ImportOptions {
                fps: 4.0,
                ..ImportOptions::default()
            },
        )
        .expect("import");
        let (file, t) = load(&imp.template);
        let _ = file;
        let a = t
            .actions
            .iter()
            .position(|a| a.name == "Lift")
            .expect("Lift");
        (0..t.actions[a].cels.len() as i64)
            .map(|c| f64::from(t.pose(a, c).expect("pose")[0].world.m[3][1]))
            .collect::<Vec<_>>()
    };
    let constant = at_half(0x2, [0.0; 4]);
    let linear = at_half(0x4, [0.0; 4]);
    let cubic = at_half(0x8, [0.0, 0.0, f32::from_bits(0x0d05_0d05), 0.0]);
    assert_eq!(constant.len(), 5);
    let y = |v: &Vec<f64>, k: usize| v[k] - v[0];
    assert!(y(&constant, 2).abs() < 1e-3, "{constant:?}");
    assert!((y(&linear, 2) - 5.0).abs() < 1e-3, "{linear:?}");
    assert!((y(&cubic, 2) - 5.0).abs() < 1e-3, "{cubic:?}");
    assert!(
        (y(&cubic, 1) - 10.0 * (3.0 * 0.0625 - 2.0 * 0.015625)).abs() < 1e-3,
        "{cubic:?}"
    );
    assert!((y(&linear, 1) - 2.5).abs() < 1e-3);
}

// --- Review regressions ---------------------------------------------------------------------

/// Convert with the default options: the glTF JSON, the warnings.
fn converted(bytes: &[u8]) -> (serde_json::Value, Vec<String>) {
    let c = mm_gltf::fbx::convert(
        Named {
            name: "",
            data: bytes,
        },
        &[],
        None,
        &mm_gltf::fbx::ConvertOptions::default(),
    )
    .expect("converts");
    let len = u32::from_le_bytes(c.glb[12..16].try_into().expect("4")) as usize;
    (
        serde_json::from_slice(&c.glb[20..20 + len]).expect("json"),
        c.warnings,
    )
}

fn node_named<'j>(j: &'j serde_json::Value, name: &str) -> &'j serde_json::Value {
    j["nodes"]
        .as_array()
        .expect("nodes")
        .iter()
        .find(|n| n["name"] == name)
        .unwrap_or_else(|| panic!("no node {name}"))
}

fn f3(v: &serde_json::Value) -> [f64; 3] {
    std::array::from_fn(|k| v[k].as_f64().expect("number"))
}

/// A skin on `geo` with one cluster on `bone`: `indexes` all point 0, weight 1.
fn skin(f: &mut Fbx, geo: i64, bone: i64, indexes: usize) -> (i64, i64) {
    let skin = f.id();
    f.objects.push(n(
        "Deformer",
        vec![Prop::I64(skin), s("S\0\u{1}Deformer"), s("Skin")],
        vec![],
    ));
    f.connect(skin, geo, None);
    let cl = f.id();
    f.objects.push(n(
        "Deformer",
        vec![Prop::I64(cl), s("C\0\u{1}SubDeformer"), s("Cluster")],
        vec![
            n("Indexes", vec![Prop::I32Array(vec![0; indexes])], vec![]),
            n("Weights", vec![Prop::F64Array(vec![1.0; indexes])], vec![]),
        ],
    ));
    f.connect(cl, skin, None);
    f.connect(bone, cl, None);
    (skin, cl)
}

/// A 55 KB file: a million skin entries for one point, the cluster linked to its skin
/// 129 times (the same link again, and under other property names).
fn skin_links_doc() -> Document {
    let mut f = Fbx::new(1, (2, 1), (0, 1), 100.0);
    let m = f.model("Box", "Mesh", 0, &[]);
    let g = f.cube(m, [0.0; 3], 1.0, [1.0; 3]);
    let bone = f.model("Bone", "LimbNode", 0, &[]);
    let (skin_id, cl) = skin(&mut f, g, bone, 1 << 20);
    for k in 0..64 {
        f.connect(cl, skin_id, None);
        f.connect(cl, skin_id, Some(&format!("p{k}")));
    }
    f.doc()
}

/// A box skinned to two bones (four corners each), the second one turning.
fn skinned_doc() -> Document {
    let mut f = Fbx::new(1, (2, 1), (0, 1), 100.0);
    let m = f.model("Box", "Mesh", 0, &[]);
    let g = f.cube(m, [0.0; 3], 1.0, [0.8, 0.6, 0.2]);
    let root = f.model("Root", "LimbNode", 0, &[]);
    let tip = f.model(
        "Tip",
        "LimbNode",
        root,
        &[("Lcl Translation", "Lcl Translation", d3([0.0, 0.0, 0.5]))],
    );
    let sk = f.id();
    f.objects.push(n(
        "Deformer",
        vec![Prop::I64(sk), s("S\0\u{1}Deformer"), s("Skin")],
        vec![],
    ));
    f.connect(sk, g, None);
    for (bone, idx) in [(root, [0, 1, 2, 3]), (tip, [4, 5, 6, 7])] {
        let cl = f.id();
        f.objects.push(n(
            "Deformer",
            vec![Prop::I64(cl), s("C\0\u{1}SubDeformer"), s("Cluster")],
            vec![
                n("Indexes", vec![Prop::I32Array(idx.to_vec())], vec![]),
                n("Weights", vec![Prop::F64Array(vec![1.0; 4])], vec![]),
            ],
        ));
        f.connect(cl, sk, None);
        f.connect(bone, cl, None);
    }
    f.anim(
        "Bend",
        tip,
        "Lcl Rotation",
        "d|X",
        &[(0.0, 0.0), (1.0, 45.0)],
        0x4,
        [0.0; 4],
    );
    f.doc()
}

#[test]
fn a_cluster_linked_many_times_is_read_once() {
    // Review: this made the skin take gigabytes: links are now one per connection, a
    // cluster is read once per skin, and a point keeps at most eight influences.
    let bytes = write_binary(&skin_links_doc(), 7400, Some(32));
    assert!(bytes.len() < 64 << 10, "{}", bytes.len());
    let t = std::time::Instant::now();
    let (j, _) = converted(&bytes);
    assert_eq!(j["skins"][0]["joints"].as_array().expect("joints").len(), 2);
    assert!(t.elapsed().as_secs() < 20, "{:?}", t.elapsed());
}

#[test]
fn skin_cluster_entries_are_budgeted() {
    // Review: a cluster shared by many skins was read again for each. 20 skins sharing
    // one cluster of a million entries: 20 M entries read, over the 16 M budget.
    let mut f = Fbx::new(1, (2, 1), (0, 1), 100.0);
    let m = f.model("Box", "Mesh", 0, &[]);
    let bone = f.model("Bone", "LimbNode", 0, &[]);
    let g0 = f.cube(m, [0.0; 3], 1.0, [1.0; 3]);
    let (_, cl) = skin(&mut f, g0, bone, 1 << 20);
    for _ in 1..20 {
        let g = f.cube(m, [0.0; 3], 1.0, [1.0; 3]);
        let sk = f.id();
        f.objects.push(n(
            "Deformer",
            vec![Prop::I64(sk), s("S\0\u{1}Deformer"), s("Skin")],
            vec![],
        ));
        f.connect(sk, g, None);
        f.connect(cl, sk, None);
    }
    let e = refused(&write_binary(&f.doc(), 7400, Some(32)));
    assert!(e.contains("skin cluster entries"), "{e}");
}

#[test]
fn bind_poses_and_shared_videos_are_read_once() {
    // Review: the bind pose was read again for every skinned geometry, and a Video
    // shared by many textures copied, decoded and hashed again for each (also when it
    // is not an image). Both now once: these files took minutes.
    let mut f = Fbx::new(1, (2, 1), (0, 1), 100.0);
    let m = f.model("Box", "Mesh", 0, &[]);
    let bone = f.model("Bone", "LimbNode", 0, &[]);
    for _ in 0..1_000 {
        let g = f.cube(m, [0.0; 3], 1.0, [1.0; 3]);
        skin(&mut f, g, bone, 8);
    }
    let pose = f.id();
    let identity = vec![
        1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
    ];
    let nodes = (0..60_000)
        .map(|_| {
            n(
                "PoseNode",
                vec![],
                vec![
                    n("Node", vec![Prop::I64(bone)], vec![]),
                    n("Matrix", vec![Prop::F64Array(identity.clone())], vec![]),
                ],
            )
        })
        .collect();
    f.objects.push(n(
        "Pose",
        vec![Prop::I64(pose), s("P\0\u{1}Pose"), s("BindPose")],
        nodes,
    ));
    // 1,000 materials, each with a texture of one shared 8 MiB Video that is no image.
    let video = f.id();
    let mut content = vec![0x55u8; 8 << 20];
    content[0] = 0;
    f.objects.push(n(
        "Video",
        vec![Prop::I64(video), s("V\0\u{1}Video"), s("Clip")],
        vec![n("Content", vec![Prop::Raw(content)], vec![])],
    ));
    let g = f.id();
    let mut idx = Vec::new();
    for _ in 0..1_000 {
        idx.extend([0, 1, !2]);
    }
    f.objects.push(n(
        "Geometry",
        vec![Prop::I64(g), s("G\0\u{1}Geometry"), s("Mesh")],
        vec![
            n(
                "Vertices",
                vec![Prop::F64Array(vec![
                    0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0,
                ])],
                vec![],
            ),
            n("PolygonVertexIndex", vec![Prop::I32Array(idx)], vec![]),
            n(
                "LayerElementMaterial",
                vec![Prop::I32(0)],
                vec![
                    n("MappingInformationType", vec![s("ByPolygon")], vec![]),
                    n("ReferenceInformationType", vec![s("IndexToDirect")], vec![]),
                    n(
                        "Materials",
                        vec![Prop::I32Array((0..1_000).collect())],
                        vec![],
                    ),
                ],
            ),
        ],
    ));
    let tm = f.model("Textured", "Mesh", 0, &[]);
    f.connect(g, tm, None);
    for _ in 0..1_000 {
        let mat = f.id();
        f.objects.push(n(
            "Material",
            vec![Prop::I64(mat), s("M\0\u{1}Material"), s("")],
            vec![],
        ));
        f.connect(mat, tm, None);
        let tex = f.id();
        f.objects.push(n(
            "Texture",
            vec![Prop::I64(tex), s("T\0\u{1}Texture"), s("")],
            vec![],
        ));
        f.connect(tex, mat, Some("DiffuseColor"));
        f.connect(video, tex, None);
    }
    let bytes = write_binary(&f.doc(), 7400, Some(32));
    let t = std::time::Instant::now();
    let (j, w) = converted(&bytes);
    assert!(t.elapsed().as_secs() < 10, "{:?}", t.elapsed());
    assert_eq!(j["skins"].as_array().expect("skins").len(), 1_000);
    assert!(w.iter().any(|w| w.contains("not a PNG")), "{w:?}");
}

#[test]
fn a_curve_shared_by_many_models_is_read_once() {
    // Review: a curve node animating many models had its curves read again for each
    // (300 × 100 k keys went over the 4 M key budget).
    let mut f = Fbx::new(1, (2, 1), (0, 1), 100.0);
    let root = f.model("Root", "Mesh", 0, &[]);
    f.cube(root, [0.0; 3], 1.0, [1.0; 3]);
    let ids: Vec<i64> = (0..300)
        .map(|i| f.model(&format!("N{i}"), "Null", root, &[]))
        .collect();
    let keys: Vec<(f64, f64)> = (0..100_000)
        .map(|k| (f64::from(k) / 100_000.0, f64::from(k)))
        .collect();
    let layer = f.stack("Shake", 1.0);
    f.curve(
        layer,
        ids[0],
        "Lcl Translation",
        "d|Y",
        &keys,
        0x4,
        [0.0; 4],
    );
    let cn = f
        .objects
        .iter()
        .rev()
        .find(|o| o.name == "AnimationCurveNode")
        .and_then(|o| o.props[0].as_i64())
        .expect("curve node");
    for &id in &ids[1..] {
        f.connect(cn, id, Some("Lcl Translation"));
    }
    let (j, _) = converted(&f.bytes());
    // Every model moves (three channels each).
    assert_eq!(
        j["animations"][0]["channels"]
            .as_array()
            .expect("channels")
            .len(),
        900
    );
}

#[test]
fn inherit_types_place_children_as_the_fbx_sdk_does() {
    // Review: RrSs (Unreal's, and the default) was read as RSrs, and Rrs dropped the
    // parent's scale from the child's position too.
    let build = |inherit: i32| {
        let mut f = Fbx::new(1, (2, 1), (0, 1), 100.0);
        let p = f.model(
            "Parent",
            "Null",
            0,
            &[("Lcl Scaling", "Lcl Scaling", d3([3.0, 1.0, 1.0]))],
        );
        let c = f.model(
            "Child",
            "Mesh",
            p,
            &[
                ("InheritType", "enum", vec![Prop::I32(inherit)]),
                ("Lcl Translation", "Lcl Translation", d3([1.0, 0.0, 0.0])),
                ("Lcl Rotation", "Lcl Rotation", d3([0.0, 0.0, 45.0])),
            ],
        );
        f.cube(c, [0.0; 3], 0.5, [1.0; 3]);
        let (j, _) = converted(&f.bytes());
        let child = node_named(&j, "Child");
        let m: Vec<f64> = match child.get("matrix") {
            Some(m) => m
                .as_array()
                .expect("matrix")
                .iter()
                .map(|v| v.as_f64().expect("n"))
                .collect(),
            None => {
                // TRS: translation only matters here (and the axes, from rotation/scale).
                let (t, r, s) = (
                    f3(&child["translation"]),
                    child["rotation"].clone(),
                    f3(&child["scale"]),
                );
                let q: Vec<f64> = r
                    .as_array()
                    .expect("q")
                    .iter()
                    .map(|v| v.as_f64().expect("n"))
                    .collect();
                let (x, y, z, w) = (q[0], q[1], q[2], q[3]);
                let rot = [
                    [
                        1.0 - 2.0 * (y * y + z * z),
                        2.0 * (x * y + z * w),
                        2.0 * (x * z - y * w),
                    ],
                    [
                        2.0 * (x * y - z * w),
                        1.0 - 2.0 * (x * x + z * z),
                        2.0 * (y * z + x * w),
                    ],
                    [
                        2.0 * (x * z + y * w),
                        2.0 * (y * z - x * w),
                        1.0 - 2.0 * (x * x + y * y),
                    ],
                ];
                let mut m = vec![0.0; 16];
                for c in 0..3 {
                    for r in 0..3 {
                        m[c * 4 + r] = rot[c][r] * s[c];
                    }
                }
                m[12..15].copy_from_slice(&t);
                m[15] = 1.0;
                m
            }
        };
        // World (the parent is a plain scale): columns times (3, 1, 1).
        let ps = f3(&node_named(&j, "Parent")["scale"]);
        let axis = |c: usize| [m[c * 4] * ps[0], m[c * 4 + 1] * ps[1], m[c * 4 + 2] * ps[2]];
        let pos = [m[12] * ps[0], m[13] * ps[1], m[14] * ps[2]];
        (axis(0), axis(1), pos)
    };
    let h = 0.5f64.sqrt();
    let near = |a: [f64; 3], b: [f64; 3]| (0..3).all(|k| (a[k] - b[k]).abs() < 1e-5);
    // RSrs: the parent's scale shears the turned child.
    let (x, y, pos) = build(1);
    assert!(
        near(x, [3.0 * h, h, 0.0]) && near(y, [-3.0 * h, h, 0.0]),
        "{x:?} {y:?}"
    );
    assert!(near(pos, [3.0, 0.0, 0.0]));
    // RrSs: the child's x stretched 3 times, then turned; its axes stay square.
    let (x, y, pos) = build(0);
    assert!(
        near(x, [3.0 * h, 3.0 * h, 0.0]) && near(y, [-h, h, 0.0]),
        "{x:?} {y:?}"
    );
    assert!(near(pos, [3.0, 0.0, 0.0]));
    // Rrs: no parent scale on the child's axes, but on its position.
    let (x, y, pos) = build(2);
    assert!(near(x, [h, h, 0.0]) && near(y, [-h, h, 0.0]), "{x:?} {y:?}");
    assert!(near(pos, [3.0, 0.0, 0.0]), "{pos:?}");
}

#[test]
fn rrs_children_of_an_animated_scale_keep_their_size() {
    // Review: baking used the parent's rest scale, not its sampled one. The parent
    // grows from 1 to 2; an Rrs child keeps its size and moves out with the scale.
    let mut f = Fbx::new(1, (2, 1), (0, 1), 100.0);
    let p = f.model("Parent", "Mesh", 0, &[]);
    f.cube(p, [0.0; 3], 0.2, [1.0, 0.0, 0.0]);
    let c = f.model(
        "Child",
        "Mesh",
        p,
        &[
            ("InheritType", "enum", vec![Prop::I32(2)]),
            ("Lcl Translation", "Lcl Translation", d3([1.0, 0.0, 0.0])),
        ],
    );
    f.cube(c, [0.0; 3], 0.5, [0.0, 0.0, 1.0]);
    let layer = f.stack("Grow", 1.0);
    for axis in ["d|X", "d|Y", "d|Z"] {
        f.curve(
            layer,
            p,
            "Lcl Scaling",
            axis,
            &[(0.0, 1.0), (1.0, 2.0)],
            0x4,
            [0.0; 4],
        );
    }
    let imp = import(&f.bytes(), None, &ImportOptions::default()).expect("import");
    let (_, t) = load(&imp.template);
    let a = t
        .actions
        .iter()
        .position(|a| a.name == "Grow")
        .expect("Grow");
    let last = t.actions[a].cels.len() as i64 - 1;
    let at = |pp: &mm_model::PosedPart<'_>, x: f32| {
        let v = pp.world.transform_point(mm_math::Vec3::new(x, 0.0, 0.0));
        [f64::from(v.x), f64::from(v.y), f64::from(v.z)]
    };
    let dist = |a: [f64; 3], b: [f64; 3]| (0..3).map(|k| (a[k] - b[k]).powi(2)).sum::<f64>().sqrt();
    let size = |pp: &mm_model::PosedPart<'_>| dist(at(pp, 1.0), at(pp, 0.0));
    let (p0, p1) = (t.pose(a, 0).expect("pose"), t.pose(a, last).expect("pose"));
    // Part 0 the parent, part 1 the child.
    assert!((size(&p1[0]) / size(&p0[0]) - 2.0).abs() < 1e-3);
    assert!((size(&p1[1]) / size(&p0[1]) - 1.0).abs() < 1e-3);
    let d = |p: &[mm_model::PosedPart<'_>]| dist(at(&p[0], 0.0), at(&p[1], 0.0));
    assert!(
        (d(&p1) / d(&p0) - 2.0).abs() < 1e-3,
        "{} {}",
        d(&p0),
        d(&p1)
    );
}

#[test]
fn instances_keep_their_own_materials() {
    // Review: a geometry used by two models took the first one's materials for both.
    let mut f = Fbx::new(1, (2, 1), (0, 1), 100.0);
    let a = f.model("A", "Mesh", 0, &[]);
    let g = f.cube(a, [0.0; 3], 1.0, [1.0, 0.0, 0.0]);
    let b = f.model(
        "B",
        "Mesh",
        0,
        &[("Lcl Translation", "Lcl Translation", d3([3.0, 0.0, 0.0]))],
    );
    f.connect(g, b, None);
    let m = f.id();
    f.objects.push(n(
        "Material",
        vec![Prop::I64(m), s("Blue\0\u{1}Material"), s("")],
        vec![p70(&[("DiffuseColor", "Color", d3([0.0, 0.0, 1.0]))])],
    ));
    f.connect(m, b, None);
    let (j, _) = converted(&f.bytes());
    let mat_of = |name: &str| {
        let mesh = node_named(&j, name)["mesh"].as_u64().expect("mesh") as usize;
        let mi = j["meshes"][mesh]["primitives"][0]["material"]
            .as_u64()
            .expect("material") as usize;
        j["materials"][mi]["name"]
            .as_str()
            .expect("name")
            .to_string()
    };
    assert_eq!(mat_of("A"), "Paint");
    assert_eq!(mat_of("B"), "Blue");
}

#[test]
fn huge_concave_polygons_are_left_out_not_fanned() {
    // Beyond 1,024 corners: a convex polygon is fanned, a concave one left out.
    let ngon = |concave: bool| {
        let mut f = Fbx::new(1, (2, 1), (0, 1), 100.0);
        let m = f.model("P", "Mesh", 0, &[]);
        let g = f.id();
        let k = 1_500;
        let pts: Vec<f64> = (0..k)
            .flat_map(|i| {
                let a = f64::from(i) / f64::from(k) * std::f64::consts::TAU;
                let r = if concave && i % 2 == 1 { 0.5 } else { 1.0 };
                [r * a.cos(), r * a.sin(), 0.0]
            })
            .collect();
        let mut idx: Vec<i32> = (0..k).collect();
        idx[k as usize - 1] = !(k - 1);
        f.objects.push(n(
            "Geometry",
            vec![Prop::I64(g), s("G\0\u{1}Geometry"), s("Mesh")],
            vec![
                n("Vertices", vec![Prop::F64Array(pts)], vec![]),
                n("PolygonVertexIndex", vec![Prop::I32Array(idx)], vec![]),
            ],
        ));
        f.connect(g, m, None);
        // A triangle beside it, so the mesh is not empty.
        let g2 = f.id();
        f.objects.push(n(
            "Geometry",
            vec![Prop::I64(g2), s("T\0\u{1}Geometry"), s("Mesh")],
            vec![
                n(
                    "Vertices",
                    vec![Prop::F64Array(vec![
                        5.0, 0.0, 0.0, 6.0, 0.0, 0.0, 5.0, 1.0, 0.0,
                    ])],
                    vec![],
                ),
                n(
                    "PolygonVertexIndex",
                    vec![Prop::I32Array(vec![0, 1, -3])],
                    vec![],
                ),
            ],
        ));
        let m2 = f.model("T", "Mesh", 0, &[]);
        f.connect(g2, m2, None);
        converted(&f.bytes())
    };
    let (j, w) = ngon(false);
    assert_eq!(j["meshes"].as_array().expect("meshes").len(), 2);
    assert!(!w.iter().any(|w| w.contains("left out")), "{w:?}");
    let (j, w) = ngon(true);
    assert_eq!(j["meshes"].as_array().expect("meshes").len(), 1, "{w:?}");
    assert!(w.iter().any(|w| w.contains("concave polygons")), "{w:?}");
}

#[test]
fn ortho_cameras_take_orthozoom_as_the_larger_side() {
    // An orthographic camera: OrthoZoom is the larger side, as Blender writes it
    // (ortho_scale 4 at 16:9 is Blender's glTF xmag 2, ymag 1.125).
    for (w, h, want) in [
        (1920.0, 1080.0, [2.0, 1.125]),
        (1080.0, 1920.0, [1.125, 2.0]),
    ] {
        let mut f = Fbx::new(1, (2, 1), (0, 1), 100.0);
        let m = f.model("Box", "Mesh", 0, &[]);
        f.cube(m, [0.0; 3], 1.0, [1.0; 3]);
        let cam = f.model("Ortho", "Camera", 0, &[]);
        let ca = f.id();
        f.objects.push(n(
            "NodeAttribute",
            vec![Prop::I64(ca), s("Ortho\0\u{1}NodeAttribute"), s("Camera")],
            vec![p70(&[
                ("CameraProjectionType", "enum", vec![Prop::I32(1)]),
                ("OrthoZoom", "double", vec![Prop::F64(4.0)]),
                ("AspectWidth", "double", vec![Prop::F64(w)]),
                ("AspectHeight", "double", vec![Prop::F64(h)]),
            ])],
        ));
        f.connect(ca, cam, None);
        let (j, _) = converted(&f.bytes());
        let o = &j["cameras"][0]["orthographic"];
        assert!(
            (o["xmag"].as_f64().expect("x") - want[0]).abs() < 1e-9
                && (o["ymag"].as_f64().expect("y") - want[1]).abs() < 1e-9,
            "{o}"
        );
    }
}

#[test]
fn normals_indexed_minus_one_are_the_face_normal() {
    // Normals indexed -1 have no data: the polygon's own normal, not a zero one.
    let mut f = Fbx::new(1, (2, 1), (0, 1), 100.0);
    let m = f.model("Tri", "Mesh", 0, &[]);
    let g = f.id();
    f.objects.push(n(
        "Geometry",
        vec![Prop::I64(g), s("G\0\u{1}Geometry"), s("Mesh")],
        vec![
            n(
                "Vertices",
                vec![Prop::F64Array(vec![
                    0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0,
                ])],
                vec![],
            ),
            n(
                "PolygonVertexIndex",
                vec![Prop::I32Array(vec![0, 1, -3])],
                vec![],
            ),
            n(
                "LayerElementNormal",
                vec![Prop::I32(0)],
                vec![
                    n("MappingInformationType", vec![s("ByPolygonVertex")], vec![]),
                    n("ReferenceInformationType", vec![s("IndexToDirect")], vec![]),
                    n("Normals", vec![Prop::F64Array(vec![0.0, 0.0, 1.0])], vec![]),
                    n(
                        "NormalsIndex",
                        vec![Prop::I32Array(vec![0, -1, -1])],
                        vec![],
                    ),
                ],
            ),
        ],
    ));
    f.connect(g, m, None);
    let c = mm_gltf::fbx::convert(
        Named {
            name: "",
            data: &f.bytes(),
        },
        &[],
        None,
        &mm_gltf::fbx::ConvertOptions::default(),
    )
    .expect("converts");
    let len = u32::from_le_bytes(c.glb[12..16].try_into().expect("4")) as usize;
    let j: serde_json::Value = serde_json::from_slice(&c.glb[20..20 + len]).expect("json");
    let acc = &j["accessors"][j["meshes"][0]["primitives"][0]["attributes"]["NORMAL"]
        .as_u64()
        .expect("normals") as usize];
    let view = &j["bufferViews"][acc["bufferView"].as_u64().expect("view") as usize];
    let off = 20 + len + 8 + view["byteOffset"].as_u64().unwrap_or(0) as usize;
    let normals: Vec<f32> = (0..acc["count"].as_u64().expect("count") as usize * 3)
        .map(|k| f32::from_le_bytes(c.glb[off + 4 * k..off + 4 * k + 4].try_into().expect("4")))
        .collect();
    for v in normals.chunks(3) {
        assert_eq!(v, [0.0, 0.0, 1.0], "{normals:?}");
    }
}

#[test]
fn layered_textures_are_reported() {
    // A layered texture on the diffuse colour: not read, and said so.
    let mut f = Fbx::new(1, (2, 1), (0, 1), 100.0);
    let m = f.model("Box", "Mesh", 0, &[]);
    f.cube(m, [0.0; 3], 1.0, [0.5, 0.5, 0.5]);
    let mat = f
        .objects
        .iter()
        .find(|o| o.name == "Material")
        .and_then(|o| o.props[0].as_i64())
        .expect("material");
    let lt = f.id();
    f.objects.push(n(
        "LayeredTexture",
        vec![Prop::I64(lt), s("L\0\u{1}LayeredTexture"), s("")],
        vec![],
    ));
    f.connect(lt, mat, Some("DiffuseColor"));
    let (_, w) = converted(&f.bytes());
    assert!(w.iter().any(|w| w.contains("layered texture")), "{w:?}");
}

#[test]
fn ascii_layer_indices_that_overflow_are_no_data() {
    // An ASCII file whose normals index is i64::MAX: no data, no overflow.
    let text = "; FBX 7.4.0 project file\nObjects: { Model: 1, \"Model::mesh\", \"Mesh\" {} Geometry: 2, \"Geometry::g\", \"Mesh\" { Vertices: *9 { a: 0,0,0,1,0,0,0,1,0 } PolygonVertexIndex: *3 { a: 0,1,-3 } LayerElementNormal: 0 { MappingInformationType: \"AllSame\" ReferenceInformationType: \"IndexToDirect\" Normals: *3 { a: 0,0,1 } NormalsIndex: *1 { a: 9223372036854775807 } } } } Connections: { C: \"OO\",2,1 }";
    converted(text.as_bytes());
}

// --- Second review round -------------------------------------------------------------------

/// Convert with the default options, expecting a refusal: its message.
fn convert_refused(bytes: &[u8]) -> String {
    match mm_gltf::fbx::convert(
        Named {
            name: "",
            data: bytes,
        },
        &[],
        None,
        &mm_gltf::fbx::ConvertOptions::default(),
    ) {
        Ok(_) => panic!("accepted"),
        Err(e) => e.to_string(),
    }
}

/// A chain of `d` nodes (inheriting 1, plain products) under `parent`: the last one.
fn chain(f: &mut Fbx, parent: i64, d: usize) -> i64 {
    let mut p = parent;
    for i in 0..d {
        p = f.model(
            &format!("c{i}"),
            "Null",
            p,
            &[("InheritType", "enum", vec![Prop::I32(1)])],
        );
    }
    p
}

#[test]
fn skin_weights_and_indexes_must_match() {
    // Review: one index and a million weights, shared by many instances, had every
    // weight copied for each while one entry was counted.
    let mut f = Fbx::new(1, (2, 1), (0, 1), 100.0);
    let m = f.model("Box", "Mesh", 0, &[]);
    let g = f.cube(m, [0.0; 3], 1.0, [1.0; 3]);
    let bone = f.model("Bone", "LimbNode", 0, &[]);
    let (_, cl) = skin(&mut f, g, bone, 1);
    let c = f
        .objects
        .iter_mut()
        .find(|o| o.props[0].as_i64() == Some(cl))
        .expect("cluster");
    c.children[1].props[0] = Prop::F64Array(vec![1.0; 1 << 20]);
    let e = convert_refused(&write_binary(&f.doc(), 7400, Some(32)));
    assert!(e.contains("1 indexes but 1048576 weights"), "{e}");

    // Matching lengths: each instance's read counts (weights too), so 20 instances of
    // a geometry whose cluster has 512 Ki entries go over the 16 Mi budget.
    let mut f = Fbx::new(1, (2, 1), (0, 1), 100.0);
    let m = f.model("Box", "Mesh", 0, &[]);
    let g = f.cube(m, [0.0; 3], 1.0, [1.0; 3]);
    let bone = f.model("Bone", "LimbNode", 0, &[]);
    skin(&mut f, g, bone, 512 << 10);
    let one = write_binary(&f.doc(), 7400, Some(32));
    assert_eq!(
        converted(&one).0["skins"].as_array().expect("skins").len(),
        1
    );
    for k in 0..20 {
        let mk = f.model(&format!("Box{k}"), "Mesh", 0, &[]);
        f.connect(g, mk, None);
    }
    let e = convert_refused(&write_binary(&f.doc(), 7400, Some(32)));
    assert!(e.contains("skin cluster entries"), "{e}");
}

#[test]
fn animation_sampling_is_budgeted() {
    // Review: an animated RrSs node under a long chain had every ancestor evaluated per
    // cel (a 3.9 MB file took 98 s). Ancestors that do not move are evaluated once: 20,000
    // of them over 3,601 cels (10 minutes at 6 per second) would be 72 M evaluations, over the 16 M budget.
    let mut f = Fbx::new(1, (2, 1), (0, 1), 100.0);
    let root = f.model("Root", "Mesh", 0, &[]);
    f.cube(root, [0.0; 3], 1.0, [1.0; 3]);
    let p = chain(&mut f, root, 20_000);
    let leaf = f.model(
        "Leaf",
        "Null",
        p,
        &[("InheritType", "enum", vec![Prop::I32(0)])],
    );
    let layer = f.stack("Long", 600.0);
    f.curve(
        layer,
        leaf,
        "Lcl Translation",
        "d|X",
        &[(0.0, 0.0), (600.0, 1.0)],
        0x4,
        [0.0; 4],
    );
    let (j, _) = converted(&f.bytes());
    assert_eq!(j["animations"].as_array().expect("animations").len(), 1);

    // When they do move, they count: the same chain under an animated root.
    let mut f = Fbx::new(1, (2, 1), (0, 1), 100.0);
    let root = f.model("Root", "Mesh", 0, &[]);
    f.cube(root, [0.0; 3], 1.0, [1.0; 3]);
    let p = chain(&mut f, root, 5_000);
    let leaf = f.model(
        "Leaf",
        "Null",
        p,
        &[("InheritType", "enum", vec![Prop::I32(0)])],
    );
    let layer = f.stack("Long", 600.0);
    for id in [root, leaf] {
        f.curve(
            layer,
            id,
            "Lcl Translation",
            "d|X",
            &[(0.0, 0.0), (600.0, 1.0)],
            0x4,
            [0.0; 4],
        );
    }
    let e = convert_refused(&f.bytes());
    assert!(e.contains("too many transforms to evaluate"), "{e}");
}

#[test]
fn a_material_connected_twice_is_two_slots() {
    // Review: removing repeated connections also merged a model's repeated material
    // slots ([Red, Blue, Red]), so the third polygon lost its material and later slots
    // moved up one.
    let mut f = Fbx::new(1, (2, 1), (0, 1), 100.0);
    let m = f.model("Obj", "Mesh", 0, &[]);
    let g = f.id();
    let mut v = Vec::new();
    let mut idx = Vec::new();
    for k in 0..3 {
        for (x, y) in [(0., 0.), (1., 0.), (1., 1.), (0., 1.)] {
            v.extend([f64::from(k) * 2.0 + x, y, 0.0]);
        }
        idx.extend([k * 4, k * 4 + 1, k * 4 + 2, !(k * 4 + 3)]);
    }
    f.objects.push(n(
        "Geometry",
        vec![Prop::I64(g), s("G\0\u{1}Geometry"), s("Mesh")],
        vec![
            n("Vertices", vec![Prop::F64Array(v)], vec![]),
            n("PolygonVertexIndex", vec![Prop::I32Array(idx)], vec![]),
            n(
                "LayerElementMaterial",
                vec![Prop::I32(0)],
                vec![
                    n("MappingInformationType", vec![s("ByPolygon")], vec![]),
                    n("ReferenceInformationType", vec![s("IndexToDirect")], vec![]),
                    n("Materials", vec![Prop::I32Array(vec![0, 1, 3])], vec![]),
                ],
            ),
        ],
    ));
    f.connect(g, m, None);
    let mut mat = |name: &str| {
        let id = f.id();
        f.objects.push(n(
            "Material",
            vec![Prop::I64(id), s(&format!("{name}\0\u{1}Material")), s("")],
            vec![],
        ));
        id
    };
    let (red, blue, green) = (mat("Red"), mat("Blue"), mat("Green"));
    for id in [red, blue, red, green] {
        f.connect(id, m, None);
    }
    let (j, w) = converted(&f.bytes());
    let names: Vec<&str> = j["meshes"][0]["primitives"]
        .as_array()
        .expect("primitives")
        .iter()
        .map(|p| {
            j["materials"][p["material"].as_u64().expect("material") as usize]["name"]
                .as_str()
                .expect("name")
        })
        .collect();
    assert_eq!(names, ["Red", "Blue", "Green"], "{w:?}");
}

/// A geometry of one triangle repeated `tris` times (3 corners each), not connected.
fn triangles(f: &mut Fbx, tris: usize) -> i64 {
    let g = f.id();
    let mut idx = Vec::with_capacity(tris * 3);
    for _ in 0..tris {
        idx.extend([0, 1, !2]);
    }
    f.objects.push(n(
        "Geometry",
        vec![Prop::I64(g), s("Tri\0\u{1}Geometry"), s("Mesh")],
        vec![
            n(
                "Vertices",
                vec![Prop::F64Array(vec![0., 0., 0., 1., 0., 0., 0., 1., 0.])],
                vec![],
            ),
            n("PolygonVertexIndex", vec![Prop::I32Array(idx)], vec![]),
        ],
    ));
    g
}

#[test]
fn a_geometry_connected_twice_is_one_mesh() {
    // Review: keeping repeated connections (for material slots) also kept a repeated
    // geometry link, which added the same mesh again on a child node.
    let mut f = Fbx::new(1, (2, 1), (0, 1), 100.0);
    let m = f.model("Obj", "Mesh", 0, &[]);
    let g = triangles(&mut f, 1);
    f.connect(g, m, None);
    f.connect(g, m, None);
    let (j, w) = converted(&f.bytes());
    assert_eq!(j["meshes"].as_array().expect("meshes").len(), 1, "{w:?}");
    assert_eq!(node_named(&j, "Obj")["mesh"], 0);
    let nodes = j["nodes"].as_array().expect("nodes");
    assert_eq!(nodes.len(), 1, "{nodes:?}");
}

#[test]
fn shared_meshes_count_their_corners_per_instance() {
    // Review: an instance that reused a mesh made for an earlier one (same geometry,
    // transform and materials) was not counted. A geometry of 1.5 Mi corners in six
    // models is 9 Mi corners, over the 8 Mi budget; in five it is within.
    let mut f = Fbx::new(1, (2, 1), (0, 1), 100.0);
    let g = triangles(&mut f, 1 << 19);
    for k in 0..5 {
        let m = f.model(&format!("m{k}"), "Mesh", 0, &[]);
        f.connect(g, m, None);
    }
    let (j, _) = converted(&f.bytes());
    assert_eq!(j["meshes"].as_array().expect("meshes").len(), 1);
    let m = f.model("m5", "Mesh", 0, &[]);
    f.connect(g, m, None);
    let e = convert_refused(&f.bytes());
    assert!(e.contains("polygon corners"), "{e}");
}

#[test]
fn a_geometry_is_read_once_for_all_its_instances() {
    // Review: each instance copied and scanned the whole Vertices array again (this
    // took 40 s). A million control points used by 1,000 models count once (8 Mi at
    // most).
    let mut f = Fbx::new(1, (2, 1), (0, 1), 100.0);
    let g = f.id();
    let mut v = vec![0.0f64; 3 << 20];
    v[3] = 1.0;
    v[7] = 1.0;
    f.objects.push(n(
        "Geometry",
        vec![Prop::I64(g), s("G\0\u{1}Geometry"), s("Mesh")],
        vec![
            n("Vertices", vec![Prop::F64Array(v)], vec![]),
            n(
                "PolygonVertexIndex",
                vec![Prop::I32Array(vec![0, 1, -3])],
                vec![],
            ),
        ],
    ));
    for k in 0..1_000 {
        let m = f.model(
            &format!("m{k}"),
            "Mesh",
            0,
            &[(
                "GeometricTranslation",
                "Vector3D",
                d3([f64::from(k), 0.0, 0.0]),
            )],
        );
        f.connect(g, m, None);
    }
    let bytes = write_binary(&f.doc(), 7400, Some(32));
    let t = std::time::Instant::now();
    let (j, _) = converted(&bytes);
    assert!(t.elapsed().as_secs() < 15, "{:?}", t.elapsed());
    assert_eq!(j["meshes"].as_array().expect("meshes").len(), 1_000);
}

#[test]
fn a_clusters_bone_is_found_once() {
    // Review: each skin sharing a cluster walked all the cluster's connections again to
    // find its bone (2,000 skins × 200,000 links before it: 400 M visits, over the
    // 64 M budget, and 50 s); empty clusters without matrices took each bone's rest world
    // anew.
    let mut f = Fbx::new(1, (2, 1), (0, 1), 100.0);
    let bone = f.model("bone", "LimbNode", 0, &[]);
    let m = f.model("mesh", "Mesh", 0, &[]);
    let cl = f.id();
    f.objects.push(n(
        "Deformer",
        vec![Prop::I64(cl), s("C\0\u{1}SubDeformer"), s("Cluster")],
        vec![],
    ));
    for k in 0..200_000 {
        f.connect(5_000_000 + k, cl, None);
    }
    f.connect(bone, cl, None);
    for _ in 0..2_000 {
        let g = f.id();
        f.objects.push(n(
            "Geometry",
            vec![Prop::I64(g), s("G\0\u{1}Geometry"), s("Mesh")],
            vec![
                n(
                    "Vertices",
                    vec![Prop::F64Array(vec![
                        0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0,
                    ])],
                    vec![],
                ),
                n(
                    "PolygonVertexIndex",
                    vec![Prop::I32Array(vec![0, 1, -3])],
                    vec![],
                ),
            ],
        ));
        f.connect(g, m, None);
        let sk = f.id();
        f.objects.push(n(
            "Deformer",
            vec![Prop::I64(sk), s("S\0\u{1}Deformer"), s("Skin")],
            vec![],
        ));
        f.connect(sk, g, None);
        f.connect(cl, sk, None);
    }
    let bytes = f.bytes();
    let t = std::time::Instant::now();
    let (j, _) = converted(&bytes);
    assert!(t.elapsed().as_secs() < 15, "{:?}", t.elapsed());
    assert_eq!(j["skins"].as_array().expect("skins").len(), 2_000);
}

#[test]
fn spikes_add_no_triangles_and_crossings_are_reported() {
    // Review: a spike (an edge walked out and back) or a run of repeated corners gave
    // extra, overlapping triangles. Areas now add up to the polygon's; a polygon that
    // cannot be cut so is fanned with a warning.
    let area = |pts: &[[f64; 2]]| -> (f64, Vec<String>) {
        let mut f = Fbx::new(1, (2, 1), (0, 1), 100.0);
        let m = f.model("P", "Mesh", 0, &[]);
        let g = f.id();
        let mut idx: Vec<i32> = (0..pts.len() as i32).collect();
        let l = idx.len() - 1;
        idx[l] = !idx[l];
        f.objects.push(n(
            "Geometry",
            vec![Prop::I64(g), s("G\0\u{1}Geometry"), s("Mesh")],
            vec![
                n(
                    "Vertices",
                    vec![Prop::F64Array(
                        pts.iter().flat_map(|p| [p[0], p[1], 0.0]).collect(),
                    )],
                    vec![],
                ),
                n("PolygonVertexIndex", vec![Prop::I32Array(idx)], vec![]),
            ],
        ));
        f.connect(g, m, None);
        let c = mm_gltf::fbx::convert(
            Named {
                name: "",
                data: &f.bytes(),
            },
            &[],
            None,
            &mm_gltf::fbx::ConvertOptions::default(),
        )
        .expect("converts");
        let len = u32::from_le_bytes(c.glb[12..16].try_into().expect("4")) as usize;
        let j: serde_json::Value = serde_json::from_slice(&c.glb[20..20 + len]).expect("json");
        let bin = &c.glb[20 + len + 8..];
        let p = &j["meshes"][0]["primitives"][0];
        let view = |a: &serde_json::Value| {
            let v = &j["bufferViews"][a["bufferView"].as_u64().expect("view") as usize];
            v["byteOffset"].as_u64().unwrap_or(0) as usize
        };
        let pa = &j["accessors"][p["attributes"]["POSITION"].as_u64().expect("p") as usize];
        let ia = &j["accessors"][p["indices"].as_u64().expect("i") as usize];
        let (po, io) = (view(pa), view(ia));
        let pos = |k: usize| -> [f64; 3] {
            std::array::from_fn(|c| {
                f64::from(f32::from_le_bytes(
                    bin[po + k * 12 + c * 4..][..4].try_into().expect("4"),
                ))
            })
        };
        let wide = ia["componentType"] == 5125;
        let index = |k: usize| -> usize {
            if wide {
                u32::from_le_bytes(bin[io + 4 * k..][..4].try_into().expect("4")) as usize
            } else {
                usize::from(u16::from_le_bytes(
                    bin[io + 2 * k..][..2].try_into().expect("2"),
                ))
            }
        };
        let mut total = 0.0;
        for t in 0..ia["count"].as_u64().expect("count") as usize / 3 {
            let (a, b, c) = (
                pos(index(3 * t)),
                pos(index(3 * t + 1)),
                pos(index(3 * t + 2)),
            );
            let u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
            let v = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
            let x = [
                u[1] * v[2] - u[2] * v[1],
                u[2] * v[0] - u[0] * v[2],
                u[0] * v[1] - u[1] * v[0],
            ];
            total += 0.5 * (x[0] * x[0] + x[1] * x[1] + x[2] * x[2]).sqrt();
        }
        (total, c.warnings)
    };
    for (pts, want) in [
        // An outward spike, an inward one, an antenna, a repeated run.
        (
            vec![
                [0., 0.],
                [4., 0.],
                [4., 2.],
                [6., 2.],
                [4., 2.],
                [4., 4.],
                [0., 4.],
            ],
            16.0,
        ),
        (
            vec![
                [0., 0.],
                [4., 0.],
                [4., 2.],
                [2., 2.],
                [4., 2.],
                [4., 4.],
                [0., 4.],
            ],
            16.0,
        ),
        (
            vec![
                [0., 0.],
                [4., 0.],
                [4., 4.],
                [0., 4.],
                [0., 2.],
                [2., 2.],
                [0., 2.],
            ],
            16.0,
        ),
        (
            vec![
                [0., 0.],
                [4., 0.],
                [4., 0.],
                [4., 4.],
                [0., 4.],
                [0., 4.],
                [0., 4.],
            ],
            16.0,
        ),
    ] {
        for p in [pts.clone(), pts.iter().rev().copied().collect()] {
            let (a, w) = area(&p);
            assert!((a - want).abs() < 1e-9, "{p:?}: area {a}, {w:?}");
            assert!(w.is_empty(), "{w:?}");
        }
    }
    // A bow tie crossing itself: fanned, and said so.
    let (_, w) = area(&[[0., 0.], [2., 2.], [3., 1.], [2., 0.], [0., 2.]]);
    assert!(w.iter().any(|w| w.contains("could not be cut")), "{w:?}");
}

// --- Hostile files ----------------------------------------------------------------------------

fn refused(bytes: &[u8]) -> String {
    match import(bytes, None, &ImportOptions::default()) {
        Ok(_) => panic!("accepted"),
        Err(e) => e.to_string(),
    }
}

#[test]
fn hostile_fbx_files_are_refused_cleanly() {
    // Polygon indices out of range.
    let mut f = Fbx::new(1, (2, 1), (0, 1), 100.0);
    let m = f.model("Box", "Mesh", 0, &[]);
    f.cube(m, [0.0; 3], 1.0, [1.0; 3]);
    let mut doc = f.doc();
    let geo = doc.roots[1]
        .children
        .iter_mut()
        .find(|o| o.name == "Geometry")
        .expect("geo");
    geo.children[1].props[0] = Prop::I32Array(vec![0, 1, 99, -1]);
    assert!(refused(&write_binary(&doc, 7400, None)).contains("out of range"));

    // NaN vertices.
    let mut doc = f.doc();
    let geo = doc.roots[1]
        .children
        .iter_mut()
        .find(|o| o.name == "Geometry")
        .expect("geo");
    geo.children[0].props[0] = Prop::F64Array(vec![f64::NAN; 24]);
    assert!(refused(&write_binary(&doc, 7400, None)).contains("not finite"));

    // A cycle of models (each the other's parent) imports nothing, without hanging.
    let mut f = Fbx::new(1, (2, 1), (0, 1), 100.0);
    let a = f.model("A", "Mesh", 0, &[]);
    let b = f.model("B", "Null", a, &[]);
    f.connect(a, b, None);
    f.conns.remove(0);
    let _ = refused(&f.bytes());

    // An animation of a billion seconds is cut to 3,600 cels.
    let mut f = Fbx::new(1, (2, 1), (0, 1), 100.0);
    let m = f.model("Box", "Mesh", 0, &[]);
    f.cube(m, [0.0; 3], 1.0, [1.0; 3]);
    f.anim(
        "Long",
        m,
        "Lcl Translation",
        "d|Y",
        &[(0.0, 0.0), (1.0e9, 1.0)],
        0x4,
        [0.0; 4],
    );
    let imp = import(&f.bytes(), None, &ImportOptions::default()).expect("cut");
    assert_eq!(imp.template.actions[0].cels.len(), 3_600);

    // Keys out of order.
    let mut f = Fbx::new(1, (2, 1), (0, 1), 100.0);
    let m = f.model("Box", "Mesh", 0, &[]);
    f.cube(m, [0.0; 3], 1.0, [1.0; 3]);
    f.anim(
        "Bad",
        m,
        "Lcl Translation",
        "d|Y",
        &[(1.0, 0.0), (0.0, 1.0)],
        0x4,
        [0.0; 4],
    );
    assert!(refused(&f.bytes()).contains("out of order"));

    // Many baked transforms: 600 animated models over 3,600 cels.
    let mut f = Fbx::new(1, (2, 1), (0, 1), 100.0);
    let root = f.model("Box", "Mesh", 0, &[]);
    f.cube(root, [0.0; 3], 1.0, [1.0; 3]);
    let mut ids = Vec::new();
    for i in 0..600 {
        ids.push(f.model(&format!("N{i}"), "Null", root, &[]));
    }
    let layer = f.stack("Long", 700.0);
    for &id in &ids {
        f.curve(
            layer,
            id,
            "Lcl Translation",
            "d|Y",
            &[(0.0, 0.0), (700.0, 1.0)],
            0x4,
            [0.0; 4],
        );
    }
    let e = refused(&f.bytes());
    assert!(
        e.contains("too many transforms") || e.contains("at most"),
        "{e}"
    );

    // A texture named by an absolute path or `..` is not read, even with a resolver.
    let mut f = Fbx::new(1, (2, 1), (0, 1), 100.0);
    let m = f.model("Box", "Mesh", 0, &[]);
    f.cube(m, [0.0; 3], 1.0, [1.0; 3]);
    let tex = f.id();
    f.objects.push(n(
        "Texture",
        vec![Prop::I64(tex), s("t\0\u{1}Texture"), s("")],
        vec![
            n("FileName", vec![s("/etc/passwd")], vec![]),
            n("RelativeFilename", vec![s("../../secret.png")], vec![]),
        ],
    ));
    let mat = f
        .objects
        .iter()
        .find(|o| o.name == "Material")
        .and_then(|o| o.props[0].as_i64())
        .expect("material");
    f.connect(tex, mat, Some("DiffuseColor"));
    let asked = std::cell::RefCell::new(Vec::new());
    // Not temp_dir(): it panics on WASI.
    let base = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    let resolve = |uri: &str| {
        asked.borrow_mut().push(uri.to_string());
        mm_gltf::import::read_relative(&base, uri)
    };
    let imp =
        import(&f.bytes(), Some(&resolve), &ImportOptions::default()).expect("imports without it");
    assert!(
        imp.warnings
            .iter()
            .any(|w| w.contains("not embedded and not found"))
    );
    assert!(imp.template.textures.is_empty());
    // It only asked for names inside the folder: the base names ("passwd",
    // "secret.png") and the refused paths, which read_relative turns down.
    for a in asked.borrow().iter() {
        if a.starts_with('/') || a.contains("..") {
            assert!(mm_gltf::import::read_relative(&base, a).is_err(), "{a}");
        }
    }
}

// --- Fuzz seeds ---------------------------------------------------------------------------

/// A small file with a bit of everything the reader handles: a LOD group, pivots and a
/// pre-rotation, a cubic curve, a camera and a spot light.
fn seed_doc() -> Document {
    let mut f = Fbx::new(2, (1, -1), (0, 1), 1.0);
    let g = f.model("Chair", "LodGroup", 0, &[]);
    let l0 = f.model(
        "Chair_LOD0",
        "Mesh",
        g,
        &[
            ("PreRotation", "Vector3D", d3([0.0, 0.0, 30.0])),
            ("RotationPivot", "Vector3D", d3([10.0, 0.0, 0.0])),
            ("RotationOrder", "enum", vec![Prop::I32(4)]),
            // Without it, the SDK ignores the order and the pre-rotation.
            ("RotationActive", "bool", vec![Prop::I32(1)]),
        ],
    );
    f.cube(l0, [0.0, 0.0, 50.0], 100.0, [0.2, 0.2, 0.8]);
    let l1 = f.model("Chair_LOD1", "Mesh", g, &[]);
    f.cube(l1, [0.0, 0.0, 50.0], 80.0, [0.2, 0.8, 0.2]);
    f.anim(
        "Spin",
        l0,
        "Lcl Rotation",
        "d|Z",
        &[(0.0, 0.0), (0.5, 90.0), (1.0, 180.0)],
        0x8 | 0x0100_0000,
        [180.0, 180.0, f32::from_bits(0x0d05_1388), 0.0],
    );
    let cam = f.model(
        "Shot",
        "Camera",
        0,
        &[
            (
                "Lcl Translation",
                "Lcl Translation",
                d3([0.0, -500.0, 150.0]),
            ),
            ("Lcl Rotation", "Lcl Rotation", d3([0.0, 0.0, 90.0])),
        ],
    );
    let ca = f.id();
    f.objects.push(n(
        "NodeAttribute",
        vec![Prop::I64(ca), s("Shot\0\u{1}NodeAttribute"), s("Camera")],
        vec![p70(&[
            ("FocalLength", "double", vec![Prop::F64(35.0)]),
            ("ApertureMode", "enum", vec![Prop::I32(3)]),
            ("GateFit", "enum", vec![Prop::I32(2)]),
            ("AspectWidth", "double", vec![Prop::F64(1920.0)]),
            ("AspectHeight", "double", vec![Prop::F64(1080.0)]),
        ])],
    ));
    f.connect(ca, cam, None);
    let light = f.model(
        "Spot",
        "Light",
        0,
        &[(
            "Lcl Translation",
            "Lcl Translation",
            d3([100.0, -100.0, 300.0]),
        )],
    );
    let la = f.id();
    f.objects.push(n(
        "NodeAttribute",
        vec![Prop::I64(la), s("Spot\0\u{1}NodeAttribute"), s("Light")],
        vec![p70(&[
            ("LightType", "enum", vec![Prop::I32(2)]),
            ("OuterAngle", "Number", vec![Prop::F64(60.0)]),
        ])],
    ));
    f.connect(la, light, None);
    f.doc()
}

#[test]
fn fuzz_seeds() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("fuzz/seeds/fbx_import");
    let doc = seed_doc();
    let seeds: Vec<(&str, Vec<u8>)> = vec![
        ("scene-7400.fbx", write_binary(&doc, 7400, None)),
        ("scene-7500z.fbx", write_binary(&doc, 7500, Some(4))),
        ("scene-ascii.fbx", write_ascii(&doc).into_bytes()),
        ("ue_robot.fbx", fixture("ue_robot.fbx")),
        ("ue_room.fbx", fixture("ue_room.fbx")),
        ("skin.fbx", write_binary(&skinned_doc(), 7400, None)),
        (
            "skin-links.fbx",
            write_binary(&skin_links_doc(), 7400, Some(32)),
        ),
    ];
    let regen = std::env::var_os("MM_REGEN_FIXTURES").is_some();
    if regen {
        std::fs::create_dir_all(&dir).unwrap();
    }
    for (name, bytes) in seeds {
        // Each imports as an actor and the built one as a room too.
        let imp = import(&bytes, None, &ImportOptions::default())
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        assert!(!imp.template.parents.is_empty());
        if name.starts_with("scene") {
            assert!(
                imp.warnings.iter().any(|w| w.contains("LOD0 kept")),
                "{name}"
            );
            let room = import_room(
                &bytes,
                None,
                &RoomOptions {
                    ss: 1,
                    ..RoomOptions::default()
                },
            )
            .unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!(room.view_names, ["Shot"]);
            assert_eq!(room.background.lights.len(), 1);
        }
        let path = dir.join(name);
        if regen {
            std::fs::write(&path, &bytes).unwrap();
        } else {
            assert_eq!(
                std::fs::read(&path).ok().as_deref(),
                Some(bytes.as_slice()),
                "{name} is out of date: MM_REGEN_FIXTURES=1 rewrites it"
            );
        }
    }
}
