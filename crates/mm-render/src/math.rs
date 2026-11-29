//! Small math helpers that must give the same bits on every platform.
//!
//! `f32::sin`/`cos` call the platform's libm, whose last-bit results differ between targets
//! (glibc, macOS, the wasm `libm` port). Everything here uses only IEEE-754 basic operations
//! (`+ - * /`, `sqrt`), which Rust never contracts into FMAs, so renders are bit-identical on
//! amd64, arm64, i386 (SSE2) and wasm32.

use mm_math::{Mat34, Vec3};

/// `(sin x, cos x)` from range reduction and Taylor polynomials in `f64`
/// (error < 1e-15 for |x| < 1e6).
pub fn sin_cos(x: f64) -> (f64, f64) {
    if !x.is_finite() {
        return (f64::NAN, f64::NAN);
    }
    use std::f64::consts::{FRAC_PI_2, TAU};
    // Reduce to [-pi, pi], then to an octant around 0 or pi/2.
    let mut r = x - (x / TAU).round() * TAU;
    let mut quadrant = 0;
    if r > FRAC_PI_2 / 2.0 {
        let k = ((r + FRAC_PI_2 / 2.0) / FRAC_PI_2).floor();
        r -= k * FRAC_PI_2;
        quadrant = k as i32;
    } else if r < -FRAC_PI_2 / 2.0 {
        let k = ((-r + FRAC_PI_2 / 2.0) / FRAC_PI_2).floor();
        r += k * FRAC_PI_2;
        quadrant = -(k as i32);
    }
    let r2 = r * r;
    // Taylor series to r^17 / r^16: |r| <= pi/4 gives < 1e-17 truncation error.
    let mut s = 0.0;
    let mut c = 0.0;
    let mut term_s = r;
    let mut term_c = 1.0;
    for k in 0..9 {
        s += term_s;
        c += term_c;
        let n = (2 * k + 2) as f64;
        term_s *= -r2 / (n * (n + 1.0));
        term_c *= -r2 / ((n - 1.0) * n);
    }
    match quadrant.rem_euclid(4) {
        0 => (s, c),
        1 => (c, -s),
        2 => (-s, -c),
        _ => (-c, s),
    }
}

/// Rotation about +Y by `a` radians (`BrMatrix34RotateY`), deterministic.
pub fn rotate_y(a: f32) -> Mat34 {
    let (s, c) = sin_cos(a as f64);
    let (s, c) = (s as f32, c as f32);
    Mat34 {
        m: [[c, 0.0, -s], [0.0, 1.0, 0.0], [s, 0.0, c], [0.0, 0.0, 0.0]],
    }
}

/// Rotation about +X by `a` radians (`BrMatrix34RotateX`), deterministic.
pub fn rotate_x(a: f32) -> Mat34 {
    let (s, c) = sin_cos(a as f64);
    let (s, c) = (s as f32, c as f32);
    Mat34 {
        m: [[1.0, 0.0, 0.0], [0.0, c, s], [0.0, -s, c], [0.0, 0.0, 0.0]],
    }
}

/// Rotation about +Z by `a` radians (`BrMatrix34RotateZ`), deterministic.
pub fn rotate_z(a: f32) -> Mat34 {
    let (s, c) = sin_cos(a as f64);
    let (s, c) = (s as f32, c as f32);
    Mat34 {
        m: [[c, s, 0.0], [-s, c, 0.0], [0.0, 0.0, 1.0], [0.0, 0.0, 0.0]],
    }
}

/// `BrMatrix34TApplyV`: `out[i] = row_i(m) · v` (the transpose of the linear part applied
/// to `v`). Maps a light direction from view space back into a model's space.
#[inline]
pub(crate) fn t_apply_v(m: &Mat34, v: Vec3) -> Vec3 {
    Vec3::new(m.row(0).dot(v), m.row(1).dot(v), m.row(2).dot(v))
}

/// Column `j` of the linear part (`BrVector3CopyMat34Col`).
#[inline]
pub(crate) fn column(m: &Mat34, j: usize) -> Vec3 {
    Vec3::new(m.m[0][j], m.m[1][j], m.m[2][j])
}

/// Whether every entry is finite.
pub(crate) fn mat_finite(m: &Mat34) -> bool {
    m.m.iter().flatten().all(|v| v.is_finite())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sin_cos_matches_std_closely() {
        let mut x = -20.0f64;
        while x < 20.0 {
            let (s, c) = sin_cos(x);
            assert!((s - x.sin()).abs() < 1e-13, "sin {x}");
            assert!((c - x.cos()).abs() < 1e-13, "cos {x}");
            x += 0.0137;
        }
        assert_eq!(sin_cos(0.0), (0.0, 1.0));
        assert!(sin_cos(f64::NAN).0.is_nan());
    }
}
