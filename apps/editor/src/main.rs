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
//!   and "+ Frame" (extend the scene).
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
//! what is shown is what would be saved. Keys: see [`KEYS_HELP`] (H in the app).
//!
//! Content comes from `MM_CONTENT_DIR` or `--content DIR`. Command line (besides Rune's
//! headless flags): `movie-editor [MOVIE.3mm] [--content DIR] [--seek SCENE:FRAME]
//! [--no-audio]`. Headless: `movie-editor --script apps/editor/scripts/new-movie.json --snap
//! out.png --at mark:end --size 1400x860 --scale 1`.

#![forbid(unsafe_code)]
// Release builds on Windows are GUI-subsystem programs: no console window opens with them.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod audio;
mod autosave;
mod browse;
mod clipboard;
mod prefs;
mod project;
mod sound_panel;
mod stage;
mod text3d_panel;
mod text_tool;
mod tools;
#[cfg(target_arch = "wasm32")]
mod web;

use std::path::PathBuf;
use std::sync::Arc;

use browse::Catalog;
use mm_content::Library;
use mm_core::Tag;
use mm_edit::{
    ActorCommand, ActorEnv, ActorOp, BackgroundInfo, Command, Costume, Cursor, Effect, Place,
    SceneCommand,
};
use mm_gui::files::OpenedResult;
#[cfg(not(target_arch = "wasm32"))]
use mm_gui::files::{FileRequest, FileResult, open_file_button, save_button};
use mm_gui::rune::ScrollSpec;
use mm_gui::rune::{Align, Side};
use mm_gui::widgets::{
    button, caption, heading, icon_button, label, list, menu, menu_button, menu_item, resize_grip,
    slider, spacer, tile, toggle_button, toolbar,
};
use mm_gui::{
    App, Cx, El, Filter, Framebuffer, FramebufferView, Image, Key, KeyEvent, Scaling, Theme,
    Ticker, ViewOptions, col, el, icons, row,
};
use mm_movie::play::actor::MoveScope;
use mm_movie::{FrameState, PartMaterial, Transition};
use project::Project;
use stage::Preview;

/// Scene thumbnails (`THUM`) are 144 × 81.
const THUMB: (f32, f32) = (144.0, 81.0);
/// Browser tiles.
const TILE: (f32, f32) = (136.0, 77.0);
/// The stage keeps at least this width (points) when the side panels are wide.
const CENTRE_MIN_W: f32 = 420.0;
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
}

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

/// What the right-hand column shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Panel {
    /// The selected actor, or the current scene.
    Inspector,
    /// The background browser, for a new scene or to replace the scene's background.
    Backgrounds(BgFor),
    /// The actor and prop browser, with the cast (roll call).
    Actors,
    /// The sound browser and the listener.
    Sounds,
    /// Generic materials for the selected actor's body part set.
    Materials,
    /// The site's sample movies (in a browser).
    #[cfg(target_arch = "wasm32")]
    Samples,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BgFor {
    NewScene,
    Replace,
}

/// The menu that is open.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Menu {
    View,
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
type PresentKey = (u64, usize, i32, u64, Option<i32>, Option<usize>);

/// The keyboard shortcuts, for the status line (H or ?).
const KEYS_HELP: &str = "Keys: V select · R record · P points (Enter finishes) · T story text · \
C credits text · A actors · N sounds · G respect ground · Space play · ←/→ frame · Home/End · \
+ add frame · PgUp/PgDn scene · Del delete · Ctrl+X/C/V cut/copy/paste (Shift: all of the actor) · \
Ctrl+Z/Y undo/redo · Ctrl+S save · Esc cancel";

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
    /// The background chosen in the background browser (its cameras are shown).
    bg_choice: Option<Tag>,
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
    /// The menu that is open.
    menu: Option<Menu>,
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
            bg_choice: None,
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
            text_edit: mm_gui::rune::TextEdit::default(),
            text_committed: String::new(),
            text_seen: String::new(),
            typed_at: 0.0,
            focus_text: false,
            sound: sound_panel::SoundUi::default(),
            audio: audio::EditorAudio::new(sound),
            play_pos: (0.0, 0.0),
            costume_set: (None, 0),
            text3d: Default::default(),
            clipboard: None,
            placing: None,
            layout: prefs::Layout::default(),
            prefs: prefs::Prefs::default(),
            prefs_dirty: prefs::Prefs::default(),
            prefs_changed: None,
            prefs_on: false,
            prefs_error_shown: false,
            menu: None,
            #[cfg(target_arch = "wasm32")]
            web: web::Web::default(),
        }
    }

    // ---- the layout ----

    fn toggle_library(&mut self) {
        self.layout.library = !self.layout.library;
        self.remember();
    }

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
        self.catalog = Catalog::new(&lib);
        self.lib = Some(lib);
        self.preview = None;
        self.shown = None;
        self.presented = None;
        self.stale_all();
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
                        "Content: {} (remembered in {}) · add a scene (Scenes ▸ + Scene)",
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
        self.project.editor.is_modified() || self.typing_pending() || self.project.unsaved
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
        self.commit_text();
        let (Some(env), Some(scene)) = (self.env.as_ref(), self.cursor().scene) else {
            self.status = "Actors need the content library".into();
            return None;
        };
        let frame = self.cursor().frame;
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
        self.end_text_edit();
        self.cancel_gesture();
        self.playing = false;
        let label = self.project.editor.undo_label().map(str::to_string);
        let before = (self.cursor().scene, self.scene_count());
        if self.project.editor.undo() {
            self.history_step(label.as_deref(), before);
            self.status = format!("Undid {}", label.unwrap_or_default());
        }
    }

    fn redo(&mut self) {
        self.end_text_edit();
        self.cancel_gesture();
        self.playing = false;
        let label = self.project.editor.redo_label().map(str::to_string);
        let before = (self.cursor().scene, self.scene_count());
        if self.project.editor.redo() {
            self.history_step(label.as_deref(), before);
            self.status = format!("Redid {}", label.unwrap_or_default());
        }
    }

    /// An undo or redo of step `label` happened, from `(scene, scene count)`: views refresh.
    /// Only the scene the step changed needs its thumbnail again, unless the step changed
    /// the scene list; a selection does not carry over into another scene (whose actors
    /// may have the same arids).
    fn history_step(&mut self, label: Option<&str>, before: (Option<usize>, usize)) {
        let list = matches!(
            label,
            Some("New Scene" | "Delete Scene" | "Duplicate Scene" | "Move Scene")
        ) || self.scene_count() != before.1;
        if self.cursor().scene != before.0 {
            self.selected = None;
            self.selected_text = None;
            self.points = None;
        }
        self.changed(match self.cursor().scene {
            Some(s) if !list => Effect::Scene(s),
            _ => Effect::SceneList,
        });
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
        if relib {
            self.use_library();
        }
        self.sound.here = None;
        self.sound.here_doc = None;
        self.preview = None;
        self.shown = None;
        self.presented = None;
        self.selected = None;
        self.selected_text = None;
        self.editing = None;
        self.points = None;
        self.gesture = tools::Gesture::None;
        self.scratch = None;
        self.base = None;
        self.track = None;
        self.playing = false;
        self.tool = Tool::Select;
        self.panel = Panel::Inspector;
        self.thumbs = (0..self.scene_count()).map(|_| (None, true)).collect();
        #[cfg(target_arch = "wasm32")]
        self.web.replaced();
    }

    fn new_movie(&mut self) {
        match Project::new_movie() {
            Ok(p) => {
                self.replace_project(p);
                self.status = "New movie: add a scene (Scenes ▸ + Scene)".into();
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
        match r {
            Ok(Some(f)) if self.modified() => {
                self.waiting_open = Some(f);
                self.prompt = Some(Pending::Open);
            }
            r => self.on_opened_confirmed(r),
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
        if self.modified() {
            self.prompt = Some(what);
            false
        } else {
            true
        }
    }

    /// The unsaved changes were saved or dropped: do what waited.
    fn finish_pending(&mut self) {
        match self.prompt.take() {
            Some(Pending::New) => self.new_movie(),
            Some(Pending::Quit) => self.quit = true,
            // A file chosen while there were changes opens now; otherwise Open… shows its
            // dialog from the prompt's own button.
            Some(Pending::Open) => {
                if let Some(f) = self.waiting_open.take() {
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

    /// Where the cursor is, for the transport bar: "Scene 2/5 · Frame 37/120", the frame
    /// counted from the scene's first.
    fn position_text(&self) -> String {
        match (self.cursor().scene, self.frames()) {
            (Some(i), Some((a, b))) => format!(
                "Scene {}/{} · Frame {}/{}",
                i + 1,
                self.scene_count(),
                self.cursor().frame - a + 1,
                b - a + 1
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
        self.refresh_shown();
        if self.cursor().scene.is_some()
            && let Some(p) = self.preview.as_ref()
        {
            self.playing = true;
            self.next_at = 0.0;
            let movie = p.movie.clone();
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
            }
            Err(e) => self.status = format!("Background: {e}"),
        }
    }

    fn set_camera(&mut self, camera: i32) {
        if let Some(scene) = self.cursor().scene {
            let frame = self.cursor().frame;
            self.run(&mut SceneCommand::Camera {
                scene,
                frame,
                camera,
            });
        }
    }

    fn delete_scene(&mut self) {
        if let Some(scene) = self.cursor().scene {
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

    fn extend_scene(&mut self) {
        if let (Some(scene), Some((_, last))) = (self.cursor().scene, self.frames()) {
            self.playing = false;
            self.run(&mut SceneCommand::Extend {
                scene,
                frame: last + 1,
            });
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

    /// The background of the current scene (from the preview's movie).
    fn scene_background(&self) -> Option<Tag> {
        let s = self.cursor().scene?;
        self.project.doc().scene_background(s).ok().flatten()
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
        self.tool = Tool::Select;
        self.panel = Panel::Inspector;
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

    fn set_action(&mut self, anid: i32) {
        self.selected_op(|arid| ActorOp::Action {
            arid,
            anid,
            cel: 0,
            freeze: false,
        });
    }

    fn set_costume(&mut self, cmid: i32) {
        self.selected_op(|arid| ActorOp::Costume {
            arid,
            costume: Costume::Custom(cmid),
        });
    }

    fn rotate(&mut self, x: f64, y: f64) {
        self.selected_op(|arid| ActorOp::Rotate {
            arid,
            x: degrees(x),
            y: degrees(y),
            z: 0,
            forward: true,
        });
    }

    fn resize(&mut self, factor: f64) {
        self.selected_op(|arid| ActorOp::Size {
            arid,
            factor: fixed(factor),
        });
    }

    /// `MVIE::FSquashStretchActr`: `FPull(brs, 1 / brs, brs)` (more than 1 squashes).
    fn squash(&mut self, brs: f64) {
        let x = fixed(brs);
        let y = mm_movie::fixed::div(mm_movie::fixed::ONE, x);
        self.selected_op(|arid| ActorOp::Stretch { arid, x, y, z: x });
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
        match Preview::build(lib, self.project.doc(), generation) {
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
        let changed = self.refresh_shown();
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
        );
        if self.presented == Some(key) {
            return changed;
        }
        let (scene, base_key) = (sh.scene, (sh.generation, sh.scene, sh.frame));
        self.refresh_track();
        let mut img = match self.scratch.as_mut() {
            Some(sc) => sc.preview.render(&sc.state),
            None => {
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
        let state = match (&self.scratch, &self.shown) {
            (Some(sc), _) => &sc.state,
            (None, Some(sh)) => &sh.state,
            (None, None) => return changed,
        };
        if let Some(cam) = self
            .preview
            .as_ref()
            .and_then(|p| p.camera(scene, state.camera))
        {
            if let Some(arid) = self.selected
                && let Some(r) = stage::bounds(state, arid, &cam)
            {
                stage::draw_outline(&mut img, r, [255, 214, 10]);
            }
            let track = self
                .track
                .as_ref()
                .filter(|t| self.scratch.is_none() && t.0.1 == scene)
                .map(|t| t.1.as_slice());
            self.draw_overlays(&mut img, &cam, state, track);
        }
        if self.fb.try_resize(img.width, img.height).is_err() {
            return changed;
        }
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
                "scene {}/{} · frame {} ({a}–{b}) · {} actors",
                i + 1,
                self.scene_count(),
                c.frame,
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
                "New movie: add a scene (Scenes ▸ + Scene)".to_string(),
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
        if self.playing {
            let (at, since) = self.play_pos;
            self.audio
                .update(at + (now - since).max(0.0) * 1000.0, true);
        } else {
            self.audio.update(self.play_pos.0, false);
        }
        if self.audio.pending() {
            t.wake_after(std::time::Duration::from_millis(50));
        }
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
        if std::mem::take(&mut self.focus_text) {
            t.rune().focus("tbox-input", false);
            changed = true;
        }
        if self.panel == Panel::Sounds {
            changed |= self.refresh_sounds_here();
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
        changed |= self.present();
        if !self.playing && !self.gesture_live() && self.editing.is_none() && self.refresh_thumbs()
        {
            changed = true;
            // More may be stale: come back next frame.
            t.next_frame();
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
                if !matches!(self.gesture, tools::Gesture::None) {
                    self.gesture = tools::Gesture::None;
                    self.scratch = None;
                    self.overlay += 1;
                    self.status = "Cancelled".into();
                } else if self.editing.is_some() {
                    self.end_text_edit();
                } else if self.points.take().is_some() {
                    self.overlay += 1;
                    self.status = "Points cancelled".into();
                } else {
                    self.set_tool(Tool::Select);
                    self.panel = Panel::Inspector;
                    self.cancel_pending();
                }
            }
            Key::Text(s) if s == " " => self.toggle_play(),
            Key::Text(s) if !e.mods.cmd && !e.mods.alt => match s.to_lowercase().as_str() {
                "v" => self.set_tool(Tool::Select),
                "r" => self.set_tool(Tool::Record),
                "p" => self.set_tool(Tool::Points),
                "t" => self.set_tool(Tool::Text { story: true }),
                "c" => self.set_tool(Tool::Text { story: false }),
                "a" => self.panel = Panel::Actors,
                "n" => self.panel = Panel::Sounds,
                "g" => {
                    self.ground = !self.ground;
                    self.status =
                        format!("Respect ground {}", if self.ground { "on" } else { "off" });
                }
                "+" | "=" => self.extend_scene(),
                "[" => self.toggle_library(),
                "]" => self.toggle_inspector(),
                "?" | "h" => self.status = KEYS_HELP.into(),
                _ => return false,
            },
            _ => return false,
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

    fn scenes() -> mm_gui::Scenes<Self> {
        &[
            ("no-panels", |s| {
                s.layout.library = false;
                s.layout.inspector = false;
            }),
            ("view-menu", |s| s.menu = Some(Menu::View)),
        ]
    }

    fn view(&self, cx: &mut Cx<Self>, theme: &Theme) -> El {
        let root_w = cx.layout_size("root").map_or(Self::SIZE.0, |[w, _]| w);
        let (library_w, inspector_w) = self.layout.fitted(root_w, CENTRE_MIN_W);
        let main = col()
            .key("root")
            .w_full()
            .h_full()
            .fill(theme.bg)
            .child(self.toolbar(theme));
        let main = match self.prompt {
            Some(p) => main.child(self.prompt_bar(theme, p)),
            None => main,
        };
        #[cfg(target_arch = "wasm32")]
        let main = match self.recovery_bar(theme) {
            Some(r) => main.child(r),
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
        if let Some(o) = self.text_overlay(cx, theme) {
            stage_box = stage_box.child(o);
        }
        let centre = col()
            .key("centre")
            .w(0.0)
            .min_w(0.0)
            .grow(1.0)
            .h_full()
            .child(self.tool_bar(theme))
            .child(stage_box)
            .child(self.transport(theme))
            .child(self.timeline(cx, theme));
        let mut body = row().w_full().grow(1.0).min_h(0.0);
        if self.layout.library {
            body = body
                .child(self.scene_strip(theme, library_w))
                .child(resize_grip(
                    theme,
                    "library-grip",
                    "Drag to resize the library (double-click: usual width)",
                    library_w,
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
                    inspector_w,
                    false,
                    |s: &mut Studio, w| s.set_inspector_w(w),
                    |s: &mut Studio| s.set_inspector_w(prefs::INSPECTOR_W),
                ))
                .child(self.right_panel(theme, inspector_w));
        }
        let status = row()
            .w_full()
            .h(26.0)
            .px(10.0)
            .gap(16.0)
            .center_y()
            .fill(theme.panel)
            .child(label(theme, self.info()).truncate().max_w(420.0))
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
        let root = main.child(body).child(status);
        match self.menu {
            Some(m) => root.child(self.menu_el(theme, m)),
            None => root,
        }
    }
}

/// Views.
impl Studio {
    fn toolbar(&self, theme: &Theme) -> El {
        #[cfg(target_arch = "wasm32")]
        let [open, save, save_as] = self.web_file_buttons(theme);
        #[cfg(not(target_arch = "wasm32"))]
        let [open, save, save_as] = self.file_buttons(theme);
        let undo = match self.project.editor.undo_label() {
            Some(l) => format!("↶ Undo {l}"),
            None => "↶ Undo".into(),
        };
        let redo = match self.project.editor.redo_label() {
            Some(l) => format!("↷ Redo {l}"),
            None => "↷ Redo".into(),
        };
        #[cfg_attr(not(target_arch = "wasm32"), allow(unused_mut))]
        let mut items = vec![
            icon_button(
                theme,
                "library-toggle",
                &icons::SIDEBAR,
                if self.layout.library {
                    "Hide the library"
                } else {
                    "Show the library"
                },
                &["["],
                false,
                |s: &mut Studio| s.toggle_library(),
            )
            .help_side(Side::Right),
            tip(
                button(theme, "new", "New", |s: &mut Studio| {
                    if s.guard(Pending::New) {
                        s.new_movie();
                    }
                }),
                "Start a new movie",
                &[],
            ),
            tip(open, "Open a movie (.3mm, .vmm)", &[]),
            tip(save, "Save the movie", &["Ctrl", "S"]),
            tip(save_as, "Save the movie under another name", &[]),
        ];
        #[cfg(target_arch = "wasm32")]
        items.push(toggle_button(
            theme,
            "samples",
            "Samples…",
            self.panel == Panel::Samples,
            |s: &mut Studio| {
                s.panel = if s.panel == Panel::Samples {
                    Panel::Inspector
                } else {
                    Panel::Samples
                };
            },
        ));
        items.extend([
            el().w(12.0),
            tip(
                button(theme, "undo", &undo, |s: &mut Studio| s.undo()),
                "Undo the last step",
                &["Ctrl", "Z"],
            ),
            tip(
                button(theme, "redo", &redo, |s: &mut Studio| s.redo()),
                "Redo the step undone",
                &["Ctrl", "Y"],
            ),
            el().w(12.0),
            toggle_button(
                theme,
                "tool-actor",
                "Add Actor…",
                self.panel == Panel::Actors || matches!(self.tool, Tool::Place(_)),
                |s: &mut Studio| {
                    if s.panel == Panel::Actors {
                        s.set_tool(Tool::Select);
                        s.panel = Panel::Inspector;
                    } else {
                        s.panel = Panel::Actors;
                    }
                },
            )
            .help("Put an actor or a prop on stage")
            .help_keys(["A"]),
            toggle_button(
                theme,
                "tool-sound",
                "Sounds…",
                self.panel == Panel::Sounds,
                |s: &mut Studio| {
                    s.panel = if s.panel == Panel::Sounds {
                        Panel::Inspector
                    } else {
                        Panel::Sounds
                    };
                },
            )
            .help("Add sounds to the scene or an actor")
            .help_keys(["N"]),
            spacer(),
            heading(theme, self.project.title()),
            menu_button(
                theme,
                "menu-view",
                "View",
                "The panels and the layout",
                self.menu == Some(Menu::View),
                |s: &mut Studio| s.toggle_menu(Menu::View),
            ),
            icon_button(
                theme,
                "inspector-toggle",
                &icons::SIDEBAR_RIGHT,
                if self.layout.inspector {
                    "Hide the inspector"
                } else {
                    "Show the inspector"
                },
                &["]"],
                false,
                |s: &mut Studio| s.toggle_inspector(),
            )
            .help_side(Side::Left),
        ]);
        toolbar(theme, items)
    }

    /// The open menu, as the last child of the window's root.
    fn menu_el(&self, theme: &Theme, m: Menu) -> El {
        let close = |s: &mut Studio| s.menu = None;
        match m {
            Menu::View => menu(
                theme,
                "menu",
                "menu-view",
                (Side::Bottom, Align::End),
                240.0,
                vec![
                    menu_item(
                        theme,
                        "view-library",
                        "Library",
                        "[",
                        Some(self.layout.library),
                        |s: &mut Studio, _| {
                            s.menu = None;
                            s.toggle_library();
                        },
                    ),
                    menu_item(
                        theme,
                        "view-inspector",
                        "Inspector",
                        "]",
                        Some(self.layout.inspector),
                        |s: &mut Studio, _| {
                            s.menu = None;
                            s.toggle_inspector();
                        },
                    ),
                    menu_item(
                        theme,
                        "view-reset",
                        "Reset layout",
                        "",
                        None,
                        |s: &mut Studio, _| {
                            s.menu = None;
                            s.reset_layout();
                        },
                    ),
                ],
                close,
            ),
        }
    }

    /// Opens menu `m`, or closes it if it is open.
    fn toggle_menu(&mut self, m: Menu) {
        self.menu = (self.menu != Some(m)).then_some(m);
    }

    /// The Save As… dialog: a movie carrying v3DMM expansions saves as a `.vmm`.
    #[cfg(not(target_arch = "wasm32"))]
    fn save_request(&self) -> FileRequest {
        match self.project.extension() {
            "vmm" => FileRequest::new("Save the movie").filter("v3DMM movies", &["vmm"]),
            _ => FileRequest::new("Save the movie").filter("3DMM movies", &["3mm"]),
        }
    }

    /// Open…, Save and Save As… on the desktop (the system's dialogs).
    #[cfg(not(target_arch = "wasm32"))]
    fn file_buttons(&self, theme: &Theme) -> [El; 3] {
        let movie_req = || {
            FileRequest::new("Open a 3D Movie Maker movie").filter("3DMM movies", &["3mm", "vmm"])
        };
        let save_req = self.save_request().file_name_opt(self.project.name.clone());
        let open = if self.modified() {
            button(theme, "open", "Open…", |s: &mut Studio| {
                s.guard(Pending::Open);
            })
        } else {
            open_file_button(
                theme,
                "open",
                "Open…",
                movie_req(),
                |s: &mut Studio, r| s.on_opened(r),
            )
        };
        let save = if self.project.path.is_some() {
            button(theme, "save", "Save", |s: &mut Studio| {
                s.save();
            })
        } else {
            save_button(
                theme,
                "save",
                "Save",
                save_req.clone(),
                |s: &mut Studio, r| s.on_save_as(r),
            )
        };
        let save_as = save_button(
            theme,
            "save-as",
            "Save As…",
            save_req,
            |s: &mut Studio, r| s.on_save_as(r),
        );
        [open, save, save_as]
    }

    /// The stage tools, over the stage.
    fn tool_bar(&self, theme: &Theme) -> El {
        let tools = [
            (
                "tool-select",
                "Select",
                Tool::Select,
                "Select and move actors and text boxes",
                "V",
            ),
            (
                "tool-record",
                "● Record",
                Tool::Record,
                "Drag to record the selected actor's walk",
                "R",
            ),
            (
                "tool-points",
                "Points",
                Tool::Points,
                "Click the points of a walk (Enter finishes)",
                "P",
            ),
            (
                "tool-text",
                "Story Text",
                Tool::Text { story: true },
                "Drag a rectangle for a story text box",
                "T",
            ),
            (
                "tool-credits",
                "Credits",
                Tool::Text { story: false },
                "Drag a rectangle for scrolling credits",
                "C",
            ),
        ];
        let mut r = row()
            .key("tools")
            .w_full()
            .h(40.0)
            .px(8.0)
            .gap(6.0)
            .center_y()
            .fill(theme.panel);
        for (key, name, tool, help, k) in tools {
            r = r.child(tip(
                toggle_button(
                    theme,
                    key,
                    name,
                    self.tool == tool,
                    move |s: &mut Studio| s.set_tool(tool),
                ),
                help,
                &[k],
            ));
        }
        if let Some(p) = &self.points {
            r = r
                .child(
                    button(
                        theme,
                        "points-finish",
                        &format!("Finish ({})", p.points.len()),
                        |s: &mut Studio| {
                            s.finish_points();
                        },
                    )
                    .help("Record the walk through the points clicked")
                    .help_keys(["Enter"]),
                )
                .child(
                    button(theme, "points-hold", "Stand 1 s", |s: &mut Studio| {
                        s.hold_point()
                    })
                    .help("Stand still for a second at the last point"),
                );
        }
        r.child(spacer()).child(
            toggle_button(
                theme,
                "ground",
                "Respect ground",
                self.ground,
                |s: &mut Studio| s.ground = !s.ground,
            )
            .help("Paths stay on or above the floor")
            .help_keys(["G"]),
        )
    }

    /// The transport bar under the stage: where the cursor is, start, a frame back,
    /// play/pause, a frame on, end, and + Frame.
    fn transport(&self, theme: &Theme) -> El {
        let has = self.frames().is_some();
        let b = |key: &str,
                 icon: &'static mm_gui::rune::Icon,
                 help: &str,
                 keys: &[&str],
                 f: fn(&mut Studio)| {
            icon_button(
                theme,
                key,
                icon,
                help,
                keys,
                false,
                move |s: &mut Studio| {
                    if s.frames().is_some() {
                        f(s)
                    }
                },
            )
            .help_side(Side::Top)
        };
        let play = icon_button(
            theme,
            "play",
            if self.playing {
                &icons::PAUSE
            } else {
                &icons::PLAY
            },
            if self.playing {
                "Pause"
            } else {
                "Play from here"
            },
            &["Space"],
            self.playing,
            |s: &mut Studio| s.toggle_play(),
        )
        .help_side(Side::Top);
        let buttons = row()
            .key("transport-buttons")
            .gap(2.0)
            .center_y()
            .child(b(
                "frame-first",
                &icons::START,
                "The scene's first frame",
                &["Home"],
                Studio::goto_first_frame,
            ))
            .child(b(
                "frame-prev",
                &icons::FRAME_BACK,
                "One frame back",
                &["←"],
                |s| s.step_frame(-1),
            ))
            .child(play)
            .child(b(
                "frame-next",
                &icons::FRAME_ON,
                "One frame on",
                &["→"],
                |s| s.step_frame(1),
            ))
            .child(b(
                "frame-last",
                &icons::END,
                "The scene's last frame",
                &["End"],
                Studio::goto_last_frame,
            ));
        let side = |e: El| row().w(0.0).grow(1.0).min_w(0.0).center_y().child(e);
        let mut right = row().w(0.0).grow(1.0).min_w(0.0).center_y().child(spacer());
        if has {
            right = right.child(
                tip(
                    button(theme, "frame-add", "+ Frame", |s: &mut Studio| {
                        s.extend_scene()
                    }),
                    "Add a frame at the end of the scene",
                    &["+"],
                )
                .help_side(Side::Top),
            );
        }
        row()
            .key("transport")
            .w_full()
            .h(44.0)
            .px(10.0)
            .gap(8.0)
            .center_y()
            .fill(theme.panel)
            .border_sides([1.0, 0.0, 0.0, 0.0], theme.panel_border)
            .child(side(
                label(theme, self.position_text())
                    .key("position")
                    .font(theme.mono)
                    .max_lines(1)
                    .truncate(),
            ))
            .child(buttons)
            .child(right)
    }

    fn prompt_bar(&self, theme: &Theme, p: Pending) -> El {
        let what = match p {
            Pending::New => "before starting a new movie",
            Pending::Open => "before opening another movie",
            Pending::Quit => "before quitting",
            #[cfg(target_arch = "wasm32")]
            Pending::Restore => "before restoring the changes kept in this browser",
        };
        let mut items = vec![label(
            theme,
            format!("Save the changes to {} {what}?", self.project.name),
        )];
        #[cfg(target_arch = "wasm32")]
        items.push(button(theme, "prompt-save", "Save…", |s: &mut Studio| {
            s.web_save()
        }));
        #[cfg(not(target_arch = "wasm32"))]
        items.push(if self.project.path.is_some() {
            button(theme, "prompt-save", "Save", |s: &mut Studio| {
                if s.save() {
                    s.finish_pending();
                }
            })
        } else {
            save_button(
                theme,
                "prompt-save",
                "Save As…",
                self.save_request(),
                |s: &mut Studio, r| s.on_save_as(r),
            )
        });
        items.push(match p {
            Pending::Open if self.waiting_open.is_some() => button(
                theme,
                "prompt-discard",
                "Don't Save, Open",
                |s: &mut Studio| s.finish_pending(),
            ),
            #[cfg(target_arch = "wasm32")]
            Pending::Open => Studio::web_open_button(
                theme,
                "prompt-discard",
                "Don't Save, Open…",
                Studio::on_opened_confirmed,
            ),
            #[cfg(not(target_arch = "wasm32"))]
            Pending::Open => open_file_button(
                theme,
                "prompt-discard",
                "Don't Save, Open…",
                FileRequest::new("Open a 3D Movie Maker movie")
                    .filter("3DMM movies", &["3mm", "vmm"]),
                |s: &mut Studio, r| s.on_opened_confirmed(r),
            ),
            #[cfg(target_arch = "wasm32")]
            Pending::Restore => button(
                theme,
                "prompt-discard",
                "Don't Save, Restore",
                |s: &mut Studio| s.finish_pending(),
            ),
            _ => button(theme, "prompt-discard", "Don't Save", |s: &mut Studio| {
                s.finish_pending()
            }),
        });
        items.push(button(
            theme,
            "prompt-cancel",
            "Cancel",
            |s: &mut Studio| s.cancel_pending(),
        ));
        row()
            .key("prompt")
            .w_full()
            .h(44.0)
            .px(10.0)
            .gap(8.0)
            .center_y()
            .fill(theme.hover)
            .children(items)
    }

    fn scene_strip(&self, theme: &Theme, width: f32) -> El {
        let cur = self.cursor().scene;
        let tools = row()
            .gap(4.0)
            .child(
                toggle_button(
                    theme,
                    "scene-add",
                    "+ Scene",
                    self.panel == Panel::Backgrounds(BgFor::NewScene),
                    |s: &mut Studio| {
                        s.set_tool(Tool::Select);
                        s.panel = Panel::Backgrounds(BgFor::NewScene);
                        s.bg_choice = None;
                    },
                )
                .help("Add a scene: choose a background and a camera view"),
            )
            .child(tip(
                button(theme, "scene-dup", "Dup", |s: &mut Studio| {
                    s.duplicate_scene()
                }),
                "Duplicate this scene",
                &[],
            ))
            .child(tip(
                button(theme, "scene-del", "Del", |s: &mut Studio| s.delete_scene()),
                "Delete this scene",
                &[],
            ));
        let order = row()
            .gap(4.0)
            .child(tip(
                button(theme, "scene-up", "▲ Move", |s: &mut Studio| {
                    s.move_scene(-1)
                }),
                "Move this scene earlier",
                &[],
            ))
            .child(tip(
                button(theme, "scene-down", "▼ Move", |s: &mut Studio| {
                    s.move_scene(1)
                }),
                "Move this scene later",
                &[],
            ));
        let mut tiles = col().gap(4.0).w_full();
        for i in 0..self.scene_count() {
            let name = self
                .project
                .doc()
                .scene_info(i)
                .map(|s| s.name)
                .unwrap_or_default();
            let caption = format!("{}. {}", i + 1, name.trim());
            let img = self.thumbs.get(i).and_then(|t| t.0.as_ref());
            tiles = tiles.child(tile(
                theme,
                &format!("scene-{i}"),
                img,
                &caption,
                cur == Some(i),
                THUMB,
                move |s: &mut Studio| s.goto_scene(i),
            ));
        }
        if self.scene_count() == 0 {
            tiles = tiles.child(caption(theme, "No scenes yet").wrap());
        }
        let strip = col()
            .key("scenes")
            .w(width)
            .h_full()
            .padding(8.0)
            .gap(6.0)
            .fill(theme.panel)
            .border(1.0, theme.panel_border);
        // In a browser: the content loader (the original content, a zip or a folder).
        #[cfg(target_arch = "wasm32")]
        let strip = strip.child(
            self.web
                .content
                .view::<Studio>(theme, |s| &mut s.web.content),
        );
        // On the desktop: add a content pack (`mmactor import`) to the library.
        #[cfg(not(target_arch = "wasm32"))]
        let strip = strip.child(mm_gui::files::open_folder_button(
            theme,
            "content-pack",
            "Add content pack…",
            "Add a content pack (a folder made by mmactor import)",
            mm_content::memory::is_content_file,
            |s: &mut Studio, r| s.add_content_pack(r),
        ));
        strip
            .child(heading(theme, "Scenes"))
            .child(tools)
            .child(order)
            .child(
                col()
                    .key("scene-list")
                    .w_full()
                    .grow(1.0)
                    .min_h(0.0)
                    .scroll(ScrollSpec::default())
                    .child(tiles),
            )
    }

    fn timeline(&self, cx: &mut Cx<Self>, theme: &Theme) -> El {
        let width = cx
            .layout_size("timeline")
            .map_or(600.0, |[w, _]| w - 20.0)
            .max(200.0);
        let Some((first, last)) = self.frames() else {
            return col()
                .key("timeline")
                .w_full()
                .h(44.0)
                .padding(10.0)
                .fill(theme.panel)
                .child(caption(theme, "Add a scene to start the movie"));
        };
        let frame = self.cursor().frame;
        let slider_w = width;
        let scrub = slider(
            theme,
            "scrub",
            frame as f32,
            first as f32,
            (last as f32).max(first as f32 + 0.001),
            slider_w,
            |s: &mut Studio, v| s.set_frame(v.round() as i32),
        );
        // One lane per actor: its lifetime in the scene.
        let mut lanes = col().w_full().gap(2.0);
        let actors: Vec<(i32, i32, i32)> = self
            .preview
            .as_ref()
            .and_then(|p| p.movie.data.scenes.get(self.cursor().scene?))
            .map(|s| {
                s.actors
                    .iter()
                    .map(|a| (a.arid, a.first_frame, a.last_frame.unwrap_or(a.first_frame)))
                    .collect()
            })
            .unwrap_or_default();
        let span = (last - first).max(1) as f32;
        let name_w = 120.0;
        let bar_w = (slider_w - name_w - 8.0).max(50.0);
        let at = |f: i32| ((f - first) as f32 / span).clamp(0.0, 1.0) * bar_w;
        for (arid, a, b) in actors {
            let picked = self.selected == Some(arid);
            let (x0, x1) = (at(a), at(b.max(a)));
            let color = if picked { theme.accent } else { theme.text_dim };
            let bar = el()
                .w(bar_w)
                .h(12.0)
                .radius(3.0)
                .fill(theme.track)
                .child(
                    el().absolute(x0, 0.0)
                        .size((x1 - x0).max(4.0), 12.0)
                        .radius(3.0)
                        .fill(color),
                )
                .child(
                    el().absolute(at(frame).min(bar_w - 2.0), 0.0)
                        .size(2.0, 12.0)
                        .fill(theme.stage),
                );
            lanes = lanes.child(
                row()
                    .key(format!("lane-{arid}").as_str())
                    .w_full()
                    .h(16.0)
                    .gap(8.0)
                    .center_y()
                    .cursor(mm_gui::rune::Cursor::Pointer)
                    .on_press(move |s: &mut Studio| {
                        s.select_actor(arid);
                        if let Some(sc) = s.cursor().scene {
                            let f = s.cursor().frame;
                            if f < a || f > b {
                                s.goto(sc, a);
                            }
                        }
                    })
                    .child(caption(theme, self.actor_name(arid)).max_lines(1).w(name_w))
                    .child(bar),
            );
        }
        col()
            .key("timeline")
            .w_full()
            .padding(10.0)
            .gap(6.0)
            .fill(theme.panel)
            .child(scrub)
            .child(
                col()
                    .w_full()
                    .max_h(110.0)
                    .scroll(ScrollSpec::default())
                    .child(lanes),
            )
    }

    fn right_panel(&self, theme: &Theme, width: f32) -> El {
        let content = match self.panel {
            Panel::Backgrounds(why) => self.background_browser(theme, why),
            Panel::Actors => self.actor_browser(theme),
            Panel::Sounds => self.sound_panel(theme),
            Panel::Materials => self.material_browser(theme),
            #[cfg(target_arch = "wasm32")]
            Panel::Samples => self.samples_panel(theme),
            Panel::Inspector => match (self.selected_text, self.selected) {
                (Some(t), _) => self.text_panel(theme, t),
                (None, Some(arid)) => self.actor_panel(theme, arid),
                (None, None) => self.scene_panel(theme),
            },
        };
        col()
            .key("inspector")
            .w(width)
            .h_full()
            .padding(10.0)
            .gap(8.0)
            .fill(theme.panel)
            .border(1.0, theme.panel_border)
            .child(
                col()
                    .key("inspector-scroll")
                    .w_full()
                    .grow(1.0)
                    .min_h(0.0)
                    .gap(8.0)
                    .scroll(ScrollSpec::default())
                    .child(content),
            )
    }

    /// Tiles two to a row.
    fn grid(tiles: Vec<El>) -> El {
        let mut out = col().w_full().gap(4.0);
        let mut it = tiles.into_iter();
        while let Some(a) = it.next() {
            let mut r = row().gap(4.0).child(a);
            if let Some(b) = it.next() {
                r = r.child(b);
            }
            out = out.child(r);
        }
        out
    }

    fn camera_tiles(
        &self,
        theme: &Theme,
        bkgd: &Tag,
        current: Option<i32>,
        on_pick: fn(&mut Studio, i32),
    ) -> El {
        let cams = self.catalog.cameras_of(bkgd);
        let n = if cams.is_empty() {
            self.camera_count(bkgd)
        } else {
            cams.len()
        };
        let tiles = (0..n)
            .map(|i| {
                let img = cams
                    .iter()
                    .find(|c| c.index == i)
                    .and_then(|c| c.image.as_ref());
                tile(
                    theme,
                    &format!("cam-{i}"),
                    img,
                    &format!("Camera {}", i + 1),
                    current == Some(i as i32),
                    TILE,
                    move |s: &mut Studio| on_pick(s, i as i32),
                )
            })
            .collect();
        Self::grid(tiles)
    }

    fn background_browser(&self, theme: &Theme, why: BgFor) -> El {
        let title = match why {
            BgFor::NewScene => "New scene: background",
            BgFor::Replace => "Replace the background",
        };
        let tiles = self
            .catalog
            .backgrounds
            .iter()
            .enumerate()
            .map(|(i, b)| {
                let tag = b.tag;
                tile(
                    theme,
                    &format!("bg-{i}"),
                    b.image.as_ref(),
                    &b.name,
                    self.bg_choice == Some(tag),
                    TILE,
                    move |s: &mut Studio| s.choose_background(tag, why),
                )
            })
            .collect();
        let close = button(theme, "browser-close", "Close", |s: &mut Studio| {
            s.panel = Panel::Inspector
        });
        // Step 2 of a new scene: the chosen background's camera views.
        if why == BgFor::NewScene
            && let Some(tag) = self.bg_choice
        {
            let name = self
                .catalog
                .background(&tag)
                .map_or_else(String::new, |b| b.name.clone());
            return col()
                .w_full()
                .gap(8.0)
                .child(
                    row()
                        .w_full()
                        .gap(6.0)
                        .center_y()
                        .child(button(
                            theme,
                            "bg-back",
                            "◀ Backgrounds",
                            |s: &mut Studio| s.bg_choice = None,
                        ))
                        .child(spacer())
                        .child(close),
                )
                .child(heading(theme, format!("{name}: camera view")))
                .child(caption(theme, "Click a view to add the scene.").wrap())
                .child(self.camera_tiles(theme, &tag, None, |s, cam| {
                    if let Some(tag) = s.bg_choice {
                        s.add_scene(tag, cam);
                    }
                }));
        }
        let mut c = col()
            .w_full()
            .gap(8.0)
            .child(
                row()
                    .w_full()
                    .center_y()
                    .child(heading(theme, title))
                    .child(spacer())
                    .child(close),
            )
            .child(Self::grid(tiles));
        if self.catalog.backgrounds.is_empty() {
            c = c.child(caption(theme, "No backgrounds: load the content library").wrap());
        }
        c
    }

    fn choose_background(&mut self, tag: Tag, why: BgFor) {
        match why {
            BgFor::Replace => self.replace_background(tag),
            BgFor::NewScene => {
                self.bg_choice = Some(tag);
                if let Some(lib) = self.lib.clone() {
                    let n = self.camera_count(&tag);
                    self.catalog.cameras(&lib, &tag, n);
                }
            }
        }
    }

    fn actor_browser(&self, theme: &Theme) -> El {
        let chosen = match self.tool {
            Tool::Place(Placing::Template(t)) => Some(t),
            _ => None,
        };
        let cast_chosen = match self.tool {
            Tool::Place(Placing::Cast(a)) => Some(a),
            _ => None,
        };
        let mut c = col().w_full().gap(8.0).child(
            row()
                .w_full()
                .center_y()
                .child(heading(theme, "Actors and props"))
                .child(spacer())
                .child(button(theme, "browser-close", "Close", |s: &mut Studio| {
                    s.set_tool(Tool::Select);
                    s.panel = Panel::Inspector;
                })),
        );
        if chosen.is_some() || cast_chosen.is_some() {
            c = c
                .child(caption(theme, "Click the floor on the stage to place it, or:").wrap())
                .child(button(
                    theme,
                    "place-point",
                    "Place at the camera's spot",
                    |s: &mut Studio| s.place_at_point(),
                ));
        }
        c = c.child(self.text3d_add_section(theme));
        for (prop, title) in [(false, "Actors"), (true, "Props")] {
            let tiles: Vec<El> = self
                .catalog
                .templates
                .iter()
                .enumerate()
                .filter(|(_, t)| t.prop == prop)
                .map(|(i, t)| {
                    let tag = t.tag;
                    tile(
                        theme,
                        &format!("tmpl-{i}"),
                        t.image.as_ref(),
                        &t.name,
                        chosen == Some(tag),
                        TILE,
                        move |s: &mut Studio| s.choose_template(tag),
                    )
                })
                .collect();
            if !tiles.is_empty() {
                c = c.child(heading(theme, title)).child(Self::grid(tiles));
            }
        }
        // The cast: the movie's actors (roll call, `BRWR`) not in this scene.
        let here = self.scene_arids();
        let cast: Vec<El> = self
            .project
            .doc()
            .roll_call()
            .iter()
            .filter(|e| !here.contains(&e.arid))
            .map(|e| {
                let arid = e.arid;
                let img = self
                    .catalog
                    .templates
                    .iter()
                    .find(|t| t.tag == e.template)
                    .and_then(|t| t.image.as_ref());
                tile(
                    theme,
                    &format!("cast-{arid}"),
                    img,
                    &e.name,
                    cast_chosen == Some(arid),
                    TILE,
                    move |s: &mut Studio| s.choose_cast(arid),
                )
            })
            .collect();
        if !cast.is_empty() {
            c = c
                .child(heading(theme, "Cast (other scenes)"))
                .child(Self::grid(cast));
        }
        c
    }

    /// Generic materials (`mtrl.3th`) for the selected actor's body part set.
    fn material_browser(&self, theme: &Theme) -> El {
        let tiles = self
            .catalog
            .materials
            .iter()
            .enumerate()
            .map(|(i, m)| {
                let tag = m.tag;
                tile(
                    theme,
                    &format!("mtrl-{i}"),
                    m.image.as_ref(),
                    "",
                    false,
                    (64.0, 64.0),
                    move |s: &mut Studio| s.set_material(tag),
                )
            })
            .collect::<Vec<_>>();
        let mut grid = col().w_full().gap(4.0);
        let mut it = tiles.into_iter().peekable();
        while it.peek().is_some() {
            grid = grid.child(row().gap(4.0).children(it.by_ref().take(4)));
        }
        col()
            .w_full()
            .gap(8.0)
            .child(
                row()
                    .w_full()
                    .center_y()
                    .child(heading(theme, "Materials"))
                    .child(spacer())
                    .child(button(theme, "browser-close", "Close", |s: &mut Studio| {
                        s.panel = Panel::Inspector
                    })),
            )
            .child(
                caption(
                    theme,
                    format!(
                        "Click a material for body part {} of the selected actor.",
                        self.costume_set_here() + 1
                    ),
                )
                .wrap(),
            )
            .child(grid)
    }

    fn scene_panel(&self, theme: &Theme) -> El {
        let Some(scene) = self.cursor().scene else {
            return col()
                .w_full()
                .gap(8.0)
                .child(heading(theme, "Movie"))
                .child(
                    caption(
                        theme,
                        "Add a scene with + Scene (left), choosing a background and a camera view.",
                    )
                    .wrap(),
                );
        };
        let info = self.project.doc().scene_info(scene).ok();
        let name = info.as_ref().map_or_else(String::new, |i| i.name.clone());
        let transition = info.as_ref().map_or(Transition::Dissolve, |i| i.transition);
        let camera = self.shown.as_ref().map(|s| s.state.camera);
        let mut c = col()
            .w_full()
            .gap(8.0)
            .child(heading(theme, format!("Scene {}", scene + 1)))
            .child(label(theme, name.trim().to_string()))
            .child(
                row()
                    .gap(6.0)
                    .child(button(
                        theme,
                        "scene-bkgd",
                        "Background…",
                        |s: &mut Studio| {
                            s.panel = Panel::Backgrounds(BgFor::Replace);
                        },
                    ))
                    .child(button(
                        theme,
                        "scene-transition",
                        &format!("Transition: {}", transition_name(transition)),
                        |s: &mut Studio| s.cycle_transition(),
                    )),
            )
            .child(
                caption(
                    theme,
                    "Click an actor on the stage to select it; Add Actor… puts a new one on stage.",
                )
                .wrap(),
            );
        if let Some(tag) = self.scene_background() {
            if let Some(b) = self.catalog.background(&tag) {
                c = c.child(caption(theme, format!("Background: {}", b.name)));
            }
            c = c
                .child(heading(theme, "Camera view at this frame"))
                .child(self.camera_tiles(theme, &tag, camera, |s, cam| s.set_camera(cam)));
        }
        c
    }

    fn actor_panel(&self, theme: &Theme, arid: i32) -> El {
        let mut c = col().w_full().gap(8.0).child(
            row()
                .w_full()
                .center_y()
                .child(heading(theme, self.actor_name(arid)))
                .child(spacer())
                .child(button(theme, "actor-deselect", "Done", |s: &mut Studio| {
                    s.selected = None
                })),
        );
        let Some(a) = self.selected_frame() else {
            return c
                .child(caption(theme, "Not on stage at this frame.").wrap())
                .child(button(
                    theme,
                    "actor-delete",
                    "Delete actor",
                    |s: &mut Studio| s.delete_actor(),
                ));
        };
        let body = a.body.clone();
        let template = &body.template;
        let frozen = a.frozen;
        let action = a.action;
        c = c
            .child(caption(
                theme,
                format!(
                    "{} · {}",
                    template.name.trim(),
                    if frozen { "frozen" } else { "moving" }
                ),
            ))
            .child(
                row()
                    .gap(6.0)
                    .child(button(theme, "actor-cut", "Cut", |s: &mut Studio| {
                        s.copy(true, false)
                    }))
                    .child(button(theme, "actor-copy", "Copy", |s: &mut Studio| {
                        s.copy(false, false)
                    }))
                    .child(button(
                        theme,
                        "actor-copy-path",
                        "Copy path",
                        |s: &mut Studio| s.copy_path(false),
                    ))
                    .child(button(theme, "actor-paste", "Paste", |s: &mut Studio| {
                        s.paste()
                    })),
            )
            .child(
                row()
                    .gap(6.0)
                    .child(button(theme, "rot-left", "⟲ 45°", |s: &mut Studio| {
                        s.rotate(0.0, 45.0)
                    }))
                    .child(button(theme, "rot-right", "⟳ 45°", |s: &mut Studio| {
                        s.rotate(0.0, -45.0)
                    }))
                    .child(button(theme, "tilt", "Tilt", |s: &mut Studio| {
                        s.rotate(-30.0, 0.0)
                    })),
            )
            .child(
                row()
                    .gap(6.0)
                    .child(button(theme, "size-down", "Smaller", |s: &mut Studio| {
                        s.resize(0.8)
                    }))
                    .child(button(theme, "size-up", "Bigger", |s: &mut Studio| {
                        s.resize(1.25)
                    }))
                    .child(button(
                        theme,
                        "normalize",
                        "Reset",
                        move |s: &mut Studio| {
                            s.selected_op(|arid| ActorOp::Normalize {
                                arid,
                                size: true,
                                rotate: true,
                            })
                        },
                    )),
            )
            .child(
                row()
                    .gap(6.0)
                    .child(toggle_button(
                        theme,
                        "freeze",
                        "Freeze",
                        frozen,
                        move |s: &mut Studio| {
                            s.selected_op(|arid| ActorOp::Freeze {
                                arid,
                                frozen: !frozen,
                            })
                        },
                    ))
                    .child(button(
                        theme,
                        "actor-exit",
                        "Exit stage",
                        |s: &mut Studio| s.selected_op(|arid| ActorOp::RemoveFromStage { arid }),
                    ))
                    .child(button(theme, "actor-delete", "Delete", |s: &mut Studio| {
                        s.delete_actor()
                    })),
            );
        if body.is_text() {
            c = c.child(self.text3d_edit_section(theme, arid));
        }
        // Squash and stretch (`toolSquashStretch`).
        c = c.child(
            row()
                .gap(6.0)
                .child(button(theme, "squash", "Squash", |s: &mut Studio| {
                    s.squash(1.25)
                }))
                .child(button(theme, "stretch", "Stretch", |s: &mut Studio| {
                    s.squash(0.8)
                })),
        );
        // The path: record from this frame (re-recording the rest), points, what a drag
        // moves.
        let scope = match self.move_scope {
            MoveScope::FromHere => "from here",
            MoveScope::Subroute => "this subroute",
            MoveScope::Scene => "whole scene",
        };
        c = c
            .child(heading(theme, "Path"))
            .child(
                row()
                    .gap(6.0)
                    .child(toggle_button(
                        theme,
                        "path-record",
                        "● Record from here",
                        self.tool == Tool::Record,
                        |s: &mut Studio| s.set_tool(Tool::Record),
                    ))
                    .child(toggle_button(
                        theme,
                        "path-points",
                        "Points",
                        self.tool == Tool::Points,
                        |s: &mut Studio| s.set_tool(Tool::Points),
                    )),
            )
            .child(button(
                theme,
                "move-scope",
                &format!("Drag moves: {scope}"),
                |s: &mut Studio| {
                    s.move_scope = match s.move_scope {
                        MoveScope::FromHere => MoveScope::Subroute,
                        MoveScope::Subroute => MoveScope::Scene,
                        MoveScope::Scene => MoveScope::FromHere,
                    }
                },
            ));
        // Actions (the template's named ACTNs).
        let names: Vec<String> = template
            .actions
            .iter()
            .map(|a| a.name.trim().to_string())
            .collect();
        let n = names.len();
        c = c.child(heading(theme, "Action")).child(
            col().w_full().h((n.min(8) as f32) * 26.0 + 4.0).child(list(
                theme,
                "actions",
                n,
                usize::try_from(action).ok().filter(|&i| i < n),
                move |_: &Studio, i| names.get(i).cloned().unwrap_or_default(),
                |s: &mut Studio, i| s.set_action(i as i32),
            )),
        );
        // Costumes: each body part set's custom materials (GGCM), as the costume tool
        // cycles them.
        let mut costumes = col().w_full().gap(4.0);
        let mut any = false;
        for (set, cmids) in template.costumes.iter().enumerate() {
            if cmids.len() < 2 {
                continue;
            }
            any = true;
            let cur = a.parts.iter().find_map(|p| match p.material {
                PartMaterial::Custom { cmid, .. } if p.set == set => Some(cmid),
                _ => None,
            });
            let k = cur
                .and_then(|c| cmids.iter().position(|&m| m == c))
                .unwrap_or(0);
            let prev = cmids[(k + cmids.len() - 1) % cmids.len()] as i32;
            let next = cmids[(k + 1) % cmids.len()] as i32;
            costumes = costumes.child(
                row()
                    .gap(6.0)
                    .center_y()
                    .child(
                        caption(
                            theme,
                            format!("Part {} ({}/{})", set + 1, k + 1, cmids.len()),
                        )
                        .w(110.0),
                    )
                    .child(button(
                        theme,
                        &format!("cost-{set}-prev"),
                        "◀",
                        move |s: &mut Studio| s.set_costume(prev),
                    ))
                    .child(button(
                        theme,
                        &format!("cost-{set}-next"),
                        "▶",
                        move |s: &mut Studio| s.set_costume(next),
                    )),
            );
        }
        if any {
            c = c.child(heading(theme, "Costume")).child(costumes);
        }
        // Generic materials on a body part set (`Costume::Generic`).
        let sets = template.costumes.len().max(1);
        let set = self.costume_set_here().min(sets - 1);
        c.child(heading(theme, "Material")).child(
            row()
                .gap(6.0)
                .center_y()
                .child(button(theme, "set-prev", "◀", move |s: &mut Studio| {
                    s.costume_set = (Some(arid), (set + sets - 1) % sets)
                }))
                .child(caption(theme, format!("Body part {} of {sets}", set + 1)))
                .child(button(theme, "set-next", "▶", move |s: &mut Studio| {
                    s.costume_set = (Some(arid), (set + 1) % sets)
                }))
                .child(button(
                    theme,
                    "materials",
                    "Materials…",
                    |s: &mut Studio| s.panel = Panel::Materials,
                )),
        )
    }
}

/// Whether a key's text is typed text rather than a shortcut: no Ctrl/Cmd, or Ctrl+Alt
/// together (AltGr, which Windows reports as Ctrl+Alt, types characters such as @ or €
/// on many layouts).
fn is_typed_text(e: &KeyEvent) -> bool {
    !e.mods.cmd || e.mods.alt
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
