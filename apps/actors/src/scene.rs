//! Flatten a posed body into indexed triangle meshes with materials for export.
//!
//! Every part's model is prepared like BRender's `BrModelUpdate` ([`Model::prepare`]:
//! stored normals for pre-prepared models, smoothing-group vertex normals otherwise) and
//! moved to its world position ([`mm_model::Mesh::transformed`]: normals by the inverse
//! transpose). Materials are the ones BRender draws with, inherited down the part tree
//! ([`mm_model::Body`]).
//!
//! [`Model::prepare`]: mm_model::Model::prepare

use std::collections::HashMap;

use mm_chunky::{ChunkId, ChunkyFile};
use mm_image::{Palette, RgbaImage};
use mm_model::{BodyPart, Material, PartMaterial};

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

/// One body part as an indexed triangle mesh.
#[derive(Debug, Clone)]
pub struct Mesh {
    pub name: String,
    pub material: usize,
    pub positions: Vec<[f32; 3]>,
    /// Unit vertex normals (smooth where the model's smoothing groups say so).
    pub normals: Vec<[f32; 3]>,
    /// glTF convention: (0, 0) is the top-left of the texture, as in BRender. The
    /// material's texture transform is applied.
    pub uvs: Vec<[f32; 2]>,
    /// Counter-clockwise triangles (indices into the vertex arrays).
    pub triangles: Vec<[u32; 3]>,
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
        self.meshes.iter().map(|m| m.triangles.len()).sum()
    }
}

/// BRender's default material (`_BrDefaultMaterial`: white, drawn for parts with no
/// material anywhere up the tree).
const DEFAULT_COLOR: [u8; 3] = [255, 255, 255];

fn solid_color(m: &Material, palette: &Palette) -> [u8; 3] {
    let r = &m.record;
    let off = (u16::from(r.index_range) * 2 / 3).min(255) as u8;
    palette.get(r.index_base.saturating_add(off))
}

/// Build export meshes. `file` is the file the template was loaded from
/// (textures are looked up there). Generic materials are not part of a template and are
/// exported as BRender's default.
pub fn build<M>(parts: &[BodyPart<'_, M>], file: &ChunkyFile, palette: &Palette) -> Scene {
    let mut scene = Scene::default();
    // Materials are keyed by MTRL cno; parts with BRender's default share one.
    let mut by_mtrl: HashMap<Option<u32>, usize> = HashMap::new();
    let mut textures: HashMap<ChunkId, Option<RgbaImage>> = HashMap::new();
    for p in parts {
        let material = match p.material {
            PartMaterial::Custom { material, .. } => Some(material),
            _ => None,
        };
        let key = material.map(|m| m.cno.0);
        let mi = *by_mtrl.entry(key).or_insert_with(|| {
            let texture = material.and_then(|m| {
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
            let color = match (&texture, material) {
                (Some(t), _) => average(t),
                (None, Some(m)) => solid_color(m, palette),
                (None, None) => DEFAULT_COLOR,
            };
            let name = match material {
                Some(m) if m.is_textured() => format!("mtrl_{:x}_tex", m.cno.0),
                Some(m) => format!("mtrl_{:x}", m.cno.0),
                None => "brender_default".to_string(),
            };
            scene.materials.push(SceneMaterial {
                name,
                color,
                texture_id: texture.as_ref().and(material.and_then(|m| m.texture)),
                texture,
            });
            scene.materials.len() - 1
        });
        let xf = material.and_then(|m| m.texture_transform);
        let posed = p.model.prepare().transformed(&p.world);
        if posed.faces.is_empty() {
            continue;
        }
        scene.meshes.push(Mesh {
            name: format!("part{:02}_{}", p.part, p.model_chunk.number),
            material: mi,
            positions: posed
                .vertices
                .iter()
                .map(|v| v.position.to_array())
                .collect(),
            normals: posed.vertices.iter().map(|v| v.normal.to_array()).collect(),
            uvs: posed
                .vertices
                .iter()
                .map(|v| match &xf {
                    Some(x) => x.apply(v.uv),
                    None => v.uv,
                })
                .collect(),
            triangles: posed.faces.iter().map(|f| f.vertices).collect(),
        });
    }
    scene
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

#[cfg(test)]
mod tests {
    use mm_model::{Face, Mat34, Model, Vertex};

    fn quad(smoothing: u16) -> Model {
        // Two triangles folded along the x axis, sharing an edge by position.
        let v = |x: i32, y: i32, z: i32| Vertex {
            position: [x << 16, y << 16, z << 16],
            ..Vertex::default()
        };
        Model {
            vertices: vec![v(0, 0, 0), v(1, 0, 0), v(0, 1, 0), v(0, 0, 1)],
            faces: vec![
                Face {
                    vertices: [0, 1, 2],
                    smoothing,
                    ..Face::default()
                },
                Face {
                    vertices: [1, 0, 3],
                    smoothing,
                    ..Face::default()
                },
            ],
            ..Model::default()
        }
    }

    #[test]
    fn export_mesh_is_indexed_with_smooth_normals() {
        let model = quad(1);
        let world = Mat34 {
            m: [
                [2.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
                [0.0, 0.0, 1.0],
                [0.0, 0.0, 0.0],
            ],
        };
        let p = model.prepare().transformed(&world);
        // Shared edge vertices are welded: 4 vertices, not 6.
        assert_eq!(p.vertices.len(), 4);
        let shared = p
            .vertices
            .iter()
            .find(|v| v.position.to_array() == [0.0, 0.0, 0.0])
            .unwrap();
        let n = shared.normal;
        assert!((n.length() - 1.0).abs() < 1e-5);
        assert!(n.y > 0.1 && n.z > 0.1, "smoothed across both faces: {n:?}");
        // Flat faces (no smoothing group) keep facet normals and split the vertices.
        assert_eq!(quad(0).prepare().vertices.len(), 6);
    }
}
