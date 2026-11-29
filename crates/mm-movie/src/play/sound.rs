//! The movie sound queue (`MSQ`, `SRC/ENGINE/MSND.CPP`) and a timing model of the sound
//! manager (`SNDM`) it plays into.
//!
//! During a frame, scene and actor sound events are *enqueued* in the MSQ; a
//! non-queued sound replaces a waiting sound of the same channel ("sqn": actor or
//! scene, sound type and object id), and a low-priority (motion-matched) sound is
//! dropped if one is already waiting. When the frame is shown the queue is played:
//! each sound stops whatever its channel is playing (unless it is queued, then it
//! starts when the channel's last sound ends), a looping sound plays until stopped,
//! and a MIDI sound is not restarted if the same one is still playing.
//!
//! Nothing is played here: the model only keeps time, so that "wait for sound" pauses
//! last as long as they did in 3DMM, and so that callers get exact cue start and stop
//! times.

use std::sync::Arc;

use crate::file::SoundType;
use crate::load::ResolvedSound;

/// `sqnActr`.
const SQN_ACTOR: u32 = 0x1000_0000;
/// `sqnBkgd`.
const SQN_BKGD: u32 = 0x2000_0000;

/// Who plays a sound.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SoundChannel {
    /// An actor (`arid` in `object`) or the scene (object 0).
    pub actor: bool,
    pub object: i32,
    /// The sound's type (from its MSND).
    pub sty: SoundType,
}

impl SoundChannel {
    /// `MSND::SqnActr` / `SqnBkgd`.
    pub fn sqn(&self) -> u32 {
        let base = if self.actor { SQN_ACTOR } else { SQN_BKGD };
        base | ((self.sty.raw() as u32) << 16) | (self.object as u32 & 0xFFFF)
    }
}

/// Sound class (`scl`): what stops it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SoundClass {
    /// `sclNonLoop`.
    NonLoop,
    /// `sclLoopWav`: stopped at every scene change.
    LoopWave,
    /// `sclLoopMidi`.
    LoopMidi,
}

/// A sound starting.
#[derive(Debug, Clone)]
pub struct SoundCue {
    /// Unique per player.
    pub id: u64,
    /// When it starts (can be later than the frame for queued sounds).
    pub start_ms: f64,
    pub sound: Arc<ResolvedSound>,
    /// 0.0 to 1.0 (full volume), from the event's `vlm` by [`vlm_gain`].
    pub volume: f32,
    pub looping: bool,
    /// How far into the sound to start.
    pub offset_ms: f64,
    pub channel: SoundChannel,
    pub class: SoundClass,
    /// When it ends by itself (`None`: loops until stopped, or length unknown).
    pub end_ms: Option<f64>,
}

/// The linear gain of a sound volume `vlm` (`kvlmFull` = 0x10000 = 1.0).
///
/// Kauai scales a device volume by `vlm` with `LuVolScale` (`SNDM.CPP`), an unsigned
/// 16x32-bit multiply that saturates each 16-bit half: a `vlm` above full volume plays
/// at full volume, and so does a negative one (cast to a huge unsigned number). The MIDI
/// device's `MSMIX::SetVlm` scales the same way before calling it.
pub fn vlm_gain(vlm: i32) -> f32 {
    if !(0..0x10000).contains(&vlm) {
        1.0
    } else {
        vlm as f32 / 65536.0
    }
}

/// A sound being cut off (stopped by another sound, a scene change or the end).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SoundStop {
    pub id: u64,
    pub at_ms: f64,
}

#[derive(Debug, Clone)]
pub(crate) struct Sqe {
    pub sound: Arc<ResolvedSound>,
    pub object: i32,
    pub looping: bool,
    pub queue: bool,
    pub volume: i32,
    pub actor: bool,
    pub offset_ms: f64,
}

impl Sqe {
    fn channel(&self) -> SoundChannel {
        SoundChannel {
            actor: self.actor,
            object: self.object,
            sty: self.sound.info.sty,
        }
    }
}

/// `MSQ`.
#[derive(Debug, Default, Clone)]
pub(crate) struct Msq {
    // GL used as a queue: FEnqueue inserts at 0, FPush appends, FDequeue pops the end.
    q: Vec<Sqe>,
}

impl Msq {
    /// `MSQ::FEnqueue`.
    pub fn enqueue(&mut self, sqe: Sqe, low_priority: bool) {
        if !sqe.queue {
            let sqn = sqe.channel().sqn();
            if let Some(i) = self.q.iter().position(|e| e.channel().sqn() == sqn) {
                if low_priority {
                    return;
                }
                self.q.remove(i);
            }
        }
        if low_priority {
            self.q.push(sqe);
        } else {
            self.q.insert(0, sqe);
        }
    }

    /// `MSQ::FlushMsq`.
    pub fn flush(&mut self) {
        self.q.clear();
    }

    /// `MSQ::PlayMsq` at time `now`.
    pub fn play(&mut self, now: f64, sim: &mut SoundSim) {
        while let Some(e) = self.q.pop() {
            sim.play(now, &e);
        }
    }
}

#[derive(Debug, Clone)]
struct Playing {
    id: u64,
    sqn: u32,
    class: SoundClass,
    end: Option<f64>,
}

/// The sound manager's timing.
#[derive(Debug, Default, Clone)]
pub(crate) struct SoundSim {
    playing: Vec<Playing>,
    next_id: u64,
    last_midi: Option<(Option<(usize, mm_chunky::ChunkId)>, u64)>,
    pub started: Vec<SoundCue>,
    pub stopped: Vec<SoundStop>,
}

impl SoundSim {
    fn alive(p: &Playing, now: f64) -> bool {
        p.end.is_none_or(|e| e > now)
    }

    fn gc(&mut self, now: f64) {
        self.playing.retain(|p| Self::alive(p, now));
    }

    /// Stop the sounds matching `pred` at `now`.
    pub fn stop_where(&mut self, now: f64, pred: impl Fn(u32, SoundClass) -> bool) {
        self.gc(now);
        let mut keep = Vec::with_capacity(self.playing.len());
        for p in self.playing.drain(..) {
            if pred(p.sqn, p.class) {
                self.stopped.push(SoundStop {
                    id: p.id,
                    at_ms: now,
                });
            } else {
                keep.push(p);
            }
        }
        self.playing = keep;
    }

    /// Stop everything (`vpsndm->StopAll()`).
    pub fn stop_all(&mut self, now: f64) {
        self.stop_where(now, |_, _| true);
    }

    /// `MSND::Play`.
    fn play(&mut self, now: f64, e: &Sqe) {
        let info = &e.sound.info;
        if info.invalid {
            return;
        }
        self.gc(now);
        let channel = e.channel();
        let sqn = channel.sqn();
        let class = if e.looping {
            if info.sty == SoundType::Music {
                SoundClass::LoopMidi
            } else {
                SoundClass::LoopWave
            }
        } else {
            SoundClass::NonLoop
        };
        let key = info
            .data
            .map(|id| (Arc::as_ptr(&e.sound.file) as *const () as usize, id));
        if info.sty == SoundType::Music
            && let Some((k, id)) = self.last_midi
            && k == key
            && self.playing.iter().any(|p| p.id == id)
        {
            // Don't restart midi if the same sound is still playing.
            return;
        }
        let silent = info.is_silent();
        if !e.queue || silent {
            self.stop_where(now, |s, _| s == sqn);
        }
        if silent {
            return;
        }
        let start = if e.queue {
            self.playing
                .iter()
                .filter(|p| p.sqn == sqn)
                .map(|p| p.end.unwrap_or(f64::INFINITY))
                .fold(now, f64::max)
        } else {
            now
        };
        let end = if e.looping || !start.is_finite() {
            None
        } else {
            Some(start + (info.duration_ms.unwrap_or(0.0) - e.offset_ms).max(0.0))
        };
        let id = self.next_id;
        self.next_id += 1;
        self.playing.push(Playing {
            id,
            sqn,
            class,
            end,
        });
        if info.sty == SoundType::Music {
            self.last_midi = Some((key, id));
        }
        self.started.push(SoundCue {
            id,
            start_ms: start,
            sound: e.sound.clone(),
            volume: vlm_gain(e.volume),
            looping: e.looping,
            offset_ms: e.offset_ms,
            channel,
            class,
            end_ms: end,
        });
    }

    /// When the last non-looping sound playing or waiting at `now` ends
    /// (`MSQ::FPlaying(fFalse)` until then).
    pub fn non_loop_end(&self, now: f64) -> Option<f64> {
        self.playing
            .iter()
            .filter(|p| p.class == SoundClass::NonLoop && Self::alive(p, now))
            .map(|p| p.end.unwrap_or(now))
            .reduce(f64::max)
    }

    /// Whether anything is playing (`SNDM::FPlayingAll`).
    pub fn any_playing(&self, now: f64) -> bool {
        self.playing.iter().any(|p| Self::alive(p, now))
    }

    /// Drop the class `class` sounds (scene change stops looping waves).
    pub fn stop_class(&mut self, now: f64, class: SoundClass) {
        self.stop_where(now, |_, c| c == class);
    }
}

#[cfg(test)]
mod tests {
    use super::vlm_gain;

    #[test]
    fn vlm_saturates_like_lu_vol_scale() {
        assert_eq!(vlm_gain(0), 0.0);
        assert_eq!(vlm_gain(0x8000), 0.5);
        assert_eq!(vlm_gain(0x10000), 1.0);
        // Above full and negative both saturate to full volume.
        assert_eq!(vlm_gain(0x30000), 1.0);
        assert_eq!(vlm_gain(-1), 1.0);
        assert_eq!(vlm_gain(i32::MIN), 1.0);
    }
}
