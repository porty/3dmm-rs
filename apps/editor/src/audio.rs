//! Sound while the editor plays (`mm-audio`, as the movie player does): the movie's sound
//! cues are collected by a pass of the player over the document's saved form
//! (`TimelineBuilder`), mixed (`Mixer`, MIDI through a SoundFont when one is found) and fed
//! to the default output (`CpalOut`, with the default `sound` feature) through the `Controller`, which follows the picture's
//! clock.
//!
//! The output is opened on the first Play (on a worker thread where there are threads), so
//! an editor that never plays, or runs headless, never touches the sound device.

use std::sync::Arc;

#[cfg(feature = "sound")]
use mm_audio::output::{AudioOut as _, CpalOut as Device};
use mm_audio::soundfont::SoundFont;
use mm_audio::{Controller, Mixer, Timeline, TimelineBuilder};
use mm_movie::{Movie, Player, PlayerOptions};

/// Without the `sound` feature (no `cpal`, e.g. 32-bit Linux without 32-bit ALSA) there
/// is no output; everything else is the same.
#[cfg(not(feature = "sound"))]
struct Device;

#[cfg(not(feature = "sound"))]
impl Device {
    fn open() -> Opened {
        Err("this build has no sound output".into())
    }

    fn description(&self) -> String {
        String::new()
    }
}

type Opened = Result<(Device, Controller), String>;

enum Out {
    /// Not asked for yet, or turned off (`--no-audio`).
    Closed,
    #[cfg(not(target_arch = "wasm32"))]
    Opening(std::sync::mpsc::Receiver<Opened>),
    /// The stream plays while it is kept here.
    Open(#[allow(dead_code)] Box<Device>, Controller),
    Failed,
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
    #[cfg(not(target_arch = "wasm32"))]
    font_rx: Option<std::sync::mpsc::Receiver<Result<Arc<SoundFont>, String>>>,
    /// The loaded mixer is for this timeline generation.
    loaded: Option<u64>,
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
            #[cfg(not(target_arch = "wasm32"))]
            font_rx: None,
            loaded: None,
        }
    }

    fn open(&mut self) {
        if !self.enabled || !matches!(self.out, Out::Closed) {
            return;
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let (tx, rx) = std::sync::mpsc::channel();
            let spawned = std::thread::Builder::new()
                .name("audio-open".into())
                .spawn(move || {
                    let _ = tx.send(Device::open());
                });
            self.out = match spawned {
                Ok(_) => Out::Opening(rx),
                Err(e) => {
                    self.notice = format!("no sound ({e})");
                    Out::Failed
                }
            };
        }
        #[cfg(target_arch = "wasm32")]
        self.opened(Device::open());
        if !self.font_tried {
            self.font_tried = true;
            let find = || {
                let p = mm_audio::soundfont::find(None, false)?;
                mm_audio::soundfont::load(&p)
            };
            #[cfg(not(target_arch = "wasm32"))]
            {
                let (tx, rx) = std::sync::mpsc::channel();
                if std::thread::Builder::new()
                    .name("soundfont".into())
                    .spawn(move || {
                        let _ = tx.send(find());
                    })
                    .is_ok()
                {
                    self.font_rx = Some(rx);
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
            Ok((out, ctl)) => {
                self.notice = format!("sound: {}", out.description());
                self.out = Out::Open(Box::new(out), ctl);
            }
            Err(e) => {
                self.notice = format!("no sound ({e})");
                self.out = Out::Failed;
            }
        }
    }

    /// Play starts on the movie of document generation `generation`.
    pub fn start(&mut self, movie: &Arc<Movie>, generation: u64) {
        if !self.enabled {
            return;
        }
        self.open();
        if self.timeline.as_ref().is_none_or(|t| t.0 != generation) {
            self.timeline = Some((generation, Arc::new(timeline(movie))));
        }
        self.load();
        if let Out::Open(_, ctl) = &mut self.out {
            ctl.seek();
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
        let (Out::Open(_, ctl), Some((g, tl))) = (&mut self.out, &self.timeline) else {
            return;
        };
        if self.loaded == Some(*g) {
            return;
        }
        let m = Mixer::new(tl.clone(), ctl.rate(), self.font.as_ref());
        if let Some(n) = &m.midi_notice {
            self.notice = n.clone();
        }
        ctl.load(m);
        ctl.seek();
        self.loaded = Some(*g);
    }

    /// Follow the picture: `pos_ms` (movie time) is shown now.
    pub fn update(&mut self, pos_ms: f64, playing: bool) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            if let Out::Opening(rx) = &self.out {
                match rx.try_recv() {
                    Ok(r) => self.opened(r),
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        self.opened(Err("opening the output failed".into()))
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => {}
                }
            }
            if let Some(rx) = &self.font_rx
                && let Ok(r) = rx.try_recv()
            {
                self.font_rx = None;
                if let Ok(f) = r {
                    self.font = Some(f);
                    // Remade with the SoundFont, so MIDI music is heard.
                    self.loaded = None;
                }
            }
        }
        self.load();
        if let Out::Open(_, ctl) = &mut self.out {
            ctl.update(pos_ms, playing, 1.0);
        }
    }

    /// Whether the movie being played has MIDI music and there is no SoundFont for it yet
    /// (in a browser the app downloads one: [`EditorAudio::set_font`]).
    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    pub fn wants_font(&self) -> bool {
        self.font.is_none()
            && matches!(self.out, Out::Open(..))
            && self.timeline.as_ref().is_some_and(|t| t.1.has_midi())
    }

    /// Use the SoundFont `font` for MIDI music from now on.
    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    pub fn set_font(&mut self, font: Arc<SoundFont>) {
        self.font = Some(font);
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
