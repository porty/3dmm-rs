//! Where the frames of an MP3 stream are (MPEG-1, 2 and 2.5 Layer III, ISO 11172-3 and
//! 13818-3), without decoding them: for the length of a sound, and for `mm_audio::wave`,
//! which decodes exactly these frames. Both always agree on the length that way.
//!
//! The data is untrusted. ID3 tags and junk are skipped; a frame is only taken to start
//! where another one follows it, or the data ends. A last frame that is cut short counts if
//! only padding is missing, as the Windows encoder's data usually ends; so does the only
//! one, at the very start. All frames of a stream have the MPEG version and sample rate of
//! the first. Free-format frames (no bit rate in the header) are not known. The search
//! takes linear time.

/// A frame in the data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Frame {
    /// Its first byte, and its length in bytes with the 4-byte header. The end of the last
    /// frame may be missing from the data: it is padding, to be read as zeros.
    pub start: usize,
    pub len: usize,
    /// Hz.
    pub rate: u32,
    /// 1 or 2.
    pub channels: u16,
    /// Samples per channel it decodes to: 1152 (MPEG-1) or 576.
    pub samples: u16,
}

/// Bit rates (kbit/s) of Layer III: MPEG-1, and MPEG-2 and 2.5.
const KBPS_1: [u32; 14] = [
    32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320,
];
const KBPS_2: [u32; 14] = [8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160];

/// The frame whose header is at `start`, which may reach past the end of the data.
pub fn header(data: &[u8], start: usize) -> Option<Frame> {
    let h = data.get(start..start.checked_add(4)?)?;
    // 11 sync bits, Layer III.
    if h[0] != 0xFF || h[1] & 0xE6 != 0xE2 {
        return None;
    }
    let half = match h[1] >> 3 & 3 {
        3 => 0, // MPEG-1
        2 => 1, // MPEG-2: half the sample rates
        0 => 2, // MPEG-2.5: a quarter
        _ => return None,
    };
    let table = if half == 0 { &KBPS_1 } else { &KBPS_2 };
    let kbps = *table.get(usize::from(h[2] >> 4).checked_sub(1)?)?;
    let rate = [44_100, 48_000, 32_000].get(usize::from(h[2] >> 2 & 3))? >> half;
    let samples: u16 = if half == 0 { 1152 } else { 576 };
    let padding = u32::from(h[2] >> 1 & 1);
    Some(Frame {
        start,
        len: (u32::from(samples) / 8 * 1000 * kbps / rate + padding) as usize,
        rate,
        channels: if h[3] >> 6 == 3 { 1 } else { 2 },
        samples,
    })
}

/// Whether the data of `f` that there is has all its sound: the lengths in the side
/// information add up to what is there and in the frames before it.
fn complete(data: &[u8], f: &Frame) -> bool {
    let d = &data[f.start..];
    // 4 header bytes, and 2 of CRC without the protection bit.
    let side = if d[1] & 1 == 0 { 6 } else { 4 };
    let stereo = f.channels == 2;
    // Bits: those before the first granule, and those of a granule and channel, whose
    // first 12 are the length of its data.
    let (skip, each, n, len) = match (f.samples == 1152, stereo) {
        (true, false) => (18, 59, 2, 17),
        (true, true) => (20, 59, 4, 32),
        (false, false) => (9, 63, 1, 9),
        (false, true) => (10, 63, 2, 17),
    };
    let Some(info) = d.get(side..side + len) else {
        return false;
    };
    let bits = |at: usize, n: usize| {
        (at..at + n).fold(0, |v, i| {
            v << 1 | usize::from(info[i / 8] >> (7 - i % 8) & 1)
        })
    };
    let before = bits(0, if f.samples == 1152 { 9 } else { 8 });
    let need: usize = (0..n).map(|i| bits(skip + i * each, 12)).sum();
    need <= 8 * (before + d.len() - side - len)
}

/// The frames of `data`, in order.
pub fn frames(data: &[u8]) -> Frames<'_> {
    let first = id3_len(data);
    Frames {
        data,
        first,
        pos: first,
        rate: None,
        synced: false,
    }
}

/// Length of an ID3v2 tag at the start (its contents may look like frames).
fn id3_len(data: &[u8]) -> usize {
    match data.get(..10) {
        Some(h) if h.starts_with(b"ID3") && h[6..].iter().all(|b| b & 0x80 == 0) => {
            let size = h[6..].iter().fold(0, |n, &b| n << 7 | usize::from(b));
            (10 + size).min(data.len())
        }
        _ => 0,
    }
}

/// See [`frames`].
#[derive(Debug, Clone)]
pub struct Frames<'a> {
    data: &'a [u8],
    /// Where the data begins, after a tag.
    first: usize,
    pos: usize,
    /// The stream's sample rate (which tells the MPEG version too).
    rate: Option<u32>,
    /// Whether the last frame ended at `pos`.
    synced: bool,
}

impl Frames<'_> {
    /// The header at `start`, if it is of the stream's sample rate.
    fn same(&self, start: usize) -> Option<Frame> {
        header(self.data, start).filter(|f| self.rate.is_none_or(|r| r == f.rate))
    }

    /// Whether another frame, the end or an ID3v1 tag comes right after `f`.
    fn followed(&self, f: &Frame) -> bool {
        let end = f.start + f.len;
        header(self.data, end).is_some_and(|n| n.rate == f.rate)
            || end <= self.data.len()
                && (end + 4 > self.data.len() || self.data[end..].starts_with(b"TAG"))
    }

    /// Whether `f` is a frame. One that only comes right after the last is, unless a
    /// better one starts inside it: then it is junk that looks like a header.
    fn accept(&self, f: &Frame) -> bool {
        let end = f.start + f.len;
        if end > self.data.len() {
            return (self.synced || f.start == self.first) && complete(self.data, f);
        }
        let better = |p| self.same(p).is_some_and(|f| self.followed(&f));
        self.followed(f) || self.synced && !(f.start + 1..end).any(better)
    }
}

impl Iterator for Frames<'_> {
    type Item = Frame;

    fn next(&mut self) -> Option<Frame> {
        while self.pos < self.data.len() {
            if let Some(f) = self.same(self.pos).filter(|f| self.accept(f)) {
                self.pos = f.start + f.len;
                self.rate = Some(f.rate);
                self.synced = true;
                return Some(f);
            }
            self.synced = false;
            self.pos += 1;
        }
        None
    }
}

/// Most samples taken from one sound (46 minutes at 48 kHz): MP3 can be a hundredth of
/// the size of what it decodes to, so a file's size is no limit for it.
pub const MAX_SAMPLES: usize = 1 << 27;

/// Sample rate, and samples per channel of all frames up to [`MAX_SAMPLES`]. `None` without
/// a frame.
pub fn length(data: &[u8]) -> Option<(u32, usize)> {
    let mut it = frames(data);
    let first = it.next()?;
    let n = it.fold(u64::from(first.samples), |n, f| n + u64::from(f.samples));
    Some((first.rate, n.min(MAX_SAMPLES as u64) as usize))
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    /// A silent frame: MPEG-2, 22050 Hz, 32 kbit/s, mono.
    fn silent() -> Vec<u8> {
        let mut f = vec![0xFF, 0xF3, 0x40, 0xC0];
        f.resize(104, 0);
        f
    }

    #[test]
    fn headers() {
        let f = header(&silent(), 0).unwrap();
        assert_eq!((f.len, f.rate, f.channels, f.samples), (104, 22050, 1, 576));
        // MPEG-1, 128 kbit/s, 44.1 kHz, padded, joint stereo.
        let f = header(&[0xFF, 0xFB, 0x92, 0x40], 0).unwrap();
        assert_eq!(
            (f.len, f.rate, f.channels, f.samples),
            (418, 44100, 2, 1152)
        );
        // MPEG-2.5, 8 kbit/s, 8 kHz.
        let f = header(&[0xFF, 0xE3, 0x18, 0xC0], 0).unwrap();
        assert_eq!((f.len, f.rate, f.samples), (72, 8000, 576));
        for bad in [
            [0xFF, 0xF3, 0x00, 0xC0], // free format
            [0xFF, 0xF3, 0xF0, 0xC0], // bit rate 15
            [0xFF, 0xF3, 0x4C, 0xC0], // sample rate 3
            [0xFF, 0xEB, 0x40, 0xC0], // reserved version
            [0xFF, 0xF5, 0x40, 0xC0], // Layer II
            [0xFE, 0xF3, 0x40, 0xC0],
        ] {
            assert_eq!(header(&bad, 0), None, "{bad:x?}");
        }
    }

    #[test]
    fn junk_and_tags_are_skipped() {
        let f = silent();
        assert_eq!(length(&f), Some((22050, 576)));
        assert_eq!(length(&f.repeat(5)), Some((22050, 5 * 576)));
        // An ID3v2 tag holding what looks like two frames of another rate.
        let mut d = b"ID3\x03\0\0\0\0\x01\x50".to_vec();
        d.extend([0xFF, 0xF3, 0x44, 0xC0].repeat(52));
        assert_eq!(d.len(), 10 + 208);
        d.extend(f.repeat(3));
        d.extend(b"TAG");
        d.resize(d.len() + 125, b' ');
        assert_eq!(length(&d), Some((22050, 3 * 576)));
        // Junk before, between (what looks like a frame) and after.
        let mut d = vec![0xFF; 7];
        d.extend(f.repeat(2));
        d.extend([0xFF, 0xF3, 0x10, 0xC0, 9, 9, 9]);
        d.extend(f.repeat(2));
        d.extend([9; 50]);
        assert_eq!(
            frames(&d).map(|f| f.start).collect::<Vec<_>>(),
            [7, 111, 222, 326]
        );
        assert_eq!(length(b""), None);
        assert_eq!(length(&[0xFF; 1000]), None);
    }

    #[test]
    fn a_cut_last_frame_counts_if_its_sound_is_there() {
        let f = silent();
        let count = |d: &[u8]| frames(d).count();
        let two = f.repeat(2);
        // Only padding missing; then part of the side information too.
        assert_eq!(count(&two[..104 + 13]), 2);
        assert_eq!(count(&two[..104 + 12]), 1);
        assert_eq!(count(&two[..104 + 2]), 1);
        // It has 80 bits of sound: 10 bytes after the 13 of header and side information.
        let mut d = two;
        let len = 80u16 << 3; // 12 bits after the first 9
        d[104 + 5..104 + 7].copy_from_slice(&len.to_be_bytes());
        assert_eq!(count(&d[..104 + 22]), 1);
        assert_eq!(count(&d[..104 + 23]), 2);
        // 4 of those bytes in the frame before.
        d[104 + 4] = 4;
        assert_eq!(count(&d[..104 + 18]), 1);
        assert_eq!(count(&d[..104 + 19]), 2);
        // The only frame, at the start or after a tag, but not after junk.
        assert_eq!(count(&f[..100]), 1);
        assert_eq!(count(&f[..12]), 0);
        assert_eq!(count(&[b"ID3\x03\0\0\0\0\0\x01*", &f[..100]].concat()), 1);
        assert_eq!(count(&[b"*", &f[..100]].concat()), 0);
    }

    proptest! {
        #[test]
        fn frames_are_in_bounds_and_in_order(
            d in proptest::collection::vec(
                prop_oneof![Just(0xFFu8), Just(0xF3), Just(0x10), any::<u8>()], 0..600),
        ) {
            let mut end = 0;
            for f in frames(&d) {
                prop_assert!(f.start >= end && f.start + 4 <= d.len() && f.len > 4);
                end = f.start + f.len;
            }
        }
    }
}
