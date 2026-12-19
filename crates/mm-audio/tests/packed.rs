//! GSM 6.10 and MP3 sounds. The fixtures are a 441 Hz tone at half scale, encoded with
//! ffmpeg (libgsm, libmp3lame): GSM at 11025 Hz, MP3 at 22050 Hz mono, and at 44100 Hz
//! stereo in the left channel only.

use mm_audio::wave::{Pcm, WaveError, decode};
use mm_movie::sound::wave_info;

const GSM_TONE: &[u8] = include_bytes!("fixtures/tone-gsm.wav");
const MP3_MONO: &[u8] = include_bytes!("fixtures/tone-mono.mp3");
const MP3_LEFT: &[u8] = include_bytes!("fixtures/tone-left.mp3");

/// A WAVE as the Windows encoders make it.
fn wave(tag: u16, ch: u16, rate: u32, align: u16, fact: Option<u32>, data: &[u8]) -> Vec<u8> {
    let mut w = b"RIFF\0\0\0\0WAVEfmt ".to_vec();
    w.extend(20u32.to_le_bytes());
    w.extend(tag.to_le_bytes());
    w.extend(ch.to_le_bytes());
    w.extend(rate.to_le_bytes());
    w.extend(4000u32.to_le_bytes());
    w.extend(align.to_le_bytes());
    w.extend(0u16.to_le_bytes());
    w.extend(2u16.to_le_bytes());
    w.extend(320u16.to_le_bytes());
    if let Some(n) = fact {
        w.extend(b"fact\x04\0\0\0");
        w.extend(n.to_le_bytes());
    }
    w.extend(b"data");
    w.extend((data.len() as u32).to_le_bytes());
    w.extend(data);
    w
}

/// Decode, checking that the length the movie's timing uses is the same.
fn dec(w: &[u8]) -> Pcm {
    let p = decode(w).unwrap();
    let (_, ms) = wave_info(w).unwrap();
    assert!(
        (ms - p.duration_ms()).abs() < 1e-6,
        "{ms} {}",
        p.duration_ms()
    );
    p
}

fn mp3(data: &[u8]) -> Pcm {
    dec(&wave(0x55, 1, 22050, 1, None, data))
}

/// FNV-1a of the samples as 16-bit little-endian PCM.
fn hash(p: &Pcm) -> u64 {
    p.samples
        .iter()
        .flat_map(|s| ((s * 32768.0) as i16).to_le_bytes())
        .fold(0xcbf2_9ce4_8422_2325, |h, b| {
            (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
        })
}

/// Amplitude of the 441 Hz tone in `s`, and the RMS of everything else.
fn tone(s: &[f32], rate: u32) -> (f64, f64) {
    let (mut a, mut b, mut all) = (0.0, 0.0, 0.0);
    for (i, &v) in s.iter().enumerate() {
        let (sin, cos) = (std::f64::consts::TAU * 441.0 * i as f64 / f64::from(rate)).sin_cos();
        a += f64::from(v) * sin;
        b += f64::from(v) * cos;
        all += f64::from(v * v);
    }
    let n = s.len() as f64;
    let amp = 2.0 * (a * a + b * b).sqrt() / n;
    (amp, (all / n - amp * amp / 2.0).max(0.0).sqrt())
}

#[test]
fn gsm_is_bit_exact() {
    // The hashes are of what libgsm, the reference decoder, makes of the same data.
    let p = dec(GSM_TONE);
    assert_eq!((p.rate, p.samples.len()), (11025, 2756));
    assert_eq!(hash(&p), 0x60c0_03eb_8598_0c7b);
    let (amp, rest) = tone(&p.samples[400..2650], p.rate);
    assert!((amp - 0.5).abs() < 0.05 && rest < 0.05, "{amp} {rest}");
    // Noise for data: every parameter value, lags out of range, saturation everywhere.
    let mut x = 1u32;
    let noise: Vec<u8> = (0..65 * 200)
        .map(|_| {
            x = x.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (x >> 16) as u8
        })
        .collect();
    let p = dec(&wave(0x31, 1, 8000, 65, None, &noise));
    assert_eq!(p.samples.len(), 64000);
    assert_eq!(hash(&p), 0xbb6a_12d5_94c0_ccef);
}

#[test]
fn gsm_lengths_and_odd_headers() {
    let data = [0x5A; 65 * 3];
    let len = |fact, n: usize| {
        dec(&wave(0x31, 1, 22050, 65, fact, &data[..n]))
            .samples
            .len()
    };
    assert_eq!(len(None, 195), 960);
    // `fact` counts if it ends in the last block.
    assert_eq!(len(Some(700), 195), 700);
    assert_eq!(len(Some(640), 195), 960);
    assert_eq!(len(Some(0), 195), 960);
    assert_eq!(len(Some(5000), 195), 960);
    // A block cut short has its first frame, if all of it is there.
    assert_eq!(len(None, 130 + 33), 800);
    assert_eq!(len(None, 130 + 32), 640);
    assert_eq!(len(None, 0), 0);
    // A second `fact` with nothing in it changes nothing.
    let mut w = wave(0x31, 1, 22050, 65, Some(700), &data);
    w.extend(b"fact\0\0\0\0");
    assert_eq!(dec(&w).samples.len(), 700);
    // Blocks are 65 bytes and mono, whatever the header says.
    let good = decode(&wave(0x31, 1, 22050, 65, None, &data)).unwrap();
    for (ch, align) in [(1, 0), (1, 33), (2, 130)] {
        assert_eq!(dec(&wave(0x31, ch, 22050, align, None, &data)), good);
    }
}

#[test]
fn mp3_tone() {
    let p = mp3(MP3_MONO);
    assert_eq!((p.rate, p.samples.len()), (22050, 12 * 576));
    // It starts after the encoder's and decoder's delay, which stays.
    let loud = |r: std::ops::Range<usize>| p.samples[r].iter().any(|s| s.abs() > 0.1);
    assert!(!loud(0..1000) && loud(1100..1200) && loud(6400..6600));
    let (amp, rest) = tone(&p.samples[1500..6000], p.rate);
    assert!((amp - 0.5).abs() < 0.03 && rest < 0.01, "{amp} {rest}");
    // Stereo is mixed down; the rate is the frames', not the header's.
    let p = mp3(MP3_LEFT);
    assert_eq!((p.rate, p.samples.len()), (44100, 7 * 1152));
    let (amp, rest) = tone(&p.samples[2000..7000], p.rate);
    assert!((amp - 0.25).abs() < 0.02 && rest < 0.01, "{amp} {rest}");
}

#[test]
fn mp3_around_junk() {
    let good = mp3(MP3_MONO);
    let n = good.samples.len();
    // Tags and junk around it, and a `fact` that would cut it off.
    let mut d = b"ID3\x04\0\0\0\0\0\x14".to_vec();
    d.extend([0xFF; 20]);
    d.extend(b"junk");
    d.extend(MP3_MONO);
    d.extend([0; 50]);
    assert_eq!(dec(&wave(0x55, 2, 8000, 1, Some(5000), &d)), good);
    // A frame overwritten inside is skipped, or silent: the others are heard.
    let mut d = MP3_MONO.to_vec();
    d[400..500].fill(0xFF);
    let p = mp3(&d);
    assert!((n - 2 * 576..=n).contains(&p.samples.len()));
    let (amp, _) = tone(&p.samples[4100..5600], p.rate);
    assert!((amp - 0.5).abs() < 0.03, "{amp}");
    // Cut off in its last frame: what is missing decides.
    assert_eq!(mp3(&MP3_MONO[..MP3_MONO.len() - 20]), good);
    assert_eq!(
        mp3(&MP3_MONO[..MP3_MONO.len() - 100]).samples,
        good.samples[..n - 576]
    );
    // From the middle of a frame on.
    assert_eq!(mp3(&MP3_MONO[50..]).samples.len(), n - 576);
    // Silent stereo frames inside: from mono to stereo and back.
    let mut d = MP3_MONO.to_vec();
    for _ in 0..3 {
        d.extend([0xFF, 0xF3, 0x40, 0]);
        d.extend([0; 100]);
    }
    d.extend(MP3_MONO);
    let p = mp3(&d);
    assert_eq!(p.samples.len(), 2 * n + 3 * 576);
    assert_eq!(p.samples[..n], good.samples[..]);
    assert_eq!(p.samples[n + 3 * 576..], good.samples[..]);
    // No frames.
    for d in [&b""[..], b"nothing", &[0xFF; 500]] {
        let w = wave(0x55, 1, 22050, 1, None, d);
        assert!(matches!(decode(&w), Err(WaveError::NoSound)));
    }
}

#[test]
fn mp3_after_a_gap_starts_afresh() {
    let good = mp3(MP3_MONO);
    // The sixth frame's header is gone, and its sound with it, which the next one's goes on
    // from: that is decoded as at the start of a stream, not from what came before the gap.
    let mut d = MP3_MONO.to_vec();
    d[522] = 0;
    let p = mp3(&d).samples;
    assert_eq!(p[..5 * 576], good.samples[..5 * 576]);
    assert_eq!(p[5 * 576..], mp3(&MP3_MONO[627..]).samples);
}

#[test]
fn mp3_of_one_cut_frame() {
    let one = mp3(&MP3_MONO[..104]);
    assert_eq!(one.samples.len(), 576);
    // Silence, all of it there without the padding.
    let mut d = vec![0xFF, 0xF3, 0x40, 0xC0];
    d.resize(60, 0);
    assert_eq!(mp3(&d).samples, vec![0.0; 576]);
}

/// `w`, with its `fmt ` chunk as `WAVE_FORMAT_EXTENSIBLE`.
fn extensible(w: &[u8]) -> Vec<u8> {
    let mut v = w[..36].to_vec();
    v[16..20].copy_from_slice(&40u32.to_le_bytes());
    v[20..22].copy_from_slice(&0xFFFEu16.to_le_bytes());
    v.extend([22, 0, 0, 0, 0, 0, 0, 0]);
    v.extend(&w[20..22]); // the subformat's GUID: the tag, then the same for all
    v.extend(*b"\0\0\0\0\x10\0\x80\0\0\xaa\0\x38\x9b\x71");
    v.extend(&w[40..]);
    v
}

#[test]
fn extensible_headers_are_resolved() {
    for w in [
        wave(0x31, 1, 22050, 65, Some(700), &[0x5A; 195]),
        wave(0x55, 1, 22050, 1, Some(700), MP3_MONO),
        wave(0x55, 0, 0, 1, None, MP3_LEFT),
    ] {
        assert_eq!(dec(&extensible(&w)), dec(&w));
        assert_eq!(wave_info(&extensible(&w)).unwrap(), wave_info(&w).unwrap());
    }
}

#[test]
fn what_is_refused_has_no_length() {
    let gsm = |ch, rate| wave(0x31, ch, rate, 65, Some(700), &[0x5A; 195]);
    for w in [
        gsm(1, 0),
        gsm(1, 1_000_001),
        wave(0x55, 1, 22050, 1, Some(700), b"no frames in here"),
    ] {
        let e = decode(&w);
        assert!(matches!(e, Err(WaveError::BadFmt(_) | WaveError::NoSound)));
        assert_eq!(wave_info(&w).unwrap().1, 0.0);
    }
    // Both are mono or say themselves what they are: these don't matter.
    assert_eq!(dec(&gsm(0, 22050)), dec(&gsm(1, 22050)));
    for (ch, rate) in [(0, 22050), (1, 0), (1, u32::MAX)] {
        assert_eq!(dec(&wave(0x55, ch, rate, 1, None, MP3_MONO)), mp3(MP3_MONO));
    }
}

/// An MP3 with nothing in it that can be decoded is damaged, not silent; its length, which
/// the movie's timing uses, is that of its frames all the same. With one good frame it plays.
#[test]
fn mp3_without_a_good_frame_is_damaged() {
    let mut bad = MP3_MONO[..104].to_vec();
    bad[4..].fill(0xFF);
    let bad = bad.repeat(6);
    let w = |d: &[u8]| wave(0x55, 1, 22050, 1, None, d);
    assert_eq!(decode(&w(&bad)), Err(WaveError::NoSound));
    let (_, ms) = wave_info(&w(&bad)).unwrap();
    assert!((ms - 6.0 * 576.0 / 22.05).abs() < 1e-6, "{ms}");
    let mut silent = vec![0xFF, 0xF3, 0x40, 0xC0];
    silent.resize(104, 0);
    assert_eq!(mp3(&silent.repeat(4)).samples, vec![0.0; 4 * 576]);
    assert_eq!(mp3(&[&bad[..], &silent].concat()).samples.len(), 7 * 576);
}
