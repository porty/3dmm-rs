//! Render-ready meshes: BRender's model preparation (`BrModelUpdate`, `fw/prepmesh.c`).
//!
//! `MODL::_FInit` hands models with `rRadius == 0` to `BrModelAdd`, which prepares them:
//!
//! * face planes from the vertices (`PlaneEqn`: `n = normalise((v1−v0)×(v2−v0))`, `d = n·v0`;
//!   a zero-area face gets `n = (0, 0, 1)`), so front faces wind counter-clockwise;
//! * vertex normals per face corner (`PrepareVertices` + `AccumulateSmoothing`): corners at
//!   the *same position* (not just the same vertex index) add up the normals of every face
//!   that shares a smoothing-group bit with their own face, then normalise. Vertices are split
//!   where the normal or UV differs.
//!
//! Models with a radius are `BR_MODF_PREPREPARED` and keep their stored vertex and face
//! normals. We still recompute every face's `d` from the vertices: it is stale for 3-D font
//! glyphs, whose vertices `MODL::AdjustTdfCharacter` moves.

use std::collections::HashMap;

use mm_math::Vec3;
use mm_model::Model;

/// One prepared vertex.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MeshVertex {
    pub position: Vec3,
    /// Unit vertex normal (model space).
    pub normal: Vec3,
    /// Texture coordinates before the material's `map_transform`.
    pub uv: [f32; 2],
}

/// One prepared face.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MeshFace {
    pub vertices: [u32; 3],
    /// Unit face normal (model space).
    pub normal: Vec3,
    /// Plane offset: `normal · p == d` on the face.
    pub d: f32,
}

/// A triangle mesh ready for [`crate::Renderer`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Mesh {
    pub vertices: Vec<MeshVertex>,
    pub faces: Vec<MeshFace>,
}

/// One input triangle for [`Mesh::build`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Triangle {
    pub vertices: [u32; 3],
    /// BRender smoothing-group bits (0 = flat facet).
    pub smoothing: u16,
}

/// Bit patterns of (position, uv, normal): vertices are shared only when all match.
type VertexKey = ([u32; 3], [u32; 2], [u32; 3]);

fn fx(v: i32) -> f32 {
    v as f32 / 65536.0
}

fn plane(a: Vec3, b: Vec3, c: Vec3) -> (Vec3, f32) {
    let n = (b - a).cross(c - a);
    let l = n.length();
    let n = if l > 0.0 && l.is_finite() {
        n * (1.0 / l)
    } else {
        Vec3::new(0.0, 0.0, 1.0)
    };
    (n, n.dot(a))
}

impl Mesh {
    /// Prepares a decoded `BMDL` the way `MODL::_FInit` / `BrModelAdd` do. Faces that
    /// reference missing vertices are dropped.
    pub fn from_model(model: &Model) -> Mesh {
        let n = model.vertices.len();
        let valid = |f: &&mm_model::Face| f.vertices.iter().all(|&v| (v as usize) < n);
        if model.is_prepared() {
            let vertices = model
                .vertices
                .iter()
                .map(|v| {
                    let p = v.position.map(fx);
                    let nn = Vec3::from(v.normal.map(|c| c as f32 / 32768.0)).normalized();
                    MeshVertex {
                        position: Vec3::from(p),
                        normal: nn,
                        uv: v.map.map(fx),
                    }
                })
                .collect::<Vec<_>>();
            let faces = model
                .faces
                .iter()
                .filter(valid)
                .map(|f| {
                    let idx = f.vertices.map(u32::from);
                    let [a, b, c] = idx.map(|i| vertices[i as usize].position);
                    let stored = Vec3::from(f.normal.map(|c| c as f32 / 32768.0));
                    let normal = if stored.length() > 0.5 {
                        stored.normalized()
                    } else {
                        plane(a, b, c).0
                    };
                    MeshFace {
                        vertices: idx,
                        normal,
                        d: normal.dot(a),
                    }
                })
                .collect();
            Mesh { vertices, faces }
        } else {
            let positions: Vec<Vec3> = model
                .vertices
                .iter()
                .map(|v| Vec3::from(v.position.map(fx)))
                .collect();
            let uvs: Vec<[f32; 2]> = model.vertices.iter().map(|v| v.map.map(fx)).collect();
            let tris: Vec<Triangle> = model
                .faces
                .iter()
                .filter(valid)
                .map(|f| Triangle {
                    vertices: f.vertices.map(u32::from),
                    smoothing: f.smoothing,
                })
                .collect();
            Mesh::build(&positions, &uvs, &tris)
        }
    }

    /// Prepares raw geometry like `BrModelUpdate`: face planes, smoothing-group vertex
    /// normals over coincident positions, vertices split by normal and UV. `uvs` may be
    /// shorter than `positions` (missing UVs are 0). Triangles with out-of-range indices are
    /// dropped.
    pub fn build(positions: &[Vec3], uvs: &[[f32; 2]], tris: &[Triangle]) -> Mesh {
        let tris: Vec<&Triangle> = tris
            .iter()
            .filter(|t| t.vertices.iter().all(|&v| (v as usize) < positions.len()))
            .collect();
        let planes: Vec<(Vec3, f32)> = tris
            .iter()
            .map(|t| {
                let [a, b, c] = t.vertices.map(|i| positions[i as usize]);
                plane(a, b, c)
            })
            .collect();

        // Corners grouped by exact position.
        let key = |p: Vec3| [p.x.to_bits(), p.y.to_bits(), p.z.to_bits()];
        let mut groups: HashMap<[u32; 3], Vec<usize>> = HashMap::new();
        for (fi, t) in tris.iter().enumerate() {
            for &v in &t.vertices {
                groups
                    .entry(key(positions[v as usize]))
                    .or_default()
                    .push(fi);
            }
        }

        let mut out = Mesh::default();
        let mut dedup: HashMap<VertexKey, u32> = HashMap::new();
        for (fi, t) in tris.iter().enumerate() {
            let mut idx = [0u32; 3];
            for (k, &v) in t.vertices.iter().enumerate() {
                let p = positions[v as usize];
                let mut sum = Vec3::ZERO;
                // Faces sharing this position, each counted once (a face can touch the same
                // position twice only if degenerate).
                let mut seen: Vec<usize> = Vec::new();
                for &other in &groups[&key(p)] {
                    if seen.contains(&other) {
                        continue;
                    }
                    seen.push(other);
                    if tris[other].smoothing & t.smoothing != 0 {
                        sum = sum + planes[other].0;
                    }
                }
                let normal = if sum.length() > 1e-6 {
                    sum.normalized()
                } else {
                    planes[fi].0
                };
                let uv = uvs.get(v as usize).copied().unwrap_or([0.0; 2]);
                let k2 = (key(p), uv.map(f32::to_bits), key(normal));
                idx[k] = *dedup.entry(k2).or_insert_with(|| {
                    out.vertices.push(MeshVertex {
                        position: p,
                        normal,
                        uv,
                    });
                    (out.vertices.len() - 1) as u32
                });
            }
            out.faces.push(MeshFace {
                vertices: idx,
                normal: planes[fi].0,
                d: planes[fi].1,
            });
        }
        out
    }

    /// Axis-aligned bounds of the vertices, or `None` if empty.
    pub fn bounds(&self) -> Option<(Vec3, Vec3)> {
        bounds_of(self.vertices.iter().map(|v| v.position))
    }
}

/// Bounds of a point set.
pub(crate) fn bounds_of(mut it: impl Iterator<Item = Vec3>) -> Option<(Vec3, Vec3)> {
    let first = it.next()?;
    let (mut lo, mut hi) = (first, first);
    for p in it {
        lo = Vec3::new(lo.x.min(p.x), lo.y.min(p.y), lo.z.min(p.z));
        hi = Vec3::new(hi.x.max(p.x), hi.y.max(p.y), hi.z.max(p.z));
    }
    Some((lo, hi))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two faces of a cube corner meeting at an edge.
    fn hinge(smoothing: [u16; 2]) -> Mesh {
        let p = [
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::new(1.0, 0.0, 0.0),
            Vec3::new(0.0, 1.0, 0.0),
            Vec3::new(0.0, 0.0, 1.0),
        ];
        // Face A in the z=0 plane (normal +z), face B in the y=0 plane (normal +y) sharing
        // edge 0-1. Separate vertex indices on the shared edge to check position welding.
        let mut pos = p.to_vec();
        pos.push(p[0]);
        pos.push(p[1]);
        Mesh::build(
            &pos,
            &[],
            &[
                Triangle {
                    vertices: [0, 1, 2],
                    smoothing: smoothing[0],
                },
                Triangle {
                    vertices: [5, 4, 3],
                    smoothing: smoothing[1],
                },
            ],
        )
    }

    #[test]
    fn plane_and_winding() {
        let m = hinge([0, 0]);
        assert_eq!(m.faces[0].normal, Vec3::new(0.0, 0.0, 1.0));
        assert_eq!(m.faces[1].normal, Vec3::new(0.0, 1.0, 0.0));
        // Flat (no smoothing bits): vertex normals are the face normals.
        assert_eq!(m.vertices.len(), 6);
    }

    #[test]
    fn shared_smoothing_group_averages_across_coincident_positions() {
        let m = hinge([1, 1]);
        let v = m.faces[0].vertices[0] as usize;
        let n = m.vertices[v].normal;
        let s = std::f32::consts::FRAC_1_SQRT_2;
        assert!((n.y - s).abs() < 1e-6 && (n.z - s).abs() < 1e-6, "{n:?}");
        // Vertex 2 touches only face A.
        let v2 = m.faces[0].vertices[2] as usize;
        assert_eq!(m.vertices[v2].normal, Vec3::new(0.0, 0.0, 1.0));
        // Different groups keep facets.
        let m = hinge([1, 2]);
        let v = m.faces[0].vertices[0] as usize;
        assert_eq!(m.vertices[v].normal, Vec3::new(0.0, 0.0, 1.0));
    }

    #[test]
    fn degenerate_and_invalid_faces() {
        let pos = [Vec3::ZERO, Vec3::ZERO, Vec3::ZERO];
        let m = Mesh::build(
            &pos,
            &[],
            &[
                Triangle {
                    vertices: [0, 1, 2],
                    smoothing: 1,
                },
                Triangle {
                    vertices: [0, 1, 9],
                    smoothing: 1,
                },
            ],
        );
        assert_eq!(m.faces.len(), 1);
        assert_eq!(m.faces[0].normal, Vec3::new(0.0, 0.0, 1.0));
    }
}
