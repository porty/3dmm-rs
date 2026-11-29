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
        - x2 / 6.0
            * (1.0 - x2 / 20.0 * (1.0 - x2 / 42.0 * (1.0 - x2 / 72.0 * (1.0 - x2 / 110.0)))))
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
