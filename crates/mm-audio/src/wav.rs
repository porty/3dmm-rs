//! Writing 16-bit PCM RIFF WAVE files.
//!
//! A RIFF file's sizes are 32-bit: the data can be at most [`MAX_DATA_BYTES`] (about 6.7
//! hours of 44.1 kHz stereo). Anything longer is an error, never a silently truncated
//! header.

use std::io::{self, Seek, SeekFrom, Write};

/// Most bytes of sample data a WAVE file can hold (the RIFF size, 36 + data, is 32-bit).
pub const MAX_DATA_BYTES: u64 = u32::MAX as u64 - 36;

/// Most frames of `channels` 16-bit channels a WAVE file can hold.
pub fn max_frames(channels: u16) -> u64 {
    MAX_DATA_BYTES / (2 * u64::from(channels.max(1)))
}

/// Convert `f32` samples to 16-bit (rounded, saturated).
pub fn to_i16(s: f32) -> i16 {
    (s.clamp(-1.0, 1.0) * 32767.0).round() as i16
}

fn too_long() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        "too long for a WAVE file (its sizes are 32-bit: at most 4 GB of samples)",
    )
}

/// The 44-byte header of a 16-bit PCM WAVE with `data_bytes` of samples.
pub fn header(channels: u16, rate: u32, data_bytes: u32) -> [u8; 44] {
    let mut h = [0u8; 44];
    let mut w = &mut h[..];
    let data = data_bytes.min(MAX_DATA_BYTES as u32);
    let block = channels.wrapping_mul(2);
    for part in [
        &b"RIFF"[..],
        &(36 + data).to_le_bytes(),
        b"WAVEfmt ",
        &16u32.to_le_bytes(),
        &1u16.to_le_bytes(),
        &channels.to_le_bytes(),
        &rate.to_le_bytes(),
        &rate.wrapping_mul(u32::from(block)).to_le_bytes(),
        &block.to_le_bytes(),
        &16u16.to_le_bytes(),
        b"data",
        &data.to_le_bytes(),
    ] {
        w.write_all(part).expect("44 bytes");
    }
    h
}

/// A 16-bit PCM WAVE file of interleaved `samples`, or an error if it would be too long.
pub fn encode(samples: &[f32], channels: u16, rate: u32) -> io::Result<Vec<u8>> {
    let data_len = u32::try_from(samples.len() as u64 * 2)
        .ok()
        .filter(|&n| u64::from(n) <= MAX_DATA_BYTES)
        .ok_or_else(too_long)?;
    let mut w = Vec::with_capacity(44 + samples.len() * 2);
    w.extend(header(channels, rate, data_len));
    for &s in samples {
        w.extend(to_i16(s).to_le_bytes());
    }
    Ok(w)
}

/// A 16-bit PCM WAVE file written as samples come, so a long mix never has to be in
/// memory at once. The header is kept up to date: the file is valid after every
/// [`append`](Self::append). Appending past [`MAX_DATA_BYTES`] is an error (nothing of
/// that call is written).
pub struct WavWriter<W: Write + Seek = std::fs::File> {
    out: W,
    channels: u16,
    rate: u32,
    data_bytes: u64,
    /// Conversion buffer, reused.
    bytes: Vec<u8>,
}

impl WavWriter<std::fs::File> {
    pub fn create(path: &std::path::Path, channels: u16, rate: u32) -> io::Result<WavWriter> {
        WavWriter::new(std::fs::File::create(path)?, channels, rate)
    }
}

impl<W: Write + Seek> WavWriter<W> {
    pub fn new(out: W, channels: u16, rate: u32) -> io::Result<WavWriter<W>> {
        let mut w = WavWriter {
            out,
            channels,
            rate,
            data_bytes: 0,
            bytes: Vec::new(),
        };
        w.append(&[])?;
        Ok(w)
    }

    /// Bytes of samples written so far.
    pub fn data_bytes(&self) -> u64 {
        self.data_bytes
    }

    pub fn append(&mut self, samples: &[f32]) -> io::Result<()> {
        let add = samples.len() as u64 * 2;
        if self.data_bytes + add > MAX_DATA_BYTES {
            return Err(too_long());
        }
        self.bytes.clear();
        self.bytes
            .extend(samples.iter().flat_map(|&s| to_i16(s).to_le_bytes()));
        self.out.seek(SeekFrom::Start(44 + self.data_bytes))?;
        self.out.write_all(&self.bytes)?;
        self.data_bytes += add;
        self.out.seek(SeekFrom::Start(0))?;
        self.out
            .write_all(&header(self.channels, self.rate, self.data_bytes as u32))?;
        self.out.flush()
    }

    /// The underlying writer.
    pub fn into_inner(self) -> W {
        self.out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let w = encode(&[0.0, 0.5, -1.0, 2.0], 2, 44100).unwrap();
        let p = crate::wave::decode(&w).unwrap();
        // Mixed down to mono by the decoder.
        assert_eq!(p.samples.len(), 2);
        assert_eq!(p.rate, 44100);
        assert!((p.samples[0] - 0.25).abs() < 1e-3);
        assert!(p.samples[1].abs() < 1e-3);
    }

    #[test]
    fn streamed_equals_encoded() {
        let s: Vec<f32> = (0..1000).map(|i| (i % 37) as f32 / 37.0 - 0.5).collect();
        let mut w = WavWriter::new(io::Cursor::new(Vec::new()), 2, 22050).unwrap();
        for c in s.chunks(333) {
            w.append(c).unwrap();
        }
        assert_eq!(w.into_inner().into_inner(), encode(&s, 2, 22050).unwrap());
    }

    /// A writer that only keeps its position.
    struct Sink(u64);

    impl Write for Sink {
        fn write(&mut self, b: &[u8]) -> io::Result<usize> {
            self.0 += b.len() as u64;
            Ok(b.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl Seek for Sink {
        fn seek(&mut self, p: SeekFrom) -> io::Result<u64> {
            if let SeekFrom::Start(p) = p {
                self.0 = p;
            }
            Ok(self.0)
        }
    }

    #[test]
    fn too_long_is_an_error_not_a_wrapped_header() {
        // Pretend 4 GB were written already.
        let mut w = WavWriter::new(Sink(0), 2, 44100).unwrap();
        w.data_bytes = MAX_DATA_BYTES - 2;
        assert!(w.append(&[0.0]).is_ok());
        assert_eq!(w.data_bytes(), MAX_DATA_BYTES);
        assert!(w.append(&[0.0]).is_err());
        assert_eq!(w.data_bytes(), MAX_DATA_BYTES);
        assert_eq!(max_frames(2), MAX_DATA_BYTES / 4);
    }
}
