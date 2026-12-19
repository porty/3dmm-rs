//! movie-editor: a movie editor for 3D Movie Maker movies (`.3mm`; v3DMM's `.vmm` keep the
//! expansions they carry), on `mm-edit` (editor milestones M7a–M7c,
//! `docs/editor-design.md` §9).
//!
//! * The movie: New, Open…, Save, Save As… (saved as 3D Movie Maker 1.0 saves, atomically,
//!   with the changed scenes' thumbnails redrawn), undo and redo with the step's name, and
//!   a prompt before unsaved changes are lost.
//! * Scenes: a strip of the scenes' thumbnails (add from the background browser with its
//!   camera views, duplicate, delete, move), the camera view of the current frame, the
//!   transition, and a frame timeline with play (with sound), pause, scrubbing, stepping
//!   "+ Frame" (extend the scene) and Trim (`scene_time`: end or start the scene here).
//! * Actors and props: the actor browser (`actor.3th`, `prop.3th`) and the cast; click the
//!   floor to place one; click an actor to select it; then action, costumes (custom and
//!   generic), rotation, size, squash and stretch, freezing, leaving the stage and
//!   deleting through the actor panel.
//! * Paths (`tools`): drag to move a path (Ctrl tweaks, Alt up/down), the record tool
//!   (drag a walk, shown live), clicked points.
//! * Text boxes (`text_tool`): drag a rectangle, type in place, the style panel, move and
//!   resize by the handles.
//! * Sounds (`sound_panel`, `audio`): library sounds by class, imports, scene or actor,
//!   loop, queue, motion match, the listener; sound during Play.
//!
//! The stage plays the document from its saved form with the movie player's renderer, so
//! what is shown is what would be saved. Keys: see [`SHORTCUTS`] (? or H in the app).
//!
//! Content comes from `MM_CONTENT_DIR` or `--content DIR`. Command line (besides Rune's
//! headless flags): `movie-editor [MOVIE.3mm] [--content DIR] [--seek SCENE:FRAME]
//! [--no-audio | --null-audio]`. Headless: `movie-editor --script apps/editor/scripts/new-movie.json --snap
//! out.png --at mark:end --size 1400x860 --scale 1`.

#![forbid(unsafe_code)]
// Release builds on Windows are GUI-subsystem programs: no console window opens with them.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod action_preview;
mod audio;
mod autosave;
mod browse;
mod chrome;
mod clipboard;
mod finish;
mod gizmo;
mod guide;
mod inspector;
mod library;
mod look;
mod prefs;
mod project;
mod rail;
mod scene_time;
mod scenes;
mod select_box;
mod sound_panel;
mod sound_preview;
mod stage;
mod stage_bar;
mod text3d_panel;
mod text_tool;
mod timeline;
mod tools;
mod tracks;
mod transform;
#[cfg(target_arch = "wasm32")]
mod web;

use std::path::PathBuf;
use std::sync::Arc;

use browse::Catalog;
use library::LibTab;
use mm_audio::timeline::Clip;
use mm_content::Library;
use mm_core::Tag;
use mm_edit::{
    ActorCommand, ActorEnv, ActorOp, BackgroundInfo, Command, Costume, Cursor, Effect, Place,
    SceneCommand,
};
use mm_gui::files::OpenedResult;
#[cfg(not(target_arch = "wasm32"))]
use mm_gui::files::{FileRequest, FileResult, save_button};
use mm_gui::rune::ScrollSpec;
use mm_gui::rune::{Align, Side};
use mm_gui::widgets::{
    button, caption, heading, icon_button, label, menu, menu_button, menu_item, resize_grip,
    spacer, tile, toggle_button, toolbar,
};
use mm_gui::{
    App, Cx, El, Filter, Framebuffer, FramebufferView, Image, Key, KeyEvent, Scaling, Theme,
    Ticker, ViewOptions, col, el, icons, row,
};
use mm_movie::play::actor::MoveScope;
use mm_movie::{FrameState, PartMaterial, Transition};
use project::Project;
use select_box::SelectBox;
use stage::Preview;

/// Browser tiles.
const TILE: (f32, f32) = (136.0, 77.0);
/// The stage keeps at least this width (points) when the side panels are wide.
const CENTRE_MIN_W: f32 = 480.0;
/// How long a notice ("Saved") shows, in seconds.
const TOAST_S: f64 = 2.5;
/// Seconds a notice of something that went wrong stays, and how many show at a time.
const ALERT_S: f64 = 8.0;
const ALERTS: usize = 3;
/// Remembered preferences are written this long (seconds) after the last change.
const PREFS_SAVE_S: f64 = 1.0;

/// What the mouse does on the stage (`tools`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tool {
    /// Select an actor or a text box; drag to move a path or a box.
    Select,
    /// Put an actor on the floor point under the pointer.
    Place(Placing),
    /// Drag to record the selected actor's walk.
    Record,
    /// Click the points of a walk.
    Points,
    /// Drag a rectangle for a new text box (story or credits).
    Text { story: bool },
    /// Turn, size or stretch the selected actor (`transform`).
    Transform(gizmo::Kind),
}

/// [`Studio::state`]: the movie's generation (no two movies share one) and the typing not
/// committed yet.
type State = (u64, Option<String>);

/// What the place tool puts on stage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Placing {
    /// A new actor or prop from the library.
    Template(Tag),
    /// An actor of the movie's roll call (the cast), brought into this scene.
    Cast(i32),
    /// A new 3-D text actor (`text3d_panel`).
    Text3d,
}

/// What the inspector (right) shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Panel {
    /// The selected actor or text box, or the current scene.
    Inspector,
    /// Generic materials for the selected actor's body part set.
    Materials,
}

/// The menu that is open.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Menu {
    File,
    Edit,
    View,
    /// Right-clicked at this stage pixel: the selection's menu (an actor's, a text box's),
    /// or the stage's.
    Stage(f32, f32),
    /// The camera views (under the stage).
    Cameras,
    /// The camera change at this frame was right-clicked on the timeline.
    CameraMark(i32),
    /// Where the scene starts and ends (by the timeline).
    Trim,
    /// The movie's scenes (by the timeline).
    Scenes,
    /// What a recording is to finish with (by the button that records).
    Finish,
    /// A scene's thumbnail was right-clicked.
    Scene(usize),
    /// A sound of the listener (the sounds at this frame) was right-clicked.
    /// A sound at this frame (its index), opened in the inspector (true) or the library.
    Sound(usize, bool),
}

/// A dialog over the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Dialog {
    /// The keys.
    Shortcuts,
    /// The site's sample movies.
    #[cfg(target_arch = "wasm32")]
    Samples,
    /// The ways to load the content (and content packs).
    #[cfg(target_arch = "wasm32")]
    Content,
}

/// What a menu item (or its key) does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Cmd {
    New,
    Open,
    Save,
    SaveAs,
    #[cfg(target_arch = "wasm32")]
    Samples,
    #[cfg(target_arch = "wasm32")]
    Content,
    #[cfg(not(target_arch = "wasm32"))]
    ContentPack,
    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    Delete,
    ResetLayout,
    Shortcuts,
    /// The selected actor: freeze or unfreeze, leave the stage, record from this frame.
    Freeze,
    ExitStage,
    RecordHere,
    /// The selected text box: type in it.
    EditText,
    /// Scene `i`: duplicate, delete, move by a place either way.
    DuplicateScene(usize),
    DeleteScene(usize),
    MoveScene(usize, isize),
    /// Sound `i` of the listener: a volume step up or down, delete.
    SoundVolume(usize, i32),
    SoundDelete(usize),
    /// The scene ends, or starts, at this frame.
    EndHere,
    StartHere,
    /// Take away the camera change at this frame.
    RemoveCamera(i32),
}

/// What waits for an answer about unsaved changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pending {
    New,
    Open,
    Quit,
    /// Restoring changes kept in the browser (they replace the movie).
    #[cfg(target_arch = "wasm32")]
    Restore,
}

/// Our own command line (Rune takes its flags first).
#[derive(Default, Debug)]
struct Args {
    movie: Option<PathBuf>,
    /// `--content DIR`, repeatable: the content, then content packs.
    content: Vec<PathBuf>,
    seek: Option<(usize, i32)>,
    no_audio: bool,
    /// Sounds play on the clock but nothing is mixed or heard (the renderer is dropped):
    /// tries the app without a device.
    null_audio: bool,
    /// Neither read nor write the remembered layout.
    no_prefs: bool,
    errors: Vec<String>,
}

fn parse_args(argv: &[String]) -> Args {
    let mut a = Args::default();
    let mut it = argv.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--content" => match it.next() {
                Some(v) => a.content.push(PathBuf::from(v)),
                None => a.errors.push("--content needs a folder".into()),
            },
            "--seek" => match it.next().and_then(|v| {
                let (s, f) = v.split_once(':')?;
                Some((s.parse().ok()?, f.parse().ok()?))
            }) {
                Some(sf) => a.seek = Some(sf),
                None => a.errors.push("--seek SCENE:FRAME".into()),
            },
            "--no-audio" => a.no_audio = true,
            "--null-audio" => a.null_audio = true,
            "--no-prefs" => a.no_prefs = true,
            s if !s.starts_with("--") && a.movie.is_none() => a.movie = Some(PathBuf::from(s)),
            s => a.errors.push(format!("unknown argument {s:?}")),
        }
    }
    a
}

/// The content library, found as every app finds it (`mm_content::locate`: `--content`,
/// `MM_CONTENT_DIR`, the settings file, next to the program, a CD in a drive). `Err("")`
/// when nothing was found (the first-run picker asks).
#[cfg(not(target_arch = "wasm32"))]
fn load_library(dirs: &[PathBuf]) -> Result<Library, String> {
    let loc = mm_content::locate::locate_known(dirs).map_err(|_| String::new())?;
    loc.open()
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

#[cfg(target_arch = "wasm32")]
fn load_library(_dirs: &[PathBuf]) -> Result<Library, String> {
    Err("Load the content (left) to edit".into())
}

/// Where a movie carrying v3DMM expansions saves when asked to save at `path`: a
/// `.vmm` stays, a `.3mm` becomes `.vmm`, anything else gets `.vmm` added (so
/// `Episode 1.5` is `Episode 1.5.vmm`, never `Episode 1.vmm`).
#[cfg(not(target_arch = "wasm32"))]
fn vmm_path(path: &std::path::Path) -> PathBuf {
    match path.extension() {
        Some(e) if e.eq_ignore_ascii_case("vmm") => path.to_path_buf(),
        Some(e) if e.eq_ignore_ascii_case("3mm") => path.with_extension("vmm"),
        _ => {
            let mut s = path.as_os_str().to_owned();
            s.push(".vmm");
            PathBuf::from(s)
        }
    }
}

/// The file a Save As… dialog's answer saves to: a name without an extension gets
/// `ext` (`3mm`, or `vmm` for a movie carrying v3DMM expansions), unless that would replace a file the dialog never asked about.
#[cfg(not(target_arch = "wasm32"))]
fn save_as_path(mut path: PathBuf, ext: &str) -> Result<PathBuf, String> {
    if path.extension().is_none() {
        path.set_extension(ext);
        if path.exists() {
            return Err(format!(
                "{} already exists: choose it in Save As… to replace it",
                path.display()
            ));
        }
    }
    Ok(path)
}

fn degrees(d: f64) -> u16 {
    (d.rem_euclid(360.0) * 65536.0 / 360.0).round() as i64 as u16
}

fn fixed(v: f64) -> i32 {
    (v * 65536.0).round() as i32
}

/// An actor's positions by frame, for `(generation, scene, arid)`.
type Track = ((u64, usize, i32), Vec<(i32, mm_math::Vec3)>);

/// `(generation, scene, frame, overlay, selected actor, selected text box)`.
type PresentKey = (u64, usize, i32, u64, Option<i32>, Option<usize>, bool);

/// The keyboard shortcuts, by group, as the shortcuts dialog (? or H) lists them.
const SHORTCUTS: &[(&str, &[(&str, &str)])] = &[
    (
        "Playback",
        &[
            ("Space · K", "Play or pause"),
            ("← → · J L", "A frame back or on (held: repeats)"),
            ("Home · End", "The scene's first or last frame"),
            ("Page Up · Page Down", "The scene before or after"),
            ("B", "Back to where the last recording began"),
            ("+", "Add a frame at the end of the scene"),
        ],
    ),
    (
        "Tools",
        &[
            ("V", "Select"),
            ("R", "Record a walk (↑ ↓ raise or lower it)"),
            ("P", "Points (Enter finishes)"),
            ("T · C", "Story text · credits"),
            (
                "1 · 2 · 3",
                "Spin, tip, roll (Shift: by 15°; Ctrl: only until it next moves)",
            ),
            ("4 · 5", "Size · stretch (Shift: by 10%)"),
            ("G", "Respect ground"),
            ("Esc", "Cancel a gesture, typing, points or a tool"),
        ],
    ),
    (
        "Editing",
        &[
            ("Ctrl+Z", "Undo"),
            ("Ctrl+Y · Ctrl+Shift+Z", "Redo"),
            (
                "Ctrl+X · C · V",
                "Cut, copy, paste (Shift: all of the actor)",
            ),
            ("Delete", "Delete the selected actor or text box"),
            ("Enter", "Type in the selected text box"),
        ],
    ),
    (
        "File",
        &[
            ("Ctrl+N", "New movie"),
            ("Ctrl+O", "Open…"),
            ("Ctrl+S", "Save"),
            ("Ctrl+Shift+S", "Save As…"),
        ],
    ),
    (
        "Panels",
        &[
            ("A · N", "The library's actors · sounds"),
            ("↑ ↓ · Enter", "In the sounds: play the next · play or stop"),
            ("↑ ↓ · Enter", "In the actions: preview the next · apply"),
            ("[ · ]", "Show or hide the library · the inspector"),
            ("? · H", "These shortcuts"),
        ],
    ),
];

/// The picture shown and what it was made for.
struct Shown {
    generation: u64,
    scene: usize,
    frame: i32,
    state: FrameState,
}

struct Studio {
    /// The content, with the expansions the open movie carries (a `.vmm`): for that
    /// movie only, replaced when another opens.
    lib: Option<Arc<Library>>,
    /// The content without the open movie's expansions.
    own_lib: Option<Arc<Library>>,
    /// How the open movie's expansions were added to the content, if worth saying (an
    /// installed v3DMM folder joined).
    lib_note: Option<String>,
    /// The first-run content picker, while there is no content (desktop).
    #[cfg(not(target_arch = "wasm32"))]
    picker: Option<mm_gui::content::ContentPicker>,
    env: Option<ActorEnv<'static>>,
    catalog: Catalog,
    /// How often that was made, for what is kept of its pictures in the library.
    catalogs: u32,
    project: Project,
    preview: Option<Preview>,
    /// Why there is no preview.
    preview_error: String,
    shown: Option<Shown>,
    /// What was presented last.
    presented: Option<PresentKey>,
    fb: Framebuffer,
    view: FramebufferView,
    /// Per scene: its thumbnail, and whether it must be made again.
    thumbs: Vec<(Option<Image>, bool)>,
    /// The selected actor (arid) of the current scene.
    selected: Option<i32>,
    tool: Tool,
    panel: Panel,
    /// The sound a sound's context menu was opened on: its scene, frame and the sound.
    sound_menu: Option<(usize, i32, mm_edit::SoundHere)>,
    /// The timeline's zoom (1 fits the scene), and how far along it is then, in points.
    zoom: f32,
    pan: f32,
    /// How its frames were last laid out.
    scale: std::cell::Cell<timeline::Scale>,
    /// What its rows show, kept for each state of the document.
    timeline_cache: std::cell::RefCell<tracks::Cache>,
    /// The frame and zoom it was last moved along for, to show the playhead.
    playhead_shown: (i32, f32),
    /// The actor whose row was last scrolled to.
    row_shown: Option<i32>,
    /// The scene's end being dragged on the timeline, and the scene being trimmed.
    end_drag: Option<scene_time::EndDrag>,
    trimming: Option<timeline::Trimming>,
    /// A movie just begun shows what to do next.
    guide: bool,
    /// What a recording is to finish with, and where the last one began.
    finish: finish::Finish,
    /// The scenes' panel is open.
    scenes_open: bool,
    /// The inspector's collapsed sections.
    collapsed: Vec<inspector::Section>,
    /// The background chosen in the library (its cameras are shown).
    bg_choice: Option<Tag>,
    /// The library's tab, and its filters.
    lib_tab: LibTab,
    /// In a narrow window the library is over the stage: whether it is open.
    lib_over: bool,
    /// The window's size as last laid out.
    fit: std::cell::Cell<look::Fit>,
    /// The transform tools' handles as of the picture on the stage, the actor they are of,
    /// and the handle under the pointer.
    gizmo: Option<gizmo::Gizmo>,
    rig: Option<transform::Rig>,
    hot: Option<gizmo::Grab>,
    /// Where the picture last was in the stage's box ([`Studio::picture_at`]).
    picture: std::cell::Cell<(f32, f32, f32)>,
    /// The names drawn over the actors on the stage.
    tags: Vec<stage_bar::Tag>,
    actor_filter: mm_gui::rune::TextEdit,
    bg_filter: mm_gui::rune::TextEdit,
    /// The next placement point "Place at the camera's spot" uses (retail's cycle).
    place_point: usize,
    /// Where the last actor was placed.
    last_place: Option<Place>,
    playing: bool,
    /// Clock time the next picture is due while playing.
    next_at: f64,
    prompt: Option<Pending>,
    /// A file chosen in Open… while there were unsaved changes (opened once answered).
    waiting_open: Option<mm_gui::files::OpenedFile>,
    /// Close the window on the next tick.
    quit: bool,
    status: String,
    /// The status line as last built (rebuild the view when it changes).
    last_info: String,
    /// The window clock as last seen (seconds).
    clock: f64,
    /// The mouse gesture in progress on the stage.
    gesture: tools::Gesture,
    /// Its live picture, and whether (and when) it must be made again.
    scratch: Option<tools::Scratch>,
    scratch_due: bool,
    scratch_at: f64,
    /// Clicked points waiting for Finish.
    points: Option<tools::Points>,
    /// Paths stay on or above the floor (`fmafGround`, "respect ground").
    ground: bool,
    /// What dragging an actor moves (Shift: the whole subroute).
    move_scope: MoveScope,
    /// Bumped whenever the marks drawn over the stage change.
    overlay: u64,
    /// The picture last drawn, before the marks: `(generation, scene, frame)`.
    base: Option<((u64, usize, i32), mm_image::RgbaImage)>,
    /// The selected actor's track: `(generation, scene, arid)`, positions by frame.
    track: Option<Track>,
    /// The selected text box of the current scene.
    selected_text: Option<usize>,
    /// The box being typed in, its field, and the text last committed.
    editing: Option<usize>,
    /// The scene of the box being typed in: typing never lands in another scene's box.
    editing_scene: Option<usize>,
    text_edit: mm_gui::rune::TextEdit,
    text_committed: String,
    /// The field's text at the last tick, and when it last changed (for the pause commit).
    text_seen: String,
    typed_at: f64,
    /// Focus the text field on the next tick.
    focus_text: bool,
    /// The sound panel.
    sound: sound_panel::SoundUi,
    audio: audio::EditorAudio,
    /// The picture being played and the clock when it was shown (for the sound).
    play_pos: (f64, f64),
    /// The body part set the costume tools change, and the actor it was chosen for.
    costume_set: (Option<i32>, usize),
    /// The preview of the selected actor's actions.
    action: action_preview::ActionPreview,
    /// The 3-D text easel.
    text3d: text3d_panel::Text3dUi,
    /// What Cut or Copy took (the app's own clipboard, on the web too).
    clipboard: Option<mm_edit::Clip>,
    /// A pasted actor waiting to be placed (`arid`, scene, frame): dragging it with
    /// Select there is retail's place tool.
    placing: Option<(i32, usize, i32)>,
    /// The side panels: shown, and how wide (remembered).
    layout: prefs::Layout,
    /// The remembered preferences as last read or written, what changed since, and when.
    prefs: prefs::Prefs,
    prefs_dirty: prefs::Prefs,
    prefs_changed: Option<f64>,
    /// Remember anything at all (not with `--no-prefs`, nor in tests).
    prefs_on: bool,
    prefs_error_shown: bool,
    /// A notice over the bottom of the stage ("Saved") and the clock it goes at.
    toast: Option<(String, f64)>,
    /// What went wrong, above it, where the status line may not say it for long.
    alerts: Vec<(String, f64)>,
    /// The warning about sounds that can't be played.
    sound_warning: sound_panel::SoundWarning,
    /// The window's title as last set.
    window_title: String,
    /// The menu that is open, and the dialog that shows.
    menu: Option<Menu>,
    dialog: Option<Dialog>,
    /// The browser side (`web`).
    #[cfg(target_arch = "wasm32")]
    web: web::Web,
}

impl Studio {
    #[cfg(test)]
    fn new(lib: Option<Library>, status: String) -> Studio {
        Studio::with_audio(lib, status, false)
    }

    fn with_audio(lib: Option<Library>, status: String, sound: bool) -> Studio {
        let lib: Option<Arc<Library>> = lib.map(Arc::new);
        let env = lib.clone().and_then(|l| ActorEnv::shared(l).ok());
        let catalog = lib.as_deref().map(Catalog::new).unwrap_or_default();
        let project = Project::new_movie().expect("a new movie can always be made");
        let (w, h) = stage::stage_size();
        Studio {
            own_lib: lib.clone(),
            lib,
            lib_note: None,
            #[cfg(not(target_arch = "wasm32"))]
            picker: None,
            env,
            catalog,
            catalogs: 0,
            project,
            preview: None,
            preview_error: String::new(),
            shown: None,
            presented: None,
            fb: Framebuffer::new(w, h),
            view: FramebufferView::new(),
            thumbs: Vec::new(),
            selected: None,
            tool: Tool::Select,
            panel: Panel::Inspector,
            sound_menu: None,
            zoom: 1.0,
            pan: 0.0,
            scale: Default::default(),
            timeline_cache: Default::default(),
            playhead_shown: (0, 1.0),
            row_shown: None,
            end_drag: None,
            trimming: None,
            finish: Default::default(),
            guide: true,
            scenes_open: false,
            collapsed: Vec::new(),
            bg_choice: None,
            // (A new movie starts with a set.)
            lib_tab: LibTab::Backgrounds,
            lib_over: false,
            fit: std::cell::Cell::new(look::Fit {
                w: <Studio as App>::SIZE.0,
                h: <Studio as App>::SIZE.1,
            }),
            gizmo: None,
            rig: None,
            hot: None,
            picture: std::cell::Cell::new((0.0, 0.0, 1.0)),
            tags: Vec::new(),
            actor_filter: Default::default(),
            bg_filter: Default::default(),
            place_point: 0,
            last_place: None,
            playing: false,
            next_at: 0.0,
            prompt: None,
            waiting_open: None,
            quit: false,
            status,
            last_info: String::new(),
            clock: 0.0,
            gesture: tools::Gesture::None,
            scratch: None,
            scratch_due: false,
            scratch_at: f64::NEG_INFINITY,
            points: None,
            ground: false,
            move_scope: MoveScope::FromHere,
            overlay: 0,
            base: None,
            track: None,
            selected_text: None,
            editing: None,
            editing_scene: None,
            text_edit: mm_gui::rune::TextEdit::default(),
            text_committed: String::new(),
            text_seen: String::new(),
            typed_at: 0.0,
            focus_text: false,
            sound: sound_panel::SoundUi::default(),
            audio: audio::EditorAudio::new(sound),
            play_pos: (0.0, 0.0),
            costume_set: (None, 0),
            action: Default::default(),
            text3d: Default::default(),
            clipboard: None,
            placing: None,
            layout: prefs::Layout::default(),
            prefs: prefs::Prefs::default(),
            prefs_dirty: prefs::Prefs::default(),
            prefs_changed: None,
            prefs_on: false,
            prefs_error_shown: false,
            toast: None,
            alerts: Vec::new(),
            sound_warning: Default::default(),
            window_title: String::new(),
            menu: None,
            dialog: None,
            #[cfg(target_arch = "wasm32")]
            web: web::Web::default(),
        }
    }

    /// Shows `msg` over the bottom of the stage for a moment.
    fn notify(&mut self, msg: impl Into<String>) {
        self.toast = Some((msg.into(), self.clock + TOAST_S));
    }

    /// Say that something went wrong, in the status line and over the stage.
    fn alert(&mut self, msg: String) {
        self.status = msg.clone();
        if self.alerts.len() == ALERTS {
            self.alerts.remove(0);
        }
        self.alerts.push((msg, self.clock + ALERT_S));
    }

    /// The window's title: the movie's name, a dot while there are unsaved changes.
    fn window_title(&self) -> String {
        format!("{} — {}", self.title_text(), <Studio as App>::TITLE)
    }

    // ---- commands ----

    /// Runs a menu command (or a key's): those that show a system dialog need `tx`.
    fn command(&mut self, cmd: Cmd, tx: &mut mm_gui::rune::Tx) {
        match cmd {
            Cmd::Open => self.file_open(tx),
            Cmd::Save => self.file_save(tx),
            Cmd::SaveAs => self.file_save_as(tx),
            #[cfg(not(target_arch = "wasm32"))]
            Cmd::ContentPack => mm_gui::files::pick_folder(
                tx,
                "Add a content pack (a folder made by mmactor import)",
                mm_content::memory::is_content_file,
                |s: &mut Studio, r| s.add_content_pack(r),
            ),
            cmd => {
                self.run_cmd(cmd);
            }
        }
    }

    /// The commands that need no system dialog. Returns whether it ran.
    fn run_cmd(&mut self, cmd: Cmd) -> bool {
        match cmd {
            Cmd::New => {
                if self.guard(Pending::New) {
                    self.new_movie();
                }
            }
            Cmd::Undo => self.undo(),
            Cmd::Redo => self.redo(),
            Cmd::Cut => self.copy(true, false),
            Cmd::Copy => self.copy(false, false),
            Cmd::Paste => self.paste(),
            Cmd::Delete => self.delete_selection(),
            Cmd::ResetLayout => self.reset_layout(),
            Cmd::Shortcuts => self.toggle_dialog(Dialog::Shortcuts),
            #[cfg(target_arch = "wasm32")]
            // A sample chosen there asks about unsaved changes (`on_opened`).
            Cmd::Samples => self.toggle_dialog(Dialog::Samples),
            #[cfg(target_arch = "wasm32")]
            Cmd::Content => self.toggle_dialog(Dialog::Content),
            Cmd::Freeze => {
                let frozen = self.selected_frame().map(|a| a.frozen);
                if let Some(frozen) = frozen {
                    self.selected_op(|arid| ActorOp::Freeze {
                        arid,
                        frozen: !frozen,
                    });
                }
            }
            Cmd::ExitStage => self.selected_op(|arid| ActorOp::RemoveFromStage { arid }),
            Cmd::RecordHere => {
                if self.selected.is_some() {
                    self.set_tool(Tool::Record);
                }
            }
            Cmd::EditText => {
                if let Some(t) = self.selected_text {
                    self.begin_text_edit(t);
                }
            }
            Cmd::DuplicateScene(i) => {
                self.goto_scene(i);
                self.duplicate_scene();
            }
            Cmd::DeleteScene(i) => {
                self.goto_scene(i);
                self.delete_scene();
            }
            Cmd::MoveScene(i, d) => {
                self.goto_scene(i);
                self.move_scene(d);
            }
            Cmd::SoundVolume(i, d) => {
                if let Some(h) = self.sound_menu_target(i) {
                    self.here_volume(&h, d);
                }
                self.sound_menu = None;
            }
            Cmd::SoundDelete(i) => {
                if let Some(h) = self.sound_menu_target(i) {
                    self.here_delete(&h);
                }
                self.sound_menu = None;
            }
            Cmd::EndHere => {
                self.trim_end(self.cursor().frame);
            }
            Cmd::StartHere => {
                self.trim_start(self.cursor().frame);
            }
            Cmd::RemoveCamera(f) => {
                self.remove_camera(f);
            }
            _ => return false,
        }
        true
    }

    /// Sound `i` of the listener (the sounds at this frame).
    fn sound_here(&self, i: usize) -> Option<mm_edit::SoundHere> {
        self.sound.here.as_ref()?.1.get(i).cloned()
    }

    /// A sound's context menu opens on listener row `i`: playback stops, and the menu
    /// is bound to this scene, frame and sound.
    pub(crate) fn open_sound_menu(&mut self, i: usize, inspector: bool) {
        self.playing = false;
        let (Some(scene), Some(h)) = (self.cursor().scene, self.sound_here(i)) else {
            return;
        };
        self.sound_menu = Some((scene, self.cursor().frame, h));
        self.menu = Some(Menu::Sound(i, inspector));
    }

    /// The sound the open sound menu acts on: none once the cursor left its scene or
    /// frame, or that row is another sound.
    fn sound_menu_target(&self, i: usize) -> Option<mm_edit::SoundHere> {
        let (scene, frame, h) = self.sound_menu.as_ref()?;
        let c = self.cursor();
        (c.scene == Some(*scene) && c.frame == *frame && self.sound_here(i).as_ref() == Some(h))
            .then(|| h.clone())
    }

    /// Delete: the selected text box, else the selected actor.
    fn delete_selection(&mut self) {
        if self.selected_text.is_some() {
            self.delete_text();
        } else if self.selected.is_some() {
            self.delete_actor();
        } else {
            self.status = "Select an actor or a text box to delete it".into();
        }
    }

    /// Open…: a file dialog (asking first when there are unsaved changes).
    fn file_open(&mut self, tx: &mut mm_gui::rune::Tx) {
        if !self.guard(Pending::Open) {
            return;
        }
        Studio::pick_movie(tx, Studio::on_opened);
    }

    /// Don't Save, Open…: the dialog, the changes there are now given up.
    pub(crate) fn discard_and_open(&mut self, tx: &mut mm_gui::rune::Tx) {
        let agreed = self.state();
        Studio::pick_movie(tx, move |s, r| s.on_opened_agreed(&agreed, r));
    }

    fn pick_movie(tx: &mut mm_gui::rune::Tx, on: impl Fn(&mut Studio, OpenedResult) + 'static) {
        #[cfg(target_arch = "wasm32")]
        Studio::web_pick_open(tx, on);
        #[cfg(not(target_arch = "wasm32"))]
        mm_gui::files::pick_file(tx, open_request(), on);
    }

    /// Save: to the movie's file, or Save As… when it has none.
    fn file_save(&mut self, tx: &mut mm_gui::rune::Tx) {
        #[cfg(target_arch = "wasm32")]
        {
            let _ = tx;
            self.web_save();
        }
        #[cfg(not(target_arch = "wasm32"))]
        if self.project.path.is_some() {
            if self.save() {
                self.finish_pending();
            }
        } else {
            self.file_save_as(tx);
        }
    }

    fn file_save_as(&mut self, tx: &mut mm_gui::rune::Tx) {
        #[cfg(target_arch = "wasm32")]
        {
            let _ = tx;
            self.web_save_as();
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            if !self.commit_text() {
                return;
            }
            mm_gui::files::pick_save_path(tx, self.save_request(), |s: &mut Studio, r| {
                s.on_save_as(r)
            });
        }
    }

    // ---- the layout ----

    fn toggle_inspector(&mut self) {
        self.layout.inspector = !self.layout.inspector;
        self.remember();
    }

    fn set_library_w(&mut self, w: f32) {
        self.layout.library_w = prefs::Layout::clamp_w(w);
        self.remember();
    }

    fn set_inspector_w(&mut self, w: f32) {
        self.layout.inspector_w = prefs::Layout::clamp_w(w);
        self.remember();
    }

    /// Both panels shown at their usual widths.
    fn reset_layout(&mut self) {
        self.layout = prefs::Layout::default();
        self.lib_over = false;
        self.remember();
        self.status = "Layout reset".into();
    }

    /// The layout may have changed: what did is written (in a browser now, as storage is
    /// quick and a page can go at any moment; on the desktop a moment later, so a drag of
    /// a panel's edge is one write).
    fn remember(&mut self) {
        if !self.prefs_on {
            return;
        }
        let now = self.layout.prefs();
        if !self.prefs.note(&mut self.prefs_dirty, &now) {
            return;
        }
        if cfg!(target_arch = "wasm32") {
            self.save_prefs();
        } else {
            self.prefs_changed = Some(self.clock);
        }
    }

    /// Writes what changed. A failure is reported once; what failed is tried again with
    /// the next change.
    fn save_prefs(&mut self) {
        self.prefs_changed = None;
        if self.prefs_dirty.is_empty() {
            return;
        }
        match prefs::save(&self.prefs_dirty) {
            Ok(()) => self.prefs_dirty = prefs::Prefs::default(),
            Err(e) if !self.prefs_error_shown => {
                self.prefs_error_shown = true;
                self.status = format!("Layout not remembered: {e}");
            }
            Err(_) => {}
        }
    }

    /// Take over a (new) content library (without any movie's expansions).
    fn set_library(&mut self, lib: Arc<Library>) {
        self.own_lib = Some(lib);
        self.use_library();
    }

    /// Make the content the library plus the expansions the open movie carries (a
    /// `.vmm`'s, for that movie only). The previous movie's library, and with it its
    /// expansions, is dropped with the actor env and catalog made from it.
    fn use_library(&mut self) {
        let carried = self.project.vmm.as_ref().and_then(|v| v.content.clone());
        self.lib_note = None;
        let lib: Arc<Library> = match (&self.own_lib, carried) {
            // As the player does: with an installed v3DMM folder in the content, the
            // two are one product (the carried files first); `own_lib` is unchanged.
            (Some(own), Some(c)) => {
                let mut notes = Vec::new();
                let lib = mm_movie::vmm::with_carried(own, c, &mut notes);
                self.lib_note = notes.into_iter().next();
                Arc::new(lib)
            }
            (Some(own), None) => own.clone(),
            (None, _) => return,
        };
        self.env = ActorEnv::shared(lib.clone()).ok();
        // (With the sounds' lengths and the browsers' pictures.)
        self.catalog = Catalog::new(&lib);
        self.catalogs += 1;
        self.lib = Some(lib);
        self.forget_made();
    }

    /// The content or the movie is another one: everything made from them goes, in this
    /// one place. What is kept by generation (the sound's timeline too) is made again as
    /// for a changed document.
    fn forget_made(&mut self) {
        self.project.touched();
        // The sound lists, and maybe the sounds themselves, are others now.
        self.stop_sound_preview();
        self.sound.here = None;
        self.sound.here_doc = None;
        self.action.reset();
        self.preview = None;
        self.shown = None;
        self.presented = None;
        self.base = None;
        self.track = None;
        self.scratch = None;
        self.scratch_due = !matches!(self.gesture, tools::Gesture::None);
        self.timeline_cache.get_mut().clear();
        self.stale_all();
    }

    /// The movie's tag `tag` as the library names that content: with the sid the product
    /// has here that the movie's source list binds the tag's sid to. The browsers and
    /// the sounds' lengths go by these.
    fn library_tag(&self, tag: Tag) -> Tag {
        let Some(lib) = self.lib.as_deref() else {
            return tag;
        };
        let sources = self.project.doc().sources();
        let sources = sources.iter().map(|(sid, t)| (*sid, t.as_str()));
        let sources = mm_content::SourceOverlay::from_sources(lib, sources);
        // (The sid for the movie's own content, and one nothing has, stay.)
        match lib.product_in(tag.sid, Some(&sources)) {
            Some(p) if tag.sid != mm_core::SID_USE_CRF => Tag { sid: p.sid, ..tag },
            _ => tag,
        }
    }

    /// The picker's choice: open it, remember it.
    #[cfg(not(target_arch = "wasm32"))]
    fn use_content(&mut self, path: PathBuf) {
        match Library::open_path(&path) {
            Ok(lib) => {
                self.set_library(std::sync::Arc::new(lib));
                self.picker = None;
                self.status = match mm_content::locate::Settings::remember_content(&path) {
                    Ok(f) => format!(
                        "Content: {} (remembered in {}) · choose a set (left) to add a scene",
                        path.display(),
                        f.display()
                    ),
                    Err(e) => format!("Content: {} (not remembered: {e})", path.display()),
                };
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

    /// Add a content pack's folder to the library (`Library::add_files`): its actors and
    /// props join the browser; movies record its product (`TAGM::FMergeGstSource`).
    #[cfg(not(target_arch = "wasm32"))]
    fn add_content_pack(&mut self, r: mm_gui::files::FolderResult) {
        let files = match r {
            Ok(Some(files)) => files,
            Ok(None) => return,
            Err(e) => {
                self.status = format!("Content pack: {e}");
                return;
            }
        };
        // The content without the open movie's expansions: they stay that movie's.
        let Some(lib) = self.own_lib.clone() else {
            self.status = "Content pack: load the content first".into();
            return;
        };
        let name = files
            .first()
            .and_then(|(p, _)| p.split(['/', '\\']).next())
            .unwrap_or("folder")
            .to_string();
        let mut grown = Library::clone(&lib);
        let before = grown.templates().count();
        match grown.add_files(files) {
            Ok(0) => self.status = format!("Content pack {name}: nothing new"),
            Ok(_) => {
                let added = grown.templates().count().saturating_sub(before);
                self.set_library(Arc::new(grown));
                self.status = format!("Content pack {name}: {added} actors and props added");
            }
            Err(e) => self.status = format!("Content pack {name}: {e}"),
        }
    }

    fn cursor(&self) -> Cursor {
        self.project.editor.cursor()
    }

    fn scene_count(&self) -> usize {
        self.project.doc().scene_count()
    }

    /// The current scene's frames `(first, last)`.
    fn frames(&self) -> Option<(i32, i32)> {
        let s = self.cursor().scene?;
        let i = self.project.doc().scene_info(s).ok()?;
        Some((i.first_frame, i.last_frame))
    }

    /// Whether there are unsaved changes (typing not committed yet counts).
    fn modified(&self) -> bool {
        self.project.is_modified() || self.typing_pending()
    }

    /// The movie and its typing as they are now: what the user agrees to lose.
    fn state(&self) -> State {
        let typing = (self.typing_pending()).then(|| self.text_edit.text.clone());
        (self.project.generation, typing)
    }

    /// Whether there are unsaved changes, and others than in the state `then`.
    fn changed_since(&self, then: &State) -> bool {
        *then != self.state() && self.modified()
    }

    // ---- the document ----

    fn stale_all(&mut self) {
        for t in &mut self.thumbs {
            t.1 = true;
        }
    }

    /// The document changed: views refresh.
    fn changed(&mut self, effect: Effect) {
        self.project.touched();
        self.follow_change();
        self.text3d.editing = None;
        let n = self.scene_count();
        self.thumbs.resize_with(n, || (None, true));
        match effect {
            Effect::Scene(i) | Effect::Actor { scene: i, .. } => {
                if let Some(t) = self.thumbs.get_mut(i) {
                    t.1 = true;
                }
            }
            Effect::None | Effect::Movie => {}
            Effect::SceneList => self.stale_all(),
        }
        self.check_selection();
    }

    /// Run a command; failures go to the status line.
    fn run(&mut self, cmd: &mut dyn Command) -> Option<Effect> {
        self.commit_text();
        let label = cmd.label();
        match self.project.editor.run(cmd) {
            Ok(e) => {
                self.changed(e);
                self.status = label;
                Some(e)
            }
            Err(e) => {
                self.status = format!("{label}: {e}");
                None
            }
        }
    }

    /// Run an actor operation at the cursor; returns the arid it changed.
    fn actor_op(&mut self, op: ActorOp) -> Option<i32> {
        self.actor_op_at(op, self.cursor().frame)
    }

    /// [`Self::actor_op`] at another frame of the scene (the cursor goes there).
    fn actor_op_at(&mut self, op: ActorOp, frame: i32) -> Option<i32> {
        self.commit_text();
        let (Some(env), Some(scene)) = (self.env.as_ref(), self.cursor().scene) else {
            self.status = "Actors need the content library".into();
            return None;
        };
        let label = op.label();
        let mut cmd = ActorCommand::new(env, scene, frame, op);
        match self.project.editor.run(&mut cmd) {
            Ok(e) => {
                let arid = cmd.arid;
                self.changed(e);
                self.status = label.to_string();
                arid
            }
            Err(e) => {
                self.status = format!("{label}: {e}");
                None
            }
        }
    }

    /// Drop a mouse gesture in progress (its document state is going away).
    fn cancel_gesture(&mut self) {
        if !matches!(self.gesture, tools::Gesture::None) {
            self.gesture = tools::Gesture::None;
            self.scratch = None;
            self.scratch_due = false;
            self.overlay += 1;
        }
    }

    fn undo(&mut self) {
        if self.text3d_undo_typing() {
            return;
        }
        self.end_text_edit();
        self.cancel_gesture();
        self.end_drag = None;
        self.playing = false;
        let label = self.project.editor.undo_label().map(str::to_string);
        let before = self.scene_count();
        let boxes = self.box_count();
        if self.project.editor.undo() {
            self.history_step(label.as_deref(), before);
            self.boxes_moved(boxes);
            self.status = format!("Undid {}", label.unwrap_or_default());
        }
    }

    fn redo(&mut self) {
        self.end_text_edit();
        self.cancel_gesture();
        self.end_drag = None;
        self.playing = false;
        let label = self.project.editor.redo_label().map(str::to_string);
        let before = self.scene_count();
        let boxes = self.box_count();
        if self.project.editor.redo() {
            self.history_step(label.as_deref(), before);
            self.boxes_moved(boxes);
            self.status = format!("Redid {}", label.unwrap_or_default());
        }
    }

    /// An undo or redo of step `label` happened, from a movie of `before` scenes: views
    /// refresh. Only the scene the step changed needs its thumbnail again, unless the step
    /// changed the scene list.
    fn history_step(&mut self, label: Option<&str>, before: usize) {
        let list = matches!(
            label,
            Some("New Scene" | "Delete Scene" | "Duplicate Scene" | "Move Scene")
        ) || self.scene_count() != before;
        self.changed(match self.cursor().scene {
            Some(s) if !list => Effect::Scene(s),
            _ => Effect::SceneList,
        });
    }

    /// After a command, undo or redo: what names something in the scene goes with it, and is
    /// dropped if another scene is at the cursor now (which may have the same number, and
    /// actors with the same arids); an actor whose arid changed (a 3-D text) is followed.
    fn follow_change(&mut self) {
        let f = self.project.editor.follow().clone();
        let now = self.cursor().scene;
        self.finish.follow(&f);
        if f.to != f.from {
            self.placing = None;
            self.sound_menu = None;
        }
        if f.to.is_none() || f.to != now {
            self.drop_scene_local();
            return;
        }
        if self.editing.is_some() && self.editing_scene == f.from {
            self.editing_scene = now;
        }
        if let (Some(from), Some(to)) = (f.from, f.to)
            && from != to
        {
            // The scene has another number: the action chosen for its actor, and clicked
            // points waiting for Finish, are in it all the same.
            self.action.follow_scene(from, to);
            if let Some(p) = self.points.as_mut().filter(|p| p.scene == from) {
                p.scene = to;
            }
        }
        if let Some((scene, from, to)) = f.arid
            && Some(scene) == now
        {
            self.follow_actor(from, to);
        }
    }

    /// Forget everything that names something in the scene at the cursor: it is another
    /// scene now.
    fn drop_scene_local(&mut self) {
        self.selected = None;
        self.selected_text = None;
        self.editing = None;
        self.points = None;
        self.placing = None;
        self.end_drag = None;
        self.sound_menu = None;
        self.costume_set = (None, 0);
        self.action.forget_actor();
        self.cancel_gesture();
    }

    /// Drop a selection that no longer names an actor of the current scene.
    fn check_selection(&mut self) {
        if self
            .placing
            .is_some_and(|(a, _, _)| Some(a) != self.selected)
        {
            self.placing = None;
        }
        if let Some(arid) = self.selected
            && !self.scene_arids().contains(&arid)
        {
            self.selected = None;
        }
        // Clicked points of an actor, or from a frame, the scene has no more.
        if let Some(p) = &self.points
            && (!self.scene_arids().contains(&p.arid)
                || self
                    .frames()
                    .is_none_or(|(a, b)| p.frame < a || p.frame > b))
        {
            self.points = None;
        }
        if self.editing.is_some() && self.editing_scene != self.cursor().scene {
            self.editing = None;
            self.selected_text = None;
        }
        if let Some(t) = self.selected_text {
            let n = self
                .cursor()
                .scene
                .and_then(|s| self.project.doc().scene(s).map(|d| d.tboxes.len()));
            // A stored (unopened) scene was not edited: its boxes are as listed.
            if n.is_some_and(|n| t >= n) || self.cursor().scene.is_none() {
                self.selected_text = None;
                self.editing = None;
            }
        }
        self.overlay += 1;
    }

    fn scene_arids(&self) -> Vec<i32> {
        match self.cursor().scene {
            Some(s) => self.project.doc().scene_arids(s).unwrap_or_default(),
            None => Vec::new(),
        }
    }

    fn replace_project(&mut self, p: Project) {
        // Everything made for the old movie goes (its generations are never reused).
        let carried = |p: &Project| p.vmm.as_ref().is_some_and(|v| v.content.is_some());
        let relib = carried(&self.project) || carried(&p);
        self.project = p;
        self.sound_warning = Default::default();
        // Sounds still waiting were for the old movie: what asks about its changes took them
        // in first (`finish_imports`), so that these were given up with it.
        self.sound.drop_imports();
        self.gesture = tools::Gesture::None;
        self.end_drag = None;
        self.trimming = None;
        self.finish = Default::default();
        self.guide = self.scene_count() == 0;
        self.scenes_open = false;
        if relib {
            self.use_library();
        } else {
            self.forget_made();
        }
        self.selected = None;
        self.selected_text = None;
        self.editing = None;
        self.points = None;
        self.playing = false;
        self.tool = Tool::Select;
        self.panel = Panel::Inspector;
        self.lib_over = false;
        self.bg_choice = None;
        self.lib_tab = if self.scene_count() == 0 {
            LibTab::Backgrounds
        } else {
            LibTab::Actors
        };
        self.thumbs = (0..self.scene_count()).map(|_| (None, true)).collect();
        #[cfg(target_arch = "wasm32")]
        self.web.replaced();
    }

    fn new_movie(&mut self) {
        match Project::new_movie() {
            Ok(p) => {
                self.replace_project(p);
                self.status = "New movie: choose a set (left) to add a scene".into();
            }
            Err(e) => self.status = e,
        }
    }

    /// Open a movie's bytes (in a browser one frame after the status line says so).
    fn open_bytes(&mut self, name: String, path: Option<PathBuf>, bytes: Vec<u8>) {
        #[cfg(target_arch = "wasm32")]
        self.web_open_bytes(name, path, bytes);
        #[cfg(not(target_arch = "wasm32"))]
        self.open_bytes_now(name, path, bytes);
    }

    fn open_bytes_now(&mut self, name: String, path: Option<PathBuf>, bytes: Vec<u8>) {
        match Project::open(name.clone(), path, bytes) {
            Ok(p) => {
                let notes = p.vmm.as_ref().map(|v| v.info.notes()).unwrap_or_default();
                let carried = p.vmm.as_ref().map(|v| v.info.carried());
                self.replace_project(p);
                self.status = format!("Opened {name}: {} scenes", self.scene_count());
                if let Some(n) = carried {
                    self.status +=
                        &format!(" · v3DMM: {n} expansions, kept when it is saved (as a .vmm)");
                }
                if let Some(n) = notes.first() {
                    self.status += &format!(" · {n}");
                }
                if let Some(n) = &self.lib_note {
                    self.status += &format!(" · {n}");
                }
            }
            Err(e) => self.status = e,
        }
    }

    /// The toolbar's Open… dialog answered. Edits made while it was open are asked about
    /// first: the file waits for the answer.
    fn on_opened(&mut self, r: OpenedResult) {
        self.finish_imports();
        match r {
            Ok(Some(f)) if self.modified() => {
                self.waiting_open = Some(f);
                self.prompt = Some(Pending::Open);
            }
            r => self.on_opened_confirmed(r),
        }
    }

    /// A file dropped on the window: a movie opens (asking about unsaved changes first),
    /// a sound joins the movie's sounds, a zip of a content pack joins the library.
    pub(crate) fn dropped(&mut self, name: String, path: Option<PathBuf>, bytes: Vec<u8>) {
        self.dropped_for(self.sound_for(), name, path, bytes);
    }

    /// [`Self::dropped`], a sound being for `to`, as it was when it was dropped.
    pub(crate) fn dropped_for(
        &mut self,
        to: sound_panel::SoundFor,
        name: String,
        path: Option<PathBuf>,
        bytes: Vec<u8>,
    ) {
        match drop_kind(&name) {
            Some(DropKind::Movie) => {
                // Not the file a pending Open… picked: its save-in-place handle is dropped.
                #[cfg(target_arch = "wasm32")]
                self.web.drop_picked();
                self.dialog = None;
                self.on_opened(Ok(Some(mm_gui::files::OpenedFile { name, path, bytes })))
            }
            Some(DropKind::Sound) => {
                if to.project == self.project.id && self.cursor().scene.is_none() {
                    self.status = format!("{name}: add a scene first, then drop the sound");
                } else {
                    self.import_soon(to, name, bytes, true);
                }
            }
            Some(DropKind::Pack) => {
                #[cfg(target_arch = "wasm32")]
                {
                    let f = mm_gui::files::OpenedFile { name, path, bytes };
                    let get: fn(&mut Studio) -> &mut mm_web::Content = |s| &mut s.web.content;
                    // A pack joins loaded content; without content, the zip is the content.
                    if self.own_lib.is_some() {
                        self.web.content.open_pack_zip(get, Ok(Some(f)));
                    } else {
                        self.web.content.open_zip(get, Ok(Some(f)));
                    }
                }
                #[cfg(not(target_arch = "wasm32"))]
                {
                    let _ = path;
                    let files = mm_content::archive::ZipFiles::new(
                        bytes,
                        mm_content::memory::is_content_file,
                    )
                    .and_then(|z| z.read_all())
                    .map_err(|e| format!("{name}: {e}"));
                    self.add_content_pack(files.map(Some));
                }
            }
            None => {
                self.status = format!(
                    "{name}: drop a movie (.3mm, .vmm), a sound (.wav, .mp3, .mid) or a content \
                     pack (.zip)"
                )
            }
        }
    }

    /// A file dropped on the window (not in a browser): read, then [`Self::dropped`].
    #[cfg(not(target_arch = "wasm32"))]
    fn dropped_path(&mut self, p: &std::path::Path) {
        let name = p.file_name().map_or_else(
            || p.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
        let Some(kind) = drop_kind(&name) else {
            return self.dropped(name, None, Vec::new());
        };
        // As much as an open of that kind takes (a pack zip: the archive limit).
        let max = match kind {
            DropKind::Movie | DropKind::Sound => project::MAX_MOVIE_BYTES,
            DropKind::Pack => mm_content::archive::NATIVE_LIMITS.archive_bytes,
        };
        match read_bounded(p, max) {
            Ok(bytes) => self.dropped(name, Some(p.to_path_buf()), bytes),
            Err(e) => self.status = format!("{name}: {e}"),
        }
    }

    /// The file chosen after giving up the changes there were in the state `agreed`: those
    /// made while the dialog was up or the file was read are asked about.
    fn on_opened_agreed(&mut self, agreed: &State, r: OpenedResult) {
        self.finish_imports();
        if matches!(r, Ok(Some(_))) && self.changed_since(agreed) {
            self.on_opened(r);
        } else {
            self.on_opened_confirmed(r);
        }
    }

    /// Open a file, the unsaved changes having been saved or dropped.
    fn on_opened_confirmed(&mut self, r: OpenedResult) {
        self.prompt = None;
        self.waiting_open = None;
        match r {
            Ok(Some(f)) => self.open_bytes(f.name, f.path, f.bytes),
            Ok(None) => {}
            Err(e) => self.status = format!("Open: {e}"),
        }
    }

    /// Save to the movie's file. Returns whether it saved (in a browser the save finishes
    /// later, so this is false).
    fn save(&mut self) -> bool {
        if !self.commit_text() {
            return false;
        }
        self.finish_imports();
        #[cfg(target_arch = "wasm32")]
        {
            self.web_save();
            false
        }
        #[cfg(not(target_arch = "wasm32"))]
        match self.project.path.clone() {
            Some(p) => self.save_to(p),
            None => {
                self.status = "Save As… to choose where the movie goes".into();
                false
            }
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn save_to(&mut self, path: PathBuf) -> bool {
        self.finish_imports();
        if !self.commit_text() {
            return false;
        }
        // A movie carrying v3DMM expansions is a .vmm: under another name the file would
        // be one 3D Movie Maker can't read.
        let path = if self.project.extension() == "vmm" {
            let p = vmm_path(&path);
            if p != path && p.exists() {
                self.status = format!(
                    "{}: the movie carries v3DMM expansions, so it saves as a .vmm, and {} \
                     already exists: choose it in Save As… to replace it",
                    path.display(),
                    p.display()
                );
                return false;
            }
            p
        } else {
            path
        };
        match self.project.save_to(&path, self.lib.as_deref()) {
            Ok(notes) => {
                self.status = format!("Saved {}", path.display());
                self.notify(format!("Saved {}", self.project.name));
                if let Some(n) = notes.first() {
                    self.status += &format!(" (thumbnail kept: {n})");
                }
                true
            }
            Err(e) => {
                self.status = e;
                false
            }
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn on_save_as(&mut self, r: FileResult) {
        match r {
            Ok(Some(p)) => match save_as_path(p, self.project.extension()) {
                Ok(p) => {
                    if self.save_to(p) {
                        self.finish_pending();
                    }
                }
                Err(e) => self.status = e,
            },
            Ok(None) => {}
            Err(e) => self.status = format!("Save As: {e}"),
        }
    }

    /// Ask first when there are unsaved changes.
    fn guard(&mut self, what: Pending) -> bool {
        // Typing becomes an edit first; if it can't be stored, nothing happens yet.
        if !self.commit_text() {
            return false;
        }
        self.finish_imports();
        if self.modified() {
            self.prompt = Some(what);
            false
        } else {
            true
        }
    }

    /// The unsaved changes were saved or dropped: do what waited.
    fn finish_pending(&mut self) {
        #[cfg(target_arch = "wasm32")]
        if self.prompt == Some(Pending::Open) && self.waiting_open.is_some() && self.web_writing() {
            // Maybe to the very file: it opens once that is done.
            self.status = "Busy saving: try again in a moment".into();
            return;
        }
        match self.prompt.take() {
            Some(Pending::New) => self.new_movie(),
            Some(Pending::Quit) => self.quit = true,
            // A file chosen while there were changes opens now; otherwise Open… shows its
            // dialog from the prompt's own button.
            Some(Pending::Open) => {
                if let Some(f) = self.waiting_open.take() {
                    // The file may have been written since it was read, by this very movie's
                    // save, say: what it holds now opens.
                    #[cfg(not(target_arch = "wasm32"))]
                    let f = match &f.path {
                        Some(p) => match project::read_movie(p) {
                            Ok(bytes) => mm_gui::files::OpenedFile { bytes, ..f },
                            Err(e) => {
                                self.status = e;
                                return;
                            }
                        },
                        None => f,
                    };
                    #[cfg(target_arch = "wasm32")]
                    {
                        self.web.waited = true;
                    }
                    self.open_bytes(f.name, f.path, f.bytes);
                }
            }
            #[cfg(target_arch = "wasm32")]
            Some(Pending::Restore) => self.restore_now(),
            None => {}
        }
    }

    /// The unsaved-changes prompt was cancelled: nothing waits any more (a file chosen in
    /// Open… is dropped, and with it the right to save to it).
    fn cancel_pending(&mut self) {
        self.prompt = None;
        self.waiting_open = None;
        #[cfg(target_arch = "wasm32")]
        self.web.drop_picked();
    }

    // ---- navigation ----

    fn goto(&mut self, scene: usize, frame: i32) {
        if scene >= self.scene_count() {
            return;
        }
        let frame = match self.project.doc().scene_info(scene) {
            Ok(i) => frame.clamp(i.first_frame, i.last_frame),
            Err(_) => frame,
        };
        if self.cursor().scene != Some(scene) {
            self.end_text_edit();
            self.selected = None;
            self.selected_text = None;
            self.points = None;
            self.end_drag = None;
        } else if self.cursor().frame != frame {
            self.end_text_edit();
        }
        self.project.editor.set_cursor(Cursor {
            scene: Some(scene),
            frame,
        });
    }

    fn goto_scene(&mut self, scene: usize) {
        self.playing = false;
        if let Ok(i) = self.project.doc().scene_info(scene) {
            self.goto(scene, i.first_frame);
        }
    }

    fn step_scene(&mut self, d: isize) {
        let n = self.scene_count() as isize;
        if let Some(s) = self.cursor().scene {
            self.goto_scene((s as isize + d).clamp(0, (n - 1).max(0)) as usize);
        }
    }

    fn step_frame(&mut self, d: i32) {
        self.playing = false;
        if let Some(s) = self.cursor().scene {
            let f = self.cursor().frame + d;
            self.goto(s, f);
        }
    }

    /// The scene's first frame.
    fn goto_first_frame(&mut self) {
        if let (Some(s), Some((a, _))) = (self.cursor().scene, self.frames()) {
            self.playing = false;
            self.goto(s, a);
        }
    }

    /// The scene's last frame.
    fn goto_last_frame(&mut self) {
        if let (Some(s), Some((_, b))) = (self.cursor().scene, self.frames()) {
            self.playing = false;
            self.goto(s, b);
        }
    }

    /// Where the cursor is, for the transport bar: "Frame 37/120 · Scene 2/5", the frame
    /// counted from the scene's first (and before the scene: a narrow window cuts the end).
    /// While recording it is how far the recording is.
    fn position_text(&self) -> String {
        if let (Some(w), Some((a, b))) = (self.recording(), self.frames()) {
            return format!(
                "Frame {}/{}",
                w.end - a + 1,
                scene_time::length_shown((a, b), w.end)
            );
        }
        match (self.cursor().scene, self.frames()) {
            (Some(i), Some((a, b))) => format!(
                "Frame {}/{} · Scene {}/{}",
                self.cursor().frame - a + 1,
                b - a + 1,
                i + 1,
                self.scene_count()
            ),
            _ => "No scenes yet".into(),
        }
    }

    fn set_frame(&mut self, f: i32) {
        self.playing = false;
        if let Some(s) = self.cursor().scene {
            self.goto(s, f);
        }
    }

    fn toggle_play(&mut self) {
        if self.playing {
            self.playing = false;
            return;
        }
        self.end_text_edit();
        self.end_drag = None;
        self.trimming = None;
        self.refresh_shown();
        if self.cursor().scene.is_some()
            && let Some(movie) = self.preview.as_ref().map(|p| p.movie.clone())
        {
            // A sound playing on its own gives way to the movie.
            self.stop_sound_preview();
            self.playing = true;
            self.next_at = 0.0;
            self.audio.start(&movie, self.project.generation);
            let t = self.shown.as_ref().map_or(0.0, |s| s.state.time_ms);
            self.play_pos = (t, self.clock);
        }
    }

    // ---- scenes ----

    fn add_scene(&mut self, bkgd: Tag, camera: i32) {
        let Some(lib) = self.lib.clone() else {
            self.status = "Scenes need the content library".into();
            return;
        };
        let lib = &*lib;
        let background = match BackgroundInfo::from_library(lib, bkgd) {
            Ok(b) => b,
            Err(e) => {
                self.status = format!("Background: {e}");
                return;
            }
        };
        let at = self.cursor().scene.map_or(self.scene_count(), |s| s + 1);
        if self
            .run(&mut SceneCommand::Add {
                at,
                background,
                camera,
            })
            .is_some()
        {
            self.selected = None;
            self.panel = Panel::Inspector;
            self.bg_choice = None;
            // Next, someone to put in it.
            self.lib_tab = LibTab::Actors;
            self.lib_over = false;
        }
    }

    fn replace_background(&mut self, bkgd: Tag) {
        let (Some(lib), Some(scene)) = (self.lib.clone(), self.cursor().scene) else {
            return;
        };
        let lib = &*lib;
        match BackgroundInfo::from_library(lib, bkgd) {
            Ok(background) => {
                let frame = self.cursor().frame;
                self.run(&mut SceneCommand::SetBackground {
                    scene,
                    background,
                    frame,
                });
                self.panel = Panel::Inspector;
                self.lib_over = false;
            }
            Err(e) => self.status = format!("Background: {e}"),
        }
    }

    fn delete_scene(&mut self) {
        if let Some(scene) = self.cursor().scene {
            // Typing in the scene is kept (committed) first.
            self.end_text_edit();
            self.run(&mut SceneCommand::Remove { scene });
        }
    }

    fn duplicate_scene(&mut self) {
        if let Some(scene) = self.cursor().scene {
            self.run(&mut SceneCommand::Duplicate {
                scene,
                at: scene + 1,
            });
        }
    }

    fn move_scene(&mut self, d: isize) {
        if let Some(from) = self.cursor().scene {
            let to = from as isize + d;
            if to >= 0 && (to as usize) < self.scene_count() {
                self.run(&mut SceneCommand::Move {
                    from,
                    to: to as usize,
                });
            }
        }
    }

    fn cycle_transition(&mut self) {
        let Some(scene) = self.cursor().scene else {
            return;
        };
        let cur = self
            .project
            .doc()
            .scene_info(scene)
            .map_or(Transition::Dissolve, |i| i.transition);
        let order = [
            Transition::Cut,
            Transition::FadeToBlack,
            Transition::FadeToWhite,
            Transition::Dissolve,
        ];
        let i = order.iter().position(|t| *t == cur).map_or(0, |i| i + 1);
        self.run(&mut SceneCommand::Transition {
            scene,
            transition: order[i % order.len()],
        });
    }

    /// The background of the current scene, as the library names it.
    fn scene_background(&self) -> Option<Tag> {
        let s = self.cursor().scene?;
        let tag = self.project.doc().scene_background(s).ok().flatten()?;
        Some(self.library_tag(tag))
    }

    fn camera_count(&self, bkgd: &Tag) -> usize {
        self.lib
            .as_deref()
            .and_then(|l| BackgroundInfo::from_library(l, *bkgd).ok())
            .map_or(0, |b| b.cameras)
    }

    // ---- actors ----

    /// Select actor `arid` (not a text box).
    fn select_actor(&mut self, arid: i32) {
        self.end_text_edit();
        if self.selected != Some(arid) {
            self.points = None;
        }
        self.selected = Some(arid);
        self.selected_text = None;
        self.panel = Panel::Inspector;
        self.overlay += 1;
    }

    fn choose_template(&mut self, tag: Tag) {
        self.set_tool(Tool::Place(Placing::Template(tag)));
        let name = self
            .catalog
            .templates
            .iter()
            .find(|t| t.tag == tag)
            .map_or_else(String::new, |t| t.name.clone());
        self.status = format!("Click the floor to place {name} (Esc cancels)");
    }

    /// Bring an actor of the cast (roll call) into this scene: click the floor next.
    fn choose_cast(&mut self, arid: i32) {
        self.set_tool(Tool::Place(Placing::Cast(arid)));
        self.status = format!(
            "Click the floor to bring in {} (Esc cancels)",
            self.actor_name(arid)
        );
    }

    /// Add the chosen template or cast member at `place`.
    fn place(&mut self, what: Placing, place: Place) -> Option<i32> {
        let arid = self.actor_op(match what {
            Placing::Template(template) => ActorOp::Add { template, place },
            Placing::Cast(arid) => ActorOp::AddFromRollCall { arid, place },
            Placing::Text3d => ActorOp::AddText {
                text: self.new_text_template()?,
                material: None,
                place,
            },
        })?;
        self.last_place = Some(place);
        self.selected = Some(arid);
        self.selected_text = None;
        self.tool = Tool::Select;
        self.panel = Panel::Inspector;
        self.lib_over = false;
        Some(arid)
    }

    /// Place at the camera's next placement point (`BKGD::GetActorPlacePoint`).
    fn place_at_point(&mut self) {
        let Tool::Place(tag) = self.tool else {
            self.status = "Choose an actor or prop first".into();
            return;
        };
        let i = self.place_point;
        let r = self.place(tag, Place::Point(i));
        if r.is_none() && i > 0 {
            self.place_point = 0;
            self.place(tag, Place::Point(0));
        }
        self.place_point += 1;
    }

    /// The camera and depth buffer of the shown picture.
    fn shown_camera(
        &mut self,
    ) -> Option<(mm_render::Camera, Option<std::sync::Arc<mm_image::Zbmp>>)> {
        let sh = self.shown.as_ref()?;
        let (scene, camera) = (sh.scene, sh.state.camera);
        let p = self.preview.as_mut()?;
        let cam = p.camera(scene, camera)?;
        Some((cam, p.depth(scene, camera)))
    }

    fn actor_name(&self, arid: i32) -> String {
        self.project
            .doc()
            .roll_call_entry(arid)
            .map_or_else(|| format!("actor {arid}"), |e| e.name.clone())
    }

    fn selected_op(&mut self, f: impl FnOnce(i32) -> ActorOp) {
        if let Some(arid) = self.selected {
            self.actor_op(f(arid));
        }
    }

    fn set_costume(&mut self, cmid: i32) {
        self.selected_op(|arid| ActorOp::Costume {
            arid,
            costume: Costume::Custom(cmid),
        });
    }

    /// Turn the selected actor from here on.
    fn rotate(&mut self, x: f64, y: f64) {
        let by = [degrees(x), degrees(y), 0];
        if let Some(op) = self.rotation(by) {
            self.actor_op(op);
        }
    }

    /// Lean the selected actor forward.
    fn tilt(&mut self) {
        self.rotate(30.0, 0.0);
    }

    fn resize(&mut self, factor: f64) {
        self.selected_op(|arid| ActorOp::Size {
            arid,
            factor: fixed(factor),
        });
    }

    /// `MVIE::FSquashStretchActr` (more than 1 squashes).
    fn squash(&mut self, brs: f64) {
        self.selected_op(|arid| transform::squash_op(arid, brs));
    }

    /// A generic material on the costume tools' body part set.
    fn set_material(&mut self, material: Tag) {
        let set = self.costume_set_here() as i32;
        self.selected_op(|arid| ActorOp::Costume {
            arid,
            costume: Costume::Generic { set, material },
        });
    }

    /// The body part set the costume tools change, for the selected actor: the one
    /// chosen for it, kept to its template's sets (the first for another actor).
    fn costume_set_here(&self) -> usize {
        if self.costume_set.0 != self.selected {
            return 0;
        }
        let sets = self
            .selected_frame()
            .map_or(1, |a| a.body.template.costumes.len().max(1));
        self.costume_set.1.min(sets - 1)
    }

    fn delete_actor(&mut self) {
        self.selected_op(|arid| ActorOp::Delete { arid });
        self.check_selection();
    }

    /// The selected actor as shown at the current frame.
    fn selected_frame(&self) -> Option<&mm_movie::ActorFrame> {
        let arid = self.selected?;
        self.shown
            .as_ref()?
            .state
            .actors
            .iter()
            .find(|a| a.arid == arid)
    }

    // ---- the stage and thumbnails ----

    /// Make the preview current. Returns whether it changed.
    fn refresh_preview(&mut self) -> bool {
        let generation = self.project.generation;
        if self
            .preview
            .as_ref()
            .is_some_and(|p| p.generation == generation)
        {
            return false;
        }
        let Some(lib) = self.lib.clone() else {
            return false;
        };
        let lib = &*lib;
        if self.scene_count() == 0 {
            self.preview = None;
            self.shown = None;
            return true;
        }
        match Preview::build(lib, self.project.doc(), generation, self.preview.as_ref()) {
            Ok(p) => {
                self.preview = Some(p);
                self.preview_error.clear();
            }
            Err(e) => {
                self.preview = None;
                self.preview_error = e;
            }
        }
        true
    }

    /// The picture at the cursor. Returns whether it changed.
    fn refresh_shown(&mut self) -> bool {
        self.refresh_preview();
        let generation = self.project.generation;
        let c = self.cursor();
        let Some(scene) = c.scene else {
            let had = self.shown.take().is_some();
            return had;
        };
        if self
            .shown
            .as_ref()
            .is_some_and(|s| (s.generation, s.scene, s.frame) == (generation, scene, c.frame))
        {
            return false;
        }
        let Some(p) = self.preview.as_mut() else {
            return false;
        };
        self.shown = p.frame(scene, c.frame).map(|state| Shown {
            generation,
            scene,
            frame: c.frame,
            state,
        });
        true
    }

    /// The selected actor's track for the stage, made again when it changed.
    fn refresh_track(&mut self) {
        let (Some(arid), Some(scene)) = (self.selected, self.cursor().scene) else {
            self.track = None;
            return;
        };
        let key = (self.project.generation, scene, arid);
        if self.track.as_ref().is_some_and(|t| t.0 == key) {
            return;
        }
        let first = self
            .project
            .doc()
            .scene_info(scene)
            .map_or(1, |i| i.first_frame);
        let t = self
            .preview
            .as_ref()
            .filter(|p| p.generation == key.0)
            .map(|p| p.track(scene, first, arid));
        self.track = t.map(|t| (key, t));
    }

    /// Present the picture at the cursor if it differs from what is on screen: the frame
    /// (or a gesture's live picture) with the tools' marks over it.
    fn present(&mut self) -> bool {
        let mut changed = self.refresh_shown();
        changed |= self.follow_finish();
        self.drop_stale_transform();
        let Some(sh) = self.shown.as_ref() else {
            return changed;
        };
        let key = (
            sh.generation,
            sh.scene,
            sh.frame,
            self.overlay,
            self.selected,
            self.selected_text,
            // (The transform tools' handles come back when it stops.)
            self.playing && self.transform_kind().is_some(),
        );
        if self.presented == Some(key) {
            return changed;
        }
        let (scene, base_key) = (sh.scene, (sh.generation, sh.scene, sh.frame));
        self.refresh_track();
        let posed = match (&self.gesture, self.preview.as_mut()) {
            (tools::Gesture::Transform(d), Some(p)) => d.pose.as_ref().map(|s| p.render(s)),
            _ => None,
        };
        let mut img = match (posed, self.scratch.as_mut()) {
            (Some(img), _) => img,
            (None, Some(sc)) => sc.preview.render(&sc.state),
            (None, None) => {
                let (Some(sh), Some(p)) = (self.shown.as_ref(), self.preview.as_mut()) else {
                    return changed;
                };
                if self.base.as_ref().is_none_or(|b| b.0 != base_key) {
                    let img = p.render(&sh.state);
                    self.base = Some((base_key, img));
                }
                match self.base.as_ref() {
                    Some(b) => b.1.clone(),
                    None => return changed,
                }
            }
        };
        if let Some(e) = self.preview.as_mut().and_then(|p| p.take_errors().pop()) {
            self.preview_error = e;
        }
        self.gizmo = None;
        if let Some(cam) = (self.preview.as_ref().zip(self.shown.as_ref()))
            .and_then(|(p, sh)| p.camera(scene, sh.state.camera))
        {
            self.refresh_gizmo(&cam);
        }
        let posed = self.transform_pose();
        let state = match (posed, &self.scratch, &self.shown) {
            (Some(p), ..) => p,
            (None, Some(sc), _) => &sc.state,
            (None, None, Some(sh)) => &sh.state,
            (None, None, None) => return changed,
        };
        let mut tags = Vec::new();
        if let Some(cam) = self
            .preview
            .as_ref()
            .and_then(|p| p.camera(scene, state.camera))
        {
            if let Some(arid) = self.selected
                // (The transform tools' handles say which it is.)
                && self.transform_kind().is_none()
                && let Some(b) = SelectBox::of(state, arid)
            {
                b.draw(&mut img, &cam);
            }
            let track = self
                .track
                .as_ref()
                .filter(|t| self.scratch.is_none() && t.0.1 == scene)
                .map(|t| t.1.as_slice());
            self.draw_overlays(&mut img, &cam, state, track);
            tags = self.name_tags(state, &cam);
        }
        if self.fb.try_resize(img.width, img.height).is_err() {
            return changed;
        }
        self.tags = tags;
        self.fb.rgba_mut().copy_from_slice(&img.rgba);
        self.presented = Some(key);
        self.view.present(&mut self.fb);
        true
    }

    /// Make at most one stale scene thumbnail. Returns whether one was made.
    fn refresh_thumbs(&mut self) -> bool {
        let n = self.scene_count();
        self.thumbs.resize_with(n, || (None, true));
        let Some(i) = self.thumbs.iter().position(|t| t.1) else {
            return false;
        };
        self.thumbs[i] = (self.make_thumb(i), false);
        true
    }

    fn make_thumb(&mut self, i: usize) -> Option<Image> {
        let doc = self.project.doc();
        let rendered = doc.scene(i).is_none_or(|s| s.is_dirty())
            || matches!(
                doc.scene(i).map(|s| &s.thumbnail),
                Some(mm_edit::Thumb::None)
            );
        let stored = match doc.scene(i).map(|s| &s.thumbnail) {
            Some(mm_edit::Thumb::Fresh(b)) => Some(b.clone()),
            _ => doc
                .scene_info(i)
                .ok()
                .and_then(|s| s.thumbnail)
                .and_then(|id| doc.chunks().data(id).ok().map(|d| d.into_owned())),
        };
        let pal = mm_image::Palette::studio();
        let from_mbmp = |data: &[u8]| {
            let img = mm_image::Mbmp::parse(data)
                .ok()?
                .to_image()
                .to_rgba_image(&pal);
            Image::from_rgba(img.width, img.height, img.rgba)
        };
        let clean_stored = doc.scene(i).is_none_or(|s| !s.is_dirty());
        if clean_stored && let Some(img) = stored.as_deref().and_then(from_mbmp) {
            return Some(img);
        }
        if !rendered && stored.is_none() {
            return None;
        }
        // A changed (or new) scene: its first frame reduced as `_UpdateThumbnail` does.
        self.refresh_preview();
        let first = self.project.doc().scene_info(i).ok()?.first_frame;
        let p = self.preview.as_mut()?;
        let f = p.frame(i, first)?;
        let stage = p.render(&f);
        p.take_errors();
        // The stage picture was posed by the player the cursor uses: show it again.
        self.shown = None;
        let reduced = mm_edit::thumb::reduce(&stage).to_rgba_image(&pal);
        Image::from_rgba(reduced.width, reduced.height, reduced.rgba)
    }

    /// While playing, an edit changes the sound too (from the new preview).
    fn follow_sound(&mut self) {
        if !self.playing {
            return;
        }
        let generation = self.project.generation;
        if let Some(p) = self.preview.as_ref().filter(|p| p.generation == generation)
            && self.audio.generation().is_some_and(|g| g != generation)
        {
            let movie = p.movie.clone();
            self.audio.follow(&movie, generation);
        }
    }

    /// The sound at clock `now`: it follows the picture while the movie plays, the list of
    /// the sounds at this frame is kept, and a sound playing on its own goes on, ends, or
    /// stops with its row. Returns whether what is shown changed.
    fn sound_tick(&mut self, now: f64) -> bool {
        let (at, since) = self.play_pos;
        if self.playing {
            self.audio
                .update(at + (now - since).max(0.0) * 1000.0, true);
        } else {
            self.audio.update(at, false);
        }
        let mut changed = false;
        if (self.library_shows(LibTab::Sounds) || self.inspector_shows_sounds())
            && !self.playing
            && matches!(self.gesture, tools::Gesture::None)
        {
            changed |= self.refresh_sounds_here();
        }
        self.preview_tick(now) || changed
    }

    /// Play on: show the next picture when it is due.
    fn play_tick(&mut self, now: f64) -> bool {
        if !self.playing {
            return false;
        }
        if now < self.next_at {
            return false;
        }
        self.refresh_shown();
        let generation = self.project.generation;
        let next = self.preview.as_mut().and_then(Preview::next_frame);
        let Some(f) = next else {
            self.playing = false;
            return true;
        };
        let wait = f.duration_ms().max(1.0) / 1000.0;
        self.next_at = if self.next_at == 0.0 {
            now + wait
        } else {
            (self.next_at + wait).max(now)
        };
        if self.cursor().scene != Some(f.scene) {
            self.selected = None;
            self.selected_text = None;
            self.points = None;
            self.end_drag = None;
        }
        self.play_pos = (f.time_ms, now);
        self.project.editor.set_cursor(Cursor {
            scene: Some(f.scene),
            frame: f.frame,
        });
        self.shown = Some(Shown {
            generation,
            scene: f.scene,
            frame: f.frame,
            state: f,
        });
        true
    }

    fn info(&self) -> String {
        let c = self.cursor();
        let mut s = match (c.scene, self.frames()) {
            (Some(i), Some((a, b))) => format!(
                "scene {}/{} · frame {} (1–{}) · {} actors",
                i + 1,
                self.scene_count(),
                self.frame_shown() - a + 1,
                scene_time::length_shown((a, b), self.recording().map_or(b, |w| w.end)),
                self.scene_arids().len()
            ),
            _ => "no scenes".into(),
        };
        if let Some(a) = self.selected {
            s += &format!(" · {}", self.actor_name(a));
        }
        if self.modified() {
            s += " · unsaved";
        }
        s
    }
}

impl App for Studio {
    const TITLE: &'static str = "3DMM movie editor";
    const SIZE: (f32, f32) = (1400.0, 860.0);
    const MIN_SIZE: (f32, f32) = (900.0, 600.0);
    const APP_ID: &'static str = "3dmm-rs.movie-editor";

    fn init() -> Self {
        let args = parse_args(mm_gui::rune::extra_args());
        let (lib, mut status) = match load_library(&args.content) {
            Ok(l) => (
                Some(l),
                "New movie: choose a set (left) to add a scene".to_string(),
            ),
            Err(e) => (None, e),
        };
        #[cfg(not(target_arch = "wasm32"))]
        let picker = lib.is_none().then(|| {
            let p = mm_gui::content::ContentPicker::new(content_candidates(), status.clone());
            status = "Choose the 3D Movie Maker content".into();
            p
        });
        if !args.errors.is_empty() {
            status = args.errors.join("; ");
        }
        let mut s = Studio::with_audio(lib, status, !args.no_audio);
        if args.null_audio && !args.no_audio {
            s.audio = audio::EditorAudio::null();
        }
        s.prefs_on = !args.no_prefs;
        if s.prefs_on {
            s.prefs = prefs::load();
            s.layout = prefs::Layout::with_prefs(&s.prefs);
            // The baseline is what is shown: a first change writes only itself.
            s.prefs = s.prefs.merged(&s.layout.prefs());
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            s.picker = picker;
        }
        #[cfg(target_arch = "wasm32")]
        s.web_init();
        if let Some(path) = &args.movie {
            let name = path.file_name().map_or_else(
                || path.display().to_string(),
                |n| n.to_string_lossy().into_owned(),
            );
            match project::read_movie(path) {
                Ok(bytes) => s.open_bytes(name, Some(path.clone()), bytes),
                Err(e) => s.status = e,
            }
            if let Some((scene, frame)) = args.seek {
                s.goto(scene, frame);
            }
        }
        s
    }

    fn tick(&mut self, t: &mut Ticker) -> bool {
        let mut changed = false;
        if self.quit {
            t.close_window();
            return false;
        }
        let now = t.clock();
        self.clock = self.clock.max(now);
        if let Some(at) = self.prefs_changed {
            if now - at >= PREFS_SAVE_S {
                self.save_prefs();
            } else {
                t.wake_at(at + PREFS_SAVE_S);
            }
        }
        #[cfg(target_arch = "wasm32")]
        {
            let mut wake = None;
            changed |= self.web_tick(now, &mut wake);
            if let Some(s) = wake {
                t.wake_after(std::time::Duration::from_secs_f64(s));
            }
        }
        changed |= self.play_tick(now);
        self.follow_sound();
        // The tools: the resting mouse while recording, the gesture's live picture, the
        // pause that commits typing.
        self.gesture_tick(now);
        if self.gesture_live() {
            t.wake_after(std::time::Duration::from_secs_f64(tools::FRAME_S));
        }
        self.text_tick(now);
        if self.editing.is_some() {
            t.wake_after(std::time::Duration::from_millis(500));
        }
        if let Some(at) = self.text3d_tick(now) {
            t.wake_at(at);
        }
        if std::mem::take(&mut self.focus_text) {
            t.rune().focus("tbox-input", false);
            changed = true;
        }
        changed |= self.points_tick();
        // Zoomed in, the timeline follows the playhead.
        let shown = (self.frame_shown(), self.zoom);
        if self.zoom > 1.0 && shown != self.playhead_shown && shown.1 == self.playhead_shown.1 {
            self.follow_playhead();
            changed = true;
        }
        self.playhead_shown = shown;
        self.show_selected_row(t.rune());
        if self.trimming.is_some() && self.trimming().is_none() {
            self.trimming = None;
            changed = true;
        }
        changed |= self.import_tick();
        changed |= self.sound_warning_tick();
        if self.imports_wait() {
            t.next_frame();
        }
        changed |= self.sound_tick(now);
        if self.audio.pending() {
            t.wake_after(std::time::Duration::from_millis(50));
        }
        if let Some(at) = self.preview_wake(now) {
            t.wake_at(at);
        }
        // The camera views of the current scene's background, for the scene panel.
        if let (Some(lib), Some(bg)) = (self.lib.clone(), self.scene_background())
            && self.catalog.cameras_of(&bg).is_empty()
        {
            let n = self.camera_count(&bg);
            self.catalog.cameras(&lib, &bg, n);
            changed = true;
        }
        if self.playing {
            t.wake_at(self.next_at);
        }
        match self.text3d_present(now) {
            Ok(c) => changed |= c,
            Err(at) => t.wake_at(at),
        }
        let (action, wake) = self.action_tick(now);
        changed |= action;
        if let Some(at) = wake {
            t.wake_at(at);
        }
        if let Some(row) = self.action_reveal() {
            t.rune().scroll_into_view_in("actions-scroll", row);
        }
        // (Not while text is being changed: a thumbnail costs another picture.)
        let typing = self.editing.is_some() || self.text3d.run.is_some();
        if !self.playing && !self.gesture_live() && !typing && self.refresh_thumbs() {
            changed = true;
            // The thumbnail took the stage's player: the inspector still shows this frame
            // (rather than no actor for a moment, which would lose the keyboard focus).
            self.refresh_shown();
            // More may be stale: come back next frame.
            t.next_frame();
        }
        // The waves of the sounds on the timeline, one at a time.
        if !self.playing && !self.gesture_live() && self.wave_tick() {
            changed = true;
            t.next_frame();
        }
        // A context menu whose scene or sound has gone closes.
        let stale = match self.menu {
            Some(Menu::Scene(i)) => i >= self.scene_count(),
            Some(Menu::Sound(i, _)) => self.playing || self.sound_menu_target(i).is_none(),
            // (It trims at the frame it was opened at.)
            Some(Menu::Edit) => self.playing,
            Some(Menu::Scenes) => self.scene_count() == 0,
            Some(Menu::Finish) => self.playing || self.selected.is_none(),
            Some(Menu::Stage(..) | Menu::Cameras | Menu::Trim) => {
                self.cursor().scene.is_none() || self.playing
            }
            Some(Menu::CameraMark(f)) => !self.camera_changes().iter().any(|c| c.0 == f),
            _ => false,
        };
        if stale {
            self.menu = None;
            changed = true;
        }
        if let Some((_, until)) = &self.toast {
            if now >= *until {
                self.toast = None;
                changed = true;
            } else {
                t.wake_at(*until);
            }
        }
        if self.prompt.is_some() {
            // They are behind the question, and stay until after it.
            for a in &mut self.alerts {
                a.1 = now + ALERT_S;
            }
        }
        let shown = self.alerts.len();
        self.alerts.retain(|a| now < a.1);
        changed |= self.alerts.len() != shown;
        if let Some((_, until)) = self.alerts.first() {
            t.wake_at(*until);
        }
        let title = self.window_title();
        if title != self.window_title {
            t.rune().set_title(title.clone());
            self.window_title = title;
            changed = true;
        }
        let info = format!(
            "{}|{}|{}|{:?}|{:?}",
            self.info(),
            self.status,
            self.preview_error,
            self.project.editor.undo_label(),
            self.project.editor.redo_label()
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
        // Typing in a box whose field lost the keyboard (a style button took it): the
        // keys that would edit the movie instead edit the text and give the field the
        // keyboard back.
        if self.editing.is_some() {
            match &e.key {
                Key::Delete | Key::Backspace => {
                    self.text_edit.key(e, None);
                    self.focus_text = true;
                    return true;
                }
                Key::Enter => {
                    self.text_edit.insert("\n");
                    self.focus_text = true;
                    return true;
                }
                Key::Text(t) if is_typed_text(e) => {
                    self.text_edit.insert(t);
                    self.focus_text = true;
                    return true;
                }
                _ => {}
            }
        }
        if self.editing.is_some() && matches!(e.key, Key::Command('x' | 'c' | 'v')) {
            // The text field's own cut, copy and paste.
            return false;
        }
        match &e.key {
            Key::Up | Key::Down if self.lift_record(matches!(e.key, Key::Up)) => {}
            Key::Command('x') => self.copy(true, e.mods.shift),
            Key::Command('c') => self.copy(false, e.mods.shift),
            Key::Command('v') => self.paste(),
            Key::Command('z') if e.mods.shift => self.redo(),
            Key::Command('z') => self.undo(),
            Key::Command('y') => self.redo(),
            Key::Command('s') => {
                if self.save() {
                    self.finish_pending();
                }
            }
            Key::Left => self.step_frame(-1),
            Key::Right => self.step_frame(1),
            Key::Home => self.goto_first_frame(),
            Key::End => self.goto_last_frame(),
            Key::PageUp => self.step_scene(-1),
            Key::PageDown => self.step_scene(1),
            Key::Delete | Key::Backspace => {
                if self.selected_text.is_some() {
                    self.delete_text();
                } else {
                    self.delete_actor();
                }
            }
            Key::Enter => {
                if !self.finish_points()
                    && let Some(t) = self.selected_text
                {
                    self.begin_text_edit(t);
                }
            }
            Key::Escape => {
                if self.end_drag.is_some() {
                    self.drop_end(true);
                } else if !matches!(self.gesture, tools::Gesture::None) {
                    self.gesture = tools::Gesture::None;
                    self.scratch = None;
                    self.overlay += 1;
                    self.status = "Cancelled".into();
                } else if std::mem::take(&mut self.lib_over) {
                    // (It was over the stage.)
                } else if self.trimming.take().is_some() {
                    self.status = "The scene stays as it is".into();
                } else if std::mem::take(&mut self.scenes_open) {
                    // (Its panel.)
                } else if self.editing.is_some() {
                    self.end_text_edit();
                } else if self.points.take().is_some() {
                    self.overlay += 1;
                    self.status = "Points cancelled".into();
                } else {
                    // Nothing else to cancel: the selection goes (the inspector shows the
                    // scene).
                    let idle = self.tool == Tool::Select
                        && self.panel == Panel::Inspector
                        && self.bg_choice.is_none();
                    self.set_tool(Tool::Select);
                    self.panel = Panel::Inspector;
                    self.bg_choice = None;
                    self.cancel_pending();
                    if idle {
                        self.selected = None;
                        self.selected_text = None;
                        self.overlay += 1;
                    }
                }
            }
            Key::Text(s) if s == " " => self.toggle_play(),
            Key::Text(s) if !e.mods.cmd && !e.mods.alt => match s.to_lowercase().as_str() {
                "j" => self.step_frame(-1),
                "l" => self.step_frame(1),
                "k" => self.toggle_play(),
                "v" => self.set_tool(Tool::Select),
                "r" => self.set_tool(Tool::Record),
                "p" => self.set_tool(Tool::Points),
                "t" => self.set_tool(Tool::Text { story: true }),
                "c" => self.set_tool(Tool::Text { story: false }),
                "a" => self.open_library(LibTab::Actors),
                "n" => self.open_library(LibTab::Sounds),
                "1" | "2" | "3" | "4" | "5" => {
                    if let Some(k) = gizmo::Kind::ALL.iter().find(|k| k.key() == s) {
                        self.set_tool(Tool::Transform(*k));
                    }
                }
                "g" => {
                    self.ground = !self.ground;
                    self.status =
                        format!("Respect ground {}", if self.ground { "on" } else { "off" });
                }
                "b" => self.go_back(),
                "+" | "=" => self.extend_scene(),
                "[" => self.toggle_library(),
                "]" => self.toggle_inspector(),
                "?" | "h" => self.toggle_dialog(Dialog::Shortcuts),
                _ => return false,
            },
            _ => return false,
        }
        true
    }

    fn key_input(&mut self, e: &KeyEvent, info: mm_gui::KeyInfo) -> bool {
        // A focused control (a filter field) keeps the keys it might be expected to own.
        if info.focused
            && matches!(
                e.key,
                Key::Command('x' | 'c' | 'v' | 'a')
                    | Key::PageUp
                    | Key::PageDown
                    | Key::Home
                    | Key::End
            )
        {
            return false;
        }
        // A held key repeats only the steps (frames, scenes, lifting a walk, typing, undo
        // and redo); a toggle (play, a tool, a panel, a dialog) or Delete happens once.
        if info.repeat && self.editing.is_none() && !repeats(e) {
            // Still taken (a held Space mustn't press the focused button).
            return matches!(
                e.key,
                Key::Text(_)
                    | Key::Delete
                    | Key::Backspace
                    | Key::Enter
                    | Key::Escape
                    | Key::Home
                    | Key::End
                    | Key::Command(_)
            );
        }
        self.key(e)
    }

    fn key_tx(&mut self, e: &KeyEvent, info: mm_gui::KeyInfo, tx: &mut mm_gui::rune::Tx) -> bool {
        // A dialog or menu is up: the movie behind it takes no shortcuts (Rune closes it on
        // Escape).
        if self.dialog.is_some() || self.menu.is_some() {
            return false;
        }
        #[cfg(not(target_arch = "wasm32"))]
        if self.picker.is_some() {
            return false;
        }
        // The file keys show dialogs; a held key doesn't ask again.
        let cmd = match &e.key {
            Key::Command('o') => Cmd::Open,
            Key::Command('n') => Cmd::New,
            Key::Command('s') if e.mods.shift => Cmd::SaveAs,
            Key::Command('s') => Cmd::Save,
            _ => return self.key_input(e, info),
        };
        if !info.repeat {
            self.menu = None;
            self.command(cmd, tx);
        }
        true
    }

    fn close_requested(&mut self) -> bool {
        self.guard(Pending::Quit)
    }

    fn closing(&mut self) {
        // Layout changes not written yet (however the window closes or the app quits).
        self.save_prefs();
    }

    fn theme(&self) -> Theme {
        look::theme()
    }

    fn scenes() -> mm_gui::Scenes<Self> {
        &[
            ("no-panels", |s| {
                s.layout.library = false;
                s.layout.inspector = false;
            }),
            ("view-menu", |s| s.menu = Some(Menu::View)),
            ("file-menu", |s| s.menu = Some(Menu::File)),
            ("edit-menu", |s| s.menu = Some(Menu::Edit)),
            ("shortcuts", |s| s.dialog = Some(Dialog::Shortcuts)),
        ]
    }

    fn view(&self, cx: &mut Cx<Self>, theme: &Theme) -> El {
        let panel_h = cx.layout_size("inspector-scroll").map(|[_, h]| h);
        self.action.note_view(cx.is_reduced_motion(), panel_h);
        cx.focus_ring(2.0, 2.0, look::focus());
        let [w, h] = cx
            .layout_size("root")
            .unwrap_or([Self::SIZE.0, Self::SIZE.1]);
        self.fit.set(look::Fit { w, h });
        let fit = self.fit();
        let beside = !fit.narrow();
        let (library_w, inspector_w) = prefs::Layout {
            library: self.layout.library && beside,
            // A small window has a slimmer inspector than the one asked for.
            inspector_w: if beside {
                self.layout.inspector_w
            } else {
                self.layout
                    .inspector_w
                    .min((w * 0.26).max(prefs::PANEL_MIN_W))
            },
            ..self.layout
        }
        .fitted(w - fit.rail(), CENTRE_MIN_W);
        let main = col()
            .key("root")
            .w_full()
            .h_full()
            .fill(theme.bg)
            .child(self.toolbar(theme));
        #[cfg(target_arch = "wasm32")]
        let asked = self.overwrite_bar(theme);
        #[cfg(not(target_arch = "wasm32"))]
        let asked = None;
        let main = match asked.or_else(|| self.prompt.map(|p| self.prompt_bar(theme, p))) {
            Some(bar) => main.child(bar),
            None => main,
        };
        #[cfg(target_arch = "wasm32")]
        let main = match self.recovery_bar(theme) {
            Some(r) => main.child(r),
            None => main,
        };
        let main = match &self.sound_warning.text {
            Some((text, lines)) => main.child(mm_gui::widgets::warning_row(
                theme,
                "sounds-warning",
                text,
                lines,
                self.sound_warning.open,
                |s: &mut Studio| s.sound_warning.open = !s.sound_warning.open,
                |s: &mut Studio| s.sound_warning.dismiss(),
            )),
            None => main,
        };
        let stage = self.view.element_with(
            cx,
            "stage",
            ViewOptions {
                scaling: Scaling::Fit,
                filter: Filter::Nearest,
                // The text tool's editor is drawn over the stage: no web overlay.
                overlay: false,
                ..Default::default()
            },
            theme.stage,
            |s: &mut Studio, e, inp| s.on_stage(e, inp),
        );
        let stage = match self.empty_state(theme) {
            Some(e) => e,
            None => stage,
        };
        #[cfg(not(target_arch = "wasm32"))]
        let stage = match &self.picker {
            Some(p) => mm_gui::content::content_picker(
                theme,
                p,
                |s: &mut Studio| s.picker.get_or_insert_with(Default::default),
                |s: &mut Studio, path| s.use_content(path),
            ),
            None => stage,
        };
        let mut stage_box = el()
            .key("stage-box")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .child(stage);
        if self.gizmo.is_some() && matches!(self.gesture, tools::Gesture::None) {
            stage_box = stage_box
                .on_pointer_move_local(|s: &mut Studio, p, tx| {
                    if !s.hover_stage(p.x, p.y) {
                        tx.live_only();
                    }
                })
                .on_hover_change(|s: &mut Studio, inside, _| {
                    if !inside {
                        s.hot = None;
                    }
                });
        }
        // A context menu opened on the stage hangs from where it was right-clicked.
        if let Some(Menu::Stage(x, y)) = self.menu {
            let (ox, oy, k) = self.picture_at(cx);
            stage_box = stage_box.child(
                el().key("stage-menu-anchor")
                    .absolute(ox + x * k, oy + y * k)
                    .size(1.0, 1.0),
            );
        }
        for e in self.stage_marks(cx, theme) {
            stage_box = stage_box.child(e);
        }
        if let Some(l) = self.step_line(theme, guide::Place::Stage) {
            stage_box = stage_box.child(
                row()
                    .key("next-step-row")
                    // (At the top: the floor, to be clicked, is at the bottom.)
                    .pin(Some(8.0), Some(12.0), Some(8.0), None)
                    .center()
                    .child(l.fill(theme.panel).min_w(0.0).max_w(560.0)),
            );
        }
        if let Some((msg, _)) = &self.toast {
            stage_box = stage_box.child(
                row()
                    .key("toast-row")
                    .pin(Some(0.0), None, Some(0.0), Some(16.0))
                    .center()
                    .child(
                        row()
                            .key("toast")
                            .role("status")
                            .label(msg.as_str())
                            .h(34.0)
                            .px(14.0)
                            .gap(8.0)
                            .radius(17.0)
                            .center_y()
                            .fill(theme.panel)
                            .border(1.0, theme.panel_border)
                            .shadow(3.0, 12.0, mm_gui::Color::BLACK.alpha(0.4))
                            .child(mm_gui::rune::icon(&icons::CHECK, 16.0).color(theme.accent))
                            .child(label(theme, msg.clone())),
                    ),
            );
        }
        if !self.alerts.is_empty() {
            let mut list = col()
                .key("alerts")
                .role("alert")
                .w_full()
                .max_w(560.0)
                .min_w(0.0)
                .px(12.0)
                .py(10.0)
                .gap(6.0)
                .radius(10.0)
                .fill(theme.panel)
                .border(1.0, theme.panel_border)
                .shadow(3.0, 12.0, mm_gui::Color::BLACK.alpha(0.4));
            for (msg, _) in &self.alerts {
                let icon = mm_gui::rune::icon(&icons::WARNING, 16.0).color(theme.accent);
                list = list.child(
                    (row().w_full().gap(8.0).child(icon))
                        .child(label(theme, msg.clone()).wrap().w(0.0).min_w(0.0).grow(1.0)),
                );
            }
            stage_box = stage_box.child(
                row()
                    .key("alerts-row")
                    .pin(Some(8.0), None, Some(8.0), Some(58.0))
                    .center()
                    .child(list),
            );
        }
        if let Some(o) = self.text_overlay(cx, theme) {
            stage_box = stage_box.child(o);
        }
        let centre_w = cx.layout_size("centre").map_or(800.0, |[w, _]| w);
        let centre = col()
            .key("centre")
            .w(0.0)
            .min_w(0.0)
            .grow(1.0)
            .h_full()
            .fill(theme.stage)
            .child(self.tool_bar(theme, centre_w))
            .children((!fit.small()).then(|| self.transform_bar(theme)))
            .child(col().w_full().grow(1.0).min_h(0.0).px(8.0).child(stage_box))
            .child(self.transport(cx, theme));
        let mut body = row()
            .key("body")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .child(self.rail(theme));
        if self.layout.library && beside {
            body = body
                .child(self.library_panel(theme, library_w))
                .child(resize_grip(
                    theme,
                    "library-grip",
                    "Drag to resize the library (double-click: usual width)",
                    // The stored width (a narrow window shows less of it): dragging
                    // changes it, rather than storing the shrunken width.
                    self.layout.library_w,
                    true,
                    |s: &mut Studio, w| s.set_library_w(w),
                    |s: &mut Studio| s.set_library_w(prefs::LIBRARY_W),
                ));
        }
        body = body.child(centre);
        if self.layout.inspector {
            body = body
                .child(resize_grip(
                    theme,
                    "inspector-grip",
                    "Drag to resize the inspector (double-click: usual width)",
                    self.layout.inspector_w,
                    false,
                    |s: &mut Studio, w| s.set_inspector_w(w),
                    |s: &mut Studio| s.set_inspector_w(prefs::INSPECTOR_W),
                ))
                .child(self.right_panel(theme, inspector_w));
        }
        if self.lib_over && !beside {
            // Over the stage, from the rail.
            body = body.child(
                self.library_panel(theme, self.layout.library_w.min(w * 0.4))
                    .pin(Some(fit.rail()), Some(0.0), None, Some(0.0))
                    .hit()
                    .shadow(4.0, 24.0, mm_gui::Color::BLACK.alpha(0.5)),
            );
        }
        let body = col()
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .child(body)
            .child(self.bottom(cx, theme));
        let status = row()
            .w_full()
            .h(fit.status())
            .px(12.0)
            .gap(16.0)
            .center_y()
            .fill(theme.bg)
            .child(
                caption(theme, self.info())
                    .key("info")
                    .max_lines(1)
                    .truncate()
                    .max_w(420.0),
            )
            .child(
                caption(theme, self.status.clone())
                    .key("status")
                    .truncate()
                    .grow(1.0),
            )
            .child(caption(theme, self.preview_error.clone()).truncate());
        #[cfg(target_arch = "wasm32")]
        let status = status.child(caption(theme, self.web.notice()).truncate());
        #[cfg(target_arch = "wasm32")]
        let sound = self
            .web_sound_notice()
            .unwrap_or_else(|| self.audio.notice.clone());
        #[cfg(not(target_arch = "wasm32"))]
        let sound = self.audio.notice.clone();
        let status = status.child(caption(theme, sound).truncate());
        let mut root = main.child(body).child(status);
        if self.scenes_open {
            root = root.child(self.scenes_panel(theme, w).pin(
                None,
                Some(fit.header() + 6.0),
                Some(12.0),
                None,
            ));
        }
        if let Some(d) = self.dialog {
            root = root.child(self.dialog_el(theme, d));
        }
        let root = match self.menu {
            Some(m) => root.child(self.menu_el(theme, m)),
            None => root,
        };
        // A file dropped on the window (the web build has its own, page-wide).
        #[cfg(not(target_arch = "wasm32"))]
        let root = root
            .on_drop_files(|s: &mut Studio, files, _| {
                // Sounds and packs all go in; of movies, the first opens.
                let mut movie = false;
                for p in files {
                    let name = p.file_name().map(|n| n.to_string_lossy().into_owned());
                    if name.as_deref().and_then(drop_kind) == Some(DropKind::Movie) {
                        if movie {
                            continue;
                        }
                        movie = true;
                    }
                    s.dropped_path(p);
                }
            })
            .accepts_extensions(&["3mm", "vmm", "wav", "mp3", "mid", "midi", "zip"]);
        root
    }
}

/// Whether a key's text is typed text rather than a shortcut: no Ctrl/Cmd, or Ctrl+Alt
/// together (AltGr, which Windows reports as Ctrl+Alt, types characters such as @ or €
/// on many layouts).
fn is_typed_text(e: &KeyEvent) -> bool {
    !e.mods.cmd || e.mods.alt
}

/// Reads a regular file (a symbolic link is followed) of at most `max` bytes. The size
/// is checked on what is read, so a file growing meanwhile, or a device that reports no
/// length, stops at the limit.
#[cfg(not(target_arch = "wasm32"))]
fn read_bounded(p: &std::path::Path, max: u64) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let f = std::fs::File::open(p).map_err(|e| e.to_string())?;
    let meta = f.metadata().map_err(|e| e.to_string())?;
    if !meta.is_file() {
        return Err("not a regular file".into());
    }
    let mut bytes = Vec::with_capacity(meta.len().min(max) as usize);
    f.take(max + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > max {
        return Err(format!("larger than {} MB", max >> 20));
    }
    Ok(bytes)
}

/// The sound files that can be imported. (What is in one tells which it is.)
const SOUND_EXTENSIONS: [&str; 4] = ["wav", "mp3", "mid", "midi"];

/// What a dropped file is, by its name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DropKind {
    Movie,
    Sound,
    Pack,
}

fn drop_kind(name: &str) -> Option<DropKind> {
    let ext = name.rsplit_once('.')?.1.to_ascii_lowercase();
    match ext.as_str() {
        "3mm" | "vmm" => Some(DropKind::Movie),
        e if SOUND_EXTENSIONS.contains(&e) => Some(DropKind::Sound),
        "zip" => Some(DropKind::Pack),
        _ => None,
    }
}

/// Whether holding `e` repeats it: the steps (frames, scenes, lifting a walk, adding
/// frames, undo and redo), not the toggles.
fn repeats(e: &KeyEvent) -> bool {
    match &e.key {
        Key::Left | Key::Right | Key::Up | Key::Down | Key::PageUp | Key::PageDown => true,
        Key::Command('z' | 'y') => true,
        Key::Text(t) if !e.mods.cmd && !e.mods.alt => {
            matches!(t.to_lowercase().as_str(), "j" | "l" | "+" | "=")
        }
        _ => false,
    }
}

/// A tooltip saying what `e` does, with its keys (if any) as keycaps.
fn tip(e: El, text: &str, keys: &[&str]) -> El {
    e.help(text).help_keys(keys.iter().copied())
}

fn transition_name(t: Transition) -> &'static str {
    match t {
        Transition::None => "none",
        Transition::Cut => "cut",
        Transition::FadeToBlack => "fade to black",
        Transition::FadeToWhite => "fade to white",
        Transition::Dissolve => "dissolve",
        Transition::Black => "black",
        Transition::Other(_) => "other",
    }
}

/// The Open… dialog's request.
#[cfg(not(target_arch = "wasm32"))]
fn open_request() -> FileRequest {
    FileRequest::new("Open a 3D Movie Maker movie").filter("3DMM movies", &["3mm", "vmm"])
}

/// Small builder conveniences.
#[cfg(not(target_arch = "wasm32"))]
trait FileRequestExt {
    fn file_name_opt(self, name: String) -> Self;
}

#[cfg(not(target_arch = "wasm32"))]
impl FileRequestExt for FileRequest {
    fn file_name_opt(mut self, name: String) -> Self {
        self.file_name = Some(name);
        self
    }
}

fn main() {
    mm_gui::run::<Studio>();
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod tool_tests;

#[cfg(test)]
mod preview_tests;

#[cfg(test)]
mod ux_tests;
