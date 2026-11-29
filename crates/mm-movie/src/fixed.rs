//! BRender 16.16 fixed-point scalars (`BRS`, `br_scalar` in 3DMM's fixed-point build).
//!
//! Route distances, step sizes and positions are kept in fixed point during playback so
//! that an actor reaches exactly the same route location in exactly the same frame as in
//! 3DMM (the original relies on exact comparisons such as `dwrT <= dwrStep`). The
//! arithmetic follows BRender 1.1's x86 implementation (`INC/G386IFIX.H`):
//! `BrFixedMul` is `imul` + `shrd 16` (floor), `BrFixedDiv` is `(a << 16) / b` with `idiv`
//! (truncation toward zero), and 3DMM's own `BrsDiv` safety net (`BREN/INC/BREN.H`).
//! Everything wraps or saturates instead of panicking.

/// A 16.16 fixed-point scalar.
pub type Brs = i32;

/// `BR_LENGTH3`, as the editing code measures route distances.
pub use mm_math::brfixed::length3;

/// `rOne`.
pub const ONE: Brs = 0x1_0000;
/// `BR_SCALAR_MAX`.
pub const MAX: Brs = i32::MAX;
/// `BR_SCALAR_MIN`.
pub const MIN: Brs = i32::MIN;
/// `rDivMin`: smallest scalar for which `BrsRcp` does not overflow.
const DIV_MIN: i32 = 3;

/// `BrFixedMul`: `(a * b) >> 16`, arithmetic (rounds toward negative infinity).
pub fn mul(a: Brs, b: Brs) -> Brs {
    ((i64::from(a) * i64::from(b)) >> 16) as i32
}

/// `BrFixedDiv`: `(a << 16) / b`, truncating toward zero. Division by zero saturates (the
/// x86 original would fault).
pub fn div_raw(a: Brs, b: Brs) -> Brs {
    if b == 0 {
        return if a >= 0 { MAX } else { MIN };
    }
    let q = (i64::from(a) << 16) / i64::from(b);
    q as i32
}

/// `BrFixedRcp`: `1 / a`.
pub fn rcp(a: Brs) -> Brs {
    if a == 0 {
        return MAX;
    }
    ((1i64 << 32) / i64::from(a)) as i32
}

/// 3DMM's `BrsDiv`, which avoids overflow on large quotients.
pub fn div(r1: Brs, r2: Brs) -> Brs {
    let abs = |v: i32| v.unsigned_abs();
    if !(-ONE..ONE).contains(&r2) || abs(r1) < abs(r2) {
        return div_raw(r1, r2);
    }
    let same_sign = (r1 > 0) == (r2 > 0);
    if abs(r2) < DIV_MIN as u32 {
        return if same_sign { MAX } else { MIN };
    }
    let r = rcp(r2);
    let t = u64::from(abs(r1) >> 16) * u64::from(abs(r) >> 16);
    if t < 65536 {
        return mul(r1, r);
    }
    if same_sign { MAX } else { MIN }
}

/// `BrsHalf`.
pub fn half(r: Brs) -> Brs {
    r >> 1
}

/// `BrsAbsMax3`: the largest absolute value.
pub fn abs_max3(a: Brs, b: Brs, c: Brs) -> Brs {
    let m = a.unsigned_abs().max(b.unsigned_abs()).max(c.unsigned_abs());
    m.min(i32::MAX as u32) as i32
}

/// To float.
pub fn to_f32(r: Brs) -> f32 {
    r as f32 / 65536.0
}

/// From float (nearest, saturating).
pub fn from_f32(f: f32) -> Brs {
    let v = (f as f64 * 65536.0).round();
    if v.is_nan() {
        0
    } else {
        v.clamp(i32::MIN as f64, i32::MAX as f64) as i32
    }
}

/// A `br_angle` (`0x10000` = a full turn) in radians.
pub fn angle_to_radians(a: u16) -> f32 {
    a as f32 * (std::f32::consts::TAU / 65536.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn basics() {
        assert_eq!(mul(ONE * 2, ONE * 3), ONE * 6);
        assert_eq!(mul(-1, 1), -1); // floor
        assert_eq!(div(ONE * 6, ONE * 3), ONE * 2);
        assert_eq!(div(ONE, ONE * 4), ONE / 4);
        assert_eq!(div_raw(-ONE, 3 * ONE), -21845); // truncation toward zero
        assert_eq!(div(ONE * 100, 2), MAX);
        assert_eq!(half(-3), -2);
    }

    proptest! {
        #[test]
        fn never_panics(a: i32, b: i32) {
            let _ = mul(a, b);
            let _ = div(a, b);
            let _ = div_raw(a, b);
            let _ = rcp(a);
            let _ = abs_max3(a, b, i32::MIN);
            let _ = from_f32(f32::from_bits(a as u32));
        }

        #[test]
        fn div_matches_float_when_small(a in -1000i32..1000, b in 1i32..1000) {
            let q = div(a * ONE, b * ONE);
            let f = a as f64 / b as f64;
            prop_assert!((to_f32(q) as f64 - f).abs() < 1e-3);
        }
    }
}
