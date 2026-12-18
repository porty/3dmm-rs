//! Arbitrary bytes as a SoundFont. `soundfont::parse` must never panic, and whatever it
//! accepts must read without allocating more than its budget (libFuzzer's
//! `-malloc_limit_mb` turns a huge allocation into a crash, as a failed one aborts the
//! player). What the mixer then plays (notes that could step out of the samples are left
//! out, `soundfont::NoteGuard`), at rustysynth's lowest rate, where notes step
//! furthest, must render two seconds of extreme MIDI without panicking, and only finite
//! samples: nothing here catches rustysynth's panics (libfuzzer-sys's panic hook aborts
//! even on a caught one), as nothing can on wasm.
#![no_main]
use std::sync::Arc;

use libfuzzer_sys::fuzz_target;
use mm_audio::mids::{MidiEvent, MidiStream};
use mm_audio::timeline::{Clip, Cue, Timeline};

/// Lowest rate rustysynth plays at: the largest steps through the samples.
const RATE: u32 = 16_000;

/// Every key, loud and soft, on a melodic channel and the drums, with the pitch wheel
/// at both ends of a 12-semitone bend range and the modulation wheel up.
fn music() -> Arc<Timeline> {
    let ev = |time_ms: u64, status: u8, d0: u8, d1: u8| MidiEvent {
        time_ms,
        status,
        data: [d0, d1],
        len: if status & 0xF0 == 0xC0 { 2 } else { 3 },
    };
    let mut events = Vec::new();
    for ch in [0u8, 9] {
        events.extend([
            ev(0, 0xC0 | ch, 0, 0),
            ev(0, 0xB0 | ch, 101, 0),
            ev(0, 0xB0 | ch, 100, 0),
            ev(0, 0xB0 | ch, 6, 12),
            ev(0, 0xB0 | ch, 1, 127),
            ev(0, 0xE0 | ch, 0x7F, 0x7F),
        ]);
        for (t, key, vel) in [(0, 0, 100), (0, 60, 1), (0, 127, 127), (500, 96, 64)] {
            events.push(ev(t, 0x90 | ch, key, vel));
        }
        events.push(ev(1000, 0xE0 | ch, 0, 0));
        events.push(ev(1500, 0x80 | ch, 60, 0));
    }
    events.sort_by_key(|e| e.time_ms);
    let cue = Cue {
        id: 1,
        start_ms: 0.0,
        end_ms: 2000.0,
        offset_ms: 0.0,
        volume: 1.0,
        looping: false,
        clip: Clip::Midi(Arc::new(MidiStream {
            events,
            duration_ms: 1500,
        })),
        name: "music".into(),
    };
    Arc::new(Timeline::new(vec![cue], None, 2000.0))
}

fuzz_target!(|data: &[u8]| {
    let Ok(font) = mm_audio::soundfont::parse(data) else {
        return;
    };
    let mut m = mm_audio::Mixer::new(music(), RATE, Some(&font));
    if m.midi_notice.is_some() {
        return; // no synthesizer for it
    }
    let mut out = vec![0f32; 2 * 4000];
    for k in 0..8 {
        m.render(k * 4000, &mut out);
        // Silenced if the synthesizer went to infinities or NaN (`Mixer::midi_failed`).
        assert!(out.iter().all(|v| v.is_finite() && v.abs() <= 1.0));
    }
});
