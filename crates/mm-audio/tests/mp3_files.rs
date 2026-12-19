//! `.mp3` files for the sound import. The fixtures are a 441 Hz tone at half scale between
//! two silences, encoded with LAME: MPEG-2 mono with its gapless information and ID3v1 and
//! v2 tags; MPEG-1 stereo (only the left) at a variable bit rate; without any information;
//! and in free format.

use mm_audio::mp3::Mp3File;
use mm_audio::wave::{Pcm, decode};

const GAPLESS: &[u8] = include_bytes!("fixtures/id3-gapless.mp3");
const VBR: &[u8] = include_bytes!("fixtures/vbr-stereo.mp3");
const PLAIN: &[u8] = include_bytes!("fixtures/plain.mp3");
const FREE: &[u8] = include_bytes!("fixtures/free.mp3");

fn open(d: &[u8]) -> Pcm {
    let m = Mp3File::parse(d).unwrap().unwrap();
    let p = m.decode().unwrap();
    assert_eq!(m.length(), (p.rate, p.samples.len() as u64));
    p
}

fn error(d: &[u8]) -> &'static str {
    Mp3File::parse(d).unwrap().unwrap_err()
}

/// The sound between the tags of `GAPLESS`.
fn bare() -> &'static [u8] {
    &GAPLESS[GAPLESS_TAG..GAPLESS.len() - 128]
}
const GAPLESS_TAG: usize = 237;

fn id3(len: usize, fill: u8) -> Vec<u8> {
    let mut t = b"ID3\x04\0\0".to_vec();
    t.extend([21, 14, 7, 0].map(|s| (len >> s & 0x7F) as u8));
    t.resize(10 + len, fill);
    t
}

/// The lengths, and samples, are those of ffmpeg's decoder; the first two are exactly as
/// long as what was encoded, and the tone begins where it did (samples 2000 and 4000).
#[test]
fn lengths_and_alignment_are_ffmpegs() {
    let onset = |p: &Pcm, v| p.samples.iter().position(|s| s.abs() > v).unwrap();
    for (file, rate, len, start, scale, want) in [
        (
            GAPLESS,
            22050,
            9000,
            2002,
            1.0,
            [(3785, -0.4517), (5070, 0.2791), (6355, 0.2795), (7640, 0.0)],
        ),
        // Mixed down: half of the left channel.
        (
            VBR,
            44100,
            18000,
            4004,
            0.5,
            [
                (5071, -0.4778),
                (7642, 0.2414),
                (10213, 0.3682),
                (12784, -0.4208),
            ],
        ),
        // As the encoder made it: 1105 samples late, and 18 whole frames.
        (
            PLAIN,
            22050,
            18 * 576,
            3107,
            1.0,
            [
                (3981, -0.0595),
                (5462, 0.3659),
                (6943, -0.474),
                (8424, 0.0007),
            ],
        ),
    ] {
        let p = open(file);
        assert_eq!((p.rate, p.samples.len()), (rate, len));
        assert_eq!(onset(&p, 0.1 * scale), start);
        for (i, v) in want {
            let got = p.samples[i] / scale;
            assert!((got - v).abs() < 2e-4, "{i}: {got} {v}");
        }
    }
}

/// In a WAVE in a movie, the same data plays whole: nothing about it changes.
#[test]
fn waves_keep_the_information_frame_and_the_delay() {
    let mut w = b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0\x55\0\x01\0\x22\x56\0\0\x40\x1f\0\0\x01\0\0\0data"
        .to_vec();
    w.extend((bare().len() as u32).to_le_bytes());
    w.extend(bare());
    let whole = decode(&w).unwrap().samples;
    let p = open(bare()).samples;
    assert_eq!(whole.len(), 576 * 19);
    assert_eq!(whole[576 + 1105..][..p.len()], p);
    assert!(Mp3File::parse(&w).is_none());
}

#[test]
fn tags_are_not_sound() {
    let want = open(GAPLESS);
    let same = |d: &[u8]| assert_eq!(open(d), want);
    same(bare());
    // A large picture, of what looks like frames; two tags; zeros before the first frame.
    same(&[&id3(3 << 20, 0)[..], bare()].concat());
    let mut art = id3(104 * 50, 0);
    for f in art[10..].chunks_mut(104) {
        f[..4].copy_from_slice(&[0xFF, 0xF3, 0x40, 0xC0]);
    }
    same(&[&art[..], &id3(50, 9), &[0; 700], bare()].concat());
    // A tag with a footer (bit 4 of the flags).
    let mut t = id3(20, 7);
    t[5] = 0x10;
    t.extend(b"3DI\x04\0\x10\0\0\0\x14");
    same(&[&t[..], bare()].concat());
    same(&[bare(), &t].concat());
    // At the end: APE (with a header), Lyrics3 of both versions, ID3v1.
    let frames = [0xFF, 0xF3, 0x40, 0xC0].repeat(30);
    let ape = |flags: u32| {
        let mut h = b"APETAGEX\xd0\x07\0\0".to_vec();
        h.extend((frames.len() as u32 + 32).to_le_bytes());
        h.extend(1u32.to_le_bytes());
        h.extend(flags.to_le_bytes());
        h.extend([0; 8]);
        h
    };
    let ape = [&ape(0xA000_0000)[..], &frames, &ape(0x8000_0000)].concat();
    let v1 = &GAPLESS[GAPLESS.len() - 128..];
    let lyrics2 = [b"LYRICSBEGIN", &frames[..], b"000131LYRICS200"].concat();
    let lyrics1 = [b"LYRICSBEGIN", &frames[..], b"LYRICSEND"].concat();
    for end in [&ape[..], &lyrics2, &lyrics1] {
        same(&[bare(), end].concat());
        same(&[bare(), end, v1].concat());
        same(&[bare(), end, &ape, v1].concat());
    }
    same(&[&ape[..], bare()].concat());
    // Sizes past the file are no reason to lose the sound.
    same(&[bare(), b"999999LYRICS200"].concat());
}

#[test]
fn the_end_is_trimmed_only_if_it_is_there() {
    let cut = &bare()[..208 * 10];
    // Nine frames after the information, without the delay.
    assert_eq!(open(cut).samples.len(), 9 * 576 - 1105);
    // Other encoders' information says nothing about the delay.
    let mut d = bare().to_vec();
    let at = d.windows(4).position(|w| w == b"LAME").unwrap();
    d[at..at + 4].copy_from_slice(b"Some");
    assert_eq!(open(&d).samples.len(), 18 * 576);
    // Nor does a field left at zero, where ffmpeg cuts off 529 samples of sound.
    let mut d = bare().to_vec();
    d[at + 21..at + 24].fill(0);
    assert_eq!(open(&d).samples.len(), 18 * 576);
    // A delay alone, or a padding, is meant.
    d[at + 21] = 0x24;
    assert_eq!(open(&d).samples.len(), 18 * 576 - 1105);
    d[at + 21..at + 24].copy_from_slice(&[0, 4, 0]);
    assert_eq!(open(&d).samples.len(), 18 * 576 - 1024);
    // Fraunhofer's: 36 bytes into the first frame.
    let mut d = bare().to_vec();
    d[4..208].fill(0);
    d[36..40].copy_from_slice(b"VBRI");
    assert_eq!(open(&d).samples.len(), 18 * 576);
    // More trimmed than there is: not believed.
    let one = &bare()[..208 * 2];
    assert_eq!(open(one).samples.len(), 576);
}

#[test]
fn junk_is_skipped_but_other_files_are_not_mp3() {
    // A piece of a stream: the rest of a frame first.
    let p = open(&PLAIN[50..]);
    assert_eq!(p.samples.len(), 17 * 576);
    // The same inside another kind of file.
    let mut zip = b"PK\x03\x04".to_vec();
    zip.extend([1; 40]);
    zip.extend(PLAIN);
    assert!(Mp3File::parse(&zip).is_none());
    let mut mp4 = b"\0\0\0\x20ftypisom".to_vec();
    mp4.extend([1; 40]);
    mp4.extend(PLAIN);
    assert!(Mp3File::parse(&mp4).is_none());
    // An archive that stores it as it is: `ar`, cpio, and tar without a magic number.
    let mut ar = b"!<arch>\nsong.mp3/       0           0     0     100644  1884      `\n".to_vec();
    assert_eq!(ar.len(), 68);
    ar.extend(PLAIN);
    assert!(Mp3File::parse(&ar).is_none());
    let cpio = [&b"070701"[..], &[b'0'; 104], b"song.mp3\0\0", PLAIN].concat();
    assert!(Mp3File::parse(&cpio).is_none());
    let mut tar = b"song.mp3".to_vec();
    tar.resize(512, 0);
    tar[148..156].fill(b' ');
    let sum: u32 = tar.iter().map(|&b| u32::from(b)).sum();
    tar[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
    tar.extend(PLAIN);
    assert!(Mp3File::parse(&tar).is_none());
    tar[0] = b't';
    assert_eq!(open(&tar).samples.len(), 18 * 576);
    // Up to the longest junk there can be.
    for (n, found) in [(1, true), (1441, true), (1442, false)] {
        let d = [&vec![1; n][..], PLAIN].concat();
        assert_eq!(Mp3File::parse(&d).is_some(), found, "{n}");
    }
    let far = [&[1; 5000], PLAIN].concat();
    assert!(Mp3File::parse(&far).is_none());
    // Two frames in other data, and headers alone.
    let two = [&PLAIN[..208], &[1; 500]].concat();
    assert!(Mp3File::parse(&two).is_none());
    for d in [
        &b""[..],
        &[0; 4000],
        &[0xFF; 4000],
        b"some text",
        &[0xFF, 0xF3, 0x40, 0xC0],
    ] {
        assert!(Mp3File::parse(d).is_none());
    }
    // No such run in 4 MB of noise, at any offset it could begin at.
    let mut x = 1u64;
    let noise: Vec<u8> = (0..4 << 20)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x as u8
        })
        .collect();
    assert!(noise.chunks(4096).all(|d| Mp3File::parse(d).is_none()));
}

#[test]
fn what_is_wrong_is_said() {
    assert!(error(FREE).contains("free-format"));
    assert!(error(&[&id3(5, 1)[..], FREE].concat()).contains("free-format"));
    assert!(error(&id3(500, 1)).contains("damaged"));
    assert!(error(&id3(500, 1)[..300]).contains("damaged"));
    assert!(error(&[&id3(5, 1)[..], b"fLaC", &[7; 900]].concat()).contains("damaged"));
    assert!(error(&bare()[..208]).contains("no sound"));
    // Frames without sound in them that can be decoded.
    let mut d = PLAIN.to_vec();
    for f in d.chunks_mut(104) {
        let n = f.len();
        f[4.min(n)..].fill(0xFF);
    }
    let e = Mp3File::parse(&d).unwrap().unwrap().decode().unwrap_err();
    assert!(e.contains("damaged"), "{e}");
}
