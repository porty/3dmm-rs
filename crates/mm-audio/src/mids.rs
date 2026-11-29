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
    let mut pos = 0usize;
    let mut ts: u64 = 0;
    let mut status: u8 = 0;
    let mut events = Vec::new();
    while pos < d.len() && events.len() < MAX_EVENTS {
        let Some(dt) = read_var(d, &mut pos) else {
            break;
        };
        if pos >= d.len() {
            break;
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
                        break;
                    };
                    if n == 0 || n > (d.len() - pos) as u64 {
                        break;
                    }
                    pos += n as usize;
                    continue;
                }
                0x0F => {
                    // Meta event: skipped; end of track ends the stream.
                    let Some(&ty) = d.get(pos) else { break };
                    pos += 1;
                    let Some(n) = read_var(d, &mut pos) else {
                        break;
                    };
                    if n > (d.len() - pos) as u64 || ty == 0x2F || (ty == 0x51 && n != 3) {
                        break;
                    }
                    pos += n as usize;
                    continue;
                }
                _ => break,
            },
            _ => break,
        };
        if pos + params > d.len() {
            break;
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
    }
    let duration_ms = events.last().map_or(0, |e| e.time_ms);
    MidiStream {
        events,
        duration_ms,
    }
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

    proptest! {
        #[test]
        fn garbage_is_safe(d in proptest::collection::vec(any::<u8>(), 0..400)) {
            let m = parse(&d);
            prop_assert!(m.events.windows(2).all(|w| w[0].time_ms <= w[1].time_ms));
            let (f, _) = to_smf(&d);
            prop_assert_eq!(&f[..4], b"MThd");
        }
    }
}
