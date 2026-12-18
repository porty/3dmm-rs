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

use mm_playback::AudioSpec;

/// The SoundFont, once looked for: found, or why not.
type FontSlot = Arc<Mutex<Option<Result<(Arc<SoundFont>, String), String>>>>;

/// What opening the default device gives.
type Opened = Result<(mm_audio::output::CpalOut, Controller), String>;

enum Output {
    Device(mm_audio::output::CpalOut),
    /// The device went away (or the default output changed): reopening the default one
    /// (when [`Audio::backoff`] says).
    Lost,
    /// Opening it on a worker thread (opening can block).
    #[cfg(not(target_arch = "wasm32"))]
    Opening(std::sync::mpsc::Receiver<Opened>),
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
    /// That check, running on a worker thread (asking the audio host can block).
    #[cfg(not(target_arch = "wasm32"))]
    check_rx: Option<std::sync::mpsc::Receiver<bool>>,
    /// When to reopen a lost device; a reopened one is on trial until it has played.
    backoff: Backoff,
    /// The output's callbacks at the last update, and the UI clock when they last ran.
    callbacks: u64,
    callbacks_at: f64,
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
            check_rx: None,
            backoff: Backoff::default(),
            callbacks: 0,
            callbacks_at: f64::NAN,
            #[cfg(not(target_arch = "wasm32"))]
            font_rx: None,
            #[cfg(target_arch = "wasm32")]
            font_done: None,
        })
    }

    pub fn description(&self) -> String {
        match &self.out {
            Output::Device(d) => d.description(),
            Output::Lost => "no sound device (reconnecting)".into(),
            #[cfg(not(target_arch = "wasm32"))]
            Output::Opening(_) => "no sound device (opening)".into(),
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
        self.notice = match (&mixer.midi_notice, mixer.midi_left_out) {
            (Some(n), _) => n.clone(),
            (None, (n, all)) if n > 0 => format!(
                "{n} of {all} notes of the MIDI music are left out: pitched too high for the \
                 SoundFont"
            ),
            _ => String::new(),
        };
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
    #[cfg(not(target_arch = "wasm32"))]
    const DEVICE_CHECK_S: f64 = 2.0;
    /// A device whose callbacks stop this long is reopened (s): errors cpal does not
    /// call fatal (an unclassified backend error) leave the stream as it is.
    #[cfg(not(target_arch = "wasm32"))]
    const STALL_S: f64 = 5.0;

    /// Open the default device: on a worker thread where there are threads.
    fn start_open(&mut self, clock: f64) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let (tx, rx) = std::sync::mpsc::channel();
            let spawned = std::thread::Builder::new()
                .name("audio-open".into())
                .spawn(move || {
                    let _ = tx.send(mm_audio::output::CpalOut::open());
                });
            match spawned {
                Ok(_) => self.out = Output::Opening(rx),
                Err(e) => self.opened(Err(format!("no thread to open it on ({e})")), clock),
            }
        }
        #[cfg(target_arch = "wasm32")]
        self.opened(mm_audio::output::CpalOut::open(), clock);
    }

    /// The default device opened, or did not.
    fn opened(&mut self, r: Opened, clock: f64) {
        match r {
            Ok((out, ctl)) => {
                self.ctl = ctl;
                self.last_check = clock;
                self.callbacks = 0;
                self.callbacks_at = clock;
                self.backoff.opened(clock);
                let desc = out.description();
                self.out = Output::Device(out);
                // A mixer at the new device's rate; the update after sends the current
                // position.
                if let Some(tl) = self.timeline.clone() {
                    self.reload(&tl);
                }
                if self.notice.is_empty() || self.notice.starts_with("sound:") {
                    self.notice = format!("sound: now on {desc}");
                }
            }
            Err(e) => {
                self.out = Output::Lost;
                self.backoff.failed(clock);
                self.notice = format!(
                    "sound: no device ({e}); retrying in {:.0} s",
                    self.backoff.delay()
                );
            }
        }
    }

    /// Why the device must be reopened, if it must.
    fn device_lost(&mut self, clock: f64) -> Option<String> {
        let Output::Device(d) = &self.out else {
            return None;
        };
        if d.lost() {
            return Some(format!(
                "sound: {}; reconnecting",
                d.error().unwrap_or_else(|| "the device went away".into())
            ));
        }
        let n = self.ctl.callbacks();
        let running = n > self.callbacks;
        if running || self.callbacks_at.is_nan() {
            self.callbacks = n;
            self.callbacks_at = clock;
        }
        self.backoff.settle(clock, running);
        #[cfg(not(target_arch = "wasm32"))]
        {
            if clock - self.callbacks_at > Self::STALL_S {
                return Some("sound: the output stopped; reconnecting".into());
            }
            // (A browser has one output, the page's; nothing to follow there.)
            if let Some(rx) = &self.check_rx {
                match rx.try_recv() {
                    Ok(true) => {
                        self.check_rx = None;
                        return Some("sound: the default output changed; switching".into());
                    }
                    Ok(false) | Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        self.check_rx = None;
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => {}
                }
            } else if clock - self.last_check >= Self::DEVICE_CHECK_S {
                self.last_check = clock;
                if let Some(check) = d.default_change_check() {
                    let (tx, rx) = std::sync::mpsc::channel();
                    if std::thread::Builder::new()
                        .name("audio-default".into())
                        .spawn(move || {
                            let _ = tx.send(check());
                        })
                        .is_ok()
                    {
                        self.check_rx = Some(rx);
                    }
                }
            }
        }
        None
    }

    /// Follow the picture at UI clock `clock` (seconds).
    pub fn update(&mut self, pos_ms: f64, playing: bool, speed: f64, clock: f64) {
        if let Some(why) = self.device_lost(clock) {
            // Dropping the stream closes it. Reopen at once if it had been playing,
            // else (it failed again on trial) after a longer wait.
            self.out = Output::Lost;
            #[cfg(not(target_arch = "wasm32"))]
            {
                self.check_rx = None;
            }
            self.backoff.lost(clock);
            self.notice = why;
        }
        match &mut self.out {
            Output::Device(_) => {}
            Output::Lost => {
                if self.backoff.due(clock) {
                    self.start_open(clock);
                }
            }
            #[cfg(not(target_arch = "wasm32"))]
            Output::Opening(rx) => match rx.try_recv() {
                Ok(r) => self.opened(r, clock),
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.opened(Err("opening it failed".into()), clock)
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            },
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
        self.ctl.set_volume(self.volume);
        self.ctl.set_muted(self.muted);
        self.ctl.update(pos_ms, playing, speed);
        if self.ctl.midi_failed() && !self.notice.starts_with(MIDI_FAILED) {
            self.notice = format!("{MIDI_FAILED} (try another SoundFont)");
        }
    }
}
