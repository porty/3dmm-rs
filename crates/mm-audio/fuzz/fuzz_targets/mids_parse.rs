//! Parse arbitrary bytes as a Kauai MIDI stream (MIDS): events in time order within the
//! stream's length, and the standard MIDI file conversion never panics.
#![no_main]
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let s = mm_audio::mids::parse(data);
    assert!(s.events.windows(2).all(|w| w[0].time_ms <= w[1].time_ms));
    assert!(s.events.iter().all(|e| e.time_ms <= s.duration_ms));
    assert!(s.events.is_empty() || mm_audio::mids::readable(data));
    let _ = mm_audio::mids::to_smf(data);
});
