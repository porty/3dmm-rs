//! Playing a sound on its own from the sound lists (a preview): what is asked for, whether
//! it still waits for the output or the SoundFont, where it is, when it ends. No device
//! here: [`crate::audio::EditorAudio`] says whether the output is ready ([`Gate`]) and
//! does what [`SoundPreview::poll`] answers.
//!
//! Also how a sound's length reads ([`length_text`]).

use std::sync::Arc;

use mm_audio::Timeline;
use mm_audio::timeline::Clip;
use mm_core::Tag;

/// Silence before the sound, on top of the output's latency: the renderer starts that much
/// into the timeline (`mm_audio::realtime`), and the sound must be heard from its start.
const LEAD_MS: f64 = 60.0;

/// The output, as a preview sees it.
#[derive(Debug, Clone, PartialEq)]
pub enum Gate {
    /// Opening, or the SoundFont is still being loaded.
    Wait,
    /// Ready; what it plays is heard `latency_ms` later.
    Ready { latency_ms: f64 },
    /// It can't be played, and why.
    Fail(String),
}

/// What holds a preview up, if anything: something that can't be had before something that
/// is only awaited (a closed audio context before a SoundFont that then never comes).
pub fn held_up(gates: impl IntoIterator<Item = Option<Gate>>) -> Option<Gate> {
    let mut wait = None;
    for g in gates.into_iter().flatten() {
        match g {
            Gate::Fail(_) => return Some(g),
            _ => wait = Some(g),
        }
    }
    wait
}

/// What a browser's audio context in `state` ([`mm_gui::web::audio_state`]) holds up. It
/// runs only after a click or key press: until then the status line asks for one.
#[cfg(any(target_arch = "wasm32", test))]
pub fn context_gate(state: &str) -> Option<Gate> {
    match state {
        "running" => None,
        "closed" | "none" => Some(Gate::Fail("the sound output is gone".into())),
        _ => Some(Gate::Wait),
    }
}

/// What to do now.
#[derive(Debug, Clone)]
pub enum Step {
    /// Nothing yet.
    Wait,
    /// Ready: give the output a mixer of this timeline. It starts at the next poll.
    Start(Arc<Timeline>),
    /// It plays: the output should be at this position (ms).
    At(f64),
    /// It played to its end.
    Ended,
    Failed(String),
}

/// One preview, from being asked for to its end. Another one replaces it whole, so a
/// sound that waited is never heard once something else was asked for.
#[derive(Debug)]
pub struct SoundPreview {
    /// The sounds, played one after another.
    tags: Vec<Tag>,
    clips: Vec<Clip>,
    /// The length (seconds) of its timeline, once the output was given it.
    loaded: Option<f64>,
    /// The clock (seconds) when it started: set when first polled after the load, so a
    /// slow load (a synthesizer with a large SoundFont) cuts nothing off its start.
    started: Option<f64>,
}

impl SoundPreview {
    pub fn new(tags: Vec<Tag>, clips: Vec<Clip>) -> SoundPreview {
        SoundPreview {
            tags,
            clips,
            loaded: None,
            started: None,
        }
    }

    /// Whether these are the sounds it plays (or will).
    pub fn is(&self, tags: &[Tag]) -> bool {
        self.tags == tags
    }

    pub fn has_midi(&self) -> bool {
        self.clips.iter().any(|c| matches!(c, Clip::Midi(_)))
    }

    /// When it ends (clock, seconds), once it plays.
    pub fn ends_at(&self) -> Option<f64> {
        Some(self.started? + self.loaded?)
    }

    /// Whether it is loaded and starts when next polled.
    pub fn starting(&self) -> bool {
        self.loaded.is_some() && self.started.is_none()
    }

    /// What to do at clock `now` (seconds), given the output's state.
    pub fn poll(&mut self, now: f64, gate: Gate) -> Step {
        if let Some(len) = self.loaded {
            let t = (now - *self.started.get_or_insert(now)).max(0.0);
            return if t >= len {
                Step::Ended
            } else {
                Step::At(t * 1000.0)
            };
        }
        match gate {
            Gate::Wait => Step::Wait,
            Gate::Fail(e) => Step::Failed(e),
            Gate::Ready { latency_ms } => {
                let tl = Timeline::once(&self.clips, latency_ms.max(0.0) + LEAD_MS);
                if tl.cues.is_empty() {
                    return Step::Failed("it is silent".into());
                }
                self.loaded = Some(tl.end_ms / 1000.0);
                Step::Start(Arc::new(tl))
            }
        }
    }
}

/// A length for a list: `0.8 s` (under ten seconds), `12 s`, `2:05` from a minute on.
/// `None` for a length that is no length (0, negative, not a number): it is not shown.
pub fn length_text(ms: f64) -> Option<String> {
    if !ms.is_finite() || ms <= 0.0 {
        return None;
    }
    // Rounded once, in the unit shown: 9.96 s is "10 s" and 59.96 s "1:00".
    let tenths = (ms / 100.0).round() as u64;
    let secs = (ms / 1000.0).round() as u64;
    Some(if tenths == 0 {
        "<0.1 s".into()
    } else if tenths < 100 {
        format!("{}.{} s", tenths / 10, tenths % 10)
    } else if secs < 60 {
        format!("{secs} s")
    } else {
        format!("{}:{:02}", secs / 60, secs % 60)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use mm_audio::wave::Pcm;

    /// What can't be had is said though something else is still awaited.
    #[test]
    fn a_closed_context_comes_before_the_soundfont() {
        let closed = || context_gate("closed");
        assert!(matches!(closed(), Some(Gate::Fail(_))));
        assert_eq!(held_up([closed(), Some(Gate::Wait)]), closed());
        assert_eq!(held_up([context_gate("none"), Some(Gate::Wait)]), closed());
        let no_font = || Some(Gate::Fail("no font".into()));
        assert_eq!(held_up([context_gate("suspended"), no_font()]), no_font());
        assert_eq!(held_up([context_gate("suspended"), None]), Some(Gate::Wait));
        assert_eq!(
            held_up([context_gate("running"), Some(Gate::Wait)]),
            Some(Gate::Wait)
        );
        assert_eq!(held_up([context_gate("running"), None]), None);
    }

    #[test]
    fn lengths() {
        let t = |s: f64| length_text(s * 1000.0);
        for (s, want) in [
            (0.0001, "<0.1 s"),
            (0.049, "<0.1 s"),
            (0.05, "0.1 s"),
            (0.8, "0.8 s"),
            (0.96, "1.0 s"),
            (9.94, "9.9 s"),
            (9.96, "10 s"),
            (12.3, "12 s"),
            (59.4, "59 s"),
            (59.5, "1:00"),
            (59.96, "1:00"),
            (60.0, "1:00"),
            (119.6, "2:00"),
            (125.0, "2:05"),
            (3725.0, "62:05"),
        ] {
            assert_eq!(t(s).as_deref(), Some(want), "{s} s");
        }
        for s in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            assert_eq!(t(s), None);
        }
    }

    fn tag(cno: u32) -> Tag {
        Tag {
            sid: 2,
            ctg: mm_core::ChunkTag::new(b"MSND"),
            cno: mm_core::ChunkNumber(cno),
        }
    }

    fn wave(ms: usize) -> Clip {
        Clip::Wave(Arc::new(Pcm {
            rate: 1000,
            samples: vec![0.5; ms],
        }))
    }

    #[test]
    fn waits_plays_from_the_start_and_ends() {
        let mut p = SoundPreview::new(vec![tag(1)], vec![wave(500)]);
        assert!(p.is(&[tag(1)]) && !p.is(&[tag(2)]) && !p.is(&[tag(1), tag(1)]));
        assert!(matches!(p.poll(1.0, Gate::Wait), Step::Wait));
        assert_eq!(p.ends_at(), None);
        // However long it waited, it starts at its start.
        let ready = Gate::Ready { latency_ms: 40.0 };
        let Step::Start(tl) = p.poll(8.0, ready.clone()) else {
            panic!()
        };
        assert_eq!((tl.cues[0].start_ms, tl.end_ms), (100.0, 600.0));
        assert_eq!(tl.cues[0].volume, 1.0);
        assert!(!tl.cues[0].looping);
        // Its clock starts once the load is over, however long that took.
        assert!(p.starting() && p.ends_at().is_none());
        assert!(matches!(p.poll(10.0, ready.clone()), Step::At(0.0)));
        assert!(!p.starting());
        assert!(matches!(p.poll(10.1, ready.clone()), Step::At(t) if (t - 100.0).abs() < 1e-6));
        assert_eq!(p.ends_at(), Some(10.6));
        // What happens to the output meanwhile doesn't keep it from ending.
        assert!(matches!(
            p.poll(10.7, Gate::Fail("gone".into())),
            Step::Ended
        ));
    }

    #[test]
    fn silence_and_failures_are_said() {
        let mut p = SoundPreview::new(vec![tag(1)], vec![wave(0)]);
        let s = p.poll(0.0, Gate::Ready { latency_ms: 0.0 });
        assert!(matches!(s, Step::Failed(_)));
        let mut p = SoundPreview::new(vec![tag(1)], vec![wave(5)]);
        assert!(matches!(p.poll(0.0, Gate::Fail("x".into())), Step::Failed(e) if e == "x"));
    }
}
