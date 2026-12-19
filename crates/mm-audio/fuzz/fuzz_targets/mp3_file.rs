//! Read arbitrary bytes as an `.mp3` file, as the sound import does: never a panic, and it
//! decodes to as many samples as it said, finite and in [-1, 1].
#![no_main]
use libfuzzer_sys::fuzz_target;
use mm_audio::mp3::Mp3File;

fuzz_target!(|data: &[u8]| {
    let Some(Ok(m)) = Mp3File::parse(data) else {
        return;
    };
    let (rate, n) = m.length();
    assert!((8000..=48000).contains(&rate) && n > 0);
    if let Ok(p) = m.decode() {
        assert_eq!((p.rate, p.samples.len() as u64), (rate, n));
        assert!(p.samples.iter().all(|s| s.is_finite() && s.abs() <= 1.0));
    }
});
