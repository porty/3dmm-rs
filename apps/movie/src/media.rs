//! `video`: encode the played pictures with ffmpeg, with the WAVE sounds mixed in.
//!
//! The audio is mixed first, in a separate ffmpeg run, into `audio.wav` (44.1 kHz
//! stereo, exactly as long as the video): each cue is trimmed to when it is heard
//! (`atrim`, looping inputs with `-stream_loop -1`), scaled (`volume`), delayed
//! (`adelay`) and summed (`amix`, not normalised), then the end-of-movie fade is
//! applied (`afade`). MIDI (Kauai MIDS) cues are converted to standard MIDI files and,
//! when FluidSynth and a General MIDI SoundFont are found ([`crate::synth`]), rendered
//! to WAVE and mixed the same way; otherwise they are left out (the reason is printed).
//! If the audio step fails, the video is made without sound.
//!
//! Then raw RGBA pictures are piped to ffmpeg (libx264, yuv420p); each picture is
//! repeated for as many video frames as its time span covers, frame boundaries rounded
//! from exact times, so the video lasts the total duration rounded to a frame.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::Arc;
use std::time::Instant;

use mm_image::RgbaImage;
use mm_movie::Movie;

use crate::output::{self, CueSpan, PictureSink, SoundFile};
use crate::{RenderArgs, Res, out};

pub struct VideoOptions {
    pub fps: f64,
    pub work: Option<PathBuf>,
    pub audio: bool,
    pub crf: u32,
    /// SoundFont for MIDI music (else `$MM_SOUNDFONT` or the usual places).
    pub soundfont: Option<PathBuf>,
}

fn ffmpeg() -> Res<PathBuf> {
    let exe = if cfg!(windows) {
        "ffmpeg.exe"
    } else {
        "ffmpeg"
    };
    // Absolute, because the audio mix runs in the work directory.
    let abs = |p: PathBuf| std::path::absolute(&p).unwrap_or(p);
    if let Some(p) = std::env::var_os("FFMPEG") {
        let p = abs(PathBuf::from(p));
        if !p.is_file() {
            return Err(format!("FFMPEG={}: no such file", p.display()));
        }
        return Ok(p);
    }
    for dir in std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()) {
        let p = dir.join(exe);
        if p.is_file() {
            return Ok(abs(p));
        }
    }
    Err(
        "ffmpeg not found on PATH (install ffmpeg, or set FFMPEG to its path); \
         `mmmovie render` writes PNG frames and a timeline.ffconcat without it"
            .into(),
    )
}

/// Seconds with enough digits for sample accuracy.
fn sec(ms: f64) -> String {
    format!("{:.6}", ms / 1000.0)
}

const RATE: f64 = 44100.0;

/// The ffmpeg arguments that mix `spans` into `out` (`None` if nothing is mixable).
pub fn audio_args(
    spans: &[CueSpan],
    files: &std::collections::BTreeMap<String, SoundFile>,
    total_ms: f64,
    fade: Option<(f64, f64)>,
    base: &Path,
    out: &Path,
) -> Option<Vec<String>> {
    let mut args: Vec<String> = vec![
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-nostdin".into(),
        "-y".into(),
    ];
    let mut chains = Vec::new();
    let mut n = 0usize;
    for sp in spans {
        let Some(f) = files.get(&output::sound_key(&sp.cue)) else {
            continue;
        };
        let path = match (&f.synth, f.wave) {
            (_, true) => &f.raw,
            (Some(w), false) => w,
            (None, false) => continue,
        };
        if sp.cue.volume <= 0.0 {
            continue;
        }
        if sp.cue.looping {
            args.extend(["-stream_loop".into(), "-1".into()]);
        }
        // Relative to the work directory ffmpeg runs in, to keep the command line short.
        let input = path.strip_prefix(base).unwrap_or(path);
        args.extend(["-i".into(), input.to_string_lossy().into_owned()]);
        let delay = ((sp.start / 1000.0) * RATE).round() as i64;
        chains.push(format!(
            "[{n}:a]atrim=start={}:duration={},asetpts=PTS-STARTPTS,\
             aformat=sample_fmts=fltp:sample_rates=44100:channel_layouts=stereo,\
             volume={:.4},adelay=delays={delay}S:all=1[a{n}]",
            sec(sp.offset_ms),
            sec(sp.end - sp.start),
            sp.cue.volume
        ));
        n += 1;
    }
    if n == 0 {
        return None;
    }
    let mut graph = chains.join(";");
    graph.push(';');
    for i in 0..n {
        graph.push_str(&format!("[a{i}]"));
    }
    graph.push_str(&format!(
        "amix=inputs={n}:duration=longest:dropout_transition=0:normalize=0,\
         apad=whole_dur={},atrim=duration={}",
        sec(total_ms),
        sec(total_ms)
    ));
    if let Some((st, d)) = fade
        && st < total_ms
    {
        graph.push_str(&format!(
            ",afade=t=out:st={}:d={}",
            sec(st.max(0.0)),
            sec(d)
        ));
    }
    graph.push_str("[out]");
    args.extend([
        "-filter_complex".into(),
        graph,
        "-map".into(),
        "[out]".into(),
        "-ar".into(),
        "44100".into(),
        "-c:a".into(),
        "pcm_s16le".into(),
        out.to_string_lossy().into_owned(),
    ]);
    Some(args)
}

struct VideoSink {
    stdin: Option<ChildStdin>,
    fps: f64,
    frames: u64,
}

impl VideoSink {
    fn frame_at(&self, ms: f64) -> i64 {
        (ms * self.fps / 1000.0).round() as i64
    }
}

impl PictureSink for VideoSink {
    fn picture(&mut self, img: &RgbaImage, start: f64, end: f64) -> Res<()> {
        let n = self.frame_at(end) - self.frame_at(start);
        let Some(w) = self.stdin.as_mut() else {
            return Err("ffmpeg input closed".into());
        };
        for _ in 0..n.max(0) {
            w.write_all(&img.rgba)
                .map_err(|e| format!("writing to ffmpeg: {e} (see its messages above)"))?;
            self.frames += 1;
        }
        Ok(())
    }
}

struct WorkDir {
    path: PathBuf,
    remove: bool,
}

impl Drop for WorkDir {
    fn drop(&mut self) {
        if self.remove {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }
}

fn wait_ffmpeg(mut child: Child, what: &str) -> Res<()> {
    let st = child
        .wait()
        .map_err(|e| format!("{what}: waiting for ffmpeg: {e}"))?;
    if st.success() {
        Ok(())
    } else {
        Err(format!("{what}: ffmpeg failed ({st})"))
    }
}

/// Mix the audio; `Ok(None)` when there is nothing to mix.
fn mix_audio(
    ff: &Path,
    plan: &output::Plan,
    spans: &[CueSpan],
    files: &std::collections::BTreeMap<String, SoundFile>,
    work: &Path,
) -> Res<Option<PathBuf>> {
    let fade = plan
        .selected()
        .iter()
        .find_map(|f| f.fade_out)
        .map(|fo| (fo.start_ms - plan.w0, fo.duration_ms));
    let wav = work.join("audio.wav");
    let Some(args) = audio_args(
        spans,
        files,
        plan.total_ms,
        fade,
        work,
        Path::new("audio.wav"),
    ) else {
        return Ok(None);
    };
    let script = work.join("audio-ffmpeg-args.txt");
    let _ = std::fs::write(&script, args.join("\n"));
    let child = Command::new(ff)
        .args(&args)
        .current_dir(work)
        .stdin(Stdio::null())
        .spawn()
        .map_err(|e| format!("starting {}: {e}", ff.display()))?;
    wait_ffmpeg(child, "audio mix")?;
    Ok(Some(wav))
}

/// Render every MIDI sound of `files` to WAVE next to its .mid. Returns how many, or why
/// none could be.
fn synthesize_midi(
    files: &mut std::collections::BTreeMap<String, SoundFile>,
    soundfont: Option<&Path>,
) -> Result<usize, String> {
    let fs = crate::synth::fluidsynth()
        .ok_or("fluidsynth not found on PATH (install FluidSynth, or set FLUIDSYNTH)")?;
    let sf = crate::synth::soundfont(soundfont)?;
    let mut n = 0;
    let mut errors = Vec::new();
    for f in files.values_mut() {
        let Some(mid) = &f.smf else { continue };
        let wav = mid.with_extension("mid.wav");
        match crate::synth::render(&fs, &sf, mid, &wav) {
            Ok(()) => {
                f.synth = Some(wav);
                n += 1;
            }
            Err(e) => errors.push(e),
        }
    }
    if n == 0 && !errors.is_empty() {
        return Err(errors.join("; "));
    }
    for e in errors {
        eprintln!("mmmovie: warning: {e}");
    }
    Ok(n)
}

pub fn video_cmd(movie: Arc<Movie>, args: &RenderArgs, output: &Path, v: &VideoOptions) -> Res<()> {
    let started = Instant::now();
    let ff = ffmpeg()?;
    let plan = output::plan(&movie, args)?;
    let work = match &v.work {
        Some(p) => WorkDir {
            path: p.clone(),
            remove: false,
        },
        None => WorkDir {
            path: std::env::temp_dir().join(format!("mmmovie-{}", std::process::id())),
            remove: true,
        },
    };
    std::fs::create_dir_all(&work.path).map_err(|e| format!("{}: {e}", work.path.display()))?;
    let spans = output::cue_spans(&plan);
    let mut files = output::write_sounds(
        &spans,
        &work.path.join("sounds"),
        &work.path.join("sounds.tsv"),
    )?;
    let _ = std::fs::write(
        work.path.join("events.txt"),
        output::events_text(&movie, &plan, &spans),
    );

    let mut midi_names: Vec<String> = spans
        .iter()
        .filter_map(|s| files.get(&output::sound_key(&s.cue)))
        .filter(|f| f.smf.is_some())
        .map(|f| f.name.clone())
        .collect();
    midi_names.sort_unstable();
    midi_names.dedup();
    let mut midi_left_out = 0usize;
    let mut audio: Option<PathBuf> = None;
    if v.audio {
        if !midi_names.is_empty() {
            match synthesize_midi(&mut files, v.soundfont.as_deref()) {
                Ok(n) => out!("MIDI: {n} sound(s) synthesized with FluidSynth"),
                Err(why) => {
                    midi_left_out = midi_names.len();
                    eprintln!(
                        "mmmovie: MIDI music is not in the video ({why}): {}{}",
                        midi_names.join(", "),
                        if v.work.is_some() {
                            " (converted .mid files are in the work directory's sounds/)"
                        } else {
                            " (use --work DIR to keep converted .mid files)"
                        }
                    );
                }
            }
        }
        match mix_audio(&ff, &plan, &spans, &files, &work.path) {
            Ok(Some(p)) => audio = Some(p),
            Ok(None) => eprintln!("mmmovie: no sounds in the selection; video without audio"),
            Err(e) => eprintln!("mmmovie: warning: {e}; making the video without audio"),
        }
    }

    let settings = output::settings(args);
    let (w, h) = (
        mm_movie::render::STAGE.0 * settings.scale,
        mm_movie::render::STAGE.1 * settings.scale,
    );
    let mut cmd = Command::new(&ff);
    cmd.args(["-hide_banner", "-loglevel", "error", "-y"])
        .args(["-f", "rawvideo", "-pix_fmt", "rgba", "-s"])
        .arg(format!("{w}x{h}"))
        .arg("-r")
        .arg(format!("{}", v.fps))
        .args(["-i", "-"]);
    if let Some(a) = &audio {
        cmd.arg("-i").arg(a).args(["-map", "0:v", "-map", "1:a"]);
        cmd.args(["-c:a", "aac", "-b:a", "192k"]);
    }
    cmd.args([
        "-c:v", "libx264", "-pix_fmt", "yuv420p", "-preset", "medium",
    ])
    .arg("-crf")
    .arg(v.crf.min(51).to_string())
    .args(["-movflags", "+faststart"])
    .arg(output)
    .stdin(Stdio::piped());
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("starting {}: {e}", ff.display()))?;
    let mut sink = VideoSink {
        stdin: child.stdin.take(),
        fps: v.fps,
        frames: 0,
    };
    let res = output::play(
        &movie,
        &plan,
        settings,
        args.transition_fps.unwrap_or(v.fps).clamp(1.0, 240.0),
        &mut sink,
        output::progress_printer("video"),
    );
    drop(sink.stdin.take());
    let done = wait_ffmpeg(child, "video");
    let stats = res?;
    done?;
    output::report_play(&stats);
    out!(
        "{}: {} pictures played, {} video frames at {} fps ({:.3} s, timeline {:.3} s){} -> {}",
        movie.title(),
        stats.played,
        sink.frames,
        v.fps,
        sink.frames as f64 / v.fps,
        plan.total_ms / 1000.0,
        match &audio {
            Some(_) => format!(
                ", audio: {} cues mixed",
                spans
                    .iter()
                    .filter(|s| files
                        .get(&output::sound_key(&s.cue))
                        .is_some_and(|f| f.wave || f.synth.is_some()))
                    .count()
            ),
            None => ", no audio".into(),
        },
        output.display()
    );
    if midi_left_out > 0 && audio.is_some() {
        out!("note: {midi_left_out} MIDI sound(s) left out of the audio");
    }
    out!("took {:.1} s", started.elapsed().as_secs_f64());
    Ok(())
}
