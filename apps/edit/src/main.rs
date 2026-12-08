//! `mmedit` — create and edit 3D Movie Maker movies (`.3mm`).
//!
//! * `new`: a new movie, optionally with a first scene.
//! * `scene`: one scene operation on a file (add, del, dup, move, set-bkgd, cam,
//!   transition, pause, extend, chop, chop-back, rename).
//! * `actor`: one actor operation on a file (add, roll, enter, action, costume, rotate,
//!   size, stretch, normalize, freeze, unfreeze, exit, cut, del, rename).
//! * `text`: one text box operation on a file (add, set, move, format, align,
//!   background, kind, show, hide, del).
//! * `sound`: one sound operation on a file (add, import, del, volume, list).
//! * `paste`: copy an actor, path, text box or scene from one movie into another.
//! * `title`: set the title.
//! * `run`: a script of commands, with undo and redo.
//! * `info`: a summary; `check`: play to the end; `thumbs`: the scene thumbnails as PNG.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use clap::{Parser, Subcommand};
use mm_content::{Edition, EditionChoice, Library};
use mm_edit::{MovieDoc, SaveOptions, SceneCommand};
use mm_edit_cli::{
    ActorArg, Fail, Op, PasteArgs, PasteFrom, Result, Session, SoundArg, TextArg, info_json,
    info_text, play_check,
};

#[derive(Parser)]
#[command(
    name = "mmedit",
    version,
    about = "Create and edit 3D Movie Maker movies (.3mm); saved the way 3D Movie Maker 1.0 saves",
    after_help = "Scenes are numbered from 0. Backgrounds are given by their BKGD name in \
                  the content (e.g. \"HH-Exterior Background\"; `mmbkgd list` lists them) \
                  or by chunk number."
)]
struct Cli {
    /// The 3D Movie Maker content: the CD (its drive or mount point), an ISO image of it,
    /// or an installed `3D Movie Maker` folder. Found by itself when it is next to the
    /// programs, remembered in the settings file, on a CD in a drive, or in
    /// $MM_CONTENT_DIR. Needed for backgrounds, actors, thumbnails and `check`. Repeat to
    /// add content packs or add-on product directories (also $MM_EXTRA_CONTENT).
    #[arg(long, global = true, value_name = "PATH")]
    content: Vec<PathBuf>,
    /// Which edition of the CD supplies the sounds (and their names) and the 3-D fonts,
    /// the files the US and UK discs differ in: us or uk. Needs that edition's content (a
    /// second --content, or content.us / content.uk in the settings file). Default: the
    /// settings file's `edition`, else the content found
    #[arg(long, global = true, value_name = "EDITION", value_parser = parse_edition)]
    edition: Option<Edition>,
    /// The edition for the sounds alone, over --edition
    #[arg(long, global = true, value_name = "EDITION", value_parser = parse_edition)]
    voices: Option<Edition>,
    #[command(subcommand)]
    cmd: Cmd,
}

fn parse_edition(s: &str) -> std::result::Result<Edition, String> {
    s.parse()
}

#[derive(Subcommand)]
enum Cmd {
    /// Create a new movie
    New {
        /// The file to write
        out: PathBuf,
        /// Title
        #[arg(long, default_value = "")]
        title: String,
        /// Add a first scene with this background
        #[arg(long)]
        bkgd: Option<String>,
        /// The first scene's starting camera view
        #[arg(long, default_value_t = 0, requires = "bkgd")]
        cam: i32,
    },
    /// Change scenes of a movie
    Scene {
        /// The movie (.3mm), changed in place unless --out is given
        movie: PathBuf,
        /// Write the result here instead
        #[arg(short, long, global = true)]
        out: Option<PathBuf>,
        #[command(subcommand)]
        op: Op,
    },
    /// Change actors and props of a movie (needs the content)
    Actor {
        /// The movie (.3mm), changed in place unless --out is given
        movie: PathBuf,
        /// Write the result here instead
        #[arg(short, long, global = true)]
        out: Option<PathBuf>,
        #[command(subcommand)]
        op: ActorArg,
    },
    /// Add, edit, format, move, hide or delete text boxes
    Text {
        /// The movie (.3mm), changed in place unless --out is given
        movie: PathBuf,
        /// Write the result here instead
        #[arg(short, long, global = true)]
        out: Option<PathBuf>,
        #[command(subcommand)]
        op: TextArg,
    },
    /// Add, change or delete scene and actor sounds; import WAVE and MIDI files (library sounds
    /// and actor sounds need the content)
    Sound {
        /// The movie (.3mm), changed in place unless --out is given (`list` only
        /// prints)
        movie: PathBuf,
        /// Write the result here instead
        #[arg(short, long, global = true)]
        out: Option<PathBuf>,
        #[command(subcommand)]
        op: SoundArg,
    },
    /// Copy an actor, a path, a text box or a scene of one movie and paste it into
    /// another (or the same): sounds, 3-D text and source titles come along
    Paste {
        /// The movie to paste into, changed in place unless --out is given
        movie: PathBuf,
        /// The movie to copy from
        #[arg(long)]
        from: PathBuf,
        /// Write the result here instead
        #[arg(short, long, global = true)]
        out: Option<PathBuf>,
        #[command(flatten)]
        to: PasteArgs,
        #[command(subcommand)]
        what: PasteFrom,
    },
    /// Set the title
    Title {
        movie: PathBuf,
        title: String,
        #[arg(short, long)]
        out: Option<PathBuf>,
    },
    /// Run a script (one command per line; "-" reads standard input)
    ///
    /// Commands: new [TITLE] | open FILE | scene OP ARGS... | actor OP ARGS... |
    /// copy WHAT ARGS... | cut WHAT ARGS... | paste [--scene S] [--frame F] |
    /// title TITLE | undo [N] |
    /// redo [N] | save FILE [--purge-sounds] | info. `#` starts a comment; quote words
    /// with spaces in "double quotes". Example:
    ///
    ///   new "My Movie"
    ///   scene add --bkgd "HH-Exterior Background" --cam 2
    ///   scene extend 0 30
    ///   scene pause 0 10 click
    ///   actor add 0 Charlie --frame 1
    ///   actor action 0 0 Walk
    ///   save my.3mm
    ///
    /// Inside "double quotes" a backslash escapes only `"` and `\`, so Windows paths
    /// can be written as they are; 'single quotes' take everything literally. `#`
    /// starts a comment only at the start of a word. A script that ends with unsaved
    /// changes, or runs `new` or `open` over them, fails unless --discard is given.
    Run {
        script: PathBuf,
        /// Open this movie first
        #[arg(long = "in")]
        input: Option<PathBuf>,
        /// Save here at the end
        #[arg(short, long)]
        out: Option<PathBuf>,
        /// Allow dropping unsaved changes (at `new`, `open` and the end of the script)
        #[arg(long)]
        discard: bool,
    },
    /// Show a summary of a movie
    Info {
        movie: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Play a movie to the end and report pictures, warnings and a digest of every frame
    Check { movie: PathBuf },
    /// Write each scene's thumbnail (THUM) as PNG into a directory
    Thumbs {
        movie: PathBuf,
        dir: PathBuf,
        /// Draw them as mmedit would (needs the content) instead of the stored ones
        #[arg(long)]
        redraw: bool,
    },
}

/// The content, found as the other apps find it (`mm_content::locate`). Optional: without
/// it only what needs no content works, and what needs it says how to point at it.
fn library(dirs: &[PathBuf], choice: EditionChoice) -> Result<Option<Arc<Library>>> {
    match mm_content::locate::locate(dirs) {
        Ok(loc) => {
            let (lib, used) = loc.open_as(choice).map_err(Fail)?;
            for n in &used.notes {
                eprintln!("mmedit: {n}");
            }
            Ok(Some(Arc::new(lib)))
        }
        Err(_) => Ok(None),
    }
}

fn read(path: &Path) -> Result<Vec<u8>> {
    std::fs::read(path).map_err(|e| Fail(format!("{}: {e}", path.display())))
}

fn run(cli: Cli) -> Result<()> {
    let choice = EditionChoice {
        edition: cli.edition,
        voices: cli.voices,
    };
    let lib = library(&cli.content, choice)?;
    let mut s = Session::new(lib.clone());
    match cli.cmd {
        Cmd::New {
            out,
            title,
            bkgd,
            cam,
        } => {
            s.new_movie(&title)?;
            if let Some(bkgd) = bkgd {
                s.scene_op(&Op::Add {
                    bkgd,
                    cam,
                    at: None,
                })?;
            }
            s.save(&out, &SaveOptions::default())?;
        }
        Cmd::Scene { movie, out, op } => {
            s.open(&movie)?;
            s.scene_op(&op)?;
            s.save(out.as_deref().unwrap_or(&movie), &SaveOptions::default())?;
        }
        Cmd::Actor { movie, out, op } => {
            s.open(&movie)?;
            let arid = s.actor_op(&op)?;
            println!("actor {arid}");
            s.save(out.as_deref().unwrap_or(&movie), &SaveOptions::default())?;
        }
        Cmd::Text { movie, out, op } => {
            s.open(&movie)?;
            if let Some(t) = s.text_op(&op)? {
                println!("text box {t}");
            }
            s.save(out.as_deref().unwrap_or(&movie), &SaveOptions::default())?;
        }
        Cmd::Sound { movie, out, op } => {
            s.open(&movie)?;
            s.sound_op(&op)?;
            print!("{}", s.out);
            if !matches!(op, SoundArg::List { .. }) {
                s.save(out.as_deref().unwrap_or(&movie), &SaveOptions::default())?;
            }
        }
        Cmd::Paste {
            movie,
            from,
            out,
            to,
            what,
        } => {
            s.open(&from)?;
            s.copy(&what.into(), false)?;
            s.open(&movie)?;
            println!("{}", s.paste(&to)?);
            s.save(out.as_deref().unwrap_or(&movie), &SaveOptions::default())?;
        }
        Cmd::Title { movie, title, out } => {
            s.open(&movie)?;
            s.editor()?.run(&mut SceneCommand::Title(title))?;
            s.save(out.as_deref().unwrap_or(&movie), &SaveOptions::default())?;
        }
        Cmd::Run {
            script,
            input,
            out,
            discard,
        } => {
            s.discard = discard;
            let text = if script.as_os_str() == "-" {
                std::io::read_to_string(std::io::stdin())
                    .map_err(|e| Fail(format!("standard input: {e}")))?
            } else {
                String::from_utf8(read(&script)?)
                    .map_err(|_| Fail(format!("{}: not UTF-8", script.display())))?
            };
            if let Some(i) = input {
                s.open(&i)?;
            }
            let res = s.run_script(&text);
            print!("{}", s.out);
            res?;
            if let Some(o) = out {
                s.save(&o, &SaveOptions::default())?;
            }
            s.check_unsaved()?;
        }
        Cmd::Info { movie, json } => {
            let doc = MovieDoc::open(read(&movie)?)?;
            if json {
                let v = info_json(&doc, lib.as_deref())?;
                println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
            } else {
                print!("{}", info_text(&doc, lib.as_deref())?);
            }
        }
        Cmd::Check { movie } => {
            let lib = lib.ok_or_else(|| Fail("check needs the content (--content)".into()))?;
            let (pictures, warnings, digest) = play_check(&lib, read(&movie)?)?;
            for w in &warnings {
                eprintln!("warning: {w}");
            }
            println!(
                "{pictures} pictures, {} warnings, digest {digest:016x}",
                warnings.len()
            );
            if !warnings.is_empty() {
                return Err(Fail("playback had warnings".into()));
            }
        }
        Cmd::Thumbs { movie, dir, redraw } => {
            let mut doc = MovieDoc::open(read(&movie)?)?;
            if redraw {
                let lib = lib.ok_or_else(|| Fail("--redraw needs the content".into()))?;
                for i in 0..doc.scene_count() {
                    doc.mark_scene_dirty(i)?;
                }
                let (drawn, warnings) = mm_edit::thumb::redraw_thumbnails(&doc, &lib)?;
                for w in warnings {
                    eprintln!("mmedit: warning: {w}");
                }
                doc = drawn;
            }
            std::fs::create_dir_all(&dir).map_err(|e| Fail(format!("{}: {e}", dir.display())))?;
            let pal = mm_image::Palette::studio();
            for i in 0..doc.scene_count() {
                let data = match &doc.scene(i).map(|s| s.thumbnail.clone()) {
                    Some(mm_edit::Thumb::Fresh(b)) => b.clone(),
                    _ => match doc.scene_info(i)?.thumbnail {
                        Some(id) => doc.chunks().data(id)?.into_owned(),
                        None => {
                            eprintln!("scene {i}: no thumbnail");
                            continue;
                        }
                    },
                };
                let img = mm_image::Mbmp::parse(&data)?.to_image().to_rgba_image(&pal);
                let path = dir.join(format!("scene{i:02}.png"));
                mm_image::png::save_rgba(&path, &img)?;
                println!("{}", path.display());
            }
        }
    }
    Ok(())
}

fn main() -> ExitCode {
    // The command-line parser for this many subcommands needs more stack in a debug
    // build than Windows gives the main thread (1 MB), so everything runs on a thread
    // with a larger one.
    let worker =
        std::thread::Builder::new()
            .stack_size(16 << 20)
            .spawn(|| match run(Cli::parse()) {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("mmedit: {e}");
                    ExitCode::FAILURE
                }
            });
    match worker.map(|h| h.join()) {
        Ok(Ok(code)) => code,
        Ok(Err(p)) => std::panic::resume_unwind(p),
        Err(e) => {
            eprintln!("mmedit: can't start: {e}");
            ExitCode::FAILURE
        }
    }
}
