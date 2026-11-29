//! Flatten a posed template into triangle meshes with materials.

use std::collections::HashMap;

use mm_chunky::{ChunkId, ChunkyFile};
use mm_image::{Palette, RgbaImage};
use mm_math::Vec3;
use mm_model::{Material, PosedPart};

/// A material for export.
#[derive(Debug, Clone)]
pub struct SceneMaterial {
    pub name: String,
    /// Flat colour (for solid materials: the middle-to-bright entry of the
    /// palette ramp; for textured ones: the texture's average).
    pub color: [u8; 3],
    pub texture: Option<RgbaImage>,
    /// The `TMAP` the texture came from (materials sharing one share it).
    pub texture_id: Option<ChunkId>,
}

/// One body part as a triangle list (vertices duplicated per face).
#[derive(Debug, Clone)]
pub struct Mesh {
    pub name: String,
    pub material: usize,
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    /// glTF convention: (0, 0) is the top-left of the texture, as in BRender.
    pub uvs: Vec<[f32; 2]>,
}

#[derive(Debug, Clone, Default)]
pub struct Scene {
    pub materials: Vec<SceneMaterial>,
    pub meshes: Vec<Mesh>,
}

impl Scene {
    /// Axis-aligned bounds of all vertices.
    pub fn bounds(&self) -> Option<([f32; 3], [f32; 3])> {
        let mut it = self.meshes.iter().flat_map(|m| m.positions.iter());
        let first = *it.next()?;
        let (mut lo, mut hi) = (first, first);
        for p in it {
            for k in 0..3 {
                lo[k] = lo[k].min(p[k]);
                hi[k] = hi[k].max(p[k]);
            }
        }
        Some((lo, hi))
    }

    pub fn triangle_count(&self) -> usize {
        self.meshes.iter().map(|m| m.positions.len() / 3).sum()
    }
}

fn solid_color(m: Option<&Material>, palette: &Palette) -> [u8; 3] {
    match m {
        Some(m) => {
            let r = &m.record;
            let off = (u16::from(r.index_range) * 2 / 3).min(255) as u8;
            palette.get(r.index_base.saturating_add(off))
        }
        None => [200, 200, 200],
    }
}

/// Build export meshes. `file` is the file the template was loaded from
/// (textures are looked up there).
pub fn build(parts: &[PosedPart<'_>], file: &ChunkyFile, palette: &Palette) -> Scene {
    let mut scene = Scene::default();
    // Materials are keyed by MTRL cno; parts without a material share one.
    let mut by_mtrl: HashMap<Option<u32>, usize> = HashMap::new();
    let mut textures: HashMap<ChunkId, Option<RgbaImage>> = HashMap::new();
    for p in parts {
        let key = p.material.map(|m| m.cno.0);
        let mi = *by_mtrl.entry(key).or_insert_with(|| {
            let texture = p.material.and_then(|m| {
                let id = m.texture?;
                textures
                    .entry(id)
                    .or_insert_with(|| {
                        let t = m.load_texture(file).ok()??;
                        let img = t.to_image().ok()?;
                        Some(img.to_rgba_image(palette))
                    })
                    .clone()
            });
            let color = match &texture {
                Some(t) => average(t),
                None => solid_color(p.material, palette),
            };
            let name = match p.material {
                Some(m) if m.is_textured() => format!("mtrl_{:x}_tex", m.cno.0),
                Some(m) => format!("mtrl_{:x}", m.cno.0),
                None => "none".to_string(),
            };
            scene.materials.push(SceneMaterial {
                name,
                color,
                texture_id: texture.as_ref().and(p.material.and_then(|m| m.texture)),
                texture,
            });
            scene.materials.len() - 1
        });
        let xf = p.material.and_then(|m| m.texture_transform);
        let flip = p.world.determinant() < 0.0;
        let mut mesh = Mesh {
            name: format!("part{:02}_{}", p.part, p.model_chunk.number),
            material: mi,
            positions: Vec::new(),
            normals: Vec::new(),
            uvs: Vec::new(),
        };
        for f in &p.model.faces {
            let mut idx = f.vertices;
            if flip {
                idx.swap(1, 2);
            }
            let vs: Vec<_> = idx
                .iter()
                .filter_map(|&i| p.model.vertices.get(i as usize))
                .collect();
            if vs.len() != 3 {
                continue;
            }
            let pos: Vec<[f32; 3]> = vs
                .iter()
                .map(|v| {
                    p.world
                        .transform_point(Vec3::from(v.position_f32()))
                        .to_array()
                })
                .collect();
            let n = normal(pos[0], pos[1], pos[2]);
            for (v, q) in vs.iter().zip(&pos) {
                mesh.positions.push(*q);
                mesh.normals.push(n);
                let uv = v.uv_f32();
                mesh.uvs.push(match &xf {
                    Some(x) => x.apply(uv),
                    None => uv,
                });
            }
        }
        if !mesh.positions.is_empty() {
            scene.meshes.push(mesh);
        }
    }
    scene
}

fn normal(a: [f32; 3], b: [f32; 3], c: [f32; 3]) -> [f32; 3] {
    let u = Vec3::from(b) - Vec3::from(a);
    let v = Vec3::from(c) - Vec3::from(a);
    let n = u.cross(v);
    let l = n.length();
    if l > 0.0 && l.is_finite() {
        (n * (1.0 / l)).to_array()
    } else {
        [0.0, 1.0, 0.0]
    }
}

fn average(t: &RgbaImage) -> [u8; 3] {
    let mut s = [0u64; 3];
    let n = (t.rgba.len() / 4).max(1) as u64;
    for px in t.rgba.as_chunks::<4>().0 {
        for k in 0..3 {
            s[k] += u64::from(px[k]);
        }
    }
    s.map(|v| (v / n) as u8)
}
