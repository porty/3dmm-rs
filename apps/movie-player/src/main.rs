//! Movie player: opens 3D Movie Maker movies (`.3mm`) and plays them in real time with
//! `mm-movie`'s frame-exact player and CPU renderer. Scenes list, timeline scrubber, frame
//! stepping, speed, faithful (8-bit) or smooth rendering, and sound (`mm-audio`: waves,
//! MIDI music with a General MIDI SoundFont), with volume and mute. Sound follows the
//! movie clock: pauses, seeks and speed (at ½×, 2× and 4× it plays slower or faster,
//! pitch included).
//!
//! Content comes from `MM_CONTENT_DIR` or `--content DIR`; movies from the Open button, the
//! command line, or a list of the `*.3mm` files under `MM_MOVIES_DIR`. In a browser
//! (`mm-web`) the content is the site's bundled original content, a zip or a picked folder;
//! the list holds the site's sample movies and those found in the zip or folder. The page's
//! query string can ask for a movie: `?movie=VENUS31&play` (loads the original content
//! first if nothing is loaded). Sound starts with the first click or key press.
//!
//! Smooth motion blends the actors' motion between 3DMM's 6 frames a second at the
//! display's rate (`mm_movie::smooth`). Export… (native only) writes a video with
//! `mmmovie video`'s engine on a background thread: a preset (faithful, 1080p, 4K),
//! smooth motion, the frame rate, a progress bar and Cancel (needs ffmpeg).
//!
//! Keys: Space play/pause, Left/Right previous/next frame, Home rewind, PageUp/PageDown
//! previous/next scene, S smooth (truecolor), B smooth motion, T text boxes, M mute,
//! 1/2/3/4 speed ½×/1×/2×/4×. Click the stage to end a wait-for-click pause.
//!
//! Command line (besides Rune's headless flags):
//! `movie-player [MOVIE.3mm] [--content DIR] [--seek SCENE:FRAME | --seek-time SECONDS]
//! [--paused] [--smooth] [--smooth-motion] [--render-scale N] [--no-text] [--no-audio] [--soundfont FILE]
//! [--volume 0..1] [--audio-capture OUT.wav]`, where SCENE is the 0-based scene index.
//! The SoundFont is `--soundfont`, `MM_SOUNDFONT`, one in the usual places, or one chosen
//! with the "SoundFont…" button. `--audio-capture` writes what would be played to a WAVE
//! file instead of the sound card, on the UI clock (headless runs use a virtual clock).
//! Headless: `movie-player Venus31.3mm --seek 4:29 --paused --snap out.png --at 1 --size
//! 1280x800 --scale 1`.

#![forbid(unsafe_code)]
// Release builds on Windows are GUI-subsystem programs: no console window opens with them.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod audio;
#[cfg(not(target_arch = "wasm32"))]
mod export;

use std::path::PathBuf;
use std::sync::Arc;

use audio::Audio;
use mm_content::Library;
use mm_gui::files::{FileRequest, OpenedResult, open_file_button};
use mm_gui::widgets::{
    button, caption, heading, label, list, slider, spacer, toggle_button, toolbar,
};
use mm_gui::{
    App, Cx, El, Filter, Framebuffer, FramebufferView, Key, KeyEvent, Scaling, Theme, Ticker,
    ViewEvent, ViewOptions, col, row,
};
use mm_movie::render::{Mode, RenderSettings};
use mm_playback::{Pausing, Session, Shown};

const SPEEDS: [f64; 4] = [0.5, 1.0, 2.0, 4.0];

/// Where a listed movie is.
enum MovieSrc {
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    Path(PathBuf),
    /// In an ISO image of the CD.
    #[cfg(not(target_arch = "wasm32"))]
    Iso(mm_content::locate::MovieRef),
    #[cfg(target_arch = "wasm32")]
    Web(mm_web::MovieSrc),
}

struct MovieEntry {
    name: String,
    folder: String,
    src: MovieSrc,
}

impl MovieEntry {
    fn path(&self) -> Option<&std::path::Path> {
        match &self.src {
            MovieSrc::Path(p) => Some(p),
            #[cfg(not(target_arch = "wasm32"))]
            MovieSrc::Iso(_) => None,
            #[cfg(target_arch = "wasm32")]
            MovieSrc::Web(_) => None,
        }
    }
}

/// Largest movie file opened (3DMM's own are well under 10 MB).
const MAX_MOVIE_BYTES: u64 = 256 << 20;

/// Read a movie file, refusing anything larger than [`MAX_MOVIE_BYTES`].
fn read_movie(path: &std::path::Path) -> Result<Vec<u8>, String> {
    use std::io::Read as _;
    let f = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut bytes = Vec::new();
    f.take(MAX_MOVIE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    if bytes.len() as u64 > MAX_MOVIE_BYTES {
        return Err(format!(
            "{}: larger than {} MB; not a movie",
            path.display(),
            MAX_MOVIE_BYTES >> 20
        ));
    }
    Ok(bytes)
}

/// Where a movie to load comes from.
enum LoadSource {
    Path(PathBuf),
    Bytes(Vec<u8>),
    #[cfg(not(target_arch = "wasm32"))]
    Ref(mm_content::locate::MovieRef),
}

impl LoadSource {
    fn read(self) -> Result<Vec<u8>, String> {
        match self {
            LoadSource::Path(p) => read_movie(&p),
            LoadSource::Bytes(b) => Ok(b),
            #[cfg(not(target_arch = "wasm32"))]
            LoadSource::Ref(r) => r.read(MAX_MOVIE_BYTES),
        }
    }
}

/// A movie being loaded (off the UI thread where there are threads).
struct Loading {
    name: String,
    /// Which load this is (a newer one supersedes it).
    id: u64,
    /// Set when a newer load supersedes this one: the thread drops its result.
    #[cfg(not(target_arch = "wasm32"))]
    cancel: Arc<std::sync::atomic::AtomicBool>,
    #[cfg(not(target_arch = "wasm32"))]
    rx: std::sync::mpsc::Receiver<Result<Session, String>>,
    /// Without threads: the bytes, loaded on the next tick (after "Loading…" is shown).
    #[cfg(target_arch = "wasm32")]
    bytes: Option<Vec<u8>>,
}

struct Player {
    lib: Option<Arc<Library>>,
    /// The first-run content picker, while there is no content (desktop).
    #[cfg(not(target_arch = "wasm32"))]
    picker: Option<mm_gui::content::ContentPicker>,
    loading: Option<Loading>,
    /// The newest load requested while another was still running: started when that one
    /// ends, so at most one load thread runs and stale ones never pile up.
    pending: Option<(String, u64, LoadSource)>,
    loads: u64,
    movies: Vec<MovieEntry>,
    selected_movie: Option<usize>,
    /// Bumped by every movie the user picks: a download for an earlier pick that lands
    /// late is dropped instead of replacing the later one.
    picks: u64,
    session: Option<Session>,
    /// Movie time on screen (ms).
    pos_ms: f64,
    playing: bool,
    speed: f64,
    last_clock: Option<f64>,
    mode: Mode,
    render_scale: u32,
    text: bool,
    /// Blend the actors' motion between 3DMM's frames.
    smooth_motion: bool,
    pixel_exact: bool,
    #[cfg(not(target_arch = "wasm32"))]
    export: export::ExportUi,
    fb: Framebuffer,
    view: FramebufferView,
    /// `(generation, what)` presented last.
    presented: Option<(u64, Shown)>,
    /// Bumped whenever the picture must be presented again (settings, new movie).
    generation: u64,
    status: String,
    /// The status line as last built (rebuild the view when it changes).
    last_info: String,
    /// Sound output (`None`: no device, or `--no-audio`).
    audio: Option<Audio>,
    /// Why there is no sound.
    audio_off: String,
    #[cfg(target_arch = "wasm32")]
    web: Web,
}

/// The browser side: content, the deferred sound start, the SoundFont download, and what
/// the page's query string asked for.
#[cfg(target_arch = "wasm32")]
#[derive(Default)]
struct Web {
    content: mm_web::Content,
    /// `content.generation` last taken over.
    generation: u64,
    /// Sound is opened at the first user gesture (browsers refuse it before); tried once.
    audio_tried: bool,
    /// The SoundFont download, while it runs.
    font: Option<mm_gui::web::Progress>,
    /// The SoundFont was asked for (once: when the sound plays and a movie has music).
    font_asked: bool,
    /// The downloaded SoundFont, parsed on a tick while the movie is paused, and whether
    /// to play on after that (the parse blocks the page: done mid-playback the movie
    /// clock would jump and the sound stutter).
    font_bytes: Option<(String, Vec<u8>, bool)>,
    /// The tick showing "loading the SoundFont" has been drawn: parse now.
    font_shown: bool,
    /// `?movie=NAME`: open it once the content is there.
    want_movie: Option<String>,
    /// `?play`: start playing what opens.
    autoplay: bool,
}

fn fmt_time(ms: f64) -> String {
    let s = (ms / 1000.0).max(0.0);
    format!("{}:{:04.1}", (s / 60.0).floor() as u64, s % 60.0)
}

/// The movies to list: every `*.3mm` under `MM_MOVIES_DIR` (a path list) or the
/// settings file's `movies` folder, then the sample movies that come with the content
/// (`SAMPLES` on the CD or in its ISO image).
#[cfg(not(target_arch = "wasm32"))]
fn find_movies(content: Option<&std::path::Path>) -> Vec<MovieEntry> {
    use mm_content::locate::{self, MovieRef};
    let mut dirs: Vec<PathBuf> = std::env::var_os("MM_MOVIES_DIR")
        .map(|v| std::env::split_paths(&v).collect())
        .unwrap_or_default();
    if dirs.is_empty()
        && let Some(m) = locate::Settings::load().movies
    {
        dirs.push(m);
    }
    let mut found: Vec<locate::MovieEntry> =
        dirs.iter().flat_map(|d| locate::movies_in_dir(d)).collect();
    if let Some(c) = content {
        found.extend(locate::sample_movies(c));
    }
    let mut out: Vec<MovieEntry> = found
        .into_iter()
        .map(|m| MovieEntry {
            name: m.name,
            folder: m.folder,
            src: match m.source {
                MovieRef::File(p) => MovieSrc::Path(p),
                r => MovieSrc::Iso(r),
            },
        })
        .collect();
    out.sort_by_key(|m| (m.name.to_lowercase(), m.folder.to_lowercase()));
    out
}

#[cfg(target_arch = "wasm32")]
fn find_movies(_content: Option<&std::path::Path>) -> Vec<MovieEntry> {
    Vec::new()
}

/// Our own command line (Rune takes its flags first).
#[derive(Default)]
struct Args {
    movie: Option<PathBuf>,
    /// `--content DIR`, repeatable: the content, then content packs.
    content: Vec<PathBuf>,
    seek: Option<(usize, i32)>,
    seek_time: Option<f64>,
    paused: bool,
    smooth: bool,
    smooth_motion: bool,
    scale: Option<u32>,
    no_text: bool,
    no_audio: bool,
    soundfont: Option<PathBuf>,
    volume: Option<f32>,
    audio_capture: Option<PathBuf>,
    errors: Vec<String>,
}

fn parse_args(argv: &[String]) -> Args {
    let mut a = Args::default();
    let mut missing = Vec::new();
    let mut it = argv.iter();
    while let Some(arg) = it.next() {
        let mut value = |name: &str| {
            let v = it.next().cloned();
            if v.is_none() {
                missing.push(format!("{name} needs a value"));
            }
            v
        };
        match arg.as_str() {
            "--content" => a.content.extend(value("--content").map(PathBuf::from)),
            "--seek" => {
                if let Some(v) = value("--seek") {
                    match v
                        .split_once(':')
                        .and_then(|(s, f)| Some((s.parse().ok()?, f.parse().ok()?)))
                    {
                        Some(sf) => a.seek = Some(sf),
                        None => a.errors.push(format!("--seek SCENE:FRAME, not {v:?}")),
                    }
                }
            }
            "--seek-time" => {
                if let Some(v) = value("--seek-time") {
                    match v.parse::<f64>() {
                        Ok(t) if t.is_finite() => a.seek_time = Some(t),
                        _ => a.errors.push(format!("--seek-time SECONDS, not {v:?}")),
                    }
                }
            }
            "--render-scale" => {
                if let Some(v) = value("--render-scale") {
                    a.scale = v.parse().ok().filter(|&n| (1..=4).contains(&n));
                }
            }
            "--soundfont" => a.soundfont = value("--soundfont").map(PathBuf::from),
            "--audio-capture" => a.audio_capture = value("--audio-capture").map(PathBuf::from),
            "--volume" => {
                if let Some(v) = value("--volume") {
                    match v.parse::<f32>() {
                        Ok(x) if (0.0..=1.0).contains(&x) => a.volume = Some(x),
                        _ => a.errors.push(format!("--volume 0..1, not {v:?}")),
                    }
                }
            }
            "--no-audio" => a.no_audio = true,
            "--paused" => a.paused = true,
            "--smooth" => a.smooth = true,
            "--smooth-motion" => a.smooth_motion = true,
            "--no-text" => a.no_text = true,
            s if !s.starts_with("--") && a.movie.is_none() => a.movie = Some(PathBuf::from(s)),
            s => a.errors.push(format!("unknown argument {s:?}")),
        }
    }
    a.errors.append(&mut missing);
    a
}

impl Player {
    fn settings(&self) -> RenderSettings {
        RenderSettings {
            scale: self.render_scale,
            mode: self.mode,
            supersample: if self.mode == Mode::Smooth { 2 } else { 1 },
            text: self.text,
            ..RenderSettings::default()
        }
    }

    fn toggle_smooth_motion(&mut self) {
        self.smooth_motion = !self.smooth_motion;
        if let Some(s) = self.session.as_mut() {
            s.smooth_motion = self.smooth_motion;
        }
        self.generation += 1;
    }

    fn apply_settings(&mut self) {
        let s = self.settings();
        if let Some(ses) = self.session.as_mut()
            && let Err(e) = ses.set_settings(s)
        {
            self.status = e;
        }
        self.generation += 1;
    }

    /// Open a movie synchronously (command line).
    fn open_bytes_now(&mut self, name: String, bytes: Vec<u8>) {
        let Some(lib) = self.lib.clone() else {
            self.no_library(&name);
            return;
        };
        let spec = self.audio.as_ref().map(|a| a.spec_maker()());
        let r = Session::open(&lib, name.clone(), bytes, self.settings(), spec);
        self.opened(&name, r);
    }

    fn no_library(&mut self, name: &str) {
        self.status = format!("{name}: the 3D Movie Maker content isn't loaded yet");
    }

    /// Start loading a movie; the UI keeps running and shows "Loading…".
    fn open_bytes(&mut self, name: String, bytes: Vec<u8>) {
        self.open_source(name, LoadSource::Bytes(bytes));
    }

    /// Start loading a movie from `src` (read on the loading thread). A load still running
    /// is superseded: its result will be dropped, and this one starts when it ends.
    fn open_source(&mut self, name: String, src: LoadSource) {
        if self.lib.is_none() {
            self.no_library(&name);
            return;
        }
        self.loads += 1;
        self.playing = false;
        self.status = format!("Loading {name}…");
        if let Some(a) = self.audio.as_mut() {
            a.unload();
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(l) = &self.loading {
            l.cancel.store(true, std::sync::atomic::Ordering::SeqCst);
            self.pending = Some((name, self.loads, src));
            return;
        }
        self.start_load(name, self.loads, src);
    }

    fn start_load(&mut self, name: String, id: u64, src: LoadSource) {
        let Some(lib) = self.lib.clone() else {
            self.no_library(&name);
            return;
        };
        #[cfg(not(target_arch = "wasm32"))]
        {
            use std::sync::atomic::{AtomicBool, Ordering};
            let (tx, rx) = std::sync::mpsc::channel();
            let settings = self.settings();
            let n = name.clone();
            let cancel = Arc::new(AtomicBool::new(false));
            let c = cancel.clone();
            let spec = self.audio.as_ref().map(|a| a.spec_maker());
            let spawned = std::thread::Builder::new()
                .name("load-movie".into())
                .spawn(move || {
                    let r = src.read().and_then(|bytes| {
                        if c.load(Ordering::SeqCst) {
                            return Err("superseded".into());
                        }
                        let spec: Option<mm_playback::AudioSpec> = spec.map(|f| f());
                        Session::open(&lib, n, bytes, settings, spec)
                    });
                    // A superseded load's result is dropped here, not on the UI thread.
                    if !c.load(Ordering::SeqCst) {
                        let _ = tx.send(r);
                    }
                });
            if let Err(e) = spawned {
                self.status = format!("{name}: {e}");
                return;
            }
            self.loading = Some(Loading {
                name,
                id,
                cancel,
                rx,
            });
        }
        #[cfg(target_arch = "wasm32")]
        {
            drop(lib);
            match src.read() {
                Ok(bytes) => {
                    self.loading = Some(Loading {
                        name,
                        id,
                        bytes: Some(bytes),
                    })
                }
                Err(e) => self.status = e,
            }
        }
    }

    /// Finish a load if it is done (and start the pending one). Returns whether something
    /// changed.
    fn poll_loading(&mut self) -> bool {
        let Some(l) = self.loading.as_mut() else {
            return false;
        };
        #[cfg(not(target_arch = "wasm32"))]
        let r = match l.rx.try_recv() {
            Ok(r) => r,
            Err(std::sync::mpsc::TryRecvError::Empty) => return false,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                Err(format!("{}: loading failed", l.name))
            }
        };
        #[cfg(target_arch = "wasm32")]
        let r = {
            let Some(bytes) = l.bytes.take() else {
                return false;
            };
            match self.lib.clone() {
                Some(lib) => {
                    let spec = self.audio.as_ref().map(|a| a.spec_maker()());
                    Session::open(&lib, l.name.clone(), bytes, self.settings(), spec)
                }
                None => Err(format!("{}: no content library", l.name)),
            }
        };
        let Some(l) = self.loading.take() else {
            return false;
        };
        if l.id == self.loads {
            self.opened(&l.name, r);
        }
        if let Some((name, id, src)) = self.pending.take() {
            self.start_load(name, id, src);
        }
        true
    }

    fn opened(&mut self, name: &str, r: Result<Session, String>) {
        match r {
            Ok(mut s) => {
                s.smooth_motion = self.smooth_motion;
                // Settings may have changed while it loaded.
                if let Err(e) = s.set_settings(self.settings()) {
                    self.status = e;
                    return;
                }
                self.status = format!(
                    "{}: {} scenes, {} pictures, {}",
                    name,
                    s.scenes.len(),
                    s.pics.len(),
                    fmt_time(s.total_ms)
                );
                if let (Some(a), Some(m)) = (self.audio.as_mut(), s.mixer.take()) {
                    a.load(m);
                    self.status += &format!(" · ♪ {}", a.description());
                    if let Some(Ok(font)) = a.font_status()
                        && s.timeline.has_midi()
                    {
                        self.status += &format!(", MIDI with {font}");
                    }
                }
                if !s.movie.warnings.is_empty() || !s.movie.data.warnings.is_empty() {
                    self.status += &format!(
                        " · {} load warnings",
                        s.movie.warnings.len() + s.movie.data.warnings.len()
                    );
                }
                self.session = Some(s);
                self.pos_ms = 0.0;
                self.playing = false;
                #[cfg(target_arch = "wasm32")]
                {
                    self.playing = std::mem::take(&mut self.web.autoplay);
                    self.last_clock = None;
                }
                self.generation += 1;
            }
            Err(e) => self.status = e,
        }
    }

    fn open_path(&mut self, path: &std::path::Path, now: bool) {
        let name = path.file_name().map_or_else(
            || path.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
        if now {
            match read_movie(path) {
                Ok(bytes) => self.open_bytes_now(name, bytes),
                Err(e) => self.status = e,
            }
        } else {
            // Read on the loading thread, not the UI thread.
            self.open_source(name, LoadSource::Path(path.to_path_buf()));
        }
    }

    fn select_movie(&mut self, i: usize) {
        if self.selected_movie == Some(i) && (self.session.is_some() || self.loading.is_some()) {
            return;
        }
        self.selected_movie = Some(i);
        self.picks += 1;
        let Some(m) = self.movies.get(i) else {
            return;
        };
        match &m.src {
            MovieSrc::Path(p) => {
                let p = p.clone();
                self.open_path(&p, false);
            }
            #[cfg(not(target_arch = "wasm32"))]
            MovieSrc::Iso(r) => {
                let (name, r) = (format!("{}.3mm", m.name), r.clone());
                self.open_source(name, LoadSource::Ref(r));
            }
            #[cfg(target_arch = "wasm32")]
            MovieSrc::Web(src) => {
                let name = format!("{}.3mm", m.name);
                match src.clone() {
                    mm_web::MovieSrc::Bytes(b) => self.open_bytes(name, (*b).clone()),
                    mm_web::MovieSrc::Url { url, cache, expect } => {
                        self.status = format!("Downloading {name}…");
                        let pick = self.picks;
                        mm_web::fetch_data::<Player>(url, cache, expect, move |s, r| {
                            if s.picks != pick {
                                return; // a later pick superseded this one
                            }
                            match r {
                                Ok(bytes) => s.open_bytes(name, bytes),
                                Err(e) => s.status = e,
                            }
                        });
                    }
                }
            }
        }
    }

    fn on_opened(&mut self, r: OpenedResult) {
        match r {
            Ok(Some(f)) => {
                self.picks += 1;
                self.selected_movie = f
                    .path
                    .as_ref()
                    .and_then(|p| self.movies.iter().position(|m| m.path() == Some(p)));
                self.open_bytes(f.name, f.bytes);
            }
            Ok(None) => {}
            Err(e) => self.status = format!("Open: {e}"),
        }
    }

    /// The movie position jumps (any navigation): the sound follows however small the
    /// jump is, instead of taking it for clock drift.
    fn jumped(&mut self) {
        if let Some(a) = self.audio.as_mut() {
            a.seek();
        }
    }

    /// Show timeline picture `k` complete (paused seeks, steps, scene jumps).
    fn goto_pic(&mut self, k: usize) {
        if let Some(s) = self.session.as_mut() {
            s.goto(k);
            self.pos_ms = s.cur.shown_ms();
            self.jumped();
        }
    }

    /// Seek to a movie time (scrubber).
    fn seek_time(&mut self, ms: f64) {
        let Some(s) = self.session.as_mut() else {
            return;
        };
        let ms = ms.clamp(0.0, s.total_ms);
        let k = s.pic_at(ms);
        if k as u64 != s.cur.index {
            s.goto(k);
        }
        self.pos_ms = ms.max(s.cur.time_ms);
        self.jumped();
    }

    fn goto_scene(&mut self, scene: usize) {
        if let Some(k) = self
            .session
            .as_ref()
            .and_then(|s| s.scenes.get(scene))
            .and_then(|r| r.first_pic)
        {
            self.goto_pic(k);
        }
    }

    fn step_scene(&mut self, d: isize) {
        if let Some(s) = self.session.as_ref() {
            let n = s.scenes.len() as isize;
            let next = (s.cur.scene as isize + d).clamp(0, (n - 1).max(0));
            self.goto_scene(next as usize);
        }
    }

    fn step_frame(&mut self, forward: bool) {
        self.playing = false;
        let k = self.session.as_ref().and_then(|s| {
            if forward {
                s.next_frame_pic()
            } else {
                s.prev_frame_pic()
            }
        });
        match k {
            Some(k) => self.goto_pic(k),
            // Already at the first frame: show it complete.
            None if !forward => {
                if let Some(s) = self.session.as_ref() {
                    self.pos_ms = self.pos_ms.max(s.cur.shown_ms());
                    self.jumped();
                }
            }
            None => {}
        }
    }

    fn toggle_play(&mut self) {
        if self.playing {
            self.playing = false;
            return;
        }
        if let Some(s) = self.session.as_ref() {
            if s.cur.last && self.pos_ms >= s.total_ms {
                self.rewind();
            }
            self.playing = true;
            self.last_clock = None;
        }
    }

    fn rewind(&mut self) {
        if let Some(s) = self.session.as_mut() {
            s.goto(0);
            self.pos_ms = 0.0;
            self.jumped();
        }
    }

    fn stop(&mut self) {
        self.playing = false;
        self.rewind();
    }

    fn set_speed(&mut self, v: f64) {
        self.speed = v;
    }

    fn on_view(&mut self, e: ViewEvent) {
        if let ViewEvent::DragStart { .. } = e
            && let Some(s) = self.session.as_ref()
            && s.pausing(self.pos_ms) == Some(Pausing::Click)
        {
            self.pos_ms = s.cur_end();
            self.jumped();
        }
    }

    fn info(&self) -> String {
        if let Some(l) = &self.loading {
            return format!("Loading {}…", l.name);
        }
        let Some(s) = self.session.as_ref() else {
            return "No movie".into();
        };
        let f = &s.cur;
        let scene_name = s.scenes.get(f.scene).map_or("", |r| r.name.as_str());
        let mut out = format!(
            "{} · scene {}/{} {} · frame {} · {} / {}",
            s.title(),
            f.scene + 1,
            s.scenes.len(),
            scene_name,
            f.frame,
            fmt_time(self.pos_ms),
            fmt_time(s.total_ms),
        );
        match s.pausing(self.pos_ms) {
            Some(Pausing::Click) => out += " · ⏸ click pause (click the stage)",
            Some(Pausing::Sound) => out += " · ⏸ waiting for sound",
            Some(Pausing::Time) => out += " · ⏸ pause",
            None => {}
        }
        if let Some(t) = f.transition
            && self.pos_ms < f.shown_ms()
            && t.duration_ms > 0.0
        {
            out += &format!(" · {}", t.kind.name());
        }
        let cues = s.active_cues(self.pos_ms);
        if !cues.is_empty() {
            out += &format!(" · ♪ {}", cues.join(", "));
        }
        out
    }

    /// The sound's state for the status line.
    fn sound_status(&self) -> String {
        #[cfg(target_arch = "wasm32")]
        {
            if self.audio.is_none() || mm_gui::web::audio_waits_for_gesture() {
                return "🔇 click anywhere to turn the sound on".into();
            }
            if self.web.font_bytes.is_some() {
                return "loading the SoundFont for the music…".into();
            }
            if let Some(p) = &self.web.font {
                let (done, total) = p.get();
                return format!(
                    "downloading the SoundFont for the music: {} of {}",
                    mm_web::mb(done),
                    mm_web::mb(total)
                );
            }
        }
        match &self.audio {
            None => self.audio_off.clone(),
            Some(a) if !a.notice.is_empty() => a.notice.clone(),
            Some(a) if a.muted => "muted".into(),
            Some(_) => String::new(),
        }
    }

    fn set_volume(&mut self, v: f32) {
        if let Some(a) = self.audio.as_mut() {
            a.volume = v.clamp(0.0, 1.0);
            a.muted = false;
        }
    }

    fn toggle_mute(&mut self) {
        if let Some(a) = self.audio.as_mut() {
            a.muted = !a.muted;
        }
    }

    fn on_soundfont(&mut self, r: OpenedResult) {
        match (r, self.audio.as_mut()) {
            (Ok(Some(f)), Some(a)) => {
                // Remembered for next time (desktop: the settings file).
                #[cfg(not(target_arch = "wasm32"))]
                if let Some(p) = &f.path {
                    let mut st = mm_content::locate::Settings::load();
                    st.soundfont = Some(p.clone());
                    if let Err(e) = st.save() {
                        self.status = format!("SoundFont not remembered: {e}");
                    }
                }
                a.choose_font(f.name, f.bytes)
            }
            (Ok(_), _) => {}
            (Err(e), _) => self.status = format!("SoundFont: {e}"),
        }
    }

    fn problems(&self) -> String {
        let Some(s) = self.session.as_ref() else {
            return String::new();
        };
        let w = s.warnings();
        match (s.problems.last(), w) {
            (Some(p), _) => format!("{} problems, last: {p}", s.problems.len()),
            (None, 0) => String::new(),
            (None, w) => format!("{w} playback warnings"),
        }
    }

    /// The browser's share of a tick: take over newly loaded content, open a movie the
    /// page asked for, and start the sound after the first user gesture.
    #[cfg(target_arch = "wasm32")]
    fn web_tick(&mut self) -> bool {
        let mut changed = false;
        if self.web.content.generation != self.web.generation {
            self.web.generation = self.web.content.generation;
            let had = self.lib.is_some();
            self.lib = self.web.content.lib.clone();
            self.movies = self
                .web
                .content
                .movies
                .iter()
                .map(|m| MovieEntry {
                    name: m.name.clone(),
                    folder: m.folder.clone(),
                    src: MovieSrc::Web(m.src.clone()),
                })
                .collect();
            self.selected_movie = None;
            if self.lib.is_some() && !had && self.session.is_none() {
                self.status = "Choose a movie (left), or Open… one of your own".into();
            }
            changed = true;
        }
        if self.lib.is_some()
            && let Some(want) = self.web.want_movie.take()
        {
            match self
                .movies
                .iter()
                .position(|m| m.name.eq_ignore_ascii_case(&want))
            {
                Some(i) => self.select_movie(i),
                None if self.movies.is_empty() => self.web.want_movie = Some(want),
                None => self.status = format!("?movie={want}: no such movie"),
            }
            changed = true;
        }
        if self.audio.is_none() && !self.web.audio_tried && mm_gui::web::user_activated() {
            self.web.audio_tried = true;
            match Audio::open(None, None) {
                Ok(mut a) => {
                    if let Some(s) = &self.session {
                        a.reload(&s.timeline);
                    }
                    self.audio = Some(a);
                    self.audio_off.clear();
                }
                Err(e) => self.audio_off = e,
            }
            changed = true;
        }
        changed |= self.web_soundfont();
        changed
    }

    /// The site's SoundFont (32 MB): downloaded only once the sound really plays and a
    /// movie with MIDI music is open (not at the first click, which may be "Load original
    /// content"), and parsed while the movie stands still.
    #[cfg(target_arch = "wasm32")]
    fn web_soundfont(&mut self) -> bool {
        if let Some((_, _, resume)) = &self.web.font_bytes {
            let resume = *resume;
            if !self.web.font_shown {
                // Draw "loading the SoundFont" first; parse on the next tick.
                self.web.font_shown = true;
                return true;
            }
            if let (Some((name, bytes, _)), Some(a)) = (self.web.font_bytes.take(), &mut self.audio)
            {
                a.choose_font(name, bytes);
            }
            self.web.font_shown = false;
            if resume && self.session.is_some() {
                self.playing = true;
                self.last_clock = None;
            }
            return true;
        }
        let wanted = !self.web.font_asked
            && self.session.as_ref().is_some_and(|s| s.timeline.has_midi())
            && mm_gui::web::audio_state() == "running"
            && self
                .audio
                .as_ref()
                .is_some_and(|a| !matches!(a.font_status(), Some(Ok(_))));
        if !wanted {
            return false;
        }
        self.web.font_asked = true;
        let progress = mm_gui::web::Progress::new();
        self.web.font = Some(progress.clone());
        mm_web::fetch_soundfont::<Player>(progress, |s, r| {
            s.web.font = None;
            match (r, s.audio.as_mut()) {
                (Ok((name, bytes)), Some(_)) => {
                    let resume = std::mem::take(&mut s.playing);
                    s.web.font_bytes = Some((name, bytes, resume));
                    s.web.font_shown = false;
                }
                (Err(e), Some(a)) => a.notice = format!("no MIDI music: {e}"),
                _ => {}
            }
        });
        true
    }

    /// Present what's on screen at `pos_ms` if it differs from what was presented.
    fn present(&mut self) -> bool {
        let Some(s) = self.session.as_mut() else {
            return false;
        };
        s.prepare_step();
        let shown = s.shown(self.pos_ms);
        if self.presented == Some((self.generation, shown)) {
            return false;
        }
        let img = s.image(shown);
        if self.fb.try_resize(img.width, img.height).is_err() {
            return false;
        }
        self.fb.rgba_mut().copy_from_slice(&img.rgba);
        self.presented = Some((self.generation, shown));
        self.view.present(&mut self.fb)
    }
}

/// The content library (`mm_content::locate`: `--content`, `MM_CONTENT_DIR`, the
/// settings file, next to the program, a CD in a drive) and where it is, or why there is
/// none.
#[cfg(not(target_arch = "wasm32"))]
fn load_library(dirs: &[PathBuf]) -> (Option<Library>, Option<PathBuf>, String) {
    match mm_content::locate::locate_known(dirs) {
        Ok(loc) => match loc.open() {
            Ok(lib) => (Some(lib), Some(loc.path), String::new()),
            Err(e) => (None, None, e),
        },
        Err(_) => (None, None, String::new()),
    }
}

#[cfg(target_arch = "wasm32")]
fn load_library(_dirs: &[PathBuf]) -> (Option<Library>, Option<PathBuf>, String) {
    (
        None,
        None,
        "Load the content (left), then choose a movie".into(),
    )
}

impl App for Player {
    const TITLE: &'static str = "3DMM movie player";
    const SIZE: (f32, f32) = (1280.0, 800.0);
    const APP_ID: &'static str = "3dmm-rs.movie-player";

    fn init() -> Self {
        let args = parse_args(mm_gui::rune::extra_args());
        let (lib, content_path, why) = load_library(&args.content);
        #[cfg(not(target_arch = "wasm32"))]
        let picker = lib
            .is_none()
            .then(|| mm_gui::content::ContentPicker::new(content_candidates(), why.clone()));
        let mut status = if lib.is_some() || cfg!(target_arch = "wasm32") {
            why
        } else {
            String::new()
        };
        if status.is_empty() {
            status = if lib.is_some() {
                "Open a movie".into()
            } else {
                "Choose the 3D Movie Maker content".into()
            };
        }
        if !args.errors.is_empty() {
            status = args.errors.join("; ");
        }
        // In a browser the sound is opened at the first click or key press (`Web`).
        let no_audio = args.no_audio || cfg!(target_arch = "wasm32");
        let (audio, audio_off) = if no_audio {
            (None, "sound off".to_string())
        } else {
            #[cfg(not(target_arch = "wasm32"))]
            let font = args.soundfont.clone().or_else(|| {
                mm_content::locate::Settings::load()
                    .soundfont
                    .filter(|p| p.is_file())
            });
            #[cfg(target_arch = "wasm32")]
            let font = args.soundfont.clone();
            match Audio::open(args.audio_capture.clone(), font) {
                Ok(mut a) => {
                    if let Some(v) = args.volume {
                        a.volume = v;
                    }
                    (Some(a), String::new())
                }
                Err(e) => (None, e),
            }
        };
        let mut p = Player {
            audio,
            audio_off,
            lib: lib.map(Arc::new),
            loading: None,
            pending: None,
            loads: 0,
            movies: find_movies(content_path.as_deref()),
            #[cfg(not(target_arch = "wasm32"))]
            picker,
            selected_movie: None,
            picks: 0,
            session: None,
            pos_ms: 0.0,
            playing: false,
            speed: 1.0,
            last_clock: None,
            mode: if args.smooth {
                Mode::Smooth
            } else {
                Mode::Faithful
            },
            render_scale: args.scale.unwrap_or(1),
            text: !args.no_text,
            smooth_motion: args.smooth_motion,
            pixel_exact: false,
            #[cfg(not(target_arch = "wasm32"))]
            export: export::ExportUi::default(),
            fb: Framebuffer::new(mm_movie::render::STAGE.0, mm_movie::render::STAGE.1),
            view: FramebufferView::new(),
            presented: None,
            generation: 0,
            status,
            last_info: String::new(),
            #[cfg(target_arch = "wasm32")]
            web: Web {
                want_movie: mm_gui::web::query("movie"),
                autoplay: mm_gui::web::query("play").is_some(),
                ..Web::default()
            },
        };
        #[cfg(target_arch = "wasm32")]
        {
            p.web.content.start::<Player>(|s| &mut s.web.content);
            if p.web.want_movie.is_some() && mm_gui::web::query("content").is_none() {
                // A link to a movie loads the original content (no-op once it is there).
                p.web
                    .content
                    .load_original::<Player>(|s| &mut s.web.content);
            }
        }
        if let Some(m) = &args.movie {
            p.selected_movie = p.movies.iter().position(|e| e.path() == Some(m));
            p.open_path(m, true);
        }
        if p.session.is_some() {
            if let Some((scene, frame)) = args.seek {
                match p.session.as_ref().and_then(|s| s.pic_of(scene, frame)) {
                    Some(k) => p.goto_pic(k),
                    None => p.status = format!("--seek {scene}:{frame}: no such frame"),
                }
            } else if let Some(t) = args.seek_time {
                p.seek_time(t * 1000.0);
            }
            p.playing = !args.paused;
        }
        p
    }

    fn tick(&mut self, t: &mut Ticker) -> bool {
        let now = t.clock();
        let mut changed = self.poll_loading();
        #[cfg(target_arch = "wasm32")]
        {
            changed |= self.web_tick();
            if self.web.content.busy() || self.web.font.is_some() {
                t.wake_after(std::time::Duration::from_millis(100));
            }
        }
        if self.loading.is_some() {
            // Poll the load.
            t.wake_after(std::time::Duration::from_millis(30));
        }
        #[cfg(not(target_arch = "wasm32"))]
        if self.export.job.is_some() || !self.export.progress.1.is_empty() {
            changed |= self.export.poll();
            if self.export.job.is_some() {
                t.wake_after(std::time::Duration::from_millis(200));
            }
        }
        if self.playing {
            let dt = self.last_clock.map_or(0.0, |l| (now - l).clamp(0.0, 1.0));
            self.pos_ms += dt * 1000.0 * self.speed;
            self.last_clock = Some(now);
            t.next_frame();
        } else {
            self.last_clock = None;
            t.wake_after(std::time::Duration::from_millis(250));
        }
        if let Some(s) = self.session.as_mut() {
            changed |= s.advance_to(self.pos_ms);
            if s.cur.last && self.pos_ms >= s.total_ms {
                self.pos_ms = s.total_ms;
                if self.playing {
                    self.playing = false;
                    changed = true;
                }
            }
        }
        let pos = self.pos_ms;
        let (playing, speed) = (self.playing, self.speed);
        let mut reload = None;
        if let Some(a) = self.audio.as_mut() {
            if let Some(Ok(font)) = a.poll() {
                reload = self.session.as_ref().map(|s| s.timeline.clone());
                // The status line said what played without it.
                if reload.as_ref().is_some_and(|t| t.has_midi())
                    && self.status.contains(" · ♪ ")
                    && !self.status.contains(", MIDI with ")
                {
                    let at = self.status.find(" · ♪ ").unwrap_or(0) + " · ♪ ".len();
                    let end = self.status[at..]
                        .find(" · ")
                        .map_or(self.status.len(), |i| at + i);
                    self.status.insert_str(end, &format!(", MIDI with {font}"));
                }
            }
            if let Some(tl) = &reload {
                a.reload(tl);
            }
            a.update(pos, playing && self.session.is_some(), speed, now);
        }
        changed |= self.present();
        #[cfg(target_arch = "wasm32")]
        let content = self.web.content.status();
        #[cfg(not(target_arch = "wasm32"))]
        let content = "";
        let info = format!(
            "{}|{}|{}|{}|{content}",
            self.info(),
            self.problems(),
            self.status,
            self.sound_status()
        );
        if info != self.last_info {
            self.last_info = info;
            changed = true;
        }
        changed
    }

    fn key(&mut self, e: &KeyEvent) -> bool {
        // The content picker's path field has the keyboard: no shortcuts while typing.
        #[cfg(not(target_arch = "wasm32"))]
        if self.picker.is_some() {
            return false;
        }
        match &e.key {
            Key::Left => self.step_frame(false),
            Key::Right => self.step_frame(true),
            Key::Home => self.stop(),
            Key::PageUp => self.step_scene(-1),
            Key::PageDown => self.step_scene(1),
            Key::Text(s) if s == " " => self.toggle_play(),
            Key::Text(s) if s.eq_ignore_ascii_case("s") => {
                self.mode = match self.mode {
                    Mode::Faithful => Mode::Smooth,
                    Mode::Smooth => Mode::Faithful,
                };
                self.apply_settings();
            }
            Key::Text(s) if s.eq_ignore_ascii_case("m") => self.toggle_mute(),
            Key::Text(s) if s.eq_ignore_ascii_case("b") => self.toggle_smooth_motion(),
            Key::Text(s) if s.eq_ignore_ascii_case("t") => {
                self.text = !self.text;
                self.apply_settings();
            }
            Key::Text(s) if ["1", "2", "3", "4"].contains(&s.as_str()) => {
                let i = s.parse::<usize>().unwrap_or(2) - 1;
                self.set_speed(SPEEDS[i.min(3)]);
            }
            _ => return false,
        }
        true
    }

    fn view(&self, cx: &mut Cx<Self>, theme: &Theme) -> El {
        let n_movies = self.movies.len();
        let n_scenes = self.session.as_ref().map_or(0, |s| s.scenes.len());
        let cur_scene = self.session.as_ref().map(|s| s.cur.scene);
        let sidebar = col().h_full().w_full().gap(8.0);
        #[cfg(target_arch = "wasm32")]
        let sidebar = sidebar.child(
            self.web
                .content
                .view::<Player>(theme, |s: &mut Player| &mut s.web.content),
        );
        let sidebar = sidebar
            .child(heading(theme, "Movies"))
            .child(list(
                theme,
                "movies",
                n_movies,
                self.selected_movie,
                |s: &Player, i| {
                    s.movies
                        .get(i)
                        .map_or_else(String::new, |m| format!("{}  · {}", m.name, m.folder))
                },
                |s: &mut Player, i| s.select_movie(i),
            ))
            .child(caption(
                theme,
                if n_movies == 0 {
                    if cfg!(target_arch = "wasm32") {
                        "No movies listed yet".to_string()
                    } else {
                        "No movies listed yet: use Open…".to_string()
                    }
                } else {
                    format!("{n_movies} movies")
                },
            ))
            .child(heading(theme, "Scenes"))
            .child(list(
                theme,
                "scenes",
                n_scenes,
                cur_scene,
                |s: &Player, i| {
                    s.session
                        .as_ref()
                        .and_then(|ses| ses.scenes.get(i))
                        .map_or_else(String::new, |r| {
                            format!(
                                "{}. {}  · {} fr · {}",
                                i + 1,
                                r.name,
                                r.frames,
                                fmt_time(r.start_ms)
                            )
                        })
                },
                |s: &mut Player, i| s.goto_scene(i),
            ));

        let speed_buttons = SPEEDS.iter().map(|&v| {
            let key = format!("speed-{v}");
            let lbl = if v == 0.5 {
                "½×".to_string()
            } else {
                format!("{v}×")
            };
            toggle_button(theme, &key, &lbl, self.speed == v, move |s: &mut Player| {
                s.set_speed(v)
            })
        });
        let main_w = cx.layout_size("main").map_or(980.0, |[w, _]| w);
        let two_rows = main_w < 1000.0;
        let compact = main_w < 420.0;
        let mut items = vec![
            toggle_button(
                theme,
                "play",
                match (self.playing, compact) {
                    (true, false) => "❚❚ Pause",
                    (false, false) => "▶ Play",
                    (true, true) => "❚❚",
                    (false, true) => "▶",
                },
                self.playing,
                |s: &mut Player| s.toggle_play(),
            ),
            button(theme, "stop", "■", |s: &mut Player| s.stop()),
            button(theme, "prev", "◀", |s: &mut Player| s.step_frame(false)),
            button(theme, "next", "▶", |s: &mut Player| s.step_frame(true)),
        ];
        items.extend(speed_buttons);
        let mut options = vec![
            toggle_button(
                theme,
                "smooth",
                "Smooth",
                self.mode == Mode::Smooth,
                |s: &mut Player| {
                    s.mode = match s.mode {
                        Mode::Faithful => Mode::Smooth,
                        Mode::Smooth => Mode::Faithful,
                    };
                    s.apply_settings();
                },
            ),
            toggle_button(
                theme,
                "motion",
                "Smooth motion",
                self.smooth_motion,
                |s: &mut Player| s.toggle_smooth_motion(),
            ),
            button(
                theme,
                "scale",
                &format!("Res {}×", self.render_scale),
                |s: &mut Player| {
                    s.render_scale = s.render_scale % 3 + 1;
                    s.apply_settings();
                },
            ),
            toggle_button(
                theme,
                "pixel",
                "Exact",
                self.pixel_exact,
                |s: &mut Player| {
                    s.pixel_exact = !s.pixel_exact;
                },
            ),
            toggle_button(theme, "text", "Text", self.text, |s: &mut Player| {
                s.text = !s.text;
                s.apply_settings();
            }),
        ];
        #[cfg(target_arch = "wasm32")]
        if self.audio.is_none() || mm_gui::web::audio_waits_for_gesture() {
            // Any click starts the sound; this one says so.
            options.push(button(
                theme,
                "sound-on",
                "🔇 Turn sound on",
                |s: &mut Player| {
                    s.web.audio_tried = false;
                },
            ));
        }
        if let Some(a) = &self.audio {
            options.push(toggle_button(
                theme,
                "mute",
                if a.muted { "🔇 Muted" } else { "🔊 Sound" },
                !a.muted,
                |s: &mut Player| s.toggle_mute(),
            ));
            options.push(slider(
                theme,
                "volume",
                if a.muted { 0.0 } else { a.volume },
                0.0,
                1.0,
                if compact { 60.0 } else { 90.0 },
                |s: &mut Player, v| s.set_volume(v),
            ));
            options.push(open_file_button(
                theme,
                "soundfont",
                "SoundFont…",
                FileRequest::new("Choose a General MIDI SoundFont").filter("SoundFonts", &["sf2"]),
                |s: &mut Player, r| s.on_soundfont(r),
            ));
        }
        #[cfg(not(target_arch = "wasm32"))]
        if self.session.is_some() {
            options.push(toggle_button(
                theme,
                "export",
                "Export…",
                self.export.open,
                |s: &mut Player| s.export.open = !s.export.open,
            ));
        }
        options.extend([
            spacer(),
            open_file_button(
                theme,
                "open",
                "Open…",
                FileRequest::new("Open a 3D Movie Maker movie").filter("3DMM movies", &["3mm"]),
                |s: &mut Player, r| s.on_opened(r),
            ),
        ]);
        // Below ~1300 px windows (a 1000 px main column) the buttons no longer fit one row.
        let controls = if two_rows {
            col()
                .w_full()
                .child(toolbar(theme, items))
                .child(toolbar_row(theme, "toolbar2", options))
        } else {
            items.append(&mut options);
            toolbar(theme, items)
        };

        // Timeline scrubber, as wide as its row.
        let total_s = self.session.as_ref().map_or(0.0, |s| s.total_ms / 1000.0) as f32;
        let width = cx
            .layout_size("scrub")
            .map_or(600.0, |[w, _]| w - 20.0)
            .max(100.0);
        let scrub = row()
            .key("scrub")
            .w_full()
            .h(30.0)
            .px(10.0)
            .center_y()
            .fill(theme.panel)
            .child(slider(
                theme,
                "timeline",
                (self.pos_ms / 1000.0) as f32,
                0.0,
                total_s.max(0.001),
                width,
                |s: &mut Player, v| s.seek_time(f64::from(v) * 1000.0),
            ));

        let smooth = self.mode == Mode::Smooth;
        let stage = self.view.element(
            cx,
            "stage",
            ViewOptions {
                scaling: if self.pixel_exact {
                    Scaling::Integer
                } else {
                    Scaling::Fit
                },
                filter: if smooth && !self.pixel_exact {
                    Filter::Linear
                } else {
                    Filter::Nearest
                },
                // Nothing is drawn over the stage.
                overlay: true,
            },
            theme.stage,
            |s: &mut Player, e| s.on_view(e),
        );

        let status = row()
            .w_full()
            .h(26.0)
            .px(10.0)
            .gap(16.0)
            .center_y()
            .fill(theme.panel)
            .child(label(theme, self.info()).truncate().grow(1.0))
            .child(caption(theme, self.problems()).truncate())
            .child(caption(theme, self.sound_status()).truncate())
            .child(caption(theme, self.status.clone()).truncate_middle());

        let main = col().w_full().h_full().child(controls);
        #[cfg(not(target_arch = "wasm32"))]
        let main = if self.export.open && self.session.is_some() {
            main.child(self.export_panel(theme, main_w))
        } else {
            main
        };
        #[cfg(not(target_arch = "wasm32"))]
        let stage = match &self.picker {
            Some(p) => mm_gui::content::content_picker(
                theme,
                p,
                |s: &mut Player| s.picker.get_or_insert_with(Default::default),
                |s: &mut Player, path| s.use_content(path),
            ),
            None => stage,
        };
        let main = main.child(stage).child(scrub).child(status);
        // `widgets::sidebar_layout` with a zero-basis main column (the stage takes exactly the
        // space left over, as in actor-viewer).
        row()
            .w_full()
            .h_full()
            .fill(theme.bg)
            .child(
                col()
                    .key("sidebar")
                    .w(300.0)
                    .h_full()
                    .padding(10.0)
                    .gap(8.0)
                    .fill(theme.panel)
                    .border(1.0, theme.panel_border)
                    .child(sidebar),
            )
            .child(
                col()
                    .key("main")
                    .w(0.0)
                    .min_w(0.0)
                    .grow(1.0)
                    .h_full()
                    .child(main),
            )
    }
}

/// Places on this computer that hold the content (offered by the picker).
#[cfg(not(target_arch = "wasm32"))]
fn content_candidates() -> Vec<PathBuf> {
    use mm_content::locate;
    locate::beside_app()
        .into_iter()
        .chain(locate::detect_candidates())
        .filter(|p| locate::looks_like_content(p))
        .collect()
}

#[cfg(not(target_arch = "wasm32"))]
impl Player {
    /// The picker's choice: open it, remember it, list its sample movies.
    fn use_content(&mut self, path: PathBuf) {
        match Library::open_path(&path) {
            Ok(lib) => {
                self.lib = Some(Arc::new(lib));
                self.picker = None;
                self.movies = find_movies(Some(&path));
                self.selected_movie = None;
                self.status = match mm_content::locate::Settings::remember_content(&path) {
                    Ok(f) => format!(
                        "Content: {} (remembered in {}) · choose a movie",
                        path.display(),
                        f.display()
                    ),
                    Err(e) => format!("Content: {} (not remembered: {e})", path.display()),
                };
                self.generation += 1;
            }
            Err(e) => {
                if let Some(p) = self.picker.as_mut() {
                    p.error = format!(
                        "{}: {e}. Choose the CD's drive, the .iso file, or the 3D Movie Maker \
                         folder (it holds TMPLS.3CN).",
                        path.display()
                    );
                }
            }
        }
    }

    /// The Export… panel: preset, smooth motion, frame rate, Save as…, progress, Cancel.
    fn export_panel(&self, theme: &Theme, width: f32) -> El {
        use mm_movie_cli::Preset;
        let e = &self.export;
        let mut items: Vec<El> = Vec::new();
        if e.job.is_none() {
            for (p, lbl) in [
                (Preset::Faithful, "Faithful 544×306"),
                (Preset::Smooth1080p, "1080p"),
                (Preset::Smooth4k, "4K"),
            ] {
                let key = format!("export-{lbl}");
                items.push(toggle_button(
                    theme,
                    &key,
                    lbl,
                    e.preset == p,
                    move |s: &mut Player| {
                        s.export.preset = p;
                        s.export.smooth = p != Preset::Faithful;
                        s.export.fps = if p == Preset::Faithful { 30 } else { 24 };
                    },
                ));
            }
            items.push(toggle_button(
                theme,
                "export-smooth",
                "Smooth motion",
                e.smooth,
                |s: &mut Player| s.export.smooth = !s.export.smooth,
            ));
            for fps in [24u32, 30, 60] {
                items.push(toggle_button(
                    theme,
                    &format!("export-fps-{fps}"),
                    &format!("{fps} fps"),
                    e.fps == fps,
                    move |s: &mut Player| s.export.fps = fps,
                ));
            }
            items.push(mm_gui::files::save_button(
                theme,
                "export-save",
                "Save video…",
                mm_gui::files::FileRequest::new("Export the movie as a video")
                    .filter("Videos", &["mp4", "mkv", "mov", "webm"]),
                |s: &mut Player, r| match r {
                    Ok(None) => {}
                    Ok(Some(mut path)) => {
                        if path.extension().is_none() {
                            path.set_extension("mp4");
                        }
                        if let Some(ses) = &s.session {
                            let (movie, name) = (ses.movie.clone(), ses.name.clone());
                            s.export.start(movie, &name, path);
                        }
                    }
                    Err(e) => s.export.last = format!("Export: {e}"),
                },
            ));
        } else {
            let w = (width * 0.4).clamp(120.0, 400.0);
            let frac = self.export.progress.0.clamp(0.0, 1.0);
            items.push(
                row()
                    .key("export-bar")
                    .w(w)
                    .h(10.0)
                    .fill(theme.track)
                    .child(row().w(w * frac).h(10.0).fill(theme.accent)),
            );
            items.push(button(
                theme,
                "export-cancel",
                "Cancel",
                |s: &mut Player| s.export.cancel(),
            ));
        }
        items.push(caption(theme, self.export.progress.1.clone()).truncate());
        toolbar_row(theme, "export-panel", items)
    }
}

/// A second toolbar row, styled like [`toolbar`].
fn toolbar_row(theme: &Theme, key: &str, children: Vec<El>) -> El {
    let mut bar = row()
        .key(key)
        .w_full()
        .h(44.0)
        .px(10.0)
        .gap(8.0)
        .center_y()
        .fill(theme.panel);
    for c in children {
        bar = bar.child(c);
    }
    bar
}

fn main() {
    mm_gui::run::<Player>();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn args() {
        let v = |s: &str| s.split(' ').map(String::from).collect::<Vec<_>>();
        let a = parse_args(&v("m.3mm --seek 4:29 --paused --smooth"));
        assert_eq!(a.movie, Some(PathBuf::from("m.3mm")));
        assert_eq!(a.seek, Some((4, 29)));
        assert!(a.paused && a.smooth && a.errors.is_empty());
        let a = parse_args(&v(
            "--no-audio --volume 0.5 --soundfont f.sf2 --audio-capture o.wav",
        ));
        assert!(a.no_audio && a.errors.is_empty());
        assert_eq!(a.volume, Some(0.5));
        assert_eq!(a.soundfont, Some(PathBuf::from("f.sf2")));
        assert_eq!(a.audio_capture, Some(PathBuf::from("o.wav")));
        assert_eq!(parse_args(&v("--volume 2")).errors.len(), 1);
        let a = parse_args(&v("--seek x --seek-time"));
        assert_eq!(a.errors.len(), 2);
    }

    #[test]
    fn times() {
        assert_eq!(fmt_time(102_775.0), "1:42.8");
        assert_eq!(fmt_time(5_000.0), "0:05.0");
    }
}

#[cfg(test)]
mod load_tests {
    use super::*;

    #[test]
    fn oversized_files_are_refused() {
        let d = std::env::temp_dir().join(format!("movie-player-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let big = d.join("big.3mm");
        // Sparse: costs no disk space.
        std::fs::File::create(&big)
            .unwrap()
            .set_len(MAX_MOVIE_BYTES + 1)
            .unwrap();
        assert!(read_movie(&big).unwrap_err().contains("larger than"));
        let small = d.join("small.3mm");
        std::fs::write(&small, b"CHN2").unwrap();
        assert_eq!(read_movie(&small).unwrap(), b"CHN2");
        assert!(read_movie(&d.join("missing.3mm")).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }
}
