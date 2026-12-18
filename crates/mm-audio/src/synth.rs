//! The MIDI device: a SoundFont synthesizer (`rustysynth`) playing the timeline's
//! [`MidiSegment`]s the way Kauai's `MSMIX` plays midi streams.
//!
//! - Entering a segment whose stream is not the one playing stops the old stream
//!   (`midiOutReset`: notes released, controllers reset, channel pressure and pitch
//!   wheel centred, as `MISI::_Reset` does), then catches the new stream's programs,
//!   controllers, pitch wheel and channel pressure up to its position without striking
//!   notes (`MSMIX::_FGetKeyEvents`), and plays on from there.
//! - A looping stream starts over at its last event's time stamp (`WMS` resubmits the
//!   buffer; the loop period is `MDWS::Dts`).
//! - The volume is the device volume: the segment cue's volume times the master volume,
//!   applied to the synthesizer's output.
//!
//! Events are applied between render calls, which `rustysynth` quantises to its
//! 64-sample blocks (1.5 ms at 44.1 kHz). Rendering is deterministic for a given start:
//! a render that does not continue the previous one starts on a *fresh* synthesizer
//! (`Synthesizer::reset` keeps the chorus' modulation phase, so the output would depend
//! on what was rendered before) and catches the streams up from scratch. In real time
//! ([`MidiBus::set_realtime`]) the bus never allocates: it switches to a spare
//! synthesizer made beforehand off the audio thread, and hands the old one back
//! ([`MidiBus::take_retired`]) to be freed there.

use std::sync::Arc;

use rustysynth::{SoundFont, Synthesizer, SynthesizerSettings};

use crate::mids::{MidiEvent, MidiStream};
use crate::soundfont::{Guarded, NoteGuard};
use crate::timeline::{Clip, MidiSegment, Timeline};

/// The synthesizer's output level relative to waves (rustysynth's master volume). The
/// Windows synthesizer's level is unknown; this matches `mmmovie`'s FluidSynth path
/// (`-g 0.6`) within 0.1 dB on the sample movies, so both engines sound alike.
pub const MIDI_GAIN: f32 = 0.7;

/// Controller slots caught up per channel: 0..120 controllers, program, channel
/// pressure, pitch wheel.
const SLOTS: usize = 123;

struct Current {
    cue: usize,
    stream: Arc<MidiStream>,
    looping: bool,
    /// Next event to play.
    next: usize,
    /// Loops already played.
    loops: u64,
}

/// A new synthesizer for `font` at `rate` Hz, set up as the MIDI bus uses it.
pub fn new_synth(font: &Arc<SoundFont>, rate: u32) -> Result<Box<Synthesizer>, String> {
    let mut settings = SynthesizerSettings::new(rate as i32);
    settings.enable_reverb_and_chorus = true;
    let mut synth = Synthesizer::new(font, &settings).map_err(|e| e.to_string())?;
    synth.set_master_volume(MIDI_GAIN);
    Ok(Box::new(synth))
}

/// The MIDI bus of a mixer.
pub struct MidiBus {
    synth: Box<Synthesizer>,
    /// A fresh synthesizer for the next restart.
    spare: Option<Box<Synthesizer>>,
    /// The one replaced at the last restart, not yet freed (real time).
    retired: Option<Box<Synthesizer>>,
    font: Arc<SoundFont>,
    rate: u32,
    /// `synth` has rendered or played something since it was made.
    used: bool,
    /// Never allocate while rendering.
    realtime: bool,
    cur: Option<Current>,
    /// Keeps notes the synthesizer can't play from it (music that needs it).
    guard: Option<NoteGuard>,
    left: Vec<f32>,
    right: Vec<f32>,
    /// Scratch for the catch-up (`start_stream`), allocated once.
    keys: Vec<usize>,
}

impl MidiBus {
    /// A bus at `rate` Hz (16 kHz to 192 kHz), or why there can't be one.
    pub fn new(font: &Arc<SoundFont>, rate: u32) -> Result<MidiBus, String> {
        Ok(MidiBus {
            synth: new_synth(font, rate)?,
            spare: None,
            retired: None,
            font: font.clone(),
            rate,
            used: false,
            realtime: false,
            cur: None,
            guard: None,
            left: vec![0.0; 256],
            right: vec![0.0; 256],
            keys: Vec::with_capacity(16 * SLOTS),
        })
    }

    /// Leave out the notes that would make the synthesizer read outside its samples: for
    /// music [`check_playable`](crate::soundfont::check_playable) does not pass. Call
    /// before anything is rendered.
    pub fn guard_notes(&mut self) {
        self.guard = Some(NoteGuard::new(&self.font, self.rate));
    }

    /// The SoundFont and rate, to make spares with ([`new_synth`]).
    pub fn factory(&self) -> (Arc<SoundFont>, u32) {
        (self.font.clone(), self.rate)
    }

    /// Real time: rendering never allocates nor frees. A restart then needs a spare
    /// ([`give_spare`](Self::give_spare)); without one it falls back to
    /// `Synthesizer::reset`, which keeps the chorus phase. Makes the first spare.
    pub fn set_realtime(&mut self, on: bool) {
        self.realtime = on;
        if on && self.spare.is_none() {
            self.spare = new_synth(&self.font, self.rate).ok();
        }
    }

    /// Whether a spare synthesizer is wanted.
    pub fn wants_spare(&self) -> bool {
        self.spare.is_none()
    }

    /// Keep `s` as the spare; it is given back if there already is one.
    pub fn give_spare(&mut self, s: Box<Synthesizer>) -> Option<Box<Synthesizer>> {
        if self.spare.is_none() {
            self.spare = Some(s);
            None
        } else {
            Some(s)
        }
    }

    /// The synthesizer replaced by the last restart, to be freed elsewhere.
    pub fn take_retired(&mut self) -> Option<Box<Synthesizer>> {
        self.retired.take()
    }

    /// Start over from silence (before rendering from somewhere else): a fresh
    /// synthesizer, no stream playing.
    pub fn reset(&mut self) {
        self.cur = None;
        if !self.used {
            return;
        }
        // Whichever way, the synthesizer's channels start over below.
        if let Some(g) = &mut self.guard {
            g.reset();
        }
        if self.retired.is_none()
            && let Some(s) = self.spare.take()
        {
            self.retired = Some(std::mem::replace(&mut self.synth, s));
            if !self.realtime {
                self.retired = None;
            }
        } else if !self.realtime
            && let Ok(s) = new_synth(&self.font, self.rate)
        {
            self.synth = s;
        } else {
            self.synth.reset();
            return;
        }
        self.used = false;
    }

    fn send(&mut self, e: &MidiEvent) {
        if !e.is_channel() {
            return;
        }
        let ch = i32::from(e.status & 0x0F);
        let cmd = i32::from(e.status & 0xF0);
        let (d1, d2) = (i32::from(e.data[0] & 0x7F), i32::from(e.data[1] & 0x7F));
        if cmd == 0x90 && d2 == 0 {
            self.message(ch, 0x80, d1, 0);
        } else {
            self.message(ch, cmd, d1, d2);
        }
    }

    /// Everything the synthesizer is told goes through here, past the guard.
    fn message(&mut self, ch: i32, cmd: i32, d1: i32, d2: i32) {
        match self.guard.as_mut().map(|g| g.check(ch, cmd, d1, d2)) {
            Some(Guarded::Drop) => return,
            Some(Guarded::Silence) => self.synth.process_midi_message(ch, 0xB0, 120, 0),
            Some(Guarded::Send) | None => {}
        }
        self.synth.process_midi_message(ch, cmd, d1, d2);
    }

    /// `MISI::_Reset` after a stream stops.
    fn stop_stream(&mut self) {
        if self.cur.take().is_some() {
            self.synth.note_off_all(false);
            for ch in 0..16 {
                self.message(ch, 0xB0, 121, 0);
                self.message(ch, 0xE0, 0, 0x40);
            }
        }
    }

    /// Start `cue`'s stream at `pos_ms`, catching up its controllers.
    fn start_stream(&mut self, tl: &Timeline, seg: &MidiSegment) {
        let c = &tl.cues[seg.cue];
        let Clip::Midi(stream) = &c.clip else { return };
        let dur = stream.duration_ms.max(1) as f64;
        let (loops, pos) = if c.looping {
            let k = (seg.pos_ms / dur).floor().max(0.0);
            (k as u64, seg.pos_ms - k * dur)
        } else {
            (0, seg.pos_ms)
        };
        // _FGetKeyEvents: the latest program, pressure, pitch wheel and controller of
        // each channel before the position, in their order.
        let first = stream.events.partition_point(|e| (e.time_ms as f64) < pos);
        let mut seen = [[false; SLOTS]; 16]; // per channel: 0..120 controllers, 120 program, 121 pressure, 122 pitch
        // At most one per slot: within the capacity, so no allocation.
        let mut keys = std::mem::take(&mut self.keys);
        keys.clear();
        for i in (0..first).rev() {
            let e = &stream.events[i];
            let ch = usize::from(e.status & 0x0F);
            let slot = match e.status & 0xF0 {
                0xB0 if e.data[0] < 120 => usize::from(e.data[0]),
                0xC0 => 120,
                0xD0 => 121,
                0xE0 => 122,
                _ => continue,
            };
            if !seen[ch][slot] {
                seen[ch][slot] = true;
                keys.push(i);
            }
        }
        let stream = stream.clone();
        for &i in keys.iter().rev() {
            let e = stream.events[i];
            self.send(&e);
        }
        self.keys = keys;
        self.cur = Some(Current {
            cue: seg.cue,
            stream,
            looping: c.looping,
            next: first,
            loops,
        });
    }

    /// Play the events due by stream time `pos_ms` (before wrapping).
    fn play_due(&mut self, pos_ms: f64) {
        loop {
            let Some(cur) = self.cur.as_mut() else { return };
            let dur = cur.stream.duration_ms as f64;
            let base = cur.loops as f64 * dur;
            match cur.stream.events.get(cur.next) {
                Some(e) if base + e.time_ms as f64 <= pos_ms => {
                    let e = *e;
                    cur.next += 1;
                    self.send(&e);
                }
                Some(_) => return,
                None => {
                    if cur.looping && dur > 0.0 && pos_ms >= base + dur {
                        cur.loops += 1;
                        cur.next = 0;
                    } else {
                        return;
                    }
                }
            }
        }
    }

    /// When the next event is due (stream ms before wrapping), if any.
    fn next_due(&self) -> Option<f64> {
        let cur = self.cur.as_ref()?;
        let dur = cur.stream.duration_ms as f64;
        let base = cur.loops as f64 * dur;
        match cur.stream.events.get(cur.next) {
            Some(e) => Some(base + e.time_ms as f64),
            None if cur.looping => Some(base + dur),
            None => None,
        }
    }

    /// Render frames `n0..n0 + out.len() / 2` of the timeline (stereo interleaved, added
    /// to `out`), scaled by `gain(frame)`. `continuous` says the previous call ended at
    /// `n0`.
    pub fn render(
        &mut self,
        tl: &Timeline,
        n0: u64,
        out: &mut [f32],
        continuous: bool,
        gain: &dyn Fn(u64) -> f32,
    ) {
        let rate = f64::from(self.rate);
        // Segment bounds in frames, rounded as the mixer rounds cue times.
        let frame = |ms: f64| (ms.max(0.0) * rate / 1000.0).round() as u64;
        if !continuous {
            self.reset();
        }
        self.used = true;
        let end = n0 + (out.len() / 2) as u64;
        let mut n = n0;
        while n < end {
            // The segment at frame n (segments are sorted and disjoint).
            let si = tl.midi.partition_point(|s| frame(s.end_ms) <= n);
            let seg = tl.midi.get(si).filter(|s| frame(s.start_ms) <= n).copied();
            // Stream position at frame k of segment s.
            let pos = |s: &MidiSegment, k: u64| {
                s.pos_ms + (k as f64 - frame(s.start_ms) as f64) * 1000.0 / rate
            };
            match seg {
                Some(s) if self.cur.as_ref().map(|c| c.cue) != Some(s.cue) => {
                    self.stop_stream();
                    let p = pos(&s, n);
                    self.start_stream(tl, &MidiSegment { pos_ms: p, ..s });
                }
                None => self.stop_stream(),
                _ => {}
            }
            // Until the segment changes ...
            let mut stop = match seg {
                Some(s) => frame(s.end_ms),
                None => tl.midi.get(si).map_or(end, |s| frame(s.start_ms)),
            }
            .clamp(n + 1, end);
            // ... or the next event is due.
            if let Some(s) = seg {
                self.play_due(pos(&s, n));
                if let Some(due) = self.next_due() {
                    let k = frame(s.start_ms) as f64 + ((due - s.pos_ms) * rate / 1000.0).ceil();
                    stop = stop.min((k.max(0.0) as u64).max(n + 1));
                }
            }
            let vol = seg.map_or(1.0, |s| tl.cues[s.cue].volume);
            let len = (stop - n) as usize;
            let o = 2 * (n - n0) as usize;
            self.render_into(&mut out[o..o + 2 * len], n, vol, gain);
            n = stop;
        }
    }

    /// The synthesizer's next `out.len() / 2` frames, added to `out` (stereo: unlike the
    /// mono wave mixer, the MIDI synthesizer of the sound card was stereo).
    fn render_into(&mut self, out: &mut [f32], n: u64, vol: f32, gain: &dyn Fn(u64) -> f32) {
        let frames = out.len() / 2;
        let mut done = 0;
        while done < frames {
            let k = (frames - done).min(self.left.len());
            self.synth.render(&mut self.left[..k], &mut self.right[..k]);
            for i in 0..k {
                let g = vol * gain(n + (done + i) as u64);
                out[2 * (done + i)] += self.left[i] * g;
                out[2 * (done + i) + 1] += self.right[i] * g;
            }
            done += k;
        }
    }
}
