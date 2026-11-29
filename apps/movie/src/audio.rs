//! The built-in audio engine (`--audio-engine native`, the default): the selection's
//! sound mixed by `mm-audio` into a 16-bit stereo WAVE, MIDI included when a General MIDI
//! SoundFont is found. No external program is needed; `video` hands the file to ffmpeg
//! for muxing, `audio` writes it out.
//!
//! The mix follows the engine's rules (see `docs/audio.md`): the same cue times as the
//! ffmpeg engine, the MIDI streams arbitrated as Kauai's MIDI device does, and the end
//! fade in quarter-second steps.

use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use mm_audio::{Clip, Mixer, Timeline};
use mm_movie::Movie;

use crate::output::{self, Plan};
use crate::{RenderArgs, Res, out};

/// Output rate of the mix.
pub const RATE: u32 = 44_100;

/// A mixed selection.
pub struct NativeMix {
    /// Stereo interleaved, `RATE` Hz, exactly as long as the selection.
    pub samples: Vec<f32>,
    pub wave_cues: usize,
    pub midi_cues: usize,
    /// Why the MIDI cues (if any) are not heard.
    pub midi_missing: Option<String>,
    /// Sounds that could not be decoded.
    pub notes: Vec<String>,
}

impl NativeMix {
    /// Cues mixed.
    pub fn mixed(&self) -> usize {
        self.wave_cues
            + if self.midi_missing.is_none() {
                self.midi_cues
            } else {
                0
            }
    }
}

/// Mix the selection of `plan`. `soundfont`: an explicit SoundFont (else the usual
/// search, `mm_audio::soundfont::find`).
pub fn mix(plan: &Plan, soundfont: Option<&Path>) -> Res<NativeMix> {
    let tl = Arc::new(Timeline::from_states(&plan.all));
    let (w0, w1) = (plan.w0, plan.w1());
    let heard = |c: &&mm_audio::Cue| c.end_ms > w0 && c.start_ms < w1;
    let wave_cues = tl
        .cues
        .iter()
        .filter(heard)
        .filter(|c| matches!(c.clip, Clip::Wave(_)))
        .count();
    let midi_cues = tl
        .cues
        .iter()
        .filter(heard)
        .filter(|c| matches!(c.clip, Clip::Midi(_)))
        .count();
    let mut midi_missing = None;
    let font = if midi_cues > 0 {
        match mm_audio::soundfont::find(soundfont, false)
            .and_then(|p| mm_audio::soundfont::load(&p).map(|f| (p, f)))
        {
            Ok((p, f)) => {
                out!("MIDI: SoundFont {}", p.display());
                Some(f)
            }
            Err(e) => {
                midi_missing = Some(e);
                None
            }
        }
    } else {
        None
    };
    let mut m = Mixer::new(tl.clone(), RATE, font.as_ref());
    if let Some(n) = &m.midi_notice
        && midi_missing.is_none()
        && midi_cues > 0
    {
        midi_missing = Some(n.clone());
    }
    // Exactly as many frames as the selection lasts, from its first frame.
    let a = m.frame_at(w0);
    let frames = (plan.total_ms * f64::from(RATE) / 1000.0).round() as usize;
    let mut samples = vec![0f32; 2 * frames];
    let mut n = a;
    for c in samples.chunks_mut(2 * 8192) {
        crate::proc::check_interrupt()?;
        m.render(n, c);
        n += (c.len() / 2) as u64;
    }
    Ok(NativeMix {
        samples,
        wave_cues,
        midi_cues,
        midi_missing,
        notes: tl.notes.clone(),
    })
}

/// Write the mix as a 16-bit stereo WAVE.
pub fn write_wav(mix: &NativeMix, path: &Path) -> Res<()> {
    std::fs::write(path, mm_audio::wav::encode(&mix.samples, 2, RATE))
        .map_err(|e| format!("{}: {e}", path.display()))
}

/// Report what was left out of a mix.
pub fn report(mix: &NativeMix, what: &str) {
    for n in &mix.notes {
        eprintln!("mmmovie: {n}");
    }
    if let Some(why) = &mix.midi_missing {
        eprintln!(
            "mmmovie: MIDI music is not in the {what} ({why}); {} MIDI cue(s) left out",
            mix.midi_cues
        );
    } else if mix.midi_cues > 0 {
        out!(
            "MIDI: {} cue(s) synthesized with the built-in synthesizer",
            mix.midi_cues
        );
    }
}

/// `mmmovie audio`: the selection's sound as a WAVE file.
pub fn audio_cmd(
    movie: Arc<Movie>,
    args: &RenderArgs,
    output: &Path,
    soundfont: Option<&Path>,
) -> Res<()> {
    let started = Instant::now();
    crate::proc::install_interrupt_handler();
    let plan = output::plan(&movie, args)?;
    let mix = mix(&plan, soundfont)?;
    report(&mix, "audio");
    write_wav(&mix, output)?;
    out!(
        "{}: {:.3} s of audio, {} wave and {} MIDI cue(s) -> {} ({:.1} s)",
        movie.title(),
        plan.total_ms / 1000.0,
        mix.wave_cues,
        mix.midi_cues,
        output.display(),
        started.elapsed().as_secs_f64()
    );
    Ok(())
}
