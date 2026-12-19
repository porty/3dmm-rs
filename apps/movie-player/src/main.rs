//! Movie player: opens 3D Movie Maker movies (`.3mm`, and v3DMM's `.vmm` with the
//! expansions they carry) and plays them in real time with
//! `mm-movie`'s frame-exact player and CPU renderer. Scenes list, timeline scrubber, frame
//! stepping, speed, faithful (8-bit) or smooth rendering, and sound (`mm-audio`: waves,
//! MIDI music with a General MIDI SoundFont), with volume and mute. Sound follows the
//! movie clock: pauses, seeks and speed (at ½×, 2× and 4× it plays slower or faster,
//! pitch included).
//!
//! Content comes from `MM_CONTENT_DIR` or `--content DIR`; movies from the Open button, the
//! command line, or a list of the `*.3mm` and `*.vmm` files under `MM_MOVIES_DIR`. In a browser
//! (`mm-web`) the content is the site's bundled original content, a zip or a picked folder;
//! the list holds the site's sample movies, those found in the zip or folder, and those of
//! the page's movie list if it has one (`scripts/serve-local.py`). The page's
//! query string can ask for a movie: `?movie=VENUS31&play`, or by its folders,
//! `?movie=Holidays/1998/Beach` (loads the original content
//! first if nothing is loaded). Sound starts with the first click or key press.
//!
//! Movies in several folders are listed folder by folder, with a search over all of them
//! (`folders.rs`): Enter opens a folder or movie, Backspace goes up a folder.
//!
//! Smooth motion blends the actors' motion between 3DMM's 6 frames a second at the
//! display's rate (`mm_movie::smooth`). Export… (native only) writes a video with
//! `mmmovie video`'s engine on a background thread: a preset (faithful, 1080p, 4K),
//! smooth motion, the frame rate, a progress bar and Cancel (needs ffmpeg).
//!
//! Layout: a sidebar (movies, scenes; the content panel in a browser) that hides and shows
//! (remembered; closed by default on narrow windows, where it takes the whole window),
//! the stage, and below it the seek bar and the playback controls (speed in one menu,
//! volume, full screen). Full screen (F, double-click the stage, the button) shows only the
//! stage, with the controls over it hiding while the movie plays and nothing moves (not
//! while a control has the keyboard, the pointer rests on them, or a wait-for-click pause
//! waits); Tab shows them again.
//!
//! Keys: Space or K play/pause, Left/Right previous/next frame, Shift+Left/Right 5 s back
//! or on, Home rewind, End the end, PageUp/PageDown previous/next scene, Up/Down volume
//! (Down keeps mute on; Up turns it off), M mute, F full screen (Esc leaves), S smooth
//! (truecolor), B smooth motion, T text boxes, 1/2/3/4 speed ½×/1×/2×/4×, `<` and `>`
//! slower and faster. A held key repeats steps (frames, volume, seeking) but not toggles.
//! Keys with Ctrl, Alt or ⌘ are left alone (they are the browser's or the system's), except
//! `<` and `>` typed with AltGr. Click the stage to end a wait-for-click pause. A click in
//! the movie list leaves the keys to the player (Tab to the list to move in it with Up and
//! Down). A `.3mm` or `.vmm` file dropped on the window opens.
//!
//! Command line (besides Rune's headless flags):
//! `movie-player [MOVIE.3mm] [--content DIR] [--seek SCENE:FRAME | --seek-time SECONDS]
//! [--paused] [--smooth] [--smooth-motion] [--render-scale N] [--no-text] [--no-audio] [--soundfont FILE]
//! [--volume 0..1] [--audio-capture OUT.wav] [--no-prefs]`, where SCENE is the 0-based scene
//! index. `--no-prefs` neither reads nor writes the remembered sidebar, speed and volume
//! (nor does `--audio-capture`); a `--volume` is used for this run, not remembered.
//! The SoundFont is `--soundfont`, `MM_SOUNDFONT`, one in the usual places, or one chosen
//! with the View menu's "SoundFont…" item. `--audio-capture` writes what would be played to a WAVE
//! file instead of the sound card, on the UI clock (headless runs use a virtual clock).
//! Headless: `movie-player Venus31.3mm --seek 4:29 --paused --snap out.png --at 1 --size
//! 1280x800 --scale 1`.

#![forbid(unsafe_code)]
// Release builds on Windows are GUI-subsystem programs: no console window opens with them.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod audio;
mod controls;
mod edition;
#[cfg(not(target_arch = "wasm32"))]
mod export;
mod folders;
mod prefs;
mod ui;

use std::cell::Cell;
use std::path::PathBuf;
use std::sync::Arc;

use audio::Audio;
use controls::{Action, HideState, controls_hiding, key_action};
use folders::{Folders, Item};
use mm_audio::unplayable;
use mm_content::Library;
use mm_gui::files::{FileRequest, OpenedResult, open_file_button_tagged};
use mm_gui::icons;
use mm_gui::rune::{Align, Side, TextEdit, text_input};
#[cfg(not(target_arch = "wasm32"))]
use mm_gui::widgets::toggle_button;
use mm_gui::widgets::{
    ListRow, RowAct, button, caption, heading, icon_button, label, list_rows_high, list_with, menu,
    menu_button, menu_choice, menu_heading, menu_item, slider_with, small_icon_button, spacer,
    warning_row,
};
use mm_gui::{
    App, Cx, El, Filter, Framebuffer, FramebufferView, KeyEvent, KeyInfo, MouseButton, Scaling,
    Theme, Ticker, ViewEvent, ViewInput, ViewOptions, col, el, row, text,
};
use mm_movie::render::{Mode, RenderSettings};
use mm_playback::{Pausing, Session, Shown};

const SPEEDS: [f64; 4] = [0.5, 1.0, 2.0, 4.0];

/// Windows narrower than this (points) get the phone layout: the sidebar closed, and when
/// opened it takes the whole window.
const NARROW: f32 = 720.0;
/// Full screen: the controls hide after this long (seconds) without pointer movement or a
/// key, while the movie plays.
const CONTROLS_HIDE_S: f64 = 2.5;
/// Two presses on the stage this close in time (seconds) are a double-click.
const DOUBLE_CLICK_S: f64 = 0.4;
/// Remembered preferences are written this long (seconds) after the last change.
const PREFS_SAVE_S: f64 = 1.0;
/// Elements drawn over the stage, which its web overlay leaves uncovered.
const STAGE_COVERS: &[&str] = &["menu", "fs-controls"];

/// Which pop-up menu is open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Menu {
    Speed,
    Options,
}

fn speed_label(v: f64) -> String {
    if v == 0.5 {
        "½×".to_string()
    } else {
        format!("{v}×")
    }
}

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
    /// The folders it is in, `/` between them.
    folder: String,
    /// A word on it for the list (it is known not to open), mostly empty.
    note: String,
    /// Its folders and file name, for links to it.
    #[cfg(target_arch = "wasm32")]
    link: String,
    src: MovieSrc,
}

impl MovieEntry {
    /// The innermost folder it is in.
    fn last_folder(&self) -> &str {
        self.folder.rsplit('/').next().unwrap_or_default()
    }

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

/// Where the movie list is to scroll.
#[derive(Clone, Copy, Debug)]
enum ListScroll {
    Top,
    Row(usize),
}

/// Where a movie to load comes from.
#[derive(Clone)]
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
    /// The library's generation when it started ([`edition::EditionSync`]): a load made
    /// with a library since replaced (other edition files) is done again with the new one,
    /// from `src`, whether it worked or not.
    lib_gen: u64,
    #[cfg(not(target_arch = "wasm32"))]
    src: LoadSource,
    /// The open movie opened again with another library ([`Player::settle_edition`]).
    reload: bool,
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
    /// The content with every edition of the CD found, `lib` being made from it with the
    /// chosen edition (`edition.rs`).
    #[cfg(not(target_arch = "wasm32"))]
    full_lib: Option<Arc<Library>>,
    /// Which edition's sounds and 3-D fonts are asked for.
    edition: mm_content::EditionChoice,
    /// What `lib` has and uses (in a browser: `web.content.edition`).
    #[cfg(not(target_arch = "wasm32"))]
    edition_use: mm_content::EditionUse,
    /// Whether the open movie was opened with `lib`, and what to put back if an edition
    /// change can't be followed ([`edition::EditionSync`]).
    sync: edition::EditionSync<edition::Snapshot>,
    /// Edition values that were ignored (`edition = fr`), shown in the *Edition* menu.
    edition_problems: Vec<String>,
    /// Other copies of the content that may be the other edition, not looked at yet:
    /// looked at when the View options menu opens (`edition.rs`).
    #[cfg(not(target_arch = "wasm32"))]
    alternates: Vec<PathBuf>,
    /// Looking at `alternates` (a thread): the other editions' files found.
    #[cfg(not(target_arch = "wasm32"))]
    probe: Option<std::sync::mpsc::Receiver<Vec<Library>>>,
    /// The first-run content picker, while there is no content (desktop).
    #[cfg(not(target_arch = "wasm32"))]
    picker: Option<mm_gui::content::ContentPicker>,
    loading: Option<Loading>,
    /// The newest load requested while another was still running: started when that one
    /// ends, so at most one load thread runs and stale ones never pile up.
    pending: Option<(String, u64, LoadSource)>,
    loads: u64,
    movies: Vec<MovieEntry>,
    /// `movies` as folders, and what the list shows of them.
    folders: Folders,
    /// The text of the search over the movies.
    search: TextEdit,
    /// The open movie was picked from a search: clearing the search shows its folder.
    from_search: bool,
    list_scroll: Option<ListScroll>,
    /// A folder was just opened with the pointer: a second click (of a double-click) is not
    /// for the row now under it. Until then (clock seconds; not known yet before the tick).
    folder_click: Option<f64>,
    /// The movie that didn't open, and why, until another is opened.
    failed: Option<(String, String)>,
    /// The open movie has sounds that can't be played: what to say and, if that doesn't name
    /// them all, the list. Gone when dismissed, until a movie is opened again.
    warning: Option<(String, Vec<String>)>,
    /// Whether the list shows.
    warning_open: bool,
    selected_movie: Option<usize>,
    /// Bumped by every open that finishes later (a movie picked in the list, a file chosen
    /// with Open…, a drop, the page's `?movie=`): a download or read for an earlier one that
    /// lands late is dropped instead of replacing the later one ([`Player::begin_open`]).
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
    /// The pop-up menu that is open.
    menu: Option<Menu>,
    /// The sidebar on wide windows (remembered).
    sidebar: bool,
    /// The sidebar on narrow windows, where it takes the whole window (this run only).
    drawer: bool,
    /// The last view was laid out narrow.
    narrow: Cell<bool>,
    /// The window was full screen when the view was last built.
    fullscreen: Cell<bool>,
    /// Full screen asked for (by a key, a button, a double-click), done on the next tick.
    fs_request: Option<bool>,
    /// The full-screen layout inside the window: where the window can't go full screen
    /// (a browser without the Fullscreen API, as on the iPhone), and for headless
    /// snapshots (`--scene fullscreen`).
    fake_fullscreen: bool,
    /// Full screen, playing: the controls are hidden until the pointer moves or a key comes.
    controls_hidden: bool,
    /// When the pointer last moved or a key was pressed (clock seconds).
    last_activity: f64,
    /// The pointer is over the full-screen controls (they don't hide then). Not on a
    /// touch screen, where nothing hovers (a finger's leave may never come).
    over_controls: bool,
    /// A control of the full-screen controls has the keyboard (they don't hide then).
    focus_in_controls: bool,
    /// The primary pointer can't hover (a touch screen), as of the last view.
    hover_none: Cell<bool>,
    /// `(full screen, narrow)` as the last view was laid out, and as it was when the open
    /// menu opened: a menu whose layout is gone (its button with it) closes.
    layout_seen: Cell<(bool, bool)>,
    menu_layout: (bool, bool),
    /// The clock at the last tick.
    now: f64,
    /// The last press on the stage (`time, x, y`), for double-clicks.
    last_press: Option<(f64, f32, f32)>,
    /// When a double-click last toggled full screen (the picture's and the bars' own
    /// detections may both see one double-click).
    last_double_click: Option<f64>,
    /// What is remembered (as loaded, then as changed), what this run changed and hasn't
    /// written yet, and when it last changed (written a moment later on the desktop).
    prefs: prefs::Prefs,
    prefs_dirty: prefs::Prefs,
    prefs_changed: Option<f64>,
    /// Remember anything at all (not with `--no-prefs` or `--audio-capture`).
    prefs_on: bool,
    /// A failed write was reported (once: a read-only file would say so at every change).
    prefs_error_shown: bool,
    /// The last file dropped on the page that is being read: a later pick or drop makes
    /// it stale.
    #[cfg(target_arch = "wasm32")]
    dropping: Option<u64>,
    #[cfg(target_arch = "wasm32")]
    web: Web,
}

/// The browser side: content, the deferred sound start, the SoundFont download, and what
/// the page's query string asked for.
#[cfg(target_arch = "wasm32")]
#[derive(Default)]
struct Web {
    content: mm_web::Content,
    /// The movies of the page's movie list, and whether it is still on its way.
    listed: Vec<mm_web::MovieItem>,
    list_loading: bool,
    /// The list came (or an error): the player's is made again.
    list_new: bool,
    /// The picked movie's download: its name, size and progress.
    download: Option<(String, f64, mm_gui::web::Progress)>,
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
    /// It was picked in the list (not `?movie=`).
    want_picked: bool,
    /// `?play`: start playing what opens.
    autoplay: bool,
    /// The editions `content.edition` had when its library was last taken over.
    edition_seen: mm_content::EditionUse,
    /// The edition choice before the menu changed it, until the content's library follows.
    edition_before: Option<mm_content::EditionChoice>,
    /// The content was asked for the edition the open movie was opened with (an edition it
    /// didn't open with was put back): its next library is that one.
    edition_restored: bool,
}

fn fmt_time(ms: f64) -> String {
    let s = (ms / 1000.0).max(0.0);
    format!("{}:{:04.1}", (s / 60.0).floor() as u64, s % 60.0)
}

/// The movies to list: every `*.3mm` and `*.vmm` under `MM_MOVIES_DIR` (a path list) or the
/// settings file's `movies` folder, in that folder's own folders, then the sample movies
/// that come with the content (`SAMPLES` on the CD or in its ISO image).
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
    let mut found: Vec<locate::MovieEntry> = Vec::new();
    for d in &dirs {
        // A folder is named as the disk has it (`.` is the folder it stands for).
        let top = d.canonicalize().unwrap_or_else(|_| d.clone());
        let top = top
            .file_name()
            .map_or_else(|| "Movies".into(), |n| n.to_string_lossy().into_owned());
        for mut m in locate::movies_in_dir(d) {
            if let Some(p) = m.source.path().and_then(|p| p.strip_prefix(d).ok()) {
                m.folder = p
                    .parent()
                    .into_iter()
                    .flat_map(|p| p.components())
                    .fold(top.clone(), |path, c| {
                        path + "/" + &c.as_os_str().to_string_lossy()
                    });
            }
            found.push(m);
        }
    }
    if let Some(c) = content {
        found.extend(locate::sample_movies(c));
    }
    let mut out: Vec<MovieEntry> = found
        .into_iter()
        .map(|m| MovieEntry {
            name: m.name,
            folder: m.folder,
            note: String::new(),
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
    no_prefs: bool,
    /// `--edition`, `--voices`.
    edition: mm_content::EditionChoice,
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
            "--edition" | "--voices" => {
                let flag = arg.as_str();
                if let Some(v) = value(flag) {
                    match edition::parse(flag, &v) {
                        Ok(e) if flag == "--edition" => a.edition.edition = Some(e),
                        Ok(e) => a.edition.voices = Some(e),
                        Err(e) => a.errors.push(e),
                    }
                }
            }
            "--no-audio" => a.no_audio = true,
            "--no-prefs" => a.no_prefs = true,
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
        if self.opened(&name, r) {
            self.sync.loaded(self.sync.lib_gen());
        }
    }

    /// Open the open movie again from `bytes` (on the loading thread), keeping the picture
    /// and the sound going until it is there ([`Player::settle_edition`]).
    fn reload(&mut self, name: String, bytes: Vec<u8>) {
        self.loads += 1;
        self.start_load(name, self.loads, LoadSource::Bytes(bytes), true);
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
        self.start_load(name, self.loads, src, false);
    }

    fn start_load(&mut self, name: String, id: u64, src: LoadSource, reload: bool) {
        let lib_gen = self.sync.lib_gen();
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
            let again = src.clone();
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
                lib_gen,
                src: again,
                reload,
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
                        lib_gen,
                        reload,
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
            // Made now, with the library as it is now.
            l.lib_gen = self.sync.lib_gen();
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
            // Made with edition files since replaced: again, with the new ones, whether it
            // worked or not (it may have failed for want of them).
            #[cfg(not(target_arch = "wasm32"))]
            if self.sync.stale(l.lib_gen) && self.pending.is_none() {
                drop(r);
                self.start_load(l.name, l.id, l.src, l.reload);
                return true;
            }
            if l.reload {
                self.reloaded(&l.name, l.lib_gen, r);
            } else if self.opened(&l.name, r) {
                self.sync.loaded(l.lib_gen);
            }
        }
        if let Some((name, id, src)) = self.pending.take() {
            self.start_load(name, id, src, false);
        }
        // Nothing loading now: the open movie follows the library if it changed (an
        // edition chosen while another movie loaded, which then failed).
        self.settle_edition();
        true
    }

    /// Take a loaded movie over (or say why it didn't load); whether it was taken.
    fn opened(&mut self, name: &str, r: Result<Session, String>) -> bool {
        match r {
            Ok(mut s) => {
                s.smooth_motion = self.smooth_motion;
                // Settings may have changed while it loaded.
                if let Err(e) = s.set_settings(self.settings()) {
                    self.status = e;
                    return false;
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
                if let Some(v) = &s.vmm {
                    self.status += &format!(" · v3DMM: {} of {} expansions", v.read(), v.carried());
                    if !v.external.is_empty() {
                        self.status += &format!(", not carried: {}", v.external.join(", "));
                    }
                }
                if !s.movie.warnings.is_empty() || !s.movie.data.warnings.is_empty() {
                    self.status += &format!(
                        " · {} load warnings",
                        s.movie.warnings.len() + s.movie.data.warnings.len()
                    );
                }
                self.failed = None;
                self.warning = unplayable::summary(&s.unplayable)
                    .map(|text| (text, unplayable::lines(&s.unplayable)));
                self.warning_open = false;
                self.session = Some(s);
                self.pos_ms = 0.0;
                self.playing = false;
                #[cfg(target_arch = "wasm32")]
                {
                    self.playing = std::mem::take(&mut self.web.autoplay);
                    self.last_clock = None;
                }
                self.generation += 1;
                true
            }
            Err(e) => {
                self.fail(name, e);
                false
            }
        }
    }

    /// `name` didn't open: said above the stage, where it isn't missed.
    fn fail(&mut self, name: &str, e: String) {
        let why = e
            .strip_prefix(name)
            .map_or(e.as_str(), |e| e.trim_start_matches(": "));
        // (What to do about missing content, in this program.)
        let why = why.replace(
            "add the content pack (--content DIR or MM_EXTRA_CONTENT)",
            if cfg!(target_arch = "wasm32") {
                "add its content pack with Pack… in the movie list"
            } else {
                "add its content pack with --content DIR or MM_EXTRA_CONTENT"
            },
        );
        self.failed = Some((name.to_string(), why));
        self.status = e;
    }

    /// The movies to list, sorted into folders.
    fn set_movies(&mut self, movies: Vec<MovieEntry>) {
        // (In a browser, the open movie stays marked when others join the list.)
        #[cfg(target_arch = "wasm32")]
        let url = |m: &MovieEntry| match &m.src {
            MovieSrc::Web(mm_web::MovieSrc::Url { url, .. }) => Some(url.clone()),
            _ => None,
        };
        #[cfg(target_arch = "wasm32")]
        let selected = self
            .selected_movie
            .and_then(|i| url(self.movies.get(i)?))
            .and_then(|u| movies.iter().position(|m| url(m).as_ref() == Some(&u)));
        #[cfg(not(target_arch = "wasm32"))]
        let selected = None;
        self.movies = movies;
        self.selected_movie = selected;
        self.folders.set(
            self.movies
                .iter()
                .map(|m| (m.name.as_str(), m.folder.as_str())),
        );
        self.list_scroll = Some(ListScroll::Top);
    }

    /// Show the open movie in its folder.
    fn reveal_selected(&mut self) {
        if let Some(i) = self.selected_movie {
            self.folders.reveal(i);
            self.show_cursor();
        }
    }

    /// Scroll the list to the row the keyboard is on, or to its top.
    fn show_cursor(&mut self) {
        self.list_scroll = Some(self.folders.cursor.map_or(ListScroll::Top, ListScroll::Row));
    }

    /// Open folder `n` of the list (`keyboard`: from there).
    fn open_folder(&mut self, n: usize, keyboard: bool) {
        self.folders.open(n, keyboard);
        self.folder_opened();
    }

    /// Up to the folder around the open one; whether there is one.
    fn folder_up(&mut self) -> bool {
        let up = self.folders.up();
        if up {
            self.folder_opened();
        }
        up
    }

    fn folder_opened(&mut self) {
        self.show_cursor();
        self.remember_folder();
    }

    /// The folder on screen is there on the next visit (in a browser).
    fn remember_folder(&self) {
        #[cfg(target_arch = "wasm32")]
        if self.prefs_on {
            mm_gui::web::set_pref(prefs::FOLDER, &self.folders.here().path);
        }
    }

    /// Something was done to row `row` of the folder list ([`list_rows_high`]).
    fn on_list_row(&mut self, row: usize, act: RowAct) -> bool {
        let keyboard = match act {
            RowAct::Double => return false,
            RowAct::Step { .. } => {
                self.folders.cursor = Some(row);
                return true;
            }
            RowAct::Enter { repeat: true } => return true,
            RowAct::Enter { .. } => true,
            RowAct::Press if self.folder_click.is_some() => return true,
            RowAct::Press => false,
        };
        match self.folders.item(row) {
            Some(Item::Folder(n)) => {
                self.open_folder(n, keyboard);
                if !keyboard {
                    self.folder_click = Some(f64::INFINITY);
                }
            }
            Some(Item::Movie(m)) => {
                self.folders.cursor = Some(row);
                self.from_search = self.folders.searching();
                self.select_movie(m);
            }
            None => {}
        }
        true
    }

    /// The search's text changed.
    fn on_search(&mut self) {
        if !self.folders.search(&self.search.text) {
            return;
        }
        self.list_scroll = Some(ListScroll::Top);
        if !self.folders.searching() && std::mem::take(&mut self.from_search) {
            self.reveal_selected();
            self.remember_folder();
        }
    }

    fn clear_search(&mut self) {
        self.search = TextEdit::default();
        self.on_search();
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
        // On a narrow window the list covers the stage: show the movie.
        if self.narrow.get() {
            self.drawer = false;
        }
        // (One that didn't open is tried again.)
        if self.selected_movie == Some(i)
            && self.failed.is_none()
            && (self.session.is_some() || self.loading.is_some() || self.on_its_way())
        {
            return;
        }
        self.selected_movie = Some(i);
        self.begin_open();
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
                let (src, link) = (src.clone(), m.link.clone());
                let name = match link.rsplit_once('/') {
                    Some((_, file)) => file.to_string(),
                    None => link.clone(),
                };
                if !self.web.listed.is_empty() {
                    mm_gui::web::set_query("movie", Some(&link));
                }
                if self.lib.is_none() && self.web.content.loading() {
                    self.status = format!("{name} opens once the content is loaded");
                    self.web.want_movie = Some(link);
                    self.web.want_picked = true;
                    return;
                }
                match src {
                    mm_web::MovieSrc::Bytes(b) => self.open_bytes(name, (*b).clone()),
                    mm_web::MovieSrc::Url { url, cache, expect } => {
                        let size = expect.size.unwrap_or(0);
                        if size > MAX_MOVIE_BYTES {
                            let why = format!("larger than {} MB", MAX_MOVIE_BYTES >> 20);
                            self.fail(&name, why);
                            return;
                        }
                        self.status = format!("Downloading {name}…");
                        let pick = self.picks;
                        let progress = mm_gui::web::Progress::new();
                        self.web.download = Some((name.clone(), size as f64, progress.clone()));
                        let from = format!("{url}: ");
                        mm_web::fetch_data::<Player>(url, cache, expect, progress, move |s, r| {
                            if s.picks != pick {
                                return; // a later pick superseded this one
                            }
                            s.web.download = None;
                            match r {
                                Ok(bytes) => s.open_bytes(name, bytes),
                                Err(e) => {
                                    let why = e.replace(&from, "");
                                    s.fail(&name, format!("the download failed: {why}"));
                                }
                            }
                        });
                    }
                }
            }
        }
    }

    /// Whether the chosen movie is being downloaded, or waits for the content.
    fn on_its_way(&self) -> bool {
        #[cfg(target_arch = "wasm32")]
        return self.web.download.is_some() || self.web.want_movie.is_some();
        #[cfg(not(target_arch = "wasm32"))]
        false
    }

    /// An open that lands later starts (a pick, a file chosen, a drop): earlier ones still
    /// on their way are stale from now. Returns its number, for [`Self::picks`].
    fn begin_open(&mut self) -> u64 {
        self.picks += 1;
        self.failed = None;
        #[cfg(target_arch = "wasm32")]
        {
            // The download of an earlier pick stops.
            if let Some((_, _, p)) = self.web.download.take() {
                p.cancel();
            }
            if !self.web.listed.is_empty() {
                mm_gui::web::set_query("movie", None);
            }
            self.dropping = None;
            // A `?movie=` waiting for the content gives way too.
            self.web.want_movie = None;
            self.web.want_picked = false;
        }
        self.picks
    }

    /// [`Self::begin_open`] for an open by the user other than a drop: drops being read
    /// or waiting are forgotten.
    fn begin_user_open(&mut self) -> u64 {
        #[cfg(target_arch = "wasm32")]
        mm_gui::web::forget_drops();
        self.begin_open()
    }

    /// A file chosen with Open…: `token` is its [`Self::begin_open`] number (`None`:
    /// nothing was chosen). Something opened since it was chosen wins.
    fn on_picked(&mut self, token: Option<u64>, r: OpenedResult) {
        if token.is_some_and(|t| t != self.picks) {
            return;
        }
        self.on_opened(r);
    }

    fn on_opened(&mut self, r: OpenedResult) {
        match r {
            Ok(Some(f)) => {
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

    /// A file dropped on the page: a movie opens once read (unless something else was
    /// opened or dropped since); anything else is refused unread.
    #[cfg(target_arch = "wasm32")]
    fn on_dropped(&mut self, d: mm_gui::web::Dropped) {
        use mm_gui::web::Dropped;
        match d {
            Dropped::Refused { name, .. } => {
                self.status = format!("{name}: not a 3D Movie Maker movie (.3mm or .vmm)");
            }
            Dropped::Started { drop, name } => {
                self.begin_open();
                self.dropping = Some(drop);
                self.status = format!("Reading {name}…");
            }
            Dropped::Read { drop, name, bytes } => {
                if self.dropping != Some(drop) {
                    return; // something else was opened or dropped since
                }
                self.dropping = None;
                match bytes {
                    Ok(bytes) => {
                        self.selected_movie = None;
                        if self.narrow.get() {
                            self.drawer = false;
                        }
                        self.open_bytes(name, bytes);
                    }
                    Err(e) => self.status = e,
                }
            }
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

    /// To the end of the movie (its last picture, complete).
    fn go_end(&mut self) {
        self.playing = false;
        if let Some(total) = self.session.as_ref().map(|s| s.total_ms) {
            self.seek_time(total);
        }
    }

    /// `d` seconds back or on, from what is on screen.
    fn seek_by(&mut self, d: f64) {
        self.seek_time(self.pos_ms + d * 1000.0);
    }

    fn set_speed(&mut self, v: f64) {
        self.speed = v;
        self.remember();
    }

    /// The next slower (`-1`) or faster (`1`) speed.
    fn step_speed(&mut self, d: isize) {
        let i = SPEEDS.iter().position(|&v| v == self.speed).unwrap_or(1) as isize;
        let i = (i + d).clamp(0, SPEEDS.len() as isize - 1) as usize;
        self.set_speed(SPEEDS[i]);
    }

    fn toggle_sidebar(&mut self) {
        if self.narrow.get() {
            self.drawer = !self.drawer;
        } else {
            self.sidebar = !self.sidebar;
            self.remember();
        }
    }

    fn is_fullscreen(&self) -> bool {
        self.fake_fullscreen || self.fullscreen.get()
    }

    fn toggle_fullscreen(&mut self) {
        self.menu = None;
        self.fs_request = Some(!self.is_fullscreen());
    }

    /// A double-click on the stage (the picture's, or the bars'): full screen on or off,
    /// once however many detections saw it.
    fn double_click_fullscreen(&mut self, t: f64) {
        if controls::fresh_double_click(self.last_double_click, t) {
            self.last_double_click = Some(t);
            self.toggle_fullscreen();
        }
    }

    /// Opens menu `m`, or closes it if it is open.
    fn toggle_menu(&mut self, m: Menu) {
        self.menu = (self.menu != Some(m)).then_some(m);
        self.menu_layout = self.layout_seen.get();
    }

    /// The pointer moved, or a key or button was pressed: the full-screen controls show
    /// (from the next tick, which rebuilds the view if they were hidden).
    fn activity(&mut self, t: f64) {
        self.last_activity = t;
    }

    /// The preferences now. Before the sound opens (a browser, until the first click) the
    /// volume and mute are those remembered.
    fn current_prefs(&self) -> prefs::Prefs {
        prefs::Prefs {
            sidebar: Some(self.sidebar),
            speed: Some(self.speed),
            volume: self.audio.as_ref().map(|a| a.volume).or(self.prefs.volume),
            muted: self.audio.as_ref().map(|a| a.muted).or(self.prefs.muted),
        }
    }

    /// The preferences may have changed: what did is written (in a browser now, as storage
    /// is quick and a page can go at any moment; on the desktop a moment later, so a volume
    /// drag is one write).
    fn remember(&mut self) {
        if !self.prefs_on {
            return;
        }
        let now = self.current_prefs();
        if !self.prefs.note(&mut self.prefs_dirty, &now) {
            return;
        }
        if cfg!(target_arch = "wasm32") {
            self.save_prefs();
        } else {
            self.prefs_changed = Some(self.now);
        }
    }

    /// Writes what changed. A failure is reported once (a read-only settings file would
    /// otherwise say so at every change); what failed is tried again with the next change.
    fn save_prefs(&mut self) {
        self.prefs_changed = None;
        if self.prefs_dirty.is_empty() {
            return;
        }
        match prefs::save(&self.prefs_dirty) {
            Ok(()) => self.prefs_dirty = prefs::Prefs::default(),
            Err(e) if !self.prefs_error_shown => {
                self.prefs_error_shown = true;
                self.status = format!("Preferences not remembered: {e}");
            }
            Err(_) => {}
        }
    }

    /// The movie waits for a click on the stage.
    fn waits_for_click(&self) -> bool {
        self.session
            .as_ref()
            .is_some_and(|s| s.pausing(self.pos_ms) == Some(Pausing::Click))
    }

    fn on_view(&mut self, e: ViewEvent, input: ViewInput) {
        let ViewEvent::DragStart { button, x, y } = e else {
            return;
        };
        self.activity(input.time);
        self.menu = None;
        if button != MouseButton::Left {
            return;
        }
        if let Some((t, px, py)) = self.last_press.take()
            && input.time - t < DOUBLE_CLICK_S
            && (x - px).abs() < 8.0
            && (y - py).abs() < 8.0
        {
            self.double_click_fullscreen(input.time);
            return;
        }
        self.last_press = Some((input.time, x, y));
        if let Some(s) = self.session.as_ref()
            && s.pausing(self.pos_ms) == Some(Pausing::Click)
        {
            self.pos_ms = s.cur_end();
            self.jumped();
        }
    }

    /// The picked movie's download, while it runs.
    fn downloading(&self) -> Option<String> {
        #[cfg(target_arch = "wasm32")]
        {
            let (name, size, progress) = self.web.download.as_ref()?;
            let done = progress.get().0;
            Some(match (done > 0.0, *size > 0.0) {
                (true, true) => format!(
                    "Downloading {name}: {:.1} of {} ({:.0} %)",
                    done / 1e6,
                    mm_web::mb(*size),
                    100.0 * done / size
                ),
                _ => format!("Downloading {name}…"),
            })
        }
        #[cfg(not(target_arch = "wasm32"))]
        None
    }

    fn info(&self) -> String {
        if let Some(d) = self.downloading() {
            return d;
        }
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
            Some(Pausing::Click) => out += " · click pause (click the stage)",
            Some(Pausing::Sound) => out += " · waiting for sound",
            Some(Pausing::Time) => out += " · pause",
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
                return "sound off: click anywhere to turn it on".into();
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

    /// Sets the volume; `unmute` also turns mute off (dragging the slider, louder), else
    /// mute stays as it is (quieter).
    fn set_volume(&mut self, v: f32, unmute: bool) {
        if let Some(a) = self.audio.as_mut() {
            a.volume = v.clamp(0.0, 1.0);
            if unmute {
                a.muted = false;
            }
            self.remember();
        }
    }

    /// Volume up (`1`) or down (`-1`) a tenth, from the volume set (also while muted).
    fn step_volume(&mut self, d: f32) {
        if let Some(v) = self.audio.as_ref().map(|a| a.volume) {
            self.set_volume(((v + d * 0.1) * 10.0).round() / 10.0, d > 0.0);
        }
    }

    fn toggle_mute(&mut self) {
        if let Some(a) = self.audio.as_mut() {
            a.muted = !a.muted;
            self.remember();
        }
    }

    /// Sound opened late (a browser, after the first click): it takes the remembered volume.
    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    fn restore_volume(&self, a: &mut Audio) {
        if let Some(v) = self.prefs.volume {
            a.volume = v;
        }
        if let Some(m) = self.prefs.muted {
            a.muted = m;
        }
    }

    fn on_soundfont(&mut self, r: OpenedResult) {
        match (r, self.audio.as_mut()) {
            (Ok(Some(f)), Some(a)) => {
                // Remembered for next time (desktop: the settings file).
                #[cfg(not(target_arch = "wasm32"))]
                if let Some(p) = &f.path
                    && let Err(e) = mm_content::locate::Settings::remember_soundfont(p)
                {
                    self.status = format!("SoundFont not remembered: {e}");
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
        if std::mem::take(&mut self.web.list_new)
            || self.web.content.generation != self.web.generation
        {
            self.web.generation = self.web.content.generation;
            let had = self.lib.is_some();
            let edition_was = (
                self.web.edition_seen.clone(),
                self.web.content.edition.clone(),
            );
            self.web.edition_seen = self.web.content.edition.clone();
            self.lib = self.web.content.lib.clone();
            let movies = self
                .web
                .content
                .movies
                .iter()
                .chain(&self.web.listed)
                .map(|m| MovieEntry {
                    name: m.name.clone(),
                    folder: m.folder.clone(),
                    note: m.note.clone(),
                    link: m.path.clone(),
                    src: MovieSrc::Web(m.src.clone()),
                })
                .collect();
            self.set_movies(movies);
            if self.lib.is_some() && !had && self.session.is_none() {
                self.status = "Choose a movie (left), or Open… one of your own".into();
            }
            // Other sounds or fonts: the open movie plays with them from where it was.
            let (was, now) = edition_was;
            if had && (was.sounds, was.fonts) != (now.sounds, now.fonts) {
                if std::mem::take(&mut self.web.edition_restored) {
                    // The edition the open movie was opened with, put back.
                    self.sync.adopted();
                } else {
                    let prev = self.web.edition_before.take().unwrap_or(self.edition);
                    let before = self.snapshot(prev);
                    self.sync.changed(|| before);
                    self.settle_edition();
                }
            }
            changed = true;
        }
        // (One picked while it was not known whether content would load by itself, and it
        // didn't: opened as any other, which says what is missing.)
        let settled = self.web.want_picked
            && !self.web.content.loading()
            && self.web.content.error.is_empty();
        if (self.lib.is_some() || settled)
            && let Some(want) = self.web.want_movie.take()
        {
            let movies = self.movies.iter().map(|m| (&*m.name, &*m.link));
            match folders::named(movies, &want) {
                Some(i) => {
                    self.select_movie(i);
                    self.reveal_selected();
                }
                None if self.web.list_loading || !self.web.content.listed => {
                    self.web.want_movie = Some(want);
                }
                None => self.status = format!("?movie={want}: no such movie"),
            }
            changed = true;
        }
        if self.audio.is_none() && !self.web.audio_tried && mm_gui::web::user_activated() {
            self.web.audio_tried = true;
            match Audio::open(None, None) {
                Ok(mut a) => {
                    self.restore_volume(&mut a);
                    // What it opened with is what is remembered (not a change to write).
                    self.prefs = self.prefs.merged(&prefs::Prefs {
                        volume: Some(a.volume),
                        muted: Some(a.muted),
                        ..prefs::Prefs::default()
                    });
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

/// The content found where to look.
struct Found {
    /// Before an edition is chosen ([`Player::full_lib`]): with the other edition's files
    /// only when `choice` asks for them ([`Located::open_for`]).
    ///
    /// [`Located::open_for`]: mm_content::locate::Located::open_for
    lib: Option<Library>,
    /// Where the content is.
    path: Option<PathBuf>,
    /// Why there is none, or empty.
    why: String,
    /// Other copies that may be the other edition, not looked at yet.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    alternates: Vec<PathBuf>,
}

/// The content library (`mm_content::locate`: `--content`, `MM_CONTENT_DIR`, the
/// settings file, next to the program, a CD in a drive) and where it is, or why there is
/// none.
#[cfg(not(target_arch = "wasm32"))]
fn load_library(dirs: &[PathBuf], choice: mm_content::EditionChoice) -> Found {
    let none = |why| Found {
        lib: None,
        path: None,
        why,
        alternates: Vec::new(),
    };
    match mm_content::locate::locate_known(dirs) {
        Ok(loc) => match loc.open_for(choice) {
            Ok(lib) => Found {
                lib: Some(lib),
                path: Some(loc.path),
                why: String::new(),
                alternates: loc.alternates,
            },
            Err(e) => none(e),
        },
        Err(_) => none(String::new()),
    }
}

#[cfg(target_arch = "wasm32")]
fn load_library(_dirs: &[PathBuf], _choice: mm_content::EditionChoice) -> Found {
    Found {
        lib: None,
        path: None,
        why: "Load the content (left), then choose a movie".into(),
        alternates: Vec::new(),
    }
}

impl Player {
    fn with_args(args: Args) -> Self {
        // Runs that capture the sound or ask not to leave the remembered settings alone.
        let prefs_on = !args.no_prefs && args.audio_capture.is_none();
        let (edition, edition_problems) = edition::remembered(args.edition, prefs_on);
        let found = load_library(&args.content, edition);
        let (lib, content_path, why) = (found.lib, found.path, found.why);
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
        let mut prefs = if prefs_on {
            prefs::load()
        } else {
            prefs::Prefs::default()
        };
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
                    if let Some(v) = args.volume.or(prefs.volume) {
                        a.volume = v;
                    }
                    if args.volume.is_none() {
                        a.muted = prefs.muted.unwrap_or(false);
                    }
                    (Some(a), String::new())
                }
                Err(e) => (None, e),
            }
        };
        // `--volume` is this run's: taken as what is remembered, so it is written only if
        // changed here.
        if let Some(v) = args.volume {
            prefs.volume = Some(v);
            prefs.muted = Some(false);
        }
        if !edition_problems.is_empty() && args.errors.is_empty() {
            status = format!("{status} · {}", edition_problems.join("; "));
        }
        let ignored = edition_problems;
        #[cfg(not(target_arch = "wasm32"))]
        let full_lib = lib.map(Arc::new);
        #[cfg(not(target_arch = "wasm32"))]
        let (lib, edition_use) = match &full_lib {
            Some(full) => {
                let (lib, used) = full.with_edition(edition);
                if !used.notes.is_empty() && args.errors.is_empty() {
                    status = format!("{status} · {}", used.notes.join("; "));
                }
                (Some(lib), used)
            }
            None => (None, mm_content::EditionUse::default()),
        };
        let mut p = Player {
            audio,
            audio_off,
            lib: lib.map(Arc::new),
            #[cfg(not(target_arch = "wasm32"))]
            full_lib,
            edition,
            #[cfg(not(target_arch = "wasm32"))]
            edition_use,
            sync: edition::EditionSync::default(),
            edition_problems: ignored,
            #[cfg(not(target_arch = "wasm32"))]
            alternates: found.alternates,
            #[cfg(not(target_arch = "wasm32"))]
            probe: None,
            loading: None,
            pending: None,
            loads: 0,
            movies: Vec::new(),
            folders: Folders::default(),
            search: TextEdit::default(),
            from_search: false,
            list_scroll: None,
            folder_click: None,
            failed: None,
            warning: None,
            warning_open: false,
            #[cfg(not(target_arch = "wasm32"))]
            picker,
            selected_movie: None,
            picks: 0,
            session: None,
            pos_ms: 0.0,
            playing: false,
            speed: prefs.speed.unwrap_or(1.0),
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
            menu: None,
            sidebar: prefs.sidebar.unwrap_or(true),
            drawer: false,
            narrow: Cell::new(false),
            fullscreen: Cell::new(false),
            fs_request: None,
            fake_fullscreen: false,
            controls_hidden: false,
            last_activity: 0.0,
            over_controls: false,
            focus_in_controls: false,
            hover_none: Cell::new(false),
            layout_seen: Cell::new((false, false)),
            menu_layout: (false, false),
            now: 0.0,
            last_press: None,
            last_double_click: None,
            prefs,
            prefs_dirty: prefs::Prefs::default(),
            prefs_changed: None,
            prefs_on,
            prefs_error_shown: false,
            #[cfg(target_arch = "wasm32")]
            dropping: None,
            #[cfg(target_arch = "wasm32")]
            web: Web {
                want_movie: mm_gui::web::query("movie"),
                autoplay: mm_gui::web::query("play").is_some(),
                ..Web::default()
            },
        };
        p.set_movies(find_movies(content_path.as_deref()));
        #[cfg(target_arch = "wasm32")]
        {
            if let Some(f) = prefs_on
                .then(|| mm_gui::web::pref(prefs::FOLDER))
                .flatten()
                .filter(|f| !f.is_empty())
            {
                p.folders.want(f);
            }
            p.web.list_loading = mm_web::fetch_movie_list::<Player>(|s, r| {
                s.web.list_loading = false;
                s.web.list_new = true;
                match r {
                    Ok(l) => s.web.listed = l,
                    Err(e) => s.status = format!("Movie list: {e}"),
                }
            });
            // A movie dropped anywhere on the page opens.
            mm_gui::web::on_drop_file::<Player>(
                MAX_MOVIE_BYTES,
                |name| {
                    let n = name.to_ascii_lowercase();
                    n.ends_with(".3mm") || n.ends_with(".vmm")
                },
                |s, d| s.on_dropped(d),
            );
            p.web.content.set_edition_choice(p.edition);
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
            p.reveal_selected();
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
        // The values in effect are the baseline: only what changes from here is written.
        p.prefs = p.current_prefs();
        p
    }
}

impl App for Player {
    const TITLE: &'static str = "3DMM movie player";
    const SIZE: (f32, f32) = (1280.0, 800.0);
    const APP_ID: &'static str = "3dmm-rs.movie-player";

    fn init() -> Self {
        Player::with_args(parse_args(mm_gui::rune::extra_args()))
    }

    fn tick(&mut self, t: &mut Ticker) -> bool {
        let now = t.clock();
        self.now = now;
        let mut changed = self.poll_loading();
        #[cfg(not(target_arch = "wasm32"))]
        {
            // The View options menu shows the editions: the other places are looked at then.
            if self.menu == Some(Menu::Options) {
                self.probe_editions();
            }
            changed |= self.poll_probe();
        }
        if let Some(on) = self.fs_request.take() {
            if self.fake_fullscreen {
                // Leaving the full-screen layout (a real full screen can't be on too).
                self.fake_fullscreen = on;
            } else if on && !mm_gui::fullscreen_available() {
                self.fake_fullscreen = true;
            } else {
                // A browser may still refuse: the full-screen layout inside the page then.
                t.request_fullscreen::<Player>(on, move |s| {
                    if on {
                        s.fake_fullscreen = true;
                    }
                });
            }
            self.activity(now);
            changed = true;
        }
        if let Some(to) = self.list_scroll.take() {
            let tx = t.rune();
            match to {
                ListScroll::Top => tx.scroll_to_instant("movies-scroll", 0.0, 0.0),
                ListScroll::Row(r) => tx.scroll_center_in_instant(
                    "movies-scroll",
                    mm_gui::widgets::row_key("movies", r),
                ),
            }
        }
        match self.folder_click {
            Some(until) if until.is_infinite() => {
                self.folder_click = Some(now + DOUBLE_CLICK_S);
                t.wake_at(now + DOUBLE_CLICK_S);
            }
            Some(until) if now >= until => self.folder_click = None,
            Some(until) => t.wake_at(until),
            None => {}
        }
        // A menu whose layout is gone (into or out of full screen, narrow or wide) closes.
        if self.menu.is_some() && self.menu_layout != self.layout_seen.get() {
            self.menu = None;
            changed = true;
        }
        // Full screen while playing: the controls hide when nothing moves for a moment.
        let (hide, wake) = controls_hiding(&HideState {
            fullscreen: self.is_fullscreen(),
            playing: self.playing,
            held: self.menu.is_some()
                || (self.over_controls && !self.hover_none.get())
                || self.focus_in_controls
                || self.waits_for_click(),
            now,
            last_activity: self.last_activity,
        });
        if hide != self.controls_hidden {
            self.controls_hidden = hide;
            changed = true;
        }
        if let Some(at) = wake {
            t.wake_at(at);
        }
        if let Some(at) = self.prefs_changed {
            if now - at >= PREFS_SAVE_S {
                let shown = self.prefs_error_shown;
                self.save_prefs();
                changed |= shown != self.prefs_error_shown;
            } else {
                t.wake_at(at + PREFS_SAVE_S);
            }
        }
        #[cfg(target_arch = "wasm32")]
        {
            changed |= self.web_tick();
            if self.web.content.busy() || self.web.font.is_some() || self.web.download.is_some() {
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

    fn key_tx(&mut self, e: &KeyEvent, info: KeyInfo, tx: &mut mm_gui::rune::Tx) -> bool {
        // Typing in the search: no shortcuts.
        if tx.focused() == Some("movie-search") {
            return false;
        }
        self.key_input(e, info)
    }

    fn key_input(&mut self, e: &KeyEvent, info: KeyInfo) -> bool {
        // The content picker's path field has the keyboard: no shortcuts while typing.
        #[cfg(not(target_arch = "wasm32"))]
        if self.picker.is_some() {
            return false;
        }
        let Some(action) = key_action(e, info) else {
            return false;
        };
        match action {
            // Tab shows hidden full-screen controls (the next Tab moves into them).
            Action::Reveal if self.is_fullscreen() && self.controls_hidden => {}
            Action::Reveal => return false,
            Action::Seek(d) => self.seek_by(d),
            Action::Frame(forward) => self.step_frame(forward),
            Action::Volume(d) => self.step_volume(d),
            Action::Rewind => self.stop(),
            Action::End => self.go_end(),
            Action::Scene(d) => self.step_scene(d),
            Action::Escape if self.is_fullscreen() => self.fs_request = Some(false),
            Action::Escape => return false,
            Action::Play => self.toggle_play(),
            Action::FullScreen => self.toggle_fullscreen(),
            Action::Speed(d) => self.step_speed(d),
            Action::SpeedIndex(i) => self.set_speed(SPEEDS[i]),
            Action::Smooth => {
                self.mode = match self.mode {
                    Mode::Faithful => Mode::Smooth,
                    Mode::Smooth => Mode::Faithful,
                };
                self.apply_settings();
            }
            Action::Mute => self.toggle_mute(),
            Action::Motion => self.toggle_smooth_motion(),
            Action::Text => {
                self.text = !self.text;
                self.apply_settings();
            }
        }
        // Only keys that did something count as activity (and rebuild the view).
        self.activity(self.now);
        true
    }

    fn view(&self, cx: &mut Cx<Self>, theme: &Theme) -> El {
        self.ui(cx, theme)
    }

    fn scenes() -> mm_gui::Scenes<Self> {
        &[
            ("fullscreen", |p| p.fake_fullscreen = true),
            ("no-sidebar", |p| p.sidebar = false),
            ("speed-menu", |p| p.menu = Some(Menu::Speed)),
            ("options-menu", |p| p.menu = Some(Menu::Options)),
        ]
    }

    fn closing(&mut self) {
        // Changes not written yet (however the window closes or the app quits).
        self.save_prefs();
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
                // As found by `locate`: the settings file's other edition is an alternate.
                self.alternates = mm_content::locate::settings_alternates(&path);
                self.take_library(lib);
                self.picker = None;
                self.set_movies(find_movies(Some(&path)));
                self.status = match mm_content::locate::Settings::remember_content(&path) {
                    Ok(f) => format!(
                        "Content: {} (remembered in {}) · choose a movie",
                        path.display(),
                        f.display()
                    ),
                    Err(e) => format!("Content: {} (not remembered: {e})", path.display()),
                };
                if !self.edition_use.notes.is_empty() {
                    self.status += &format!(" · {}", self.edition_use.notes.join("; "));
                }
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

/// A second toolbar row, styled like `widgets::toolbar`.
#[cfg(not(target_arch = "wasm32"))]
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

/// The warning about sounds that can't be played. Needs the content.
#[cfg(test)]
mod warning_tests {
    use super::*;
    use mm_edit::{BackgroundInfo, Editor, MovieDoc, SceneCommand, SoundCommand, SoundOp};
    use mm_gui::rune::{Env, Runtime};

    fn wave(tag: u16) -> Vec<u8> {
        let mut w = b"RIFF\x64\0\0\0WAVEfmt \x10\0\0\0".to_vec();
        w.extend(tag.to_le_bytes());
        w.extend(*b"\x01\0\x11\x2b\0\0\x11\x2b\0\0\x01\0\x08\0data\x40\0\0\0");
        w.extend([128; 64]);
        w
    }

    /// A movie of one scene with these sounds (name, format, whether the scene uses it).
    fn movie(lib: &Library, sounds: &[(&str, u16, bool)]) -> Vec<u8> {
        let mut ed = Editor::new(MovieDoc::new("Warning").unwrap());
        let bg = lib
            .entries_of(mm_content::EntryKind::Background)
            .next()
            .unwrap()
            .tag;
        ed.run(&mut SceneCommand::Add {
            at: 0,
            background: BackgroundInfo::from_library(lib, bg).unwrap(),
            camera: 0,
        })
        .unwrap();
        for (name, _, used) in sounds {
            let mut import = SoundCommand::new(
                None,
                0,
                1,
                SoundOp::Import {
                    name: name.to_string(),
                    sty: mm_movie::SoundType::Effect,
                    file: wave(1).into(),
                    pcm: false,
                },
            );
            ed.run(&mut import).unwrap();
            if *used {
                let add = SoundOp::Add {
                    target: mm_edit::SoundTarget::Scene,
                    sound: import.tag.unwrap(),
                    looping: false,
                    queue: true,
                    volume: None,
                    sty: None,
                };
                ed.run(&mut SoundCommand::new(None, 0, 1, add)).unwrap();
            }
        }
        let bytes = ed.doc_mut().save(&Default::default()).unwrap();
        let mut d = mm_chunky::ChunkyDoc::from_bytes(bytes).unwrap();
        for (i, (_, tag, _)) in sounds.iter().enumerate() {
            let id = mm_chunky::ChunkId::new(mm_movie::file::tags::WAVE, i as u32);
            d.replace_data(id, mm_chunky::ChunkData::Raw(wave(*tag)))
                .unwrap();
        }
        d.to_bytes().unwrap()
    }

    fn open(p: &mut Player, name: &str, bytes: Vec<u8>) {
        p.open_bytes(name.into(), bytes);
        while p.loading.is_some() {
            p.poll_loading();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(p.failed.is_none(), "{:?}", p.failed);
    }

    type Rt = Runtime<Player>;

    fn window(p: Player, size: (f32, f32)) -> Rt {
        fn view(s: &Player, cx: &mut Cx<Player>) -> El {
            s.view(cx, &Theme::new(true))
        }
        let mut rt = Runtime::new(p, view, size, Env::new(true, 1.0));
        rt.on_key = mm_gui::spec::<Player>().on_key;
        rt.poll = mm_gui::spec::<Player>().poll;
        for _ in 0..5 {
            rt.frame(0.02);
        }
        rt
    }

    fn click(rt: &mut Rt, key: &str) {
        let [x, y, w, h] = rt.presented(key).unwrap_or_else(|| panic!("no {key}")).0;
        let (x, y) = (x + w / 2.0, y + h / 2.0);
        rt.pointer_move(x, y);
        rt.frame(0.02);
        rt.pointer_down(x, y);
        rt.frame(0.02);
        rt.pointer_up(x, y);
        settle(rt);
    }

    /// Frames enough for what goes to have faded out.
    fn settle(rt: &mut Rt) {
        for _ in 0..40 {
            rt.frame(0.02);
        }
    }

    #[test]
    fn shown_dismissed_and_shown_again() {
        let mut p = Player::with_args(Args {
            no_audio: true,
            no_prefs: true,
            ..Args::default()
        });
        let Some(lib) = p.lib.clone() else {
            eprintln!("no content; skipping");
            return;
        };
        let long = "A very long name of a sound ".repeat(6);
        let bad = movie(
            &lib,
            &[
                ("one", 0x22, true),
                ("fine", 1, true),
                ("two", 0x32, true),
                ("unused", 0x22, false),
                (&long, 0x9999, true),
                ("four", 0x22, true),
                ("five", 0x22, true),
            ],
        );
        let good = movie(&lib, &[("fine", 1, true), ("unused", 0x22, false)]);

        open(&mut p, "good.3mm", good.clone());
        assert!(p.warning.is_none(), "{:?}", p.warning);
        open(&mut p, "bad.3mm", bad.clone());
        let (text, lines) = p.warning.clone().unwrap();
        assert!(
            text.starts_with(
                "5 sounds in this movie can't be played: “one” (TrueSpeech), “two” (MSN Audio), "
            ),
            "{text}"
        );
        assert!(text.contains("(unknown format 0x9999) and 2 more. The rest of the movie plays"));
        assert_eq!(lines.len(), 5);
        // Not said a second time in the status line.
        assert_eq!(p.problems(), "");

        for size in [(1280.0, 800.0), (360.0, 640.0)] {
            open(&mut p, "bad.3mm", bad.clone());
            let mut rt = window(p, size);
            let rect = |rt: &Rt, key: &str| rt.presented(key).map(|r| r.0);
            let [x, _, w, h] = rect(&rt, "sounds-warning").unwrap();
            assert!(
                x >= 0.0 && x + w <= size.0 + 0.5 && h < 220.0,
                "{x} {w} {h}"
            );
            let [cx, _, cw, _] = rect(&rt, "sounds-warning-close").unwrap();
            assert!(cx + cw <= size.0, "{cx} {cw}");
            // Above the picture, not on it; the keys are still the player's.
            let stage = rect(&rt, "stage").unwrap();
            let bar = rect(&rt, "sounds-warning").unwrap();
            assert!(bar[1] + bar[3] <= stage[1] + 0.5 && stage[3] > 100.0);
            let playing = rt.state.playing;
            rt.key(mm_gui::KeyEvent {
                key: mm_gui::Key::Text(" ".into()),
                mods: Default::default(),
            });
            rt.frame(0.02);
            assert_ne!(rt.state.playing, playing, "Space plays");
            assert!(rect(&rt, "sounds-warning-list").is_none());
            click(&mut rt, "sounds-warning-more");
            assert!(rect(&rt, "sounds-warning-list").is_some_and(|r| r[3] <= 132.5));
            // Full screen shows the picture alone.
            rt.update(|s, _| s.fake_fullscreen = true);
            settle(&mut rt);
            assert!(rect(&rt, "sounds-warning").is_none());
            rt.update(|s, _| s.fake_fullscreen = false);
            settle(&mut rt);

            click(&mut rt, "sounds-warning-close");
            assert!(rect(&rt, "sounds-warning").is_none());
            // Playing it again, or with another edition, doesn't bring it back.
            rt.update(|s, _| s.seek_time(0.0));
            rt.frame(0.02);
            assert!(rt.state.warning.is_none());
            let s = Session::open(
                &lib,
                "bad.3mm".into(),
                bad.clone(),
                rt.state.settings(),
                None,
            );
            rt.state.reloaded("bad.3mm", 0, s);
            assert!(rt.state.session.is_some() && rt.state.warning.is_none());
            // Another movie, and this one opened again, have their own.
            p = rt.state;
            open(&mut p, "good.3mm", good.clone());
            assert!(p.warning.is_none());
            open(&mut p, "bad.3mm", bad.clone());
            assert!(p.warning.is_some());
        }
    }
}
