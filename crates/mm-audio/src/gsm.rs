//! GSM 6.10 full-rate speech decoding (`wFormatTag` 0x31), as the Windows codec stores it.
//!
//! Written from ETSI GSM 06.10 (RPE-LTP, 13 kbit/s), section 5.3, whose decoder is defined
//! exactly in 16-bit saturating integers: the names below are the standard's. Only the
//! packing is Microsoft's ("WAV49"): two frames of 260 bits in a 65-byte block, every field
//! least significant bit first, without the 4-bit signature GSM files have. A block decodes
//! to 320 samples. The codec is mono whatever the header says.

use mm_movie::sound::{GSM_BLOCK, GSM_FRAME, gsm_samples};

/// Subframe length.
const SUB: usize = 40;
/// Longest lag of the long-term predictor, so the history it needs.
const HISTORY: usize = 120;

/// Table 4.1/4.2, decoder form: MIC and B of each log area ratio, and INVA (table 4.2).
const MIC: [i16; 8] = [-32, -32, -16, -16, -8, -8, -4, -4];
const B: [i16; 8] = [0, 0, 2048, -2560, 94, -1792, -341, -1144];
const INVA: [i16; 8] = [13107, 13107, 13107, 13107, 19223, 17476, 31454, 29708];
/// Bits of each log area ratio.
const LAR_BITS: [u32; 8] = [6, 6, 5, 5, 4, 4, 3, 3];
/// Table 4.3b: gains of the long-term predictor.
const QLB: [i16; 4] = [3277, 11469, 21299, 32767];
/// Table 4.6: normalized direct mantissas.
const FAC: [i16; 8] = [18431, 20479, 22527, 24575, 26623, 28671, 30719, 32767];

/// The standard's `mult_r`.
fn mult_r(a: i16, b: i16) -> i16 {
    ((i32::from(a) * i32::from(b) + 16384) >> 15).min(32767) as i16
}

/// [`mult_r`] with a factor that is not −32768, as no reflection coefficient is: it can't
/// overflow. The filter's inner loop, so most of the time decoding takes.
fn mult_r_coef(coef: i16, b: i16) -> i16 {
    ((i32::from(coef) * i32::from(b) + 16384) >> 15) as i16
}

/// Fields of a block, least significant bit first. Reads zeros past the end.
struct Bits<'a> {
    data: &'a [u8],
    pos: usize,
}

impl Bits<'_> {
    fn get(&mut self, n: u32) -> i16 {
        let byte = |i: usize| u32::from(self.data.get(i).copied().unwrap_or(0));
        let v = (byte(self.pos / 8) | byte(self.pos / 8 + 1) << 8) >> (self.pos % 8);
        self.pos += n as usize;
        (v & ((1 << n) - 1)) as i16
    }
}

/// The decoder's state between frames.
struct Decoder {
    /// Reconstructed short-term residual: `HISTORY` samples of the past, then the subframe.
    drp: [i16; HISTORY + SUB],
    /// `LAR''` of the previous frame.
    larpp: [i16; 8],
    /// Lag of the previous subframe.
    nrp: usize,
    /// Memory of the short-term synthesis filter.
    v: [i16; 9],
    /// Memory of the de-emphasis filter.
    msr: i16,
}

impl Decoder {
    fn new() -> Decoder {
        Decoder {
            drp: [0; HISTORY + SUB],
            larpp: [0; 8],
            nrp: 40,
            v: [0; 9],
            msr: 0,
        }
    }

    /// One frame: 260 bits to 160 samples.
    fn frame(&mut self, bits: &mut Bits<'_>) -> [i16; GSM_FRAME] {
        // 5.3.1 (the parameters), 5.2.8: the coded log area ratios to LAR''.
        let old = self.larpp;
        for i in 0..8 {
            let larc = bits.get(LAR_BITS[i]);
            let t = ((larc + MIC[i]) << 10).saturating_sub(B[i] << 1);
            let t = mult_r(INVA[i], t);
            self.larpp[i] = t.saturating_add(t);
        }
        let mut wt = [0i16; GSM_FRAME];
        for sub in wt.as_chunks_mut::<SUB>().0 {
            self.subframe(bits, sub);
        }
        // 5.3.4: the short-term synthesis filter, its coefficients interpolated from the
        // last frame's over the first 40 samples.
        let new = self.larpp;
        let mix = |f: fn(i16, i16) -> i16| std::array::from_fn(|i| f(old[i], new[i]));
        let quarter: [i16; 8] = mix(|o, n| (o >> 2).saturating_add(n >> 2).saturating_add(o >> 1));
        let half = mix(|o, n| (o >> 1).saturating_add(n >> 1));
        let three = mix(|o, n| (o >> 2).saturating_add(n >> 2).saturating_add(n >> 1));
        for (larp, range) in [
            (quarter, 0..13),
            (half, 13..27),
            (three, 27..40),
            (new, 40..GSM_FRAME),
        ] {
            let rrp = larp.map(reflection);
            for s in &mut wt[range] {
                let mut sr = *s;
                for i in (0..8).rev() {
                    sr = sr.saturating_sub(mult_r_coef(rrp[i], self.v[i]));
                    self.v[i + 1] = self.v[i].saturating_add(mult_r_coef(rrp[i], sr));
                }
                self.v[0] = sr;
                // 5.3.5 to 5.3.7: de-emphasis, upscaling, truncation to 13 bits.
                self.msr = sr.saturating_add(mult_r(self.msr, 28180));
                *s = self.msr.saturating_add(self.msr) & !7;
            }
        }
        wt
    }

    /// 5.3.2, 5.3.3: a subframe's parameters to 40 samples of `drp`.
    fn subframe(&mut self, bits: &mut Bits<'_>, out: &mut [i16; SUB]) {
        let nc = bits.get(7) as usize;
        let bc = bits.get(2) as usize;
        let mc = bits.get(2) as usize;
        let xmaxc = bits.get(6);
        // 5.2.15: exponent and mantissa of the block maximum.
        let mut exp = if xmaxc > 15 { (xmaxc >> 3) - 1 } else { 0 };
        let mut mant = xmaxc - (exp << 3);
        if mant == 0 {
            exp = -4;
            mant = 7;
        } else {
            while mant <= 7 {
                mant = mant << 1 | 1;
                exp -= 1;
            }
            mant -= 8;
        }
        // 5.2.16, 5.2.17: the 13 pulses, dequantized and put on their grid.
        let shift = 6 - exp;
        let round = if shift == 0 { 0 } else { 1 << (shift - 1) };
        let mut erp = [0i16; SUB];
        for i in 0..13 {
            let x = ((bits.get(3) << 1) - 7) << 12;
            let x = mult_r(FAC[mant as usize], x).saturating_add(round);
            erp[mc + 3 * i] = x >> shift;
        }
        // The long-term predictor; a lag outside the allowed range repeats the last one.
        if (40..=HISTORY).contains(&nc) {
            self.nrp = nc;
        }
        for k in 0..SUB {
            let past = mult_r(QLB[bc], self.drp[HISTORY + k - self.nrp]);
            self.drp[HISTORY + k] = erp[k].saturating_add(past);
        }
        out.copy_from_slice(&self.drp[HISTORY..]);
        self.drp.copy_within(SUB.., 0);
    }
}

/// 5.2.9.2: an interpolated log area ratio to a reflection coefficient.
fn reflection(larp: i16) -> i16 {
    let t = larp.saturating_abs();
    let t = match t {
        ..11059 => t << 1,
        11059..20070 => t + 11059,
        _ => (t >> 2).saturating_add(26112),
    };
    if larp < 0 { -t } else { t }
}

/// Decode a WAVE's data to samples in `[-1, 1]`: every whole frame in it. Of a block cut
/// short, the first frame counts if its bytes are there. `None` without the memory for it.
pub fn decode(data: &[u8]) -> Option<Vec<f32>> {
    let mut out = Vec::new();
    out.try_reserve_exact(usize::try_from(gsm_samples(data.len())).ok()?)
        .ok()?;
    let mut dec = Decoder::new();
    for block in data.chunks(GSM_BLOCK) {
        let mut bits = Bits {
            data: block,
            pos: 0,
        };
        for _ in 0..gsm_samples(block.len()) as usize / GSM_FRAME {
            out.extend(dec.frame(&mut bits).map(|s| f32::from(s) / 32768.0));
        }
    }
    Some(out)
}
