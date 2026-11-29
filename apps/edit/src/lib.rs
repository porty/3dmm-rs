//! `mmedit`: create and edit 3D Movie Maker movies from the command line or a script.
//!
//! The commands map to [`mm_edit::SceneCommand`]s run in an [`mm_edit::Editor`], so a
//! script can undo and redo. Saving redraws the thumbnails of changed scenes when the
//! content is available (`mm_edit::thumb`) and writes the file the way 3D Movie Maker
//! 1.0 saves it (`mm_edit::MovieDoc::to_bytes`).

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use clap::{Parser, Subcommand, ValueEnum};
use mm_content::Library;
use mm_edit::{BackgroundInfo, Editor, MovieDoc, SaveOptions, SceneCommand, check_camera};
use mm_movie::Movie;
use mm_movie::file::{SceneEventKind, Transition, Wait};

/// An error for the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fail(pub String);

impl std::fmt::Display for Fail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<mm_core::Error> for Fail {
    fn from(e: mm_core::Error) -> Self {
        Fail(e.to_string())
    }
}

/// `Result` with a [`Fail`].
pub type Result<T> = std::result::Result<T, Fail>;

fn fail<T>(msg: impl Into<String>) -> Result<T> {
    Err(Fail(msg.into()))
}

fn io_fail(e: std::io::Error, path: &Path) -> Fail {
    Fail(format!("{}: {e}", path.display()))
}

/// A scene operation (scenes are numbered from 0, as `mmmovie dump` shows them).
#[derive(Subcommand, Debug, Clone)]
pub enum Op {
    /// Add a scene with a background (`MVIE::FAddScen`) and its default sound
    Add {
        /// Background name (as in the content, case-insensitive) or BKGD chunk number
        #[arg(long)]
        bkgd: String,
        /// Starting camera view (0 stores no camera change, as retail)
        #[arg(long, default_value_t = 0)]
        cam: i32,
        /// Position (default: after the last scene)
        #[arg(long)]
        at: Option<usize>,
    },
    /// Delete a scene
    Del { scene: usize },
    /// Copy a scene
    Dup {
        scene: usize,
        /// Position of the copy (default: right after the scene)
        #[arg(long)]
        at: Option<usize>,
    },
    /// Move a scene to another position (the scene sorter)
    Move { from: usize, to: usize },
    /// Change a scene's background (drops its scene events, adds the default sound)
    SetBkgd {
        scene: usize,
        #[arg(long)]
        bkgd: String,
        /// Frame for the default sound (default: the first frame)
        #[arg(long)]
        frame: Option<i32>,
    },
    /// Switch to a camera view at a frame
    Cam {
        scene: usize,
        cam: i32,
        /// Frame (default: the first frame)
        #[arg(long)]
        frame: Option<i32>,
    },
    /// Set the transition played when the scene ends
    Transition { scene: usize, kind: TransitionArg },
    /// Set or remove the pause at a frame
    Pause {
        scene: usize,
        frame: i32,
        wait: WaitArg,
    },
    /// Extend the scene to a frame (after its end, or before its start)
    Extend { scene: usize, frame: i32 },
    /// End the scene at a frame (scene events and text boxes; not actors yet)
    Chop { scene: usize, frame: i32 },
    /// Start the scene at a frame
    ChopBack { scene: usize, frame: i32 },
    /// Rename a scene
    Rename { scene: usize, name: String },
}

#[derive(ValueEnum, Debug, Clone, Copy)]
pub enum TransitionArg {
    Cut,
    FadeBlack,
    FadeWhite,
    Dissolve,
    Black,
    None,
}

impl From<TransitionArg> for Transition {
    fn from(t: TransitionArg) -> Self {
        match t {
            TransitionArg::Cut => Transition::Cut,
            TransitionArg::FadeBlack => Transition::FadeToBlack,
            TransitionArg::FadeWhite => Transition::FadeToWhite,
            TransitionArg::Dissolve => Transition::Dissolve,
            TransitionArg::Black => Transition::Black,
            TransitionArg::None => Transition::None,
        }
    }
}

/// The pauses the Studio offers (`STUDIO.CPP`).
#[derive(ValueEnum, Debug, Clone, Copy)]
pub enum WaitArg {
    /// Wait for a click
    Click,
    /// Wait until the sounds end
    Sound,
    /// Remove the pause
    None,
}

impl From<WaitArg> for Wait {
    fn from(w: WaitArg) -> Self {
        match w {
            WaitArg::Click => Wait::UntilClick,
            WaitArg::Sound => Wait::UntilSound,
            WaitArg::None => Wait::None,
        }
    }
}

/// One line of a script.
#[derive(Parser, Debug)]
#[command(no_binary_name = true, disable_help_flag = true)]
pub struct ScriptLine {
    #[command(subcommand)]
    pub cmd: ScriptCmd,
}

/// Script commands.
#[derive(Subcommand, Debug)]
pub enum ScriptCmd {
    /// Start a new movie
    New {
        /// Title
        #[arg(default_value = "")]
        title: String,
    },
    /// Open a movie
    Open { file: PathBuf },
    /// A scene operation
    Scene {
        #[command(subcommand)]
        op: Op,
    },
    /// Set the title
    Title { title: String },
    /// Undo the last steps
    Undo {
        #[arg(default_value_t = 1)]
        n: usize,
    },
    /// Redo undone steps
    Redo {
        #[arg(default_value_t = 1)]
        n: usize,
    },
    /// Save to a file
    Save {
        file: PathBuf,
        /// Also remove user sounds nothing uses
        #[arg(long)]
        purge_sounds: bool,
    },
    /// Print a summary
    Info,
}

/// An editing session: the editor, the content library and messages.
pub struct Session {
    pub editor: Option<Editor>,
    pub lib: Option<Arc<Library>>,
    /// Messages for the user (warnings, info output).
    pub out: String,
}

impl Session {
    pub fn new(lib: Option<Arc<Library>>) -> Session {
        Session {
            editor: None,
            lib,
            out: String::new(),
        }
    }

    fn lib(&self) -> Result<&Library> {
        self.lib.as_deref().ok_or_else(|| {
            Fail("this needs the content: pass --content DIR or set MM_CONTENT_DIR".into())
        })
    }

    pub fn editor(&mut self) -> Result<&mut Editor> {
        self.editor
            .as_mut()
            .ok_or_else(|| Fail("no movie: start with `new` or `open`".into()))
    }

    /// Open a movie file.
    pub fn open(&mut self, path: &Path) -> Result<()> {
        let bytes = std::fs::read(path).map_err(|e| io_fail(e, path))?;
        self.editor = Some(Editor::new(MovieDoc::open(bytes)?));
        Ok(())
    }

    /// Start a new movie.
    pub fn new_movie(&mut self, title: &str) -> Result<()> {
        self.editor = Some(Editor::new(MovieDoc::new(title)?));
        Ok(())
    }

    fn background(&self, name: &str) -> Result<BackgroundInfo> {
        Ok(BackgroundInfo::find(self.lib()?, name)?)
    }

    fn first_frame(&mut self, scene: usize) -> Result<i32> {
        Ok(self.editor()?.doc().scene_info(scene)?.first_frame)
    }

    /// Run a scene operation.
    pub fn scene_op(&mut self, op: &Op) -> Result<()> {
        let mut cmd = match op.clone() {
            Op::Add { bkgd, cam, at } => {
                let background = self.background(&bkgd)?;
                let n = self.editor()?.doc().scene_count();
                SceneCommand::Add {
                    at: at.unwrap_or(n),
                    background,
                    camera: cam,
                }
            }
            Op::Del { scene } => SceneCommand::Remove { scene },
            Op::Dup { scene, at } => SceneCommand::Duplicate {
                scene,
                at: at.unwrap_or(scene + 1),
            },
            Op::Move { from, to } => SceneCommand::Move { from, to },
            Op::SetBkgd { scene, bkgd, frame } => {
                let background = self.background(&bkgd)?;
                let frame = match frame {
                    Some(f) => f,
                    None => self.first_frame(scene)?,
                };
                SceneCommand::SetBackground {
                    scene,
                    background,
                    frame,
                }
            }
            Op::Cam { scene, cam, frame } => {
                let frame = match frame {
                    Some(f) => f,
                    None => self.first_frame(scene)?,
                };
                // FChangeCam needs the background's CAM child.
                if let Some(lib) = self.lib.clone()
                    && let Some(tag) = self.editor()?.doc().scene_background(scene)?
                {
                    check_camera(&BackgroundInfo::from_library(&lib, tag)?, cam)?;
                }
                SceneCommand::Camera {
                    scene,
                    frame,
                    camera: cam,
                }
            }
            Op::Transition { scene, kind } => SceneCommand::Transition {
                scene,
                transition: kind.into(),
            },
            Op::Pause { scene, frame, wait } => SceneCommand::Pause {
                scene,
                frame,
                wait: wait.into(),
            },
            Op::Extend { scene, frame } => SceneCommand::Extend { scene, frame },
            Op::Chop { scene, frame } => SceneCommand::Chop { scene, frame },
            Op::ChopBack { scene, frame } => SceneCommand::ChopBack { scene, frame },
            Op::Rename { scene, name } => SceneCommand::Rename { scene, name },
        };
        self.editor()?.run(&mut cmd)?;
        Ok(())
    }

    /// The bytes the movie saves as: thumbnails of changed scenes redrawn when the
    /// content is available.
    pub fn save_bytes(&mut self, opts: &SaveOptions) -> Result<Vec<u8>> {
        let lib = self.lib.clone();
        let ed = self.editor()?;
        let bytes = match lib {
            Some(lib) => mm_edit::thumb::redraw_thumbnails(ed.doc(), &lib)?.to_bytes(opts)?,
            None => ed.doc().to_bytes(opts)?,
        };
        // What we write must read back.
        MovieDoc::open(bytes.clone())?;
        Ok(bytes)
    }

    /// Save to `path` (through a temporary file next to it).
    pub fn save(&mut self, path: &Path, opts: &SaveOptions) -> Result<()> {
        let bytes = self.save_bytes(opts)?;
        write_file(path, &bytes)?;
        self.editor()?.mark_saved();
        Ok(())
    }

    /// Run one script line (already split into words).
    pub fn run_words(&mut self, words: &[String]) -> Result<()> {
        let line = ScriptLine::try_parse_from(words)
            .map_err(|e| Fail(e.render().to_string().trim_end().to_string()))?;
        match &line.cmd {
            ScriptCmd::New { title } => self.new_movie(title)?,
            ScriptCmd::Open { file } => self.open(file)?,
            ScriptCmd::Scene { op } => self.scene_op(op)?,
            ScriptCmd::Title { title } => {
                self.editor()?
                    .run(&mut SceneCommand::Title(title.clone()))?;
            }
            ScriptCmd::Undo { n } => {
                for _ in 0..*n {
                    if !self.editor()?.undo() {
                        return fail("nothing to undo");
                    }
                }
            }
            ScriptCmd::Redo { n } => {
                for _ in 0..*n {
                    if !self.editor()?.redo() {
                        return fail("nothing to redo");
                    }
                }
            }
            ScriptCmd::Save { file, purge_sounds } => {
                let opts = SaveOptions {
                    purge_unused_sounds: *purge_sounds,
                };
                self.save(file, &opts)?;
            }
            ScriptCmd::Info => {
                let lib = self.lib.clone();
                let text = info_text(self.editor()?.doc(), lib.as_deref())?;
                self.out.push_str(&text);
            }
        }
        Ok(())
    }

    /// Run a script: one command per line, `#` starts a comment, words are separated
    /// by spaces and may be quoted with `"` (with `\"` and `\\` inside).
    pub fn run_script(&mut self, text: &str) -> Result<()> {
        for (n, line) in text.lines().enumerate() {
            let words = split_words(line).map_err(|e| Fail(format!("line {}: {e}", n + 1)))?;
            if words.is_empty() {
                continue;
            }
            self.run_words(&words)
                .map_err(|e| Fail(format!("line {}: {}: {e}", n + 1, line.trim())))?;
        }
        Ok(())
    }
}

/// Split a script line into words: spaces separate, `"..."` quotes (with `\"` and `\\`),
/// `#` outside quotes starts a comment.
pub fn split_words(line: &str) -> std::result::Result<Vec<String>, String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_word = false;
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match c {
            '#' => break,
            '"' => {
                in_word = true;
                loop {
                    match chars.next() {
                        None => return Err("unterminated quote".into()),
                        Some('"') => break,
                        Some('\\') => match chars.next() {
                            Some(e) => cur.push(e),
                            None => return Err("unterminated quote".into()),
                        },
                        Some(ch) => cur.push(ch),
                    }
                }
            }
            c if c.is_whitespace() => {
                if in_word {
                    out.push(std::mem::take(&mut cur));
                    in_word = false;
                }
            }
            c => {
                in_word = true;
                cur.push(c);
            }
        }
    }
    if in_word {
        out.push(cur);
    }
    Ok(out)
}

/// Write a file through a temporary file in the same directory.
pub fn write_file(path: &Path, bytes: &[u8]) -> Result<()> {
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let name = path
        .file_name()
        .ok_or_else(|| Fail(format!("{}: not a file name", path.display())))?;
    let tmp = dir.join(format!(".{}.mmedit-tmp", name.to_string_lossy()));
    std::fs::write(&tmp, bytes).map_err(|e| io_fail(e, &tmp))?;
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        io_fail(e, path)
    })
}

fn transition_name(t: Transition) -> String {
    match t {
        Transition::None => "none".into(),
        Transition::Cut => "cut".into(),
        Transition::FadeToBlack => "fade-black".into(),
        Transition::FadeToWhite => "fade-white".into(),
        Transition::Dissolve => "dissolve".into(),
        Transition::Black => "black".into(),
        Transition::Other(v) => format!("other({v})"),
    }
}

/// A summary of a movie: title, and per scene its frames, transition, background,
/// camera changes, pauses and contents.
pub fn info_text(doc: &MovieDoc, lib: Option<&Library>) -> Result<String> {
    let v = info_json(doc, lib)?;
    let mut s = String::new();
    let _ = writeln!(s, "title: {}", v["title"].as_str().unwrap_or_default());
    let _ = writeln!(s, "scenes: {}", doc.scene_count());
    for sc in v["scenes"].as_array().into_iter().flatten() {
        let _ = writeln!(
            s,
            "  [{}] \"{}\" frames {}..={} transition {} background {} cameras {} pauses {} sounds {} actors {} text boxes {} thumbnail {}",
            sc["index"],
            sc["name"].as_str().unwrap_or_default(),
            sc["first_frame"],
            sc["last_frame"],
            sc["transition"].as_str().unwrap_or_default(),
            sc["background"].as_str().unwrap_or("-"),
            sc["cameras"],
            sc["pauses"],
            sc["sounds"],
            sc["actors"],
            sc["text_boxes"],
            if sc["thumbnail"].as_bool() == Some(true) {
                "yes"
            } else {
                "no"
            },
        );
    }
    let _ = writeln!(s, "roll call: {}", v["roll_call"]);
    let _ = writeln!(s, "sources: {}", v["sources"]);
    Ok(s)
}

/// [`info_text`] as JSON.
pub fn info_json(doc: &MovieDoc, lib: Option<&Library>) -> Result<serde_json::Value> {
    use serde_json::json;
    let mut doc = doc.clone();
    let mut scenes = Vec::new();
    for i in 0..doc.scene_count() {
        let info = doc.scene_info(i)?;
        let has_thumb = info.thumbnail.is_some();
        let s = doc.open_scene(i)?;
        let bkgd = s.background().map(|t| {
            let name = lib
                .and_then(|l| BackgroundInfo::from_library(l, t).ok())
                .map(|b| format!(" ({})", b.name))
                .unwrap_or_default();
            format!("{}:{}{name}", t.sid, t.cno)
        });
        let mut cameras = Vec::new();
        let mut pauses = Vec::new();
        let mut sounds = 0;
        for e in &s.frame {
            match &e.kind {
                SceneEventKind::Camera(c) => cameras.push(json!([e.frame, c])),
                SceneEventKind::Pause(w) => pauses.push(json!([e.frame, format!("{w:?}")])),
                SceneEventKind::Sound(_) => sounds += 1,
                _ => {}
            }
        }
        let thumb = has_thumb || !matches!(s.thumbnail, mm_edit::Thumb::None);
        scenes.push(json!({
            "index": i,
            "name": s.name,
            "first_frame": s.first_frame,
            "last_frame": s.last_frame,
            "transition": transition_name(s.transition),
            "background": bkgd,
            "cameras": cameras,
            "pauses": pauses,
            "sounds": sounds,
            "actors": s.actors.len(),
            "text_boxes": s.tboxes.len(),
            "thumbnail": thumb,
        }));
    }
    let roll: Vec<_> = doc
        .roll_call()
        .iter()
        .map(|e| json!({"name": e.name, "arid": e.arid, "refs": e.ref_count}))
        .collect();
    let sources: Vec<_> = doc
        .sources()
        .iter()
        .map(|(sid, n)| json!([sid, n]))
        .collect();
    Ok(json!({
        "title": doc.title(),
        "scenes": scenes,
        "roll_call": roll,
        "sources": sources,
    }))
}

/// Play saved movie bytes to the end: `(pictures, warnings, digest of every picture)`.
pub fn play_check(lib: &Library, bytes: Vec<u8>) -> Result<(usize, Vec<String>, u64)> {
    let movie = Arc::new(Movie::load_bytes(lib, bytes)?);
    let mut warnings = movie.warnings.clone();
    let (digests, nwarn) = mm_edit::diff::playback_digests(movie);
    if nwarn > 0 {
        warnings.push(format!("{nwarn} playback warnings"));
    }
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for d in &digests {
        for b in d.to_le_bytes() {
            h = (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
        }
    }
    Ok((digests.len(), warnings, h))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words() {
        let w = |s: &str| split_words(s).unwrap();
        assert_eq!(
            w("  scene add --bkgd 0 # comment"),
            ["scene", "add", "--bkgd", "0"]
        );
        assert_eq!(w(r#"title "A \"b\" c""#), ["title", r#"A "b" c"#]);
        assert_eq!(w(r#"x "" y"#), ["x", "", "y"]);
        assert_eq!(w("# only a comment"), Vec::<String>::new());
        assert!(split_words(r#"title "open"#).is_err());
    }

    #[test]
    fn script_without_content() {
        let mut s = Session::new(None);
        s.run_script("new \"T\"\ntitle \"U\"\nundo\nredo\ninfo\n")
            .unwrap();
        assert!(s.out.contains("title: U"), "{}", s.out);
        let e = s.run_script("undo\nundo\n").unwrap_err();
        assert!(e.0.starts_with("line 2: undo"), "{e}");
        let e = s.run_script("scene add --bkgd 3").unwrap_err();
        assert!(e.0.contains("needs the content"), "{e}");
    }
}
