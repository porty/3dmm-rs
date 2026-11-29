//! Decode arbitrary bytes as a RIFF WAVE: never a panic, and decoded samples are finite
//! and in [-1, 1].
#![no_main]
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok(p) = mm_audio::wave::decode(data) {
        assert!(p.samples.len() <= mm_audio::wave::MAX_SAMPLES + 65536);
        assert!(p.samples.iter().all(|s| s.is_finite() && s.abs() <= 1.0));
        let _ = p.duration_ms();
    }
});
