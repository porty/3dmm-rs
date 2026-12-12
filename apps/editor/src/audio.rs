//! Sound while the editor plays (`mm-audio`, as the movie player does): the movie's sound
//! cues are collected by a pass of the player over the document's saved form
//! (`TimelineBuilder`), mixed (`Mixer`, MIDI through a SoundFont when one is found) and fed
//! to the default output (`CpalOut`, with the default `sound` feature) through the
//! `Controller`, which follows the picture's clock.
//!
//! It also plays single sounds from the sound lists ([`EditorAudio::preview`],
//! `sound_preview`): the same output, with a mixer of that sound instead of the movie's.
//!
//! The output is opened on the first Play or preview (on a worker thread where there are
//! threads), so an editor that never plays never touches the sound device. `--null-audio`
//! opens none: only the clock runs, nothing is mixed (the renderer is dropped).

use std::sync::Arc;

#[cfg(feature = "sound")]
use mm_audio::output::{AudioOut as _, CpalOut as Device};
use mm_audio::soundfont::SoundFont;
use mm_audio::timeline::Clip;
use mm_audio::{Controller, Mixer, Timeline, TimelineBuilder};
use mm_core::Tag;
use mm_movie::{Movie, Player, PlayerOptions};

#[cfg(target_arch = "wasm32")]
use crate::sound_preview::context_gate;
use crate::sound_preview::{Gate, SoundPreview, Step, held_up};

/// Without the `sound` feature (no `cpal`, e.g. 32-bit Linux without 32-bit ALSA) there
/// is no output; everything else is the same.
#[cfg(not(feature = "sound"))]
struct Device;

#[cfg(not(feature = "sound"))]
impl Device {
    fn open() -> Result<(Device, Controller), String> {
        Err("this build has no sound output".into())
    }

    fn description(&self) -> String {
        String::new()
    }
}

/// An open output.
pub struct Output {
    /// The stream plays while it is kept here (`None`: a virtual device).
    #[allow(dead_code)]
    device: Option<Device>,
    /// Its callbacks run, and say how far behind it plays.
    live: bool,
    description: String,
    ctl: Controller,
}

type Opened = Result<Output, String>;

impl Output {
    /// The default output device.
    fn open() -> Opened {
        let (device, ctl) = Device::open()?;
        Ok(Output {
            description: device.description(),
            device: Some(device),
            live: true,
            ctl,
        })
    }

    /// No output at all: previews and the movie run on the clock, and what the controller
    /// is given goes nowhere (its renderer is dropped here).
    fn null() -> Output {
        Output {
            device: None,
            live: false,
            description: "to nowhere (--null-audio)".into(),
            ctl: mm_audio::realtime::channel_pair(44_100).0,
        }
    }
}

enum Out {
    /// Not asked for yet, or turned off (`--no-audio`).
    Closed,
    #[cfg(not(target_arch = "wasm32"))]
    Opening(std::sync::mpsc::Receiver<Opened>),
    Open(Box<Output>),
    /// Why there is none.
    Failed(String),
}

/// How long (seconds) a preview waits for a newly opened output's first callback, which
/// says how far behind it plays.
const FIRST_CALLBACK_S: f64 = 1.0;

/// What became of a preview ([`EditorAudio::preview_tick`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreviewEvent {
    Started,
    Ended,
    Failed(String),
}

pub struct EditorAudio {
    enabled: bool,
    out: Out,
    /// Why there is no sound, or what is heard.
    pub notice: String,
    /// The timeline of the document generation it was made for.
    timeline: Option<(u64, Arc<Timeline>)>,
    font: Option<Arc<SoundFont>>,
    font_tried: bool,
    /// Why there is no SoundFont (looked for, not found).
    font_error: Option<String>,
    #[cfg(not(target_arch = "wasm32"))]
    font_rx: Option<std::sync::mpsc::Receiver<Result<Arc<SoundFont>, String>>>,
    /// The output has the mixer of the movie's timeline of this generation (`None`: no
    /// mixer, an outdated one or a preview's).
    loaded: Option<u64>,
    /// The sound being played on its own.
    preview: Option<SoundPreview>,
    /// The clock when the open output was first waited for.
    opened_at: Option<f64>,
    /// The timelines given to the output, the movie's and the previews'.
    #[cfg(test)]
    pub heard: Vec<Arc<Timeline>>,
}

/// The sound cues of a movie, timed as the editor's player times its pictures.
pub fn timeline(movie: &Arc<Movie>) -> Timeline {
    let mut b = TimelineBuilder::default();
    let mut p = Player::new(
        movie.clone(),
        PlayerOptions {
            pose: false,
            ..PlayerOptions::default()
        },
    );
    let mut n = 0usize;
    while let Some(f) = p.next_frame() {
        b.add(&f);
        n += 1;
        if n > 5_000_000 {
            break;
        }
    }
    b.finish()
}

impl EditorAudio {
    pub fn new(enabled: bool) -> EditorAudio {
        EditorAudio {
            enabled,
            out: Out::Closed,
            notice: if enabled {
                String::new()
            } else {
                "sound off".into()
            },
            timeline: None,
            font: None,
            font_tried: false,
            font_error: None,
            #[cfg(not(target_arch = "wasm32"))]
            font_rx: None,
            loaded: None,
            preview: None,
            opened_at: None,
            #[cfg(test)]
            heard: Vec::new(),
        }
    }

    /// Sound that goes nowhere, as if to a device (`--null-audio`).
    pub fn null() -> EditorAudio {
        let mut a = EditorAudio::new(true);
        a.opened(Ok(Output::null()));
        a
    }

    fn open(&mut self) {
        if !self.enabled {
            return;
        }
        #[cfg(not(target_arch = "wasm32"))]
        if matches!(self.out, Out::Closed) {
            let (tx, rx) = std::sync::mpsc::channel();
            let spawned = std::thread::Builder::new()
                .name("audio-open".into())
                .spawn(move || {
                    let _ = tx.send(Output::open());
                });
            self.out = match spawned {
                Ok(_) => Out::Opening(rx),
                Err(e) => {
                    self.notice = format!("no sound ({e})");
                    Out::Failed(e.to_string())
                }
            };
        }
        #[cfg(target_arch = "wasm32")]
        if matches!(self.out, Out::Closed) {
            self.opened(Output::open());
        }
        if !self.font_tried {
            self.font_tried = true;
            let find = || {
                let p = mm_audio::soundfont::find(None, false)?;
                mm_audio::soundfont::load(&p)
            };
            #[cfg(not(target_arch = "wasm32"))]
            {
                let (tx, rx) = std::sync::mpsc::channel();
                match std::thread::Builder::new()
                    .name("soundfont".into())
                    .spawn(move || {
                        let _ = tx.send(find());
                    }) {
                    Ok(_) => self.font_rx = Some(rx),
                    Err(e) => self.font_error = Some(e.to_string()),
                }
            }
            #[cfg(target_arch = "wasm32")]
            {
                self.font = find().ok();
            }
        }
    }

    fn opened(&mut self, r: Opened) {
        match r {
            Ok(out) => {
                self.notice = format!("sound: {}", out.description);
                self.out = Out::Open(Box::new(out));
            }
            Err(e) => {
                self.notice = format!("no sound ({e})");
                self.out = Out::Failed(e);
            }
        }
    }

    /// Play starts on the movie of document generation `generation` (a preview stops).
    pub fn start(&mut self, movie: &Arc<Movie>, generation: u64) {
        if !self.enabled {
            return;
        }
        self.stop_preview();
        self.open();
        if self.timeline.as_ref().is_none_or(|t| t.0 != generation) {
            self.timeline = Some((generation, Arc::new(timeline(movie))));
        }
        self.load();
        if let Out::Open(o) = &mut self.out {
            o.ctl.seek();
        }
    }

    /// The document changed while playing (generation `generation`, played as `movie`):
    /// the sound follows it.
    pub fn follow(&mut self, movie: &Arc<Movie>, generation: u64) {
        if !self.enabled || self.timeline.as_ref().is_none_or(|t| t.0 == generation) {
            return;
        }
        self.timeline = Some((generation, Arc::new(timeline(movie))));
        self.load();
    }

    /// The generation of the timeline heard.
    pub fn generation(&self) -> Option<u64> {
        self.timeline.as_ref().map(|t| t.0)
    }

    /// Give the output a mixer of the current timeline, if it has none yet.
    fn load(&mut self) {
        let (Out::Open(o), Some((g, tl))) = (&mut self.out, &self.timeline) else {
            return;
        };
        if self.loaded == Some(*g) {
            return;
        }
        let m = Mixer::new(tl.clone(), o.ctl.rate(), self.font.as_ref());
        if let Some(n) = &m.midi_notice {
            self.notice = n.clone();
        }
        o.ctl.load(m);
        o.ctl.seek();
        self.loaded = Some(*g);
        #[cfg(test)]
        self.heard.push(tl.clone());
    }

    /// Follow the picture: `pos_ms` (movie time) is shown now.
    pub fn update(&mut self, pos_ms: f64, playing: bool) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            use std::sync::mpsc::TryRecvError;
            if let Out::Opening(rx) = &self.out {
                match rx.try_recv() {
                    Ok(r) => self.opened(r),
                    Err(TryRecvError::Disconnected) => {
                        self.opened(Err("opening the output failed".into()))
                    }
                    Err(TryRecvError::Empty) => {}
                }
            }
            if let Some(rx) = &self.font_rx {
                match rx.try_recv() {
                    Ok(Ok(f)) => {
                        self.font_rx = None;
                        self.set_font(f);
                    }
                    Ok(Err(e)) => {
                        self.font_rx = None;
                        self.font_failed(e);
                    }
                    Err(TryRecvError::Disconnected) => {
                        self.font_rx = None;
                        self.font_failed("loading it failed".into());
                    }
                    Err(TryRecvError::Empty) => {}
                }
            }
        }
        if playing {
            self.stop_preview();
            self.load();
        } else if self.preview.is_some() {
            // The output is the preview's.
            return;
        }
        if let Out::Open(o) = &mut self.out {
            o.ctl.update(pos_ms, playing, 1.0);
        }
    }

    // ---- previews ----

    /// Why no sound can be heard at all, as far as is known.
    pub fn unavailable(&self) -> Option<String> {
        match &self.out {
            _ if !self.enabled => Some("sound is off".into()),
            Out::Failed(e) => Some(format!("no sound ({e})")),
            _ => None,
        }
    }

    /// Play `clips` (the sounds `tags`) once, one after another, instead of any preview
    /// before: as soon as the output (and the SoundFont, if they need it) is there,
    /// unless stopped first. [`preview_tick`](Self::preview_tick) tells what became of it.
    pub fn preview(&mut self, tags: Vec<Tag>, clips: Vec<Clip>) {
        self.preview = None;
        // Also the movie's: it doesn't sound on while the preview waits.
        self.silence();
        if self.unavailable().is_some() {
            return;
        }
        self.open();
        self.preview = Some(SoundPreview::new(tags, clips));
    }

    /// Stop the preview, playing or waiting. The movie's mixer is made again when it
    /// plays.
    pub fn stop_preview(&mut self) {
        if self.preview.take().is_some() {
            self.silence();
        }
    }

    /// Nothing plays until another mixer is loaded.
    fn silence(&mut self) {
        if let Out::Open(o) = &mut self.out {
            o.ctl.unload();
        }
        self.loaded = None;
    }

    /// Whether a sound plays on its own, or waits to.
    pub fn previewing(&self) -> bool {
        self.preview.is_some()
    }

    /// Whether it is these sounds (one after another).
    pub fn is_preview(&self, tags: &[Tag]) -> bool {
        self.preview.as_ref().is_some_and(|p| p.is(tags))
    }

    /// When to come back ([`preview_tick`](Self::preview_tick)): soon, and when the
    /// preview ends. `None` without one.
    pub fn preview_wake(&self, now: f64) -> Option<f64> {
        let p = self.preview.as_ref()?;
        if p.starting() {
            return Some(now);
        }
        Some(p.ends_at().unwrap_or(f64::INFINITY).min(now + 0.05))
    }

    /// Whether the output is ready for the preview at clock `now`.
    fn gate(&mut self, now: f64, midi: bool) -> Gate {
        let o = match &self.out {
            Out::Closed => return Gate::Fail("sound is off".into()),
            #[cfg(not(target_arch = "wasm32"))]
            Out::Opening(_) => return Gate::Wait,
            Out::Failed(e) => return Gate::Fail(format!("no sound ({e})")),
            Out::Open(o) => o,
        };
        #[cfg(target_arch = "wasm32")]
        let context = context_gate(&mm_gui::web::audio_state());
        #[cfg(not(target_arch = "wasm32"))]
        let context = None;
        let font = (midi && self.font.is_none()).then(|| match &self.font_error {
            Some(e) => Gate::Fail(format!("MIDI music needs a SoundFont: {e}")),
            None => Gate::Wait,
        });
        if let Some(g) = held_up([context, font]) {
            return g;
        }
        let since = *self.opened_at.get_or_insert(now);
        if o.live && o.ctl.callbacks() == 0 && now - since < FIRST_CALLBACK_S {
            return Gate::Wait;
        }
        Gate::Ready {
            latency_ms: o.ctl.latency_ms(),
        }
    }

    /// Keep the preview going at clock `now` (seconds); call after
    /// [`update`](Self::update). Returns what happened to it, if anything did.
    pub fn preview_tick(&mut self, now: f64) -> Option<PreviewEvent> {
        let midi = self.preview.as_ref()?.has_midi();
        let gate = self.gate(now, midi);
        let step = self.preview.as_mut()?.poll(now, gate);
        let pos = match step {
            Step::Wait => return None,
            Step::At(ms) => ms,
            Step::Start(tl) => {
                let Out::Open(o) = &mut self.out else {
                    return None;
                };
                let m = Mixer::new(tl.clone(), o.ctl.rate(), self.font.as_ref());
                if let Some(n) = &m.midi_notice {
                    let n = n.clone();
                    self.stop_preview();
                    return Some(PreviewEvent::Failed(n));
                }
                // The output no longer has the movie's mixer.
                self.loaded = None;
                o.ctl.load(m);
                o.ctl.seek();
                #[cfg(test)]
                self.heard.push(tl);
                // Its clock starts at the next tick: this one's time is from before the
                // mixer was made, which can take long.
                return Some(PreviewEvent::Started);
            }
            Step::Ended => {
                self.stop_preview();
                return Some(PreviewEvent::Ended);
            }
            Step::Failed(e) => {
                self.stop_preview();
                return Some(PreviewEvent::Failed(e));
            }
        };
        if let Out::Open(o) = &mut self.out {
            o.ctl.update(pos, true, 1.0);
        }
        None
    }

    /// Whether the movie or sound being played has MIDI music and there is no SoundFont yet
    /// (in a browser the app downloads one: [`EditorAudio::set_font`]).
    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    pub fn wants_font(&self) -> bool {
        self.font.is_none()
            && matches!(self.out, Out::Open(..))
            && match &self.preview {
                Some(p) => p.has_midi(),
                None => self.timeline.as_ref().is_some_and(|t| t.1.has_midi()),
            }
    }

    /// There will be no SoundFont: `e` says why.
    pub fn font_failed(&mut self, e: String) {
        self.font_error = Some(e);
    }

    /// Use the SoundFont `font` for MIDI music from now on.
    pub fn set_font(&mut self, font: Arc<SoundFont>) {
        self.font = Some(font);
        self.font_error = None;
        // Remade with the SoundFont, so MIDI music is heard.
        self.loaded = None;
    }

    /// Whether the output is waiting to open (keep ticking).
    pub fn pending(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        {
            matches!(self.out, Out::Opening(_)) || self.font_rx.is_some()
        }
        #[cfg(target_arch = "wasm32")]
        {
            false
        }
    }
}

/// What a test opens, when it likes, in place of the device and the SoundFont.
#[cfg(test)]
pub struct Feed {
    pub out: std::sync::mpsc::Sender<Opened>,
    pub font: std::sync::mpsc::Sender<Result<Arc<SoundFont>, String>>,
}

#[cfg(test)]
impl Feed {
    /// The output opens: a virtual device the test pumps.
    pub fn open(&self) -> mm_audio::output::CaptureOut {
        let (cap, ctl) = mm_audio::output::CaptureOut::open(48_000);
        let out = Output {
            device: None,
            live: true,
            description: "test".into(),
            ctl,
        };
        assert!(self.out.send(Ok(out)).is_ok());
        cap
    }
}

#[cfg(test)]
impl EditorAudio {
    /// Sound whose device and SoundFont are being opened, as after a first Play; the
    /// test says when (no real device is ever opened).
    pub fn opening() -> (EditorAudio, Feed) {
        let (otx, orx) = std::sync::mpsc::channel();
        let (ftx, frx) = std::sync::mpsc::channel();
        let mut a = EditorAudio::new(true);
        a.out = Out::Opening(orx);
        a.font_tried = true;
        a.font_rx = Some(frx);
        (
            a,
            Feed {
                out: otx,
                font: ftx,
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A timeline of a movie with no sounds is empty, and a closed output ignores updates.
    #[test]
    fn quiet() {
        let mut a = EditorAudio::new(false);
        a.update(0.0, true);
        assert!(!a.pending());
        assert_eq!(a.notice, "sound off");
    }
}
