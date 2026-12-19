//! MP3 decoding (`wFormatTag` 0x55): the frames `mm_movie::mp3` finds, each decoded by
//! `symphonia`'s decoder; and `.mp3` files ([`Mp3File`]), for importing them.
//!
//! The sound of a WAVE is as long as its frames, whatever they hold: one that can't be decoded (its
//! data is corrupt, or began in a frame that is missing) is silence, and the encoder's delay
//! at the start stays; with none that can be decoded it is damaged, not silent (what the Windows codec did with it isn't known). The rate and
//! channels are the frames', not the `fmt` chunk's.

use mm_movie::mp3::{Frame, MAX_SAMPLES, frames, header, length};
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
    let (rate, n) = length(data).ok_or(WaveError::NoSound)?;
    let (samples, decoded) = decode_frames(data, frames(data), n)?;
    if decoded == 0 {
        return Err(WaveError::NoSound);
    }
    Ok(Pcm { rate, samples })
}

/// Whether [`decode`] finds a frame that can be decoded: it goes on only to the first one.
pub(crate) fn decodes(data: &[u8]) -> Result<bool, WaveError> {
    let mut of = FrameDecoder::new(data)?;
    let mut n = 0;
    for f in frames(data) {
        if n >= MAX_SAMPLES {
            break;
        }
        if of.decode(&f)?.is_some() {
            return Ok(true);
        }
        n += usize::from(f.samples);
    }
    Ok(false)
}

/// The decoder, fed the frames of `data` in order.
struct FrameDecoder<'a> {
    data: &'a [u8],
    dec: MpaDecoder,
    /// Channels of the frame before, and where it ended.
    before: Option<(u16, usize)>,
    last: Vec<u8>,
}

impl<'a> FrameDecoder<'a> {
    fn new(data: &'a [u8]) -> Result<FrameDecoder<'a>, WaveError> {
        Ok(FrameDecoder {
            data,
            dec: decoder()?,
            before: None,
            last: Vec::new(),
        })
    }

    /// What `f` decodes to; `None` if it can't be decoded.
    fn decode(&mut self, f: &Frame) -> Result<Option<GenericAudioBufferRef<'_>>, WaveError> {
        // The decoder keeps to the number of channels it started with; and after a gap, what
        // it holds of the frames before isn't what the next one goes on from.
        if self.before.is_some_and(|b| b != (f.channels, f.start)) {
            self.dec = decoder()?;
        }
        self.before = Some((f.channels, f.start + f.len));
        let data = self.data;
        let bytes = data.get(f.start..f.start + f.len).unwrap_or_else(|| {
            self.last.clear();
            self.last.extend_from_slice(&data[f.start..]);
            self.last.resize(f.len, 0);
            &self.last
        });
        let packet = PacketRef::new(0, Timestamp::ZERO, Duration::ZERO, bytes);
        Ok(self.dec.decode_ref(&packet).ok())
    }
}

/// The mono samples of `frames`, which are in `data` and have `n` samples, and how many of
/// the frames could be decoded.
fn decode_frames(
    data: &[u8],
    frames: impl Iterator<Item = Frame>,
    n: usize,
) -> Result<(Vec<f32>, usize), WaveError> {
    let mut samples: Vec<f32> = Vec::new();
    samples
        .try_reserve_exact(n + 1152)
        .map_err(|_| WaveError::TooLong)?;
    let mut of = FrameDecoder::new(data)?;
    let mut decoded = 0;
    for f in frames {
        if samples.len() >= MAX_SAMPLES {
            break;
        }
        let end = samples.len() + usize::from(f.samples);
        if let Some(GenericAudioBufferRef::F32(b)) = of.decode(&f)? {
            decoded += 1;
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
    Ok((samples, decoded))
}

/// An `.mp3` file: its sound without the tags around it, without the frame that only tells
/// about the stream (`Xing`, `Info` or `VBRI`), and without the encoder's delay and padding
/// where that frame tells them. (Sounds in a WAVE keep all of these: [`decode`].)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mp3File<'a> {
    /// What is between the tags, from the first frame on.
    audio: &'a [u8],
    /// Whether the first frame has no sound.
    info: bool,
    /// Samples of the other frames left out at the start, then the number of those used.
    skip: u64,
    samples: u64,
    rate: u32,
}

/// The delay of the decoder itself: 528 samples and one, as ffmpeg and LAME have it.
const DECODER_DELAY: u64 = 529;

/// Most junk before the first frame of a file without an ID3 tag: what is left of a frame,
/// in a piece of a stream.
const MAX_JUNK: usize = 1441;

impl<'a> Mp3File<'a> {
    /// Find the sound in `file`. `None` if this isn't an MP3 file: one starts with an ID3v2
    /// tag or frames. An error says what is wrong with one that is.
    pub fn parse(file: &'a [u8]) -> Option<Result<Mp3File<'a>, &'static str>> {
        let tagged = file.starts_with(b"ID3");
        let mut d = untagged(file);
        let zeros = d.iter().take_while(|&&b| b == 0).count();
        d = &d[zeros..];
        if tagged {
            let Some(start) = (0..d.len()).find(|&p| is_run(d, p, 3)) else {
                return Some(Err(if is_free_format(d) {
                    FREE_FORMAT
                } else {
                    "no MP3 sound in it: the file is damaged or cut off, or of another kind"
                }));
            };
            d = &d[start..];
        } else if !is_run(d, 0, 3) {
            if is_free_format(d) {
                return Some(Err(FREE_FORMAT));
            }
            if is_container(file) {
                return None;
            }
            d = &d[(1..=MAX_JUNK.min(d.len())).find(|&p| is_run(d, p, 8))?..];
        }
        let first = frames(d).next()?;
        let info = Info::read(d, &first);
        let each = u64::from(first.samples);
        let count = frames(d).count() as u64 - u64::from(info.is_some());
        let (mut skip, mut samples) = (0, count * each);
        if let Some((delay, padding)) = info.as_ref().and_then(|i| i.gapless) {
            // The padding is at the end only if the end is there.
            let end = match info.as_ref().and_then(|i| i.frames) {
                Some(n) if u64::from(n) == count => {
                    u64::from(padding).saturating_sub(DECODER_DELAY)
                }
                _ => 0,
            };
            let start = u64::from(delay) + DECODER_DELAY;
            if start + end < samples {
                (skip, samples) = (start, samples - start - end);
            }
        }
        if count == 0 {
            return Some(Err("it has no sound"));
        }
        Some(Ok(Mp3File {
            audio: d,
            info: info.is_some(),
            skip,
            samples,
            rate: first.rate,
        }))
    }

    /// Sample rate, and samples per channel [`Self::decode`] gives.
    pub fn length(&self) -> (u32, u64) {
        (self.rate, self.samples)
    }

    /// Decode to mono samples. Frames that can't be decoded are silent, but not all.
    pub fn decode(&self) -> Result<Pcm, &'static str> {
        let n = usize::try_from(self.skip + self.samples)
            .ok()
            .filter(|&n| n <= MAX_SAMPLES)
            .ok_or("too long")?;
        let it = frames(self.audio).skip(usize::from(self.info));
        // With room for the padding.
        let (mut samples, decoded) =
            decode_frames(self.audio, it, n + 4096).map_err(|_| "not enough memory")?;
        if decoded == 0 {
            return Err("the file is damaged: none of it can be decoded");
        }
        samples.truncate(n);
        samples.drain(..self.skip as usize);
        Ok(Pcm {
            rate: self.rate,
            samples,
        })
    }
}

const FREE_FORMAT: &str = "a free-format MP3 (no bit rate in its headers), which is not supported";

/// `file` without the tags at its start (ID3v2, APE) and end (ID3v1, APE, Lyrics3, ID3v2).
fn untagged(file: &[u8]) -> &[u8] {
    let mut d = file;
    // Some files have the same tag twice; there is no end to them in a hostile one.
    for _ in 0..8 {
        let before = d.len();
        if let Some(n) = id3v2_len(d, b"ID3").or_else(|| ape_len(d.get(..32)?)) {
            d = d.get(n..).unwrap_or_default();
        }
        if d.len() == before {
            break;
        }
    }
    for _ in 0..8 {
        let Some(n) = tag_at_end(d).filter(|&n| n <= d.len()) else {
            break;
        };
        d = &d[..d.len() - n];
    }
    d
}

/// Length of the ID3v2 tag whose header (or footer, in the same form) `d` starts with.
fn id3v2_len(d: &[u8], magic: &[u8]) -> Option<usize> {
    let h = d.get(..10).filter(|h| h.starts_with(magic))?;
    if h[6..].iter().any(|b| b & 0x80 != 0) {
        return None;
    }
    let size = h[6..].iter().fold(0, |n, &b| n << 7 | usize::from(b));
    let footer = if h[5] & 0x10 != 0 { 10 } else { 0 };
    Some(10 + size + footer)
}

/// Length of the APE tag (version 1 or 2) this header or footer belongs to.
fn ape_len(h: &[u8]) -> Option<usize> {
    let word = |at: usize| u32::from_le_bytes([h[at], h[at + 1], h[at + 2], h[at + 3]]);
    if h.len() != 32 || !h.starts_with(b"APETAGEX") {
        return None;
    }
    // The size leaves the header out, if there is one.
    let header = if word(20) >> 31 == 1 { 32 } else { 0 };
    (word(12) as usize).checked_add(header).filter(|&n| n >= 32)
}

/// Length of the tag at the end of `d`.
fn tag_at_end(d: &[u8]) -> Option<usize> {
    let last = |n: usize| d.len().checked_sub(n).map(|at| &d[at..]);
    if last(128).is_some_and(|t| t.starts_with(b"TAG")) {
        return Some(128);
    }
    if last(227).is_some_and(|t| t.starts_with(b"TAG+")) {
        return Some(227);
    }
    if let Some(n) = last(32).and_then(ape_len) {
        return Some(n);
    }
    if let Some(n) = last(10).and_then(|t| id3v2_len(t, b"3DI")) {
        return Some(n);
    }
    if d.ends_with(b"LYRICS200") {
        let size = std::str::from_utf8(&last(15)?[..6]).ok()?;
        return size.parse::<usize>().ok().map(|n| n + 15);
    }
    if d.ends_with(b"LYRICSEND") {
        let near = last(5120).unwrap_or(d);
        let at = near.windows(11).position(|w| w == b"LYRICSBEGIN")?;
        return Some(near.len() - at);
    }
    None
}

/// Whether `n` frames follow each other at `start`, or at the very start all there are.
fn is_run(d: &[u8], start: usize, n: usize) -> bool {
    let Some(first) = header(d, start) else {
        return false;
    };
    let mut end = start + first.len;
    for _ in 1..n {
        match header(d, end).filter(|f| f.rate == first.rate) {
            Some(f) => end += f.len,
            None => return start == 0 && d.len() - end.min(d.len()) < 4 && frames(d).count() > 0,
        }
    }
    true
}

/// Whether frames without a bit rate follow each other at the start.
fn is_free_format(d: &[u8]) -> bool {
    let free = |at: usize| {
        let h = d.get(at..at + 4)?;
        // With a bit rate it is an ordinary one, or not one at all.
        header(&[h[0], h[1], h[2] | 0x10, h[3]], 0)?;
        (h[2] >> 4 == 0).then_some((h[1], h[2] & 0x0C))
    };
    let Some(first) = free(0) else { return false };
    let next = |at: usize| free(at) == Some(first);
    // Up to 640 kbit/s at 32 kHz; a frame can be a byte longer than the one before.
    (24..2 * 1441 + 1).any(|n| next(n) && (2 * n - 1..=2 * n + 1).any(next))
}

/// Files that can hold whole MP3 files, or much of them, right after their own header:
/// archives (most of which can store files as they are), videos, and others.
fn is_container(file: &[u8]) -> bool {
    let at = |n: usize, magic: &[u8]| file.get(n..).is_some_and(|d| d.starts_with(magic));
    [
        &b"PK"[..],
        b"Rar!",
        b"7z\xBC\xAF\x27\x1C",
        b"\x1F\x8B\x08",
        b"!<arch>\n",
        b"!<thin>\n",
        // cpio: text, and binary of either byte order.
        b"070701",
        b"070702",
        b"070707",
        b"\xC7\x71",
        b"\x71\xC7",
        b"xar!",
        b"MSCF",
        b"ITSF",
        b"StuffIt",
        b"SIT!",
        b"\xD0\xCF\x11\xE0",
        // A movie of 3D Movie Maker, or its content.
        b"CHN2",
        b"RIFF",
        b"RIFX",
        b"RF64",
        b"FORM",
        b"caff",
        b"OggS",
        b"fLaC",
        b"MThd",
        b"FLV\x01",
        b"FWS",
        b"\x30\x26\xB2\x75\x8E\x66\xCF\x11",
        b"\x1A\x45\xDF\xA3",
        b"\0\0\x01",
        b"%PDF",
        b"\x7FELF",
        b"SQLite format 3\0",
    ]
    .iter()
    .any(|m| at(0, m))
        || [&b"ftyp"[..], b"moov", b"mdat", b"wide", b"skip"]
            .iter()
            .any(|m| at(4, m))
        // LHA: "-lh0-" and the like.
        || at(2, b"-lh") && at(6, b"-")
        || is_tar(file)
}

/// Whether the file starts with the header of a tar archive, of any age: the sum of its bytes
/// is in it, in octal, counted with spaces there.
fn is_tar(file: &[u8]) -> bool {
    let Some(h) = file.get(..512) else {
        return false;
    };
    let digits = h[148..156]
        .iter()
        .skip_while(|&&b| b == b' ')
        .take_while(|b| matches!(b, b'0'..=b'7'))
        .fold(None, |n: Option<u32>, &b| {
            Some(n.unwrap_or(0) << 3 | u32::from(b - b'0'))
        });
    let sum = |s: &[u8]| s.iter().map(|&b| u32::from(b)).sum::<u32>();
    digits == Some(sum(&h[..148]) + 8 * 0x20 + sum(&h[156..]))
}

/// What an encoder says about a stream in a first frame without sound.
struct Info {
    /// The frames after this one.
    frames: Option<u32>,
    /// The encoder's delay, and its padding at the end, in samples.
    gapless: Option<(u16, u16)>,
}

impl Info {
    fn read(d: &[u8], f: &Frame) -> Option<Info> {
        let d = d.get(f.start..(f.start + f.len).min(d.len()))?;
        let word = |at: usize| {
            let b = d.get(at..at + 4)?;
            Some(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
        };
        // Fraunhofer's, which is at the same place in every frame.
        if d.get(36..40) == Some(b"VBRI") {
            return Some(Info {
                frames: word(50),
                gapless: None,
            });
        }
        // After the side information, and the CRC if there is one (some don't count it).
        let side = match (f.samples == 1152, f.channels == 2) {
            (true, true) => 32,
            (true, false) | (false, true) => 17,
            (false, false) => 9,
        };
        let at = [4 + side, 6 + side]
            .into_iter()
            .find(|&at| matches!(d.get(at..at + 4), Some(b"Xing" | b"Info")))?;
        let flags = word(at + 4)?;
        let mut pos = at + 8;
        let frames = (flags & 1 != 0).then(|| word(pos)).flatten();
        // The number of frames, of bytes, the table of contents, and the quality.
        for (bit, len) in [(1, 4), (2, 4), (4, 100), (8, 4)] {
            if flags & bit != 0 {
                pos += len;
            }
        }
        // LAME's extension, which ffmpeg writes too.
        let gapless = d.get(pos..pos + 24).and_then(|x| {
            let known = [b"LAME", b"Lavf", b"Lavc"]
                .iter()
                .any(|m| x.starts_with(*m));
            let v = u32::from_be_bytes([0, x[21], x[22], x[23]]);
            // All zeros is a field that wasn't filled in (no encoder is without a delay):
            // ffmpeg still cuts off the decoder's own delay, which could be sound.
            (known && v != 0).then_some(((v >> 12) as u16, (v & 0xFFF) as u16))
        });
        Some(Info { frames, gapless })
    }
}
