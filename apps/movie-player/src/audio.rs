//! The player's sound: an output (the default device through cpal, or a capture to a
//! WAVE file for headless checks), the controller that keeps it on the movie clock,
//! the SoundFont for MIDI music, volume and mute.
//!
//! Mixers are made on the loading thread (sounds decoded there); the SoundFont is
//! found and parsed there too, once. Nothing here blocks the UI thread: the output
//! callback is fed through `mm_audio::realtime`.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use mm_audio::output::{AudioOut, Backoff, CaptureOut};
use mm_audio::soundfont::SoundFont;
use mm_audio::{Controller, Mixer, Timeline};

use crate::session::AudioSpec;

/// The SoundFont, once looked for: found, or why not.
type FontSlot = Arc<Mutex<Option<Result<(Arc<SoundFont>, String), String>>>>;

enum Output {
    Device(mm_audio::output::CpalOut),
    /// The device went away (or the default output changed): reopening the default one.
    Lost(Backoff),
    Capture {
        out: CaptureOut,
        file: Option<mm_audio::wav::WavWriter>,
        /// UI clock when the capture started.
        t0: Option<f64>,
    },
}

pub struct Audio {
    ctl: Controller,
    out: Output,
    pub volume: f32,
    pub muted: bool,
    font: FontSlot,
    /// `--soundfont FILE`.
    font_path: Option<PathBuf>,
    /// Why MIDI is silent for the current movie, or an output problem.
    pub notice: String,
    /// The playing movie's timeline (to remake its mixer on a new device).
    timeline: Option<Arc<Timeline>>,
    /// UI clock of the last check for a new default device.
    last_check: f64,
    #[cfg(not(target_arch = "wasm32"))]
    font_rx: Option<std::sync::mpsc::Receiver<Result<String, String>>>,
    /// Without threads: the chosen SoundFont was parsed right away; `poll` reports it once.
    #[cfg(target_arch = "wasm32")]
    font_done: Option<Result<String, String>>,
}

/// The notice when the synthesizer failed while playing (a SoundFont it cannot play).
const MIDI_FAILED: &str = "MIDI music stopped: the synthesizer failed on this SoundFont";

/// Rate of the capture output.
const CAPTURE_RATE: u32 = 44_100;

impl Audio {
    /// Open the output: a capture to `capture` if given, else the default device.
    pub fn open(capture: Option<PathBuf>, font_path: Option<PathBuf>) -> Result<Audio, String> {
        let (out, ctl) = match capture {
            Some(p) => {
                let (out, ctl) = CaptureOut::open(CAPTURE_RATE);
                let file = mm_audio::wav::WavWriter::create(&p, 2, CAPTURE_RATE)
                    .map_err(|e| format!("--audio-capture {}: {e}", p.display()))?;
                (
                    Output::Capture {
                        out,
                        file: Some(file),
                        t0: None,
                    },
                    ctl,
                )
            }
            None => {
                let (out, ctl) =
                    mm_audio::output::CpalOut::open().map_err(|e| format!("no sound ({e})"))?;
                (Output::Device(out), ctl)
            }
        };
        Ok(Audio {
            ctl,
            out,
            volume: 1.0,
            muted: false,
            font: Arc::new(Mutex::new(None)),
            font_path,
            notice: String::new(),
            timeline: None,
            last_check: 0.0,
            #[cfg(not(target_arch = "wasm32"))]
            font_rx: None,
            #[cfg(target_arch = "wasm32")]
            font_done: None,
        })
    }

    pub fn description(&self) -> String {
        match &self.out {
            Output::Device(d) => d.description(),
            Output::Lost(_) => "no sound device (reconnecting)".into(),
            Output::Capture { out, .. } => out.description(),
        }
    }

    /// What a load needs, resolving the SoundFont on first use. Call on the loading
    /// thread (it may read and parse a SoundFont).
    pub fn spec_maker(&self) -> impl FnOnce() -> AudioSpec + Send + 'static {
        let slot = self.font.clone();
        let path = self.font_path.clone();
        let rate = self.ctl.rate();
        move || {
            let font = match slot.lock() {
                Ok(mut g) => {
                    let r = g.get_or_insert_with(|| {
                        let p = mm_audio::soundfont::find(path.as_deref(), false)?;
                        let f = mm_audio::soundfont::load(&p)?;
                        let name = p.file_name().map_or_else(
                            || p.display().to_string(),
                            |n| n.to_string_lossy().into_owned(),
                        );
                        Ok((f, name))
                    });
                    r.as_ref().ok().map(|(f, _)| f.clone())
                }
                Err(_) => None,
            };
            AudioSpec { rate, font }
        }
    }

    /// The SoundFont's name, or why there is none (once looked for).
    pub fn font_status(&self) -> Option<Result<String, String>> {
        let g = self.font.try_lock().ok()?;
        g.as_ref()
            .map(|r| r.as_ref().map(|(_, n)| n.clone()).map_err(Clone::clone))
    }

    /// Play `mixer` (a movie was opened).
    pub fn load(&mut self, mixer: Mixer) {
        self.notice = mixer.midi_notice.clone().unwrap_or_default();
        self.timeline = Some(mixer.timeline().clone());
        self.ctl.load(mixer);
    }

    /// The next position is a jump (seek, step, scene jump, rewind): the audio follows
    /// it however small it is.
    pub fn seek(&mut self) {
        self.ctl.seek();
    }

    /// Use the SoundFont in `bytes` (chosen in the UI) from now on: parsed off the UI
    /// thread where there are threads; [`poll`](Self::poll) picks it up.
    pub fn choose_font(&mut self, name: String, bytes: Vec<u8>) {
        let slot = self.font.clone();
        let parse = move || -> Result<String, String> {
            let f = mm_audio::soundfont::parse(&bytes).map_err(|e| format!("{name}: {e}"))?;
            if let Ok(mut g) = slot.lock() {
                *g = Some(Ok((f, name.clone())));
            }
            Ok(name)
        };
        #[cfg(not(target_arch = "wasm32"))]
        {
            let (tx, rx) = std::sync::mpsc::channel();
            self.notice = "Loading the SoundFont…".into();
            if std::thread::Builder::new()
                .name("soundfont".into())
                .spawn(move || {
                    let _ = tx.send(parse());
                })
                .is_ok()
            {
                self.font_rx = Some(rx);
            }
        }
        #[cfg(target_arch = "wasm32")]
        {
            let r = parse();
            if let Err(e) = &r {
                self.notice = e.clone();
            }
            self.font_done = Some(r);
        }
    }

    /// A chosen SoundFont finished loading: `Some(Ok(name))`, and the mixer must be
    /// remade ([`reload`](Self::reload)).
    pub fn poll(&mut self) -> Option<Result<String, String>> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let r = self.font_rx.as_ref()?.try_recv().ok()?;
            self.font_rx = None;
            if let Err(e) = &r {
                self.notice = e.clone();
            }
            Some(r)
        }
        #[cfg(target_arch = "wasm32")]
        {
            self.font_done.take()
        }
    }

    /// Remake the mixer of `tl` with the current SoundFont (after choosing one).
    pub fn reload(&mut self, tl: &Arc<Timeline>) {
        let font = self.font.try_lock().ok().and_then(|g| {
            g.as_ref()
                .and_then(|r| r.as_ref().ok().map(|(f, _)| f.clone()))
        });
        let m = Mixer::new(tl.clone(), self.ctl.rate(), font.as_ref());
        self.load(m);
    }

    pub fn unload(&mut self) {
        self.timeline = None;
        self.ctl.unload();
    }

    /// How often to ask whether the default output device changed (s).
    const DEVICE_CHECK_S: f64 = 2.0;

    /// Follow the picture at UI clock `clock` (seconds).
    pub fn update(&mut self, pos_ms: f64, playing: bool, speed: f64, clock: f64) {
        let mut lost = None;
        match &mut self.out {
            Output::Device(d) => {
                if d.lost() {
                    lost = Some(format!(
                        "sound: {}; reconnecting",
                        d.error().unwrap_or_else(|| "the device went away".into())
                    ));
                } else if clock - self.last_check >= Self::DEVICE_CHECK_S
                    && !cfg!(target_arch = "wasm32")
                {
                    // (A browser has one output, the page's; nothing to follow.)
                    self.last_check = clock;
                    if d.default_changed() {
                        lost = Some("sound: the default output changed; switching".into());
                    }
                }
            }
            Output::Lost(b) => {
                if b.due(clock) {
                    match mm_audio::output::CpalOut::open() {
                        Ok((out, ctl)) => {
                            self.ctl = ctl;
                            self.last_check = clock;
                            let desc = out.description();
                            self.out = Output::Device(out);
                            // A mixer at the new device's rate; the update below sends
                            // the current position.
                            if let Some(tl) = self.timeline.clone() {
                                self.reload(&tl);
                            }
                            if self.notice.is_empty() || self.notice.starts_with("sound:") {
                                self.notice = format!("sound: now on {desc}");
                            }
                        }
                        Err(e) => {
                            b.failed(clock);
                            self.notice =
                                format!("sound: no device ({e}); retrying in {:.0} s", b.delay());
                        }
                    }
                }
            }
            Output::Capture { out, file, t0 } => {
                // What the device played up to now, before this tick's commands.
                let start = *t0.get_or_insert(clock);
                out.pump(clock - start);
                let s = out.take();
                if let Some(f) = file
                    && let Err(e) = f.append(&s)
                {
                    self.notice = format!("audio capture: {e}");
                    *file = None;
                }
            }
        }
        if let Some(why) = lost {
            // Dropping the stream closes it; try again right away, then back off.
            self.out = Output::Lost(Backoff::default());
            self.notice = why;
        }
        self.ctl.set_volume(self.volume);
        self.ctl.set_muted(self.muted);
        self.ctl.update(pos_ms, playing, speed);
        if self.ctl.midi_failed() && !self.notice.starts_with(MIDI_FAILED) {
            self.notice = format!("{MIDI_FAILED} (try another SoundFont)");
        }
    }
}
