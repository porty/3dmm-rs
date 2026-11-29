//! Math helpers on top of [`mm_math`].
//!
//! BRender (and so 3DMM) uses row vectors: a point `p` is transformed as
//! `p' = [x y z 1] · M`, where `M` is a `br_matrix34` (`m[4][3]`): rows 0–2
//! hold the linear part and row 3 the translation. Composition "first A,
//! then B" is `A.then(&B)` (`BrMatrix34Mul(&out, &a, &b)`).

pub use mm_math::{Fixed, FixedMat23, FixedMat34, FixedVec3, Mat23, Mat34, Vec3};

/// Whether every element of `m` is finite.
pub fn is_finite(m: &Mat34) -> bool {
    m.m.iter().flatten().all(|v| v.is_finite())
}

/// `m` as a column-major 4×4 matrix for column-vector APIs (glTF, OpenGL).
pub fn to_column_major_4x4(m: &Mat34) -> [f32; 16] {
    let m = &m.m;
    [
        m[0][0], m[0][1], m[0][2], 0.0, //
        m[1][0], m[1][1], m[1][2], 0.0, //
        m[2][0], m[2][1], m[2][2], 0.0, //
        m[3][0], m[3][1], m[3][2], 1.0,
    ]
}
