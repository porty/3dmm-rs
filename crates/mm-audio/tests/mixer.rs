//! The mixer on synthetic cues: a golden hash of its output (so any change to the mix is
//! deliberate), seek independence, and the engine's rules (volume, looping, stops,
//! end fade, saturation).

use std::sync::Arc;

use mm_audio::timeline::{Clip, Cue, Fade, Timeline};
use mm_audio::wave::Pcm;
use mm_audio::{Mixer, wav};

/// `sin(2π turns)` from basic arithmetic only (no libm, whose last bits differ between
/// platforms): the inputs of the golden hash are the same everywhere.
fn sin_turns(turns: f64) -> f64 {
    let q = turns - turns.floor();
    // Into [-1/4, 1/4] by symmetry, then a Taylor series (error < 1e-7 there).
    let q = if q > 0.75 {
        q - 1.0
    } else if q > 0.25 {
        0.5 - q
    } else {
        q
    };
    let x = q * std::f64::consts::TAU;
    let x2 = x * x;
    x * (1.0
        - x2 / 6.0 * (1.0 - x2 / 20.0 * (1.0 - x2 / 42.0 * (1.0 - x2 / 72.0 * (1.0 - x2 / 110.0)))))
}

fn tone(rate: u32, hz: u32, ms: f64, amp: f32) -> Arc<Pcm> {
    let n = (ms * f64::from(rate) / 1000.0) as usize;
    Arc::new(Pcm {
        rate,
        samples: (0..n as u64)
            .map(|i| {
                // The phase exactly, in integers.
                let turns = (u64::from(hz) * i % u64::from(rate)) as f64 / f64::from(rate);
                amp * sin_turns(turns) as f32
            })
            .collect(),
    })
}

fn cue(id: u64, start: f64, end: f64, pcm: &Arc<Pcm>) -> Cue {
    Cue {
        id,
        start_ms: start,
        end_ms: end,
        offset_ms: 0.0,
        volume: 1.0,
        looping: false,
        clip: Clip::Wave(pcm.clone()),
        name: format!("c{id}"),
    }
}

/// A movie-like timeline: 11025 and 22050 Hz sounds, overlapping, an offset, a loop
/// stopped early, a quiet one, and the end fade.
fn timeline() -> Arc<Timeline> {
    let a = tone(11025, 440, 700.0, 0.5);
    let b = tone(22050, 660, 300.0, 0.6);
    let c = tone(11025, 220, 250.0, 0.4);
    let mut cues = vec![
        cue(1, 100.0, 800.0, &a),
        cue(2, 400.0, 700.0, &b),
        Cue {
            offset_ms: 150.0,
            ..cue(3, 900.0, 1500.0, &a)
        },
        Cue {
            looping: true,
            ..cue(4, 1000.0, 2600.0, &c)
        },
        Cue {
            volume: 0.25,
            ..cue(5, 1200.0, 1500.0, &b)
        },
    ];
    // A loud pile-up that saturates.
    for k in 0..6 {
        cues.push(Cue {
            volume: 1.0,
            ..cue(10 + k, 2000.0, 2300.0, &b)
        });
    }
    Arc::new(Timeline::new(
        cues,
        Some(Fade {
            start_ms: 2400.0,
            duration_ms: 3000.0,
        }),
        5400.0,
    ))
}

fn fnv(samples: &[f32]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &s in samples {
        for b in wav::to_i16(s).to_le_bytes() {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    h
}

#[test]
fn golden_mix() {
    let tl = timeline();
    let mut m = Mixer::new(tl.clone(), 44100, None);
    let s = m.render_range(0.0, tl.end_ms);
    assert_eq!(s.len(), 2 * 44100 * 54 / 10);
    let h = fnv(&s);
    eprintln!("golden hash {h:#018x}");
    assert_eq!(
        h, GOLDEN,
        "the mix changed: if on purpose, update GOLDEN to {h:#018x}"
    );
}

/// FNV-1a of the 16-bit output of [`golden_mix`]. Waves only: MIDI goes through
/// `rustysynth`, which uses the platform's libm.
const GOLDEN: u64 = 0xa457_b154_ed73_6d89;

#[test]
fn any_range_renders_the_same() {
    let tl = timeline();
    let full = Mixer::new(tl.clone(), 44100, None).render_range(0.0, tl.end_ms);
    let mut m = Mixer::new(tl.clone(), 44100, None);
    // Out of order, odd sizes.
    for (a, len) in [
        (100_000u64, 777usize),
        (3, 5000),
        (44_100, 1),
        (200_001, 9999),
    ] {
        let mut out = vec![0f32; 2 * len];
        m.render(a, &mut out);
        assert_eq!(&out[..], &full[2 * a as usize..2 * (a as usize + len)]);
    }
}

#[test]
fn engine_rules() {
    let tl = timeline();
    let s = Mixer::new(tl.clone(), 44100, None).render_range(0.0, tl.end_ms);
    let peak = |a: f64, b: f64| {
        s[2 * (a * 44.1) as usize..2 * (b * 44.1) as usize]
            .iter()
            .fold(0f32, |m, v| m.max(v.abs()))
    };
    // Silence before the first cue; mono waves are the same on both sides.
    assert_eq!(peak(0.0, 99.0), 0.0);
    assert!(s.chunks(2).all(|f| f[0] == f[1]));
    // Cue 1 alone: its amplitude.
    assert!((peak(150.0, 390.0) - 0.5).abs() < 0.01);
    // Cue 5 at a quarter volume, on top of cues 3 and 4.
    assert!(peak(1200.0, 1500.0) < 0.5 + 0.4 + 0.6 * 0.25 + 0.01);
    // The loop goes on past its sound's length (250 ms), until stopped at 2.6 s.
    assert!(peak(2350.0, 2390.0) > 0.35);
    // Saturated at full scale, not wrapped.
    assert_eq!(peak(2000.0, 2300.0), 1.0);
    // The fade: the first step at its start (11/12), nothing at the end.
    assert!((peak(2400.0, 2600.0) - 0.4 * 11.0 / 12.0).abs() < 0.01);
    assert_eq!(peak(2600.0, 5400.0), 0.0);
}

#[test]
fn saturates_before_the_master_volume() {
    // A pile-up during the end fade: the wave device saturates its mix, then applies the
    // master volume, so the peak is the fade's level, not full scale.
    let b = tone(22050, 660, 300.0, 0.6);
    let cues: Vec<Cue> = (0..6).map(|k| cue(k, 0.0, 300.0, &b)).collect();
    let fade = Fade {
        start_ms: 0.0,
        duration_ms: 3000.0,
    };
    let tl = Arc::new(Timeline::new(cues, Some(fade), 3000.0));
    let s = Mixer::new(tl.clone(), 44100, None).render_range(0.0, 240.0);
    let peak = s.iter().fold(0f32, |m, v| m.max(v.abs()));
    assert!((peak - 11.0 / 12.0).abs() < 1e-3, "{peak}");
}

/// A MIDI cue: a note every 100 ms on program 0, looping every second.
fn midi_timeline() -> Arc<Timeline> {
    use mm_audio::mids::{MidiEvent, MidiStream};
    let ev = |t: u64, status: u8, d0: u8, d1: u8| MidiEvent {
        time_ms: t,
        status,
        data: [d0, d1],
        len: if status & 0xF0 == 0xC0 { 2 } else { 3 },
    };
    // Program 0, volume, chorus and reverb sends up (their state is what a reset keeps).
    let mut events = vec![
        ev(0, 0xC0, 0, 0),
        ev(0, 0xB0, 7, 100),
        ev(0, 0xB0, 93, 127),
        ev(0, 0xB0, 91, 127),
    ];
    for k in 0..10u64 {
        events.push(ev(k * 100, 0x90, 60 + k as u8, 100));
        events.push(ev(k * 100 + 80, 0x80, 60 + k as u8, 0));
    }
    let stream = Arc::new(MidiStream {
        events,
        duration_ms: 1000,
    });
    let cue = Cue {
        looping: true,
        clip: Clip::Midi(stream),
        ..cue(1, 0.0, 3000.0, &tone(11025, 440, 10.0, 0.1))
    };
    Arc::new(Timeline::new(vec![cue], None, 3000.0))
}

#[test]
fn midi_from_a_start_does_not_depend_on_history() {
    let font = mm_audio::soundfont::parse(&mm_audio::soundfont::test_font()).unwrap();
    let tl = midi_timeline();
    let fresh = |realtime: bool| {
        let mut m = Mixer::new(tl.clone(), 44100, Some(&font));
        assert!(m.midi_notice.is_none());
        if realtime {
            m.set_realtime();
        }
        m
    };
    let from = 44_100 + 123; // a second in, mid-note
    let mut want = vec![0f32; 2 * 20_000];
    fresh(false).render(from, &mut want);
    assert!(
        want.iter().any(|&v| v.abs() > 1e-3),
        "the test font is heard"
    );
    for realtime in [false, true] {
        // Render elsewhere first (notes, reverb and chorus running), then jump.
        let mut m = fresh(realtime);
        let mut junk = vec![0f32; 2 * 30_000];
        for at in [5_000, 90_000] {
            m.render(at, &mut junk);
            if realtime {
                // What the real-time controller does off the audio thread.
                let bus = m.midi_mut().unwrap();
                let _ = bus.take_retired();
                if bus.wants_spare() {
                    let (f, rate) = bus.factory();
                    bus.give_spare(mm_audio::synth::new_synth(&f, rate).unwrap());
                }
            }
        }
        let mut got = vec![0f32; 2 * 20_000];
        m.render(from, &mut got);
        assert_eq!(got, want, "realtime {realtime}");
    }
    // Real time without a spare falls back to Synthesizer::reset, which keeps the
    // chorus phase: close, but not the same.
    let mut m = fresh(true);
    let mut junk = vec![0f32; 2 * 30_000];
    m.render(5_000, &mut junk);
    m.render(90_000, &mut junk);
    let mut got = vec![0f32; 2 * 20_000];
    m.render(from, &mut got);
    assert_ne!(got, want);
}

/// The test font with its sample's rate set to `rate` Hz.
fn font_at_rate(rate: u32) -> Vec<u8> {
    let mut f = mm_audio::soundfont::test_font();
    let at = f.windows(4).position(|w| w == b"shdr").unwrap() + 8 + 20 + 16;
    f[at..at + 4].copy_from_slice(&rate.to_le_bytes());
    f
}

/// A timeline playing `events` (MIDI only).
fn midi_only(events: Vec<mm_audio::mids::MidiEvent>) -> Arc<Timeline> {
    let stream = Arc::new(mm_audio::mids::MidiStream {
        events,
        duration_ms: 1000,
    });
    let cue = Cue {
        clip: Clip::Midi(stream),
        ..cue(1, 0.0, 1000.0, &tone(11025, 440, 10.0, 0.1))
    };
    Arc::new(Timeline::new(vec![cue], None, 1000.0))
}

/// `f` with the body of its `pdta` sub-chunk `id` replaced by `body`.
fn with_chunk(f: &[u8], id: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let at = f.windows(4).position(|w| w == id).unwrap();
    let size = |g: &[u8], at: usize| u32::from_le_bytes(g[at..at + 4].try_into().unwrap());
    let old = size(f, at + 4) as usize;
    let mut g = f[..at + 4].to_vec();
    g.extend((body.len() as u32).to_le_bytes());
    g.extend(body);
    g.extend(&f[at + 8 + old..]);
    let pdta = g.windows(4).position(|w| w == b"pdta").unwrap();
    for at in [pdta - 4, 4] {
        let n = size(&g, at) + body.len() as u32 - old as u32;
        g[at..at + 4].copy_from_slice(&n.to_le_bytes());
    }
    g
}

#[test]
fn a_synthesizer_going_to_infinity_is_silenced() {
    // The test font's instrument zone with a modulation LFO to volume of 1613 dB (found
    // by fuzzing): within a few blocks rustysynth's gain overflows, then NaN.
    let gens: Vec<u8> = [(13u16, 16129u16), (54, 1), (53, 0), (0, 0)]
        .iter()
        .flat_map(|&(op, v)| [op.to_le_bytes(), v.to_le_bytes()].concat())
        .collect();
    let f = with_chunk(&mm_audio::soundfont::test_font(), b"igen", &gens);
    let f = with_chunk(&f, b"ibag", &[0, 0, 0, 0, 3, 0, 0, 0]);
    let font = mm_audio::soundfont::parse(&f).unwrap();
    let mut m = Mixer::new(midi_timeline(), 44100, Some(&font));
    assert!(m.midi_notice.is_none());
    let mut out = vec![0f32; 2 * 4096];
    for k in 0..20 {
        m.render(k * 4096, &mut out);
        assert!(out.iter().all(|v| v.is_finite() && v.abs() <= 1.0));
    }
    assert!(m.midi_failed());
}

fn ev(status: u8, d0: u8, d1: u8) -> mm_audio::mids::MidiEvent {
    mm_audio::mids::MidiEvent {
        time_ms: 0,
        status,
        data: [d0, d1],
        len: 3,
    }
}

// Runs everywhere: notes that would make rustysynth panic (an abort on wasm, where
// nothing can catch it) are never struck, and the others are played.
#[test]
fn notes_that_would_step_past_their_samples_are_left_out() {
    // The sample's rate at ~16.8 MHz (found by fuzzing): rustysynth loads it, but its
    // oscillator then steps past the 48-sample loop and out of the sample data.
    let e = mm_audio::soundfont::parse(&font_at_rate(0x0100_5622)).unwrap_err();
    assert!(e.contains("sample rate"), "{e}");
    let e = mm_audio::soundfont::parse(&font_at_rate(0x8000_0000)).unwrap_err();
    assert!(e.contains("sample rate"), "{e}");
    // 384 kHz loads, and plays middle C at 44.1 kHz (8.7 samples a step), but not the
    // top key (420 a step), nor middle C with the wheel up at a bend range of 36 (71 a
    // step).
    let font = mm_audio::soundfont::parse(&font_at_rate(384_000)).unwrap();
    let play = |events: Vec<mm_audio::mids::MidiEvent>| {
        let mut m = Mixer::new(midi_only(events), 44100, Some(&font));
        assert!(m.midi_notice.is_none());
        let mut out = vec![0f32; 2 * 8192];
        m.render(0, &mut out);
        assert!(!m.midi_failed());
        (m.midi_left_out, out)
    };
    let heard = |o: &[f32]| o.iter().any(|v| v.abs() > 1e-3);
    let bend = [ev(0xB0, 101, 0), ev(0xB0, 100, 0), ev(0xB0, 6, 36)];
    let at = |time_ms, e| mm_audio::mids::MidiEvent { time_ms, ..e };
    let c = ev(0x90, 60, 100);
    let (left, plain) = play(vec![c]);
    assert_eq!(left, (0, 0), "nothing to guard");
    assert!(heard(&plain));
    // The top key is left out, and middle C sounds just as it does alone.
    let (left, out) = play(vec![ev(0x90, 127, 100), c]);
    assert_eq!(left, (1, 2));
    assert_eq!(out, plain);
    let (left, out) = play(vec![ev(0x90, 127, 100)]);
    assert_eq!(left, (1, 1));
    assert!(!heard(&out));
    // A wide bend range harms nothing while the wheel is centred ...
    let with = |more: &[mm_audio::mids::MidiEvent]| [&bend[..], more].concat();
    let (left, out) = play(with(&[c]));
    assert_eq!((left, out == plain), ((0, 1), true));
    // ... is refused with the wheel up, not down, and only on that channel.
    let (up, down) = (ev(0xE0, 127, 127), ev(0xE0, 0, 0));
    assert_eq!(play(with(&[up, c])).0, (1, 1));
    let (left, out) = play(with(&[down, c]));
    assert!(left == (0, 1) && heard(&out));
    assert_eq!(play(with(&[up, c, ev(0x91, 60, 100)])).0, (1, 2));
    // The wheel going up under a sounding note silences it first.
    let (left, out) = play(with(&[c, at(60, up)]));
    assert_eq!(left, (0, 1));
    assert!(heard(&out[..2 * 2000]));
    // ... for good: what is struck once it is back sounds.
    let (left, out) = play(with(&[c, at(40, up), at(60, ev(0xE0, 0, 64)), at(80, c)]));
    assert_eq!(left, (0, 2));
    assert!(heard(&out[2 * 5000..]));
    // Coarse tuning up by 63 semitones does the same; down by 64 does nothing bad.
    let tune = |v| vec![ev(0xB0, 101, 0), ev(0xB0, 100, 2), ev(0xB0, 6, v), c];
    assert_eq!(play(tune(127)).0, (1, 1));
    assert_eq!(play(tune(0)).0, (0, 1));
    // A note-off (velocity 0) strikes nothing.
    assert_eq!(play(vec![ev(0x90, 127, 0)]).0, (0, 0));
}

#[test]
fn guarded_music_never_fails_the_synthesizer() {
    // Any messages at all, started anywhere: nothing catches a panic here but the mixer,
    // which would say so.
    let mut x = 0x2545_F491_4F6C_DD1Du64;
    let mut rnd = |n: u64| {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        (x >> 11) % n
    };
    let mut left = 0;
    for rate in [22_050, 96_000, 384_000] {
        let font = mm_audio::soundfont::parse(&font_at_rate(rate)).unwrap();
        for _ in 0..60 {
            let mut events = Vec::new();
            for i in 0..400u64 {
                let ch = rnd(2) as u8;
                let v = rnd(128) as u8;
                let e = match rnd(8) {
                    0 => ev(0xB0 | ch, 101, rnd(2) as u8),
                    1 => ev(0xB0 | ch, 100, rnd(3) as u8),
                    2 => ev(0xB0 | ch, [6, 38][rnd(2) as usize], v),
                    3 => ev(0xE0 | ch, rnd(128) as u8, v),
                    4 => ev(0xB0 | ch, [0, 1, 98, 120, 121, 123][rnd(6) as usize], v),
                    5 => ev(0xC0 | ch, rnd(3) as u8, 0),
                    _ => ev(0x90 | ch, v, rnd(128) as u8),
                };
                events.push(mm_audio::mids::MidiEvent {
                    time_ms: i * 2,
                    ..e
                });
            }
            let mut m = Mixer::new(midi_only(events), 16_000, Some(&font));
            left += m.midi_left_out.0;
            let mut out = vec![0f32; 2 * 4096];
            for at in [0, 4096, 8192, 5000, 3] {
                m.render(at, &mut out);
                assert!(!m.midi_failed());
            }
        }
    }
    assert!(left > 100, "{left}");
}
