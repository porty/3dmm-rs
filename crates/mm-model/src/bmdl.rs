//! `BMDL`: BRender models (`MODL`, `SRC/ENGINE/MODL.CPP`, `INC/MODL.H`).
//!
//! On disk a model is a `MODLF` header followed by `cver` `br_vertex` and
//! `cfac` `br_face` records copied verbatim from BRender's in-memory
//! structures (`BREN/INC/MODEL.H`, fixed-point build):
//!
//! ```text
//! MODLF (48 bytes)          br_vertex (32 bytes)        br_face (32 bytes)
//!  0 bo        i16           0 p       3 x i32 16.16     0 vertices 3 x u16
//!  2 osk       i16          12 map     2 x i32 16.16     6 edges    3 x u16
//!  4 cver      i16          20 index   u8               12 material ptr (0)
//!  6 cfac      i16          21 red/grn/blu 3 x u8       16 smoothing u16
//!  8 rRadius   i32 16.16    24 r       u16 (private)    18 flags   u8
//! 12 brb.min   3 x i32      26 n       3 x i16 1.15     19 pad     u8
//! 24 brb.max   3 x i32                                  20 n       3 x i16 1.15
//! 36 pivot     3 x i32                                  26 pad     2 bytes
//!                                                       28 d       i32 16.16
//! ```
//!
//! `MODL::_FInit` treats a model with `rRadius == 0` as *unprepared*: the
//! vertices/faces go to `BrModelAdd`, which computes normals, bounds and
//! radius itself; otherwise the stored radius, bounds and pivot are used as
//! is (`BR_MODF_PREPREPARED`).

use mm_core::{ByteOrder, Error, Result};

use crate::util::{fraction, fx, header};

/// Size of `MODLF`.
pub const MODLF_SIZE: usize = 48;
/// Size of `br_vertex`.
pub const VERTEX_SIZE: usize = 32;
/// Size of `br_face`.
pub const FACE_SIZE: usize = 32;

/// One `br_vertex`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Vertex {
    /// Position in model space (16.16 fixed).
    pub position: [i32; 3],
    /// Texture coordinates `(u, v)` (16.16 fixed).
    pub map: [i32; 2],
    /// Palette index for pre-lit models (unused by 3DMM).
    pub index: u8,
    /// True colour for pre-lit models (unused by 3DMM).
    pub rgb: [u8; 3],
    /// BRender private field.
    pub r: u16,
    /// Vertex normal (1.15 fixed `br_fraction`), only meaningful for
    /// prepared models.
    pub normal: [i16; 3],
}

impl Vertex {
    /// Position as floats.
    pub fn position_f32(&self) -> [f32; 3] {
        self.position.map(fx)
    }
    /// Texture coordinates as floats.
    pub fn uv_f32(&self) -> [f32; 2] {
        self.map.map(fx)
    }
    /// Normal as floats.
    pub fn normal_f32(&self) -> [f32; 3] {
        self.normal.map(fraction)
    }
}

/// One `br_face`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Face {
    /// Vertex indices (checked to be in range).
    pub vertices: [u16; 3],
    /// Edge indices (BRender private).
    pub edges: [u16; 3],
    /// The stored material pointer (always 0 in 3DMM data).
    pub material: u32,
    /// Smoothing group bits.
    pub smoothing: u16,
    /// `BR_FACEF_COPLANAR_*` bits.
    pub flags: u8,
    /// Face plane normal (1.15 fixed).
    pub normal: [i16; 3],
    /// Face plane distance (16.16 fixed) as stored. **Stale** for 3-D font glyphs:
    /// [`Model::adjust_tdf_character`] moves the vertices without updating it (as the
    /// original does; BRender never reads it for pre-prepared models before
    /// re-preparing). Do not use it for culling; [`crate::mesh::MeshFace::d`] is
    /// recomputed from the vertices.
    pub d: i32,
}

/// A decoded `BMDL` chunk.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Model {
    /// Byte order of the chunk.
    pub order: ByteOrder,
    /// `osk` of the chunk.
    pub osk: u16,
    /// Bounding radius (16.16); 0 marks an unprepared model.
    pub radius: i32,
    /// Stored bounds minimum (16.16).
    pub bounds_min: [i32; 3],
    /// Stored bounds maximum (16.16).
    pub bounds_max: [i32; 3],
    /// Pivot (16.16). BRender does not apply it for pre-prepared models.
    pub pivot: [i32; 3],
    /// Vertices.
    pub vertices: Vec<Vertex>,
    /// Faces.
    pub faces: Vec<Face>,
}

impl Model {
    /// Decode a `BMDL` chunk's (decompressed) data.
    pub fn parse(data: &[u8]) -> Result<Model> {
        let (mut r, osk) = header(data, "BMDL")?;
        if data.len() < MODLF_SIZE {
            return Err(Error::invalid(format!(
                "BMDL: {} bytes, shorter than MODLF",
                data.len()
            )));
        }
        let cver = r.i16()?;
        let cfac = r.i16()?;
        let (Ok(cver), Ok(cfac)) = (usize::try_from(cver), usize::try_from(cfac)) else {
            return Err(Error::invalid(format!(
                "BMDL: negative counts ({cver} vertices, {cfac} faces)"
            )));
        };
        let radius = r.i32()?;
        let mut v3 = || -> Result<[i32; 3]> { Ok([r.i32()?, r.i32()?, r.i32()?]) };
        let bounds_min = v3()?;
        let bounds_max = v3()?;
        let pivot = v3()?;
        let need = MODLF_SIZE + (cver + cfac) * VERTEX_SIZE;
        if data.len() < need {
            return Err(Error::invalid(format!(
                "BMDL: {} bytes, {cver} vertices and {cfac} faces need {need}",
                data.len()
            )));
        }
        r.seek(MODLF_SIZE)?;
        let mut vertices = Vec::with_capacity(cver);
        for _ in 0..cver {
            let position = [r.i32()?, r.i32()?, r.i32()?];
            let map = [r.i32()?, r.i32()?];
            let index = r.u8()?;
            let rgb = [r.u8()?, r.u8()?, r.u8()?];
            let rr = r.u16()?;
            let normal = [r.i16()?, r.i16()?, r.i16()?];
            vertices.push(Vertex {
                position,
                map,
                index,
                rgb,
                r: rr,
                normal,
            });
        }
        let mut faces = Vec::with_capacity(cfac);
        for i in 0..cfac {
            let vs = [r.u16()?, r.u16()?, r.u16()?];
            let edges = [r.u16()?, r.u16()?, r.u16()?];
            let material = r.u32()?;
            let smoothing = r.u16()?;
            let flags = r.u8()?;
            r.skip(1)?;
            let normal = [r.i16()?, r.i16()?, r.i16()?];
            r.skip(2)?;
            let d = r.i32()?;
            if let Some(&bad) = vs.iter().find(|&&v| v as usize >= cver) {
                return Err(Error::invalid(format!(
                    "BMDL: face {i} uses vertex {bad} of {cver}"
                )));
            }
            faces.push(Face {
                vertices: vs,
                edges,
                material,
                smoothing,
                flags,
                normal,
                d,
            });
        }
        Ok(Model {
            order: r.order(),
            osk,
            radius,
            bounds_min,
            bounds_max,
            pivot,
            vertices,
            faces,
        })
    }

    /// Whether the model was stored pre-prepared (`rRadius != 0`), i.e. its
    /// bounds, radius, pivot and normals are valid as stored.
    pub fn is_prepared(&self) -> bool {
        self.radius != 0
    }

    /// Whether the model has no geometry (used for invisible parts).
    pub fn is_empty(&self) -> bool {
        self.vertices.is_empty() || self.faces.is_empty()
    }

    /// Axis-aligned bounds computed from the vertices (what `BrModelUpdate`
    /// computes for unprepared models). `None` without vertices.
    pub fn computed_bounds(&self) -> Option<([f32; 3], [f32; 3])> {
        let mut it = self.vertices.iter().map(|v| v.position_f32());
        let first = it.next()?;
        let (mut lo, mut hi) = (first, first);
        for p in it {
            for k in 0..3 {
                lo[k] = lo[k].min(p[k]);
                hi[k] = hi[k].max(p[k]);
            }
        }
        Some((lo, hi))
    }

    /// The model's bounds: stored for prepared models, computed otherwise.
    pub fn bounds(&self) -> Option<([f32; 3], [f32; 3])> {
        if self.is_prepared() {
            Some((self.bounds_min.map(fx), self.bounds_max.map(fx)))
        } else {
            self.computed_bounds()
        }
    }

    /// Bounding radius from the origin: stored for prepared models, computed
    /// otherwise.
    pub fn radius_f32(&self) -> f32 {
        if self.is_prepared() {
            fx(self.radius)
        } else {
            self.vertices
                .iter()
                .map(|v| {
                    let p = v.position_f32();
                    (p[0] * p[0] + p[1] * p[1] + p[2] * p[2]).sqrt()
                })
                .fold(0.0, f32::max)
        }
    }

    /// `MODL::AdjustTdfCharacter`: center a 3-D font glyph in x and z (y
    /// stays at the baseline) and widen its x bounds for inter-letter
    /// spacing. Works on the stored (prepared) bounds, as the original. Like the
    /// original it leaves [`Face::d`] stale.
    pub fn adjust_tdf_character(&mut self) {
        let half = |v: i32| v >> 1; // BrsHalf
        let dxr_modl = self.bounds_max[0].wrapping_sub(self.bounds_min[0]);
        let mut spacing = self.bounds_min[0];
        let dxr = half(dxr_modl).wrapping_add(spacing);
        let dzr = half(self.bounds_max[2].wrapping_sub(self.bounds_min[2]));
        for v in &mut self.vertices {
            v.position[0] = v.position[0].wrapping_sub(dxr);
            v.position[2] = v.position[2].wrapping_sub(dzr);
        }
        self.bounds_min[0] = self.bounds_min[0].wrapping_sub(dxr);
        self.bounds_max[0] = self.bounds_max[0].wrapping_sub(dxr);
        self.pivot[0] = self.pivot[0].wrapping_sub(dxr);
        self.bounds_min[0] = self.bounds_min[0].wrapping_sub(spacing);
        if spacing < -655 {
            // BR_SCALAR(-0.01)
            spacing = 0x8000; // BR_SCALAR(0.5)
        }
        self.bounds_max[0] = self.bounds_max[0].wrapping_add(spacing);
        self.bounds_min[2] = self.bounds_min[2].wrapping_sub(dzr);
        self.bounds_max[2] = self.bounds_max[2].wrapping_sub(dzr);
        self.pivot[2] = self.pivot[2].wrapping_sub(dzr);
    }

    /// Per-face normals computed from the geometry (counter-clockwise
    /// winding, as BRender's `BrModelUpdate` computes them). Degenerate faces
    /// get a zero normal.
    pub fn face_normals(&self) -> Vec<[f32; 3]> {
        self.faces
            .iter()
            .map(|f| {
                let [a, b, c] = f.vertices.map(|i| {
                    self.vertices
                        .get(i as usize)
                        .map(Vertex::position_f32)
                        .unwrap_or_default()
                });
                let u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
                let v = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
                let n = [
                    u[1] * v[2] - u[2] * v[1],
                    u[2] * v[0] - u[0] * v[2],
                    u[0] * v[1] - u[1] * v[0],
                ];
                let l = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
                if l > 0.0 && l.is_finite() {
                    n.map(|x| x / l)
                } else {
                    [0.0; 3]
                }
            })
            .collect()
    }
}

/// How far from the origin (in model units) a [`Model::prepared`] vertex may be: the 16.16
/// range.
pub const MAX_EXTENT: f64 = 32768.0;

/// 16.16 fixed point, rounded and saturated.
fn to_fixed(v: f64) -> i32 {
    (v * 65536.0)
        .round()
        .clamp(i32::MIN as f64, i32::MAX as f64) as i32
}

/// A unit-range value as a 1.15 `br_fraction`, rounded and saturated.
fn to_fraction(v: f32) -> i16 {
    (f64::from(v) * 32767.0).round().clamp(-32767.0, 32767.0) as i16
}

/// One vertex of [`Model::prepared`].
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct PreparedVertex {
    /// Position in model space.
    pub position: [f32; 3],
    /// Unit normal.
    pub normal: [f32; 3],
    /// Texture coordinates (`(0, 0)` is the top left of the texture).
    pub uv: [f32; 2],
}

impl Model {
    /// A pre-prepared model (`BR_MODF_PREPREPARED`, as 1,746 of the shipped models are):
    /// the vertices with their own normals, the faces with planes computed from the
    /// (16.16) vertices, bounds and radius. BRender then uses it as is: no welding, no
    /// smoothing groups, so the normals given are the ones lit.
    ///
    /// Triangles wind counter-clockwise seen from the front (glTF's and BRender's
    /// convention). A model with no faces is written unprepared (`rRadius = 0`), like the
    /// shipped empty placeholder models. Fails when the counts exceed `MODLF`'s shorts, an
    /// index is out of range, or a vertex is too far for 16.16 ([`MAX_EXTENT`] from the
    /// origin, so that its coordinates, the bounds, the radius and the face planes all fit)
    /// or has texture coordinates beyond it.
    pub fn prepared(vertices: &[PreparedVertex], triangles: &[[u16; 3]]) -> Result<Model> {
        if vertices.len() > i16::MAX as usize || triangles.len() > i16::MAX as usize {
            return Err(Error::too_large(format!(
                "model of {} vertices and {} faces (at most {} each)",
                vertices.len(),
                triangles.len(),
                i16::MAX
            )));
        }
        for (i, v) in vertices.iter().enumerate() {
            let r = v
                .position
                .iter()
                .map(|&x| f64::from(x).powi(2))
                .sum::<f64>()
                .sqrt();
            if r.is_nan() || r >= MAX_EXTENT {
                return Err(Error::too_large(format!(
                    "vertex {i} is {r:.0} units from the model's origin; 16.16 models hold less than {MAX_EXTENT}"
                )));
            }
            if !v.uv.iter().all(|u| f64::from(u.abs()) < MAX_EXTENT) {
                return Err(Error::too_large(format!(
                    "vertex {i} has texture coordinates {:?}, beyond 16.16's ±{MAX_EXTENT}",
                    v.uv
                )));
            }
        }
        let verts: Vec<Vertex> = vertices
            .iter()
            .map(|v| Vertex {
                position: v.position.map(|x| to_fixed(f64::from(x))),
                map: v.uv.map(|x| to_fixed(f64::from(x))),
                normal: v.normal.map(to_fraction),
                ..Vertex::default()
            })
            .collect();
        let mut faces = Vec::with_capacity(triangles.len());
        for t in triangles {
            if let Some(&bad) = t.iter().find(|&&i| i as usize >= verts.len()) {
                return Err(Error::invalid(format!(
                    "triangle uses vertex {bad} of {}",
                    verts.len()
                )));
            }
            let [a, b, c] = t.map(|i| verts[i as usize].position.map(|x| f64::from(x) / 65536.0));
            let u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
            let v = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
            let n = [
                u[1] * v[2] - u[2] * v[1],
                u[2] * v[0] - u[0] * v[2],
                u[0] * v[1] - u[1] * v[0],
            ];
            let l = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
            // PlaneEqn: a zero-area face gets (0, 0, 1).
            let n = if l > 0.0 && l.is_finite() {
                n.map(|x| x / l)
            } else {
                [0.0, 0.0, 1.0]
            };
            let d = n[0] * a[0] + n[1] * a[1] + n[2] * a[2];
            faces.push(Face {
                vertices: *t,
                smoothing: 1,
                normal: n.map(|x| to_fraction(x as f32)),
                d: to_fixed(d),
                ..Face::default()
            });
        }
        let mut m = Model {
            order: ByteOrder::Little,
            osk: crate::write::OSK_WIN,
            vertices: verts,
            faces,
            ..Model::default()
        };
        if !m.faces.is_empty()
            && let Some((lo, hi)) = m.computed_bounds()
        {
            m.bounds_min = lo.map(|x| to_fixed(f64::from(x)));
            m.bounds_max = hi.map(|x| to_fixed(f64::from(x)));
            // BrModelUpdate's radius: the farthest vertex from the origin, at least one
            // fixed-point unit so that the model counts as prepared.
            m.radius = to_fixed(f64::from(m.radius_f32())).max(1);
        }
        Ok(m)
    }
}

#[cfg(test)]
mod prepared_tests {
    use super::*;

    fn tri(scale: f32) -> Result<Model> {
        let v = |p: [f32; 3]| PreparedVertex {
            position: p.map(|x| x * scale),
            normal: [0.0, 0.0, 1.0],
            uv: [0.0, 0.0],
        };
        Model::prepared(
            &[v([0.0, 0.0, 0.0]), v([1.0, 0.0, 0.0]), v([0.0, 1.0, 0.0])],
            &[[0, 1, 2]],
        )
    }

    /// Coordinates beyond 16.16 are refused, not saturated.
    #[test]
    fn out_of_range_vertices_are_refused() {
        assert!(tri(30000.0).is_ok());
        let e = tri(40000.0).unwrap_err().to_string();
        assert!(e.contains("16.16"), "{e}");
        assert!(tri(f32::NAN).is_err());
    }
}
