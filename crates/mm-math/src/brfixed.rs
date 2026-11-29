//! Bit-exact ports of BRender 1.1's x86 fixed-point routines (`lib/fw/fixed386.asm`) and
//! 3D Movie Maker's `BrsDiv` (`BREN/INC/BREN.H`), on raw 16.16 values.
//!
//! 3DMM's editing code computes route distances with `BR_LENGTH3` (`BrFixedLength3`: the
//! 64-bit sum of squares, then the integer square root `_Sqrt64`) and divides with
//! `BrsDiv`. Saved routes hold the results, so a reimplementation must produce the same
//! bits, not merely close values. Each function here follows the instruction sequence of
//! the original, including its 32-bit register widths: `_Sqrt64` shifts its remainder
//! through a 32-bit register, so once the root passes about 2^29 (a length of 8192 world
//! units, far beyond any 3DMM scene) it returns what the x86 code returns rather than the
//! true square root.
//!
//! Where the original executes `idiv` with a quotient that does not fit in 32 bits, or
//! divides by zero, the processor faults (`#DE`) and 3DMM would crash. Those cases
//! saturate here (to `i32::MAX` or `i32::MIN` by the sign of the true quotient; `0 / 0`
//! gives `i32::MAX`) so that nothing panics. Everything else is exact.

/// `BR_SCALAR_MAX`.
pub const SCALAR_MAX: i32 = i32::MAX;
/// `BR_SCALAR_MIN`.
pub const SCALAR_MIN: i32 = i32::MIN;
/// `rOne` / `BR_ONE_LS`.
pub const ONE: i32 = 0x1_0000;
/// 3DMM's `rDivMin`: the smallest scalar for which `BrsRcp` does not overflow.
pub const DIV_MIN: i32 = 3;

/// `idiv r/m32` on the 64-bit dividend `n`: truncation toward zero, saturating where x86
/// would fault.
fn idiv(n: i64, d: i32) -> i32 {
    if d == 0 {
        return if n >= 0 { SCALAR_MAX } else { SCALAR_MIN };
    }
    // i64::MIN / -1 is impossible here: |n| < 2^63 for every caller.
    let q = n / i64::from(d);
    q.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

/// `BrFixedAbs` (and `BR_ABS`): `i32::MIN` stays `i32::MIN`, as `neg` leaves it.
pub const fn abs(a: i32) -> i32 {
    if a < 0 { a.wrapping_neg() } else { a }
}

/// `BrFixedMul` (`BR_MUL`, `BrsMul`): `imul` then `shrd eax, edx, 16`, i.e. bits 16..47 of
/// the 64-bit product (rounds toward negative infinity, wraps on overflow).
pub const fn mul(a: i32, b: i32) -> i32 {
    ((a as i64 * b as i64) >> 16) as i32
}

/// `BrFixedSqr` (`BR_SQR`).
pub const fn sqr(a: i32) -> i32 {
    mul(a, a)
}

/// `BrFixedSqr2`: `a² + b²`, summed in 64 bits before the shift.
pub fn sqr2(a: i32, b: i32) -> i32 {
    (sum_squares(&[a, b]) >> 16) as i32
}

/// `BrFixedSqr3`: `a² + b² + c²`, summed in 64 bits before the shift.
pub fn sqr3(a: i32, b: i32, c: i32) -> i32 {
    (sum_squares(&[a, b, c]) >> 16) as i32
}

/// `BrFixedDiv` (`BR_DIV`): `(a << 16) / b` with `idiv` (truncation toward zero).
pub fn div(a: i32, b: i32) -> i32 {
    idiv(i64::from(a) << 16, b)
}

/// `BrFixedDivR` (`BR_DIVR`): like [`div`], but the low 16 bits of a negative dividend
/// are filled with ones (`cdq`/`shrd`), which moves negative results toward zero.
pub fn div_r(a: i32, b: i32) -> i32 {
    let fill = if a < 0 { 0xFFFF } else { 0 };
    idiv((i64::from(a) << 16) | fill, b)
}

/// `BrFixedMulDiv` (`BR_MULDIV`): `a * b / c` with a 64-bit intermediate.
pub fn mul_div(a: i32, b: i32, c: i32) -> i32 {
    idiv(i64::from(a) * i64::from(b), c)
}

/// `BrFixedRcp` (`BR_RCP`, `BrsRcp`): `2^32 / a`.
pub fn rcp(a: i32) -> i32 {
    idiv(1i64 << 32, a)
}

/// `_Sqrt64`: the integer square root of the unsigned 64-bit value `hi:lo`, computed two
/// bits at a time exactly as the x86 routine does, with its 32-bit registers (`esi` the
/// remainder, `eax` the estimate, `edx` twice the estimate).
pub fn sqrt64(mut hi: u32, mut lo: u32) -> u32 {
    let mut err: u32 = 0; // esi
    let mut est: u32 = 0; // eax
    let mut est2: u32 = 0; // edx
    let mut step = |src: &mut u32| {
        // shld esi, src, 2 ; shl src, 2
        err = (err << 2) | (*src >> 30);
        *src <<= 2;
        // add eax, eax ; add edx, edx
        est = est.wrapping_add(est);
        est2 = est2.wrapping_add(est2);
        // cmp edx, esi ; jnc next  (skip unless edx < esi)
        if est2 < err {
            // sbb esi, edx (carry set) ; inc eax ; add edx, 2
            err = err.wrapping_sub(est2).wrapping_sub(1);
            est = est.wrapping_add(1);
            est2 = est2.wrapping_add(2);
        }
    };
    for _ in 0..16 {
        step(&mut hi);
    }
    for _ in 0..16 {
        step(&mut lo);
    }
    est
}

/// The unsigned 64-bit sum of the signed 64-bit squares (`imul` + `add`/`adc`). Each
/// square is at most 2^62, so four of them cannot overflow.
fn sum_squares(v: &[i32]) -> u64 {
    v.iter()
        .map(|&x| (i64::from(x) * i64::from(x)) as u64)
        .fold(0u64, u64::wrapping_add)
}

fn sqrt_of_sum(v: &[i32]) -> i32 {
    let s = sum_squares(v);
    sqrt64((s >> 32) as u32, s as u32) as i32
}

/// `BrFixedLength2` (`BR_LENGTH2`): `sqrt(a² + b²)`.
pub fn length2(a: i32, b: i32) -> i32 {
    sqrt_of_sum(&[a, b])
}

/// `BrFixedLength3` (`BR_LENGTH3`): `sqrt(a² + b² + c²)`, the distance 3DMM stores in
/// route nodes (`RPT.dwr`).
pub fn length3(a: i32, b: i32, c: i32) -> i32 {
    sqrt_of_sum(&[a, b, c])
}

/// `BrFixedLength4` (`BR_LENGTH4`).
pub fn length4(a: i32, b: i32, c: i32, d: i32) -> i32 {
    sqrt_of_sum(&[a, b, c, d])
}

/// 3DMM's `BrsDiv` (`BREN/INC/BREN.H`), the "safety net" division used by the actor and
/// movie code instead of `BR_DIV` where the quotient may overflow.
///
/// `LwAbs` is the signed absolute value (so `|i32::MIN|` compares as negative), and the
/// overflow test multiplies the integer parts of `|r1|` and `|1/r2|` as unsigned longs.
pub fn brs_div(r1: i32, r2: i32) -> i32 {
    if !(-ONE..ONE).contains(&r2) || abs(r1) < abs(r2) {
        return div(r1, r2);
    }
    let same_sign = (r1 > 0) == (r2 > 0);
    if abs(r2) < DIV_MIN {
        return if same_sign { SCALAR_MAX } else { SCALAR_MIN };
    }
    let r_rcp = rcp(r2);
    let t = ((abs(r1) as u32) >> 16).wrapping_mul((abs(r_rcp) as u32) >> 16);
    if t < 65536 {
        return mul(r1, r_rcp);
    }
    if same_sign { SCALAR_MAX } else { SCALAR_MIN }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn isqrt(v: u64) -> u64 {
        let v = u128::from(v);
        let mut r = (v as f64).sqrt() as u128;
        while r * r > v {
            r -= 1;
        }
        while (r + 1) * (r + 1) <= v {
            r += 1;
        }
        r as u64
    }

    #[test]
    fn basics() {
        assert_eq!(mul(2 * ONE, 3 * ONE), 6 * ONE);
        assert_eq!(mul(-1, 1), -1);
        assert_eq!(div(6 * ONE, 3 * ONE), 2 * ONE);
        assert_eq!(div(-ONE, 3 * ONE), -21845);
        assert_eq!(div_r(-ONE, 3 * ONE), -21845);
        assert_eq!(div_r(-1, 2 * ONE), 0);
        assert_eq!(div(-1, 2 * ONE), 0);
        assert_eq!(div(-3, 2), -98304);
        assert_eq!(div_r(-3, 2), -65536); // (-196608 | 0xFFFF) / 2 = -131073 / 2
        assert_eq!(rcp(4 * ONE), ONE / 4);
        assert_eq!(rcp(2), SCALAR_MAX); // x86 would fault
        assert_eq!(rcp(-2), i32::MIN);
        assert_eq!(mul_div(3 * ONE, 4 * ONE, 2 * ONE), 6 * ONE);
        assert_eq!(length3(3 * ONE, 4 * ONE, 0), 5 * ONE);
        assert_eq!(length3(ONE, ONE, ONE), 113511); // sqrt(3) = 1.7320...
        assert_eq!(length2(-3 * ONE, 4 * ONE), 5 * ONE);
        assert_eq!(length4(ONE, ONE, ONE, ONE), 2 * ONE);
        assert_eq!(sqr3(ONE, 2 * ONE, 2 * ONE), 9 * ONE);
        assert_eq!(brs_div(6 * ONE, 3 * ONE), 2 * ONE);
        assert_eq!(brs_div(ONE, ONE / 2), 2 * ONE);
        assert_eq!(brs_div(100 * ONE, 2), SCALAR_MAX);
        assert_eq!(brs_div(-100 * ONE, 2), SCALAR_MIN);
        assert_eq!(brs_div(20000 * ONE, ONE / 4), SCALAR_MAX);
        assert_eq!(brs_div(0, 0), SCALAR_MAX); // (0 > 0) == (0 > 0)
    }

    #[test]
    fn sqrt64_matches_isqrt_where_the_registers_suffice_and_not_beyond() {
        for v in [
            0u64,
            1,
            2,
            3,
            4,
            15,
            16,
            17,
            1 << 32,
            (1 << 40) + 12345,
            (1 << 56) - 1,
        ] {
            assert_eq!(
                u64::from(sqrt64((v >> 32) as u32, v as u32)),
                isqrt(v),
                "{v}"
            );
        }
        // The largest sums 3DMM can form overflow the 32-bit remainder: the x86 result,
        // not the true root.
        let v = u64::MAX;
        assert_ne!(u64::from(sqrt64((v >> 32) as u32, v as u32)), isqrt(v));
    }

    proptest! {
        #[test]
        fn never_panics(a: i32, b: i32, c: i32) {
            let _ = (div(a, b), div_r(a, b), mul_div(a, b, c), rcp(a), brs_div(a, b));
            let _ = (length3(a, b, c), sqr3(a, b, c), sqr2(a, b), length4(a, b, c, a));
        }

        #[test]
        fn sqrt64_is_isqrt_below_2_56(v in 0u64..(1u64 << 56)) {
            prop_assert_eq!(u64::from(sqrt64((v >> 32) as u32, v as u32)), isqrt(v));
        }

        #[test]
        fn length3_is_floor_of_true_length(a in -(1i32 << 28)..(1 << 28),
                                           b in -(1i32 << 28)..(1 << 28),
                                           c in -(1i32 << 28)..(1 << 28)) {
            let s = (i64::from(a).pow(2) + i64::from(b).pow(2) + i64::from(c).pow(2)) as u64;
            prop_assert_eq!(length3(a, b, c) as u64, isqrt(s));
        }

        #[test]
        fn div_is_truncating_division(a: i32, b in 1i32..i32::MAX) {
            let q = (i64::from(a) << 16) / i64::from(b);
            if let Ok(q) = i32::try_from(q) {
                prop_assert_eq!(div(a, b), q);
                prop_assert_eq!(div(a, -b), -q);
            }
        }
    }
}
