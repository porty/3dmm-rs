//! Writing 16-bit PCM RIFF WAVE files.

/// Convert `f32` samples to 16-bit (rounded, saturated).
pub fn to_i16(s: f32) -> i16 {
    (s.clamp(-1.0, 1.0) * 32767.0).round() as i16
}

/// A 16-bit PCM WAVE file of interleaved `samples`.
pub fn encode(samples: &[f32], channels: u16, rate: u32) -> Vec<u8> {
    let data_len = (samples.len() * 2) as u32;
    let mut w = Vec::with_capacity(44 + samples.len() * 2);
    w.extend(b"RIFF");
    w.extend((36 + data_len).to_le_bytes());
    w.extend(b"WAVEfmt ");
    w.extend(16u32.to_le_bytes());
    w.extend(1u16.to_le_bytes());
    w.extend(channels.to_le_bytes());
    w.extend(rate.to_le_bytes());
    w.extend((rate * u32::from(channels) * 2).to_le_bytes());
    w.extend((channels * 2).to_le_bytes());
    w.extend(16u16.to_le_bytes());
    w.extend(b"data");
    w.extend(data_len.to_le_bytes());
    for &s in samples {
        w.extend(to_i16(s).to_le_bytes());
    }
    w
}

#[cfg(test)]
mod tests {
    #[test]
    fn roundtrip() {
        let w = super::encode(&[0.0, 0.5, -1.0, 2.0], 2, 44100);
        let p = crate::wave::decode(&w).unwrap();
        // Mixed down to mono by the decoder.
        assert_eq!(p.samples.len(), 2);
        assert_eq!(p.rate, 44100);
        assert!((p.samples[0] - 0.25).abs() < 1e-3);
        assert!(p.samples[1].abs() < 1e-3);
    }
}
