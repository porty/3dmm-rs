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

use crate::export::{self, FrameSink};
use crate::output::{self, CueSpan, SoundFile};
use crate::proc::{self, Limits, allowance, arg_path};
use crate::{CodecArg, Preset, RenderArgs, Res, out};
use clap::ValueEnum as _;

/// `video`'s options beyond the selection and render settings ([`RenderArgs`]).
#[derive(Debug, Clone)]
pub struct VideoOptions {
    /// Defaults for everything not given.
    pub preset: Option<Preset>,
    /// Output frame rate (default: the preset's, else 30).
    pub fps: Option<f64>,
    /// Smooth motion (default: the preset's, else off).
    pub smooth: Option<bool>,
    pub codec: Option<CodecArg>,
    /// Quality (CRF or the encoder's equivalent; lower is better).
    pub crf: Option<u32>,
    pub pix_fmt: Option<String>,
    /// Write `output` as a directory of PNG frames (and `audio.wav`) instead of a video.
    pub png_sequence: bool,
    /// Render threads (0: all cores, within a memory budget).
    pub threads: usize,
    pub work: Option<PathBuf>,
    pub audio: bool,
    /// SoundFont for MIDI music (else `$MM_SOUNDFONT` or the usual places).
    pub soundfont: Option<PathBuf>,
    pub engine: crate::AudioEngine,
    /// Install the Ctrl-C handler (the command line; a GUI cancels with
    /// [`proc::request_interrupt`] instead).
    pub ctrl_c: bool,
}

impl Default for VideoOptions {
    fn default() -> Self {
        VideoOptions {
            preset: None,
            fps: None,
            smooth: None,
            codec: None,
            crf: None,
            pix_fmt: None,
            png_sequence: false,
            threads: 0,
            work: None,
            audio: true,
            soundfont: None,
            engine: crate::AudioEngine::Native,
            ctrl_c: true,
        }
    }
}

impl VideoOptions {
    /// Frame rate, smooth motion and codec after the preset.
    pub fn resolved(&self) -> (f64, bool, CodecArg) {
        let (fps, smooth, codec) = crate::preset_video(self.preset);
        (
            self.fps.unwrap_or(fps),
            self.smooth.unwrap_or(smooth),
            self.codec.unwrap_or(codec),
        )
    }
}

/// An ffmpeg video encoder and how to drive it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Encoder {
    pub name: &'static str,
    /// Encoder arguments (quality, speed), `-c:v` included.
    pub args: Vec<String>,
    pub pix_fmt: String,
    /// A note printed when an option does not apply (e.g. CRF for lossless FFV1).
    pub note: Option<String>,
}

/// The ffmpeg encoders a codec can use, best first.
pub fn encoder_names(c: CodecArg) -> &'static [&'static str] {
    match c {
        CodecArg::H264 => &["libx264"],
        CodecArg::H265 => &["libx265"],
        CodecArg::Vp9 => &["libvpx-vp9"],
        CodecArg::Av1 => &["libsvtav1", "libaom-av1", "librav1e"],
        CodecArg::Prores => &["prores_ks", "prores"],
        CodecArg::Ffv1 => &["ffv1"],
    }
}

/// The video encoders `ffmpeg -encoders` lists.
pub fn list_encoders(ff: &Path) -> Res<Vec<String>> {
    let out = Command::new(ff)
        .args(["-hide_banner", "-encoders"])
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("running {} -encoders: {e}", ff.display()))?;
    let text = String::from_utf8_lossy(&out.stdout);
    Ok(text
        .lines()
        .filter_map(|l| {
            let mut w = l.split_whitespace();
            let flags = w.next()?;
            let name = w.next()?;
            (flags.len() == 6 && flags.starts_with('V')).then(|| name.to_string())
        })
        .collect())
}

/// Pick the encoder for `codec` among `available` and build its arguments. `crf`,
/// `pix_fmt`: the user's, else the codec's defaults.
pub fn encoder(
    codec: CodecArg,
    available: &[String],
    crf: Option<u32>,
    pix_fmt: Option<&str>,
    container: &str,
) -> Res<Encoder> {
    let names = encoder_names(codec);
    let Some(name) = names
        .iter()
        .find(|n| available.iter().any(|a| a == *n))
        .copied()
    else {
        return Err(format!(
            "--codec {}: this ffmpeg has none of the encoders {} (see `ffmpeg -encoders`)",
            codec
                .to_possible_value()
                .map(|v| v.get_name().to_string())
                .unwrap_or_default(),
            names.join(", ")
        ));
    };
    let mut args: Vec<String> = vec!["-c:v".into(), name.into()];
    let mut note = None;
    let mut push = |v: &[&str]| args.extend(v.iter().map(|s| s.to_string()));
    let default_pix = match codec {
        CodecArg::Prores => "yuv422p10le",
        CodecArg::Ffv1 => "yuv444p",
        _ => "yuv420p",
    };
    match name {
        "libx264" => {
            let q = crf.unwrap_or(18).min(51).to_string();
            push(&["-preset", "medium", "-crf", &q]);
        }
        "libx265" => {
            let q = crf.unwrap_or(20).min(51).to_string();
            push(&[
                "-preset",
                "medium",
                "-crf",
                &q,
                "-x265-params",
                "log-level=error",
            ]);
            if matches!(container, "mp4" | "mov" | "m4v") {
                // QuickTime and Apple players want the hvc1 tag.
                push(&["-tag:v", "hvc1"]);
            }
        }
        "libvpx-vp9" => {
            let q = crf.unwrap_or(31).min(63).to_string();
            push(&["-crf", &q, "-b:v", "0", "-row-mt", "1", "-deadline", "good"]);
        }
        "libsvtav1" => {
            let q = crf.unwrap_or(30).min(63).to_string();
            push(&["-crf", &q, "-preset", "8"]);
        }
        "libaom-av1" => {
            let q = crf.unwrap_or(30).min(63).to_string();
            push(&["-crf", &q, "-b:v", "0", "-cpu-used", "6", "-row-mt", "1"]);
        }
        "librav1e" => {
            // rav1e's quantizer is 0-255; CRF-like 0-63 maps onto it.
            let q = (crf.unwrap_or(30).min(63) * 4).to_string();
            push(&["-qp", &q, "-speed", "6"]);
        }
        "prores_ks" | "prores" => {
            push(&["-profile:v", "3"]);
            if crf.is_some() {
                note = Some("--crf does not apply to ProRes (422 HQ profile used)".into());
            }
        }
        "ffv1" => {
            push(&["-level", "3", "-g", "1", "-slicecrc", "1"]);
            if crf.is_some() {
                note = Some("--crf does not apply to FFV1 (lossless)".into());
            }
        }
        _ => {}
    }
    Ok(Encoder {
        name,
        args,
        pix_fmt: pix_fmt.unwrap_or(default_pix).to_string(),
        note,
    })
}

/// The audio codec for a container (and video codec).
pub fn audio_codec(container: &str, codec: CodecArg) -> &'static [&'static str] {
    match (container, codec) {
        ("webm", _) => &["-c:a", "libopus", "-b:a", "160k"],
        ("mkv", CodecArg::Ffv1) => &["-c:a", "flac"],
        ("mov", CodecArg::Prores) => &["-c:a", "pcm_s16le"],
        _ => &["-c:a", "aac", "-b:a", "192k"],
    }
}

/// A progress report of `video`.
#[derive(Debug, Clone, Copy)]
pub enum VideoProgress {
    /// Mixing the audio track.
    Audio,
    /// Frames rendered and written.
    Frames(crate::export::Progress),
    /// The encoder is finishing.
    Finishing,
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

/// The chroma subsampling of a YUV pixel format (`(2, 2)` for 4:2:0), `(1, 1)` for 4:4:4,
/// RGB and grey formats.
pub fn chroma_subsampling(pix_fmt: &str) -> (u32, u32) {
    let f = pix_fmt.to_ascii_lowercase();
    let has = |k: &str| f.contains(k);
    if has("410") {
        (4, 4)
    } else if has("411") {
        (4, 1)
    } else if has("420") || f.starts_with("nv12") || f.starts_with("nv21") || f.starts_with("p01") {
        (2, 2)
    } else if has("440") {
        (1, 2)
    } else if has("422")
        || f.starts_with("nv16")
        || f.starts_with("p21")
        || f.starts_with("y21")
        || f.starts_with("uyvy")
        || f.starts_with("yuyv")
        || f.starts_with("v210")
    {
        (2, 1)
    } else {
        (1, 1)
    }
}

/// Fails, suggesting the nearest size that works, if `w × h` does not divide into
/// `pix_fmt`'s chroma blocks (an odd size with 4:2:0, which the encoders refuse).
pub fn check_size_for(pix_fmt: &str, w: u32, h: u32) -> Res<()> {
    let (dx, dy) = chroma_subsampling(pix_fmt);
    if w.is_multiple_of(dx) && h.is_multiple_of(dy) {
        return Ok(());
    }
    let near = |v: u32, d: u32| (((v + d / 2) / d) * d).max(d);
    Err(format!(
        "output size {w}x{h}: pixel format {pix_fmt} needs a width divisible by {dx} and a \
         height divisible by {dy}; use --size {}x{} (or --pix-fmt yuv444p)",
        near(w, dx),
        near(h, dy)
    ))
}

/// Whether ffmpeg stores `pix_fmt` as luma and chroma (then the RGB frames are converted
/// with a matrix and the stream is tagged).
fn is_yuv(pix_fmt: &str) -> bool {
    let f = pix_fmt.to_ascii_lowercase();
    [
        "yuv", "nv", "p01", "p21", "p41", "y21", "uyvy", "yuyv", "ayuv", "vuya", "v210", "xv",
    ]
    .iter()
    .any(|k| f.starts_with(k))
}

/// The colour conversion and tags for `pix_fmt`: BT.709 (HD and 4K are SDR video; BT.2020
/// is for wide-gamut HDR, which 3DMM's sRGB pictures are not), limited range unless the
/// format is a full-range `yuvj` one. Without this, ffmpeg converts with BT.601 and tags
/// nothing, and players guess (usually BT.709 for HD: shifted colours). The transfer is
/// tagged `bt709`: the frames are display-referred sRGB pictures, and `bt709` is what
/// players treat as ordinary SDR (`iec61966-2-1` is ignored or mishandled by several,
/// QuickTime among them). RGB formats (`bgr0`, `gbrp` for lossless FFV1) are stored as is.
pub fn color_args(pix_fmt: &str) -> Vec<String> {
    if !is_yuv(pix_fmt) {
        return Vec::new();
    }
    let full = pix_fmt.to_ascii_lowercase().starts_with("yuvj");
    let range = if full { "pc" } else { "tv" };
    [
        "-vf".to_string(),
        // `setparams` marks the frames themselves: recent ffmpeg takes the stream's tags
        // from the frames, not from the options below (kept for older versions).
        format!(
            "scale=out_color_matrix=bt709:out_range={}:flags=accurate_rnd+full_chroma_int,\
             format={pix_fmt},setparams=colorspace=bt709:color_primaries=bt709:\
             color_trc=bt709:range={range}",
            if full { "full" } else { "limited" }
        ),
        "-colorspace".into(),
        "bt709".into(),
        "-color_primaries".into(),
        "bt709".into(),
        "-color_trc".into(),
        "bt709".into(),
        "-color_range".into(),
        range.into(),
    ]
    .to_vec()
}

/// ffmpeg's muxer for a container (file extension), so the file can be written under
/// another name.
fn muxer(container: &str) -> Option<&'static str> {
    Some(match container {
        "mp4" | "m4v" => "mp4",
        "mov" => "mov",
        "mkv" => "matroska",
        "webm" => "webm",
        "avi" => "avi",
        "nut" => "nut",
        "ts" => "mpegts",
        "flv" => "flv",
        "ogv" => "ogg",
        _ => return None,
    })
}

/// The reasons steps were held, for the summary line: most frequent first, then by
/// name (the counts come from a hash map, whose order changes from run to run).
fn held_reasons(held: &std::collections::HashMap<mm_movie::smooth::Hold, u64>) -> String {
    let mut v: Vec<(u64, &str)> = held.iter().map(|(k, n)| (*n, k.name())).collect();
    v.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(b.1)));
    if v.is_empty() {
        return "none".into();
    }
    v.iter()
        .map(|(n, k)| format!("{n} {k}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Where an export is written until it is complete: `<target>.part` beside the target
/// (`<target>.part.<ext>` for a container [`muxer`] does not know, so ffmpeg still
/// guesses it from the name). The path is reserved when the part is made: the file (or
/// the PNG sequence's directory) is created exclusively, and if that name is taken
/// (another export, or something left behind) the next free one of `<target>.part-1`,
/// `<target>.part-2`, ... is used, so nothing already there is ever overwritten or
/// deleted. Dropped without [`commit`](Self::commit), what this part created is
/// removed, so a failed or cancelled export leaves nothing behind and never touches an
/// existing target.
struct Part {
    path: PathBuf,
    target: PathBuf,
    dir: bool,
    done: bool,
}

impl Part {
    fn new(target: &Path, dir: bool, known_muxer: bool) -> Res<Part> {
        let err = |p: &Path, e: std::io::Error| format!("{}: {e}", p.display());
        for n in 0..1000u32 {
            let mut name = target.file_name().unwrap_or_default().to_os_string();
            name.push(".part");
            if n > 0 {
                name.push(format!("-{n}"));
            }
            if !dir
                && !known_muxer
                && let Some(e) = target.extension()
            {
                name.push(".");
                name.push(e);
            }
            let path = target.with_file_name(name);
            let made = if dir {
                std::fs::create_dir(&path)
            } else {
                std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&path)
                    .map(drop)
            };
            match made {
                Ok(()) => {
                    return Ok(Part {
                        path,
                        target: target.to_path_buf(),
                        dir,
                        done: false,
                    });
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(err(&path, e)),
            }
        }
        Err(format!(
            "{}: no free name for the partial export ({}.part, .part-1, ... all exist)",
            target.display(),
            target.display()
        ))
    }

    /// Move the complete export to the target: a file replaces it; a PNG sequence's
    /// frames replace the target directory's earlier frames.
    fn commit(mut self) -> Res<()> {
        let err = |e: std::io::Error| format!("{}: {e}", self.target.display());
        if self.dir {
            prepare_png_dir(&self.target)?;
            for e in std::fs::read_dir(&self.path).map_err(err)?.flatten() {
                std::fs::rename(e.path(), self.target.join(e.file_name())).map_err(err)?;
            }
            let _ = std::fs::remove_dir(&self.path);
        } else {
            std::fs::rename(&self.path, &self.target).map_err(err)?;
        }
        self.done = true;
        Ok(())
    }
}

impl Drop for Part {
    fn drop(&mut self) {
        if !self.done {
            if self.dir {
                let _ = std::fs::remove_dir_all(&self.path);
            } else {
                let _ = std::fs::remove_file(&self.path);
            }
        }
    }
}

struct VideoSink {
    stdin: Option<ChildStdin>,
    frames: u64,
    /// When the current write to ffmpeg began (for the stall watchdog).
    busy: Arc<Mutex<Option<Instant>>>,
}

impl FrameSink for VideoSink {
    fn frames(&mut self, img: &RgbaImage, count: u64) -> Res<()> {
        let Some(w) = self.stdin.as_mut() else {
            return Err("ffmpeg input closed".into());
        };
        for _ in 0..count {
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

/// PNG frames `frame_000000.png`... (encoded on the render threads; a repeated picture
/// is encoded once and written again).
struct PngSequence {
    dir: PathBuf,
    frames: u64,
}

impl PngSequence {
    fn write(&mut self, data: &[u8], count: u64) -> Res<()> {
        for _ in 0..count {
            proc::check_interrupt()?;
            let p = self.dir.join(format!("frame_{:06}.png", self.frames));
            std::fs::write(&p, data).map_err(|e| format!("{}: {e}", p.display()))?;
            self.frames += 1;
        }
        Ok(())
    }
}

fn encode_png(img: &RgbaImage) -> Res<Vec<u8>> {
    mm_image::png::frame_to_vec(img).map_err(|e| format!("PNG: {e}"))
}

impl FrameSink for PngSequence {
    fn frames(&mut self, img: &RgbaImage, count: u64) -> Res<()> {
        let data = encode_png(img)?;
        self.write(&data, count)
    }
    fn encoder(&self) -> Option<export::Encode> {
        Some(Arc::new(encode_png))
    }
    fn encoded(&mut self, data: &[u8], count: u64) -> Res<()> {
        self.write(data, count)
    }
}

/// Make `dir` for a PNG sequence: new, or an existing one without earlier frames.
fn prepare_png_dir(dir: &Path) -> Res<()> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let rd = std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    for e in rd.flatten() {
        let n = e.file_name().to_string_lossy().into_owned();
        if (n.starts_with("frame_") && n.ends_with(".png")) || n == "audio.wav" {
            std::fs::remove_file(e.path()).map_err(|e| format!("{n}: {e}"))?;
        }
    }
    Ok(())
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

/// What `video` made.
#[derive(Debug, Clone)]
pub struct VideoReport {
    pub frames: u64,
    pub fps: f64,
    pub timeline_ms: f64,
    pub audio: bool,
    pub stats: export::FrameStats,
}

/// `mmmovie video` (and movie-player's Export): play the selection, mix its audio, render
/// constant-rate frames (in parallel) and encode them with ffmpeg, or write PNG frames.
/// Cancel by [`proc::request_interrupt`].
pub fn video_cmd(
    movie: Arc<Movie>,
    args: &RenderArgs,
    output: &Path,
    v: &VideoOptions,
    progress: &mut dyn FnMut(VideoProgress),
) -> Res<VideoReport> {
    let started = Instant::now();
    let (fps, smooth, codec) = v.resolved();
    if !(1.0..=240.0).contains(&fps) {
        return Err(format!("--fps {fps}: must be between 1 and 240"));
    }
    let settings = args.settings(v.preset);
    settings
        .validate()
        .map_err(|e| format!("render settings: {e}"))?;
    let container = output
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    // ffmpeg and its encoder are needed for a video (not for a PNG sequence).
    let (ff, enc) = if v.png_sequence {
        (None, None)
    } else {
        let ff = ffmpeg()?;
        let available = list_encoders(&ff)?;
        let enc = match encoder(codec, &available, v.crf, v.pix_fmt.as_deref(), &container) {
            Ok(e) => e,
            // The 4K preset's H.265, without libx265: H.264 instead.
            Err(_) if v.codec.is_none() && codec == CodecArg::H265 => {
                eprintln!("mmmovie: libx265 not found; using H.264");
                encoder(
                    CodecArg::H264,
                    &available,
                    v.crf,
                    v.pix_fmt.as_deref(),
                    &container,
                )?
            }
            Err(e) => return Err(e),
        };
        if let Some(n) = &enc.note {
            eprintln!("mmmovie: note: {n}");
        }
        let l = settings.layout();
        check_size_for(&enc.pix_fmt, l.width, l.height)?;
        (Some(ff), Some(enc))
    };
    let part = Part::new(output, v.png_sequence, muxer(&container).is_some())?;
    if v.ctrl_c {
        proc::install_interrupt_handler();
    }
    progress(VideoProgress::Audio);
    let plan = output::plan(&movie, args)?;
    proc::check_interrupt()?;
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
    proc::check_interrupt()?;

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
        proc::check_interrupt()?;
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
                Err(e) => {
                    proc::check_interrupt()?;
                    eprintln!("mmmovie: warning: {e}; making the video without audio");
                }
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
        let ffa = match &ff {
            Some(f) => f.clone(),
            None => ffmpeg()?,
        };
        match mix_audio(&ffa, &plan, &inputs, &work_path) {
            Ok(Some(p)) => audio = Some(p),
            Ok(None) => eprintln!("mmmovie: no sounds in the selection; video without audio"),
            Err(e) => {
                proc::check_interrupt()?;
                eprintln!("mmmovie: warning: {e}; making the video without audio");
            }
        }
    }

    proc::check_interrupt()?;
    let (w, h) = {
        let l = settings.layout();
        (l.width, l.height)
    };
    let frame_opts = export::FrameOptions {
        fps,
        smooth,
        threads: v.threads,
    };
    let mut on_frames = |p: &export::Progress| progress(VideoProgress::Frames(*p));
    let (stats, frames) = if v.png_sequence {
        let mut sink = PngSequence {
            dir: part.path.clone(),
            frames: 0,
        };
        let stats = export::render_frames(
            &movie,
            &plan,
            settings,
            frame_opts,
            &mut sink,
            &mut on_frames,
        )?;
        if let Some(a) = &audio {
            let dst = part.path.join("audio.wav");
            std::fs::copy(a, &dst).map_err(|e| format!("{}: {e}", dst.display()))?;
        }
        proc::check_interrupt()?;
        part.commit()?;
        (stats, sink.frames)
    } else {
        let (Some(ff), Some(enc)) = (ff, enc) else {
            return Err("no encoder".into());
        };
        let mut cmd = Command::new(&ff);
        cmd.args(["-hide_banner", "-loglevel", "error", "-y"])
            .args(["-f", "rawvideo", "-pix_fmt", "rgba", "-s"])
            .arg(format!("{w}x{h}"))
            .arg("-r")
            .arg(format!("{fps}"))
            .args(["-i", "-"]);
        if let Some(a) = &audio {
            cmd.args(["-f", "wav", "-i"])
                .arg(arg_path(a))
                .args(["-map", "0:v", "-map", "1:a"]);
            cmd.args(audio_codec(&container, codec));
        }
        cmd.args(&enc.args).args(["-pix_fmt", &enc.pix_fmt]);
        cmd.args(color_args(&enc.pix_fmt));
        if matches!(container.as_str(), "mp4" | "mov" | "m4v") {
            cmd.args(["-movflags", "+faststart"]);
        }
        if let Some(m) = muxer(&container) {
            cmd.args(["-f", m]);
        }
        cmd.arg(arg_path(&part.path)).stdin(Stdio::piped());
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("starting {}: {e}", ff.display()))?;
        let busy = Arc::new(Mutex::new(None));
        let mut sink = VideoSink {
            stdin: child.stdin.take(),
            frames: 0,
            busy: busy.clone(),
        };
        let child = Arc::new(Mutex::new(child));
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let watchdog = stall_watchdog(child.clone(), busy, stop.clone());
        let res = export::render_frames(
            &movie,
            &plan,
            settings,
            frame_opts,
            &mut sink,
            &mut on_frames,
        );
        drop(sink.stdin.take());
        progress(VideoProgress::Finishing);
        stop.store(true, std::sync::atomic::Ordering::SeqCst);
        let stalled = watchdog.join().unwrap_or(false);
        // The encoder still has to flush; allow for slow encoders at large sizes.
        let px = f64::from(w) * f64::from(h) / (544.0 * 306.0);
        let limits = Limits::time(allowance(120.0, plan.total_ms, 2.0 * px * fps / 30.0));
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
        part.commit()?;
        out!(
            "encoder: {} ({}), {}x{} at {fps} fps",
            enc.name,
            enc.pix_fmt,
            w,
            h
        );
        (stats, sink.frames)
    };
    for e in &stats.render_errors {
        eprintln!("mmmovie: render: {e}");
    }
    for w in &stats.warnings {
        eprintln!("mmmovie: play: {w}");
    }
    let held = held_reasons(&stats.sample.held);
    out!(
        "{}: {} pictures played, {} frames at {} fps ({:.3} s, timeline {:.3} s){} -> {}",
        movie.title(),
        stats.played,
        frames,
        fps,
        frames as f64 / fps,
        plan.total_ms / 1000.0,
        match &audio {
            Some(_) => format!(", audio: {mixed} cues mixed"),
            None => ", no audio".into(),
        },
        output.display()
    );
    if smooth {
        out!(
            "smooth motion: {} steps blended ({} in-between frames), {} still, held: {}; \
             actors held: {} teleports, {} entering or leaving; {} flips held",
            stats.sample.steps_blended,
            stats.sample.blend_frames,
            stats.sample.steps_still,
            held,
            stats.sample.actors_teleported,
            stats.sample.actors_held,
            stats.sample.parts_snapped
        );
    }
    out!(
        "rendered {} images on {} threads in {:.1} s: {:.1} images/s, {:.1} frames/s",
        stats.images,
        stats.threads,
        stats.elapsed.as_secs_f64(),
        stats.images_per_s(),
        stats.fps()
    );
    if midi_left_out > 0 && audio.is_some() {
        out!("note: {midi_left_out} MIDI sound(s) left out of the audio");
    }
    out!("took {:.1} s", started.elapsed().as_secs_f64());
    drop(work);
    Ok(VideoReport {
        frames,
        fps,
        timeline_ms: plan.total_ms,
        audio: audio.is_some(),
        stats,
    })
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
    fn odd_sizes_are_refused_up_front_for_subsampled_formats() {
        assert_eq!(chroma_subsampling("yuv420p"), (2, 2));
        assert_eq!(chroma_subsampling("yuv422p10le"), (2, 1));
        assert_eq!(chroma_subsampling("nv12"), (2, 2));
        assert_eq!(chroma_subsampling("yuv444p"), (1, 1));
        assert_eq!(chroma_subsampling("bgr0"), (1, 1));
        assert_eq!(chroma_subsampling("yuv411p"), (4, 1));
        assert!(check_size_for("yuv420p", 1920, 1080).is_ok());
        let e = check_size_for("yuv420p", 1919, 1081).unwrap_err();
        assert!(e.contains("--size 1920x1082"), "{e}");
        let e = check_size_for("yuv422p10le", 1001, 999).unwrap_err();
        assert!(e.contains("--size 1002x999"), "{e}");
        assert!(check_size_for("yuv444p", 1919, 1081).is_ok());
        assert!(check_size_for("bgr0", 17, 17).is_ok());
    }

    #[test]
    fn yuv_output_is_converted_and_tagged_bt709() {
        let a = color_args("yuv420p");
        let i = a.iter().position(|x| x == "-vf").unwrap();
        assert!(
            a[i + 1].contains("out_color_matrix=bt709") && a[i + 1].contains("out_range=limited")
        );
        assert!(a[i + 1].contains("format=yuv420p,setparams="));
        for (k, v) in [
            ("-colorspace", "bt709"),
            ("-color_primaries", "bt709"),
            ("-color_trc", "bt709"),
            ("-color_range", "tv"),
        ] {
            let j = a.iter().position(|x| x == k).unwrap();
            assert_eq!(a[j + 1], v);
        }
        assert!(color_args("yuvj420p").iter().any(|x| x == "pc"));
        assert!(color_args("yuv422p10le").iter().any(|x| x == "bt709"));
        assert!(color_args("bgr0").is_empty());
        assert!(color_args("gbrp").is_empty());
    }

    #[test]
    fn part_files_replace_the_target_only_when_complete() {
        let d = scratch("part");
        std::fs::create_dir_all(&d).unwrap();
        let target = d.join("movie.mp4");
        std::fs::write(&target, b"old").unwrap();
        // Failed: the part file goes, the old file stays.
        {
            let p = Part::new(&target, false, true).unwrap();
            assert_eq!(p.path, d.join("movie.mp4.part"));
            std::fs::write(&p.path, b"half").unwrap();
        }
        assert!(!d.join("movie.mp4.part").exists());
        assert_eq!(std::fs::read(&target).unwrap(), b"old");
        // Complete: it replaces the target.
        let p = Part::new(&target, false, true).unwrap();
        std::fs::write(&p.path, b"new").unwrap();
        p.commit().unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"new");
        assert!(!d.join("movie.mp4.part").exists());
        // An unknown container keeps its extension last.
        assert_eq!(
            Part::new(&d.join("m.xyz"), false, false).unwrap().path,
            d.join("m.xyz.part.xyz")
        );
        // PNG sequences: earlier frames are replaced only on success; other files stay.
        let out = d.join("frames");
        std::fs::create_dir_all(&out).unwrap();
        std::fs::write(out.join("frame_000000.png"), b"old0").unwrap();
        std::fs::write(out.join("frame_000001.png"), b"old1").unwrap();
        std::fs::write(out.join("notes.txt"), b"mine").unwrap();
        {
            let p = Part::new(&out, true, false).unwrap();
            assert!(p.path.is_dir());
            std::fs::write(p.path.join("frame_000000.png"), b"x").unwrap();
        }
        assert!(!d.join("frames.part").exists());
        assert_eq!(
            std::fs::read(out.join("frame_000001.png")).unwrap(),
            b"old1"
        );
        let p = Part::new(&out, true, false).unwrap();
        std::fs::write(p.path.join("frame_000000.png"), b"new0").unwrap();
        p.commit().unwrap();
        assert_eq!(
            std::fs::read(out.join("frame_000000.png")).unwrap(),
            b"new0"
        );
        assert!(!out.join("frame_000001.png").exists());
        assert_eq!(std::fs::read(out.join("notes.txt")).unwrap(), b"mine");
        assert!(!d.join("frames.part").exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn held_reasons_are_sorted() {
        use mm_movie::smooth::Hold;
        let mut m = std::collections::HashMap::new();
        assert_eq!(held_reasons(&m), "none");
        for (k, n) in [
            (Hold::Pause, 2),
            (Hold::Camera, 5),
            (Hold::Transition, 2),
            (Hold::Duration, 9),
        ] {
            m.insert(k, n);
        }
        let names = |k: Hold| k.name();
        let mut want = [(2, names(Hold::Pause)), (2, names(Hold::Transition))];
        want.sort_by_key(|w| w.1);
        assert_eq!(
            held_reasons(&m),
            format!(
                "9 {}, 5 {}, 2 {}, 2 {}",
                names(Hold::Duration),
                names(Hold::Camera),
                want[0].1,
                want[1].1
            )
        );
    }

    /// A `.part` path that already exists (another export running, or the user's own
    /// directory) is never overwritten or deleted: the part takes the next free name.
    #[test]
    fn part_paths_are_reserved_exclusively() {
        let d = scratch("part-taken");
        std::fs::create_dir_all(&d).unwrap();
        let out = d.join("frames");
        let theirs = d.join("frames.part");
        std::fs::create_dir_all(&theirs).unwrap();
        std::fs::write(theirs.join("keep.txt"), b"mine").unwrap();
        {
            let p = Part::new(&out, true, false).unwrap();
            assert_eq!(p.path, d.join("frames.part-1"));
            std::fs::write(p.path.join("frame_000000.png"), b"x").unwrap();
            // a second export at the same time gets its own
            let q = Part::new(&out, true, false).unwrap();
            assert_eq!(q.path, d.join("frames.part-2"));
        }
        assert_eq!(std::fs::read(theirs.join("keep.txt")).unwrap(), b"mine");
        assert!(!d.join("frames.part-1").exists() && !d.join("frames.part-2").exists());
        // files: an existing part file (or a link) is left alone
        let target = d.join("movie.mp4");
        std::fs::write(d.join("movie.mp4.part"), b"other").unwrap();
        {
            let p = Part::new(&target, false, true).unwrap();
            assert_eq!(p.path, d.join("movie.mp4.part-1"));
            assert_eq!(std::fs::read(&p.path).unwrap(), b"");
        }
        assert_eq!(std::fs::read(d.join("movie.mp4.part")).unwrap(), b"other");
        assert!(!d.join("movie.mp4.part-1").exists());
        assert_eq!(
            Part::new(&d.join("m.xyz"), false, false).unwrap().path,
            d.join("m.xyz.part.xyz")
        );
        let _ = std::fs::remove_dir_all(&d);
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
