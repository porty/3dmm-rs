//! MP3 decoding (`wFormatTag` 0x55): the frames `mm_movie::mp3` finds, each decoded by
//! `symphonia`'s decoder.
//!
//! The sound is as long as its frames, whatever they hold: one that can't be decoded (its
//! data is corrupt, or began in a frame that is missing) is silence, and the encoder's delay
//! at the start stays (what the Windows codec did with it isn't known). The rate and
//! channels are the frames', not the `fmt` chunk's.

use mm_movie::mp3::{MAX_SAMPLES, frames, length};
use symphonia_bundle_mp3::MpaDecoder;
use symphonia_core::audio::{Audio, GenericAudioBufferRef};
use symphonia_core::codecs::audio::well_known::CODEC_ID_MP3;
use symphonia_core::codecs::audio::{AudioCodecParameters, AudioDecoder, AudioDecoderOptions};
use symphonia_core::packet::PacketRef;
use symphonia_core::units::{Duration, Timestamp};

use crate::wave::{Pcm, WaveError};

fn decoder() -> Result<MpaDecoder, WaveError> {
    let mut p = AudioCodecParameters::new();
    p.for_codec(CODEC_ID_MP3);
    MpaDecoder::try_new(&p, &AudioDecoderOptions::default())
        .map_err(|_| WaveError::BadFmt("MP3 decoder"))
}

/// Decode a WAVE's data to mono samples.
pub fn decode(data: &[u8]) -> Result<Pcm, WaveError> {
    let (rate, n) = length(data).ok_or(WaveError::BadFmt("no MP3 frames in the data"))?;
    let mut samples: Vec<f32> = Vec::new();
    samples
        .try_reserve_exact(n + 1152)
        .map_err(|_| WaveError::BadFmt("MP3 too long"))?;
    let mut dec = decoder()?;
    let mut before = None;
    let mut last = Vec::new();
    for f in frames(data) {
        if samples.len() >= MAX_SAMPLES {
            break;
        }
        // The decoder keeps to the number of channels it started with; and after a gap, what
        // it holds of the frames before isn't what the next one goes on from.
        let now = (f.channels, f.start);
        if before.is_some_and(|b| b != now) {
            dec = decoder()?;
        }
        before = Some((f.channels, f.start + f.len));
        let bytes = data.get(f.start..f.start + f.len).unwrap_or_else(|| {
            last.extend_from_slice(&data[f.start..]);
            last.resize(f.len, 0);
            &last
        });
        let end = samples.len() + usize::from(f.samples);
        let packet = PacketRef::new(0, Timestamp::ZERO, Duration::ZERO, bytes);
        if let Ok(GenericAudioBufferRef::F32(b)) = dec.decode_ref(&packet) {
            let planes = || (0..b.num_planes()).filter_map(|i| b.plane(i));
            let ch = planes().count().max(1) as f32;
            samples.extend((0..b.frames().min(f.samples.into())).map(|k| {
                // Loud sounds decode to a little over full scale.
                let sum: f32 = planes().map(|p| p[k].clamp(-1.0, 1.0)).sum();
                if sum.is_finite() { sum / ch } else { 0.0 }
            }));
        }
        samples.resize(end, 0.0);
    }
    samples.truncate(MAX_SAMPLES);
    Ok(Pcm { rate, samples })
}
