//! The library behind `mmmovie`: playing a movie into PNG frames, video (ffmpeg) or WAVE
//! audio. `movie-player`'s Export dialog runs the same [`media::video_cmd`].
//!
//! * [`output`] — the selection plan, PNG frames + ffconcat timeline, events, sounds.
//! * [`export`] — video frames at a constant rate (smooth motion, any size), rendered in
//!   parallel and delivered in order.
//! * [`media`] — `video`: the audio track, ffmpeg encoders, PNG sequences.
//! * [`audio`] — the built-in mix.
//! * [`corpus`] — the local community-movie corpus: index, robustness check, baseline.

pub mod audio;
pub mod corpus;
pub mod dump;
pub mod edition;
pub mod export;
pub mod info;
pub mod media;
pub mod output;
pub mod proc;
pub mod synth;

use std::path::PathBuf;

use clap::ValueEnum;
use mm_movie::render::{Fit, Mode, RenderSettings, Upscale};

pub type Res<T> = Result<T, String>;

/// `println!` that exits quietly when stdout is closed (e.g. piped to `head`).
#[macro_export]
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

/// How `video` makes its audio track.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum AudioEngine {
    /// Built-in mixer and SoundFont synthesizer (mm-audio)
    Native,
    /// ffmpeg filter graphs, MIDI through FluidSynth
    Ffmpeg,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum ModeArg {
    /// 8-bit, like 3DMM
    Faithful,
    /// Truecolor with filtered textures
    Smooth,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum FitArg {
    /// Fit inside, black bars where the shapes differ
    Letterbox,
    /// Fill, cutting off the overflow
    Crop,
    /// Stretch to the output's shape
    Stretch,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum UpscaleArg {
    /// Nearest neighbour (blocky, exact pixels)
    Nearest,
    /// Bilinear (soft)
    Bilinear,
    /// Edge-aware xBRZ-style upscaling (sharp edges)
    Xbrz,
    /// Lanczos-3 (sharp, slight ringing)
    Lanczos,
}

/// Ready-made combinations of the video options; any option given explicitly wins.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum Preset {
    /// As 3DMM shows it: 8-bit, 544x306, 6 fps steps (30 fps video), H.264
    Faithful,
    /// Truecolor, 1920x1080, smooth motion at 24 fps, xBRZ backgrounds, 2x supersampling
    #[value(name = "smooth-1080p")]
    Smooth1080p,
    /// Truecolor, 3840x2160, smooth motion at 24 fps, xBRZ backgrounds, 2x supersampling,
    /// H.265
    #[value(name = "smooth-4k")]
    Smooth4k,
}

/// Video codecs (`--codec`), mapped to the ffmpeg encoders found.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum CodecArg {
    /// H.264 (libx264)
    H264,
    /// H.265 / HEVC (libx265)
    H265,
    /// VP9 (libvpx-vp9)
    Vp9,
    /// AV1 (libsvtav1, libaom-av1 or librav1e)
    Av1,
    /// Apple ProRes 422 HQ (prores_ks)
    Prores,
    /// FFV1, lossless
    Ffv1,
}

/// `WxH`, or `720p`, `1080p`, `1440p`, `4k` / `2160p` (16:9).
pub fn parse_size(s: &str) -> Result<(u32, u32), String> {
    let named = match s.to_ascii_lowercase().as_str() {
        "stage" | "306p" => Some((544, 306)),
        "720p" => Some((1280, 720)),
        "1080p" | "fhd" => Some((1920, 1080)),
        "1440p" | "qhd" => Some((2560, 1440)),
        "4k" | "2160p" | "uhd" => Some((3840, 2160)),
        _ => None,
    };
    if let Some(v) = named {
        return Ok(v);
    }
    let (w, h) = s
        .split_once(['x', 'X'])
        .ok_or_else(|| format!("{s}: expected WxH (e.g. 1920x1080) or 720p/1080p/1440p/4k"))?;
    let p = |v: &str| {
        v.trim()
            .parse::<u32>()
            .map_err(|_| format!("{s}: expected WxH (e.g. 1920x1080)"))
    };
    let (w, h) = (p(w)?, p(h)?);
    let max = RenderSettings::MAX_SIDE;
    if !(16..=max).contains(&w) || !(16..=max).contains(&h) {
        return Err(format!("{s}: each side must be in 16..={max}"));
    }
    Ok((w, h))
}

/// Options shared by `render`, `video` and `audio`.
#[derive(clap::Args, Clone, Debug)]
pub struct RenderArgs {
    /// The movie (.3mm)
    pub movie: PathBuf,
    /// Only this scene (0-based)
    #[arg(long)]
    pub scene: Option<usize>,
    /// First scene frame (nfrm) with --scene, else first picture index (0-based)
    #[arg(long)]
    pub from: Option<i64>,
    /// Last scene frame (nfrm) with --scene, else last picture index (inclusive)
    #[arg(long)]
    pub to: Option<i64>,
    /// Output scale: 544x306 times N (ignored with --size) [default: 1]
    #[arg(long, value_parser = clap::value_parser!(u32).range(1..=8))]
    pub scale: Option<u32>,
    /// Output size: WxH, or 720p, 1080p, 1440p, 4k (the stage is placed by --fit)
    #[arg(long, value_parser = parse_size, value_name = "WxH")]
    pub size: Option<(u32, u32)>,
    /// How the 16:9 stage fits an output of another shape [default: letterbox]
    #[arg(long, value_enum)]
    pub fit: Option<FitArg>,
    /// Background upscaling (smooth mode; depth is always nearest) [default: nearest]
    #[arg(long, value_enum)]
    pub upscale: Option<UpscaleArg>,
    /// Rendering mode [default: faithful]
    #[arg(long, value_enum)]
    pub mode: Option<ModeArg>,
    /// Supersampling of the 3-D part, 1-4 [default: 1]
    #[arg(long = "ss", value_parser = clap::value_parser!(u32).range(1..=4))]
    pub supersample: Option<u32>,
    /// Don't draw text boxes
    #[arg(long)]
    pub no_text: bool,
    /// How long "wait for a click" pauses last, in seconds
    #[arg(long, default_value_t = 3.0)]
    pub click_pause: f64,
    /// Pictures per second synthesized for dissolves and fades in `render` (default 15;
    /// `video` samples them at its frame rate)
    #[arg(long)]
    pub transition_fps: Option<f64>,
}

impl RenderArgs {
    /// Arguments for the whole of `movie` with every other option at its default.
    pub fn new(movie: PathBuf) -> RenderArgs {
        RenderArgs {
            movie,
            scene: None,
            from: None,
            to: None,
            scale: None,
            size: None,
            fit: None,
            upscale: None,
            mode: None,
            supersample: None,
            no_text: false,
            click_pause: 3.0,
            transition_fps: None,
        }
    }

    /// The render settings: the explicit options, else `preset`'s, else the defaults.
    pub fn settings(&self, preset: Option<Preset>) -> RenderSettings {
        let p = preset_render(preset);
        RenderSettings {
            scale: self.scale.unwrap_or(1),
            mode: match self.mode {
                Some(ModeArg::Faithful) => Mode::Faithful,
                Some(ModeArg::Smooth) => Mode::Smooth,
                None => p.mode,
            },
            supersample: self.supersample.unwrap_or(p.supersample),
            text: !self.no_text,
            size: self
                .size
                .or(if self.scale.is_some() { None } else { p.size }),
            fit: match self.fit {
                Some(FitArg::Letterbox) => Fit::Letterbox,
                Some(FitArg::Crop) => Fit::Crop,
                Some(FitArg::Stretch) => Fit::Stretch,
                None => p.fit,
            },
            upscale: match self.upscale {
                Some(UpscaleArg::Nearest) => Upscale::Nearest,
                Some(UpscaleArg::Bilinear) => Upscale::Bilinear,
                Some(UpscaleArg::Xbrz) => Upscale::Xbrz,
                Some(UpscaleArg::Lanczos) => Upscale::Lanczos3,
                None => p.upscale,
            },
        }
    }
}

/// A preset's render settings (the defaults without one).
pub fn preset_render(p: Option<Preset>) -> RenderSettings {
    let base = RenderSettings::default();
    match p {
        None | Some(Preset::Faithful) => base,
        Some(Preset::Smooth1080p) => RenderSettings {
            mode: Mode::Smooth,
            supersample: 2,
            size: Some((1920, 1080)),
            upscale: Upscale::Xbrz,
            ..base
        },
        Some(Preset::Smooth4k) => RenderSettings {
            mode: Mode::Smooth,
            supersample: 2,
            size: Some((3840, 2160)),
            upscale: Upscale::Xbrz,
            ..base
        },
    }
}

/// A preset's frame rate, smooth motion and codec (the defaults without one).
pub fn preset_video(p: Option<Preset>) -> (f64, bool, CodecArg) {
    match p {
        None | Some(Preset::Faithful) => (30.0, false, CodecArg::H264),
        Some(Preset::Smooth1080p) => (24.0, true, CodecArg::H264),
        Some(Preset::Smooth4k) => (24.0, true, CodecArg::H265),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(parse_size("1080p"), Ok((1920, 1080)));
        assert_eq!(parse_size("4K"), Ok((3840, 2160)));
        assert_eq!(parse_size("1440x1080"), Ok((1440, 1080)));
        assert!(parse_size("10x10").is_err());
        assert!(parse_size("big").is_err());
    }

    #[test]
    fn explicit_options_override_presets() {
        let mut a = RenderArgs::new("m.3mm".into());
        let s = a.settings(Some(Preset::Smooth1080p));
        assert_eq!(s.size, Some((1920, 1080)));
        assert_eq!(s.mode, Mode::Smooth);
        a.upscale = Some(UpscaleArg::Nearest);
        a.supersample = Some(1);
        a.mode = Some(ModeArg::Faithful);
        let s = a.settings(Some(Preset::Smooth1080p));
        assert_eq!(
            (s.upscale, s.supersample, s.mode),
            (Upscale::Nearest, 1, Mode::Faithful)
        );
        // --scale replaces a preset's size.
        a.scale = Some(2);
        assert_eq!(a.settings(Some(Preset::Smooth4k)).size, None);
        assert_eq!(
            a.settings(None),
            RenderSettings {
                scale: 2,
                ..RenderSettings::default()
            }
        );
    }
}
