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
