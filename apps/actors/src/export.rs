//! OBJ (+ MTL + PNG textures) and binary glTF 2.0 (`.glb`) writers: indexed vertices
//! with smooth (prepared) vertex normals.

use std::fmt::Write as _;
use std::path::Path;

use serde_json::{Value, json};

use crate::scene::Scene;

type Res<T> = Result<T, String>;

fn png_bytes(img: &mm_image::RgbaImage) -> Res<Vec<u8>> {
    mm_image::png::rgba_to_vec(img).map_err(|e| e.to_string())
}

/// Write `<stem>.obj`, `<stem>.mtl` and `<stem>_<material>.png` textures.
pub fn write_obj(scene: &Scene, path: &Path, title: &str) -> Res<Vec<std::path::PathBuf>> {
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .ok_or("bad output name")?
        .to_string();
    let dir = path.parent().unwrap_or(Path::new("."));
    let mtl_name = format!("{stem}.mtl");
    let mut written = vec![path.to_path_buf(), dir.join(&mtl_name)];

    let mut mtl = String::new();
    let mut done = std::collections::HashMap::new();
    for m in &scene.materials {
        let [r, g, b] = m.color.map(|c| c as f32 / 255.0);
        let _ = writeln!(mtl, "newmtl {}", m.name);
        let _ = writeln!(
            mtl,
            "Ka 0 0 0\nKd {r:.4} {g:.4} {b:.4}\nKs 0 0 0\nd 1\nillum 1"
        );
        if let (Some(t), Some(id)) = (&m.texture, m.texture_id) {
            let tex = format!("{stem}_tmap_{:x}.png", id.number.0);
            if done.insert(id, ()).is_none() {
                std::fs::write(dir.join(&tex), png_bytes(t)?).map_err(|e| format!("{tex}: {e}"))?;
                written.push(dir.join(&tex));
            }
            let _ = writeln!(mtl, "map_Kd {tex}");
        }
        mtl.push('\n');
    }
    std::fs::write(dir.join(&mtl_name), mtl).map_err(|e| e.to_string())?;

    let mut obj = String::new();
    let _ = writeln!(obj, "# {title}\n# exported by mmactor\nmtllib {mtl_name}");
    let mut base = 1usize;
    for m in &scene.meshes {
        let _ = writeln!(
            obj,
            "o {}\nusemtl {}",
            m.name, scene.materials[m.material].name
        );
        for p in &m.positions {
            let _ = writeln!(obj, "v {:.6} {:.6} {:.6}", p[0], p[1], p[2]);
        }
        for uv in &m.uvs {
            // OBJ's v axis points up the image.
            let _ = writeln!(obj, "vt {:.6} {:.6}", uv[0], 1.0 - uv[1]);
        }
        for n in &m.normals {
            let _ = writeln!(obj, "vn {:.5} {:.5} {:.5}", n[0], n[1], n[2]);
        }
        for t in &m.triangles {
            let [a, b, c] = t.map(|i| base + i as usize);
            let _ = writeln!(obj, "f {a}/{a}/{a} {b}/{b}/{b} {c}/{c}/{c}");
        }
        base += m.positions.len();
    }
    std::fs::write(path, obj).map_err(|e| e.to_string())?;
    Ok(written)
}

fn pad4(v: &mut Vec<u8>, byte: u8) {
    while !v.len().is_multiple_of(4) {
        v.push(byte);
    }
}

/// Write a self-contained binary glTF 2.0 file (textures embedded as PNG).
pub fn write_glb(scene: &Scene, path: &Path, title: &str) -> Res<()> {
    if scene.meshes.is_empty() {
        // glTF forbids empty meshes/accessors/bufferViews arrays and empty buffers.
        return Err("nothing visible to export in this pose".into());
    }
    let mut bin: Vec<u8> = Vec::new();
    let mut views: Vec<Value> = Vec::new();
    let mut accessors: Vec<Value> = Vec::new();
    let mut push_view = |bin: &mut Vec<u8>, data: &[u8], target: Option<u32>| -> usize {
        pad4(bin, 0);
        let off = bin.len();
        bin.extend_from_slice(data);
        let mut v = json!({"buffer": 0, "byteOffset": off, "byteLength": data.len()});
        if let Some(t) = target {
            v["target"] = json!(t);
        }
        views.push(v);
        views.len() - 1
    };

    let mut images = Vec::new();
    let mut textures = Vec::new();
    let mut materials = Vec::new();
    let mut tex_index = std::collections::HashMap::new();
    for m in &scene.materials {
        let [r, g, b] = m.color.map(|c| c as f32 / 255.0);
        let mut pbr = json!({"metallicFactor": 0.0, "roughnessFactor": 1.0});
        if let Some(t) = &m.texture {
            let ti = match m.texture_id.and_then(|id| tex_index.get(&id).copied()) {
                Some(i) => i,
                None => {
                    let png = png_bytes(t)?;
                    let v = push_view(&mut bin, &png, None);
                    images.push(json!({"bufferView": v, "mimeType": "image/png", "name": m.name}));
                    textures.push(json!({"source": images.len() - 1, "sampler": 0}));
                    if let Some(id) = m.texture_id {
                        tex_index.insert(id, textures.len() - 1);
                    }
                    textures.len() - 1
                }
            };
            pbr["baseColorTexture"] = json!({"index": ti});
        } else {
            pbr["baseColorFactor"] = json!([r, g, b, 1.0]);
        }
        materials.push(json!({"name": m.name, "pbrMetallicRoughness": pbr, "doubleSided": true}));
    }

    let mut meshes = Vec::new();
    let mut nodes = Vec::new();
    for m in &scene.meshes {
        let f32s = |v: &[[f32; 3]]| -> Vec<u8> {
            v.iter().flatten().flat_map(|x| x.to_le_bytes()).collect()
        };
        let pos = f32s(&m.positions);
        let nrm = f32s(&m.normals);
        let uv: Vec<u8> = m
            .uvs
            .iter()
            .flatten()
            .flat_map(|x| x.to_le_bytes())
            .collect();
        let (mut lo, mut hi) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
        for p in &m.positions {
            for k in 0..3 {
                lo[k] = lo[k].min(p[k]);
                hi[k] = hi[k].max(p[k]);
            }
        }
        let count = m.positions.len();
        let pv = push_view(&mut bin, &pos, Some(34962));
        accessors.push(json!({"bufferView": pv, "componentType": 5126, "count": count, "type": "VEC3", "min": lo, "max": hi}));
        let pa = accessors.len() - 1;
        let nv = push_view(&mut bin, &nrm, Some(34962));
        accessors
            .push(json!({"bufferView": nv, "componentType": 5126, "count": count, "type": "VEC3"}));
        let na = accessors.len() - 1;
        let uvv = push_view(&mut bin, &uv, Some(34962));
        accessors.push(
            json!({"bufferView": uvv, "componentType": 5126, "count": count, "type": "VEC2"}),
        );
        let ua = accessors.len() - 1;
        let idx: Vec<u8> = m
            .triangles
            .iter()
            .flatten()
            .flat_map(|i| i.to_le_bytes())
            .collect();
        let iv = push_view(&mut bin, &idx, Some(34963));
        accessors.push(json!({"bufferView": iv, "componentType": 5125, "count": m.triangles.len() * 3, "type": "SCALAR"}));
        let ia = accessors.len() - 1;
        meshes.push(json!({
            "name": m.name,
            "primitives": [{
                "attributes": {"POSITION": pa, "NORMAL": na, "TEXCOORD_0": ua},
                "indices": ia,
                "material": m.material,
                "mode": 4
            }]
        }));
        nodes.push(json!({"name": m.name, "mesh": meshes.len() - 1}));
    }
    let root_children: Vec<usize> = (0..nodes.len()).collect();
    nodes.push(json!({"name": title, "children": root_children}));
    let root = nodes.len() - 1;
    pad4(&mut bin, 0);

    let mut doc = json!({
        "asset": {"version": "2.0", "generator": "mmactor (3dmm-rs)"},
        "scene": 0,
        "scenes": [{"name": title, "nodes": [root]}],
        "nodes": nodes,
        "meshes": meshes,
        "materials": materials,
        "accessors": accessors,
        "bufferViews": views,
        "buffers": [{"byteLength": bin.len()}],
    });
    if !images.is_empty() {
        doc["images"] = json!(images);
        doc["textures"] = json!(textures);
        // REPEAT wrapping: BRender tiles textures; NEAREST like the original.
        doc["samplers"] =
            json!([{"magFilter": 9728, "minFilter": 9728, "wrapS": 10497, "wrapT": 10497}]);
    }
    let mut js = serde_json::to_vec(&doc).map_err(|e| e.to_string())?;
    pad4(&mut js, b' ');

    let total = 12 + 8 + js.len() + 8 + bin.len();
    let total32 = u32::try_from(total).map_err(|_| "glb too large")?;
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(b"glTF");
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&total32.to_le_bytes());
    out.extend_from_slice(&(js.len() as u32).to_le_bytes());
    out.extend_from_slice(b"JSON");
    out.extend_from_slice(&js);
    out.extend_from_slice(&(bin.len() as u32).to_le_bytes());
    out.extend_from_slice(b"BIN\0");
    out.extend_from_slice(&bin);
    std::fs::write(path, out).map_err(|e| format!("{}: {e}", path.display()))
}
