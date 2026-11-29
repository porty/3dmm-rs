//! The audio callback ([`Renderer::fill`]) never allocates or frees: checked with a
//! counting global allocator across playing waves and MIDI, a MIDI stream change, a
//! seek (which switches the MIDI bus to its spare synthesizer), a speed change, pause,
//! and a mixer swap.

// A global allocator is an `unsafe impl`; it only forwards to the system allocator.
#![allow(unsafe_code)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::Arc;

use mm_audio::mids::{MidiEvent, MidiStream};
use mm_audio::timeline::{Clip, Cue, Timeline};
use mm_audio::wave::Pcm;
use mm_audio::{Mixer, Renderer, realtime};

struct Counting;

thread_local! {
    /// Count this thread's allocations (only inside `fill`).
    static ARMED: Cell<bool> = const { Cell::new(false) };
    static COUNT: Cell<u64> = const { Cell::new(0) };
}

fn note() {
    // `try_with`: thread-locals may be gone while a thread exits.
    let _ = ARMED.try_with(|a| {
        if a.get() {
            let _ = COUNT.try_with(|c| c.set(c.get() + 1));
        }
    });
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        note();
        unsafe { System.alloc(l) }
    }
    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        note();
        unsafe { System.alloc_zeroed(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        note();
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        note();
        unsafe { System.realloc(p, l, n) }
    }
}

#[global_allocator]
static A: Counting = Counting;

/// Allocations and frees made by one callback.
fn fill_counted(r: &mut Renderer, out: &mut [f32]) -> u64 {
    COUNT.with(|c| c.set(0));
    ARMED.with(|a| a.set(true));
    r.fill(out, 2);
    ARMED.with(|a| a.set(false));
    COUNT.with(|c| c.get())
}

fn midi(notes: u8) -> Clip {
    let ev = |t: u64, status: u8, d0: u8, d1: u8| MidiEvent {
        time_ms: t,
        status,
        data: [d0, d1],
        len: 3,
    };
    let mut events = vec![ev(0, 0xB0, 7, 100), ev(0, 0xB0, 93, 100)];
    for k in 0..notes {
        let t = u64::from(k) * 50;
        events.push(ev(t, 0x90, 60 + k, 100));
        events.push(ev(t + 40, 0x80, 60 + k, 0));
    }
    Clip::Midi(Arc::new(MidiStream {
        events,
        duration_ms: u64::from(notes) * 50,
    }))
}

fn timeline() -> Arc<Timeline> {
    let wave = Clip::Wave(Arc::new(Pcm {
        rate: 11025,
        samples: (0..11025)
            .map(|i| ((i % 50) as f32 / 50.0 - 0.5) * 0.3)
            .collect(),
    }));
    let cue = |id, start_ms, end_ms, clip: &Clip| Cue {
        id,
        start_ms,
        end_ms,
        offset_ms: 0.0,
        volume: 0.8,
        looping: true,
        clip: clip.clone(),
        name: format!("c{id}"),
    };
    // MIDI stream A all along, B on top from 0.5 s to 0.8 s (A resumes after).
    let cues = vec![
        cue(1, 0.0, 3000.0, &midi(10)),
        cue(2, 500.0, 800.0, &midi(4)),
        cue(3, 100.0, 2500.0, &wave),
    ];
    Arc::new(Timeline::new(cues, None, 3000.0))
}

#[test]
fn the_audio_callback_does_not_allocate() {
    let font = mm_audio::soundfont::parse(&mm_audio::soundfont::test_font()).unwrap();
    let tl = timeline();
    let rate = 44_100;
    let (mut c, mut r) = realtime::channel_pair_manual(rate);
    c.load(Mixer::new(tl.clone(), rate, Some(&font)));
    let mut out = vec![0f32; 2 * 441]; // 10 ms callbacks
    let mut t = 0.0;
    let mut pos = 0.0;
    let mut heard = 0f32;
    let mut allocs = Vec::new();
    for k in 0..200 {
        // The UI side, between callbacks (it may allocate).
        r.set_clock(t);
        match k {
            // A seek while playing (MIDI restarts on its spare).
            60 => {
                pos = 300.0;
                c.seek();
            }
            // 2x for a while, then back.
            90 => c.update(pos, true, 2.0),
            110 => c.update(pos, true, 1.0),
            // A new mixer while playing (the old one goes back to be freed here).
            130 => c.load(Mixer::new(tl.clone(), rate, Some(&font))),
            // Paused, then playing again elsewhere.
            150 => c.update(pos, false, 1.0),
            _ => {}
        }
        let playing = !(150..160).contains(&k);
        let speed = if (90..110).contains(&k) { 2.0 } else { 1.0 };
        c.update(pos, playing, speed);
        let n = fill_counted(&mut r, &mut out);
        allocs.push(n);
        heard = heard.max(out.iter().fold(0f32, |m, v| m.max(v.abs())));
        t += 0.010;
        if playing {
            pos += 10.0 * speed;
        }
    }
    c.collect();
    assert!(heard > 0.01, "something played");
    let bad: Vec<(usize, u64)> = allocs
        .iter()
        .copied()
        .enumerate()
        .filter(|&(_, n)| n > 0)
        .collect();
    assert!(bad.is_empty(), "callbacks that allocated or freed: {bad:?}");
}
