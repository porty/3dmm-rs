//! `mmmovie` — inspect, dump and render 3D Movie Maker movies (`.3mm`).
//!
//! * `info`: title, scenes, actors, text boxes, sounds, pauses and the playback timeline.
//! * `dump`: the whole decoded structure as text or JSON.
//! * `render`: PNG frames + an ffmpeg concat timeline, events, and the sounds used.
//! * `video`: an mp4 (or anything ffmpeg writes) with the mixed WAVE sounds.

mod dump;
mod info;
mod media;
mod midi;
mod output;
mod proc;
mod synth;

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use clap::{Parser, Subcommand, ValueEnum};
use mm_content::Library;
use mm_movie::{Movie, MovieFile};

type Res<T> = Result<T, String>;

/// `println!` that exits quietly when stdout is closed (e.g. piped to `head`).
macro_rules! out {
    ($($t:tt)*) => {{
        use std::io::Write as _;
        if let Err(e) = writeln!(std::io::stdout().lock(), $($t)*) {
            if e.kind() == std::io::ErrorKind::BrokenPipe {
                std::process::exit(0);
            }
        }
    }};
}
pub(crate) use out;

#[derive(Parser)]
#[command(
    name = "mmmovie",
    version,
    about = "3D Movie Maker movies (.3mm): inspect, dump, render to PNG frames or video"
)]
struct Cli {
    /// Content directory (a product directory, `3D Movie Maker`'s parent or a
    /// `Microsoft Kids` tree). Defaults to $MM_CONTENT_DIR.
    #[arg(long, global = true, value_name = "DIR")]
    content: Option<PathBuf>,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
enum ModeArg {
    /// 8-bit, like 3DMM
    Faithful,
    /// Truecolor with filtered textures
    Smooth,
}

/// Options shared by `render` and `video`.
#[derive(clap::Args, Clone)]
struct RenderArgs {
    /// The movie (.3mm)
    movie: PathBuf,
    /// Only this scene (0-based)
    #[arg(long)]
    scene: Option<usize>,
    /// First scene frame (nfrm) with --scene, else first picture index (0-based)
    #[arg(long)]
    from: Option<i64>,
    /// Last scene frame (nfrm) with --scene, else last picture index (inclusive)
    #[arg(long)]
    to: Option<i64>,
    /// Output scale (544x306 times N)
    #[arg(long, default_value_t = 1, value_parser = clap::value_parser!(u32).range(1..=8))]
    scale: u32,
    /// Rendering mode
    #[arg(long, value_enum, default_value_t = ModeArg::Faithful)]
    mode: ModeArg,
    /// Supersampling of the 3-D part
    #[arg(long = "ss", default_value_t = 1, value_parser = clap::value_parser!(u32).range(1..=4))]
    supersample: u32,
    /// Don't draw text boxes
    #[arg(long)]
    no_text: bool,
    /// How long "wait for a click" pauses last, in seconds
    #[arg(long, default_value_t = 3.0)]
    click_pause: f64,
    /// Pictures per second synthesized for dissolves and fades (default: 15 for
    /// `render`, the video frame rate for `video`)
    #[arg(long)]
    transition_fps: Option<f64>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Show a summary: scenes, actors, text boxes, sounds, pauses, timeline
    Info {
        /// The movie (.3mm)
        movie: PathBuf,
    },
    /// Print the whole decoded structure (text, or JSON with --json)
    Dump {
        /// The movie (.3mm)
        movie: PathBuf,
        /// Write JSON instead of text
        #[arg(long)]
        json: bool,
    },
    /// Play the movie and write PNG frames, an ffmpeg concat timeline, events and sounds
    ///
    /// Writes DIR/frames/f000000.png..., DIR/timeline.ffconcat (each picture with its
    /// exact duration; identical consecutive pictures are merged, dissolves and fades
    /// are synthesized), DIR/events.txt (transitions, pauses, sound cues, text boxes)
    /// and DIR/sounds/ with the sounds heard (WAVE as .wav; Kauai MIDI streams as raw
    /// .mids plus a converted standard .mid) indexed in DIR/sounds.tsv.
    ///
    /// Make a video yourself with e.g.
    /// `ffmpeg -f concat -i DIR/timeline.ffconcat -fps_mode vfr -pix_fmt yuv420p out.mp4`.
    ///
    /// Selection: --scene N keeps scene N's pictures, narrowed by --from/--to to its
    /// frame numbers (nfrm, inclusive); without --scene, --from/--to are movie-wide
    /// picture indices (0-based, inclusive). Durations are kept as played; a first
    /// picture that comes in with a transition transitions from black.
    Render {
        #[command(flatten)]
        args: RenderArgs,
        /// Output directory
        #[arg(short, long)]
        output: PathBuf,
    },
    /// Play the movie and encode a video with ffmpeg (sounds mixed in)
    ///
    /// Needs ffmpeg on PATH (or FFMPEG=path). The sounds are mixed with their volumes,
    /// loops, cut-offs and the end-of-movie fade into an audio track. MIDI music is
    /// synthesized with FluidSynth (on PATH, or FLUIDSYNTH=path) and a General MIDI
    /// SoundFont (--soundfont, MM_SOUNDFONT, or found in /usr/share/soundfonts and other
    /// usual places); without them it is left out, and with --work DIR it is kept as
    /// standard MIDI files in DIR/sounds/. If mixing fails the video is made silent.
    /// Selection options are as for `render`.
    Video {
        #[command(flatten)]
        args: RenderArgs,
        /// Output video file (e.g. movie.mp4)
        #[arg(short, long)]
        output: PathBuf,
        /// Video frame rate
        #[arg(long, default_value_t = 30.0)]
        fps: f64,
        /// Keep the extracted sounds, mixed audio and events in this directory, which
        /// must be new or empty (default: a private temporary directory, removed
        /// afterwards)
        #[arg(long, value_name = "DIR")]
        work: Option<PathBuf>,
        /// No audio track
        #[arg(long)]
        no_audio: bool,
        /// x264 quality (CRF, lower is better)
        #[arg(long, default_value_t = 18)]
        crf: u32,
        /// General MIDI SoundFont (.sf2/.sf3) for the MIDI music
        #[arg(long, value_name = "FILE")]
        soundfont: Option<PathBuf>,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("mmmovie: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run(cli: Cli) -> Res<()> {
    match cli.cmd {
        Cmd::Info { movie } => {
            let bytes = read_movie(&movie)?;
            let (lib, why) = match try_library(cli.content.as_deref()) {
                Ok(l) => (Some(l), None),
                Err(e) => (None, Some(e)),
            };
            info::info(&movie, bytes, lib.as_ref(), why.as_deref())
        }
        Cmd::Dump { movie, json } => {
            let bytes = read_movie(&movie)?;
            let (_, mf) =
                MovieFile::from_bytes(bytes).map_err(|e| format!("{}: {e}", movie.display()))?;
            let v = dump::movie_json(&mf);
            if json {
                let s = serde_json::to_string_pretty(&v).map_err(|e| e.to_string())?;
                out!("{s}");
            } else {
                let mut s = String::new();
                dump::write_text(&mut s, &v, 0);
                use std::io::Write as _;
                if let Err(e) = std::io::stdout().lock().write_all(s.as_bytes())
                    && e.kind() != std::io::ErrorKind::BrokenPipe
                {
                    return Err(e.to_string());
                }
            }
            Ok(())
        }
        Cmd::Render { args, output } => {
            check_settings(&args)?;
            let lib = library(cli.content.as_deref())?;
            let movie = load_movie(&lib, &args.movie)?;
            output::render_cmd(movie, &args, &output)
        }
        Cmd::Video {
            args,
            output,
            fps,
            work,
            no_audio,
            crf,
            soundfont,
        } => {
            if !(1.0..=240.0).contains(&fps) {
                return Err(format!("--fps {fps}: must be between 1 and 240"));
            }
            check_settings(&args)?;
            let lib = library(cli.content.as_deref())?;
            let movie = load_movie(&lib, &args.movie)?;
            let v = media::VideoOptions {
                fps,
                work,
                audio: !no_audio,
                crf,
                soundfont,
            };
            media::video_cmd(movie, &args, &output, &v)
        }
    }
}

/// Refuse a --scale x --ss combination the renderer cannot allocate (instead of black
/// frames).
fn check_settings(args: &RenderArgs) -> Res<()> {
    output::settings(args)
        .validate()
        .map_err(|e| format!("--scale {} --ss {}: {e}", args.scale, args.supersample))
}

fn read_movie(path: &Path) -> Res<Vec<u8>> {
    std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))
}

/// The content library, or why there is none.
fn try_library(dir: Option<&Path>) -> Res<Library> {
    match dir {
        Some(d) => Library::open_dir(d).map_err(|e| format!("{}: {e}", d.display())),
        None => match std::env::var_os("MM_CONTENT_DIR") {
            Some(_) => Library::from_env().map_err(|e| e.to_string()),
            None => Err("no content directory (use --content DIR or set MM_CONTENT_DIR)".into()),
        },
    }
}

fn library(dir: Option<&Path>) -> Res<Library> {
    try_library(dir).map_err(|e| format!("content needed: {e}"))
}

fn load_movie(lib: &Library, path: &Path) -> Res<Arc<Movie>> {
    let bytes = read_movie(path)?;
    let m = Movie::load_bytes(lib, bytes).map_err(|e| format!("{}: {e}", path.display()))?;
    for w in &m.data.warnings {
        eprintln!("mmmovie: decode warning: {w}");
    }
    for w in &m.warnings {
        eprintln!("mmmovie: load warning: {w}");
    }
    Ok(Arc::new(m))
}
