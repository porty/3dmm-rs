//! BRender math types as 3D Movie Maker stores them on disk.
//!
//! 3DMM uses BRender built with `BASED_FIXED` (`BREN/INC/SCALAR.H`), so every `br_scalar`
//! (`BRS`) is a signed 16.16 fixed-point number and every `br_angle` (`BRA`) an unsigned
//! 0.16 fraction of a full turn (`BREN/INC/ANGLES.H`: `BR_ANGLE_DEG(deg) = deg * 182`).
//!
//! * [`Fixed`] — `br_scalar` (16.16), with exact raw access and `f32` conversion.
//! * [`Angle`] — `br_angle` (0x10000 = 360°).
//! * [`Vec3`] / [`Mat34`] / [`Mat23`] — `f32` working types.
//! * [`brfixed`] — bit-exact BRender x86 fixed-point routines (`BR_LENGTH3`, `BrsDiv`, ...).
//! * [`FixedVec3`] / [`FixedMat34`] / [`FixedMat23`] — exact on-disk forms (`br_vector3`,
//!   `br_matrix34`, `br_matrix23`), readable/writable with [`mm_core::ByteReader`] /
//!   [`mm_core::ByteWriter`] in either byte order.
//!
//! Conventions (BRender, `BREN/INC/MATRIX.H`): `br_matrix34 m[4][3]` is stored row-major;
//! rows 0..3 are the linear part and row 3 the translation. Points are **row vectors**
//! multiplied on the left: `p' = p * M`, i.e. `p'[j] = Σ p[i] m[i][j] + m[3][j]`.
//! BRender's coordinate system is right-handed with +Y up; cameras look down −Z.

#![forbid(unsafe_code)]

pub mod brfixed;
pub mod brmatrix;

use std::ops::{Add, Mul, Neg, Sub};

use mm_core::{ByteReader, ByteWriter, Result};

/// A BRender `br_scalar` in 3DMM's fixed-point build: signed 16.16.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Fixed(pub i32);

impl Fixed {
    /// `BR_ONE_LS`: 1.0.
    pub const ONE: Fixed = Fixed(1 << 16);
    /// 0.0.
    pub const ZERO: Fixed = Fixed(0);

    /// The raw 16.16 bits.
    pub const fn raw(self) -> i32 {
        self.0
    }
    /// `BrIntToFixed` (wrapping on overflow, as the C macro does).
    pub const fn from_int(i: i32) -> Self {
        Fixed(i.wrapping_shl(16))
    }
    /// `BrFixedToInt`: arithmetic shift, i.e. rounds toward negative infinity.
    pub const fn to_int(self) -> i32 {
        self.0 >> 16
    }
    /// `BrFixedToFloat`.
    pub fn to_f32(self) -> f32 {
        (self.0 as f64 / 65536.0) as f32
    }
    /// `BrFixedToFloat` in double precision (exact).
    pub fn to_f64(self) -> f64 {
        self.0 as f64 / 65536.0
    }
    /// `BrFloatToFixed`: truncates toward zero like the C cast; saturates out-of-range
    /// values and maps NaN to 0.
    pub fn from_f32(f: f32) -> Self {
        Fixed((f as f64 * 65536.0) as i32)
    }
    /// Like [`Fixed::from_f32`] but rounds to nearest (better for authoring).
    pub fn from_f64_round(f: f64) -> Self {
        Fixed((f * 65536.0).round() as i32)
    }
    /// `BrFixedMul`: 64-bit product shifted right by 16 (truncating like the asm `shrd`).
    pub const fn mul(self, o: Fixed) -> Fixed {
        Fixed(((self.0 as i64 * o.0 as i64) >> 16) as i32)
    }
    /// `BrFixedDiv` (`(a << 16) / b`); `None` on division by zero or overflow.
    pub fn checked_div(self, o: Fixed) -> Option<Fixed> {
        if o.0 == 0 {
            return None;
        }
        i32::try_from(((self.0 as i64) << 16) / o.0 as i64)
            .ok()
            .map(Fixed)
    }
    /// Reads one scalar.
    pub fn read(r: &mut ByteReader<'_>) -> Result<Self> {
        Ok(Fixed(r.i32()?))
    }
    /// Writes one scalar.
    pub fn write(self, w: &mut ByteWriter) {
        w.i32(self.0);
    }
}

impl Add for Fixed {
    type Output = Fixed;
    fn add(self, o: Fixed) -> Fixed {
        Fixed(self.0.wrapping_add(o.0))
    }
}
impl Sub for Fixed {
    type Output = Fixed;
    fn sub(self, o: Fixed) -> Fixed {
        Fixed(self.0.wrapping_sub(o.0))
    }
}
impl Neg for Fixed {
    type Output = Fixed;
    fn neg(self) -> Fixed {
        Fixed(self.0.wrapping_neg())
    }
}
impl From<Fixed> for f32 {
    fn from(f: Fixed) -> f32 {
        f.to_f32()
    }
}
impl std::fmt::Display for Fixed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.to_f64())
    }
}

/// A BRender `br_angle` (`br_fixed_luf`): an unsigned fraction of a full turn,
/// `0x10000` = 360°. Stored as 16 bits.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Angle(pub u16);

impl Angle {
    /// Degrees in `[0, 360)`.
    pub fn to_degrees(self) -> f32 {
        self.0 as f32 * (360.0 / 65536.0)
    }
    /// Radians in `[0, 2π)`.
    pub fn to_radians(self) -> f32 {
        self.0 as f32 * (std::f32::consts::TAU / 65536.0)
    }
    /// Nearest angle to `deg` degrees (wrapping).
    pub fn from_degrees(deg: f32) -> Self {
        Angle(((deg as f64 / 360.0 * 65536.0).round() as i64).rem_euclid(65536) as u16)
    }
    /// `BR_ANGLE_DEG(deg)` exactly as the C macro computes it (`deg * 182`, truncated).
    pub fn br_angle_deg(deg: i32) -> Self {
        Angle(deg.wrapping_mul(182) as u16)
    }
    /// Nearest angle to `rad` radians (wrapping).
    pub fn from_radians(rad: f32) -> Self {
        Self::from_degrees(rad.to_degrees())
    }
}

/// A 3-component `f32` vector.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vec3 {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

impl Vec3 {
    pub const ZERO: Vec3 = Vec3::new(0.0, 0.0, 0.0);
    pub const fn new(x: f32, y: f32, z: f32) -> Self {
        Vec3 { x, y, z }
    }
    pub fn dot(self, o: Vec3) -> f32 {
        self.x * o.x + self.y * o.y + self.z * o.z
    }
    pub fn cross(self, o: Vec3) -> Vec3 {
        Vec3::new(
            self.y * o.z - self.z * o.y,
            self.z * o.x - self.x * o.z,
            self.x * o.y - self.y * o.x,
        )
    }
    pub fn length(self) -> f32 {
        self.dot(self).sqrt()
    }
    /// Unit vector in the same direction (zero stays zero).
    pub fn normalized(self) -> Vec3 {
        let l = self.length();
        if l > 0.0 { self * (1.0 / l) } else { self }
    }
    pub fn to_array(self) -> [f32; 3] {
        [self.x, self.y, self.z]
    }
}

impl From<[f32; 3]> for Vec3 {
    fn from(a: [f32; 3]) -> Self {
        Vec3::new(a[0], a[1], a[2])
    }
}
impl Add for Vec3 {
    type Output = Vec3;
    fn add(self, o: Vec3) -> Vec3 {
        Vec3::new(self.x + o.x, self.y + o.y, self.z + o.z)
    }
}
impl Sub for Vec3 {
    type Output = Vec3;
    fn sub(self, o: Vec3) -> Vec3 {
        Vec3::new(self.x - o.x, self.y - o.y, self.z - o.z)
    }
}
impl Mul<f32> for Vec3 {
    type Output = Vec3;
    fn mul(self, s: f32) -> Vec3 {
        Vec3::new(self.x * s, self.y * s, self.z * s)
    }
}
impl Neg for Vec3 {
    type Output = Vec3;
    fn neg(self) -> Vec3 {
        Vec3::new(-self.x, -self.y, -self.z)
    }
}

/// A `br_vector3` as stored: three [`Fixed`]s.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct FixedVec3 {
    pub x: Fixed,
    pub y: Fixed,
    pub z: Fixed,
}

impl FixedVec3 {
    /// Byte size on disk.
    pub const SIZE: usize = 12;
    pub fn read(r: &mut ByteReader<'_>) -> Result<Self> {
        Ok(FixedVec3 {
            x: Fixed::read(r)?,
            y: Fixed::read(r)?,
            z: Fixed::read(r)?,
        })
    }
    pub fn write(&self, w: &mut ByteWriter) {
        for c in [self.x, self.y, self.z] {
            c.write(w);
        }
    }
    pub fn to_f32(&self) -> Vec3 {
        Vec3::new(self.x.to_f32(), self.y.to_f32(), self.z.to_f32())
    }
    pub fn from_f32(v: Vec3) -> Self {
        FixedVec3 {
            x: Fixed::from_f64_round(v.x as f64),
            y: Fixed::from_f64_round(v.y as f64),
            z: Fixed::from_f64_round(v.z as f64),
        }
    }
}

/// An affine transform in BRender's `br_matrix34` layout, as `f32`.
/// See the crate docs for the row-vector convention.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mat34 {
    pub m: [[f32; 3]; 4],
}

impl Default for Mat34 {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl Mat34 {
    pub const IDENTITY: Mat34 = Mat34 {
        m: [
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
            [0.0, 0.0, 0.0],
        ],
    };

    /// Translation by `t`.
    pub fn translation(t: Vec3) -> Self {
        let mut m = Self::IDENTITY;
        m.m[3] = t.to_array();
        m
    }
    /// Rotation about +Y by `a` radians (`BrMatrix34RotateY`).
    pub fn rotate_y(a: f32) -> Self {
        let (s, c) = a.sin_cos();
        Mat34 {
            m: [[c, 0.0, -s], [0.0, 1.0, 0.0], [s, 0.0, c], [0.0, 0.0, 0.0]],
        }
    }
    /// Rotation about +X by `a` radians (`BrMatrix34RotateX`).
    pub fn rotate_x(a: f32) -> Self {
        let (s, c) = a.sin_cos();
        Mat34 {
            m: [[1.0, 0.0, 0.0], [0.0, c, s], [0.0, -s, c], [0.0, 0.0, 0.0]],
        }
    }
    /// Rotation about +Z by `a` radians (`BrMatrix34RotateZ`).
    pub fn rotate_z(a: f32) -> Self {
        let (s, c) = a.sin_cos();
        Mat34 {
            m: [[c, s, 0.0], [-s, c, 0.0], [0.0, 0.0, 1.0], [0.0, 0.0, 0.0]],
        }
    }
    /// Uniform or non-uniform scale.
    pub fn scale(s: Vec3) -> Self {
        Mat34 {
            m: [
                [s.x, 0.0, 0.0],
                [0.0, s.y, 0.0],
                [0.0, 0.0, s.z],
                [0.0, 0.0, 0.0],
            ],
        }
    }
    /// Row `i` as a vector (rows 0..3: images of the X, Y, Z axes; row 3: translation).
    pub fn row(&self, i: usize) -> Vec3 {
        Vec3::from(self.m[i])
    }
    /// The translation row.
    pub fn translation_part(&self) -> Vec3 {
        self.row(3)
    }
    /// `p * M` for a point (includes translation).
    pub fn transform_point(&self, p: Vec3) -> Vec3 {
        self.transform_vector(p) + self.row(3)
    }
    /// `p * M` for a direction (no translation).
    pub fn transform_vector(&self, v: Vec3) -> Vec3 {
        self.row(0) * v.x + self.row(1) * v.y + self.row(2) * v.z
    }
    /// `self * o` (`BrMatrix34Mul(out, self, o)`): apply `self` first, then `o`.
    pub fn then(&self, o: &Mat34) -> Mat34 {
        let mut r = [[0.0f32; 3]; 4];
        for (i, row) in r.iter_mut().enumerate() {
            for (j, v) in row.iter_mut().enumerate() {
                *v = self.m[i][0] * o.m[0][j] + self.m[i][1] * o.m[1][j] + self.m[i][2] * o.m[2][j];
                if i == 3 {
                    *v += o.m[3][j];
                }
            }
        }
        Mat34 { m: r }
    }
    /// Determinant of the linear part.
    pub fn determinant(&self) -> f32 {
        let a = self.row(0);
        a.dot(self.row(1).cross(self.row(2)))
    }
    /// Affine inverse (`BrMatrix34Inverse`); `None` if singular.
    pub fn inverse(&self) -> Option<Mat34> {
        let det = self.determinant();
        if !det.is_finite() || det.abs() < 1e-12 {
            return None;
        }
        let m = &self.m;
        let inv_det = 1.0 / det;
        let mut r = [[0.0f32; 3]; 4];
        // inverse of the 3x3 linear part (adjugate / det)
        for (i, row) in r.iter_mut().take(3).enumerate() {
            for (j, v) in row.iter_mut().enumerate() {
                let (i1, i2) = ((j + 1) % 3, (j + 2) % 3);
                let (j1, j2) = ((i + 1) % 3, (i + 2) % 3);
                *v = (m[i1][j1] * m[i2][j2] - m[i1][j2] * m[i2][j1]) * inv_det;
            }
        }
        let lin = Mat34 {
            m: [r[0], r[1], r[2], [0.0; 3]],
        };
        let t = -lin.transform_vector(self.row(3));
        r[3] = t.to_array();
        Some(Mat34 { m: r })
    }
}

/// A `br_matrix34` as stored: 4 rows × 3 columns of [`Fixed`], row-major (48 bytes).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct FixedMat34 {
    pub m: [[Fixed; 3]; 4],
}

impl FixedMat34 {
    /// Byte size on disk.
    pub const SIZE: usize = 48;
    pub const IDENTITY: FixedMat34 = FixedMat34 {
        m: [
            [Fixed::ONE, Fixed::ZERO, Fixed::ZERO],
            [Fixed::ZERO, Fixed::ONE, Fixed::ZERO],
            [Fixed::ZERO, Fixed::ZERO, Fixed::ONE],
            [Fixed::ZERO, Fixed::ZERO, Fixed::ZERO],
        ],
    };
    pub fn read(r: &mut ByteReader<'_>) -> Result<Self> {
        let mut m = [[Fixed::ZERO; 3]; 4];
        for row in &mut m {
            for v in row.iter_mut() {
                *v = Fixed::read(r)?;
            }
        }
        Ok(FixedMat34 { m })
    }
    pub fn write(&self, w: &mut ByteWriter) {
        for row in &self.m {
            for v in row {
                v.write(w);
            }
        }
    }
    pub fn to_f32(&self) -> Mat34 {
        Mat34 {
            m: self.m.map(|row| row.map(Fixed::to_f32)),
        }
    }
    /// Nearest fixed-point matrix.
    pub fn from_f32(m: &Mat34) -> Self {
        FixedMat34 {
            m: m.m.map(|row| row.map(|v| Fixed::from_f64_round(v as f64))),
        }
    }
    /// The translation row (e.g. a camera's position: `BKGD::FSetCamera` reads `m[3]`).
    pub fn translation(&self) -> FixedVec3 {
        let [x, y, z] = self.m[3];
        FixedVec3 { x, y, z }
    }
}

/// A 2D affine transform in `br_matrix23` layout (3 rows × 2 columns; row 2 is the
/// translation), as `f32`. Used for texture transforms (`TXXF`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mat23 {
    pub m: [[f32; 2]; 3],
}

impl Default for Mat23 {
    fn default() -> Self {
        Mat23 {
            m: [[1.0, 0.0], [0.0, 1.0], [0.0, 0.0]],
        }
    }
}

impl Mat23 {
    /// `(u, v) * M`.
    pub fn transform_point(&self, p: [f32; 2]) -> [f32; 2] {
        let m = &self.m;
        [
            p[0] * m[0][0] + p[1] * m[1][0] + m[2][0],
            p[0] * m[0][1] + p[1] * m[1][1] + m[2][1],
        ]
    }
}

/// A `br_matrix23` as stored: 3 rows × 2 columns of [`Fixed`] (24 bytes).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct FixedMat23 {
    pub m: [[Fixed; 2]; 3],
}

impl FixedMat23 {
    /// Byte size on disk.
    pub const SIZE: usize = 24;
    pub fn read(r: &mut ByteReader<'_>) -> Result<Self> {
        let mut m = [[Fixed::ZERO; 2]; 3];
        for row in &mut m {
            for v in row.iter_mut() {
                *v = Fixed::read(r)?;
            }
        }
        Ok(FixedMat23 { m })
    }
    pub fn write(&self, w: &mut ByteWriter) {
        for row in &self.m {
            for v in row {
                v.write(w);
            }
        }
    }
    pub fn to_f32(&self) -> Mat23 {
        Mat23 {
            m: self.m.map(|row| row.map(Fixed::to_f32)),
        }
    }
    pub fn from_f32(m: &Mat23) -> Self {
        FixedMat23 {
            m: m.m.map(|row| row.map(|v| Fixed::from_f64_round(v as f64))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mm_core::ByteOrder;
    use proptest::prelude::*;

    fn close(a: Vec3, b: Vec3) -> bool {
        (a - b).length() < 1e-3
    }

    #[test]
    fn fixed_basics() {
        assert_eq!(Fixed::ONE.to_f32(), 1.0);
        assert_eq!(Fixed(0x0001_8000).to_f32(), 1.5);
        assert_eq!(Fixed(-0x8000).to_int(), -1);
        assert_eq!(Fixed::from_f32(-1.5), Fixed(-0x18000));
        assert_eq!(Fixed::from_int(3).mul(Fixed(0x8000)), Fixed(0x18000));
        assert_eq!(Fixed::ONE.checked_div(Fixed::ZERO), None);
        assert_eq!(
            Fixed::from_int(3).checked_div(Fixed::from_int(2)),
            Some(Fixed(0x18000))
        );
    }

    #[test]
    fn angles() {
        assert_eq!(Angle(0x4000).to_degrees(), 90.0);
        assert_eq!(Angle::from_degrees(-90.0), Angle(0xC000));
        assert_eq!(Angle::br_angle_deg(45), Angle(8190));
    }

    #[test]
    fn matrix_inverse_and_compose() {
        let m = Mat34::rotate_y(0.7)
            .then(&Mat34::rotate_x(-0.3))
            .then(&Mat34::translation(Vec3::new(1.0, 2.0, 3.0)));
        let inv = m.inverse().unwrap();
        let p = Vec3::new(4.0, -5.0, 6.0);
        assert!(close(inv.transform_point(m.transform_point(p)), p));
        let id = m.then(&inv);
        for i in 0..4 {
            assert!(close(id.row(i), Mat34::IDENTITY.row(i)));
        }
        assert!(Mat34::scale(Vec3::new(1.0, 0.0, 1.0)).inverse().is_none());
    }

    #[test]
    fn rotate_y_matches_brender() {
        // BrMatrix34RotateY: +90° maps +Z to +X (row-vector convention).
        let m = Mat34::rotate_y(std::f32::consts::FRAC_PI_2);
        assert!(close(
            m.transform_vector(Vec3::new(0.0, 0.0, 1.0)),
            Vec3::new(1.0, 0.0, 0.0)
        ));
    }

    proptest! {
        #[test]
        fn mat34_roundtrip(vals in proptest::collection::vec(any::<i32>(), 12), be in any::<bool>()) {
            let order = if be { ByteOrder::Big } else { ByteOrder::Little };
            let mut m = FixedMat34::default();
            for (i, v) in vals.iter().enumerate() {
                m.m[i / 3][i % 3] = Fixed(*v);
            }
            let mut w = ByteWriter::new(order);
            m.write(&mut w);
            let bytes = w.into_vec();
            prop_assert_eq!(bytes.len(), FixedMat34::SIZE);
            let mut r = ByteReader::new(&bytes, order);
            prop_assert_eq!(FixedMat34::read(&mut r).unwrap(), m);
        }

        #[test]
        fn fixed_float_roundtrip(v in any::<i32>()) {
            prop_assert_eq!(Fixed::from_f64_round(Fixed(v).to_f64()), Fixed(v));
        }
    }
}
