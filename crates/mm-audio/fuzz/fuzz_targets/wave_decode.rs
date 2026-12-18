//! Decode arbitrary bytes as a RIFF WAVE: never a panic, and decoded samples are finite
//! and in [-1, 1]. Of GSM 6.10 and MP3, there are as many as the movie's timing expects.
//!
//! The first byte picks a compressed format to put the rest in, so that the decoders are
//! reached without a valid RIFF in the corpus; other values take the rest as the file.
#![no_main]
use libfuzzer_sys::fuzz_target;

fn check(data: &[u8]) {
    if let Ok(p) = mm_audio::wave::decode(data) {
        assert!(p.samples.len() <= mm_audio::wave::MAX_SAMPLES + 65536);
        assert!(p.samples.iter().all(|s| s.is_finite() && s.abs() <= 1.0));
        let w = mm_audio::wave::parse(data).unwrap();
        if matches!(w.format.tag, 0x31 | 0x55) {
            let (_, ms) = mm_movie::sound::wave_info(data).unwrap();
            assert!((ms - p.duration_ms()).abs() < 1e-3, "{ms} {}", p.duration_ms());
        }
    }
}

fuzz_target!(|data: &[u8]| {
    let (tag, align) = match data.first() {
        Some(0x31) => (0x31u16, 65u16),
        Some(0x55) => (0x55, 1),
        _ => return check(data),
    };
    let data = &data[1..];
    let mut w = b"RIFF\0\0\0\0WAVEfmt \x12\0\0\0".to_vec();
    w.extend(tag.to_le_bytes());
    w.extend(1u16.to_le_bytes());
    w.extend(22050u32.to_le_bytes());
    w.extend(4000u32.to_le_bytes());
    w.extend(align.to_le_bytes());
    w.extend([0; 4]);
    w.extend(b"data");
    w.extend((data.len() as u32).to_le_bytes());
    w.extend(data);
    check(&w);
});
