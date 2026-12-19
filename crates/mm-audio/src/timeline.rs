//! Everything a movie plays, as a list of timed cues: what the mixer renders.
//!
//! `mm_movie::Player` already applies the movie's sound rules (`MSQ`, `MSND::Play`,
//! `SNDM`): which channel a sound plays on, a sound replacing what its channel plays,
//! queued sounds starting when the channel's last one ends, looping, "no sound", the
//! MIDI no-restart rule, scene changes stopping looping waves, the end stopping
//! everything. Its [`SoundCue`]s and [`SoundStop`]s give each sound a start and an end;
//! a [`Timeline`] keeps them with the decoded data, and adds what happens below the
//! movie, in Kauai's sound devices:
//!
//! - Waves (`SDAM`, AudioMan) all play at once, each at its cue's volume (`vlm`,
//!   linear, `LuVolScale`), mixed to mono and saturated.
//! - MIDI (`MDPS`, `MSMIX`) plays one stream at a time: the streams started keep
//!   their own clock, and the newest one still playing is heard (`MSMIX::FPlay` keeps
//!   them sorted by priority, all movie MIDI has priority 1, then by sound id). When
//!   it ends, the one below resumes where its clock is, with its programs and
//!   controllers caught up but no notes restruck (`_FGetKeyEvents`). These turns are
//!   precomputed as [`MidiSegment`]s. Its volume is the device volume (`midiOutSetVolume`).
//! - The end-of-movie fade (`MVIE`, `kdtsVlmFade`) lowers the master volume of both
//!   devices by 1/12 every quarter of a second ([`Timeline::master_gain`]).

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::Arc;

use mm_movie::play::sound::{SoundCue, SoundStop};
use mm_movie::sound::SoundKind;
use mm_movie::{FrameState, Movie, Player, PlayerOptions, ResolvedSound};

use crate::mids::{self, MidiStream};
use crate::unplayable::{self, Reason, SoundId, Unplayable};
use crate::wave::{self, Pcm, WaveError};

/// A cue's sound data.
#[derive(Debug, Clone)]
pub enum Clip {
    Wave(Arc<Pcm>),
    Midi(Arc<MidiStream>),
}

impl Clip {
    /// Decode a sound's data chunk (`WAVE` or `MIDS`) of kind `kind`.
    pub fn decode(kind: Option<SoundKind>, data: &[u8]) -> Result<Clip, ClipError> {
        match kind {
            Some(SoundKind::Wave { .. }) => (wave::parse(data))
                .and_then(|w| match wave::decode_parsed(&w) {
                    Ok(p) if !p.samples.is_empty() => Ok(p),
                    // Nothing: as it should be, or is something wrong with it?
                    Ok(_) | Err(WaveError::NoSound) => wave::check(&w).map(|()| Pcm {
                        rate: w.format.rate,
                        samples: Vec::new(),
                    }),
                    Err(e) => Err(e),
                })
                .map(|p| Clip::Wave(Arc::new(p)))
                .map_err(ClipError::Wave),
            Some(SoundKind::Midi) if !mids::readable(data) => Err(ClipError::Midi),
            Some(SoundKind::Midi) => Ok(Clip::Midi(Arc::new(mids::parse(data)))),
            _ => Err(ClipError::Other),
        }
    }

    /// Length of one play in milliseconds.
    pub fn duration_ms(&self) -> f64 {
        match self {
            Clip::Wave(p) => p.duration_ms(),
            Clip::Midi(m) => m.duration_ms as f64,
        }
    }
}

/// Why a sound can't be decoded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClipError {
    Wave(WaveError),
    /// MIDI that can't be read.
    Midi,
    /// It is neither, or there is no data.
    Other,
    /// A wave past what is held of one movie.
    LeftOut,
}

impl ClipError {
    pub fn reason(&self) -> Reason {
        match self {
            ClipError::Wave(WaveError::Unsupported(t)) => Reason::Format(*t),
            ClipError::Wave(WaveError::TooLong) | ClipError::LeftOut => Reason::TooLong,
            _ => Reason::Damaged,
        }
    }
}

impl fmt::Display for ClipError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ClipError::Wave(e) => e.fmt(f),
            ClipError::Midi => f.write_str("damaged MIDI"),
            ClipError::Other => f.write_str("not a WAVE or MIDS"),
            ClipError::LeftOut => f.write_str("left out: the movie's sounds are too long to hold"),
        }
    }
}

impl std::error::Error for ClipError {}

/// A sound heard from `start_ms` to `end_ms` (movie time).
#[derive(Debug, Clone)]
pub struct Cue {
    /// `SoundCue::id` (the order sounds were started in: `sii`).
    pub id: u64,
    pub start_ms: f64,
    /// When it stops: its natural end, a stop, or the end of the movie (looping).
    pub end_ms: f64,
    /// How far into the sound it starts.
    pub offset_ms: f64,
    /// Linear, 0 to 1 (1.0 = `kvlmFull`); [`Timeline::new`] clamps it.
    pub volume: f32,
    pub looping: bool,
    pub clip: Clip,
    pub name: String,
}

/// A stretch of time during which one MIDI cue is heard.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MidiSegment {
    pub start_ms: f64,
    pub end_ms: f64,
    /// Index in [`Timeline::cues`].
    pub cue: usize,
    /// Position in the stream at `start_ms` (ms, before wrapping for loops).
    pub pos_ms: f64,
}

/// The end-of-movie fade.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fade {
    pub start_ms: f64,
    pub duration_ms: f64,
}

/// `kdtimVlmFade`: a fade step every quarter second.
pub const FADE_STEP_MS: f64 = 250.0;

/// Most samples of waves decoded for one movie (768 MB, so that it fits a 32-bit address
/// space; the most any movie known to us needs is 470 MB): a small file can hold hours of
/// MP3. A wave that would go past it is left out.
pub const MAX_MOVIE_SAMPLES: u64 = 3 << 26;

/// How long [`Timeline::once`] lets the last MIDI notes ring.
pub const RING_OUT_MS: f64 = 400.0;

/// All cues of a movie, ready to mix.
#[derive(Debug, Clone, Default)]
pub struct Timeline {
    pub cues: Vec<Cue>,
    pub midi: Vec<MidiSegment>,
    pub fade: Option<Fade>,
    /// The end of the movie (nothing is heard after it).
    pub end_ms: f64,
    /// Sounds that could not be decoded, one line each.
    pub notes: Vec<String>,
    /// The same sounds, with the reason.
    pub unplayable: Vec<(SoundId, Unplayable)>,
}

impl Timeline {
    /// Build from cues directly (`end_ms` closes looping cues that never stop).
    pub fn new(mut cues: Vec<Cue>, fade: Option<Fade>, end_ms: f64) -> Timeline {
        for c in &mut cues {
            c.end_ms = c.end_ms.min(end_ms);
            // A gain, 0 to 1 (`mm_movie`'s `vlm_gain` already saturates the movie's
            // volumes as Kauai does); anything else is clamped, NaN is silence.
            c.volume = if c.volume.is_nan() {
                0.0
            } else {
                c.volume.clamp(0.0, 1.0)
            };
        }
        cues.retain(|c| c.end_ms > c.start_ms && c.start_ms.is_finite());
        cues.sort_by(|a, b| a.start_ms.total_cmp(&b.start_ms).then(a.id.cmp(&b.id)));
        let midi = midi_segments(&cues);
        Timeline {
            cues,
            midi,
            fade,
            end_ms,
            notes: Vec::new(),
            unplayable: Vec::new(),
        }
    }

    /// Whether any cue is MIDI.
    pub fn has_midi(&self) -> bool {
        !self.midi.is_empty()
    }

    /// The master volume at movie time `t` (the end fade; 0 after the end).
    pub fn master_gain(&self, t: f64) -> f32 {
        if t >= self.end_ms {
            return 0.0;
        }
        match self.fade {
            Some(f) if t >= f.start_ms => {
                // MVIE: vlm -= vlmOrg / 12 per step, the first at the fade's start.
                let d = 0x10000 / 12;
                let k = ((t - f.start_ms) / FADE_STEP_MS).floor() as i64 + 1;
                let v = 0x10000 - k.min(13) * d;
                if v <= 0 || t >= f.start_ms + f.duration_ms {
                    0.0
                } else {
                    v as f32 / 65536.0
                }
            }
            _ => 1.0,
        }
    }

    /// `clips` played once each, one after another, at full volume, from `lead_ms` on
    /// (silence before it), to hear sounds outside a movie. MIDI rings out for
    /// [`RING_OUT_MS`] after its last event. Clips without a length are left out; with
    /// none left nothing is heard (`cues` is empty).
    pub fn once(clips: &[Clip], lead_ms: f64) -> Timeline {
        let mut at = lead_ms;
        let mut cues = Vec::new();
        for c in clips {
            let ms = c.duration_ms();
            if !(ms > 0.0 && ms.is_finite()) {
                continue;
            }
            cues.push(Cue {
                id: cues.len() as u64,
                start_ms: at,
                end_ms: at + ms,
                offset_ms: 0.0,
                volume: 1.0,
                looping: false,
                clip: c.clone(),
                name: String::new(),
            });
            at += ms;
        }
        if let Some(Clip::Midi(_)) = cues.last().map(|c| &c.clip) {
            at += RING_OUT_MS;
        }
        Timeline::new(cues, None, at)
    }

    /// Build the timeline of a whole movie from every picture its `Player` returned
    /// (posing is not needed). Sounds are decoded once each.
    pub fn from_states<'a>(states: impl IntoIterator<Item = &'a FrameState>) -> Timeline {
        let mut b = TimelineBuilder::default();
        for s in states {
            b.add(s);
        }
        b.finish()
    }
}

/// Collects cues from `FrameState`s one at a time (so a whole movie need not be kept).
pub struct TimelineBuilder {
    started: Vec<SoundCue>,
    stops: HashMap<u64, f64>,
    fade: Option<Fade>,
    end_ms: f64,
    decoded: HashMap<(usize, mm_chunky::ChunkId), Option<Clip>>,
    /// The most samples the waves in `decoded` can have (`wave::most_samples`), and that
    /// there may be.
    samples: u64,
    max_samples: u64,
    notes: Vec<String>,
    unplayable: Vec<(SoundId, Unplayable)>,
}

impl Default for TimelineBuilder {
    fn default() -> Self {
        TimelineBuilder {
            started: Vec::new(),
            stops: HashMap::new(),
            fade: None,
            end_ms: 0.0,
            decoded: HashMap::new(),
            samples: 0,
            max_samples: MAX_MOVIE_SAMPLES,
            notes: Vec::new(),
            unplayable: Vec::new(),
        }
    }
}

impl TimelineBuilder {
    /// With every picture of `movie` added (without posing).
    pub fn of_movie(movie: &Arc<Movie>) -> TimelineBuilder {
        let options = PlayerOptions {
            pose: false,
            ..PlayerOptions::default()
        };
        let mut b = TimelineBuilder::default();
        // (A movie with more pictures than any can have.)
        for f in Player::new(movie.clone(), options).take(5_000_000) {
            b.add(&f);
        }
        b
    }

    pub fn add(&mut self, s: &FrameState) {
        self.started.extend(s.sounds_started.iter().cloned());
        self.add_stops(&s.sounds_stopped);
        if let Some(f) = s.fade_out {
            self.fade = Some(Fade {
                start_ms: f.start_ms,
                duration_ms: f.duration_ms,
            });
        }
        self.end_ms = self.end_ms.max(s.time_ms + s.duration_ms());
    }

    fn add_stops(&mut self, stops: &[SoundStop]) {
        for st in stops {
            self.stops.entry(st.id).or_insert(st.at_ms);
        }
    }

    fn clip(&mut self, s: &Arc<ResolvedSound>) -> Option<Clip> {
        let key = unplayable::sound_id(&s.file, &s.info)?;
        if let Some(c) = self.decoded.get(&key) {
            return c.clone();
        }
        let clip = match s.data() {
            Some(d) => match self.with(s.info.kind, &d) {
                Some(samples) => Clip::decode(s.info.kind, &d).inspect(|_| self.samples = samples),
                None => Err(ClipError::LeftOut),
            },
            None => Err(ClipError::Other),
        }
        .map_err(|e| {
            self.notes.push(format!("sound \"{}\": {e}", s.info.name));
            let (name, reason) = (s.info.name.clone(), e.reason());
            self.unplayable.push((key, Unplayable { name, reason }));
        })
        .ok();
        self.decoded.insert(key, clip.clone());
        clip
    }

    /// `samples` with this sound too, if that is within `max_samples`. Only waves count.
    fn with(&self, kind: Option<SoundKind>, data: &[u8]) -> Option<u64> {
        let n = match (kind, wave::parse(data)) {
            (Some(SoundKind::Wave { .. }), Ok(w)) => wave::most_samples(&w),
            _ => 0,
        };
        (self.samples.checked_add(n)).filter(|&n| n <= self.max_samples)
    }

    /// With another limit than [`MAX_MOVIE_SAMPLES`].
    pub fn most(mut self, samples: u64) -> TimelineBuilder {
        self.max_samples = samples;
        self
    }

    /// The sounds [`finish`](Self::finish) would leave out for their length, without decoding
    /// any.
    pub fn left_out(mut self) -> Vec<(SoundId, Unplayable)> {
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for c in std::mem::take(&mut self.started) {
            let s = &c.sound;
            let Some(key) = unplayable::sound_id(&s.file, &s.info) else {
                continue;
            };
            if s.info.is_silent() || !seen.insert(key) {
                continue;
            }
            let Some(data) = s.data() else { continue };
            match self.with(s.info.kind, &data) {
                // What can't be decoded takes no room.
                Some(n) if unplayable::check_with(&s.info, |_| Some(&data)).is_none() => {
                    self.samples = n;
                }
                Some(_) => {}
                None => {
                    let (name, reason) = (s.info.name.clone(), Reason::TooLong);
                    out.push((key, Unplayable { name, reason }));
                }
            }
        }
        out
    }

    pub fn finish(mut self) -> Timeline {
        let started = std::mem::take(&mut self.started);
        let end = self.end_ms;
        let mut cues = Vec::with_capacity(started.len());
        for c in started {
            if c.sound.info.is_silent() {
                continue;
            }
            let Some(clip) = self.clip(&c.sound) else {
                continue;
            };
            let natural = c.end_ms.unwrap_or(f64::INFINITY);
            let stop = self.stops.get(&c.id).copied().unwrap_or(f64::INFINITY);
            cues.push(Cue {
                id: c.id,
                start_ms: c.start_ms,
                end_ms: natural.min(stop).min(end),
                offset_ms: c.offset_ms.max(0.0),
                volume: c.volume,
                looping: c.looping,
                clip,
                name: c.sound.info.name.clone(),
            });
        }
        let mut t = Timeline::new(cues, self.fade, end);
        self.notes.dedup();
        t.notes = self.notes;
        t.unplayable = self.unplayable;
        t
    }
}

/// Which MIDI cue is heard when (see the module documentation).
pub fn midi_segments(cues: &[Cue]) -> Vec<MidiSegment> {
    let midi: Vec<usize> = (0..cues.len())
        .filter(|&i| matches!(&cues[i].clip, Clip::Midi(m) if m.duration_ms > 0))
        .collect();
    let mut bounds: Vec<f64> = midi
        .iter()
        .flat_map(|&i| [cues[i].start_ms, cues[i].end_ms])
        .collect();
    bounds.sort_by(f64::total_cmp);
    bounds.dedup();
    let mut segs: Vec<MidiSegment> = Vec::new();
    for w in bounds.windows(2) {
        let (a, b) = (w[0], w[1]);
        let top = midi
            .iter()
            .copied()
            .filter(|&i| cues[i].start_ms <= a && cues[i].end_ms > a)
            .max_by_key(|&i| cues[i].id);
        let Some(i) = top else { continue };
        if let Some(last) = segs.last_mut()
            && last.cue == i
            && last.end_ms == a
        {
            last.end_ms = b;
            continue;
        }
        segs.push(MidiSegment {
            start_ms: a,
            end_ms: b,
            cue: i,
            pos_ms: cues[i].offset_ms + (a - cues[i].start_ms),
        });
    }
    segs
}

#[cfg(test)]
mod tests {
    use super::*;
    use mm_movie::file::tags;
    use mm_movie::play::sound::{SoundChannel, SoundClass};

    fn midi_cue(id: u64, start: f64, end: f64) -> Cue {
        Cue {
            id,
            start_ms: start,
            end_ms: end,
            offset_ms: 0.0,
            volume: 1.0,
            looping: true,
            clip: Clip::Midi(Arc::new(MidiStream {
                events: Vec::new(),
                duration_ms: 1000,
            })),
            name: format!("m{id}"),
        }
    }

    #[test]
    fn newest_midi_is_heard_and_older_ones_resume() {
        // A from 0 to 10 s; B from 2 to 5 s; C from 4 to 6 s.
        let cues = vec![
            midi_cue(1, 0.0, 10_000.0),
            midi_cue(2, 2000.0, 5000.0),
            midi_cue(3, 4000.0, 6000.0),
        ];
        let t = Timeline::new(cues, None, 20_000.0);
        let s: Vec<(f64, f64, u64, f64)> = t
            .midi
            .iter()
            .map(|s| (s.start_ms, s.end_ms, t.cues[s.cue].id, s.pos_ms))
            .collect();
        assert_eq!(
            s,
            vec![
                (0.0, 2000.0, 1, 0.0),
                (2000.0, 4000.0, 2, 0.0),
                (4000.0, 6000.0, 3, 0.0),
                // B ended at 5 s while hidden; A resumes 6 s into its clock.
                (6000.0, 10_000.0, 1, 6000.0),
            ]
        );
    }

    #[test]
    fn clips_played_once_follow_each_other() {
        let wave = Clip::Wave(Arc::new(Pcm {
            rate: 1000,
            samples: vec![0.5; 500],
        }));
        let empty = Clip::Wave(Arc::new(Pcm {
            rate: 1000,
            samples: Vec::new(),
        }));
        let midi = midi_cue(0, 0.0, 0.0).clip;
        let t = Timeline::once(&[wave.clone(), empty.clone(), midi], 100.0);
        let at: Vec<_> = t.cues.iter().map(|c| (c.start_ms, c.end_ms)).collect();
        assert_eq!(at, [(100.0, 600.0), (600.0, 1600.0)]);
        assert!(t.cues.iter().all(|c| c.volume == 1.0 && !c.looping));
        assert_eq!(t.end_ms, 1600.0 + RING_OUT_MS);
        assert_eq!(Timeline::once(&[wave], 0.0).end_ms, 500.0);
        assert!(Timeline::once(&[empty], 100.0).cues.is_empty());
        assert!(Clip::decode(None, b"").is_err());
    }

    #[test]
    fn waves_past_the_cap_are_left_out() {
        use mm_movie::{SoundInfo, SoundType, Source};
        let wave = |tag: u16, data: &[u8]| {
            let mut w = b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0".to_vec();
            w.extend(tag.to_le_bytes());
            w.extend(*b"\x01\0\xe8\x03\0\0\xe8\x03\0\0\x01\0\x08\0data");
            w.extend((data.len() as u32).to_le_bytes());
            w.extend(data);
            w
        };
        // An MP3 of 5760 samples in 240 bytes, as most of these are far smaller than what
        // they hold.
        let mut frame = vec![0xFF, 0xF3, 0x14, 0xC0];
        frame.resize(24, 0);
        let mp3 = wave(0x55, &frame.repeat(10));
        let sounds = [
            ("a", tags::WAVE, wave(1, &[128; 3000])),
            ("too long", tags::WAVE, mp3.clone()),
            ("b", tags::WAVE, wave(1, &[128; 1000])),
            ("full", tags::WAVE, wave(1, &[128; 1])),
            (
                "music",
                tags::MIDS,
                vec![0, 0x90, 60, 100, 100, 0x80, 60, 0],
            ),
        ];
        let collect = |sounds: &[(&str, mm_core::ChunkTag, Vec<u8>)], max: Option<u64>| {
            let mut b = TimelineBuilder {
                end_ms: 1e6,
                ..Default::default()
            };
            if let Some(max) = max {
                b.max_samples = max;
            }
            let mut w = mm_chunky::ChunkyWriter::new(mm_core::ChunkTag::new(b"TEST"));
            for (i, (_, tag, d)) in sounds.iter().enumerate() {
                w.add(*tag, i as u32, mm_chunky::ChunkData::Raw(d.clone()))
                    .unwrap();
            }
            let file = mm_chunky::ChunkyFile::from_bytes(w.finish().unwrap()).unwrap();
            let file = Arc::new(file);
            for (i, (name, tag, d)) in sounds.iter().enumerate() {
                let kind = if *tag == tags::WAVE {
                    mm_movie::sound::wave_info(d).unwrap().0
                } else {
                    SoundKind::Midi
                };
                let sty = SoundType::Effect;
                b.started.push(SoundCue {
                    id: i as u64,
                    start_ms: 0.0,
                    sound: Arc::new(ResolvedSound {
                        tag: mm_core::Tag::new(0, tags::MSND, i as u32),
                        source: Source::Movie,
                        file: file.clone(),
                        info: SoundInfo {
                            name: name.to_string(),
                            sty,
                            default_volume: 0x10000,
                            invalid: false,
                            data: Some(mm_chunky::ChunkId::new(*tag, i as u32)),
                            kind: Some(kind),
                            duration_ms: None,
                        },
                    }),
                    volume: 1.0,
                    looping: false,
                    offset_ms: 0.0,
                    channel: SoundChannel {
                        actor: false,
                        object: 0,
                        sty,
                    },
                    class: SoundClass::NonLoop,
                    end_ms: None,
                });
            }
            b
        };
        let build = |sounds: &[_], max| collect(sounds, max).finish();
        let dry = |sounds: &[_], max| collect(sounds, max).left_out();
        let heard = |t: &Timeline| t.cues.iter().map(|c| c.name.clone()).collect::<Vec<_>>();
        // Exactly 4000 samples fit: a shorter wave after one too long, and the music.
        let t = build(&sounds, Some(4000));
        assert_eq!(heard(&t), ["a", "b", "music"]);
        assert_eq!(t.notes.len(), 2, "{:?}", t.notes);
        assert!(t.notes[0].contains("too long") && t.notes[1].contains("full"));
        assert!(t.unplayable.iter().all(|u| u.1.reason == Reason::TooLong));
        // The same, worked out without decoding.
        let names = |v: Vec<(SoundId, Unplayable)>| v.into_iter().map(|u| u.1).collect::<Vec<_>>();
        assert_eq!(names(dry(&sounds, Some(4000))), names(t.unplayable));
        assert!(dry(&sounds, None).is_empty());
        // What can't be played takes no room, and keeps its own reason.
        let bad = [
            ("old", tags::WAVE, wave(0x22, &[0; 5000])),
            ("cut", tags::WAVE, wave(0x31, &[0; 9])),
            ("junk", tags::MIDS, vec![5; 9]),
            ("a", tags::WAVE, wave(1, &[128; 3000])),
        ];
        assert!(dry(&bad, Some(3000)).is_empty());
        let t = build(&bad, Some(3000));
        assert_eq!(heard(&t), ["a"]);
        let reasons: Vec<Reason> = t.unplayable.iter().map(|u| u.1.reason).collect();
        assert_eq!(
            reasons,
            [Reason::Format(0x22), Reason::Damaged, Reason::Damaged]
        );
        // Not one wave past the cap, even the first.
        assert!(build(&[("x", tags::WAVE, mp3)], Some(5759)).cues.is_empty());
        // The real cap leaves them all.
        let t = build(&sounds, None);
        assert_eq!((t.cues.len(), t.notes.len()), (5, 0));
    }

    #[test]
    fn volumes_are_clamped() {
        let mut cues = vec![
            midi_cue(1, 0.0, 10.0),
            midi_cue(2, 0.0, 10.0),
            midi_cue(3, 0.0, 10.0),
        ];
        cues[0].volume = 3.0;
        cues[1].volume = -0.5;
        cues[2].volume = f32::NAN;
        let t = Timeline::new(cues, None, 20.0);
        let v: Vec<f32> = t.cues.iter().map(|c| c.volume).collect();
        assert_eq!(v, vec![1.0, 0.0, 0.0]);
    }

    #[test]
    fn end_fade_steps() {
        let t = Timeline {
            fade: Some(Fade {
                start_ms: 1000.0,
                duration_ms: 3000.0,
            }),
            end_ms: 4000.0,
            ..Timeline::default()
        };
        assert_eq!(t.master_gain(999.0), 1.0);
        assert_eq!(t.master_gain(1000.0), (65536 - 5461) as f32 / 65536.0);
        assert_eq!(t.master_gain(1250.0), (65536 - 2 * 5461) as f32 / 65536.0);
        assert_eq!(t.master_gain(3999.0), (65536 - 12 * 5461) as f32 / 65536.0);
        assert_eq!(t.master_gain(4000.0), 0.0);
    }
}
