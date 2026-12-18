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

/// A selection ready to mix: rendered in pieces as it is written ([`write_wav`]), so a
/// long movie is never in memory at once.
pub struct NativeMix {
    mixer: Mixer,
    /// The selection's first frame and its length (stereo frames at `RATE` Hz).
    first: u64,
    pub frames: u64,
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
    let m = Mixer::new(tl.clone(), RATE, font.as_ref());
    if let Some(n) = &m.midi_notice
        && midi_missing.is_none()
        && midi_cues > 0
    {
        midi_missing = Some(n.clone());
    }
    // Exactly as many frames as the selection lasts, from its first frame.
    let first = m.frame_at(w0);
    let frames = (plan.total_ms.max(0.0) * f64::from(RATE) / 1000.0).round() as u64;
    if frames > mm_audio::wav::max_frames(2) {
        return Err(format!(
            "the selection lasts {:.1} h: a WAVE file holds at most {:.1} h of 44.1 kHz stereo \
             (select a part of the movie)",
            plan.total_ms / 3_600_000.0,
            mm_audio::wav::max_frames(2) as f64 / f64::from(RATE) / 3600.0
        ));
    }
    Ok(NativeMix {
        mixer: m,
        first,
        frames,
        wave_cues,
        midi_cues,
        midi_missing,
        notes: tl.notes.clone(),
    })
}

/// Mix and write the selection as a 16-bit stereo WAVE, a piece at a time.
pub fn write_wav(mix: &mut NativeMix, path: &Path) -> Res<()> {
    let err = |e: std::io::Error| format!("{}: {e}", path.display());
    let file = std::io::BufWriter::new(std::fs::File::create(path).map_err(err)?);
    let mut w = mm_audio::wav::WavWriter::new(file, 2, RATE).map_err(err)?;
    const PIECE: u64 = 1 << 16;
    let mut buf = vec![0f32; 2 * PIECE as usize];
    let mut done = 0;
    while done < mix.frames {
        crate::proc::check_interrupt()?;
        let n = PIECE.min(mix.frames - done) as usize;
        let piece = &mut buf[..2 * n];
        mix.mixer.render(mix.first + done, piece);
        w.append(piece).map_err(err)?;
        done += n as u64;
    }
    w.into_inner()
        .into_inner()
        .map_err(|e| err(e.into_error()))?;
    if mix.mixer.midi_failed() {
        eprintln!("mmmovie: the MIDI synthesizer failed on this SoundFont; MIDI was cut off");
    }
    Ok(())
}

/// Report what was left out of a mix.
pub fn report(mix: &NativeMix, what: &str) {
    for n in &mix.notes {
        eprintln!("mmmovie: {n}");
    }
    if let (n @ 1.., all) = mix.mixer.midi_left_out {
        eprintln!(
            "mmmovie: {n} of {all} notes of the MIDI music are left out: pitched too high for \
             the SoundFont"
        );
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
    let mut mix = mix(&plan, soundfont)?;
    report(&mix, "audio");
    write_wav(&mut mix, output)?;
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
