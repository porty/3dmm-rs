//! Real-time playback: a [`Controller`] on the UI thread and a [`Renderer`] in the
//! audio callback, joined by two preallocated lock-free queues and a few atomics.
//!
//! - The UI's movie clock is the master. Each UI tick calls [`Controller::update`] with
//!   the position, whether it plays, and the speed. Navigation (a seek, a frame step, a
//!   scene jump) first calls [`Controller::seek`]: the new position is then always sent,
//!   however close it is. Otherwise the controller sends a command only when something
//!   changed, or when the audio is more than [`RESYNC_MS`] (+ latency) away from the
//!   picture, and the renderer jumps there.
//! - Commands are time-stamped ([`Clock`]): the renderer applies one at its next
//!   callback, advanced by the time that passed since it was sent, and leads by the
//!   output latency the backend reports, so what is heard lines up with what is shown.
//! - Small steady drift (the sound card's clock against the system's) is corrected by
//!   reading the mix up to [`MAX_SLEW`] faster or slower, not by jumps. Below
//!   [`DEADBAND_MS`] nothing is corrected, so at 1× the output is normally the mixer's,
//!   sample for sample.
//! - The renderer renders the mixer at the movie's own rate and reads it at `speed`
//!   frames per output frame (linear interpolation): at ½×, 2× and 4× the sound plays
//!   slower or faster, pitch included, like a tape (it stays in sync with the picture;
//!   the mute button silences it).
//! - The callback never blocks, allocates or frees: commands come through an `rtrb`
//!   ring, the volume and mute through atomics, and whatever it replaces (a mixer, a
//!   used MIDI synthesizer) goes back through a second ring to be freed on the UI thread
//!   ([`Controller::collect`]), which also makes the spare synthesizers the MIDI bus
//!   switches to after a seek ([`crate::synth`]). When that ring is full the renderer
//!   leaves the commands that would fill it for a later callback.

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering, fence};

use rtrb::{Consumer, Producer, RingBuffer};
use rustysynth::{SoundFont, Synthesizer};

use crate::mixer::Mixer;

/// Largest difference between the audio and the picture before the audio jumps (ms).
pub const RESYNC_MS: f64 = 150.0;
/// Drift (ms, smoothed) below which the audio's rate is not corrected.
pub const DEADBAND_MS: f64 = 4.0;
/// Largest rate correction for drift (0.5 %, under 9 cents).
pub const MAX_SLEW: f64 = 0.005;
/// Drift is corrected over about this long (s).
const SLEW_TIME_S: f64 = 2.0;

/// Commands the UI can queue before the audio callback takes them.
const CMD_CAP: usize = 256;
/// Objects the callback can hand back before the UI frees them.
const GARBAGE_CAP: usize = 32;

/// The time base of the time stamps, in seconds.
pub enum Clock {
    /// The system's monotonic clock (none on `wasm32-unknown-unknown`, where commands
    /// are then not compensated).
    System,
    /// Set by the caller ([`Renderer::set_clock`]): a virtual device's own time.
    Manual(AtomicU64),
}

impl Clock {
    pub fn now(&self) -> Option<f64> {
        match self {
            Clock::System => system_now(),
            Clock::Manual(t) => Some(f64::from_bits(t.load(Ordering::Relaxed))),
        }
    }
}

#[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
fn system_now() -> Option<f64> {
    use std::sync::OnceLock;
    use std::time::Instant;
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    Some(EPOCH.get_or_init(Instant::now).elapsed().as_secs_f64())
}

#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
fn system_now() -> Option<f64> {
    None
}

enum Cmd {
    Load(Box<Mixer>, u64),
    Unload,
    /// Play from (or pause at) `pos_ms`, shown at clock `at`.
    Transport {
        playing: bool,
        pos_ms: f64,
        at: Option<f64>,
        seq: u64,
        /// A discontinuity (a seek, a resync): nothing rendered before is reused, and
        /// MIDI restarts as from a fresh start.
        jump: bool,
    },
    Speed(f64),
    /// A spare MIDI synthesizer for mixer generation `.0`.
    Spare(u64, Box<Synthesizer>),
}

/// What the renderer hands back to be freed.
enum Garbage {
    // Held only to be dropped on the UI thread.
    #[allow(dead_code)]
    Mixer(Box<Mixer>),
    #[allow(dead_code)]
    Synth(Box<Synthesizer>),
}

/// State shared by both sides.
struct Shared {
    clock: Clock,
    /// Movie time of the next frame the renderer produces (f64 bits).
    pos_ms: AtomicU64,
    /// The last callback that played, under a sequence lock (`cb_seq` odd while
    /// written): the transport command it played under, its first frame's movie time,
    /// its clock (f64 bits, NaN without a clock) and the movie time after it.
    cb_seq: AtomicU64,
    cb_cmd: AtomicU64,
    cb_pos_ms: AtomicU64,
    cb_at: AtomicU64,
    cb_end_ms: AtomicU64,
    /// Rate correction for drift (f64 bits).
    slew: AtomicU64,
    /// The MIDI bus wants a spare synthesizer.
    spare_wanted: AtomicBool,
    /// Output latency the backend reported (f64 bits, ms).
    latency_ms: AtomicU64,
    volume: AtomicU32,
    muted: AtomicBool,
    /// Callbacks so far (to see that the output runs).
    callbacks: AtomicU64,
    /// The generation of the last mixer whose MIDI synthesizer failed (0: none).
    midi_failed: AtomicU64,
}

/// What the last callback that played reports ([`Shared::last_callback`]).
#[derive(Debug, Clone, Copy)]
struct Stamp {
    /// The transport command it played under.
    cmd: u64,
    /// Movie time of its first frame.
    pos_ms: f64,
    /// Its clock, if there is one.
    at: Option<f64>,
    /// Movie time after its last frame.
    end_ms: f64,
}

impl Shared {
    fn f64(a: &AtomicU64) -> f64 {
        f64::from_bits(a.load(Ordering::Relaxed))
    }

    /// The last callback that played, if any (and if a consistent copy is read soon).
    fn last_callback(&self) -> Option<Stamp> {
        for _ in 0..8 {
            let s = self.cb_seq.load(Ordering::Acquire);
            if s & 1 == 1 {
                std::hint::spin_loop();
                continue;
            }
            let cmd = self.cb_cmd.load(Ordering::Relaxed);
            let pos_ms = Self::f64(&self.cb_pos_ms);
            let at = Self::f64(&self.cb_at);
            let end_ms = Self::f64(&self.cb_end_ms);
            // The data loads above must complete before the sequence is read again.
            fence(Ordering::Acquire);
            if self.cb_seq.load(Ordering::Relaxed) == s {
                return (s > 0).then_some(Stamp {
                    cmd,
                    pos_ms,
                    at: at.is_finite().then_some(at),
                    end_ms,
                });
            }
        }
        None
    }

    /// Publish a callback's [`Stamp`] (the renderer is the only writer).
    fn stamp(&self, st: Stamp) {
        self.cb_seq.fetch_add(1, Ordering::Relaxed);
        // The data stores below must not become visible before the odd sequence.
        fence(Ordering::Release);
        self.cb_cmd.store(st.cmd, Ordering::Relaxed);
        self.cb_pos_ms.store(st.pos_ms.to_bits(), Ordering::Relaxed);
        self.cb_at
            .store(st.at.unwrap_or(f64::NAN).to_bits(), Ordering::Relaxed);
        self.cb_end_ms.store(st.end_ms.to_bits(), Ordering::Relaxed);
        self.cb_seq.fetch_add(1, Ordering::Release);
    }
}

/// The UI side.
pub struct Controller {
    tx: Producer<Cmd>,
    /// Commands the ring had no room for yet.
    backlog: VecDeque<Cmd>,
    garbage: Consumer<Garbage>,
    shared: Arc<Shared>,
    rate: u32,
    loaded: bool,
    /// Generation of the loaded mixer.
    generation: u64,
    /// What the loaded mixer's MIDI spares are made with.
    factory: Option<(Arc<SoundFont>, u32)>,
    playing: bool,
    speed: f64,
    /// Where the audio was last put while paused.
    paused_at: Option<f64>,
    /// The next update is a jump ([`seek`](Self::seek)).
    seek: bool,
    /// Transport commands sent.
    seq: u64,
    /// Smoothed drift (ms).
    drift: Option<f64>,
}

/// The audio callback side.
pub struct Renderer {
    rx: Consumer<Cmd>,
    garbage: Producer<Garbage>,
    shared: Arc<Shared>,
    mixer: Option<Box<Mixer>>,
    generation: u64,
    /// The last transport command applied.
    cmd: u64,
    /// A spare was asked for and has not come yet.
    spare_asked: bool,
    playing: bool,
    speed: f64,
    /// Read position in mixer frames.
    pos: f64,
    buf: Vec<f32>,
    /// Mixer frame of `buf[0..2]`, and frames in `buf`.
    buf_start: u64,
    buf_len: usize,
    /// Volume as last applied (ramped per callback to avoid clicks).
    gain: f32,
}

/// Frames the renderer asks the mixer for at a time.
const CHUNK: usize = 1024;

/// A controller and renderer for an output at `rate` Hz, time-stamped with the system
/// clock.
pub fn channel_pair(rate: u32) -> (Controller, Renderer) {
    channel_pair_with(rate, Clock::System)
}

/// A controller and renderer whose clock is set by the caller ([`Renderer::set_clock`]).
pub fn channel_pair_manual(rate: u32) -> (Controller, Renderer) {
    channel_pair_with(rate, Clock::Manual(AtomicU64::new(0f64.to_bits())))
}

fn channel_pair_with(rate: u32, clock: Clock) -> (Controller, Renderer) {
    let (tx, rx) = RingBuffer::new(CMD_CAP);
    let (gtx, grx) = RingBuffer::new(GARBAGE_CAP);
    let zero = || AtomicU64::new(0f64.to_bits());
    let shared = Arc::new(Shared {
        clock,
        pos_ms: zero(),
        cb_seq: AtomicU64::new(0),
        cb_cmd: AtomicU64::new(0),
        cb_pos_ms: zero(),
        cb_at: zero(),
        cb_end_ms: zero(),
        slew: zero(),
        spare_wanted: AtomicBool::new(false),
        latency_ms: zero(),
        volume: AtomicU32::new(1f32.to_bits()),
        muted: AtomicBool::new(false),
        callbacks: AtomicU64::new(0),
        midi_failed: AtomicU64::new(0),
    });
    (
        Controller {
            tx,
            backlog: VecDeque::new(),
            garbage: grx,
            shared: shared.clone(),
            rate,
            loaded: false,
            generation: 0,
            factory: None,
            playing: false,
            speed: 1.0,
            paused_at: None,
            seek: false,
            seq: 0,
            drift: None,
        },
        Renderer {
            rx,
            garbage: gtx,
            shared,
            mixer: None,
            generation: 0,
            cmd: 0,
            spare_asked: false,
            playing: false,
            speed: 1.0,
            pos: 0.0,
            buf: vec![0.0; 2 * (CHUNK + 1)],
            buf_start: 0,
            buf_len: 0,
            gain: 1.0,
        },
    )
}

impl Controller {
    /// The output rate: mixers must be made at it.
    pub fn rate(&self) -> u32 {
        self.rate
    }

    fn send(&mut self, mut c: Cmd) {
        if self.tx.is_abandoned() {
            // The renderer is gone (its output closed): nobody will take it. Dropped
            // here, mixers included.
            self.backlog.clear();
            return;
        }
        // While the ring is full, a newer command of a kind replaces an older one still
        // waiting (only the last load, position and speed matter): the backlog stays
        // a few commands long however long the renderer is away.
        let replaces = |old: &Cmd| {
            matches!(
                (old, &c),
                (Cmd::Load(..), Cmd::Load(..))
                    | (Cmd::Transport { .. }, Cmd::Transport { .. })
                    | (Cmd::Speed(_), Cmd::Speed(_))
            )
        };
        if let Some(i) = self.backlog.iter().position(replaces)
            && let Some(old) = self.backlog.remove(i)
            && let (Cmd::Transport { jump: true, .. }, Cmd::Transport { jump, .. }) = (&old, &mut c)
        {
            // The jump still has to restart what was rendered.
            *jump = true;
        }
        self.backlog.push_back(c);
        self.flush();
    }

    fn flush(&mut self) {
        while let Some(c) = self.backlog.pop_front() {
            if let Err(rtrb::PushError::Full(c)) = self.tx.push(c) {
                self.backlog.push_front(c);
                return;
            }
        }
    }

    /// Play `mixer` from now on (paused at 0 until the next [`update`](Self::update)).
    pub fn load(&mut self, mut mixer: Mixer) {
        self.collect();
        mixer.set_realtime();
        self.factory = mixer.midi_mut().map(|m| m.factory());
        self.generation += 1;
        self.send(Cmd::Load(Box::new(mixer), self.generation));
        self.loaded = true;
        self.playing = false;
        self.paused_at = None;
        self.drift = None;
    }

    pub fn unload(&mut self) {
        self.send(Cmd::Unload);
        self.loaded = false;
        self.factory = None;
        self.collect();
    }

    /// Free what the renderer is done with, make the MIDI spare it asks for, and send
    /// what is queued.
    pub fn collect(&mut self) {
        while let Ok(g) = self.garbage.pop() {
            drop(g);
        }
        if self.shared.spare_wanted.swap(false, Ordering::AcqRel)
            && let Some((font, rate)) = &self.factory
            && let Ok(s) = crate::synth::new_synth(font, *rate)
        {
            self.send(Cmd::Spare(self.generation, s));
        }
        self.flush();
    }

    pub fn set_volume(&self, v: f32) {
        let v = if v.is_finite() {
            v.clamp(0.0, 1.0)
        } else {
            1.0
        };
        self.shared.volume.store(v.to_bits(), Ordering::Relaxed);
    }

    pub fn volume(&self) -> f32 {
        f32::from_bits(self.shared.volume.load(Ordering::Relaxed))
    }

    pub fn set_muted(&self, m: bool) {
        self.shared.muted.store(m, Ordering::Relaxed);
    }

    pub fn muted(&self) -> bool {
        self.shared.muted.load(Ordering::Relaxed)
    }

    /// Movie time the audio has rendered to (ahead of what is heard by the latency).
    pub fn audio_pos_ms(&self) -> f64 {
        Shared::f64(&self.shared.pos_ms)
    }

    pub fn latency_ms(&self) -> f64 {
        Shared::f64(&self.shared.latency_ms)
    }

    /// Audio callbacks so far.
    pub fn callbacks(&self) -> u64 {
        self.shared.callbacks.load(Ordering::Relaxed)
    }

    /// Whether the loaded mixer's MIDI synthesizer failed while playing and was
    /// silenced ([`Mixer::midi_failed`]; fonts are checked before playing, so this is a
    /// last resort where panics unwind).
    pub fn midi_failed(&self) -> bool {
        self.loaded && self.shared.midi_failed.load(Ordering::Relaxed) == self.generation
    }

    /// The current rate correction for drift (0 when in sync).
    pub fn slew(&self) -> f64 {
        Shared::f64(&self.shared.slew)
    }

    /// The position of the next [`update`](Self::update) is a jump (a seek, a frame step,
    /// a scene jump): it is sent whatever the drift.
    pub fn seek(&mut self) {
        self.seek = true;
    }

    fn set_slew(&self, s: f64) {
        self.shared.slew.store(s.to_bits(), Ordering::Relaxed);
    }

    fn transport(&mut self, playing: bool, pos_ms: f64, at: Option<f64>, jump: bool) {
        self.seq += 1;
        self.drift = None;
        self.set_slew(0.0);
        let seq = self.seq;
        self.send(Cmd::Transport {
            playing,
            pos_ms,
            at,
            seq,
            jump,
        });
    }

    /// Follow the picture: `pos_ms` is shown now, `playing` at `speed`.
    pub fn update(&mut self, pos_ms: f64, playing: bool, speed: f64) {
        self.collect();
        if !self.loaded {
            self.seek = false;
            return;
        }
        let speed = if speed.is_finite() && speed > 0.0 {
            speed.clamp(0.0625, 16.0)
        } else {
            1.0
        };
        // A new speed also resends the current position (the drift estimate needs the
        // speed constant since the last callback), but it is not a discontinuity.
        let jump = std::mem::take(&mut self.seek);
        let mut seek = jump;
        if speed != self.speed {
            self.speed = speed;
            self.send(Cmd::Speed(speed));
            seek = true;
        }
        let now = self.shared.clock.now();
        let lead = self.latency_ms() * speed;
        if !playing {
            if self.playing || seek || self.paused_at != Some(pos_ms) {
                self.playing = false;
                self.paused_at = Some(pos_ms);
                self.transport(false, pos_ms, now, jump);
            }
            return;
        }
        if !self.playing || seek {
            self.playing = true;
            self.paused_at = None;
            // The renderer adds the time until its callback and the output latency.
            self.transport(true, pos_ms, now, jump);
            // Until the renderer has seen it, it reports the old position.
            self.shared
                .pos_ms
                .store((pos_ms + lead).to_bits(), Ordering::Relaxed);
            return;
        }
        // Only a callback that played the last transport command says where the audio
        // is: an older one (even while the renderer is applying the command) would make
        // the same jump twice.
        let Some(cb) = self.shared.last_callback().filter(|cb| cb.cmd == self.seq) else {
            return;
        };
        // How far the audio is from where it should be: from the last callback's
        // time-stamped position when there is a clock, else from where it rendered to.
        let (drift, stamped) = match (now, cb.at) {
            (Some(t), Some(at)) => {
                let want = pos_ms - (t - at).max(0.0) * 1000.0 * speed + lead;
                (cb.pos_ms - want, true)
            }
            _ => (cb.end_ms - (pos_ms + lead), false),
        };
        if drift.abs() > RESYNC_MS + lead {
            self.transport(true, pos_ms, now, true);
            self.shared
                .pos_ms
                .store((pos_ms + lead).to_bits(), Ordering::Relaxed);
            return;
        }
        if !stamped {
            return;
        }
        // Slew: smoothed over UI ticks (the UI clock is only frame-accurate).
        let d = match self.drift {
            Some(d) => d + (drift - d) * 0.1,
            None => drift,
        };
        self.drift = Some(d);
        let slewing = self.slew() != 0.0;
        let s = if d.abs() < DEADBAND_MS / if slewing { 2.0 } else { 1.0 } {
            0.0
        } else {
            (-d / (SLEW_TIME_S * 1000.0 * speed)).clamp(-MAX_SLEW, MAX_SLEW)
        };
        self.set_slew(s);
    }
}

impl Renderer {
    /// Called by a backend with the latency between rendering and hearing.
    pub fn set_latency_ms(&self, ms: f64) {
        if ms.is_finite() && ms >= 0.0 {
            self.shared
                .latency_ms
                .store(ms.min(2000.0).to_bits(), Ordering::Relaxed);
        }
    }

    /// A manual clock ([`channel_pair_manual`]): the time of the next callback (s).
    pub fn set_clock(&self, seconds: f64) {
        if let Clock::Manual(t) = &self.shared.clock {
            t.store(seconds.to_bits(), Ordering::Relaxed);
        }
    }

    fn retire(&mut self, g: Garbage) {
        // Callers check for room first; a full ring keeps the object (never freed here).
        if let Err(rtrb::PushError::Full(g)) = self.garbage.push(g) {
            std::mem::forget(g);
        }
    }

    fn commands(&mut self, now: Option<f64>) {
        // Each command hands back at most one object: stop while there is no room.
        while self.garbage.slots() > 0 {
            let Ok(cmd) = self.rx.pop() else { return };
            match cmd {
                Cmd::Load(m, generation) => {
                    if let Some(old) = self.mixer.replace(m) {
                        self.retire(Garbage::Mixer(old));
                    }
                    self.generation = generation;
                    self.spare_asked = false;
                    self.playing = false;
                    self.pos = 0.0;
                    self.buf_len = 0;
                }
                Cmd::Unload => {
                    if let Some(old) = self.mixer.take() {
                        self.retire(Garbage::Mixer(old));
                    }
                    self.playing = false;
                }
                Cmd::Transport {
                    playing,
                    pos_ms,
                    at,
                    seq,
                    jump,
                } => {
                    self.playing = playing;
                    let pos_ms = if playing {
                        // Shown at `at`; this callback is heard after the latency.
                        let waited = match (now, at) {
                            (Some(n), Some(a)) => (n - a).clamp(0.0, 1.0),
                            _ => 0.0,
                        };
                        let lead = Shared::f64(&self.shared.latency_ms);
                        pos_ms + (waited * 1000.0 + lead) * self.speed
                    } else {
                        pos_ms
                    };
                    if let Some(m) = self.mixer.as_mut() {
                        self.pos = (pos_ms.max(0.0) * f64::from(m.rate()) / 1000.0).round();
                        if jump {
                            // Even onto the next frame: as if started there.
                            self.buf_len = 0;
                            m.restart();
                        }
                    }
                    // Published with the next callback's stamp, not before: the
                    // controller must not take an older stamp for this command's.
                    self.cmd = seq;
                }
                Cmd::Speed(s) => self.speed = s,
                Cmd::Spare(generation, s) => {
                    self.spare_asked = false;
                    let s = match self.mixer.as_mut().and_then(|m| m.midi_mut()) {
                        Some(bus) if generation == self.generation => bus.give_spare(s),
                        _ => Some(s),
                    };
                    if let Some(s) = s {
                        self.retire(Garbage::Synth(s));
                    }
                }
            }
        }
    }

    /// Hand back a used MIDI synthesizer and ask for a spare, as needed.
    fn maintain_midi(&mut self) {
        let Some(bus) = self.mixer.as_mut().and_then(|m| m.midi_mut()) else {
            return;
        };
        let retired = if self.garbage.slots() > 0 {
            bus.take_retired()
        } else {
            None
        };
        let wants = bus.wants_spare();
        if let Some(s) = retired {
            self.retire(Garbage::Synth(s));
        }
        if wants && !self.spare_asked {
            self.spare_asked = true;
            self.shared.spare_wanted.store(true, Ordering::Release);
        }
    }

    /// Mixer frames `i` and `i + 1` (stereo), rendering as needed.
    fn frames(&mut self, i: u64) -> ([f32; 2], [f32; 2]) {
        let Some(m) = self.mixer.as_mut() else {
            return ([0.0; 2], [0.0; 2]);
        };
        let end = self.buf_start + self.buf_len as u64;
        if self.buf_len == 0 || i < self.buf_start || i > end + 4 * CHUNK as u64 {
            // A jump: render from there (the mixer catches MIDI up).
            m.render(i, &mut self.buf[..2 * (CHUNK + 1)]);
            self.buf_start = i;
            self.buf_len = CHUNK + 1;
        }
        while i + 1 >= self.buf_start + self.buf_len as u64 {
            // Keep the last frame and render on from the end (continuous).
            let end = self.buf_start + self.buf_len as u64;
            let last = 2 * (self.buf_len - 1);
            self.buf.copy_within(last..last + 2, 0);
            m.render(end, &mut self.buf[2..2 * (CHUNK + 1)]);
            self.buf_start = end - 1;
            self.buf_len = CHUNK + 1;
        }
        let k = 2 * (i - self.buf_start) as usize;
        (
            [self.buf[k], self.buf[k + 1]],
            [self.buf[k + 2], self.buf[k + 3]],
        )
    }

    /// Fill an interleaved output buffer of `channels` channels.
    pub fn fill(&mut self, out: &mut [f32], channels: usize) {
        self.shared.callbacks.fetch_add(1, Ordering::Relaxed);
        let now = self.shared.clock.now();
        self.commands(now);
        let channels = channels.max(1);
        let target = if self.shared.muted.load(Ordering::Relaxed) {
            0.0
        } else {
            f32::from_bits(self.shared.volume.load(Ordering::Relaxed))
        };
        let Some(rate) = self.mixer.as_ref().map(|m| f64::from(m.rate())) else {
            out.fill(0.0);
            self.gain = target;
            return;
        };
        if !self.playing {
            out.fill(0.0);
            self.gain = target;
            self.maintain_midi();
            return;
        }
        let slew = Shared::f64(&self.shared.slew);
        if slew == 0.0 && self.speed == 1.0 {
            // In sync at 1x: back on whole frames, the mixer's samples exactly.
            self.pos = self.pos.round();
        }
        let step = self.speed * (1.0 + slew);
        let p0 = self.pos;
        let frames = out.len() / channels;
        let g0 = self.gain;
        for j in 0..frames {
            let i = self.pos.floor();
            let f = (self.pos - i) as f32;
            let (a, b) = self.frames(i as u64);
            let g = g0 + (target - g0) * (j + 1) as f32 / frames as f32;
            let l = (a[0] + (b[0] - a[0]) * f) * g;
            let r = (a[1] + (b[1] - a[1]) * f) * g;
            let o = &mut out[j * channels..(j + 1) * channels];
            if channels == 1 {
                o[0] = 0.5 * (l + r);
            } else {
                o[0] = l;
                o[1] = r;
                o[2..].fill(0.0);
            }
            self.pos += step;
        }
        out[frames * channels..].fill(0.0);
        self.gain = target;
        if self.mixer.as_ref().is_some_and(|m| m.midi_failed()) {
            self.shared
                .midi_failed
                .store(self.generation, Ordering::Relaxed);
        }
        let ms = |p: f64| p * 1000.0 / rate;
        self.shared
            .pos_ms
            .store(ms(self.pos).to_bits(), Ordering::Relaxed);
        self.shared.stamp(Stamp {
            cmd: self.cmd,
            pos_ms: ms(p0),
            at: now,
            end_ms: ms(self.pos),
        });
        self.maintain_midi();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::timeline::{Clip, Cue, Timeline};
    use crate::wave::Pcm;

    fn mixer() -> Mixer {
        let pcm = Pcm {
            rate: 1000,
            samples: (0..1000).map(|i| (i as f32 * 0.07).sin() * 0.5).collect(),
        };
        let cue = Cue {
            id: 0,
            start_ms: 100.0,
            end_ms: 900.0,
            offset_ms: 0.0,
            volume: 1.0,
            looping: true,
            clip: Clip::Wave(Arc::new(pcm)),
            name: "a".into(),
        };
        Mixer::new(Arc::new(Timeline::new(vec![cue], None, 1000.0)), 8000, None)
    }

    #[test]
    fn realtime_at_1x_matches_the_offline_mix() {
        let offline = mixer().render_range(0.0, 1000.0);
        let (mut c, mut r) = channel_pair_manual(8000);
        c.load(mixer());
        c.update(0.0, true, 1.0);
        let mut got = Vec::new();
        // Odd callback sizes, a mono and a 4-channel device.
        for (k, n) in [100usize, 333, 1024, 7, 2000, 4536].iter().enumerate() {
            let ch = if k == 1 { 4 } else { 2 };
            let mut out = vec![0f32; n * ch];
            r.fill(&mut out, ch);
            for f in out.chunks(ch) {
                got.extend_from_slice(&f[..2]);
            }
        }
        assert_eq!(got.len(), offline.len());
        assert_eq!(got, offline);
        assert!((c.audio_pos_ms() - 1000.0).abs() < 1e-9);
    }

    #[test]
    fn pause_seek_speed_and_mute() {
        let offline = mixer().render_range(0.0, 1000.0);
        let (mut c, mut r) = channel_pair_manual(8000);
        c.load(mixer());
        c.update(500.0, false, 1.0);
        let mut out = vec![1f32; 64];
        r.fill(&mut out, 2);
        assert!(out.iter().all(|&s| s == 0.0), "paused is silent");
        // Seek by playing from elsewhere.
        c.update(250.0, true, 1.0);
        r.fill(&mut out, 2);
        assert_eq!(&out[..], &offline[2 * 2000..2 * 2000 + 64]);
        // 2x reads every other frame.
        r.set_clock(0.004);
        c.update(c.audio_pos_ms(), true, 2.0);
        let at = (c.audio_pos_ms() * 8.0) as usize;
        r.fill(&mut out, 2);
        for j in 0..32 {
            assert_eq!(out[2 * j], offline[2 * (at + 2 * j)]);
        }
        // Mute ramps to silence within one callback.
        c.set_muted(true);
        r.fill(&mut out, 2);
        r.fill(&mut out, 2);
        assert!(out.iter().all(|&s| s == 0.0));
        // A replaced mixer comes back to be freed on this side.
        c.load(mixer());
        r.fill(&mut out, 2);
        c.collect();
    }

    /// One callback of `frames` frames at clock `t`.
    fn fill_at(r: &mut Renderer, t: f64, frames: usize) -> Vec<f32> {
        r.set_clock(t);
        let mut out = vec![0f32; 2 * frames];
        r.fill(&mut out, 2);
        out
    }

    #[test]
    fn small_seeks_while_playing_reach_the_renderer() {
        let offline = mixer().render_range(0.0, 1000.0);
        let (mut c, mut r) = channel_pair_manual(8000);
        c.load(mixer());
        c.update(100.0, true, 1.0);
        fill_at(&mut r, 0.0, 80); // 10 ms
        r.set_clock(0.010);
        c.update(110.0, true, 1.0);
        assert_eq!(c.slew(), 0.0, "in sync");
        // A 40 ms step back: far below the resync threshold, but a seek.
        c.seek();
        c.update(70.0, true, 1.0);
        let out = fill_at(&mut r, 0.010, 80);
        assert_eq!(&out[..], &offline[2 * 560..2 * 640]);
        // Without seek(), the same jump is taken for drift: no jump (only a slight
        // slew), the audio goes on from 80 ms.
        r.set_clock(0.020);
        c.update(40.0, true, 1.0);
        let out = fill_at(&mut r, 0.020, 80);
        assert_eq!(&out[..2], &offline[2 * 640..2 * 641]);
        assert!(c.slew() < 0.0);
    }

    #[test]
    fn commands_are_compensated_for_the_wait_until_the_callback() {
        let offline = mixer().render_range(0.0, 1000.0);
        let (mut c, mut r) = channel_pair_manual(8000);
        c.load(mixer());
        // Shown at t = 1.000 s; the next callback comes at 1.025 s: 25 ms later.
        r.set_clock(1.0);
        c.update(300.0, true, 1.0);
        let out = fill_at(&mut r, 1.025, 64);
        let at = 325 * 8;
        assert_eq!(&out[..], &offline[2 * at..2 * at + 128]);
    }

    #[test]
    fn a_tick_while_the_callback_applies_a_seek_does_not_jump_again() {
        // The UI ticks after the renderer took a seek but before it stamped the
        // callback: the stamp it sees is the one before the seek. 20 trials, the tick
        // at different times and off by up to the picture's frame quantisation.
        let mut at_target = 0;
        for k in 0..20 {
            let (mut c, mut r) = channel_pair_manual(8000);
            c.load(mixer());
            c.update(100.0, true, 1.0);
            fill_at(&mut r, 0.0, 80);
            r.set_clock(0.010);
            c.update(110.0, true, 1.0);
            let seq = c.seq;
            // Seek to 500 ms at 10 ms.
            c.seek();
            c.update(500.0, true, 1.0);
            // The callback at 10 ms takes the command ...
            r.commands(r.shared.clock.now());
            // ... the UI ticks meanwhile (shown a little off: frame-accurate) ...
            let dt = 0.0005 * f64::from(k);
            r.set_clock(0.010 + dt);
            c.update(500.0 + dt * 1000.0 + f64::from(k % 5) * 8.0, true, 1.0);
            // ... and the callback plays and stamps.
            r.set_clock(0.010);
            let mut out = vec![0f32; 160];
            r.fill(&mut out, 2);
            assert_eq!(c.seq, seq + 1, "trial {k}: one jump, not two");
            r.set_clock(0.020);
            c.update(510.0, true, 1.0);
            fill_at(&mut r, 0.020, 80);
            if c.seq == seq + 1 && (c.audio_pos_ms() - 520.0).abs() < 1e-9 {
                at_target += 1;
            }
        }
        assert_eq!(at_target, 20);
    }

    #[test]
    fn a_failed_synthesizer_is_reported_until_the_next_mixer() {
        let (mut c, mut r) = channel_pair_manual(8000);
        let mut m = mixer();
        m.fail_midi();
        c.load(m);
        c.update(0.0, true, 1.0);
        assert!(!c.midi_failed());
        fill_at(&mut r, 0.0, 80);
        assert!(c.midi_failed());
        c.load(mixer());
        assert!(!c.midi_failed());
        c.update(0.0, true, 1.0);
        fill_at(&mut r, 0.01, 80);
        assert!(!c.midi_failed());
    }

    #[test]
    fn the_backlog_stays_short_while_the_renderer_is_away() {
        let (mut c, mut r) = channel_pair_manual(8000);
        c.load(mixer());
        // The renderer stops taking commands: the ring fills, then the backlog keeps
        // only the newest of each kind.
        for k in 0..5000 {
            c.seek();
            c.update(
                f64::from(k % 900),
                k % 3 != 0,
                if k % 2 == 0 { 1.0 } else { 2.0 },
            );
            if k % 1000 == 0 {
                c.load(mixer());
            }
        }
        assert!(c.backlog.len() <= 3, "{}", c.backlog.len());
        // When it is back it plays the last position, as a jump.
        c.update(500.0, true, 1.0);
        let mut out = vec![0f32; 2 * 80];
        for _ in 0..30 {
            r.fill(&mut out, 2);
            c.collect();
        }
        assert!(c.backlog.is_empty());
        assert_eq!(r.cmd, c.seq);
        // Its output closed: commands are dropped, nothing piles up.
        drop(r);
        for k in 0..1000 {
            c.seek();
            c.update(f64::from(k), true, 1.0);
        }
        c.load(mixer());
        assert!(c.backlog.is_empty());
    }

    fn midi_mixer(font: &Arc<SoundFont>) -> Mixer {
        use crate::mids::{MidiEvent, MidiStream};
        let note = |time_ms, status, key, vel| MidiEvent {
            time_ms,
            status,
            data: [key, vel],
            len: 3,
        };
        let stream = MidiStream {
            events: vec![note(0, 0x90, 60, 100), note(900, 0x80, 60, 0)],
            duration_ms: 1000,
        };
        let cue = Cue {
            id: 0,
            start_ms: 0.0,
            end_ms: 1000.0,
            offset_ms: 0.0,
            volume: 1.0,
            looping: false,
            clip: Clip::Midi(Arc::new(stream)),
            name: "m".into(),
        };
        let tl = Arc::new(Timeline::new(vec![cue], None, 1000.0));
        Mixer::new(tl, 44100, Some(font))
    }

    #[test]
    fn a_seek_restarts_midi_even_into_what_was_rendered() {
        let font = crate::soundfont::parse(&crate::soundfont::test_font()).unwrap();
        // To 15 ms (inside the audio rendered ahead) and to 10 ms (the very next frame):
        // as if the movie had been started there, the held note not heard.
        for (to_ms, frame) in [(15.0, 662), (10.0, 441)] {
            let (mut c, mut r) = channel_pair_manual(44100);
            c.load(midi_mixer(&font));
            c.update(0.0, true, 1.0);
            let mut out = vec![0f32; 2 * 441];
            r.fill(&mut out, 2);
            assert!(out.iter().any(|&v| v != 0.0));
            c.seek();
            c.update(to_ms, true, 1.0);
            r.fill(&mut out, 2);
            let mut want = vec![0f32; 2 * 441];
            midi_mixer(&font).render(frame, &mut want);
            assert_eq!(out, want, "seek to {to_ms} ms");
        }
    }

    #[test]
    fn steady_drift_is_slewed_not_jumped() {
        let (mut c, mut r) = channel_pair_manual(8000);
        c.load(mixer());
        r.set_clock(0.0);
        c.update(0.0, true, 1.0);
        // The sound card runs 0.2 % fast against the UI clock: its callbacks of 80
        // frames (10 ms of audio) come every 9.98 ms.
        let mut t = 0.0;
        let mut max_slew: f64 = 0.0;
        for _ in 0..400 {
            fill_at(&mut r, t, 80);
            t += 0.00998;
            r.set_clock(t);
            c.update(t * 1000.0, true, 1.0);
            max_slew = max_slew.max(c.slew().abs());
        }
        // Corrected by reading slower, within the deadband, and never a jump.
        assert!(max_slew > 0.0 && max_slew <= MAX_SLEW);
        assert_eq!(c.seq, 1, "no resync jump");
        let cb = c.shared.last_callback().unwrap();
        let (p0, at) = (cb.pos_ms, cb.at.unwrap());
        let want = t * 1000.0 - (t - at) * 1000.0;
        assert!((p0 - want).abs() < DEADBAND_MS + 1.0, "{p0} vs {want}");
    }
}
