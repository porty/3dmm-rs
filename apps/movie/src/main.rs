//! `mmmovie` — inspect, dump and render 3D Movie Maker movies (`.3mm`).
//!
//! * `info`: title, scenes, actors, text boxes, sounds, pauses and the playback timeline.
//! * `dump`: the whole decoded structure as text or JSON.
//! * `render`: PNG frames + an ffmpeg concat timeline, events, and the sounds used.
//! * `video`: an mp4 (or anything ffmpeg writes) with the movie's sound.
//! * `audio`: the movie's sound as a WAVE file.
//! * `diff`: compare two movies semantically (and, with `--play`, picture by picture).

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use clap::{Parser, Subcommand};
use mm_chunky::ChunkyFile;
use mm_content::Library;
use mm_movie::{Movie, MovieFile};
use mm_movie_cli::edition::EditionArgs;
use mm_movie_cli::media::{self, VideoOptions};
use mm_movie_cli::{
    AudioEngine, CodecArg, Preset, RenderArgs, Res, audio, dump, info, out, output,
};

#[derive(Parser)]
#[command(
    name = "mmmovie",
    version,
    about = "3D Movie Maker movies (.3mm, and v3DMM's .vmm): inspect, dump, render to PNG frames or video"
)]
struct Cli {
    /// The 3D Movie Maker content: the CD (its drive or mount point), an ISO image of it,
    /// or an installed `3D Movie Maker` folder. Found by itself when it is next to the
    /// programs, remembered in the settings file, on a CD in a drive, or in
    /// $MM_CONTENT_DIR. Repeat to add content packs or add-on product directories (also
    /// $MM_EXTRA_CONTENT).
    #[arg(long, global = true, value_name = "PATH")]
    content: Vec<PathBuf>,
    #[command(flatten)]
    edition: EditionArgs,
    #[command(subcommand)]
    cmd: Cmd,
}

/// `--edition` and `--voices`, for [`try_library`].
static EDITION: std::sync::OnceLock<EditionArgs> = std::sync::OnceLock::new();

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
    /// Play the movie and encode a video with ffmpeg (sound mixed in)
    ///
    /// Needs ffmpeg on PATH (or FFMPEG=path). The pictures are sampled at a constant
    /// frame rate from the exact timeline (with --smooth, the actors' motion is blended
    /// between 3DMM's 6 frames a second), rendered on all cores at any size and encoded
    /// with the chosen codec; --png-sequence writes PNG frames and audio.wav instead.
    /// Presets set everything at once, and any option given explicitly wins:
    /// faithful (8-bit, 544x306, 30 fps), smooth-1080p, smooth-4k. See docs/export.md.
    ///
    /// The sounds are mixed with their volumes, loops, cut-offs and the end-of-movie
    /// fade into an audio track exactly as long as the timeline, by the built-in engine
    /// (default) or by ffmpeg (--audio-engine ffmpeg). MIDI music needs a General MIDI
    /// SoundFont (--soundfont, MM_SOUNDFONT, or found in /usr/share/soundfonts and other
    /// usual places; see scripts/get-soundfont.sh); the ffmpeg engine also needs
    /// FluidSynth (on PATH, or FLUIDSYNTH=path). Without them the music is left out (the
    /// reason is printed), and with --work DIR it is kept as standard MIDI files in
    /// DIR/sounds/. If mixing fails the video is made silent. Selection options are as
    /// for `render`.
    Video {
        #[command(flatten)]
        args: RenderArgs,
        /// Output video file (e.g. movie.mp4), or directory with --png-sequence
        #[arg(short, long)]
        output: PathBuf,
        /// Defaults for the options below and the rendering options
        #[arg(long, value_enum)]
        preset: Option<Preset>,
        /// Video frame rate [default: 30; 24 for the smooth presets]
        #[arg(long)]
        fps: Option<f64>,
        /// Blend the actors' motion between 3DMM's frames (smooth motion)
        #[arg(long, overrides_with = "no_smooth")]
        smooth: bool,
        /// No smooth motion (each 3DMM frame held), even with a smooth preset
        #[arg(long)]
        no_smooth: bool,
        /// Video codec [default: h264; h265 for smooth-4k]
        #[arg(long, value_enum)]
        codec: Option<CodecArg>,
        /// Quality, lower is better (CRF; default 18 for H.264, 20 for H.265, 31 for VP9,
        /// 30 for AV1; ignored by ProRes and FFV1)
        #[arg(long)]
        crf: Option<u32>,
        /// Encoder pixel format [default: yuv420p; yuv422p10le for ProRes, yuv444p for
        /// FFV1]
        #[arg(long, value_name = "FMT")]
        pix_fmt: Option<String>,
        /// Write OUTPUT as a directory of PNG frames (frame_000000.png...) and audio.wav
        #[arg(long)]
        png_sequence: bool,
        /// Render threads [default: all cores, within an 8 GiB memory budget]
        #[arg(long, default_value_t = 0)]
        threads: usize,
        /// Keep the extracted sounds, mixed audio and events in this directory, which
        /// must be new or empty (default: a private temporary directory, removed
        /// afterwards)
        #[arg(long, value_name = "DIR")]
        work: Option<PathBuf>,
        /// No audio track
        #[arg(long)]
        no_audio: bool,
        /// General MIDI SoundFont (.sf2; .sf3 with the ffmpeg engine) for the MIDI music
        #[arg(long, value_name = "FILE")]
        soundfont: Option<PathBuf>,
        /// What mixes the audio track
        #[arg(long, value_enum, default_value_t = AudioEngine::Native)]
        audio_engine: AudioEngine,
    },
    /// Compare two movies semantically; fails if they differ
    ///
    /// Two saves of one movie can number their chunks differently, renumber actors and
    /// text boxes, lay out groups differently and keep different garbage bytes, and still
    /// be the same movie. This compares what matters, one line per difference: the
    /// decoded structures (title, roll call, sources, user sounds, each scene's header,
    /// events, actors with routes and events, text boxes with their rich text) with chunk
    /// numbers, child ids and start-event frame garbage cleared, then the chunks the
    /// decoder does not interpret (thumbnails, sound data, embedded templates, unknown
    /// chunks) by their (tag, child id) path from MVIE. With --play (needs content) both
    /// movies are also played and every picture, pose and sound cue compared.
    Diff {
        /// The first movie (.3mm)
        left: PathBuf,
        /// The second movie (.3mm)
        right: PathBuf,
        /// Also play both and compare every picture
        #[arg(long)]
        play: bool,
    },
    /// Play the movie and write its sound as a WAVE file (44.1 kHz, 16-bit stereo)
    ///
    /// The built-in engine's mix, as in `video`: exactly as long as the selection.
    /// Selection options are as for `render` (rendering options are ignored).
    Audio {
        #[command(flatten)]
        args: RenderArgs,
        /// Output WAVE file
        #[arg(short, long)]
        output: PathBuf,
        /// General MIDI SoundFont (.sf2) for the MIDI music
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
    let _ = EDITION.set(cli.edition);
    match cli.cmd {
        Cmd::Info { movie } => {
            let bytes = read_movie(&movie)?;
            let (lib, why) = match try_library(&cli.content) {
                Ok(l) => (Some(l), None),
                Err(e) => (None, Some(e)),
            };
            info::info(&movie, bytes, lib.as_ref(), why.as_deref())
        }
        Cmd::Dump { movie, json } => {
            let bytes = read_movie(&movie)?;
            let (_, mf) = MovieFile::from_bytes(movie_part(bytes))
                .map_err(|e| format!("{}: {e}", movie.display()))?;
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
            check_settings(&args, None)?;
            let lib = library(&cli.content)?;
            let movie = load_movie(&lib, &args.movie)?;
            output::render_cmd(movie, &args, &output)
        }
        Cmd::Video {
            args,
            output,
            preset,
            fps,
            smooth,
            no_smooth,
            codec,
            crf,
            pix_fmt,
            png_sequence,
            threads,
            work,
            no_audio,
            soundfont,
            audio_engine,
        } => {
            let v = VideoOptions {
                preset,
                fps,
                smooth: if no_smooth {
                    Some(false)
                } else if smooth {
                    Some(true)
                } else {
                    None
                },
                codec,
                crf,
                pix_fmt,
                png_sequence,
                threads,
                work,
                audio: !no_audio,
                soundfont,
                engine: audio_engine,
                ctrl_c: true,
            };
            check_settings(&args, preset)?;
            let lib = library(&cli.content)?;
            let movie = load_movie(&lib, &args.movie)?;
            let mut printer = output::progress_printer("video", "frames");
            media::video_cmd(movie, &args, &output, &v, &mut |p| {
                if let media::VideoProgress::Frames(p) = p {
                    printer(p.frames_done, p.frames_total);
                }
            })?;
            Ok(())
        }
        Cmd::Diff { left, right, play } => {
            let parse = |p: &Path| -> Res<ChunkyFile> {
                ChunkyFile::from_bytes(movie_part(read_movie(p)?))
                    .map_err(|e| format!("{}: {e}", p.display()))
            };
            let (a, b) = (parse(&left)?, parse(&right)?);
            let mut diffs =
                mm_edit::semantic_diff(&a, &b).map_err(|e| format!("not a movie: {e}"))?;
            if play {
                let lib = library(&cli.content)?;
                let (a, b) = (load_movie(&lib, &left)?, load_movie(&lib, &right)?);
                diffs.extend(mm_edit::playback_diff(a, b));
            }
            for d in &diffs {
                out!("{d}");
            }
            match diffs.len() {
                0 => {
                    out!("same movie");
                    Ok(())
                }
                n => Err(format!("{n} difference{}", if n == 1 { "" } else { "s" })),
            }
        }
        Cmd::Audio {
            args,
            output,
            soundfont,
        } => {
            let lib = library(&cli.content)?;
            let movie = load_movie(&lib, &args.movie)?;
            audio::audio_cmd(movie, &args, &output, soundfont.as_deref())
        }
    }
}

/// Refuse a size x --ss combination the renderer cannot allocate (instead of black
/// frames).
fn check_settings(args: &RenderArgs, preset: Option<Preset>) -> Res<()> {
    args.settings(preset)
        .validate()
        .map_err(|e| format!("render settings: {e}"))
}

fn read_movie(path: &Path) -> Res<Vec<u8>> {
    std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))
}

/// The movie itself: a `.vmm`'s chunky file (its expansions left out), a `.3mm` whole.
fn movie_part(mut bytes: Vec<u8>) -> Vec<u8> {
    if let Ok(r) = mm_movie::vmm::movie_range(&bytes) {
        bytes.truncate(r.end);
        bytes.drain(..r.start);
    }
    bytes
}

/// The content library, or why there is none.
fn try_library(dirs: &[PathBuf]) -> Res<Library> {
    let choice = EDITION.get().copied().unwrap_or_default().choice();
    let (lib, _, used) = mm_content::locate::open_content_as(dirs, choice)?;
    mm_movie_cli::edition::report("mmmovie", &used);
    Ok(lib)
}

fn library(dirs: &[PathBuf]) -> Res<Library> {
    try_library(dirs)
}

/// Load a `.3mm`, or a `.vmm` with the expansions it carries (`mm_movie::vmm`).
fn load_movie(lib: &Library, path: &Path) -> Res<Arc<Movie>> {
    let bytes = read_movie(path)?;
    let o = mm_movie::vmm::open(lib, bytes).map_err(|e| format!("{}: {e}", path.display()))?;
    if let Some(v) = &o.vmm {
        for n in v.notes() {
            eprintln!("mmmovie: v3dmm: {n}");
        }
    }
    o.movie
        .require_products(o.library(lib))
        .map_err(|e| format!("{}: {e}", path.display()))?;
    let m = o.movie;
    for w in &m.data.warnings {
        eprintln!("mmmovie: decode warning: {w}");
    }
    for w in &m.warnings {
        eprintln!("mmmovie: load warning: {w}");
    }
    Ok(Arc::new(m))
}
