//! `video`: encode the played pictures with ffmpeg, with the sound mixed in.
//!
//! The audio track comes from the built-in engine ([`crate::audio`], the default) or,
//! with `--audio-engine ffmpeg`, from ffmpeg itself: the audio is mixed first, in
//! separate ffmpeg runs, into `audio.wav` (44.1 kHz
//! stereo, exactly as long as the video): each cue is trimmed to when it is heard
//! (`atrim`, looping inputs with `-stream_loop -1`), scaled (`volume`), delayed
//! (`adelay`) and summed (`amix`, not normalised), then the end-of-movie fade is
//! applied (`afade`). Each sound file is opened once per run (`asplit` feeds its cues),
//! and at most [`BATCH`] cues go into one run: more are mixed in groups into float WAVE
//! files first, which are then mixed the same way, so a movie with thousands of cues
//! never hits file-descriptor or command-line limits. MIDI (Kauai MIDS) cues are
//! converted to standard MIDI files, cut to the part that is heard and, when FluidSynth
//! and a General MIDI SoundFont are found ([`crate::synth`]), rendered to WAVE and mixed
//! the same way; otherwise they are left out (the reason is printed). If the audio step
//! fails, the video is made without sound.
//!
//! Then raw RGBA pictures are piped to ffmpeg (libx264, yuv420p); each picture is
//! repeated for as many video frames as its time span covers, frame boundaries rounded
//! from exact times, so the video lasts the total duration rounded to a frame.
//!
//! Every child process runs under a watchdog ([`crate::proc`]): a time allowance
//! proportional to the media length, an output size cap for FluidSynth, and Ctrl-C. The
//! work directory is a private temporary directory ([`tempfile`]) unless `--work DIR`
//! names a new or empty one.

use std::collections::{BTreeMap, HashMap};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use mm_image::RgbaImage;
use mm_movie::Movie;

use crate::output::{self, CueSpan, PictureSink, SoundFile};
use crate::proc::{self, Limits, allowance, arg_path};
use crate::{RenderArgs, Res, out};

pub struct VideoOptions {
    pub fps: f64,
    pub work: Option<PathBuf>,
    pub audio: bool,
    pub crf: u32,
    /// SoundFont for MIDI music (else `$MM_SOUNDFONT` or the usual places).
    pub soundfont: Option<PathBuf>,
    pub engine: crate::AudioEngine,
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

/// Most cues mixed by one ffmpeg run.
pub const BATCH: usize = 32;

/// The work directory: a private temporary one (removed when dropped) or `--work DIR`.
enum Work {
    Temp(tempfile::TempDir),
    Kept(PathBuf),
}

impl Work {
    fn path(&self) -> &Path {
        match self {
            Work::Temp(t) => t.path(),
            Work::Kept(p) => p,
        }
    }
}

/// Check or create a `--work` directory: it must not exist yet (it is created) or be an
/// empty directory, and must not be a symbolic link.
pub fn prepare_work_dir(p: &Path) -> Res<()> {
    match std::fs::symlink_metadata(p) {
        Ok(m) if m.file_type().is_symlink() => Err(format!(
            "--work {}: is a symbolic link; give a new or empty directory",
            p.display()
        )),
        Ok(m) if !m.is_dir() => Err(format!("--work {}: not a directory", p.display())),
        Ok(_) => {
            let mut rd =
                std::fs::read_dir(p).map_err(|e| format!("--work {}: {e}", p.display()))?;
            if rd.next().is_some() {
                Err(format!(
                    "--work {}: not empty; give a new or empty directory",
                    p.display()
                ))
            } else {
                Ok(())
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if let Some(parent) = p.parent().filter(|d| !d.as_os_str().is_empty()) {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("--work {}: {e}", parent.display()))?;
            }
            // Not create_dir_all: if something appeared meanwhile, refuse it.
            std::fs::create_dir(p).map_err(|e| format!("--work {}: {e}", p.display()))
        }
        Err(e) => Err(format!("--work {}: {e}", p.display())),
    }
}

/// Bytes of PCM data in a RIFF WAVE file (`None` if it is not one).
pub fn wav_data_len(path: &Path) -> Option<u64> {
    use std::io::Read as _;
    let mut f = std::fs::File::open(path).ok()?;
    let file_len = f.metadata().ok()?.len();
    let mut head = [0u8; 12];
    f.read_exact(&mut head).ok()?;
    if &head[..4] != b"RIFF" || &head[8..] != b"WAVE" {
        return None;
    }
    let mut pos = 12u64;
    let mut ck = [0u8; 8];
    while f.read_exact(&mut ck).is_ok() {
        pos += 8;
        let size = u64::from(u32::from_le_bytes([ck[4], ck[5], ck[6], ck[7]]));
        if &ck[..4] == b"data" {
            return Some(size.min(file_len.saturating_sub(pos)));
        }
        let skip = size + (size & 1);
        pos = pos.checked_add(skip)?;
        if pos > file_len {
            return None;
        }
        std::io::Seek::seek(&mut f, std::io::SeekFrom::Start(pos)).ok()?;
    }
    None
}

/// One cue to mix: a WAVE file (relative to the work directory) heard from `start_ms`
/// of the output for `duration_ms`, from `offset_ms` into the sound.
#[derive(Debug, Clone, PartialEq)]
pub struct MixInput {
    pub path: PathBuf,
    pub looping: bool,
    pub offset_ms: f64,
    pub start_ms: f64,
    pub duration_ms: f64,
    pub volume: f32,
    /// A WAVE sound: mixed down to mono and played on both sides at full level, as
    /// 3DMM's mono mixer did (`aformat` to stereo alone would lower it by 3 dB).
    pub mono: bool,
}

/// The mixable cues of `spans`, and notes about the ones left out. A looping cue whose
/// file has no (or unknown) audio data is left out: looping it would never end.
pub fn mix_inputs(
    spans: &[CueSpan],
    files: &BTreeMap<String, SoundFile>,
    base: &Path,
) -> (Vec<MixInput>, Vec<String>) {
    let mut v = Vec::new();
    let mut notes = Vec::new();
    let mut lens: HashMap<PathBuf, Option<u64>> = HashMap::new();
    for sp in spans {
        let Some(f) = files.get(&output::sound_key(&sp.cue)) else {
            continue;
        };
        let path = match (&f.synth, f.wave) {
            (_, true) => &f.raw,
            (Some(w), false) => w,
            (None, false) => continue,
        };
        if sp.cue.volume <= 0.0 || sp.end <= sp.start {
            continue;
        }
        if sp.cue.looping {
            let len = *lens
                .entry(path.clone())
                .or_insert_with(|| wav_data_len(path));
            if len.unwrap_or(0) == 0 {
                notes.push(format!(
                    "looping sound \"{}\" has no audio data; left out",
                    f.name
                ));
                continue;
            }
        }
        v.push(MixInput {
            // Relative to the work directory ffmpeg runs in, to keep the command line short.
            path: path.strip_prefix(base).unwrap_or(path).to_path_buf(),
            looping: sp.cue.looping,
            offset_ms: sp.offset_ms,
            start_ms: sp.start,
            duration_ms: sp.end - sp.start,
            volume: sp.cue.volume,
            mono: f.wave,
        });
    }
    notes.dedup();
    (v, notes)
}

/// The ffmpeg arguments that mix `inputs` into `out` (in the work directory), `total_ms`
/// long, with an optional fade `(start, duration)`. `float` writes 32-bit float samples
/// (for intermediate mixes, so sums do not clip). `None` if `inputs` is empty.
pub fn mix_args(
    inputs: &[MixInput],
    total_ms: f64,
    fade: Option<(f64, f64)>,
    out: &Path,
    float: bool,
) -> Option<Vec<String>> {
    if inputs.is_empty() {
        return None;
    }
    let mut args: Vec<String> = ["-hide_banner", "-loglevel", "error", "-nostdin", "-y"]
        .map(String::from)
        .to_vec();
    // One ffmpeg input per distinct (file, looping); its cues share it through asplit.
    let mut distinct: Vec<(&Path, bool)> = Vec::new();
    let mut uses: Vec<Vec<usize>> = Vec::new();
    let mut of_cue = Vec::with_capacity(inputs.len());
    for (i, m) in inputs.iter().enumerate() {
        let key = (m.path.as_path(), m.looping);
        let d = match distinct.iter().position(|k| *k == key) {
            Some(d) => d,
            None => {
                distinct.push(key);
                uses.push(Vec::new());
                distinct.len() - 1
            }
        };
        of_cue.push((d, uses[d].len()));
        uses[d].push(i);
    }
    for (path, looping) in &distinct {
        if *looping {
            args.extend(["-stream_loop".into(), "-1".into()]);
        }
        args.extend(["-f".into(), "wav".into(), "-i".into()]);
        args.push(arg_path(path).to_string_lossy().into_owned());
    }
    let mut graph = Vec::new();
    for (d, u) in uses.iter().enumerate() {
        if u.len() > 1 {
            let outs: String = (0..u.len()).map(|k| format!("[s{d}_{k}]")).collect();
            graph.push(format!("[{d}:a]asplit={}{outs}", u.len()));
        }
    }
    for (i, m) in inputs.iter().enumerate() {
        let (d, k) = of_cue[i];
        let src = if uses[d].len() > 1 {
            format!("[s{d}_{k}]")
        } else {
            format!("[{d}:a]")
        };
        let delay = ((m.start_ms / 1000.0) * RATE).round() as i64;
        let layout = if m.mono {
            "channel_layouts=mono,pan=stereo|c0=c0|c1=c0"
        } else {
            "channel_layouts=stereo"
        };
        graph.push(format!(
            "{src}atrim=start={}:duration={},asetpts=PTS-STARTPTS,\
             aformat=sample_fmts=fltp:sample_rates=44100:{layout},\
             volume={:.4},adelay=delays={delay}S:all=1[a{i}]",
            sec(m.offset_ms),
            sec(m.duration_ms),
            m.volume
        ));
    }
    let mut mix: String = (0..inputs.len()).map(|i| format!("[a{i}]")).collect();
    mix.push_str(&format!(
        "amix=inputs={}:duration=longest:dropout_transition=0:normalize=0,\
         apad=whole_dur={},atrim=duration={}",
        inputs.len(),
        sec(total_ms),
        sec(total_ms)
    ));
    if let Some((st, d)) = fade
        && st < total_ms
    {
        mix.push_str(&format!(
            ",afade=t=out:st={}:d={}",
            sec(st.max(0.0)),
            sec(d)
        ));
    }
    mix.push_str("[out]");
    graph.push(mix);
    args.extend([
        "-filter_complex".into(),
        graph.join(";"),
        "-map".into(),
        "[out]".into(),
        "-ar".into(),
        "44100".into(),
        "-c:a".into(),
        if float { "pcm_f32le" } else { "pcm_s16le" }.into(),
        arg_path(out).to_string_lossy().into_owned(),
    ]);
    Some(args)
}

/// The ffmpeg runs that mix `inputs` into `out`: `(args, output)` per run, in order.
/// Groups of [`BATCH`] cues are mixed into `mix-L-K.wav` first, level by level.
pub fn mix_plan(
    inputs: &[MixInput],
    total_ms: f64,
    fade: Option<(f64, f64)>,
    out: &Path,
) -> Vec<(Vec<String>, PathBuf)> {
    let mut runs = Vec::new();
    let mut level: Vec<MixInput> = inputs.to_vec();
    let mut stage = 0;
    while level.len() > BATCH {
        let mut next = Vec::new();
        for (k, group) in level.chunks(BATCH).enumerate() {
            let name = PathBuf::from(format!("mix-{stage}-{k}.wav"));
            if let Some(a) = mix_args(group, total_ms, None, &name, true) {
                runs.push((a, name.clone()));
            }
            next.push(MixInput {
                path: name,
                looping: false,
                offset_ms: 0.0,
                start_ms: 0.0,
                duration_ms: total_ms,
                volume: 1.0,
                mono: false,
            });
        }
        level = next;
        stage += 1;
    }
    if let Some(a) = mix_args(&level, total_ms, fade, out, false) {
        runs.push((a, out.to_path_buf()));
    }
    runs
}

struct VideoSink {
    stdin: Option<ChildStdin>,
    fps: f64,
    frames: u64,
    /// When the current write to ffmpeg began (for the stall watchdog).
    busy: Arc<Mutex<Option<Instant>>>,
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
            proc::check_interrupt()?;
            if let Ok(mut b) = self.busy.lock() {
                *b = Some(Instant::now());
            }
            let r = w.write_all(&img.rgba);
            if let Ok(mut b) = self.busy.lock() {
                *b = None;
            }
            r.map_err(|e| format!("writing to ffmpeg: {e} (see its messages above)"))?;
            self.frames += 1;
        }
        Ok(())
    }
}

/// How long one write of a picture to the encoder may block before it is killed.
const MAX_STALL: Duration = Duration::from_secs(300);

/// Kills the encoder if a write blocks for longer than [`MAX_STALL`] or on Ctrl-C (our own
/// rendering time between writes does not count). Stops when `stop` is set.
fn stall_watchdog(
    child: Arc<Mutex<std::process::Child>>,
    busy: Arc<Mutex<Option<Instant>>>,
    stop: Arc<std::sync::atomic::AtomicBool>,
) -> std::thread::JoinHandle<bool> {
    use std::sync::atomic::Ordering;
    std::thread::spawn(move || {
        while !stop.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(100));
            let stalled = busy
                .lock()
                .ok()
                .and_then(|b| *b)
                .is_some_and(|t| t.elapsed() > MAX_STALL);
            if stalled || proc::interrupted() {
                if let Ok(mut c) = child.lock() {
                    let _ = c.kill();
                }
                return stalled;
            }
        }
        false
    })
}

/// Mix the audio; `Ok(None)` when there is nothing to mix.
fn mix_audio(
    ff: &Path,
    plan: &output::Plan,
    inputs: &[MixInput],
    work: &Path,
) -> Res<Option<PathBuf>> {
    let fade = plan
        .selected()
        .iter()
        .find_map(|f| f.fade_out)
        .map(|fo| (fo.start_ms - plan.w0, fo.duration_ms));
    let runs = mix_plan(inputs, plan.total_ms, fade, Path::new("audio.wav"));
    if runs.is_empty() {
        return Ok(None);
    }
    let mut script = String::new();
    // 44.1 kHz stereo float, with room to spare.
    let cap = (plan.total_ms / 1000.0 + 10.0) * RATE * 8.0 * 1.5;
    for (i, (args, out)) in runs.iter().enumerate() {
        script.push_str(&args.join("\n"));
        script.push_str("\n\n");
        let mut child = Command::new(ff)
            .args(args)
            .current_dir(work)
            .stdin(Stdio::null())
            .spawn()
            .map_err(|e| format!("starting {}: {e}", ff.display()))?;
        let limits = Limits {
            time: allowance(60.0, plan.total_ms, 1.0),
            output: Some((work.join(out), cap as u64 + 16_000_000)),
        };
        let what = format!("audio mix {}/{}", i + 1, runs.len());
        let st = proc::wait(&mut child, &limits, &what)?;
        if !st.success() {
            return Err(format!("{what}: ffmpeg failed ({st})"));
        }
    }
    let _ = std::fs::write(work.join("audio-ffmpeg-args.txt"), script);
    Ok(Some(work.join("audio.wav")))
}

/// Longest MIDI music synthesized for one sound (ms): far longer than any 3DMM song.
const MAX_MIDI_MS: f64 = 3_600_000.0;

/// How much of each MIDI sound is heard, by sound file name: a looping cue needs the
/// whole sound, others up to where they stop.
fn midi_needs(spans: &[CueSpan], files: &BTreeMap<String, SoundFile>) -> HashMap<PathBuf, f64> {
    let mut need: HashMap<PathBuf, f64> = HashMap::new();
    for sp in spans {
        let Some(f) = files.get(&output::sound_key(&sp.cue)) else {
            continue;
        };
        let Some(mid) = &f.smf else { continue };
        let n = if sp.cue.looping {
            f64::INFINITY
        } else {
            sp.offset_ms + (sp.end - sp.start)
        };
        let e = need.entry(mid.clone()).or_insert(0.0);
        *e = e.max(n);
    }
    need
}

/// Render every MIDI sound of `files` that `spans` use to WAVE next to its .mid, cut to
/// the part that is heard. Returns how many, or why none could be.
fn synthesize_midi(
    spans: &[CueSpan],
    files: &mut BTreeMap<String, SoundFile>,
    soundfont: Option<&Path>,
) -> Result<usize, String> {
    let fs = crate::synth::fluidsynth()
        .ok_or("fluidsynth not found on PATH (install FluidSynth, or set FLUIDSYNTH)")?;
    let sf = crate::synth::soundfont(soundfont)?;
    let need = midi_needs(spans, files);
    let mut n = 0;
    let mut errors = Vec::new();
    for f in files.values_mut() {
        proc::check_interrupt()?;
        let Some(mid) = &f.smf else { continue };
        let Some(&heard) = need.get(mid) else {
            continue;
        };
        let raw = match std::fs::read(&f.raw) {
            Ok(r) => r,
            Err(e) => {
                errors.push(format!("{}: {e}", f.raw.display()));
                continue;
            }
        };
        // Cut a second after the last moment heard (the release tail), and never past
        // MAX_MIDI_MS whatever the stream's time stamps say.
        let limit = (heard + 1000.0).clamp(0.0, MAX_MIDI_MS) as u64;
        let cut = mm_audio::mids::to_smf_until(&raw, Some(limit));
        if cut.truncated && heard.is_infinite() {
            eprintln!(
                "mmmovie: warning: MIDI sound \"{}\" is longer than {} minutes; cut there",
                f.name,
                MAX_MIDI_MS / 60_000.0
            );
        }
        let synth_mid = mid.with_extension("synth.mid");
        if let Err(e) = std::fs::write(&synth_mid, &cut.smf) {
            errors.push(format!("{}: {e}", synth_mid.display()));
            continue;
        }
        let wav = mid.with_extension("mid.wav");
        match crate::synth::render(&fs, &sf, &synth_mid, &wav, cut.duration_ms as f64) {
            Ok(()) => {
                f.synth = Some(wav);
                n += 1;
            }
            Err(e) => errors.push(e),
        }
    }
    proc::check_interrupt()?;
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
    proc::install_interrupt_handler();
    let plan = output::plan(&movie, args)?;
    let work = match &v.work {
        Some(p) => {
            prepare_work_dir(p)?;
            Work::Kept(p.clone())
        }
        None => Work::Temp(
            tempfile::Builder::new()
                .prefix("mmmovie-")
                .tempdir()
                .map_err(|e| format!("creating a temporary directory: {e}"))?,
        ),
    };
    let work_path = work.path().to_path_buf();
    let spans = output::cue_spans(&plan);
    let mut files = output::write_sounds(
        &spans,
        &work_path.join("sounds"),
        &work_path.join("sounds.tsv"),
    )?;
    let _ = std::fs::write(
        work_path.join("events.txt"),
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
    let mut mixed = 0usize;
    if v.audio && v.engine == crate::AudioEngine::Native {
        let mut mix = crate::audio::mix(&plan, v.soundfont.as_deref())?;
        crate::audio::report(&mix, "video");
        if mix.midi_missing.is_some() {
            midi_left_out = midi_names.len();
            if v.work.is_some() {
                eprintln!("mmmovie: (converted .mid files are in the work directory's sounds/)");
            }
        }
        mixed = mix.mixed();
        if mixed == 0 {
            eprintln!("mmmovie: no sounds in the selection; video without audio");
        } else {
            let p = work_path.join("audio.wav");
            match crate::audio::write_wav(&mut mix, &p) {
                Ok(()) => audio = Some(p),
                Err(e) => eprintln!("mmmovie: warning: {e}; making the video without audio"),
            }
        }
    } else if v.audio {
        if !midi_names.is_empty() {
            match synthesize_midi(&spans, &mut files, v.soundfont.as_deref()) {
                Ok(n) => out!("MIDI: {n} sound(s) synthesized with FluidSynth"),
                Err(why) => {
                    proc::check_interrupt()?;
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
        let (inputs, notes) = mix_inputs(&spans, &files, &work_path);
        for n in notes {
            eprintln!("mmmovie: {n}");
        }
        mixed = inputs.len();
        match mix_audio(&ff, &plan, &inputs, &work_path) {
            Ok(Some(p)) => audio = Some(p),
            Ok(None) => eprintln!("mmmovie: no sounds in the selection; video without audio"),
            Err(e) => {
                proc::check_interrupt()?;
                eprintln!("mmmovie: warning: {e}; making the video without audio");
            }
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
        cmd.args(["-f", "wav", "-i"])
            .arg(arg_path(a))
            .args(["-map", "0:v", "-map", "1:a"]);
        cmd.args(["-c:a", "aac", "-b:a", "192k"]);
    }
    cmd.args([
        "-c:v", "libx264", "-pix_fmt", "yuv420p", "-preset", "medium",
    ])
    .arg("-crf")
    .arg(v.crf.min(51).to_string())
    .args(["-movflags", "+faststart"])
    .arg(arg_path(output))
    .stdin(Stdio::piped());
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("starting {}: {e}", ff.display()))?;
    let busy = Arc::new(Mutex::new(None));
    let mut sink = VideoSink {
        stdin: child.stdin.take(),
        fps: v.fps,
        frames: 0,
        busy: busy.clone(),
    };
    let child = Arc::new(Mutex::new(child));
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let watchdog = stall_watchdog(child.clone(), busy, stop.clone());
    let res = output::play(
        &movie,
        &plan,
        settings,
        args.transition_fps.unwrap_or(v.fps).clamp(1.0, 240.0),
        &mut sink,
        output::progress_printer("video"),
    );
    drop(sink.stdin.take());
    stop.store(true, std::sync::atomic::Ordering::SeqCst);
    let stalled = watchdog.join().unwrap_or(false);
    // The encoder still has to flush; allow for slow presets at large scales.
    let px = f64::from(settings.scale * settings.scale);
    let limits = Limits::time(allowance(120.0, plan.total_ms, 2.0 * px));
    let done = match child.lock() {
        Ok(mut c) => proc::wait(&mut c, &limits, "video encoder").and_then(|st| {
            if st.success() {
                Ok(())
            } else {
                Err(format!("video: ffmpeg failed ({st})"))
            }
        }),
        Err(_) => Err("video encoder: lost".into()),
    };
    if stalled {
        return Err(format!(
            "video encoder: ffmpeg accepted no input for {} s; stopped",
            MAX_STALL.as_secs()
        ));
    }
    proc::check_interrupt()?;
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
            Some(_) => format!(", audio: {mixed} cues mixed"),
            None => ", no audio".into(),
        },
        output.display()
    );
    if midi_left_out > 0 && audio.is_some() {
        out!("note: {midi_left_out} MIDI sound(s) left out of the audio");
    }
    out!("took {:.1} s", started.elapsed().as_secs_f64());
    drop(work);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cue(path: &str, looping: bool, start: f64) -> MixInput {
        MixInput {
            path: PathBuf::from(path),
            looping,
            offset_ms: 0.0,
            start_ms: start,
            duration_ms: 500.0,
            volume: 1.0,
            mono: true,
        }
    }

    #[test]
    fn one_input_per_file_with_wav_format_and_safe_names() {
        let v = [
            cue("sounds/a.wav", false, 0.0),
            cue("sounds/a.wav", false, 1000.0),
            cue("-b.wav", true, 0.0),
        ];
        let a = mix_args(
            &v,
            3000.0,
            Some((2000.0, 500.0)),
            Path::new("-out.wav"),
            false,
        )
        .unwrap();
        assert_eq!(a.iter().filter(|s| *s == "-i").count(), 2);
        // `-f wav` right before each input; the looping one has -stream_loop first.
        let i0 = a.iter().position(|s| s == "sounds/a.wav").unwrap();
        assert_eq!(a[i0 - 3..i0], ["-f", "wav", "-i"]);
        // `./-b.wav`; `.\-b.wav` on Windows.
        let dot = |n: &str| Path::new(".").join(n).to_string_lossy().into_owned();
        let i1 = a.iter().position(|s| *s == dot("-b.wav")).unwrap();
        assert_eq!(a[i1 - 5..i1], ["-stream_loop", "-1", "-f", "wav", "-i"]);
        assert_eq!(*a.last().unwrap(), dot("-out.wav"));
        let graph = &a[a.iter().position(|s| s == "-filter_complex").unwrap() + 1];
        assert!(graph.contains("[0:a]asplit=2[s0_0][s0_1]"), "{graph}");
        assert!(graph.contains("amix=inputs=3"), "{graph}");
        assert!(graph.contains("afade=t=out"), "{graph}");
    }

    fn v_more() -> Vec<MixInput> {
        (1000..1100)
            .map(|i| cue(&format!("sounds/{i}.wav"), false, i as f64))
            .collect()
    }

    #[test]
    fn many_cues_are_mixed_in_batches() {
        let v: Vec<MixInput> = (0..1000)
            .map(|i| cue(&format!("sounds/{i}.wav"), false, i as f64))
            .collect();
        let runs = mix_plan(&v, 5000.0, None, Path::new("audio.wav"));
        // 1000 cues -> 32 group mixes -> the final mix of those 32.
        assert_eq!(runs.len(), 32 + 1);
        let v: Vec<MixInput> = v.into_iter().chain(v_more()).collect();
        // 1100 -> 35 groups -> 2 groups -> final.
        assert_eq!(
            mix_plan(&v, 5000.0, None, Path::new("audio.wav")).len(),
            35 + 2 + 1
        );
        for (args, _) in &runs {
            assert!(args.iter().filter(|s| *s == "-i").count() <= BATCH);
        }
        assert_eq!(runs.last().unwrap().1, PathBuf::from("audio.wav"));
        assert!(runs[0].0.contains(&"pcm_f32le".to_string()));
        assert!(runs.last().unwrap().0.contains(&"pcm_s16le".to_string()));
        assert!(mix_plan(&[], 5000.0, None, Path::new("audio.wav")).is_empty());
    }

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("mmmovie-unit-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn work_dirs_must_be_new_or_empty_and_not_links() {
        let d = scratch("work");
        prepare_work_dir(&d.join("new")).unwrap();
        prepare_work_dir(&d.join("new")).unwrap(); // empty is fine
        std::fs::write(d.join("new/x"), b"").unwrap();
        assert!(
            prepare_work_dir(&d.join("new"))
                .unwrap_err()
                .contains("not empty")
        );
        assert!(prepare_work_dir(&d.join("new/x")).is_err());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(d.join("elsewhere"), d.join("link")).unwrap();
            assert!(
                prepare_work_dir(&d.join("link"))
                    .unwrap_err()
                    .contains("symbolic")
            );
            assert!(!d.join("elsewhere").exists());
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A cue of a sound named `name` whose WAVE file is `raw`.
    fn span(name: &str, looping: bool, raw: &Path) -> (CueSpan, (String, SoundFile)) {
        use mm_movie::play::sound::{SoundChannel, SoundClass, SoundCue};
        let file = mm_chunky::ChunkyWriter::new(mm_core::ChunkTag::new(b"TEST"))
            .finish()
            .unwrap();
        let sound = Arc::new(mm_movie::ResolvedSound {
            tag: mm_core::Tag::new(2, mm_core::ChunkTag::new(b"MSND"), name.len() as u32),
            source: mm_movie::Source::Movie,
            file: Arc::new(mm_chunky::ChunkyFile::from_bytes(file).unwrap()),
            info: mm_movie::SoundInfo {
                name: name.into(),
                sty: mm_movie::SoundType::Effect,
                default_volume: 100,
                invalid: false,
                data: None,
                kind: None,
                duration_ms: None,
            },
        });
        let cue = SoundCue {
            id: 1,
            start_ms: 0.0,
            sound,
            volume: 1.0,
            looping,
            offset_ms: 0.0,
            channel: SoundChannel {
                actor: false,
                object: 0,
                sty: mm_movie::SoundType::Effect,
            },
            class: SoundClass::NonLoop,
            end_ms: None,
        };
        let key = output::sound_key(&cue);
        let f = SoundFile {
            raw: raw.to_path_buf(),
            smf: None,
            synth: None,
            wave: true,
            name: name.into(),
        };
        (
            CueSpan {
                cue,
                start: 0.0,
                end: 1000.0,
                offset_ms: 0.0,
            },
            (key, f),
        )
    }

    #[test]
    fn looping_sounds_without_data_are_left_out() {
        let d = scratch("loop");
        std::fs::create_dir_all(&d).unwrap();
        // A WAVE header with an empty data chunk: `-stream_loop -1` on it never ends.
        let mut empty = b"RIFF\x24\0\0\0WAVEfmt ".to_vec();
        empty.extend(16u32.to_le_bytes());
        empty.extend([1, 0, 1, 0, 0x11, 0x2b, 0, 0, 0x11, 0x2b, 0, 0, 1, 0, 8, 0]);
        empty.extend(b"data\0\0\0\0");
        std::fs::write(d.join("empty.wav"), &empty).unwrap();
        let (a, fa) = span("a", true, &d.join("empty.wav"));
        let (b, fb) = span("bb", false, &d.join("empty.wav"));
        let (c, fc) = span("ccc", true, &d.join("missing.wav"));
        let files: BTreeMap<String, SoundFile> = [fa, fb, fc].into_iter().collect();
        let (inputs, notes) = mix_inputs(&[a, b, c], &files, &d);
        // Only the non-looping cue is mixed (a finite atrim of an empty file is harmless).
        assert_eq!(inputs.len(), 1);
        assert!(!inputs[0].looping);
        assert_eq!(notes.len(), 2, "{notes:?}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn wave_data_length() {
        let d = scratch("wav");
        std::fs::create_dir_all(&d).unwrap();
        let wav = |data: &[u8]| {
            let mut v = b"RIFF\0\0\0\0WAVEfmt ".to_vec();
            v.extend(16u32.to_le_bytes());
            v.extend([1, 0, 1, 0, 0x11, 0x2b, 0, 0, 0x11, 0x2b, 0, 0, 1, 0, 8, 0]);
            v.extend(b"data");
            v.extend((data.len() as u32).to_le_bytes());
            v.extend(data);
            v
        };
        std::fs::write(d.join("empty.wav"), wav(&[])).unwrap();
        std::fs::write(d.join("some.wav"), wav(&[128; 10])).unwrap();
        std::fs::write(d.join("junk.wav"), b"not a wave").unwrap();
        assert_eq!(wav_data_len(&d.join("empty.wav")), Some(0));
        assert_eq!(wav_data_len(&d.join("some.wav")), Some(10));
        assert_eq!(wav_data_len(&d.join("junk.wav")), None);
        let _ = std::fs::remove_dir_all(&d);
    }
}
