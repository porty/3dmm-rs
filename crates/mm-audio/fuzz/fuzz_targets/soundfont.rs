//! Arbitrary bytes as a SoundFont. `soundfont::validate` must never panic, and whatever it
//! accepts `rustysynth` must read, and start rendering, without allocating more than the
//! input holds (libFuzzer's `-malloc_limit_mb` turns a huge allocation into a crash, as a
//! failed one aborts the player). rustysynth's panics are caught in the player
//! (`soundfont::parse`, and the mixer silences MIDI if the synthesizer panics), so they
//! are not reported here.
#![no_main]
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if mm_audio::soundfont::validate(data).is_err() {
        return;
    }
    // libfuzzer-sys's hook aborts on any panic: silence it around rustysynth.
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    let _ = std::panic::catch_unwind(|| {
        let Ok(font) = rustysynth::SoundFont::new(&mut std::io::Cursor::new(data)) else {
            return;
        };
        let font = std::sync::Arc::new(font);
        let Ok(mut synth) = mm_audio::synth::new_synth(&font, 22050) else {
            return;
        };
        let (mut l, mut r) = (vec![0f32; 256], vec![0f32; 256]);
        synth.process_midi_message(0, 0xC0, 0, 0);
        synth.process_midi_message(0, 0x90, 60, 100);
        synth.process_midi_message(9, 0x90, 38, 100);
        synth.render(&mut l, &mut r);
        synth.process_midi_message(0, 0x80, 60, 0);
        synth.render(&mut l, &mut r);
    });
    std::panic::set_hook(hook);
});
