//! Prepared meshes: BRender's model preparation (`BrModelUpdate`, `fw/prepmesh.c`),
//! shared by the renderer (`mm-render`) and exporters. [`Model::prepare`] is the entry
//! point.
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
//! normals. We still recompute every face's `d` from the vertices: the stored
//! [`crate::Face::d`] is stale for 3-D font glyphs, whose vertices
//! `MODL::AdjustTdfCharacter` moves, so culling must use [`MeshFace::d`].
//!
//! [`Mesh::transformed`] applies a body part's matrix (normals by the inverse transpose),
//! which is what an exporter needs to write posed, smooth-shaded, indexed geometry.

use std::collections::HashMap;

use mm_math::{Mat34, Vec3};

use crate::bmdl::{Face, Model};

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

/// A prepared triangle mesh (indexed vertices with smooth normals).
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
        let valid = |f: &&Face| f.vertices.iter().all(|&v| (v as usize) < n);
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

        // Faces touching each exact position, in face order, each once (a face can touch
        // the same position twice only if degenerate). Pushed in face order, so a face's
        // repeats are adjacent.
        let key = |p: Vec3| [p.x.to_bits(), p.y.to_bits(), p.z.to_bits()];
        let mut groups: HashMap<[u32; 3], Vec<usize>> = HashMap::new();
        for (fi, t) in tris.iter().enumerate() {
            for &v in &t.vertices {
                let g = groups.entry(key(positions[v as usize])).or_default();
                if g.last() != Some(&fi) {
                    g.push(fi);
                }
            }
        }
        // The normal sum per (position, smoothing mask): many faces share both (a fan's
        // hub), so each sum is computed once; summed in face order as before.
        let mut sums: HashMap<([u32; 3], u16), Vec3> = HashMap::new();

        let mut out = Mesh::default();
        let mut dedup: HashMap<VertexKey, u32> = HashMap::new();
        for (fi, t) in tris.iter().enumerate() {
            let mut idx = [0u32; 3];
            for (k, &v) in t.vertices.iter().enumerate() {
                let p = positions[v as usize];
                let pk = key(p);
                let sum = *sums.entry((pk, t.smoothing)).or_insert_with(|| {
                    let mut sum = Vec3::ZERO;
                    for &other in &groups[&pk] {
                        if tris[other].smoothing & t.smoothing != 0 {
                            sum = sum + planes[other].0;
                        }
                    }
                    sum
                });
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

    /// The mesh under the row-vector transform `m` (e.g. a posed part's world matrix):
    /// positions by `m`, normals by the inverse transpose of its linear part (renormalised),
    /// face planes recomputed. A mirroring matrix (negative determinant) reverses the
    /// winding so front faces stay counter-clockwise. A singular `m` keeps the normals'
    /// directions untransformed.
    pub fn transformed(&self, m: &Mat34) -> Mesh {
        let normal_m = m.inverse().map(|inv| {
            // n' = n · (L⁻¹)ᵀ, i.e. n'_j = Σ_k L⁻¹[j][k] n_k (row-vector convention).
            let l = inv.m;
            move |n: Vec3| {
                Vec3::new(
                    l[0][0] * n.x + l[0][1] * n.y + l[0][2] * n.z,
                    l[1][0] * n.x + l[1][1] * n.y + l[1][2] * n.z,
                    l[2][0] * n.x + l[2][1] * n.y + l[2][2] * n.z,
                )
                .normalized()
            }
        });
        let tn = |n: Vec3| match &normal_m {
            Some(f) => f(n),
            None => n,
        };
        let vertices: Vec<MeshVertex> = self
            .vertices
            .iter()
            .map(|v| MeshVertex {
                position: m.transform_point(v.position),
                normal: tn(v.normal),
                uv: v.uv,
            })
            .collect();
        let flip = m.determinant() < 0.0;
        let faces = self
            .faces
            .iter()
            .map(|f| {
                let mut idx = f.vertices;
                if flip {
                    idx.swap(1, 2);
                }
                let normal = tn(f.normal);
                let a = vertices
                    .get(idx[0] as usize)
                    .map_or(Vec3::ZERO, |v| v.position);
                MeshFace {
                    vertices: idx,
                    normal,
                    d: normal.dot(a),
                }
            })
            .collect();
        Mesh { vertices, faces }
    }
}

impl Model {
    /// Prepare the model like `MODL::_FInit` / `BrModelAdd` ([`Mesh::from_model`]): face
    /// planes and, for unprepared models (`rRadius == 0`), smoothing-group vertex normals.
    pub fn prepare(&self) -> Mesh {
        Mesh::from_model(self)
    }
}

/// Axis-aligned bounds of a point set, or `None` if empty.
pub fn bounds_of(mut it: impl Iterator<Item = Vec3>) -> Option<(Vec3, Vec3)> {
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

    /// A fan of `n` faces around one hub vertex, all in one smoothing group: every corner
    /// at the hub sums the same `n` normals. That used to be cubic (a linear `seen` scan
    /// per face of the group, per corner).
    #[test]
    fn large_fan_builds_fast() {
        let n = 32767u32;
        let mut pos = vec![Vec3::ZERO];
        for i in 0..=n {
            let a = i as f32 * 1e-4;
            pos.push(Vec3::new(a.cos(), a.sin(), i as f32 * 1e-4));
        }
        let tris: Vec<Triangle> = (0..n)
            .map(|i| Triangle {
                vertices: [0, i + 1, i + 2],
                smoothing: 1,
            })
            .collect();
        let t = std::time::Instant::now();
        let m = Mesh::build(&pos, &[], &tris);
        let took = t.elapsed();
        assert_eq!(m.faces.len(), n as usize);
        // One hub vertex (one normal), plus the rim.
        let hub = m
            .vertices
            .iter()
            .filter(|v| v.position == Vec3::ZERO)
            .count();
        assert_eq!(hub, 1);
        assert!(took.as_secs_f64() < 5.0, "Mesh::build took {took:?}");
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
    fn transformed_uses_inverse_transpose() {
        let m = hinge([1, 1]);
        // Non-uniform scale: x2 in y. A normal (0, s, s) must become ∝ (0, s/2, s).
        let scale = Mat34 {
            m: [
                [1.0, 0.0, 0.0],
                [0.0, 2.0, 0.0],
                [0.0, 0.0, 1.0],
                [5.0, 0.0, 0.0],
            ],
        };
        let t = m.transformed(&scale);
        let v = m.faces[0].vertices[0] as usize;
        let n = t.vertices[v].normal;
        assert!((n.length() - 1.0).abs() < 1e-6);
        assert!((n.z / n.y - 2.0).abs() < 1e-5, "{n:?}");
        assert_eq!(t.vertices[v].position.x, m.vertices[v].position.x + 5.0);
        // Mirroring flips the winding and keeps the plane consistent with the vertices.
        let mirror = Mat34 {
            m: [[-1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [0.0; 3]],
        };
        let t = m.transformed(&mirror);
        assert_eq!(
            t.faces[0].vertices,
            [
                m.faces[0].vertices[0],
                m.faces[0].vertices[2],
                m.faces[0].vertices[1]
            ]
        );
        let f = &t.faces[0];
        let [a, b, c] = f.vertices.map(|i| t.vertices[i as usize].position);
        let geo = (b - a).cross(c - a).normalized();
        assert!((geo.dot(f.normal) - 1.0).abs() < 1e-6);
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
