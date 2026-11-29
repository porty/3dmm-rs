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
