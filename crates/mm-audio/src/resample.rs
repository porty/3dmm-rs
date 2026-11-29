//! Band-limited interpolation of a sound at fractional positions.
//!
//! A [`Kernel`] is a table of windowed-sinc filters (Blackman window, [`TAPS`] taps,
//! [`PHASES`] fractional phases). Evaluating a sound at source position `x` sums the
//! [`TAPS`] samples around it, so a voice can start, loop and be sought anywhere with
//! the same result: every output sample is a pure function of its time. The table is
//! computed with the pure-Rust `libm` (not the platform's, whose last bits differ), and
//! the filtering is `f32` in a fixed order, so the output is the same on every platform.

/// Filter length (samples of the source around a position).
pub const TAPS: usize = 16;
/// Fractional positions in the table.
pub const PHASES: usize = 512;

/// The filter table for one source-to-output rate ratio.
#[derive(Clone)]
pub struct Kernel {
    /// `PHASES + 1` rows of `TAPS` coefficients (the extra row is phase 1.0).
    table: Vec<[f32; TAPS]>,
}

fn sinc(x: f64) -> f64 {
    if x.abs() < 1e-12 {
        1.0
    } else {
        let px = std::f64::consts::PI * x;
        libm::sin(px) / px
    }
}

impl Kernel {
    /// A kernel for resampling from `src_rate` to `out_rate`: the cutoff is 0.95 of the
    /// lower Nyquist frequency.
    pub fn new(src_rate: u32, out_rate: u32) -> Kernel {
        let ratio = if src_rate == 0 {
            1.0
        } else {
            (f64::from(out_rate) / f64::from(src_rate)).min(1.0)
        };
        let fc = 0.95 * ratio;
        let half = (TAPS / 2) as f64;
        let table = (0..=PHASES)
            .map(|p| {
                let frac = p as f64 / PHASES as f64;
                let mut row = [0f32; TAPS];
                let mut sum = 0.0;
                let mut v = [0f64; TAPS];
                for (k, c) in v.iter_mut().enumerate() {
                    // Tap k is source sample floor(x) - TAPS/2 + 1 + k.
                    let t = k as f64 - (half - 1.0) - frac;
                    let w = t / half;
                    let window = if w.abs() >= 1.0 {
                        0.0
                    } else {
                        let a = std::f64::consts::PI * (w + 1.0);
                        0.42 - 0.5 * libm::cos(a) + 0.08 * libm::cos(2.0 * a)
                    };
                    *c = fc * sinc(fc * t) * window;
                    sum += *c;
                }
                // Unity gain at DC.
                for (r, c) in row.iter_mut().zip(v) {
                    *r = if sum.abs() > 1e-9 {
                        (c / sum) as f32
                    } else {
                        0.0
                    };
                }
                row
            })
            .collect();
        Kernel { table }
    }

    /// The sound `s` at source position `x` (in samples). Samples outside `s` are 0,
    /// or, if `looping`, taken modulo its length.
    #[inline]
    pub fn sample(&self, s: &[f32], x: f64, looping: bool) -> f32 {
        let n = s.len();
        if n == 0 {
            return 0.0;
        }
        let i = x.floor();
        let frac = x - i;
        let phase = ((frac * PHASES as f64).round() as usize).min(PHASES);
        let row = &self.table[phase];
        let base = i as i64 - (TAPS as i64 / 2 - 1);
        let mut acc = 0f32;
        if !looping && base >= 0 && (base as usize) + TAPS <= n {
            let w = &s[base as usize..base as usize + TAPS];
            for k in 0..TAPS {
                acc += w[k] * row[k];
            }
            return acc;
        }
        for (k, &c) in row.iter().enumerate() {
            let j = base + k as i64;
            let v = if looping {
                s[j.rem_euclid(n as i64) as usize]
            } else if j >= 0 && (j as usize) < n {
                s[j as usize]
            } else {
                0.0
            };
            acc += v * c;
        }
        acc
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_is_the_same_everywhere() {
        // FNV-1a of the coefficients' bits: a platform libm would change the last bits.
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for (a, b) in [(11025, 44100), (22050, 48000), (44100, 22050)] {
            for row in &Kernel::new(a, b).table {
                for c in row {
                    for byte in c.to_bits().to_le_bytes() {
                        h ^= u64::from(byte);
                        h = h.wrapping_mul(0x0000_0100_0000_01b3);
                    }
                }
            }
        }
        assert_eq!(h, TABLE_HASH, "kernel table changed: {h:#018x}");
    }

    const TABLE_HASH: u64 = 0xf80a_7c12_ab51_2fd1;

    #[test]
    fn integer_positions_reproduce_the_samples() {
        let k = Kernel::new(22050, 44100);
        let s: Vec<f32> = (0..64)
            .map(|i| ((i * 7) % 13) as f32 / 13.0 - 0.5)
            .collect();
        // The cutoff below Nyquist smooths a little; a slow signal comes back exactly.
        let slow: Vec<f32> = (0..256).map(|i| (i as f32 * 0.05).sin()).collect();
        for i in 20..230 {
            let v = k.sample(&slow, i as f64, false);
            assert!((v - slow[i]).abs() < 2e-3, "{i}: {v} vs {}", slow[i]);
        }
        // Halfway between samples of a slow sine: close to the sine.
        let v = k.sample(&slow, 100.5, false);
        assert!((v - (100.5f32 * 0.05).sin()).abs() < 2e-3);
        // Looping wraps; far outside a one-shot sound is silence.
        assert_eq!(k.sample(&s, -100.0, false), 0.0);
        assert!((k.sample(&s, 64.0 + 3.0, true) - k.sample(&s, 3.0, true)).abs() < 1e-6);
    }
}
