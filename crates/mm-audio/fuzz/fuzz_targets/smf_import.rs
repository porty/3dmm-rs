//! Import arbitrary bytes as a standard MIDI file (the Studio's MIDI import): never
//! panics, and a stream it makes parses into events in time order.
#![no_main]
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok(m) = mm_audio::mids::from_smf(data) {
        assert!(!m.is_empty());
        let s = mm_audio::mids::parse(&m);
        assert!(s.events.windows(2).all(|w| w[0].time_ms <= w[1].time_ms));
    }
});
