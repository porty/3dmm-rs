//! Kauai midi streams (`MIDS`) to standard MIDI files.
//!
//! A MIDS chunk (`kauai/SRC/MIDI.CPP`, `MSTP::FGetEvent`) is a list of
//! `(delta time in milliseconds as a MIDI variable-length number, event)`, events being
//! raw MIDI messages, possibly with running status; tempo was applied when it was
//! compiled. The SMF written here is format 0 with 500 ticks per quarter note at the
//! default tempo (500000 µs per quarter), so one tick is one millisecond and the deltas
//! carry over unchanged. System exclusive, system common/real-time and meta events are
//! dropped (their delta time is kept).

fn read_var(d: &[u8], pos: &mut usize) -> Option<u32> {
    let mut v: u32 = 0;
    for _ in 0..4 {
        let b = *d.get(*pos)?;
        *pos += 1;
        v = (v << 7) | u32::from(b & 0x7F);
        if b & 0x80 == 0 {
            return Some(v);
        }
    }
    None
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

/// Convert a MIDS stream to a standard MIDI file. Returns the file and the number of
/// events converted. A truncated or malformed tail is dropped.
pub fn mids_to_smf(d: &[u8]) -> (Vec<u8>, usize) {
    let mut track = Vec::new();
    // Tempo meta event: 500000 µs per quarter (the default, made explicit).
    track.extend_from_slice(&[0x00, 0xFF, 0x51, 0x03, 0x07, 0xA1, 0x20]);
    let mut pos = 0usize;
    let mut status: u8 = 0;
    let mut pending: u64 = 0; // delta since the last written event
    let mut events = 0usize;
    'stream: while pos < d.len() {
        let Some(dt) = read_var(d, &mut pos) else {
            break;
        };
        pending += u64::from(dt);
        let Some(&b) = d.get(pos) else {
            break;
        };
        if b & 0x80 != 0 {
            status = b;
            pos += 1;
        }
        let params = match status & 0xF0 {
            0x80 | 0x90 | 0xA0 | 0xB0 | 0xE0 => 2,
            0xC0 | 0xD0 => 1,
            0xF0 => {
                // Skipped, as MSTP::FGetEvent does (it never sends these).
                match status & 0x0F {
                    0x02 => pos += 2,
                    0x01 | 0x03 => pos += 1,
                    0x06 | 0x08 | 0x0A | 0x0B | 0x0C | 0x0E => status = 0,
                    0x00 | 0x07 => {
                        let Some(n) = read_var(d, &mut pos) else {
                            break;
                        };
                        pos = pos.saturating_add(n as usize);
                    }
                    0x0F => {
                        pos += 1;
                        let Some(n) = read_var(d, &mut pos) else {
                            break;
                        };
                        pos = pos.saturating_add(n as usize);
                    }
                    _ => break 'stream,
                }
                continue;
            }
            _ => break,
        };
        if pos + params > d.len() {
            break;
        }
        // Split huge gaps so each delta fits a 4-byte variable-length number.
        while pending > 0x0FFF_FFFF {
            write_var(&mut track, 0x0FFF_FFFF);
            // A harmless no-op: an empty text meta event.
            track.extend_from_slice(&[0xFF, 0x01, 0x00]);
            pending -= 0x0FFF_FFFF;
        }
        write_var(&mut track, pending as u32);
        pending = 0;
        track.push(status);
        // Data bytes must be < 0x80 in a valid file.
        track.extend(d[pos..pos + params].iter().map(|b| b & 0x7F));
        pos += params;
        events += 1;
    }
    write_var(&mut track, pending.min(0x0FFF_FFFF) as u32);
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
    (f, events)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_with_running_status() {
        // dt 0 program change; dt 1000 note on; dt 500 note off (running status).
        let s = [
            0x00, 0xC0, 0x05, 0x87, 0x68, 0x90, 60, 100, 0x83, 0x74, 60, 0,
        ];
        let (f, n) = mids_to_smf(&s);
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
    fn var_roundtrip() {
        for v in [0u32, 1, 127, 128, 1000, 0x3FFF, 0x4000, 0x0FFF_FFFF] {
            let mut b = Vec::new();
            write_var(&mut b, v);
            let mut p = 0;
            assert_eq!(read_var(&b, &mut p), Some(v));
            assert_eq!(p, b.len());
        }
    }

    #[test]
    fn garbage_is_safe() {
        let mut x = 12345u32;
        for len in 0..300 {
            let d: Vec<u8> = (0..len)
                .map(|_| {
                    x = x.wrapping_mul(1_103_515_245).wrapping_add(12345);
                    (x >> 16) as u8
                })
                .collect();
            let (f, _) = mids_to_smf(&d);
            assert_eq!(&f[..4], b"MThd");
        }
    }
}
