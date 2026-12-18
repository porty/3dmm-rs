//! The software mixer: renders a [`Timeline`] at any position, deterministically.
//!
//! Output is stereo interleaved `f32` at the mixer's rate, frame `n` being movie time
//! `n / rate` seconds. Waves are a pure function of time (each voice is resampled at its
//! exact position, [`Kernel`]), so rendering a range gives the same samples whatever
//! was rendered before. MIDI goes through a synthesizer, which has state: rendering
//! is continuous from a starting frame, and starting anywhere else starts a fresh
//! synthesizer and catches the streams up as Kauai does when a stream resumes (no notes
//! restruck; see [`crate::synth`]), so the output from a given start is always the same.
//!
//! The mix is mono for waves (AudioMan mixed to 22050 Hz mono), saturated at full scale
//! as the 16-bit mixer did and then scaled by the master volume (the wave device's
//! volume), with the MIDI synthesizer's stereo on top at its own device volume; the sum
//! saturates again at the output.

use std::collections::HashMap;
use std::sync::Arc;

use rustysynth::SoundFont;

use crate::resample::{Kernel, TAPS};
use crate::soundfont::{MidiReach, NoteGuard, check_playable};
use crate::synth::MidiBus;
use crate::timeline::{Clip, Timeline};

/// Frames rendered at a time internally.
const BLOCK: usize = 512;

pub struct Mixer {
    tl: Arc<Timeline>,
    rate: u32,
    kernels: HashMap<u32, Kernel>,
    /// Wave cues: (index in `tl.cues`, first frame, end frame), by first frame.
    waves: Vec<(usize, u64, u64)>,
    /// `max_end[i]`: the latest end among `waves[..=i]`.
    max_end: Vec<u64>,
    midi: Option<MidiBus>,
    /// Why MIDI is not heard, if it isn't.
    pub midi_notice: Option<String>,
    /// Struck notes of the music the synthesizer can't play on this font without
    /// reading outside its samples, left out ([`crate::soundfont::NoteGuard`]), and how
    /// many there are in all (0, 0 when the music needs no such care).
    pub midi_left_out: (usize, usize),
    /// The frame after the last one rendered.
    next: Option<u64>,
    /// The synthesizer panicked or produced a non-finite sample (a bad SoundFont): MIDI
    /// is silent from then on.
    midi_failed: bool,
}

impl Mixer {
    /// A mixer for `tl` at `rate` Hz; MIDI needs a SoundFont.
    pub fn new(tl: Arc<Timeline>, rate: u32, font: Option<&Arc<SoundFont>>) -> Mixer {
        let rate = rate.clamp(8000, 192_000);
        let frame = |ms: f64| (ms.max(0.0) * f64::from(rate) / 1000.0).round() as u64;
        let mut waves: Vec<(usize, u64, u64)> = tl
            .cues
            .iter()
            .enumerate()
            .filter(|(_, c)| matches!(c.clip, Clip::Wave(_)) && c.volume > 0.0)
            .map(|(i, c)| (i, frame(c.start_ms), frame(c.end_ms)))
            .filter(|&(_, a, b)| b > a)
            .collect();
        waves.sort_by_key(|&(i, a, _)| (a, i));
        let mut max_end = Vec::with_capacity(waves.len());
        let mut m = 0;
        for w in &waves {
            m = m.max(w.2);
            max_end.push(m);
        }
        let mut kernels = HashMap::new();
        for c in &tl.cues {
            if let Clip::Wave(p) = &c.clip {
                kernels
                    .entry(p.rate)
                    .or_insert_with(|| Kernel::new(p.rate, rate));
            }
        }
        let mut midi_left_out = (0, 0);
        let (midi, midi_notice) = if !tl.has_midi() {
            (None, None)
        } else {
            match font {
                None => (
                    None,
                    Some("MIDI music is not played: no SoundFont (see docs/audio.md)".into()),
                ),
                Some(f) => {
                    // Before playing: whether any note of this music could make the
                    // synthesizer read outside its sample data (a panic, an abort on
                    // wasm) at this rate. If so, each is checked as it is struck.
                    let stream = |cue: usize| match tl.cues.get(cue).map(|c| &c.clip) {
                        Some(Clip::Midi(m)) => &m.events[..],
                        _ => &[],
                    };
                    let reach = MidiReach::of((0..tl.cues.len()).flat_map(stream));
                    let safe = check_playable(f, rate, &reach).is_ok();
                    match MidiBus::new(f, rate) {
                        Ok(mut b) => {
                            if !safe {
                                b.guard_notes();
                                // Near enough: each song heard, once through.
                                midi_left_out = NoteGuard::new(f, rate)
                                    .count(tl.midi.iter().flat_map(|s| stream(s.cue)));
                            }
                            (Some(b), None)
                        }
                        Err(e) => (None, Some(format!("MIDI music is not played: {e}"))),
                    }
                }
            }
        };
        Mixer {
            tl,
            rate,
            kernels,
            waves,
            max_end,
            midi,
            midi_notice,
            midi_left_out,
            next: None,
            midi_failed: false,
        }
    }

    pub fn rate(&self) -> u32 {
        self.rate
    }

    /// Real time: [`render`](Self::render) never allocates or frees (see
    /// [`MidiBus::set_realtime`]). Call before handing the mixer to the audio thread.
    pub fn set_realtime(&mut self) {
        if let Some(m) = self.midi.as_mut() {
            m.set_realtime(true);
        }
    }

    /// Whether the MIDI synthesizer failed (panicked, or went to infinities or NaN, on
    /// its SoundFont) and was silenced.
    pub fn midi_failed(&self) -> bool {
        self.midi_failed
    }

    /// As if the synthesizer had panicked (tests).
    #[cfg(test)]
    pub(crate) fn fail_midi(&mut self) {
        self.midi_failed = true;
    }

    /// Make the next [`render`](Self::render) a fresh start (MIDI restarted, as after a
    /// seek) even if it continues the last one.
    pub fn restart(&mut self) {
        self.next = None;
    }

    /// The MIDI bus, if MIDI is played.
    pub fn midi_mut(&mut self) -> Option<&mut MidiBus> {
        self.midi.as_mut()
    }

    pub fn timeline(&self) -> &Arc<Timeline> {
        &self.tl
    }

    /// Frames in the whole movie.
    pub fn total_frames(&self) -> u64 {
        (self.tl.end_ms.max(0.0) * f64::from(self.rate) / 1000.0).round() as u64
    }

    /// The frame at movie time `ms`.
    pub fn frame_at(&self, ms: f64) -> u64 {
        (ms.max(0.0) * f64::from(self.rate) / 1000.0).round() as u64
    }

    /// Render frames `n0 ..` into `out` (stereo interleaved; overwritten).
    pub fn render(&mut self, n0: u64, out: &mut [f32]) {
        let continuous = self.next == Some(n0);
        out.fill(0.0);
        let frames = out.len() / 2;
        let rate = f64::from(self.rate);
        let tl = self.tl.clone();
        let gain = |n: u64| tl.master_gain(n as f64 * 1000.0 / rate);
        let mut done = 0;
        let mut first = !continuous;
        while done < frames {
            let len = (frames - done).min(BLOCK);
            let a = n0 + done as u64;
            let block = &mut out[2 * done..2 * (done + len)];
            self.mix_waves(a, block);
            // The wave device saturates its mix, then applies its volume (the master
            // volume, `SetMixerVolume`); the MIDI device has its own volume.
            for (k, f) in block.as_chunks_mut::<2>().0.iter_mut().enumerate() {
                let v = f[0].clamp(-1.0, 1.0) * gain(a + k as u64);
                f[0] = v;
                f[1] = v;
            }
            if let Some(m) = self.midi.as_mut()
                && !self.midi_failed
            {
                // A last resort where panics unwind (what is played is checked,
                // `soundfont::check_playable` and `NoteGuard`): if rustysynth still panics, MIDI goes
                // silent rather than the audio thread dying. On wasm a panic aborts.
                let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    m.render(&tl, a, block, !first, &gain)
                }));
                // A font can also drive it to infinities or NaN (extreme filter,
                // envelope or modulation values): silenced as well, and never sent out.
                let finite = block.iter().all(|v| v.is_finite());
                if !finite {
                    for v in block.iter_mut().filter(|v| !v.is_finite()) {
                        *v = 0.0;
                    }
                }
                self.midi_failed = r.is_err() || !finite;
            }
            first = false;
            done += len;
        }
        for s in out.iter_mut() {
            *s = s.clamp(-1.0, 1.0);
        }
        self.next = Some(n0 + frames as u64);
    }

    /// Add the waves heard in frames `a..` to `block` (mono, in both channels), at their
    /// cue volumes.
    fn mix_waves(&self, a: u64, block: &mut [f32]) {
        let len = (block.len() / 2) as u64;
        let b = a + len;
        let rate = f64::from(self.rate);
        // Cues starting before b, scanned back while some may still be playing at a.
        let hi = self.waves.partition_point(|w| w.1 < b);
        for j in (0..hi).rev() {
            if self.max_end[j] <= a {
                break;
            }
            let (ci, s, e) = self.waves[j];
            if e <= a {
                continue;
            }
            let c = &self.tl.cues[ci];
            let Clip::Wave(p) = &c.clip else { continue };
            let Some(kernel) = self.kernels.get(&p.rate) else {
                continue;
            };
            let n_src = p.samples.len() as f64;
            if n_src == 0.0 {
                continue;
            }
            let from = a.max(s);
            let to = b.min(e);
            for n in from..to {
                // Source position: exact for every frame (no accumulated error).
                let t = n as f64 * 1000.0 / rate;
                let mut x = (c.offset_ms + (t - c.start_ms)) * f64::from(p.rate) / 1000.0;
                if c.looping {
                    x = x.rem_euclid(n_src);
                } else if x >= n_src + TAPS as f64 {
                    break;
                }
                let v = kernel.sample(&p.samples, x, c.looping) * c.volume;
                let k = (n - a) as usize;
                block[2 * k] += v;
                block[2 * k + 1] += v;
            }
        }
    }

    /// Render the whole movie (or `from_ms..to_ms`) to stereo interleaved samples.
    pub fn render_range(&mut self, from_ms: f64, to_ms: f64) -> Vec<f32> {
        let a = self.frame_at(from_ms);
        let b = self.frame_at(to_ms).max(a);
        let mut out = vec![0f32; 2 * (b - a) as usize];
        let chunk = 2 * 4096;
        let mut n = a;
        for c in out.chunks_mut(chunk) {
            self.render(n, c);
            n += (c.len() / 2) as u64;
        }
        out
    }
}
