//! Importer regressions from the phase 4a reviews: small hand-written glTF files, each
//! for one finding.

use mm_gltf::{ImportOptions, import};
use serde_json::{Value, json};

/// Little-endian bytes of `f32`s.
fn f32s(v: &[f32]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_le_bytes()).collect()
}

fn base64(b: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::new();
    for c in b.chunks(3) {
        let n = (u32::from(c[0]) << 16)
            | (u32::from(*c.get(1).unwrap_or(&0)) << 8)
            | u32::from(*c.get(2).unwrap_or(&0));
        for k in 0..4 {
            if k <= c.len() {
                s.push(A[(n >> (18 - 6 * k) & 63) as usize] as char);
            } else {
                s.push('=');
            }
        }
    }
    s
}

/// A glTF document: `doc` plus one buffer holding `bin`, with `views` as
/// `(offset, length)` and `accessors` given in full (their `bufferView` set).
fn gltf(mut doc: Value, bin: &[u8], views: &[(usize, usize)]) -> Vec<u8> {
    doc["asset"] = json!({"version": "2.0"});
    doc["buffers"] = json!([{"byteLength": bin.len(), "uri": format!("data:application/octet-stream;base64,{}", base64(bin))}]);
    doc["bufferViews"] = Value::Array(
        views
            .iter()
            .map(|&(o, l)| json!({"buffer": 0, "byteOffset": o, "byteLength": l}))
            .collect(),
    );
    serde_json::to_vec(&doc).unwrap()
}

/// One triangle: positions at view 0 (36 bytes).
fn triangle() -> Vec<u8> {
    f32s(&[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0])
}

fn tri_accessor() -> Value {
    json!({"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3", "min": [0, 0, 0], "max": [1, 1, 0]})
}

fn opts() -> ImportOptions {
    ImportOptions::default()
}

/// Finding 1: every CMTL slot gets an MTRL, also for parts without a mesh and for
/// costume choices that give a part nothing.
#[test]
fn every_costume_slot_has_a_material() {
    let doc = json!({
        "scene": 0, "scenes": [{"nodes": [0]}],
        "nodes": [
            {"name": "Body", "mesh": 0, "children": [1]},
            // A part without geometry (a `3dmm_part` marker).
            {"name": "Socket", "extras": {"3dmm_part": 1}},
        ],
        "meshes": [{"primitives": [{"attributes": {"POSITION": 0}, "material": 0,
            "extensions": {"KHR_materials_variants": {"mappings": [{"material": 1, "variants": [0]}]}}}]}],
        "materials": [{"name": "red", "pbrMetallicRoughness": {"baseColorFactor": [1, 0, 0, 1]}},
                      {"name": "blue", "pbrMetallicRoughness": {"baseColorFactor": [0, 0, 1, 1]}}],
        "accessors": [tri_accessor()],
        "extensionsUsed": ["KHR_materials_variants"],
        "extensions": {"KHR_materials_variants": {"variants": [{"name": "Blue"}]}},
    });
    let t = import(&gltf(doc, &triangle(), &[(0, 36)]), None, &opts())
        .unwrap()
        .template;
    assert_eq!(t.parents.len(), 2);
    assert_eq!(t.costumes.len(), 2);
    for c in &t.costumes {
        assert_eq!(c.parts.len(), 2);
        assert!(c.parts.iter().all(|p| p.material.is_some()), "{c:?}");
    }
    t.validate().unwrap();
}

/// `n` nodes with the triangle mesh, and one animation of `cels` cels (by `3dmm_cels`).
fn many_parts(n: usize, cels: usize) -> Vec<u8> {
    let nodes: Vec<Value> = (0..n)
        .map(|i| json!({"name": format!("P{i}"), "mesh": 0}))
        .collect();
    let doc = json!({
        "scene": 0, "scenes": [{"nodes": (0..n).collect::<Vec<_>>()}],
        "nodes": nodes,
        "meshes": [{"primitives": [{"attributes": {"POSITION": 0}}]}],
        "accessors": [tri_accessor()],
        "animations": [{"channels": [], "samplers": [], "extras": {"3dmm_cels": cels}}],
    });
    gltf(doc, &triangle(), &[(0, 36)])
}

/// Like Astra's `sample.gltf`: one part among thousands of empty nodes, 3600 cels.
fn many_nodes() -> Vec<u8> {
    let mut nodes = vec![json!({"name": "Tri", "mesh": 0})];
    nodes.extend((0..20_000).map(|_| json!({})));
    let doc = json!({
        "scene": 0, "scenes": [{"nodes": (0..nodes.len()).collect::<Vec<_>>()}],
        "nodes": nodes,
        "meshes": [{"primitives": [{"attributes": {"POSITION": 0}}]}],
        "accessors": [tri_accessor()],
        "animations": [{"channels": [], "samplers": [], "extras": {"3dmm_cels": 3600}}],
    });
    gltf(doc, &triangle(), &[(0, 36)])
}

/// `channels` channels on as many nodes, each with its own sampler; the samplers share
/// `outputs` output accessors of 4 Mi scalars and one input (sparse: zeros but one
/// element, so the file stays small).
fn huge_samplers(channels: usize, outputs: usize) -> Vec<u8> {
    let keys = (4 << 20) / 3;
    let sparse = json!({"count": 1, "indices": {"bufferView": 1, "componentType": 5125}, "values": {"bufferView": 2}});
    let mut accessors = vec![
        tri_accessor(),
        json!({"componentType": 5126, "count": keys, "type": "SCALAR", "sparse": sparse}),
    ];
    for _ in 0..outputs {
        accessors
            .push(json!({"componentType": 5126, "count": keys, "type": "VEC3", "sparse": sparse}));
    }
    let nodes: Vec<Value> = (0..channels)
        .map(|i| json!({"name": format!("P{i}"), "mesh": 0}))
        .collect();
    let doc = json!({
        "scene": 0, "scenes": [{"nodes": (0..channels).collect::<Vec<_>>()}],
        "nodes": nodes,
        "meshes": [{"primitives": [{"attributes": {"POSITION": 0}}]}],
        "accessors": accessors,
        "animations": [{
            "samplers": (0..channels).map(|i| json!({"input": 1, "output": 2 + i % outputs})).collect::<Vec<_>>(),
            "channels": (0..channels).map(|i| json!({"sampler": i, "target": {"node": i, "path": "translation"}})).collect::<Vec<_>>(),
        }],
    });
    let mut bin = triangle();
    bin.extend_from_slice(&[0; 16]);
    gltf(doc, &bin, &[(0, 36), (36, 4), (40, 12)])
}

/// Astra's `variant.gltf`: a variant naming costume choice 10⁹.
fn huge_variant() -> Vec<u8> {
    let doc = json!({
        "scene": 0, "scenes": [{"nodes": [0]}],
        "nodes": [{"name": "Tri", "mesh": 0, "children": [1]}, {"name": "Hat", "mesh": 0, "extras": {"3dmm_costume": 2_000_000_000u32}}],
        "meshes": [{"primitives": [{"attributes": {"POSITION": 0}}]}],
        "accessors": [tri_accessor()],
        "extensionsUsed": ["KHR_materials_variants"],
        "extensions": {"KHR_materials_variants": {"variants": [{"name": "set 0 costume 1000000000"}]}},
    });
    gltf(doc, &triangle(), &[(0, 36)])
}

fn too_large(data: &[u8]) -> String {
    match import(data, None, &opts()) {
        Ok(_) => panic!("imported"),
        Err(e) => e.to_string(),
    }
}

/// Finding 3: sampling keeps only body parts (and their ancestors), within a budget.
#[test]
fn sampling_is_bounded() {
    // Thousands of empty nodes: only the part is sampled, every cel kept.
    let t = import(&many_nodes(), None, &opts()).unwrap().template;
    assert_eq!(t.parents.len(), 1);
    assert_eq!(t.actions[0].cels.len(), 3600);
    // A thousand parts over 3600 cels: refused before sampling.
    let e = too_large(&many_parts(1000, 3600));
    assert!(e.contains("too many transforms"), "{e}");
    // Fewer cels are fine.
    assert_eq!(
        import(&many_parts(1000, 2), None, &opts())
            .unwrap()
            .template
            .parents
            .len(),
        1000
    );
}

/// Finding 3: an accessor is decoded once however many channels read it, and all of
/// them together within a budget.
#[test]
fn accessors_are_cached_and_bounded() {
    // 300 channels on one 4 Mi-scalar output: decoded once.
    import(&huge_samplers(300, 1), None, &opts()).unwrap();
    // Eight different ones: 32 Mi scalars in all, refused.
    let e = too_large(&huge_samplers(8, 8));
    assert!(e.contains("too large in all"), "{e}");
}

/// Finding 3: costume choice numbers are capped (the cmids must fit GGCM anyway).
#[test]
fn costume_choices_are_capped() {
    let e = too_large(&huge_variant());
    assert!(e.contains("at most 256 choices"), "{e}");
}

/// The hostile files are fuzz seeds too (`MM_REGEN_FIXTURES=1` rewrites them).
/// Finding 4: two triangles at the same positions, each bound to its own joint. Weights
/// are looked up by vertex index, not by position, so each joint gets its triangle (with
/// and without normals: flat shading unwelds the vertices).
#[test]
fn coincident_vertices_keep_their_weights() {
    for normals in [true, false] {
        let tri = [0.0f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
        let mut bin = f32s(&[tri, tri].concat());
        bin.extend(f32s(&[[0.0f32, 0.0, 1.0]; 6].concat()));
        let joints: Vec<u16> = [[0u16, 0, 0, 0]; 3]
            .into_iter()
            .chain([[1u16, 0, 0, 0]; 3])
            .flatten()
            .collect();
        bin.extend(joints.iter().flat_map(|j| j.to_le_bytes()));
        bin.extend(f32s(&[[1.0f32, 0.0, 0.0, 0.0]; 6].concat()));
        let mut attributes = json!({"POSITION": 0, "JOINTS_0": 2, "WEIGHTS_0": 3});
        if normals {
            attributes["NORMAL"] = json!(1);
        }
        let doc = json!({
            "scene": 0, "scenes": [{"nodes": [0, 1, 2]}],
            "nodes": [{"mesh": 0, "skin": 0}, {"name": "joint0"},
                      {"name": "joint1", "translation": [2, 0, 0]}],
            "meshes": [{"primitives": [{"attributes": attributes}]}],
            "accessors": [
                {"bufferView": 0, "componentType": 5126, "count": 6, "type": "VEC3", "min": [0, 0, 0], "max": [1, 1, 0]},
                {"bufferView": 1, "componentType": 5126, "count": 6, "type": "VEC3"},
                {"bufferView": 2, "componentType": 5123, "count": 6, "type": "VEC4"},
                {"bufferView": 3, "componentType": 5126, "count": 6, "type": "VEC4"},
            ],
            "skins": [{"joints": [1, 2]}],
        });
        let t = import(
            &gltf(doc, &bin, &[(0, 72), (72, 72), (144, 48), (192, 96)]),
            None,
            &opts(),
        )
        .unwrap()
        .template;
        assert_eq!(t.parents.len(), 2, "normals: {normals}");
    }
}

/// A triangle whose node is translated by `path` (x, z per key, at 0, 0.25 .. 1 s).
fn moving(path: &[[f32; 2]; 5]) -> mm_model::NewAction {
    let mut bin = triangle();
    bin.extend(f32s(&[0.0, 0.25, 0.5, 0.75, 1.0]));
    bin.extend(f32s(
        &path
            .iter()
            .flat_map(|&[x, z]| [x, 0.0, z])
            .collect::<Vec<_>>(),
    ));
    let doc = json!({
        "scene": 0, "scenes": [{"nodes": [0]}],
        "nodes": [{"name": "Body", "mesh": 0}],
        "meshes": [{"primitives": [{"attributes": {"POSITION": 0}}]}],
        "accessors": [tri_accessor(),
            {"bufferView": 1, "componentType": 5126, "count": 5, "type": "SCALAR", "min": [0], "max": [1]},
            {"bufferView": 2, "componentType": 5126, "count": 5, "type": "VEC3"}],
        "animations": [{"name": "Move", "channels": [{"sampler": 0, "target": {"node": 0, "path": "translation"}}],
            "samplers": [{"input": 1, "output": 2}]}],
    });
    import(
        &gltf(doc, &bin, &[(0, 36), (36, 20), (56, 60)]),
        None,
        &opts(),
    )
    .unwrap()
    .template
    .actions
    .remove(0)
}

/// The root part's horizontal position (x, z) at every cel.
fn root_path(a: &mm_model::NewAction) -> Vec<[f32; 2]> {
    a.cels
        .iter()
        .map(|c| {
            let m = a.matrices[c.parts[0].matrix as usize].to_f32().m;
            [m[3][0], m[3][2]]
        })
        .collect()
}

/// Finding 6: a sway in place (±0.1 m, 1 unit at the default scale) is not root motion;
/// steady progress is, and only its linear part is taken out.
#[test]
fn root_motion_needs_net_progress() {
    use mm_model::tmpl::{FACTN_ROTATE_Y, FACTN_STATIC};
    let sway = moving(&[[0.0, 0.0], [0.1, 0.0], [0.0, 0.0], [-0.1, 0.0], [0.0, 0.0]]);
    assert_eq!(sway.flags, FACTN_STATIC | FACTN_ROTATE_Y);
    // The sway stays in the animation.
    let p = root_path(&sway);
    assert!(p.iter().any(|v| v[0].abs().max(v[1].abs()) > 0.5), "{p:?}");

    // A walk forward (1 m) swaying sideways: moves 10 units, the sway is kept.
    let walk = moving(&[
        [0.0, 0.0],
        [0.25, 0.1],
        [0.5, 0.0],
        [0.75, -0.1],
        [1.0, 0.0],
    ]);
    assert_eq!(walk.flags, FACTN_ROTATE_Y);
    let total: f64 = walk
        .cels
        .iter()
        .map(|c| f64::from(c.distance) / 65536.0)
        .sum();
    assert!((total - 10.0).abs() < 0.01, "{total}");
    // Forward progress is gone; the sideways sway is not.
    let p = root_path(&walk);
    let spread = |k: usize| {
        let (lo, hi) = p
            .iter()
            .fold((f32::MAX, f32::MIN), |(l, h), v| (l.min(v[k]), h.max(v[k])));
        hi - lo
    };
    let (a, b) = (spread(0), spread(1));
    assert!(a.min(b) < 0.01, "progress left: {p:?}");
    assert!(a.max(b) > 1.0, "sway lost: {p:?}");
}

/// A body part (a triangle `size` m wide) `offset` m from the root part.
fn far_part(size: f32, offset: f32) -> mm_gltf::Imported {
    let bin = f32s(&[0.0, 0.0, 0.0, size, 0.0, 0.0, 0.0, size, 0.0]);
    let doc = json!({
        "scene": 0, "scenes": [{"nodes": [0]}],
        "nodes": [{"name": "Root", "mesh": 0, "children": [1]},
                  {"name": "Far", "mesh": 0, "translation": [0, offset, 0]}],
        "meshes": [{"primitives": [{"attributes": {"POSITION": 0}}]}],
        "accessors": [{"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3",
            "min": [0, 0, 0], "max": [size, size, 0]}],
    });
    import(&gltf(doc, &bin, &[(0, 36)]), None, &opts()).unwrap()
}

/// Finding 7: model coordinates beyond 16.16 are refused instead of saturating, and
/// posed parts that reach beyond it are warned about.
#[test]
fn out_of_range_geometry_is_reported() {
    // 4,000 m is 40,000 units at the default scale.
    let bin = f32s(&[0.0, 0.0, 0.0, 4000.0, 0.0, 0.0, 0.0, 4000.0, 0.0]);
    let doc = json!({
        "scene": 0, "scenes": [{"nodes": [0]}],
        "nodes": [{"name": "Huge", "mesh": 0}],
        "meshes": [{"primitives": [{"attributes": {"POSITION": 0}}]}],
        "accessors": [{"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3",
            "min": [0, 0, 0], "max": [4000, 4000, 0]}],
    });
    let e = import(&gltf(doc, &bin, &[(0, 36)]), None, &opts())
        .unwrap_err()
        .to_string();
    assert!(e.contains("16.16") && e.contains("--scale"), "{e}");

    // Each model fits, but posed 30,000 units up a 3,000-unit one reaches 33,000.
    let near = far_part(1.0, 3000.0);
    assert!(
        near.warnings.iter().all(|w| !w.contains("16.16")),
        "{:?}",
        near.warnings
    );
    let far = far_part(300.0, 3000.0);
    assert!(
        far.warnings.iter().any(|w| w.contains("16.16")),
        "{:?}",
        far.warnings
    );
}

/// Finding 8: a `.gltf`'s URIs only reach files in its own directory.
#[test]
fn uris_stay_in_their_directory() {
    use mm_gltf::import::read_relative;
    let root = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("hostile-uri");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("model/sub")).unwrap();
    std::fs::write(root.join("secret.bin"), b"secret").unwrap();
    std::fs::write(root.join("model/sub/ok.bin"), b"ok").unwrap();
    let base = root.join("model");
    assert_eq!(read_relative(&base, "sub/ok.bin").unwrap(), b"ok");
    assert_eq!(read_relative(&base, "./sub/ok.bin").unwrap(), b"ok");
    let secret = root.join("secret.bin");
    for uri in [
        "../secret.bin",
        "sub/../../secret.bin",
        secret.to_str().unwrap(),
        "/etc/passwd",
        "..\\secret.bin",
        "C:/Windows/win.ini",
        "",
    ] {
        let e = read_relative(&base, uri).unwrap_err().to_string();
        assert!(e.contains("its own directory"), "{uri}: {e}");
    }
    // Through the importer: a buffer naming a file outside.
    let doc = json!({"asset": {"version": "2.0"},
        "buffers": [{"byteLength": 6, "uri": "..%2Fsecret.bin"}]});
    let resolve = |uri: &str| read_relative(&base, uri);
    let e = import(&serde_json::to_vec(&doc).unwrap(), Some(&resolve), &opts())
        .unwrap_err()
        .to_string();
    assert!(e.contains("its own directory"), "{e}");
}

#[test]
fn fuzz_seeds_are_current() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("fuzz/seeds/gltf_import");
    let seeds: [(&str, Vec<u8>); 4] = [
        ("many-nodes.gltf", many_nodes()),
        ("many-parts.gltf", many_parts(1000, 3600)),
        ("shared-samplers.gltf", huge_samplers(300, 1)),
        ("huge-variant.gltf", huge_variant()),
    ];
    for (name, data) in seeds {
        assert!(data.len() < 1 << 20, "{name}: within the fuzz max_len");
        let path = dir.join(name);
        if std::env::var_os("MM_REGEN_FIXTURES").is_some() {
            std::fs::write(&path, &data).unwrap();
        }
        assert!(
            std::fs::read(&path).is_ok_and(|d| d == data),
            "{name} is stale: run with MM_REGEN_FIXTURES=1"
        );
    }
}
