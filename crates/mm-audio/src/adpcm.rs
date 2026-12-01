//! MS ADPCM encoding, as the Studio's sound import stores it.
//!
//! `MSND::FCopyWave` converts an imported file to 11 025 Hz 8-bit mono ("11M8"), asks
//! the ACM for an MS ADPCM format at that rate (`acmFormatSuggest`: 256-byte blocks of
//! 500 samples, the 7 standard coefficient pairs) and converts with Microsoft's
//! `msadpcm.acm`. Every imported sound in the sample movies has that format. The
//! encoder here follows that codec, as far as the stored blocks show it (see
//! `docs/audio.md`, "MS ADPCM encoding"): each block is trial-encoded with all seven
//! predictors, each starting from the delta `adpcmEncode4Bit_FirstDelta` picks (the
//! mean prediction error of the first five samples over 12, at least 16), and the one
//! with the smallest sum of `err² >> 7` wins (the first on a tie). The prediction is
//! `(s1·c1 + s2·c2) >> 8`, and a nibble is the prediction error divided by the delta,
//! truncated toward zero ([`Rounding::TowardZero`]); rounding it to the nearest step
//! instead ([`Rounding::Nearest`], the default) loses much less, in the same format. Every nibble of the 39 retail imports is consistent with
//! those rules and an 8-bit source, and 2 654 of their 2 655 initial deltas are the
//! first-delta rule's; the error measure picks the stored predictor in 97 % of blocks
//! even from a reconstructed source.
//!
//! A last partial block holds an even number of samples: an odd last sample is
//! dropped (the `fact` chunk still counts it, as retail writes the source length), and a
//! single sample left over makes no block.

/// The standard coefficient pairs (`gaiCoef1`, `gaiCoef2`).
pub const COEFS: [(i32, i32); 7] = [
    (256, 0),
    (512, -256),
    (0, 0),
    (192, 64),
    (240, 0),
    (460, -208),
    (392, -232),
];

/// Delta adaptation (`gaiP4`), by nibble.
const ADAPT: [i32; 16] = [
    230, 230, 230, 230, 307, 409, 512, 614, 768, 614, 512, 409, 307, 230, 230, 230,
];

/// `MSADPCM_DELTA4_MIN`.
const DELTA_MIN: i32 = 16;

/// Block layout of a mono MS ADPCM stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Layout {
    pub rate: u32,
    /// Bytes a block (`nBlockAlign`).
    pub block_align: u16,
    /// Samples a full block decodes to (`wSamplesPerBlock`).
    pub samples_per_block: u16,
}

impl Layout {
    /// What `acmFormatSuggest` gives for mono at `rate`: 256 bytes a block for every
    /// 11 025 Hz (at least 256, at most 4096), 500 samples at 11 025 Hz.
    pub fn mono(rate: u32) -> Layout {
        let align = 256 * (rate / 11_025).clamp(1, 16);
        Layout {
            rate,
            block_align: align as u16,
            samples_per_block: ((align - 7) * 2 + 2) as u16,
        }
    }

    /// `nAvgBytesPerSec`: the rate times the block size over the samples a block.
    pub fn avg_bytes(&self) -> u32 {
        (u64::from(self.rate) * u64::from(self.block_align) / u64::from(self.samples_per_block))
            as u32
    }

    /// Samples of a source of `n` that are encoded (an odd last one and a lone one at
    /// the end are dropped).
    pub fn encoded_samples(&self, n: u64) -> u64 {
        let spb = u64::from(self.samples_per_block);
        let rest = n % spb;
        n - rest + if rest < 2 { 0 } else { rest & !1 }
    }

    /// Bytes of data `n` source samples encode to.
    pub fn data_len(&self, n: u64) -> u64 {
        let spb = u64::from(self.samples_per_block);
        let rest = n % spb;
        n / spb * u64::from(self.block_align) + if rest < 2 { 0 } else { 7 + (rest - 2) / 2 }
    }

    /// Size of the RIFF WAVE [`wave`] writes for `n` source samples.
    pub fn file_len(&self, n: u64) -> u64 {
        FILE_HEADER as u64 + self.data_len(n)
    }
}

/// Bytes before the data: RIFF, `fmt ` (18 + 32), `fact`, the `data` header.
const FILE_HEADER: usize = 12 + 8 + 50 + 12 + 8;

/// An 8-bit PCM sample as the ACM widens it: `(b - 128) << 8`.
pub fn widen_u8(b: u8) -> i16 {
    (i16::from(b) - 128) << 8
}

/// How a prediction error becomes a nibble (the error over the delta).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Rounding {
    /// To the nearest step: about 6 dB less noise than [`Rounding::TowardZero`] on the
    /// sample movies' sounds, in the same format.
    #[default]
    Nearest,
    /// Truncated toward zero, as `msadpcm.acm` does (C integer division).
    TowardZero,
}

/// One nibble: the new sample, the nibble, the next delta.
#[inline]
fn step(x: i32, s1: i32, s2: i32, (c1, c2): (i32, i32), delta: i32, r: Rounding) -> (i32, u8, i32) {
    let p = (s1 * c1 + s2 * c2) >> 8;
    let e = x - p;
    let e = match r {
        Rounding::TowardZero => e,
        Rounding::Nearest => e + if e < 0 { -delta / 2 } else { delta / 2 },
    };
    let n = (e / delta).clamp(-8, 7);
    let s = (p + n * delta).clamp(-32768, 32767);
    let nib = (n & 0xF) as u8;
    let d = ((ADAPT[usize::from(nib)] * delta) >> 8).max(DELTA_MIN);
    (s, nib, d)
}

/// `adpcmEncode4Bit_FirstDelta`: the mean of the first three prediction errors over
/// 4 (their sum over 12), at least 16. Terms past the block's end are left out.
fn first_delta(x: &[i32], (c1, c2): (i32, i32)) -> i32 {
    let total: i64 = (2..x.len().min(5))
        .map(|k| {
            let p = (x[k - 2] * c2 + x[k - 1] * c1) >> 8;
            i64::from((p - x[k]).abs())
        })
        .sum();
    (total / 12).clamp(i64::from(DELTA_MIN), i64::from(i16::MAX)) as i32
}

/// The total error of encoding `x` with `coef` from `delta` (`(e·e) >> 7` a sample).
fn trial(x: &[i32], coef: (i32, i32), mut delta: i32, r: Rounding) -> u64 {
    let (mut s1, mut s2) = (x[1], x[0]);
    let mut err = 0u64;
    for &v in &x[2..] {
        let (s, _, d) = step(v, s1, s2, coef, delta, r);
        let e = i64::from(s - v);
        err += ((e * e) >> 7) as u64;
        delta = d;
        s2 = s1;
        s1 = s;
    }
    err
}

/// Encode one block of `x` (at least 2 samples, an even number) and append it.
fn encode_block(x: &[i32], r: Rounding, out: &mut Vec<u8>) {
    let mut best = (u64::MAX, 0usize, DELTA_MIN);
    for (i, &c) in COEFS.iter().enumerate() {
        let d = first_delta(x, c);
        let e = trial(x, c, d, r);
        if e < best.0 {
            best = (e, i, d);
        }
    }
    let (_, pi, mut delta) = best;
    let coef = COEFS[pi];
    out.push(pi as u8);
    out.extend_from_slice(&(delta as i16).to_le_bytes());
    out.extend_from_slice(&(x[1] as i16).to_le_bytes());
    out.extend_from_slice(&(x[0] as i16).to_le_bytes());
    let (mut s1, mut s2) = (x[1], x[0]);
    for pair in x[2..].as_chunks::<2>().0 {
        let mut byte = 0u8;
        for &v in pair {
            let (s, nib, d) = step(v, s1, s2, coef, delta, r);
            byte = byte << 4 | nib;
            delta = d;
            s2 = s1;
            s1 = s;
        }
        out.push(byte);
    }
}

/// Encode mono 16-bit samples as MS ADPCM blocks of `layout` (the `data` chunk).
pub fn encode(samples: &[i16], layout: Layout, r: Rounding) -> Vec<u8> {
    let spb = usize::from(layout.samples_per_block).max(2);
    let mut out = Vec::with_capacity(layout.data_len(samples.len() as u64) as usize);
    let mut x = Vec::with_capacity(spb);
    for block in samples.chunks(spb) {
        let n = if block.len() < 2 { 0 } else { block.len() & !1 };
        if n == 0 {
            continue;
        }
        x.clear();
        x.extend(block[..n].iter().map(|&s| i32::from(s)));
        encode_block(&x, r, &mut out);
    }
    out
}

/// A RIFF WAVE of `samples` (mono) in MS ADPCM, laid out as `MSND::FCopyWave` writes
/// it: an 18-byte `WAVEFORMATEX` with the 32-byte MS ADPCM extension (samples a block,
/// the 7 coefficient pairs), a `fact` chunk with the source's length, the `data`
/// chunk, no pad byte. `None` when the file would not fit a RIFF.
pub fn wave(samples: &[i16], layout: Layout, r: Rounding) -> Option<Vec<u8>> {
    if layout.file_len(samples.len() as u64) > u64::from(u32::MAX) {
        return None;
    }
    let data = encode(samples, layout, r);
    let mut w = Vec::with_capacity(FILE_HEADER + data.len());
    w.extend_from_slice(b"RIFF");
    w.extend_from_slice(&((FILE_HEADER - 8 + data.len()) as u32).to_le_bytes());
    w.extend_from_slice(b"WAVEfmt ");
    w.extend_from_slice(&50u32.to_le_bytes());
    w.extend_from_slice(&2u16.to_le_bytes()); // WAVE_FORMAT_ADPCM
    w.extend_from_slice(&1u16.to_le_bytes()); // mono
    w.extend_from_slice(&layout.rate.to_le_bytes());
    w.extend_from_slice(&layout.avg_bytes().to_le_bytes());
    w.extend_from_slice(&layout.block_align.to_le_bytes());
    w.extend_from_slice(&4u16.to_le_bytes()); // wBitsPerSample
    w.extend_from_slice(&32u16.to_le_bytes()); // cbSize
    w.extend_from_slice(&layout.samples_per_block.to_le_bytes());
    w.extend_from_slice(&7u16.to_le_bytes());
    for (a, b) in COEFS {
        w.extend_from_slice(&(a as i16).to_le_bytes());
        w.extend_from_slice(&(b as i16).to_le_bytes());
    }
    w.extend_from_slice(b"fact");
    w.extend_from_slice(&4u32.to_le_bytes());
    w.extend_from_slice(&(samples.len() as u32).to_le_bytes());
    w.extend_from_slice(b"data");
    w.extend_from_slice(&(data.len() as u32).to_le_bytes());
    w.extend_from_slice(&data);
    debug_assert_eq!(w.len() as u64, layout.file_len(samples.len() as u64));
    Some(w)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wave;
    use proptest::prelude::*;

    fn snr(a: &[f32], b: &[f32]) -> f64 {
        let (mut s, mut n) = (0f64, 0f64);
        for (x, y) in a.iter().zip(b) {
            s += f64::from(*x).powi(2);
            n += f64::from(x - y).powi(2);
        }
        10.0 * (s / n.max(1e-30)).log10()
    }

    #[test]
    fn layout_is_retails() {
        let l = Layout::mono(11_025);
        assert_eq!((l.block_align, l.samples_per_block), (256, 500));
        assert_eq!(l.avg_bytes(), 5644);
        let l = Layout::mono(22_050);
        assert_eq!((l.block_align, l.samples_per_block), (512, 1012));
        // The sizes of retail imports (fact samples -> data bytes).
        let l = Layout::mono(11_025);
        for (fact, data) in [
            (32580, 16686),
            (33110, 16957),
            (17513, 8972),
            (28000, 14336),
        ] {
            assert_eq!(l.data_len(fact), data, "{fact}");
        }
        assert_eq!(l.data_len(501), 256);
        assert_eq!(l.encoded_samples(501), 500);
        assert_eq!(l.encoded_samples(503), 502);
    }

    #[test]
    fn header_fields_and_roundtrip() {
        let src: Vec<i16> = (0..1234)
            .map(|i| ((i as f64 * 0.05).sin() * 12000.0) as i16)
            .collect();
        let l = Layout::mono(11_025);
        let w = super::wave(&src, l, Rounding::Nearest).unwrap();
        let f = wave::parse(&w).unwrap();
        assert_eq!(f.format.tag, 2);
        assert_eq!(f.format.block_align, 256);
        assert_eq!(f.format.bits, 4);
        assert_eq!(&f.format.extra[..6], &[32, 0, 0xF4, 1, 7, 0]);
        assert_eq!(f.fact, Some(1234));
        assert_eq!(
            u32::from_le_bytes(w[4..8].try_into().unwrap()) as usize,
            w.len() - 8
        );
        let p = wave::decode(&w).unwrap();
        assert_eq!(p.samples.len(), 1234);
        let want: Vec<f32> = src.iter().map(|&s| f32::from(s) / 32768.0).collect();
        let q = snr(&want, &p.samples);
        assert!(q > 25.0, "SNR {q}");
    }

    #[test]
    fn first_delta_follows_the_rule() {
        let x = [0, 256, 1024, 2048, 4096];
        // Predictor 0 (s1): errors 768, 1024, 2048 -> 3840 / 12 = 320.
        assert_eq!(first_delta(&x, COEFS[0]), 320);
        assert_eq!(first_delta(&[0, 0, 0, 0, 0], COEFS[0]), 16);
        assert_eq!(first_delta(&[0, 0], COEFS[0]), 16);
    }

    #[test]
    fn silence_and_extremes() {
        let l = Layout::mono(11_025);
        for v in [0i16, i16::MAX, i16::MIN] {
            let src = vec![v; 1001];
            let p = wave::decode(&super::wave(&src, l, Rounding::Nearest).unwrap()).unwrap();
            assert_eq!(p.samples.len(), 1000);
            for s in &p.samples {
                assert!((s * 32768.0 - f32::from(v)).abs() < 64.0);
            }
        }
        // A square wave at full scale stays bounded.
        let src: Vec<i16> = (0..3000)
            .map(|i| if i / 7 % 2 == 0 { i16::MAX } else { i16::MIN })
            .collect();
        let p = wave::decode(&super::wave(&src, l, Rounding::Nearest).unwrap()).unwrap();
        assert_eq!(p.samples.len(), 3000);
    }

    proptest! {
        #[test]
        fn encodes_any_input(src in proptest::collection::vec(any::<i16>(), 0..1600),
                             rate in prop_oneof![Just(11_025u32), Just(22_050), Just(8_000)]) {
            let l = Layout::mono(rate);
            let w = super::wave(&src, l, Rounding::Nearest).unwrap();
            prop_assert_eq!(w.len() as u64, l.file_len(src.len() as u64));
            let p = wave::decode(&w).unwrap();
            prop_assert_eq!(p.samples.len() as u64, l.encoded_samples(src.len() as u64));
        }
    }
}
