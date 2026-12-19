//! RIFF WAVE decoding to mono `f32` samples.
//!
//! 3DMM handed WAVE chunks to AudioMan (closed source), which used the Windows ACM
//! codecs. The formats found in the shipped content and the sample movies are MS ADPCM
//! (`wFormatTag` 2: 22050 Hz mono in `snds.3cn`, 11025 Hz mono in movies) and 8-bit PCM
//! (22050 Hz mono, in movies), and on the UK disc 16-bit PCM (22050 Hz mono: most of its
//! re-recorded speech in `snds.3cn`); see `docs/audio.md` and `docs/editions.md`. Also
//! decoded, for sounds users imported: PCM 8/16/24/32-bit, IEEE float, IMA ADPCM
//! (`0x11`), mono or stereo; and GSM 6.10 (`0x31`) and MP3 (`0x55`), which many movies of
//! the 3DMM community have.
//!
//! AudioMan's mixer ran at 22050 Hz *mono* (`APPB::_FInitSound(kwav22M16)`), so stereo
//! sounds are mixed down to mono here too.
//!
//! Every length and offset in the file is untrusted: decoding never panics, and stops
//! at the end of the data (a truncated last block is decoded as far as it goes).

use std::fmt;

use mm_movie::sound::{GSM_FRAME, gsm_samples, playable_rate};

use crate::mp3;

/// A decoded sound: mono samples in `[-1, 1]` at `rate`.
#[derive(Clone, PartialEq)]
pub struct Pcm {
    pub rate: u32,
    pub samples: Vec<f32>,
}

impl fmt::Debug for Pcm {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Pcm")
            .field("rate", &self.rate)
            .field("samples", &self.samples.len())
            .finish()
    }
}

impl Pcm {
    /// Length in milliseconds.
    pub fn duration_ms(&self) -> f64 {
        if self.rate == 0 {
            0.0
        } else {
            self.samples.len() as f64 * 1000.0 / f64::from(self.rate)
        }
    }
}

/// `wFormatTag` values.
pub mod format {
    pub const PCM: u16 = 1;
    pub const MS_ADPCM: u16 = 2;
    pub const IEEE_FLOAT: u16 = 3;
    pub const IMA_ADPCM: u16 = 0x11;
    pub const GSM610: u16 = mm_movie::sound::WAVE_GSM610;
    pub const MPEG_LAYER3: u16 = mm_movie::sound::WAVE_MPEG_LAYER3;
    pub const EXTENSIBLE: u16 = 0xFFFE;
    /// Those there is a decoder for.
    pub const DECODED: [u16; 6] = [PCM, MS_ADPCM, IEEE_FLOAT, IMA_ADPCM, GSM610, MPEG_LAYER3];
}

/// What a format tag is called.
pub fn format_name(tag: u16) -> std::borrow::Cow<'static, str> {
    std::borrow::Cow::Borrowed(match tag {
        format::PCM => "PCM",
        format::MS_ADPCM => "MS ADPCM",
        format::IEEE_FLOAT => "IEEE float",
        0x06 => "A-law",
        0x07 => "µ-law",
        format::IMA_ADPCM => "IMA ADPCM",
        0x22 => "TrueSpeech",
        format::GSM610 => "GSM 6.10",
        0x32 => "MSN Audio",
        0x42 => "MS G.723.1",
        0x50 => "MPEG Layer I or II",
        format::MPEG_LAYER3 => "MP3",
        0x75 => "Voxware",
        0x130 => "ACELP.net",
        0x160 | 0x161 => "Windows Media Audio",
        _ => return format!("unknown format 0x{tag:04x}").into(),
    })
}

/// Why a WAVE could not be decoded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WaveError {
    NotRiff,
    NoFmt,
    NoData,
    BadFmt(&'static str),
    /// There is data, but no whole frame or block of sound in it (or it is missing).
    NoSound,
    /// More than is decoded of one sound, or than there is memory for.
    TooLong,
    /// A format this decoder does not know (the `wFormatTag`).
    Unsupported(u16),
}

impl fmt::Display for WaveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            WaveError::NotRiff => write!(f, "not a RIFF WAVE"),
            WaveError::NoFmt => write!(f, "WAVE without a fmt chunk"),
            WaveError::NoData => write!(f, "WAVE without a data chunk"),
            WaveError::BadFmt(w) => write!(f, "bad WAVE fmt: {w}"),
            WaveError::NoSound => write!(f, "damaged: no sound in its data can be decoded"),
            WaveError::TooLong => write!(f, "too long to hold in memory"),
            WaveError::Unsupported(t) => match format_name(*t) {
                // (One without a name has the number in it.)
                std::borrow::Cow::Owned(n) => write!(f, "unsupported WAVE: {n}"),
                n => write!(f, "unsupported WAVE format 0x{t:04x} ({n})"),
            },
        }
    }
}

impl std::error::Error for WaveError {}

/// The `fmt ` chunk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WaveFormat {
    pub tag: u16,
    pub channels: u16,
    pub rate: u32,
    pub avg_bytes: u32,
    pub block_align: u16,
    pub bits: u16,
    /// Bytes after the 16 standard ones (`cbSize` and the codec's data).
    pub extra: Vec<u8>,
}

impl WaveFormat {
    /// The format tag, with `WAVE_FORMAT_EXTENSIBLE` resolved to its subformat.
    pub fn effective_tag(&self) -> u16 {
        mm_movie::sound::effective_tag(self.tag, &self.extra)
    }

    /// A short description ("MS ADPCM 22050 Hz mono").
    pub fn describe(&self) -> String {
        let name = match self.effective_tag() {
            format::PCM => format!("PCM {}-bit", self.bits),
            format::MS_ADPCM => "MS ADPCM".into(),
            format::IEEE_FLOAT => format!("float {}-bit", self.bits),
            format::IMA_ADPCM => "IMA ADPCM".into(),
            format::GSM610 => "GSM 6.10".into(),
            format::MPEG_LAYER3 => "MP3".into(),
            t => format!("format 0x{t:04x}"),
        };
        let ch = match self.channels {
            1 => "mono".to_string(),
            2 => "stereo".to_string(),
            n => format!("{n} channels"),
        };
        format!("{name} {} Hz {ch}", self.rate)
    }
}

/// The chunks of a RIFF WAVE that matter.
#[derive(Debug, Clone)]
pub struct WaveFile<'a> {
    pub format: WaveFormat,
    /// `fact`: samples per channel (compressed formats).
    pub fact: Option<u32>,
    /// What there is of the `data` chunk, and its length by its header.
    pub data: &'a [u8],
    pub data_len: u32,
}

fn le16(b: &[u8], i: usize) -> u16 {
    u16::from_le_bytes([b[i], b[i + 1]])
}

fn le32(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]])
}

/// Split a RIFF WAVE into its chunks (lengths are clamped to the data present, as
/// `mm_movie::sound::wave_info` does).
pub fn parse(data: &[u8]) -> Result<WaveFile<'_>, WaveError> {
    if data.len() < 12 || &data[0..4] != b"RIFF" || &data[8..12] != b"WAVE" {
        return Err(WaveError::NotRiff);
    }
    let mut pos = 12usize;
    let mut fmt: Option<WaveFormat> = None;
    let mut fact = None;
    let mut body_data: Option<(&[u8], u32)> = None;
    while let Some(body_start) = pos.checked_add(8).filter(|&e| e <= data.len()) {
        let id = &data[pos..pos + 4];
        let len = usize::try_from(le32(data, pos + 4)).unwrap_or(usize::MAX);
        let body_end = body_start
            .checked_add(len)
            .map_or(data.len(), |e| e.min(data.len()));
        let body = &data[body_start..body_end];
        match id {
            b"fmt " if fmt.is_none() => {
                if body.len() < 14 {
                    return Err(WaveError::BadFmt("fmt chunk too short"));
                }
                fmt = Some(WaveFormat {
                    tag: le16(body, 0),
                    channels: le16(body, 2),
                    rate: le32(body, 4),
                    avg_bytes: le32(body, 8),
                    block_align: le16(body, 12),
                    bits: if body.len() >= 16 { le16(body, 14) } else { 0 },
                    extra: body.get(16..).unwrap_or_default().to_vec(),
                });
            }
            b"fact" if body.len() >= 4 => fact = Some(le32(body, 0)),
            b"data" if body_data.is_none() => {
                body_data = Some((body, le32(data, pos + 4)));
            }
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
    let format = fmt.ok_or(WaveError::NoFmt)?;
    let (data, data_len) = body_data.ok_or(WaveError::NoData)?;
    Ok(WaveFile {
        format,
        fact,
        data,
        data_len,
    })
}

/// Most samples decoded from one sound (about 6 hours at 44.1 kHz): a guard against
/// absurd headers, far above anything 3DMM could record.
pub const MAX_SAMPLES: usize = 1 << 30;

/// Decode a RIFF WAVE to mono samples.
pub fn decode(data: &[u8]) -> Result<Pcm, WaveError> {
    let w = parse(data)?;
    decode_parsed(&w)
}

/// Decode a parsed WAVE to mono samples.
pub fn decode_parsed(w: &WaveFile<'_>) -> Result<Pcm, WaveError> {
    let f = &w.format;
    // `fact` counts the samples given to the encoder, not its delay before them and the
    // padding after: cutting there would lose the end of the sound. The frames have their
    // own rate and channels.
    if f.effective_tag() == format::MPEG_LAYER3 {
        return mp3::decode(w.data);
    }
    if !playable_rate(f.rate) {
        return Err(WaveError::BadFmt("sample rate"));
    }
    if f.channels == 0 && f.effective_tag() != format::GSM610 {
        return Err(WaveError::BadFmt("no channels"));
    }
    let ch = usize::from(f.channels);
    let mut samples = match f.effective_tag() {
        format::PCM => pcm(w.data, ch, f.bits)?,
        format::IEEE_FLOAT => float(w.data, ch, f.bits)?,
        format::MS_ADPCM => ms_adpcm(w.data, f)?,
        format::IMA_ADPCM => ima_adpcm(w.data, f)?,
        format::GSM610 => gsm(w.data)?,
        t => return Err(WaveError::Unsupported(t)),
    };
    // A fact chunk gives the exact length of compressed data (the last block is padded).
    // Some writers leave it 0 or stale: it is only believed when it ends within the last
    // block, never when it would cut off whole blocks of decoded sound.
    if f.effective_tag() != format::PCM
        && let Some(n) = w.fact
        && fact_plausible(n, samples.len(), samples_per_block(f))
    {
        samples.truncate(n as usize);
    }
    Ok(Pcm {
        rate: f.rate,
        samples,
    })
}

/// Whether [`decode_parsed`] makes sound of it, or nothing of a sound that is empty (as a
/// recording of no length is): a format it decodes, a header it accepts and data that holds
/// some sound. Only the first block is decoded, or an MP3's frames up to the first good one.
pub fn check(w: &WaveFile<'_>) -> Result<(), WaveError> {
    let f = &w.format;
    let empty = w.data_len == 0;
    if f.effective_tag() == format::MPEG_LAYER3 {
        if !empty && !mp3::decodes(w.data)? {
            return Err(WaveError::NoSound);
        }
        return Ok(());
    }
    let block = match f.effective_tag() {
        format::MS_ADPCM | format::IMA_ADPCM => usize::from(f.block_align),
        format::GSM610 => mm_movie::sound::GSM_BLOCK,
        _ => usize::from(f.bits.div_ceil(8)) * usize::from(f.channels),
    };
    let first = decode_parsed(&WaveFile {
        format: f.clone(),
        data: &w.data[..block.min(w.data.len())],
        fact: None,
        data_len: w.data_len,
    })?;
    if first.samples.is_empty() && !empty {
        return Err(WaveError::NoSound);
    }
    Ok(())
}

/// Samples (per channel) a full block of a block-based codec decodes to.
fn samples_per_block(f: &WaveFormat) -> usize {
    let ch = usize::from(f.channels).max(1);
    let align = usize::from(f.block_align);
    match f.effective_tag() {
        format::MS_ADPCM => {
            let full = 2 + align.saturating_sub(7 * ch) * 2 / ch;
            match f.extra.get(2..4) {
                Some(b) => usize::from(u16::from_le_bytes([b[0], b[1]])).clamp(2, full.max(2)),
                None => full,
            }
        }
        format::IMA_ADPCM => 1 + align.saturating_sub(4 * ch) / (4 * ch) * 8,
        format::GSM610 => 2 * GSM_FRAME,
        _ => 1,
    }
}

/// Whether a `fact` length of `fact` samples fits `decoded` samples in blocks of
/// `per_block`: not 0, and not short of the last block.
fn fact_plausible(fact: u32, decoded: usize, per_block: usize) -> bool {
    // In u64: `fact + per_block` overflows a 32-bit `usize` (i686, wasm32).
    fact > 0 && u64::from(fact).saturating_add(per_block.max(1) as u64) > decoded as u64
}

/// Mix `ch` interleaved channels of a frame down to one sample.
fn down(frame: impl Iterator<Item = f32>, ch: usize) -> f32 {
    frame.sum::<f32>() / ch as f32
}

fn pcm(d: &[u8], ch: usize, bits: u16) -> Result<Vec<f32>, WaveError> {
    let bytes = match bits {
        1..=8 => 1,
        9..=16 => 2,
        17..=24 => 3,
        25..=32 => 4,
        _ => return Err(WaveError::BadFmt("PCM bits per sample")),
    };
    let frame = bytes * ch;
    let n = (d.len() / frame).min(MAX_SAMPLES);
    let mut out = Vec::with_capacity(n);
    for fr in d.chunks_exact(frame).take(n) {
        let s = fr.chunks_exact(bytes).map(|b| match bytes {
            1 => (f32::from(b[0]) - 128.0) / 128.0,
            2 => f32::from(i16::from_le_bytes([b[0], b[1]])) / 32768.0,
            3 => (i32::from_le_bytes([0, b[0], b[1], b[2]]) >> 8) as f32 / 8_388_608.0,
            _ => i32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f32 / 2_147_483_648.0,
        });
        out.push(down(s, ch));
    }
    Ok(out)
}

fn float(d: &[u8], ch: usize, bits: u16) -> Result<Vec<f32>, WaveError> {
    let bytes = match bits {
        32 => 4,
        64 => 8,
        _ => return Err(WaveError::BadFmt("float bits per sample")),
    };
    let frame = bytes * ch;
    let n = (d.len() / frame).min(MAX_SAMPLES);
    let mut out = Vec::with_capacity(n);
    for fr in d.chunks_exact(frame).take(n) {
        let s = fr.chunks_exact(bytes).map(|b| {
            let v = if bytes == 4 {
                f32::from_le_bytes([b[0], b[1], b[2], b[3]])
            } else {
                f64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]) as f32
            };
            if v.is_finite() {
                v.clamp(-1.0, 1.0)
            } else {
                0.0
            }
        });
        out.push(down(s, ch));
    }
    Ok(out)
}

fn gsm(d: &[u8]) -> Result<Vec<f32>, WaveError> {
    if gsm_samples(d.len()) > MAX_SAMPLES as u64 {
        return Err(WaveError::TooLong);
    }
    crate::gsm::decode(d).ok_or(WaveError::TooLong)
}

/// Rate and samples of what `w` decodes to, for the formats whose size tells little about
/// that (GSM 6.10 and MP3), without decoding.
pub fn packed_length(w: &WaveFile<'_>) -> Option<(u32, u64)> {
    match w.format.effective_tag() {
        format::GSM610 => Some((w.format.rate, gsm_samples(w.data.len()))),
        format::MPEG_LAYER3 => mm_movie::mp3::length(w.data).map(|(r, n)| (r, n as u64)),
        _ => None,
    }
}

/// The most samples `w` can decode to, without decoding: exact for GSM 6.10 (but for a
/// `fact`) and MP3, and for the others what its bytes can hold.
pub fn most_samples(w: &WaveFile<'_>) -> u64 {
    let f = &w.format;
    let per_channel = |n: u64| n / u64::from(f.channels.max(1));
    let bytes = w.data.len() as u64;
    match f.effective_tag() {
        format::PCM | format::IEEE_FLOAT => {
            per_channel(bytes / u64::from(f.bits.div_ceil(8).max(1)))
        }
        // 4 bits a sample, which the blocks' headers never go under.
        format::MS_ADPCM | format::IMA_ADPCM => per_channel(2 * bytes),
        _ => packed_length(w).map_or(0, |(_, n)| n),
    }
}

/// The standard MS ADPCM coefficients (used when the fmt chunk has none).
const MS_COEFS: [(i32, i32); 7] = [
    (256, 0),
    (512, -256),
    (0, 0),
    (192, 64),
    (240, 0),
    (460, -208),
    (392, -232),
];

const MS_ADAPT: [i32; 16] = [
    230, 230, 230, 230, 307, 409, 512, 614, 768, 614, 512, 409, 307, 230, 230, 230,
];

fn ms_adpcm(d: &[u8], f: &WaveFormat) -> Result<Vec<f32>, WaveError> {
    let ch = usize::from(f.channels);
    if ch > 2 {
        return Err(WaveError::BadFmt("MS ADPCM with more than 2 channels"));
    }
    let align = usize::from(f.block_align);
    let header = 7 * ch;
    if align < header {
        return Err(WaveError::BadFmt("MS ADPCM block align"));
    }
    // Coefficients from the fmt extension (cbSize, wSamplesPerBlock, wNumCoef, pairs).
    let mut coefs: Vec<(i32, i32)> = MS_COEFS.to_vec();
    let x = &f.extra;
    if x.len() >= 6 {
        let n = usize::from(le16(x, 4));
        let have = (x.len() - 6) / 4;
        if n > 0 && have > 0 {
            coefs = (0..n.min(have).min(256))
                .map(|i| {
                    let o = 6 + 4 * i;
                    (
                        i32::from(le16(x, o) as i16),
                        i32::from(le16(x, o + 2) as i16),
                    )
                })
                .collect();
        }
    }
    // Samples per block: from the header, else what the block holds.
    let full = 2 + (align - header) * 2 / ch;
    let spb = if x.len() >= 4 {
        usize::from(le16(x, 2)).clamp(2, full)
    } else {
        full
    };
    let mut out = Vec::with_capacity((d.len() / align + 1) * spb);
    for block in d.chunks(align) {
        if block.len() < header || out.len() >= MAX_SAMPLES {
            break;
        }
        let mut pred = [(0i32, 0i32); 2];
        let mut delta = [0i32; 2];
        let mut s1 = [0i32; 2];
        let mut s2 = [0i32; 2];
        for c in 0..ch {
            let p = usize::from(block[c]);
            pred[c] = *coefs.get(p).unwrap_or(&coefs[0]);
            delta[c] = i32::from(le16(block, ch + 2 * c) as i16);
            s1[c] = i32::from(le16(block, 3 * ch + 2 * c) as i16);
            s2[c] = i32::from(le16(block, 5 * ch + 2 * c) as i16);
        }
        let mix =
            |v: [i32; 2]| v[..ch].iter().map(|&s| s as f32).sum::<f32>() / ch as f32 / 32768.0;
        out.push(mix(s2));
        out.push(mix(s1));
        // The nibbles: high one first, channels alternating.
        let bytes = &block[header..];
        let avail = bytes.len() * 2 / ch;
        let n = avail.min(spb - 2);
        let mut frame = [0i32; 2];
        for i in 0..n * ch {
            let b = bytes[i / 2];
            let nib = if i % 2 == 0 { b >> 4 } else { b & 0x0F };
            let c = i % ch;
            let signed = i32::from(nib as i8) - if nib & 8 != 0 { 16 } else { 0 };
            // Divided, not shifted: the Windows codec truncates toward zero.
            let p = ((i64::from(s1[c]) * i64::from(pred[c].0)
                + i64::from(s2[c]) * i64::from(pred[c].1))
                / 256) as i32;
            let s = (i64::from(p) + i64::from(signed) * i64::from(delta[c])).clamp(-32768, 32767)
                as i32;
            s2[c] = s1[c];
            s1[c] = s;
            // Bounded: valid streams stay far below; garbage must not overflow.
            delta[c] = ((MS_ADAPT[usize::from(nib)] * delta[c]) >> 8).clamp(16, 1 << 20);
            frame[c] = s;
            if c == ch - 1 {
                out.push(mix(frame));
            }
        }
    }
    Ok(out)
}

const IMA_INDEX: [i32; 16] = [-1, -1, -1, -1, 2, 4, 6, 8, -1, -1, -1, -1, 2, 4, 6, 8];

const IMA_STEP: [i32; 89] = [
    7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 19, 21, 23, 25, 28, 31, 34, 37, 41, 45, 50, 55, 60, 66,
    73, 80, 88, 97, 107, 118, 130, 143, 157, 173, 190, 209, 230, 253, 279, 307, 337, 371, 408, 449,
    494, 544, 598, 658, 724, 796, 876, 963, 1060, 1166, 1282, 1411, 1552, 1707, 1878, 2066, 2272,
    2499, 2749, 3024, 3327, 3660, 4026, 4428, 4871, 5358, 5894, 6484, 7132, 7845, 8630, 9493,
    10442, 11487, 12635, 13899, 15289, 16818, 18500, 20350, 22385, 24623, 27086, 29794, 32767,
];

fn ima_adpcm(d: &[u8], f: &WaveFormat) -> Result<Vec<f32>, WaveError> {
    let ch = usize::from(f.channels);
    if ch > 2 {
        return Err(WaveError::BadFmt("IMA ADPCM with more than 2 channels"));
    }
    let align = usize::from(f.block_align);
    let header = 4 * ch;
    if align <= header {
        return Err(WaveError::BadFmt("IMA ADPCM block align"));
    }
    let mut out = Vec::new();
    for block in d.chunks(align) {
        if block.len() < header || out.len() >= MAX_SAMPLES {
            break;
        }
        let mut pred = [0i32; 2];
        let mut idx = [0i32; 2];
        for c in 0..ch {
            pred[c] = i32::from(le16(block, 4 * c) as i16);
            idx[c] = i32::from(block[4 * c + 2]).clamp(0, 88);
        }
        let mix = |v: &[i32]| v.iter().map(|&s| s as f32).sum::<f32>() / ch as f32 / 32768.0;
        out.push(mix(&pred[..ch]));
        let body = &block[header..];
        // Each channel's nibbles come in 4-byte groups (8 samples), low nibble first. A
        // short last group (a truncated block) is decoded as far as every channel goes.
        let mut g = 0;
        loop {
            let mut buf = [[0i32; 8]; 2];
            let mut frames = 8;
            for (c, b) in buf.iter_mut().enumerate().take(ch) {
                let o = (g * ch + c) * 4;
                let bytes = body.get(o..).map_or(&[][..], |r| &r[..r.len().min(4)]);
                let n = 2 * bytes.len();
                frames = frames.min(n);
                for (k, v) in b.iter_mut().enumerate().take(n) {
                    let byte = bytes[k / 2];
                    let nib = if k % 2 == 0 { byte & 0x0F } else { byte >> 4 };
                    let step = IMA_STEP[idx[c] as usize];
                    let mut diff = step >> 3;
                    if nib & 1 != 0 {
                        diff += step >> 2;
                    }
                    if nib & 2 != 0 {
                        diff += step >> 1;
                    }
                    if nib & 4 != 0 {
                        diff += step;
                    }
                    if nib & 8 != 0 {
                        diff = -diff;
                    }
                    pred[c] = (pred[c] + diff).clamp(-32768, 32767);
                    idx[c] = (idx[c] + IMA_INDEX[usize::from(nib)]).clamp(0, 88);
                    *v = pred[c];
                }
            }
            for k in 0..frames {
                let frame = [buf[0][k], buf[1][k]];
                out.push(mix(&frame[..ch]));
            }
            if frames < 8 {
                break;
            }
            g += 1;
        }
    }
    Ok(out)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use proptest::prelude::*;

    /// A RIFF WAVE with the given fmt fields and data.
    pub fn riff(
        tag: u16,
        ch: u16,
        rate: u32,
        align: u16,
        bits: u16,
        extra: &[u8],
        data: &[u8],
    ) -> Vec<u8> {
        let mut fmt = Vec::new();
        fmt.extend(tag.to_le_bytes());
        fmt.extend(ch.to_le_bytes());
        fmt.extend(rate.to_le_bytes());
        fmt.extend(rate.wrapping_mul(u32::from(align)).to_le_bytes());
        fmt.extend(align.to_le_bytes());
        fmt.extend(bits.to_le_bytes());
        fmt.extend(extra);
        let mut w = b"RIFF\0\0\0\0WAVEfmt ".to_vec();
        w.extend((fmt.len() as u32).to_le_bytes());
        w.extend(&fmt);
        if fmt.len() % 2 == 1 {
            w.push(0);
        }
        w.extend(b"data");
        w.extend((data.len() as u32).to_le_bytes());
        w.extend(data);
        w
    }

    #[test]
    fn pcm8_and_16() {
        let p = decode(&riff(1, 1, 11025, 1, 8, &[], &[128, 255, 0])).unwrap();
        assert_eq!(p.samples, vec![0.0, 127.0 / 128.0, -1.0]);
        let mut d = Vec::new();
        for v in [0i16, 16384, -32768] {
            d.extend(v.to_le_bytes());
        }
        let p = decode(&riff(1, 1, 22050, 2, 16, &[], &d)).unwrap();
        assert_eq!(p.samples, vec![0.0, 0.5, -1.0]);
        // Stereo is mixed down.
        let p = decode(&riff(1, 2, 22050, 4, 16, &[], &d[..4])).unwrap();
        assert_eq!(p.samples, vec![0.25]);
    }

    /// An MS ADPCM encoder step for tests: one mono block from 16-bit samples using
    /// predictor 0, so decoding can be checked against a known signal.
    fn ms_block(samples: &[i16], delta0: i16) -> Vec<u8> {
        let mut b = vec![0u8];
        b.extend(delta0.to_le_bytes());
        b.extend(samples[1].to_le_bytes()); // sample1
        b.extend(samples[0].to_le_bytes()); // sample2 (played first)
        let (mut s1, mut s2) = (i32::from(samples[1]), i32::from(samples[0]));
        let mut delta = i32::from(delta0);
        let mut nibs = Vec::new();
        for &x in &samples[2..] {
            let p = s1;
            let e = (i32::from(x) - p) as f64 / delta as f64;
            let n = e.round().clamp(-8.0, 7.0) as i32;
            let s = (p + n * delta).clamp(-32768, 32767);
            s2 = s1;
            s1 = s;
            let nib = (n & 0xF) as u8;
            delta = ((MS_ADAPT[usize::from(nib)] * delta) >> 8).max(16);
            nibs.push(nib);
        }
        let _ = s2;
        for pair in nibs.chunks(2) {
            b.push(pair[0] << 4 | pair.get(1).copied().unwrap_or(0));
        }
        b
    }

    #[test]
    fn ms_adpcm_follows_a_ramp() {
        let src: Vec<i16> = (0..32).map(|i| (i * 300) as i16).collect();
        let block = ms_block(&src, 64);
        let mut extra = Vec::new();
        extra.extend(32u16.to_le_bytes());
        extra.extend(32u16.to_le_bytes()); // samples per block
        extra.extend(7u16.to_le_bytes());
        for (a, b) in MS_COEFS {
            extra.extend((a as i16).to_le_bytes());
            extra.extend((b as i16).to_le_bytes());
        }
        let w = riff(2, 1, 11025, block.len() as u16, 4, &extra, &block);
        let p = decode(&w).unwrap();
        assert_eq!(p.samples.len(), 32);
        for (a, b) in p.samples.iter().zip(&src) {
            assert!((a * 32768.0 - f32::from(*b)).abs() < 400.0, "{a} vs {b}");
        }
    }

    #[test]
    fn ima_adpcm_block() {
        // Header: predictor 1000, index 0; 4 bytes of zero nibbles (8 samples).
        let mut block = Vec::new();
        block.extend(1000i16.to_le_bytes());
        block.extend([0, 0, 0, 0, 0, 0]);
        let p = decode(&riff(0x11, 1, 22050, 8, 4, &[2, 0, 9, 0], &block)).unwrap();
        assert_eq!(p.samples.len(), 9);
        // Zero nibbles still add step >> 3 = 0 at index 0: stays at 1000.
        assert!(
            p.samples
                .iter()
                .all(|&s| (s * 32768.0 - 1000.0).abs() < 1.0)
        );
    }

    #[test]
    fn ima_adpcm_partial_groups() {
        // Mono: a block cut 3 bytes into its second group still gives those 6 samples.
        let mut block = Vec::new();
        block.extend(1000i16.to_le_bytes());
        block.extend([0, 0, 0, 0, 0, 0, 0, 0, 0]);
        let p = decode(&riff(0x11, 1, 22050, 40, 4, &[2, 0, 65, 0], &block)).unwrap();
        assert_eq!(p.samples.len(), 1 + 8 + 6);
        // Stereo: left has its whole second group, right only 2 bytes of it: 4 frames.
        let mut block = Vec::new();
        for _ in 0..2 {
            block.extend(1000i16.to_le_bytes());
            block.extend([0, 0]);
        }
        block.extend([0; 8]); // first group, both channels
        block.extend([0; 4 + 2]); // second group: left, then half of right
        let p = decode(&riff(0x11, 2, 22050, 64, 4, &[2, 0, 57, 0], &block)).unwrap();
        assert_eq!(p.samples.len(), 1 + 8 + 4);
    }

    #[test]
    fn fact_is_ignored_when_implausible() {
        let mut block = Vec::new();
        block.extend(1000i16.to_le_bytes());
        block.extend([0, 0, 0, 0, 0, 0]);
        let with_fact = |n: u32| {
            let mut w = riff(0x11, 1, 22050, 8, 4, &[2, 0, 9, 0], &block);
            let data = w.len() - 8 - block.len();
            let mut fact = b"fact".to_vec();
            fact.extend(4u32.to_le_bytes());
            fact.extend(n.to_le_bytes());
            w.splice(data..data, fact);
            decode(&w).unwrap().samples.len()
        };
        // Within the last block: the exact length.
        assert_eq!(with_fact(5), 5);
        // 0 (some writers) or past the data: everything decoded.
        assert_eq!(with_fact(0), 9);
        assert_eq!(with_fact(1000), 9);
        // The largest fact (which overflowed a 32-bit usize when added to the block).
        assert_eq!(with_fact(u32::MAX), 9);
        assert!(fact_plausible(u32::MAX, 9, usize::MAX));
        // Two blocks, fact short of the second one: not believed.
        assert!(fact_plausible(1500, 2024, 1012));
        assert!(!fact_plausible(1000, 2024, 1012));
        assert!(!fact_plausible(0, 2024, 1012));
    }

    #[test]
    fn unsupported_and_broken() {
        assert_eq!(
            decode(&riff(0x32, 1, 8000, 65, 0, &[], &[0; 65])).unwrap_err(),
            WaveError::Unsupported(0x32)
        );
        assert_eq!(decode(b"RIFF\0\0\0\0WAVE").unwrap_err(), WaveError::NoFmt);
        assert_eq!(decode(b"nope").unwrap_err(), WaveError::NotRiff);
        assert!(decode(&riff(2, 1, 11025, 3, 4, &[], &[0; 10])).is_err());
    }

    proptest! {
        #[test]
        fn never_panics(
            tag in prop_oneof![Just(1u16), Just(2), Just(3), Just(0x11), Just(0x31), Just(0x55), Just(0xFFFE), any::<u16>()],
            ch in 0u16..4, rate in 0u32..100_000, align in 0u16..600, bits in 0u16..70,
            extra in proptest::collection::vec(any::<u8>(), 0..80),
            data in proptest::collection::vec(any::<u8>(), 0..2000),
        ) {
            let w = riff(tag, ch, rate, align, bits, &extra, &data);
            if let Ok(p) = decode(&w) {
                prop_assert!(p.samples.iter().all(|s| s.is_finite() && s.abs() <= 1.0));
            }
            // Truncated anywhere.
            for cut in [0, 12, 20, 30, w.len() / 2, w.len().saturating_sub(1)] {
                let _ = decode(&w[..cut.min(w.len())]);
            }
        }

        #[test]
        fn garbage_never_panics(d in proptest::collection::vec(any::<u8>(), 0..400)) {
            let _ = decode(&d);
            let mut w = b"RIFF\0\0\0\0WAVE".to_vec();
            w.extend_from_slice(&d);
            let _ = decode(&w);
        }
    }
}
