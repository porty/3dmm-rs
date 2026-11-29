//! Bit-exact ports of the BRender 1.1 fixed-point angle and `br_matrix34` routines 3D
//! Movie Maker uses when it edits actors: `BrFixedSin`/`BrFixedCos` and `BrFixedATan2`
//! (`lib/fw/fixed386.asm`, table lookups with 8-bit linear interpolation),
//! `BrFixedMac3`, the `BrMatrix34*` functions of `lib/fw/matrix34.c`, and
//! `BrMatrix34ToEuler` (`lib/fw/angles.c`).
//!
//! 3DMM stores rotation matrices in its actor events (`aetRotF`, `aetRotH`) and the
//! camera's yaw in every placement (`BKGD::BraRotYCamera`), so an editor that writes the
//! same events must compute them with the same arithmetic. Matrices are `m[row][col]`,
//! the translation in row 3, as `br_matrix34`. Angles are BRender's `br_angle`: a
//! `u16` turn (0x10000 = 360°).

use crate::brfixed::{self, ONE};

/// A `br_matrix34` of 16.16 values: `m[row][col]`, translation in row 3.
pub type Mat = [[i32; 3]; 4];

/// The identity (`BrMatrix34Identity`).
pub const IDENTITY: Mat = [[ONE, 0, 0], [0, ONE, 0], [0, 0, ONE], [0, 0, 0]];

/// `sin_table` and `cos_table` of `fixed386.asm`: one full wave plus a quarter (the cosine
/// is the same table read 64 entries on), plus the entry the interpolation reads past
/// the end.
const SIN_TABLE: [u16; 322] = include!("brmatrix_sin.in");

/// `arctan_table` of `fixed386.asm`: `atan(i / 256)` for `i` in 0..=256, in `br_angle`s.
const ATAN_TABLE: [u16; 257] = include!("brmatrix_atan.in");

/// `INTERP_FUNCTION`: the high byte of `x` indexes the table, the low byte interpolates
/// to the next entry (`imul dx` on 16 bits, the middle 16 bits of the product kept). All
/// arithmetic is on 16-bit registers, so it wraps.
fn interp(table: &[u16], offset: usize, x: u16) -> u16 {
    let i = usize::from(x >> 8) + offset;
    let base = table[i];
    let delta = table[i + 1].wrapping_sub(base) as i16;
    let product = i32::from(x & 0xFF) * i32::from(delta);
    ((product >> 8) as u16).wrapping_add(base)
}

/// `BrFixedSin` (`BR_SIN`): the 1.15 table value, sign extended and doubled.
pub fn sin(a: u16) -> i32 {
    i32::from(interp(&SIN_TABLE, 0, a) as i16) * 2
}

/// `BrFixedCos` (`BR_COS`).
pub fn cos(a: u16) -> i32 {
    i32::from(interp(&SIN_TABLE, 64, a) as i16) * 2
}

/// `atan(small / large)` in `br_angle`s: `div` of `small << 32` by `large`, the top 16
/// bits of the 32-bit quotient, then the table (both arguments are magnitudes with
/// `small < large`, so the quotient fits).
fn atan_ratio(small: u32, large: u32) -> u16 {
    let q = ((u64::from(small) << 32) / u64::from(large)) as u32;
    interp(&ATAN_TABLE, 0, (q >> 16) as u16)
}

/// `BrFixedATan2(a, b)` (`BR_ATAN2`): the angle of the point whose "y" is `a` and "x" is
/// `b`, like `atan2(a, b)`, found by octant as the x86 code does.
pub fn atan2(a: i32, b: i32) -> u16 {
    // ecx = a, ebx = b in the original.
    let mag = |v: i32| v.unsigned_abs();
    if a == 0 {
        return if b < 0 { 0x8000 } else { 0 };
    }
    let (ua, ub) = (mag(a), mag(b));
    if a > 0 {
        if b >= 0 {
            match ub.cmp(&ua) {
                std::cmp::Ordering::Less => 0x4000u16.wrapping_sub(atan_ratio(ub, ua)),
                std::cmp::Ordering::Equal => 0x2000,
                std::cmp::Ordering::Greater => atan_ratio(ua, ub),
            }
        } else {
            match ub.cmp(&ua) {
                std::cmp::Ordering::Greater => 0x8000u16.wrapping_sub(atan_ratio(ua, ub)),
                std::cmp::Ordering::Equal => 0x6000,
                std::cmp::Ordering::Less => 0x4000u16.wrapping_add(atan_ratio(ub, ua)),
            }
        }
    } else if b > 0 {
        match ub.cmp(&ua) {
            std::cmp::Ordering::Greater => atan_ratio(ua, ub).wrapping_neg(),
            std::cmp::Ordering::Equal => 0xE000,
            std::cmp::Ordering::Less => 0xC000u16.wrapping_add(atan_ratio(ub, ua)),
        }
    } else {
        match ub.cmp(&ua) {
            std::cmp::Ordering::Less => 0xC000u16.wrapping_sub(atan_ratio(ub, ua)),
            std::cmp::Ordering::Equal => 0xA000,
            std::cmp::Ordering::Greater => 0x8000u16.wrapping_add(atan_ratio(ua, ub)),
        }
    }
}

/// `BrFixedMac3` (`BR_MAC3`): `a*b + c*d + e*f` summed in 64 bits, then bits 16..47.
pub fn mac3(a: i32, b: i32, c: i32, d: i32, e: i32, f: i32) -> i32 {
    let p = |x: i32, y: i32| i64::from(x) * i64::from(y);
    (p(a, b).wrapping_add(p(c, d)).wrapping_add(p(e, f)) >> 16) as i32
}

/// `BrMatrix34Mul(A, B, C)`: `A = B * C`.
pub fn mul(b: &Mat, c: &Mat) -> Mat {
    let mut a = [[0; 3]; 4];
    for (i, row) in a.iter_mut().enumerate() {
        for (j, v) in row.iter_mut().enumerate() {
            *v = mac3(b[i][0], c[0][j], b[i][1], c[1][j], b[i][2], c[2][j]);
            if i == 3 {
                *v = v.wrapping_add(c[3][j]);
            }
        }
    }
    a
}

/// `BrMatrix34RotateX`.
pub fn rotate_x(a: u16) -> Mat {
    let (s, c) = (sin(a), cos(a));
    [[ONE, 0, 0], [0, c, s], [0, s.wrapping_neg(), c], [0, 0, 0]]
}

/// `BrMatrix34RotateY`.
pub fn rotate_y(a: u16) -> Mat {
    let (s, c) = (sin(a), cos(a));
    [[c, 0, s.wrapping_neg()], [0, ONE, 0], [s, 0, c], [0, 0, 0]]
}

/// `BrMatrix34RotateZ`.
pub fn rotate_z(a: u16) -> Mat {
    let (s, c) = (sin(a), cos(a));
    [[c, s, 0], [s.wrapping_neg(), c, 0], [0, 0, ONE], [0, 0, 0]]
}

/// `BrMatrix34Scale`.
pub fn scale(x: i32, y: i32, z: i32) -> Mat {
    [[x, 0, 0], [0, y, 0], [0, 0, z], [0, 0, 0]]
}

/// `BrMatrix34PreRotateX(m, a)`: `m = RotX(a) * m`.
pub fn pre_rotate_x(m: &Mat, a: u16) -> Mat {
    mul(&rotate_x(a), m)
}

/// `BrMatrix34PreRotateY`.
pub fn pre_rotate_y(m: &Mat, a: u16) -> Mat {
    mul(&rotate_y(a), m)
}

/// `BrMatrix34PreRotateZ`.
pub fn pre_rotate_z(m: &Mat, a: u16) -> Mat {
    mul(&rotate_z(a), m)
}

/// `BrMatrix34PostRotateX(m, a)`: `m = m * RotX(a)`.
pub fn post_rotate_x(m: &Mat, a: u16) -> Mat {
    mul(m, &rotate_x(a))
}

/// `BrMatrix34PostRotateY`.
pub fn post_rotate_y(m: &Mat, a: u16) -> Mat {
    mul(m, &rotate_y(a))
}

/// `BrMatrix34PostRotateZ`.
pub fn post_rotate_z(m: &Mat, a: u16) -> Mat {
    mul(m, &rotate_z(a))
}

/// `BrMatrix34PostScale`.
pub fn post_scale(m: &Mat, x: i32, y: i32, z: i32) -> Mat {
    mul(m, &scale(x, y, z))
}

/// The `(a, b, c)` angles of `BrMatrix34ToEuler` with the order `BR_EULER_YXY_R` (the
/// only order 3DMM uses: `BKGD::_FSetCamera` takes the camera's yaw as `a + c`).
pub fn to_euler_yxy_r(m: &Mat) -> (u16, u16, u16) {
    // OrderAxes[YXY_R] = {1, 0, 2}; repeating, odd parity, rotating frame.
    let (a0, a1, a2) = (1, 0, 2);
    let sy = brfixed::length2(m[a1][a0], m[a2][a0]);
    let (ex, ey, ez);
    if sy > brfixed::mul(16, 1) {
        ex = atan2(m[a1][a0], m[a2][a0]);
        ey = atan2(sy, m[a0][a0]);
        ez = atan2(m[a0][a1], m[a0][a2].wrapping_neg());
    } else {
        ex = atan2(m[a2][a1].wrapping_neg(), m[a1][a1]);
        ey = atan2(sy, m[a0][a0]);
        ez = 0;
    }
    // Parity: negate; rotating frame: swap the first and last.
    let (ex, ey, ez) = (ex.wrapping_neg(), ey.wrapping_neg(), ez.wrapping_neg());
    (ez, ey, ex)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sin_and_cos_follow_the_table() {
        assert_eq!(sin(0), 0);
        // 90 degrees: the table's 0x7FFF, doubled.
        assert_eq!(sin(0x4000), 0xFFFE);
        assert_eq!(cos(0), 0xFFFE);
        assert_eq!(cos(0x4000), 0);
        assert_eq!(sin(0x8000), 0);
        assert_eq!(sin(0xC000), -0xFFFE);
        // Halfway between entries 0 and 1: 0x324 / 2.
        assert_eq!(sin(0x80), (0x324 >> 1) * 2);
        // Negative deltas interpolate downwards (sign of the 16-bit delta).
        assert!(sin(0x4080) < sin(0x4000));
    }

    #[test]
    fn atan2_octants() {
        // BrFixedATan2(a, b) is atan2(a, b): "y" first.
        assert_eq!(atan2(ONE, 0), 0x4000);
        assert_eq!(atan2(0, ONE), 0);
        assert_eq!(atan2(0, -ONE), 0x8000);
        assert_eq!(atan2(-ONE, 0), 0xC000);
        assert_eq!(atan2(ONE, ONE), 0x2000);
        assert_eq!(atan2(ONE, -ONE), 0x6000);
        assert_eq!(atan2(-ONE, -ONE), 0xA000);
        assert_eq!(atan2(-ONE, ONE), 0xE000);
        let deg = |a: u16| f64::from(a) * 360.0 / 65536.0;
        for (y, x) in [
            (1.0f64, 3.0f64),
            (3.0, 1.0),
            (2.0, -5.0),
            (-4.0, -1.0),
            (-1.0, 7.0),
        ] {
            let a = atan2((y * 65536.0) as i32, (x * 65536.0) as i32);
            let want = y.atan2(x).to_degrees().rem_euclid(360.0);
            assert!(
                (deg(a) - want).abs() < 0.05,
                "{y} {x}: {} vs {want}",
                deg(a)
            );
        }
    }

    #[test]
    fn matrices() {
        assert_eq!(mul(&IDENTITY, &IDENTITY), IDENTITY);
        let r = rotate_y(0x4000);
        assert_eq!(r, [[0, 0, -0xFFFE], [0, ONE, 0], [0xFFFE, 0, 0], [0, 0, 0]]);
        // PostRotate is m * R, PreRotate is R * m.
        let m = post_rotate_x(&rotate_y(0x1000), 0x0800);
        assert_eq!(m, mul(&rotate_y(0x1000), &rotate_x(0x0800)));
        assert_eq!(
            pre_rotate_x(&rotate_y(0x1000), 0x0800),
            mul(&rotate_x(0x0800), &rotate_y(0x1000))
        );
        // The translation row adds C's.
        let mut t = IDENTITY;
        t[3] = [5, 6, 7];
        assert_eq!(mul(&IDENTITY, &t)[3], [5, 6, 7]);
        // mac3 keeps bits 16..47 of the 64-bit sum (an arithmetic shift).
        assert_eq!(mac3(-1, 1, 0, 0, 0, 0), -1);
        assert_eq!(
            mac3(1 << 30, 4, 1 << 30, 4, 0, 0),
            (1i64 << 33 >> 16) as i32
        );
    }

    #[test]
    fn camera_yaw_from_euler() {
        // A pure yaw comes back as a + c.
        for a in [0u16, 0x1234, 0x4000, 0x9000, 0xF000] {
            let (ea, _, ec) = to_euler_yxy_r(&rotate_y(a));
            let got = ea.wrapping_add(ec);
            assert!(
                got.wrapping_sub(a) < 8 || a.wrapping_sub(got) < 8,
                "{a:#x}: {got:#x}"
            );
        }
    }
}
