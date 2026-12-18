//! Movie sounds (`MSND`, `SRC/ENGINE/MSND.CPP`) and the length of their data.
//!
//! ```text
//! MSND   MSNDF {bo, osk, sty, vlmDefault, fInvalid}; the chunk name is the sound's name
//!  +--WAVE chid 0   a RIFF WAVE file (PCM or MS ADPCM; others from newer Windows)
//!  +--MIDS chid 0   a Kauai midi stream (see below)
//! ```
//!
//! An MSND without a child is a "no sound" (silence); one with `fInvalid` set was deleted.
//! Lengths are needed to play "wait for sound" pauses the way 3DMM does.
//!
//! A Kauai midi stream (`kauai/SRC/MIDI.CPP`, `MSTP::FGetEvent`) is a sequence of
//! `(delta time in milliseconds as a MIDI variable-length number, event)` with running
//! status; tempo was already applied when it was compiled from a standard MIDI file.

use std::borrow::Cow;
use std::collections::HashMap;

use mm_chunky::{Chunk, ChunkId, ChunkyFile};
use mm_core::{ByteOrder, ByteReader, ChildId, Error, Result};

use crate::file::{SoundType, tags};
use crate::mp3;

/// The sound data an MSND plays.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SoundKind {
    /// A RIFF WAVE.
    Wave {
        /// `wFormatTag` (1 = PCM, 2 = MS ADPCM, 0x31 = GSM 6.10, 0x55 = MP3).
        format: u16,
        channels: u16,
        rate: u32,
    },
    /// A Kauai midi stream.
    Midi,
    /// Another chunk type.
    Other,
}

/// What an MSND chunk says about a sound.
#[derive(Debug, Clone, PartialEq)]
pub struct SoundInfo {
    /// The MSND's name.
    pub name: String,
    pub sty: SoundType,
    /// `vlmDefault`.
    pub default_volume: i32,
    /// `fInvalid`: deleted sound.
    pub invalid: bool,
    /// The data chunk (`None` = "no sound").
    pub data: Option<ChunkId>,
    pub kind: Option<SoundKind>,
    /// Length of one play in milliseconds, if it could be determined.
    pub duration_ms: Option<f64>,
}

/// The formats and lengths of one file's sound data, so that data many `MSND`s or scenes
/// share is measured once (that of an MP3 takes going through all of it).
#[derive(Debug, Default)]
pub struct Measured(HashMap<ChunkId, (Option<SoundKind>, Option<f64>)>);

impl SoundInfo {
    /// Decode the MSND chunk `c` of `file` (and measure its data).
    pub fn from_chunk(file: &ChunkyFile, c: &Chunk) -> Result<SoundInfo> {
        Ok(Self::read(file, c)?.0)
    }

    /// [`from_chunk`](Self::from_chunk) for several of the same `file`.
    pub fn from_chunk_with(
        file: &ChunkyFile,
        c: &Chunk,
        measured: &mut Measured,
    ) -> Result<SoundInfo> {
        let mut info = Self::header(file, c)?;
        if let Some(id) = info.data {
            (info.kind, info.duration_ms) = *measured.0.entry(id).or_insert_with(|| {
                file.data_of(id.tag, id.number)
                    .map_or((None, None), |d| measure(id, &d))
            });
        }
        Ok(info)
    }

    /// [`from_chunk`](Self::from_chunk) and the data itself, for one that goes on to play
    /// it: `None` if there is none (`data` is `None`) or it can't be read.
    pub fn read<'a>(file: &'a ChunkyFile, c: &Chunk) -> Result<(SoundInfo, Option<Cow<'a, [u8]>>)> {
        let mut info = Self::header(file, c)?;
        let sound = info
            .data
            .and_then(|id| Some((id, file.data_of(id.tag, id.number).ok()?)));
        let Some((id, d)) = sound else {
            return Ok((info, None));
        };
        (info.kind, info.duration_ms) = measure(id, &d);
        Ok((info, Some(d)))
    }

    /// The MSND chunk itself, and which chunk its data is.
    fn header(file: &ChunkyFile, c: &Chunk) -> Result<SoundInfo> {
        let data = file.data(c)?;
        if data.len() > 16 || data.len() < 12 {
            return Err(Error::invalid(format!("MSNDF is {} bytes", data.len())));
        }
        let (mut r, _) = ByteReader::with_bo_osk(&data, "MSNDF")?;
        let sty = SoundType::from_raw(r.i32()?);
        let default_volume = r.i32()?;
        let invalid = r.i32().map(|v| v != 0).unwrap_or(false);
        let mut info = SoundInfo {
            name: c.name.clone().unwrap_or_default(),
            sty,
            default_volume,
            invalid,
            data: None,
            kind: None,
            duration_ms: None,
        };
        // MSND::_FInit: the child with chid kchidSnd (0), whatever its tag.
        if !invalid {
            info.data = c.kids.iter().find(|k| k.chid == ChildId(0)).map(|k| k.id);
        }
        Ok(info)
    }

    /// Whether playing it makes no sound.
    pub fn is_silent(&self) -> bool {
        self.invalid || self.data.is_none()
    }
}

/// Kind and length of the sound data `d` of chunk `id`.
fn measure(id: ChunkId, d: &[u8]) -> (Option<SoundKind>, Option<f64>) {
    match id.tag {
        tags::WAVE => match wave_info(d) {
            Ok((kind, ms)) => (Some(kind), Some(ms)),
            Err(_) => (Some(SoundKind::Other), None),
        },
        tags::MIDS => (Some(SoundKind::Midi), midi_stream_duration(d).ok()),
        _ => (Some(SoundKind::Other), None),
    }
}

/// `wFormatTag` values whose sounds are measured here as `mm_audio::wave` decodes them.
pub const WAVE_GSM610: u16 = 0x31;
pub const WAVE_MPEG_LAYER3: u16 = 0x55;

/// The format tag of a `fmt ` chunk, with `WAVE_FORMAT_EXTENSIBLE` (0xFFFE) resolved to
/// its subformat. `extra` is what follows the 16 standard bytes.
pub fn effective_tag(tag: u16, extra: &[u8]) -> u16 {
    // cbSize, wValidBitsPerSample, dwChannelMask, then the GUID whose first two bytes are
    // the format tag.
    match extra {
        [_, _, _, _, _, _, _, _, a, b, ..] if tag == 0xFFFE && extra.len() >= 2 + 22 => {
            u16::from_le_bytes([*a, *b])
        }
        _ => tag,
    }
}

/// Whether a WAVE can be played at this sample rate.
pub fn playable_rate(rate: u32) -> bool {
    (1..=1_000_000).contains(&rate)
}

/// Bytes of a block of Microsoft's GSM 6.10 (`wFormatTag` 0x31): two frames.
pub const GSM_BLOCK: usize = 65;
/// Samples a GSM 6.10 frame decodes to.
pub const GSM_FRAME: usize = 160;

/// Samples `bytes` bytes of GSM 6.10 data decode to: 320 a block, and 160 for the first
/// frame (32½ bytes) of a block cut short.
pub fn gsm_samples(bytes: usize) -> u64 {
    let half = bytes % GSM_BLOCK > GSM_BLOCK / 2;
    (bytes / GSM_BLOCK * 2 + usize::from(half)) as u64 * GSM_FRAME as u64
}

/// Format and length (ms) of a RIFF WAVE file. The length is the one `mm_audio::wave`
/// decodes: for GSM 6.10 that of the blocks, cut to a `fact` within the last one; for MP3
/// that of the frames ([`mp3`]), as neither `fact` nor the byte rate tells it. One of these
/// that can't be decoded has no length.
pub fn wave_info(data: &[u8]) -> Result<(SoundKind, f64)> {
    if data.len() < 12 || &data[0..4] != b"RIFF" || &data[8..12] != b"WAVE" {
        return Err(Error::invalid("not a RIFF WAVE"));
    }
    let mut pos = 12usize;
    let mut fmt: Option<(u16, u16, u32, u32, u16)> = None;
    let mut fact: Option<u32> = None;
    let mut body_data: Option<&[u8]> = None;
    // Chunk lengths are untrusted 32-bit values: on 32-bit targets (wasm) they can wrap
    // a usize, so every step is checked.
    while let Some(body_start) = pos.checked_add(8).filter(|&e| e <= data.len()) {
        let id = &data[pos..pos + 4];
        let len = u32::from_le_bytes([data[pos + 4], data[pos + 5], data[pos + 6], data[pos + 7]]);
        let len = usize::try_from(len).unwrap_or(usize::MAX);
        let body_end = body_start
            .checked_add(len)
            .map_or(data.len(), |e| e.min(data.len()));
        let body = &data[body_start..body_end];
        let mut r = ByteReader::new(body, ByteOrder::Little);
        match id {
            b"fmt " if fmt.is_none() => {
                let tag = r.u16()?;
                let channels = r.u16()?;
                let rate = r.u32()?;
                let avg = r.u32()?;
                let align = r.u16()?;
                let format = effective_tag(tag, body.get(16..).unwrap_or_default());
                fmt = Some((format, channels, rate, avg, align));
            }
            b"fact" => fact = r.u32().ok().or(fact),
            b"data" if body_data.is_none() => body_data = Some(body),
            _ => {}
        }
        match body_start
            .checked_add(len)
            .and_then(|e| e.checked_add(len & 1))
        {
            Some(next) => pos = next,
            None => break,
        }
    }
    let (format, channels, rate, avg, align) =
        fmt.ok_or_else(|| Error::invalid("WAVE without fmt"))?;
    let body = body_data.ok_or_else(|| Error::invalid("WAVE without data"))?;
    let bytes = body.len();
    let exact = match format {
        WAVE_GSM610 if !playable_rate(rate) => Some((1, 0)),
        WAVE_GSM610 => {
            let n = gsm_samples(bytes);
            let fact = fact.map_or(0, u64::from);
            let last_block = n.saturating_sub(2 * GSM_FRAME as u64)..n;
            let n = if fact > 0 && last_block.contains(&(fact - 1)) {
                fact
            } else {
                n
            };
            Some((rate, n))
        }
        WAVE_MPEG_LAYER3 => Some(mp3::length(body).map_or((1, 0), |(r, n)| (r, n as u64))),
        _ => None,
    };
    if let Some((r, n)) = exact {
        let kind = SoundKind::Wave {
            format,
            channels,
            rate,
        };
        return Ok((kind, n as f64 * 1000.0 / f64::from(r)));
    }
    // A `fact` of 0, or one ending more than a block before the data does, is a writer's
    // mistake: the length then comes from the data (as `mm_audio::wave` decodes it).
    let fact = fact.filter(|&n| {
        n > 0
            && (avg == 0
                || rate == 0
                || f64::from(n) * 1000.0 / f64::from(rate)
                    + f64::from(align) * 1000.0 / f64::from(avg)
                    > bytes as f64 * 1000.0 / f64::from(avg))
    });
    let ms = match (format, fact) {
        (1, _) | (_, None) => {
            if avg == 0 {
                return Err(Error::invalid("WAVE: zero byte rate"));
            }
            bytes as f64 * 1000.0 / avg as f64
        }
        (_, Some(samples)) => {
            if rate == 0 {
                return Err(Error::invalid("WAVE: zero sample rate"));
            }
            samples as f64 * 1000.0 / rate as f64
        }
    };
    Ok((
        SoundKind::Wave {
            format,
            channels,
            rate,
        },
        ms,
    ))
}

fn read_var(d: &[u8], pos: &mut usize) -> Option<u64> {
    let mut v: u64 = 0;
    for _ in 0..5 {
        let b = *d.get(*pos)?;
        *pos += 1;
        v = (v << 7) | u64::from(b & 0x7F);
        if b & 0x80 == 0 {
            return Some(v);
        }
    }
    None
}

/// Length (ms) of a Kauai midi stream: the time stamp of its last event.
pub fn midi_stream_duration(d: &[u8]) -> Result<f64> {
    let mut pos = 0usize;
    let mut ts: u64 = 0;
    let mut last_event_ts: u64 = 0;
    let mut status: u8 = 0;
    let bad = || Error::invalid("MIDS: malformed stream");
    while pos < d.len() {
        let dt = read_var(d, &mut pos).ok_or_else(bad)?;
        ts = ts.saturating_add(dt);
        if pos >= d.len() {
            break;
        }
        if d[pos] & 0x80 != 0 {
            status = d[pos];
            pos += 1;
        }
        let params = match status & 0xF0 {
            0x80 | 0x90 | 0xA0 | 0xB0 | 0xE0 => 2,
            0xC0 | 0xD0 => 1,
            0xF0 => match status & 0x0F {
                0x02 => 2,
                0x01 | 0x03 => 1,
                0x06 | 0x08 | 0x0A | 0x0B | 0x0C | 0x0E => {
                    status = 0;
                    0
                }
                0x00 | 0x07 => {
                    let n = read_var(d, &mut pos).ok_or_else(bad)? as usize;
                    pos = pos.checked_add(n).ok_or_else(bad)?;
                    continue;
                }
                0x0F => {
                    pos += 1; // meta type
                    let n = read_var(d, &mut pos).ok_or_else(bad)? as usize;
                    pos = pos.checked_add(n).ok_or_else(bad)?;
                    continue;
                }
                _ => return Err(bad()),
            },
            _ => return Err(bad()),
        };
        if pos + params > d.len() {
            break;
        }
        pos += params;
        last_event_ts = ts;
    }
    Ok(last_event_ts as f64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn midi_basic() {
        // dt 0 program change; dt 1000 note on; dt 500 note off (running status).
        let s = [
            0x00, 0xC0, 0x05, 0x87, 0x68, 0x90, 60, 100, 0x83, 0x74, 60, 0,
        ];
        assert_eq!(midi_stream_duration(&s).unwrap(), 1500.0);
    }

    #[test]
    fn shared_data_is_measured_once() {
        let stream = [0x87, 0x68, 0x90, 60, 100];
        let msnd: Vec<u8> = [1, 0, 3, 3, 2, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0].to_vec();
        let mut w = mm_chunky::ChunkyWriter::new(mm_core::ChunkTag::new(b"TEST"));
        w.add(tags::MIDS, 7, mm_chunky::ChunkData::Raw(stream.to_vec()))
            .unwrap();
        for cno in 0..2 {
            w.add(tags::MSND, cno, mm_chunky::ChunkData::Raw(msnd.clone()))
                .unwrap();
            w.add_child((tags::MSND, cno), (tags::MIDS, 7), 0).unwrap();
        }
        let file = ChunkyFile::from_bytes(w.finish().unwrap()).unwrap();
        let mut measured = Measured::default();
        for c in file.chunks_with_tag(tags::MSND) {
            let info = SoundInfo::from_chunk_with(&file, c, &mut measured).unwrap();
            assert_eq!(info, SoundInfo::from_chunk(&file, c).unwrap());
            assert_eq!(info.duration_ms, Some(1000.0));
            assert_eq!(measured.0.len(), 1);
            // The second is taken from here.
            assert!(measured.0.contains_key(&info.data.unwrap()));
        }
    }

    #[test]
    fn wave_pcm() {
        let mut w = Vec::new();
        w.extend_from_slice(b"RIFF\0\0\0\0WAVEfmt ");
        w.extend_from_slice(&16u32.to_le_bytes());
        w.extend_from_slice(&1u16.to_le_bytes());
        w.extend_from_slice(&1u16.to_le_bytes());
        w.extend_from_slice(&11025u32.to_le_bytes());
        w.extend_from_slice(&11025u32.to_le_bytes());
        w.extend_from_slice(&1u16.to_le_bytes());
        w.extend_from_slice(&8u16.to_le_bytes());
        w.extend_from_slice(b"data");
        w.extend_from_slice(&11025u32.to_le_bytes());
        w.extend(std::iter::repeat_n(0x80u8, 11025));
        let (_, ms) = wave_info(&w).unwrap();
        assert!((ms - 1000.0).abs() < 1e-9);
        // A chunk claiming 4 GiB after the data (it would wrap a 32-bit usize).
        w.extend_from_slice(b"junk");
        w.extend_from_slice(&u32::MAX.to_le_bytes());
        w.extend_from_slice(&[1, 2, 3]);
        let (_, ms) = wave_info(&w).unwrap();
        assert!((ms - 1000.0).abs() < 1e-9);
        // ... or before everything.
        let mut v = b"RIFF\0\0\0\0WAVEjunk".to_vec();
        v.extend_from_slice(&u32::MAX.to_le_bytes());
        v.extend_from_slice(&w[12..]);
        assert!(wave_info(&v).is_err());
    }

    #[test]
    fn wave_fact_zero_or_stale_is_ignored() {
        // MS ADPCM, 11025 Hz mono, 256-byte blocks of 500 samples: 4 blocks, 2000 samples.
        let wave = |fact: u32| {
            let mut w = b"RIFF\0\0\0\0WAVEfmt ".to_vec();
            w.extend_from_slice(&16u32.to_le_bytes());
            w.extend_from_slice(&2u16.to_le_bytes());
            w.extend_from_slice(&1u16.to_le_bytes());
            w.extend_from_slice(&11025u32.to_le_bytes());
            w.extend_from_slice(&5644u32.to_le_bytes());
            w.extend_from_slice(&256u16.to_le_bytes());
            w.extend_from_slice(&4u16.to_le_bytes());
            w.extend_from_slice(b"fact");
            w.extend_from_slice(&4u32.to_le_bytes());
            w.extend_from_slice(&fact.to_le_bytes());
            w.extend_from_slice(b"data");
            w.extend_from_slice(&1024u32.to_le_bytes());
            w.extend(std::iter::repeat_n(0u8, 1024));
            wave_info(&w).unwrap().1
        };
        assert!((wave(1990) - 1990.0 * 1000.0 / 11025.0).abs() < 1e-9);
        let by_bytes = 1024.0 * 1000.0 / 5644.0;
        assert!((wave(0) - by_bytes).abs() < 1e-9);
        assert!((wave(100) - by_bytes).abs() < 1e-9);
    }

    proptest! {
        #[test]
        fn never_panics(d in proptest::collection::vec(any::<u8>(), 0..200)) {
            let _ = midi_stream_duration(&d);
            let _ = wave_info(&d);
            let mut w = b"RIFF\0\0\0\0WAVE".to_vec();
            w.extend_from_slice(&d);
            let _ = wave_info(&w);
        }
    }
}
