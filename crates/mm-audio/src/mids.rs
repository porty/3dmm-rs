//! Kauai midi streams (`MIDS` chunks): parsing into timed events, and conversion to
//! standard MIDI files.
//!
//! A MIDS chunk (`kauai/SRC/MIDI.CPP`, `MSTP::FGetEvent`) is a list of
//! `(delta time in milliseconds as a MIDI variable-length number, event)`, events being
//! raw MIDI messages, possibly with running status; tempo was applied when it was
//! compiled. [`parse`] follows `MSTP::FGetEvent`: system exclusive and meta events are
//! skipped, an end-of-track meta event or anything malformed ends the stream, and
//! the stream's length is the time stamp of its last event (`MDWS::_FInit`, `_dts`),
//! which is also its loop period.
//!
//! [`from_smf`] converts a standard MIDI file into a MIDS as the Studio's MIDI import
//! (`MIDS::PmidsReadNative`) does.
//!
//! The SMF written by [`to_smf_until`] is format 0 with 500 ticks per quarter note at
//! the default tempo (500000 µs per quarter), so one tick is one millisecond and the
//! deltas carry over unchanged.

/// One MIDI message at a stream time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MidiEvent {
    /// Milliseconds from the start of the stream.
    pub time_ms: u64,
    pub status: u8,
    pub data: [u8; 2],
    /// Data bytes used (0, 1 or 2).
    pub len: u8,
}

impl MidiEvent {
    /// A channel voice message (`0x80`–`0xEF`).
    pub fn is_channel(&self) -> bool {
        (0x80..0xF0).contains(&self.status)
    }
}

/// A parsed stream.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MidiStream {
    pub events: Vec<MidiEvent>,
    /// Time stamp of the last event (ms): the length of one play.
    pub duration_ms: u64,
}

/// Most events kept from one stream (3DMM's longest songs have a few tens of thousands).
pub const MAX_EVENTS: usize = 4_000_000;

/// `MSTP::_FReadVar` (bounded to 5 bytes, which is more than a 32-bit value needs).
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

/// Parse a MIDS chunk as `MSTP::FGetEvent` reads it.
pub fn parse(d: &[u8]) -> MidiStream {
    let (events, _) = read_events(d, MAX_EVENTS);
    let duration_ms = events.last().map_or(0, |e| e.time_ms);
    MidiStream {
        events,
        duration_ms,
    }
}

/// Whether a MIDS chunk can be read: it has an event, or is an empty stream that ends as
/// one does. Reads up to the first event.
pub fn readable(d: &[u8]) -> bool {
    let (events, ended) = read_events(d, 1);
    ended || !events.is_empty()
}

/// Up to `max` events; and whether they end there, or where the stream does, rather than at
/// something that makes no sense or is cut off.
fn read_events(d: &[u8], max: usize) -> (Vec<MidiEvent>, bool) {
    let mut pos = 0usize;
    let mut ts: u64 = 0;
    let mut status: u8 = 0;
    let mut events = Vec::new();
    let ended = loop {
        if pos >= d.len() || events.len() >= max {
            break true;
        }
        let Some(dt) = read_var(d, &mut pos) else {
            break false;
        };
        if pos >= d.len() {
            break false;
        }
        ts = ts.saturating_add(dt);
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
                    let s = status;
                    status = 0; // no running status after these
                    events.push(MidiEvent {
                        time_ms: ts,
                        status: s,
                        data: [0, 0],
                        len: 0,
                    });
                    continue;
                }
                0x00 | 0x07 => {
                    // System exclusive: skipped.
                    let Some(n) = read_var(d, &mut pos) else {
                        break false;
                    };
                    if n == 0 || n > (d.len() - pos) as u64 {
                        break false;
                    }
                    pos += n as usize;
                    continue;
                }
                0x0F => {
                    // Meta event: skipped; end of track ends the stream.
                    let Some(&ty) = d.get(pos) else { break false };
                    pos += 1;
                    let Some(n) = read_var(d, &mut pos) else {
                        break false;
                    };
                    if ty == 0x2F {
                        break true;
                    }
                    if n > (d.len() - pos) as u64 || (ty == 0x51 && n != 3) {
                        break false;
                    }
                    pos += n as usize;
                    continue;
                }
                _ => break false,
            },
            _ => break false,
        };
        if pos + params > d.len() {
            break false;
        }
        let mut data = [0u8; 2];
        data[..params].copy_from_slice(&d[pos..pos + params]);
        pos += params;
        events.push(MidiEvent {
            time_ms: ts,
            status,
            data,
            len: params as u8,
        });
    };
    (events, ended)
}

fn write_var(out: &mut Vec<u8>, v: u32) {
    let v = v.min(0x0FFF_FFFF);
    let mut buf = [0u8; 4];
    let mut n = 0;
    let mut x = v;
    loop {
        buf[n] = (x & 0x7F) as u8;
        n += 1;
        x >>= 7;
        if x == 0 {
            break;
        }
    }
    for i in (0..n).rev() {
        out.push(buf[i] | if i > 0 { 0x80 } else { 0 });
    }
}

/// Write a delta time, splitting gaps too long for one variable-length number with
/// empty text meta events.
fn write_delta(track: &mut Vec<u8>, mut gap: u64) {
    while gap > 0x0FFF_FFFF {
        write_var(track, 0x0FFF_FFFF);
        track.extend_from_slice(&[0xFF, 0x01, 0x00]);
        gap -= 0x0FFF_FFFF;
    }
    write_var(track, gap as u32);
}

/// A converted stream.
pub struct Converted {
    pub smf: Vec<u8>,
    /// Events written.
    pub events: usize,
    /// Length of the written file (ms; one tick is one millisecond).
    pub duration_ms: u64,
    /// Whether events after the limit were dropped.
    pub truncated: bool,
}

/// Convert a MIDS stream to a standard MIDI file. Returns the file and the number of
/// events converted. A truncated or malformed tail is dropped.
pub fn to_smf(d: &[u8]) -> (Vec<u8>, usize) {
    let c = to_smf_until(d, None);
    (c.smf, c.events)
}

/// [`to_smf`], dropping everything after `limit_ms` (if given): at the limit every
/// channel gets "all notes off" and "all sound off", and the track ends. System
/// common and real-time messages are dropped (their time is kept).
pub fn to_smf_until(d: &[u8], limit_ms: Option<u64>) -> Converted {
    let stream = parse(d);
    let limit = limit_ms.unwrap_or(u64::MAX);
    let mut track = Vec::new();
    // Tempo meta event: 500000 µs per quarter (the default, made explicit).
    track.extend_from_slice(&[0x00, 0xFF, 0x51, 0x03, 0x07, 0xA1, 0x20]);
    let mut written: u64 = 0;
    let mut events = 0usize;
    let mut truncated = false;
    for e in &stream.events {
        if e.time_ms > limit {
            truncated = true;
            break;
        }
        if !e.is_channel() {
            continue;
        }
        write_delta(&mut track, e.time_ms - written);
        written = e.time_ms;
        track.push(e.status);
        // Data bytes must be < 0x80 in a valid file.
        track.extend(e.data[..usize::from(e.len)].iter().map(|b| b & 0x7F));
        events += 1;
    }
    let end = if truncated {
        write_delta(&mut track, limit - written);
        for ch in 0u8..16 {
            if ch > 0 {
                write_var(&mut track, 0);
            }
            track.extend_from_slice(&[0xB0 | ch, 123, 0]);
            write_var(&mut track, 0);
            track.extend_from_slice(&[0xB0 | ch, 120, 0]);
        }
        write_var(&mut track, 0);
        limit
    } else {
        // End where the stream ends (its last event, possibly a dropped one).
        let tail = stream.duration_ms.saturating_sub(written).min(0x0FFF_FFFF);
        write_var(&mut track, tail as u32);
        written + tail
    };
    track.extend_from_slice(&[0xFF, 0x2F, 0x00]);

    let mut f = Vec::with_capacity(track.len() + 22);
    f.extend_from_slice(b"MThd");
    f.extend_from_slice(&6u32.to_be_bytes());
    f.extend_from_slice(&0u16.to_be_bytes()); // format 0
    f.extend_from_slice(&1u16.to_be_bytes()); // one track
    f.extend_from_slice(&500u16.to_be_bytes()); // ticks per quarter
    f.extend_from_slice(b"MTrk");
    f.extend_from_slice(&(track.len() as u32).to_be_bytes());
    f.extend_from_slice(&track);
    Converted {
        smf: f,
        events,
        duration_ms: end,
        truncated,
    }
}

/// Largest standard MIDI file [`from_smf`] reads (8 MiB; songs are tens of KB).
pub const MAX_SMF_BYTES: usize = 8 << 20;

/// Why a standard MIDI file could not be converted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SmfError {
    /// Not an `MThd` header, or the file's chunks do not add up.
    Malformed(&'static str),
    /// Larger than [`MAX_SMF_BYTES`], or more events than [`MAX_EVENTS`].
    TooLarge,
    /// A time that overflows the engine's 32-bit arithmetic (retail would crash).
    TimeOverflow,
    /// No track with a MIDI event.
    Empty,
}

impl std::fmt::Display for SmfError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SmfError::Malformed(w) => write!(f, "not a standard MIDI file: {w}"),
            SmfError::TooLarge => write!(f, "the MIDI file is too large"),
            SmfError::TimeOverflow => write!(f, "the MIDI file's times overflow"),
            SmfError::Empty => write!(f, "the MIDI file has no notes"),
        }
    }
}

impl std::error::Error for SmfError {}

/// `RAT`: a fraction in lowest terms (`RAT::Set`), for `LwScale`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Rat {
    num: i32,
    den: i32,
}

impl Rat {
    fn new(num: i32, den: i32) -> Rat {
        // LuGcd(|num|, |den|), 1 when both are 0.
        let (mut a, mut b) = (num.unsigned_abs(), den.unsigned_abs());
        while b != 0 {
            (a, b) = (b, a % b);
        }
        let g = if a == 0 { 1 } else { a } as i64;
        let g = if den < 0 { -g } else { g };
        Rat {
            num: (i64::from(num) / g) as i32,
            den: (i64::from(den) / g) as i32,
        }
    }

    /// `RAT::LwScale`: `LwMulDiv` (x86 `imul`/`idiv`: truncated, a fault when the
    /// quotient does not fit).
    fn scale(self, v: i32) -> Result<i32, SmfError> {
        if self.num == self.den {
            return Ok(v);
        }
        i32::try_from(i64::from(v) * i64::from(self.num) / i64::from(self.den))
            .map_err(|_| SmfError::TimeOverflow)
    }
}

/// An event as `MSTP::FGetEvent` returns it: `len` 0 is a tempo change.
#[derive(Debug, Clone, Copy)]
struct SmfEvent {
    ts: u32,
    len: u8,
    bytes: [u8; 3],
    tempo: i32,
}

/// `MSTP` over one track's data, with its quirks: delta times and lengths are read
/// without a byte limit in 32 bits, running status carries over system exclusive and
/// meta events (whose status then sticks), and anything malformed ends the track.
struct TrackParser<'a> {
    d: &'a [u8],
    pos: usize,
    ts: u32,
    status: u8,
}

impl TrackParser<'_> {
    /// `MSTP::_FReadVar`.
    fn var(&mut self) -> Option<i32> {
        let mut v: i32 = 0;
        loop {
            let b = *self.d.get(self.pos)?;
            self.pos += 1;
            v = v.wrapping_shl(7).wrapping_add(i32::from(b & 0x7F));
            if b & 0x80 == 0 {
                return Some(v);
            }
        }
    }

    fn next(&mut self) -> Option<SmfEvent> {
        let ev = self.get();
        if ev.is_none() {
            self.pos = self.d.len();
        }
        ev
    }

    fn get(&mut self) -> Option<SmfEvent> {
        let d = self.d;
        loop {
            let dt = self.var()?;
            if self.pos >= d.len() {
                return None;
            }
            self.ts = self.ts.wrapping_add(dt as u32);
            if d[self.pos] & 0x80 != 0 {
                self.status = d[self.pos];
                self.pos += 1;
            }
            let st = self.status;
            let params = match st & 0xF0 {
                0x80 | 0x90 | 0xA0 | 0xB0 | 0xE0 => 2,
                0xC0 | 0xD0 => 1,
                0xF0 => match st & 0x0F {
                    0x02 => 2,
                    0x01 | 0x03 => 1,
                    0x06 | 0x08 | 0x0A | 0x0B | 0x0C | 0x0E => {
                        self.status = 0;
                        0
                    }
                    0x00 | 0x07 => {
                        // System exclusive: skipped (1 to the bytes left).
                        let n = self.var()?;
                        let left = d.len() - self.pos;
                        if n < 1 || n as usize > left {
                            return None;
                        }
                        self.pos += n as usize;
                        continue;
                    }
                    0x0F => {
                        let ty = *d.get(self.pos)?;
                        self.pos += 1;
                        let n = self.var()?;
                        let left = d.len() - self.pos;
                        if n < 0 || n as usize > left {
                            return None;
                        }
                        match ty {
                            0x2F => return None,
                            0x51 => {
                                if n != 3 {
                                    return None;
                                }
                                let b = &d[self.pos..self.pos + 3];
                                self.pos += 3;
                                let tempo = i32::from_be_bytes([0, b[0], b[1], b[2]]);
                                return Some(SmfEvent {
                                    ts: self.ts,
                                    len: 0,
                                    bytes: [0; 3],
                                    tempo,
                                });
                            }
                            _ => {
                                self.pos += n as usize;
                                continue;
                            }
                        }
                    }
                    _ => return None,
                },
                _ => return None,
            };
            if self.pos + params > d.len() {
                return None;
            }
            let mut bytes = [st, 0, 0];
            bytes[1..1 + params].copy_from_slice(&d[self.pos..self.pos + params]);
            self.pos += params;
            return Some(SmfEvent {
                ts: self.ts,
                len: 1 + params as u8,
                bytes,
                tempo: 0,
            });
        }
    }
}

/// `MIDS::_CbEncodeLu`.
fn encode_lu(out: &mut Vec<u8>, v: u32) {
    let mut buf = [0u8; 5];
    let mut n = 0;
    let mut x = v;
    loop {
        buf[n] = (x & 0x7F) as u8 | if n > 0 { 0x80 } else { 0 };
        n += 1;
        x >>= 7;
        if x == 0 {
            break;
        }
    }
    out.extend(buf[..n].iter().rev());
}

/// Convert a standard MIDI file to a Kauai midi stream as `MIDS::PmidsReadNative` (the
/// Studio's MIDI import, `MSND::FCopyMidi`) does.
///
/// - The header must be an `MThd` of at least 6 bytes followed by something; every
///   chunk after it must fit the file (a trailing fragment fails the import); chunks
///   other than `MTrk`, and empty ones, are skipped. Format 0 (or any format but 1 and
///   2) reads only the first track with an event; `ntrks` is ignored.
/// - Format 1 tracks are merged by tick (the earliest; on a tie the earlier track).
///   Format 2 tracks, or a single track, play one after another.
/// - Ticks become milliseconds at 120 beats a minute until a tempo meta event (from any
///   track) changes it: `ms = (ticks - tempo_tick) * tempo / (1000 * division) +
///   tempo_ms`, truncated. SMPTE division uses `1000 / (fps * ticks_per_frame)`
///   (29 is taken as 30) and ignores tempo events.
/// - Every event is written with its status byte (no running status) and its delta in
///   ms; system exclusive and meta events are dropped (their time is kept), end of
///   track or anything malformed ends a track; system common messages with data
///   (`F1`–`F3`) and real-time ones are kept as they are.
///
/// Fails for a malformed file, over [`MAX_SMF_BYTES`] or [`MAX_EVENTS`], a time that
/// overflows retail's 32-bit arithmetic (where retail would crash), or (unlike retail,
/// which would store an empty stream) no event at all.
pub fn from_smf(d: &[u8]) -> Result<Vec<u8>, SmfError> {
    use SmfError::Malformed;
    if d.len() > MAX_SMF_BYTES {
        return Err(SmfError::TooLarge);
    }
    let be32 = |i: usize| i32::from_be_bytes([d[i], d[i + 1], d[i + 2], d[i + 3]]);
    let be16 = |i: usize| i16::from_be_bytes([d[i], d[i + 1]]);
    if d.len() < 14 || &d[0..4] != b"MThd" {
        return Err(Malformed("no MThd header"));
    }
    let len = d.len() as i64;
    let hdr = i64::from(be32(4)) + 8;
    if !(14..len).contains(&hdr) {
        return Err(Malformed("header length"));
    }
    let (fmt, div) = (be16(8), be16(12));
    let mut tracks: Vec<(TrackParser<'_>, SmfEvent)> = Vec::new();
    let mut fp = hdr as usize;
    while fp < d.len() {
        if fp + 8 > d.len() {
            return Err(Malformed("a chunk header past the end"));
        }
        let (sig, cb) = (&d[fp..fp + 4], be32(fp + 4));
        fp += 8;
        if cb < 0 || cb as usize > d.len() - fp {
            return Err(Malformed("a chunk longer than the file"));
        }
        let cb = cb as usize;
        let body = &d[fp..fp + cb];
        fp += cb;
        if sig != b"MTrk" || cb == 0 {
            continue;
        }
        let mut p = TrackParser {
            d: body,
            pos: 0,
            ts: 0,
            status: 0,
        };
        let Some(first) = p.next() else { continue };
        tracks.push((p, first));
        if fmt != 1 && fmt != 2 {
            break;
        }
    }
    if tracks.is_empty() {
        return Err(SmfError::Empty);
    }
    let smpte = div < 0;
    let mut rat = if smpte {
        let [hi, lo] = div.to_be_bytes();
        let mut fps = i32::from(hi.wrapping_neg());
        let tpf = i32::from(lo);
        if fps == 29 {
            fps = 30;
        }
        if tpf <= 0 || fps <= 0 {
            return Err(Malformed("SMPTE division"));
        }
        Rat::new(1000, fps * tpf)
    } else {
        if div == 0 {
            return Err(Malformed("division 0"));
        }
        Rat::new(500, i32::from(div))
    };
    let seq = tracks.len() == 1 || fmt == 2;
    let (mut ts_tempo, mut ts_raw_tempo, mut ts_last) = (0u32, 0u32, 0u32);
    let mut out = Vec::new();
    let mut events = 0usize;
    // The tracks in order; in a merge the one with the earliest event (the first of
    // equals) goes next: a heap by (time, track) picks the same one.
    let mut order: std::collections::BinaryHeap<std::cmp::Reverse<(u32, usize)>> = if seq {
        Default::default()
    } else {
        tracks
            .iter()
            .enumerate()
            .map(|(i, t)| std::cmp::Reverse((t.1.ts, i)))
            .collect()
    };
    let mut cur = 0usize;
    loop {
        if !seq {
            let std::cmp::Reverse((ts, i)) = order.pop().expect("a track left");
            // `tsMin` starts at kluMax and needs a smaller time: retail finds no track.
            if ts == u32::MAX {
                return Err(SmfError::TimeOverflow);
            }
            cur = i;
        }
        let ev = tracks[cur].1;
        let ts =
            (rat.scale(ev.ts.wrapping_sub(ts_raw_tempo) as i32)? as u32).wrapping_add(ts_tempo);
        if ev.len == 0 {
            if !smpte {
                let new = Rat::new(ev.tempo, 1000 * i32::from(div));
                if new != rat {
                    rat = new;
                    ts_raw_tempo = ev.ts;
                    ts_tempo = ts;
                }
            }
        } else {
            events += 1;
            if events > MAX_EVENTS {
                return Err(SmfError::TooLarge);
            }
            encode_lu(&mut out, ts.wrapping_sub(ts_last));
            out.extend_from_slice(&ev.bytes[..usize::from(ev.len)]);
        }
        ts_last = ts;
        match tracks[cur].0.next() {
            Some(e) => {
                tracks[cur].1 = e;
                if !seq {
                    order.push(std::cmp::Reverse((e.ts, cur)));
                }
            }
            None if seq => {
                cur += 1;
                if cur == tracks.len() {
                    break;
                }
                ts_tempo = ts_last;
                ts_raw_tempo = 0;
            }
            None => {
                if order.is_empty() {
                    break;
                }
            }
        }
    }
    if out.is_empty() {
        return Err(SmfError::Empty);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn parses_running_status_and_length() {
        // dt 0 program change; dt 1000 note on; dt 500 note off (running status).
        let s = [
            0x00, 0xC0, 0x05, 0x87, 0x68, 0x90, 60, 100, 0x83, 0x74, 60, 0,
        ];
        let m = parse(&s);
        assert_eq!(m.events.len(), 3);
        assert_eq!(m.duration_ms, 1500);
        assert_eq!(m.events[2].status, 0x90);
        assert_eq!(m.events[2].data, [60, 0]);
        // The same length as the playback engine's timing model.
        assert_eq!(
            mm_movie::sound::midi_stream_duration(&s).unwrap(),
            m.duration_ms as f64
        );
    }

    #[test]
    fn meta_end_of_track_ends_the_stream() {
        let s = [
            0x00, 0x90, 60, 100, 0x10, 0xFF, 0x2F, 0x00, 0x20, 0x80, 60, 0,
        ];
        let m = parse(&s);
        assert_eq!(m.events.len(), 1);
        assert_eq!(m.duration_ms, 0);
        // A tempo meta event is skipped and does not count as an event.
        let s = [
            0x00, 0x90, 60, 100, 0x10, 0xFF, 0x51, 0x03, 1, 2, 3, 0x20, 0x80, 60, 0,
        ];
        let m = parse(&s);
        assert_eq!(m.events.len(), 2);
        assert_eq!(m.duration_ms, 0x30);
    }

    #[test]
    fn converts_with_running_status() {
        let s = [
            0x00, 0xC0, 0x05, 0x87, 0x68, 0x90, 60, 100, 0x83, 0x74, 60, 0,
        ];
        let (f, n) = to_smf(&s);
        assert_eq!(n, 3);
        assert_eq!(&f[..4], b"MThd");
        assert_eq!(u16::from_be_bytes([f[12], f[13]]), 500);
        let trk = &f[22..];
        assert_eq!(
            trk,
            &[
                0x00, 0xFF, 0x51, 0x03, 0x07, 0xA1, 0x20, // tempo
                0x00, 0xC0, 0x05, // program
                0x87, 0x68, 0x90, 60, 100, // note on after 1000 ms
                0x83, 0x74, 0x90, 60, 0, // note "off" after 500 ms
                0x00, 0xFF, 0x2F, 0x00
            ]
        );
        assert_eq!(
            u32::from_be_bytes([f[18], f[19], f[20], f[21]]) as usize,
            trk.len()
        );
    }

    #[test]
    fn cuts_at_the_limit_and_silences_every_channel() {
        // Note on at 0, then an event 1000 s later (an unbounded synthesis before).
        let s = [0x00, 0x90, 60, 100, 0xBD, 0x84, 0x40, 0x80, 60, 0];
        let full = to_smf_until(&s, None);
        assert!(!full.truncated);
        assert_eq!(full.duration_ms, 1_000_000);
        let c = to_smf_until(&s, Some(2500));
        assert!(c.truncated);
        assert_eq!(c.events, 1);
        assert_eq!(c.duration_ms, 2500);
        let trk = &c.smf[22..];
        assert_eq!(&trk[7..11], &[0x00, 0x90, 60, 100]);
        assert_eq!(&trk[11..15], &[0x93, 0x44, 0xB0, 123]);
        assert!(trk.ends_with(&[0x00, 0xFF, 0x2F, 0x00]));
        assert_eq!(
            trk.windows(2)
                .filter(|w| w[1] == 123 && w[0] & 0xF0 == 0xB0)
                .count(),
            16
        );
        assert_eq!(
            u32::from_be_bytes([c.smf[18], c.smf[19], c.smf[20], c.smf[21]]) as usize,
            trk.len()
        );
    }

    #[test]
    fn var_roundtrip() {
        for v in [0u32, 1, 127, 128, 1000, 0x3FFF, 0x4000, 0x0FFF_FFFF] {
            let mut b = Vec::new();
            write_var(&mut b, v);
            let mut p = 0;
            assert_eq!(read_var(&b, &mut p), Some(u64::from(v)));
            assert_eq!(p, b.len());
        }
    }

    /// A standard MIDI file of the given format, division and tracks.
    fn smf(fmt: u16, div: u16, tracks: &[&[u8]]) -> Vec<u8> {
        let mut f = b"MThd\0\0\0\x06".to_vec();
        f.extend(fmt.to_be_bytes());
        f.extend((tracks.len() as u16).to_be_bytes());
        f.extend(div.to_be_bytes());
        for t in tracks {
            f.extend(b"MTrk");
            f.extend((t.len() as u32).to_be_bytes());
            f.extend(*t);
        }
        f
    }

    #[test]
    fn smf_running_status_tempo_and_dropped_events() {
        // 96 ticks a beat: 96 ticks are 500 ms, then 250 ms at 250000 µs a beat.
        let t: &[u8] = &[
            0x00, 0xF0, 0x03, 0x7E, 0x09, 0xF7, // sysex: dropped
            0x00, 0xFF, 0x03, 0x02, b'h', b'i', // track name: dropped
            0x00, 0x90, 60, 100, // note on
            0x60, 62, 100, // running status, 96 ticks later
            0x00, 0xFF, 0x51, 0x03, 0x03, 0xD0, 0x90, // tempo 250000
            0x60, 0x80, 60, 0, // 96 ticks: 250 ms
            0x00, 0xFF, 0x2F, 0x00, // end of track
            0x00, 0x90, 1, 1, // after the end: never read
        ];
        let m = from_smf(&smf(0, 96, &[t])).unwrap();
        assert_eq!(
            m,
            [
                0x00, 0x90, 60, 100, 0x83, 0x74, 0x90, 62, 100, 0x81, 0x7A, 0x80, 60, 0
            ]
        );
        assert_eq!(parse(&m).duration_ms, 750);
    }

    #[test]
    fn smf_format_1_merges_and_format_2_plays_in_turn() {
        let a: &[u8] = &[0x00, 0x90, 60, 100, 0x81, 0x70, 0x80, 60, 0];
        let b: &[u8] = &[
            0x60, 0x91, 64, 100, 0x00, 0xFF, 0x51, 0x03, 0x0F, 0x42, 0x40,
        ];
        // Format 1: b's note at 96 ticks (500 ms) between a's events (a's off at 240
        // ticks: 500 ms + 144 ticks at 1 s a beat = 2000 ms).
        let m = parse(&from_smf(&smf(1, 96, &[a, b])).unwrap());
        let times: Vec<_> = m.events.iter().map(|e| (e.time_ms, e.status)).collect();
        assert_eq!(times, [(0, 0x90), (500, 0x91), (2000, 0x80)]);
        // Format 2: b after a (a ends at 1250 ms).
        let m = parse(&from_smf(&smf(2, 96, &[a, b])).unwrap());
        let times: Vec<_> = m.events.iter().map(|e| (e.time_ms, e.status)).collect();
        assert_eq!(times, [(0, 0x90), (1250, 0x80), (1750, 0x91)]);
        // Format 0: only the first track with an event.
        let m = parse(&from_smf(&smf(0, 96, &[&[0x00, 0xFF, 0x2F, 0x00], b, a])).unwrap());
        assert_eq!(m.events.len(), 1);
        assert_eq!(m.events[0].status, 0x91);
        // Same times: the earlier track first.
        let c: &[u8] = &[0x00, 0xC1, 5];
        let m = parse(&from_smf(&smf(1, 96, &[c, &a[..4]])).unwrap());
        assert_eq!(m.events[0].status, 0xC1);
    }

    #[test]
    fn smf_smpte_and_unknown_chunks() {
        // 25 fps, 40 ticks a frame: a tick is 1 ms; tempo events are ignored.
        let t: &[u8] = &[
            0x00, 0xFF, 0x51, 0x03, 0x0F, 0x42, 0x40, 0x87, 0x68, 0x90, 60, 100,
        ];
        let mut f = smf(0, 0xE728, &[]);
        f.extend(b"XFIH\0\0\0\x02ab");
        f.extend(b"MTrk");
        f.extend((t.len() as u32).to_be_bytes());
        f.extend(t);
        assert_eq!(parse(&from_smf(&f).unwrap()).duration_ms, 1000);
        // 29 is 30 drop frame: 1000 / (30 * 4) ms a tick.
        let t: &[u8] = &[0x00, 0x90, 60, 100, 0x78, 0x80, 60, 0];
        let m = from_smf(&smf(0, 0xE304, &[t])).unwrap();
        assert_eq!(parse(&m).duration_ms, 1000);
    }

    #[test]
    fn smf_malformed() {
        let t: &[u8] = &[0x00, 0x90, 60, 100];
        let good = smf(0, 96, &[t]);
        assert!(from_smf(&good).is_ok());
        // A trailing fragment of a chunk header, or a chunk longer than the file (format
        // 0 stops reading after its track).
        let mut f = good.clone();
        f.extend(b"MTr");
        assert!(from_smf(&f).is_ok());
        f[9] = 1;
        assert!(from_smf(&f).is_err());
        assert!(from_smf(&good[..good.len() - 1]).is_err());
        // Header length, division 0, nothing after the header, not MIDI.
        assert!(from_smf(&smf(0, 0, &[t])).is_err());
        assert!(from_smf(&good[..14]).is_err());
        assert!(from_smf(b"RIFF....").is_err());
        let mut f = good.clone();
        f[7] = 5;
        assert!(from_smf(&f).is_err());
        // No events: only meta events, or a data byte with no status.
        assert_eq!(
            from_smf(&smf(0, 96, &[&[0x00, 0xFF, 0x2F, 0x00]])),
            Err(SmfError::Empty)
        );
        assert_eq!(
            from_smf(&smf(1, 96, &[&[0x00, 60, 100]])),
            Err(SmfError::Empty)
        );
        // A broken event ends its track; what came before is kept.
        let m = from_smf(&smf(
            0,
            96,
            &[&[0x00, 0x90, 60, 100, 0x00, 0xF4, 0x00, 0x90]],
        ))
        .unwrap();
        assert_eq!(m, [0x00, 0x90, 60, 100]);
        // A tempo that makes times overflow 32 bits.
        let t: &[u8] = &[
            0x00, 0xFF, 0x51, 0x03, 0xFF, 0xFF, 0xFF, 0x87, 0xFF, 0xFF, 0x7F, 0x90, 60, 100,
        ];
        assert_eq!(from_smf(&smf(0, 1, &[t])), Err(SmfError::TimeOverflow));
    }

    proptest! {
        #[test]
        fn garbage_is_safe(d in proptest::collection::vec(any::<u8>(), 0..400)) {
            let m = parse(&d);
            prop_assert!(m.events.windows(2).all(|w| w[0].time_ms <= w[1].time_ms));
            let (f, _) = to_smf(&d);
            prop_assert_eq!(&f[..4], b"MThd");
            // What our SMF writer makes imports back to the same events.
            // (32-bit times: retail's import wraps.)
            if let Some(back) = from_smf(&f).ok().filter(|_| parse(&d).duration_ms < 1 << 31) {
                let (a, b) = (parse(&back), parse(&d));
                let chan: Vec<_> = b.events.iter().filter(|e| e.is_channel()).map(|e| (e.time_ms, e.status)).collect();
                let got: Vec<_> = a.events.iter().map(|e| (e.time_ms, e.status)).collect();
                prop_assert_eq!(got, chan);
            }
        }

        #[test]
        fn smf_garbage_is_safe(d in proptest::collection::vec(any::<u8>(), 0..400), fmt in 0u16..3) {
            let _ = from_smf(&d);
            let mut f = b"MThd\0\0\0\x06".to_vec();
            f.extend(fmt.to_be_bytes());
            f.extend([0, 1, 0, 96]);
            f.extend(b"MTrk");
            f.extend((d.len() as u32).to_be_bytes());
            f.extend(&d);
            if let Ok(m) = from_smf(&f) {
                prop_assert!(!m.is_empty());
                let _ = parse(&m);
            }
        }
    }
}
