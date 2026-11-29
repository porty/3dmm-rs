//! Real-time playback: a [`Controller`] on the UI thread and a [`Renderer`] in the
//! audio callback, joined by a channel and a few atomics.
//!
//! - The UI's movie clock is the master. Each UI tick calls [`Controller::update`] with
//!   the position, whether it plays, and the speed; the controller sends a command
//!   only when something changed, or when the audio drifted more than
//!   [`RESYNC_MS`] from the picture (a seek, or clock drift), and the renderer jumps
//!   there. The audio leads by the output latency the backend reports, so what is
//!   heard lines up with what is shown.
//! - The renderer renders the mixer at the movie's own rate and reads it at `speed`
//!   frames per output frame (linear interpolation): at ½×, 2× and 4× the sound plays
//!   slower or faster, pitch included, like a tape (it stays in sync with the picture;
//!   the mute button silences it). At 1× it is the mixer's output sample for sample.
//! - The callback never blocks: commands come through `mpsc::Receiver::try_recv`, the
//!   volume and mute through atomics, and a replaced mixer is sent back to the UI
//!   thread to be freed there ([`Controller::collect`]).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};

use crate::mixer::Mixer;

/// Largest difference between the audio and the picture before the audio jumps (ms).
pub const RESYNC_MS: f64 = 150.0;

enum Cmd {
    Load(Box<Mixer>),
    Unload,
    /// Play from (or pause at) a movie time.
    Transport {
        playing: bool,
        pos_ms: f64,
    },
    Speed(f64),
}

/// State shared by both sides.
struct Shared {
    /// Movie time of the next frame the renderer produces (f64 bits).
    pos_ms: AtomicU64,
    /// Output latency the backend reported (f64 bits, ms).
    latency_ms: AtomicU64,
    volume: AtomicU32,
    muted: AtomicBool,
    /// Callbacks so far (to see that the output runs).
    callbacks: AtomicU64,
}

/// The UI side.
pub struct Controller {
    tx: Sender<Cmd>,
    garbage: Receiver<Box<Mixer>>,
    shared: Arc<Shared>,
    rate: u32,
    loaded: bool,
    playing: bool,
    speed: f64,
    /// Where the audio was last put while paused.
    paused_at: Option<f64>,
}

/// The audio callback side.
pub struct Renderer {
    rx: Receiver<Cmd>,
    garbage: Sender<Box<Mixer>>,
    shared: Arc<Shared>,
    mixer: Option<Box<Mixer>>,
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

/// A controller and renderer for an output at `rate` Hz.
pub fn channel_pair(rate: u32) -> (Controller, Renderer) {
    let (tx, rx) = channel();
    let (gtx, grx) = channel();
    let shared = Arc::new(Shared {
        pos_ms: AtomicU64::new(0f64.to_bits()),
        latency_ms: AtomicU64::new(0f64.to_bits()),
        volume: AtomicU32::new(1f32.to_bits()),
        muted: AtomicBool::new(false),
        callbacks: AtomicU64::new(0),
    });
    (
        Controller {
            tx,
            garbage: grx,
            shared: shared.clone(),
            rate,
            loaded: false,
            playing: false,
            speed: 1.0,
            paused_at: None,
        },
        Renderer {
            rx,
            garbage: gtx,
            shared,
            mixer: None,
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

    /// Play `mixer` from now on (paused at 0 until the next [`update`](Self::update)).
    pub fn load(&mut self, mixer: Mixer) {
        let _ = self.tx.send(Cmd::Load(Box::new(mixer)));
        self.loaded = true;
        self.playing = false;
        self.paused_at = None;
        self.collect();
    }

    pub fn unload(&mut self) {
        let _ = self.tx.send(Cmd::Unload);
        self.loaded = false;
        self.collect();
    }

    /// Free mixers the renderer is done with.
    pub fn collect(&mut self) {
        while let Ok(m) = self.garbage.try_recv() {
            drop(m);
        }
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
        f64::from_bits(self.shared.pos_ms.load(Ordering::Relaxed))
    }

    pub fn latency_ms(&self) -> f64 {
        f64::from_bits(self.shared.latency_ms.load(Ordering::Relaxed))
    }

    /// Audio callbacks so far.
    pub fn callbacks(&self) -> u64 {
        self.shared.callbacks.load(Ordering::Relaxed)
    }

    /// Follow the picture: `pos_ms` is shown now, `playing` at `speed`.
    pub fn update(&mut self, pos_ms: f64, playing: bool, speed: f64) {
        self.collect();
        if !self.loaded {
            return;
        }
        let speed = if speed.is_finite() && speed > 0.0 {
            speed.clamp(0.0625, 16.0)
        } else {
            1.0
        };
        if speed != self.speed {
            self.speed = speed;
            let _ = self.tx.send(Cmd::Speed(speed));
        }
        let lead = self.latency_ms() * speed;
        if !playing {
            if self.playing || self.paused_at != Some(pos_ms) {
                self.playing = false;
                self.paused_at = Some(pos_ms);
                let _ = self.tx.send(Cmd::Transport {
                    playing: false,
                    pos_ms,
                });
            }
            return;
        }
        let drift = self.audio_pos_ms() - (pos_ms + lead);
        if !self.playing || drift.abs() > RESYNC_MS + lead {
            self.playing = true;
            self.paused_at = None;
            // The renderer adds the output latency it knows by then.
            let _ = self.tx.send(Cmd::Transport {
                playing: true,
                pos_ms,
            });
            // Until the renderer has seen it, it reports the old position.
            self.shared
                .pos_ms
                .store((pos_ms + lead).to_bits(), Ordering::Relaxed);
        }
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

    fn commands(&mut self) {
        loop {
            match self.rx.try_recv() {
                Ok(Cmd::Load(m)) => {
                    if let Some(old) = self.mixer.replace(m) {
                        let _ = self.garbage.send(old);
                    }
                    self.playing = false;
                    self.pos = 0.0;
                    self.buf_len = 0;
                }
                Ok(Cmd::Unload) => {
                    if let Some(old) = self.mixer.take() {
                        let _ = self.garbage.send(old);
                    }
                    self.playing = false;
                }
                Ok(Cmd::Transport { playing, pos_ms }) => {
                    self.playing = playing;
                    // Playing: what is rendered now is heard after the latency.
                    let lead = if playing {
                        f64::from_bits(self.shared.latency_ms.load(Ordering::Relaxed)) * self.speed
                    } else {
                        0.0
                    };
                    if let Some(m) = &self.mixer {
                        let pos_ms = pos_ms + lead;
                        let p = (pos_ms.max(0.0) * f64::from(m.rate()) / 1000.0).round();
                        if p != self.pos {
                            self.pos = p;
                        }
                    }
                }
                Ok(Cmd::Speed(s)) => self.speed = s,
                Err(TryRecvError::Empty | TryRecvError::Disconnected) => return,
            }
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
        self.commands();
        let channels = channels.max(1);
        let target = if self.shared.muted.load(Ordering::Relaxed) {
            0.0
        } else {
            f32::from_bits(self.shared.volume.load(Ordering::Relaxed))
        };
        if !self.playing || self.mixer.is_none() {
            out.fill(0.0);
            self.gain = target;
            return;
        }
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
            self.pos += self.speed;
        }
        out[frames * channels..].fill(0.0);
        self.gain = target;
        if let Some(m) = &self.mixer {
            let ms = self.pos * 1000.0 / f64::from(m.rate());
            self.shared.pos_ms.store(ms.to_bits(), Ordering::Relaxed);
        }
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
        let (mut c, mut r) = channel_pair(8000);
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
        let (mut c, mut r) = channel_pair(8000);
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
}
