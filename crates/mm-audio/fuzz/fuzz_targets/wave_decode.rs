//! Decode arbitrary bytes as a RIFF WAVE: never a panic, and decoded samples are finite
//! and in [-1, 1], and no more than `most_samples` says. Of GSM 6.10 and MP3, there are as
//! many as the movie's timing expects.
//!
//! The first byte picks a compressed format to put the rest in, plain or as
//! `WAVE_FORMAT_EXTENSIBLE`, so that the decoders are reached without a valid RIFF in the
//! corpus; other values take the rest as the file.
#![no_main]
use libfuzzer_sys::fuzz_target;
use mm_audio::wave;

fn check(data: &[u8]) {
    let Ok(w) = wave::parse(data) else { return };
    let pcm = wave::decode(data);
    // The look at the header, for the warning about sounds that can't be played, agrees.
    let sound = pcm.as_ref().is_ok_and(|p| !p.samples.is_empty());
    assert_eq!(wave::check(&w).is_ok() && w.data_len > 0, sound);
    let mut ms = 0.0;
    if let Ok(p) = &pcm {
        assert!(p.samples.len() <= wave::MAX_SAMPLES + 65536);
        assert!(p.samples.len() as u64 <= wave::most_samples(&w));
        assert!(p.samples.iter().all(|s| s.is_finite() && s.abs() <= 1.0));
        ms = p.duration_ms();
    }
    // (An MP3 none of whose frames can be decoded is as long as if they could.)
    if w.format.effective_tag() == 0x31 || w.format.effective_tag() == 0x55 && pcm.is_ok() {
        let (_, info) = mm_movie::sound::wave_info(data).unwrap();
        assert!((info - ms).abs() < 1e-3, "{info} {ms}");
    }
}

fuzz_target!(|data: &[u8]| {
    let (tag, align, extensible) = match data.first() {
        Some(0x31) => (0x31u16, 65u16, false),
        Some(0x32) => (0x31, 65, true),
        Some(0x55) => (0x55, 1, false),
        Some(0x56) => (0x55, 1, true),
        _ => return check(data),
    };
    let data = &data[1..];
    let mut w = b"RIFF\0\0\0\0WAVEfmt \x28\0\0\0".to_vec();
    w.extend(if extensible { 0xFFFE } else { tag }.to_le_bytes());
    w.extend(1u16.to_le_bytes());
    w.extend(22050u32.to_le_bytes());
    w.extend(4000u32.to_le_bytes());
    w.extend(align.to_le_bytes());
    w.extend([0, 0, 22, 0, 0, 0, 0, 0, 0, 0]);
    w.extend(tag.to_le_bytes());
    w.extend([0; 14]);
    w.extend(b"data");
    w.extend((data.len() as u32).to_le_bytes());
    w.extend(data);
    check(&w);
});
