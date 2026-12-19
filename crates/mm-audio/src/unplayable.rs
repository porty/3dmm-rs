//! The sounds of a movie that can't be played, and why, for a warning when it is opened.
//! They are found by their headers, without decoding.

use std::collections::HashSet;
use std::fmt;
use std::sync::Arc;

use mm_chunky::{ChunkId, ChunkyFile};
use mm_movie::file::tags;
use mm_movie::sound::SoundKind;
use mm_movie::{Movie, SoundInfo};

use crate::mids;
use crate::timeline::{ClipError, TimelineBuilder};
use crate::wave::{self, format};

/// Why a sound can't be played.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Reason {
    /// A WAVE in a format (`wFormatTag`) there is no decoder for.
    Format(u16),
    /// Its data can't be read, or makes no sense.
    Damaged,
    /// The movie's sounds, or this one, are more than are held in memory.
    TooLong,
}

impl fmt::Display for Reason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Reason::Format(t) => f.write_str(&wave::format_name(*t)),
            Reason::Damaged => f.write_str("damaged"),
            Reason::TooLong => f.write_str("too long to hold in memory"),
        }
    }
}

/// A sound that can't be played.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Unplayable {
    /// The sound's name, as stored.
    pub name: String,
    pub reason: Reason,
}

/// Why the sound `info` of `file` can't be played, if that can be told without decoding it.
pub fn check(file: &ChunkyFile, info: &SoundInfo) -> Option<Reason> {
    check_with(info, |id| file.data_of(id.tag, id.number).ok())
}

/// [`check`], with another way to get a chunk's data; it is asked for only if needed.
pub fn check_with<D: AsRef<[u8]>>(
    info: &SoundInfo,
    data: impl FnOnce(ChunkId) -> Option<D>,
) -> Option<Reason> {
    if info.is_silent() {
        return None;
    }
    let id = info.data?;
    let tag = match info.kind {
        Some(SoundKind::Midi) => {
            let ok = data(id).is_some_and(|d| mids::readable(d.as_ref()));
            return (!ok).then_some(Reason::Damaged);
        }
        Some(SoundKind::Wave { format, .. }) if id.tag == tags::WAVE => format,
        _ => return Some(Reason::Damaged),
    };
    if !format::DECODED.contains(&tag) {
        return Some(Reason::Format(tag));
    }
    let Some(data) = data(id) else {
        return Some(Reason::Damaged);
    };
    match wave::parse(data.as_ref()).and_then(|w| wave::check(&w)) {
        Ok(()) => None,
        Err(e) => Some(ClipError::Wave(e).reason()),
    }
}

/// The sounds the scenes of `movie` use that can't be played, each once, in the order of the
/// scenes.
pub fn in_movie(movie: &Movie) -> Vec<(SoundId, Unplayable)> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for (_, s) in movie.sounds() {
        let Some(id) = sound_id(&s.file, &s.info) else {
            continue;
        };
        if !seen.insert(id) {
            continue;
        }
        if let Some(reason) = check(&s.file, &s.info) {
            let name = s.info.name.clone();
            out.push((id, Unplayable { name, reason }));
        }
    }
    out
}

/// The sounds of `movie` left out of its [`Timeline`](crate::Timeline) because its waves are
/// more than `max_samples` ([`MAX_MOVIE_SAMPLES`](crate::timeline::MAX_MOVIE_SAMPLES)), from
/// their lengths, without decoding.
pub fn left_out(movie: &Arc<Movie>, max_samples: u64) -> Vec<(SoundId, Unplayable)> {
    let mut seen = HashSet::new();
    let total = (movie.sounds())
        .filter(|(_, s)| sound_id(&s.file, &s.info).is_some_and(|id| seen.insert(id)))
        .filter_map(|(_, s)| {
            let id = s.info.data.filter(|id| id.tag == tags::WAVE)?;
            let data = s.file.data_of(id.tag, id.number).ok()?;
            Some(wave::most_samples(&wave::parse(&data).ok()?))
        })
        .fold(0, u64::saturating_add);
    // Nearly always: then their order, which playing the movie tells, doesn't matter.
    if total <= max_samples {
        return Vec::new();
    }
    TimelineBuilder::of_movie(movie)
        .most(max_samples)
        .left_out()
}

/// Which sound it is: its file (while that is open) and the chunk of its data.
pub type SoundId = (usize, ChunkId);

/// The [`SoundId`] of the sound `info` of `file`; none if it has no data.
pub fn sound_id(file: &Arc<ChunkyFile>, info: &SoundInfo) -> Option<SoundId> {
    Some((Arc::as_ptr(file) as *const () as usize, info.data?))
}

/// Sounds named in [`summary`].
const NAMED: usize = 3;
/// Characters of a name shown: names can be 255 long.
const NAME_CHARS: usize = 32;
/// Most lines [`lines`] gives.
const MAX_LINES: usize = 500;

/// "2 sounds in this movie can't be played: “a” (TrueSpeech) and “b” (damaged). The rest of
/// the movie plays normally." The first few are named. `None` without any.
pub fn summary(sounds: &[Unplayable]) -> Option<String> {
    let n = sounds.len();
    if n == 0 {
        return None;
    }
    let mut named: Vec<String> = sounds.iter().take(NAMED).map(line).collect();
    if n > NAMED {
        named.push(format!("{} more", n - NAMED));
    }
    let last = named.pop()?;
    let list = if named.is_empty() {
        last
    } else {
        format!("{} and {last}", named.join(", "))
    };
    let sounds = if n == 1 { "sound" } else { "sounds" };
    Some(format!(
        "{n} {sounds} in this movie can't be played: {list}. The rest of the movie plays \
         normally."
    ))
}

/// Each sound on a line, if [`summary`] doesn't name them all.
pub fn lines(sounds: &[Unplayable]) -> Vec<String> {
    let n = sounds.len();
    if n <= NAMED {
        return Vec::new();
    }
    let mut v: Vec<String> = sounds.iter().take(MAX_LINES).map(line).collect();
    if n > MAX_LINES {
        v.push(format!("and {} more", n - MAX_LINES));
    }
    v
}

fn line(s: &Unplayable) -> String {
    // Anything can be in a name.
    let name: String = (s.name.chars())
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let name = name.trim();
    if name.is_empty() {
        return format!("one without a name ({})", s.reason);
    }
    let mut short: String = name.chars().take(NAME_CHARS).collect();
    if name.chars().count() > NAME_CHARS {
        short = format!("{}…", short.trim_end());
    }
    format!("“{short}” ({})", s.reason)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::timeline::Clip;
    use mm_chunky::{ChunkData, ChunkyWriter};
    use mm_core::ChunkTag;

    fn wav(tag: u16, bits: u16, data: &[u8]) -> Vec<u8> {
        let mut w = b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0".to_vec();
        w.extend(tag.to_le_bytes());
        w.extend(*b"\x01\0\x40\x1f\0\0\x40\x1f\0\0\x20\0");
        w.extend(bits.to_le_bytes());
        w.extend(b"data");
        w.extend((data.len() as u32).to_le_bytes());
        w.extend(data);
        w
    }

    #[test]
    fn reasons() {
        let mut frame = vec![0xFF, 0xF3, 0x40, 0xC0];
        frame.resize(104, 0);
        let mut broken = frame.clone();
        broken[4..].fill(0xFF);
        let msnd = [1, 0, 3, 3, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0].to_vec();
        for (tag, data, want) in [
            (tags::WAVE, wav(0x22, 1, &[0; 64]), Some("TrueSpeech")),
            (tags::WAVE, wav(0x32, 0, &[0; 64]), Some("MSN Audio")),
            (
                tags::WAVE,
                wav(0x1234, 0, &[0; 64]),
                Some("unknown format 0x1234"),
            ),
            (tags::WAVE, wav(1, 8, &[0; 64]), None),
            (tags::WAVE, wav(1, 99, &[0; 64]), Some("damaged")),
            (tags::WAVE, wav(2, 4, &[0; 64]), None),
            (tags::WAVE, wav(0x31, 0, &[0; 65]), None),
            (tags::WAVE, wav(0x55, 0, &frame.repeat(3)), None),
            (tags::WAVE, wav(0x55, 0, b"no frames"), Some("damaged")),
            // (Those above are silent.) None can be decoded; or one of them.
            (tags::WAVE, wav(0x55, 0, &broken.repeat(5)), Some("damaged")),
            (
                tags::WAVE,
                wav(0x55, 0, &[&broken.repeat(5)[..], &frame, &broken].concat()),
                None,
            ),
            (tags::WAVE, b"nonsense".to_vec(), Some("damaged")),
            // Less than a frame or block of sound, or none of what the header says.
            (tags::WAVE, wav(0x31, 0, &[0; 32]), Some("damaged")),
            (tags::WAVE, wav(0x31, 0, &[0; 33]), None),
            (tags::WAVE, wav(1, 16, &[0]), Some("damaged")),
            (tags::WAVE, wav(2, 4, &[0; 6]), Some("damaged")),
            (
                tags::WAVE,
                wav(1, 8, &[0; 9])[..44].to_vec(),
                Some("damaged"),
            ),
            // A recording of no length is as it should be.
            (tags::WAVE, wav(1, 8, b""), None),
            (tags::WAVE, wav(0x31, 0, b""), None),
            (tags::WAVE, wav(0x55, 0, b""), None),
            (tags::MIDS, vec![0, 0x90, 60, 100], None),
            // An empty stream, with its end or without; then no event, and one cut off.
            (tags::MIDS, vec![0, 0xFF, 0x2F, 0], None),
            (tags::MIDS, vec![], None),
            (tags::MIDS, vec![0, 5, 5, 5, 5], Some("damaged")),
            (tags::MIDS, vec![0, 0x90, 60], Some("damaged")),
            (tags::MIDS, vec![0xFF; 40], Some("damaged")),
            (ChunkTag::new(b"WHAT"), vec![0; 9], Some("damaged")),
        ] {
            let mut w = ChunkyWriter::new(ChunkTag::new(b"TEST"));
            w.add(tags::MSND, 0, ChunkData::Raw(msnd.clone())).unwrap();
            w.add(tag, 0, ChunkData::Raw(data.clone())).unwrap();
            w.add_child((tags::MSND, 0), (tag, 0), 0).unwrap();
            let f = ChunkyFile::from_bytes(w.finish().unwrap()).unwrap();
            let c = f.chunks_with_tag(tags::MSND).next().unwrap();
            let info = SoundInfo::from_chunk(&f, c).unwrap();
            let got = check(&f, &info).map(|r| r.to_string());
            assert_eq!(got.as_deref(), want);
            // Decoding it says the same.
            let clip = Clip::decode(info.kind, &data);
            assert_eq!(clip.err().map(|e| e.reason()), check(&f, &info));
        }
    }

    #[test]
    fn texts() {
        let u = |name: &str, reason| Unplayable {
            name: name.into(),
            reason,
        };
        assert_eq!(summary(&[]), None);
        let mut v = vec![u("hello", Reason::Format(0x22))];
        assert_eq!(
            summary(&v).unwrap(),
            "1 sound in this movie can't be played: “hello” (TrueSpeech). The rest of the \
             movie plays normally."
        );
        v.push(u("", Reason::Damaged));
        v.push(u(&"a\r\nb ".repeat(50), Reason::TooLong));
        let s = summary(&v).unwrap();
        assert!(s.contains("“hello” (TrueSpeech), one without a name (damaged) and “a  b a"));
        assert!(s.contains("…” (too long to hold in memory)") && s.chars().count() < 260);
        assert!(lines(&v).is_empty());
        v.extend((0..600).map(|i| u(&format!("s{i}"), Reason::Format(0x32))));
        assert!(summary(&v).unwrap().contains(" and 600 more."));
        let l = lines(&v);
        assert_eq!((l.len(), l[500].as_str()), (501, "and 103 more"));
    }
}
