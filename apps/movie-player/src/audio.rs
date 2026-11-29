//! The player's sound: an output (the default device through cpal, or a capture to a
//! WAVE file for headless checks), the controller that keeps it on the movie clock,
//! the SoundFont for MIDI music, volume and mute.
//!
//! Mixers are made on the loading thread (sounds decoded there); the SoundFont is
//! found and parsed there too, once. Nothing here blocks the UI thread: the output
//! callback is fed through `mm_audio::realtime`.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use mm_audio::output::{AudioOut, CaptureOut};
use mm_audio::soundfont::SoundFont;
use mm_audio::{Controller, Mixer, Timeline};

use crate::session::AudioSpec;

/// The SoundFont, once looked for: found, or why not.
type FontSlot = Arc<Mutex<Option<Result<(Arc<SoundFont>, String), String>>>>;

enum Output {
    #[allow(dead_code)] // kept alive: dropping it stops the stream
    Device(mm_audio::output::CpalOut),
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
    #[cfg(not(target_arch = "wasm32"))]
    font_rx: Option<std::sync::mpsc::Receiver<Result<String, String>>>,
}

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
            #[cfg(not(target_arch = "wasm32"))]
            font_rx: None,
        })
    }

    pub fn description(&self) -> String {
        match &self.out {
            Output::Device(d) => d.description(),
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
        self.ctl.load(mixer);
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
            if let Err(e) = parse() {
                self.notice = e;
            }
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
            None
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
        self.ctl.unload();
    }

    /// Follow the picture at UI clock `clock` (seconds).
    pub fn update(&mut self, pos_ms: f64, playing: bool, speed: f64, clock: f64) {
        self.ctl.set_volume(self.volume);
        self.ctl.set_muted(self.muted);
        self.ctl.update(pos_ms, playing, speed);
        match &mut self.out {
            Output::Device(d) => {
                if let Some(e) = d.error() {
                    self.notice = format!("sound: {e}");
                }
            }
            Output::Capture { out, file, t0 } => {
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
    }
}
