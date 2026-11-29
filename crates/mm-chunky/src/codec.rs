//! The Kauai compression codecs: `KCDC` and `KCD2`.
//!
//! Sources: `kauai/SRC/CODEC.CPP` (the 8-byte header added by the codec
//! manager `CODM`), `kauai/SRC/CODKAUAI.CPP` (encoders and C decoders),
//! `kauai/SRC/CODKPRI.H` (constants) and `kauai/SRC/KCDC_386.C`,
//! `kauai/SRC/KCD2_386.C` (generators for the x86 decoders that shipped,
//! which are the authoritative description of the formats).
//!
//! A packed chunk is
//!
//! ```text
//! cfmt       u32 big endian   'KCDC' or 'KCD2'
//! cbDst      u32 big endian   decompressed size (>= 1)
//! stream     flags byte (0), LSB-first bit stream, >= 6 bytes of 0xFF
//! ```
//!
//! See `docs/formats/chunky.md` for a full description of the bit streams.
//!
//! The decoders here are bounds checked and never panic; they accept exactly
//! the streams the x86 decoders accept (including the ban on literal runs
//! reaching into the 0xFF tail), and require the output to be exactly the
//! advertised size, as `CODM::_FCode` does.

use mm_core::{ChunkTag, Error, Result};

/// Number of bytes in the codec header (`kcbCodecHeader`).
pub const HEADER_LEN: usize = 8;
/// Number of trailing 0xFF bytes required by both formats (`kcbTailKcdc`).
const TAIL: usize = 6;
/// Longest match / literal run (`kcbMaxLenKcdc`).
const MAX_LEN: usize = 4096;
/// Most one-bits allowed in a length prefix (`kcbitMaxLenKcdc`).
const MAX_LEN_BITS: u32 = 11;
/// Offset bases (`kdibMinKcdc0..4`).
const DIB_MIN: [usize; 5] = [0x01, 0x41, 0x0241, 0x1241, 0x10_1240];
/// Offset field widths (`kcbitKcdc0..3`).
const DIB_BITS: [u32; 4] = [6, 9, 12, 20];

/// Upper bound on the decompressed/compressed ratio of either format.
///
/// The densest token is a 6-bit-offset match of 4096 bytes, which costs
/// 31 bits in both formats, i.e. at most 4096 * 8 / 31 < 1058 output bytes
/// per input byte. Used to reject absurd sizes before allocating.
pub const MAX_RATIO: usize = 1058;

/// A Kauai compression format.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Format {
    /// `kcfmtKauai` (`'KCDC'`): one literal byte or one match per token.
    Kcdc,
    /// `kcfmtKauai2` (`'KCD2'`): length-first tokens with byte-aligned literal runs.
    Kcd2,
}

impl Format {
    /// The `cfmt` tag stored in the packed header.
    pub fn tag(self) -> ChunkTag {
        match self {
            Format::Kcdc => ChunkTag::new(b"KCDC"),
            Format::Kcd2 => ChunkTag::new(b"KCD2"),
        }
    }

    /// Look up a format from its `cfmt` tag.
    pub fn from_tag(tag: ChunkTag) -> Option<Self> {
        if tag == Format::Kcdc.tag() {
            Some(Format::Kcdc)
        } else if tag == Format::Kcd2.tag() {
            Some(Format::Kcd2)
        } else {
            None
        }
    }
}

impl std::fmt::Display for Format {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.tag().fmt(f)
    }
}

impl std::str::FromStr for Format {
    type Err = Error;
    fn from_str(s: &str) -> Result<Self> {
        match s.to_ascii_uppercase().as_str() {
            "KCDC" => Ok(Format::Kcdc),
            "KCD2" => Ok(Format::Kcd2),
            _ => Err(Error::invalid(format!(
                "unknown compression format {s:?} (expected KCDC or KCD2)"
            ))),
        }
    }
}

/// The parsed 8-byte header of a packed block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PackedHeader {
    /// The compression format (`None` if the tag is not one Kauai knows).
    pub format: Option<Format>,
    /// The raw `cfmt` tag.
    pub tag: ChunkTag,
    /// Size of the data after decompression.
    pub unpacked_len: u32,
}

/// Parse the header of a packed block.
pub fn parse_header(data: &[u8]) -> Result<PackedHeader> {
    if data.len() < HEADER_LEN {
        return Err(Error::invalid("packed data shorter than codec header"));
    }
    let tag = ChunkTag(u32::from_be_bytes([data[0], data[1], data[2], data[3]]));
    let unpacked_len = u32::from_be_bytes([data[4], data[5], data[6], data[7]]);
    Ok(PackedHeader {
        format: Format::from_tag(tag),
        tag,
        unpacked_len,
    })
}

/// Default ceiling on the decompressed size accepted by [`decompress`]
/// (256 MiB; the largest chunk in the original data is well under 1 MiB).
pub const DEFAULT_MAX_UNPACKED: usize = 1 << 28;

/// Decompress a packed block (header + stream), as `CODM::FDecompress` does.
/// Refuses blocks claiming more than [`DEFAULT_MAX_UNPACKED`] bytes.
pub fn decompress(data: &[u8]) -> Result<Vec<u8>> {
    decompress_with_limit(data, DEFAULT_MAX_UNPACKED)
}

/// [`decompress`] with an explicit ceiling on the decompressed size.
pub fn decompress_with_limit(data: &[u8], max_unpacked: usize) -> Result<Vec<u8>> {
    let h = parse_header(data)?;
    let format = h
        .format
        .ok_or_else(|| Error::unsupported(format!("compression format '{}'", h.tag)))?;
    let n = h.unpacked_len as usize;
    if n == 0 || h.unpacked_len > i32::MAX as u32 {
        return Err(Error::invalid(format!(
            "bad decompressed size {}",
            h.unpacked_len
        )));
    }
    if n > max_unpacked {
        return Err(Error::too_large(format!(
            "decompressed size {n} exceeds limit {max_unpacked}"
        )));
    }
    decode(format, &data[HEADER_LEN..], n)
}

/// Compress `src` and prepend the codec header, as `CODM::FCompress` does.
///
/// Returns `None` when the result would not be smaller than the input (Kauai
/// then stores the chunk uncompressed), or when `src` is empty.
pub fn compress(format: Format, src: &[u8]) -> Option<Vec<u8>> {
    if src.is_empty() || src.len() > i32::MAX as usize {
        return None;
    }
    let stream = encode(format, src);
    if stream.len() + HEADER_LEN >= src.len() {
        return None;
    }
    let mut out = Vec::with_capacity(HEADER_LEN + stream.len());
    out.extend_from_slice(&format.tag().0.to_be_bytes());
    out.extend_from_slice(&(src.len() as u32).to_be_bytes());
    out.extend_from_slice(&stream);
    Some(out)
}

// ---------------------------------------------------------------------------
// Decoding
// ---------------------------------------------------------------------------

struct BitReader<'a> {
    src: &'a [u8],
    /// Absolute bit position (bit 0 = LSB of byte 0).
    pos: usize,
}

impl BitReader<'_> {
    fn bit(&self, i: usize) -> Result<bool> {
        let p = self.pos + i;
        match self.src.get(p >> 3) {
            Some(b) => Ok(b >> (p & 7) & 1 != 0),
            None => Err(Error::invalid("compressed stream overrun")),
        }
    }

    /// Read `n` (<= 24) bits starting `i` bits past the current position.
    fn bits(&self, i: usize, n: u32) -> Result<usize> {
        let mut v = 0usize;
        for k in 0..n as usize {
            if self.bit(i + k)? {
                v |= 1 << k;
            }
        }
        Ok(v)
    }

    /// Count consecutive one bits (at most `MAX_LEN_BITS + 1`).
    fn ones(&self) -> Result<u32> {
        let mut k = 0;
        while k <= MAX_LEN_BITS && self.bit(k as usize)? {
            k += 1;
        }
        Ok(k)
    }

    /// Decode a log-encoded value whose `k` one bits have been counted.
    fn log_value(&mut self, k: u32) -> Result<usize> {
        let v = (1usize << k) + self.bits(k as usize + 1, k)?;
        self.pos += 2 * k as usize + 1;
        Ok(v)
    }

    /// Decode an offset whose leading `1` marker bit is at the current
    /// position. Returns `(offset, extra_len, is_terminator)`.
    fn offset(&mut self) -> Result<(usize, usize, bool)> {
        let (sel, extra) = if !self.bit(1)? {
            (0, 0)
        } else if !self.bit(2)? {
            (1, 0)
        } else if !self.bit(3)? {
            (2, 0)
        } else {
            (3, 1)
        };
        let prefix = if sel == 3 { 4 } else { sel + 2 };
        let raw = self.bits(prefix, DIB_BITS[sel])?;
        if sel == 3 && raw == (1 << DIB_BITS[3]) - 1 {
            return Ok((0, 0, true));
        }
        self.pos += prefix + DIB_BITS[sel] as usize;
        Ok((raw + DIB_MIN[sel], extra, false))
    }
}

fn check_stream(src: &[u8]) -> Result<()> {
    if src.len() <= TAIL + 1 {
        return Err(Error::invalid("compressed stream too short"));
    }
    if src[src.len() - TAIL..].iter().any(|&b| b != 0xFF) {
        return Err(Error::invalid("compressed stream lacks the 0xFF tail"));
    }
    if src[0] != 0 {
        return Err(Error::invalid(format!(
            "unknown codec flags byte {:#04x}",
            src[0]
        )));
    }
    Ok(())
}

fn copy_match(out: &mut Vec<u8>, limit: usize, dib: usize, cb: usize) -> Result<()> {
    if limit - out.len() < cb || dib > out.len() || dib == 0 {
        return Err(Error::invalid("compressed match out of range"));
    }
    let start = out.len() - dib;
    for i in 0..cb {
        let b = out[start + i];
        out.push(b);
    }
    Ok(())
}

/// Decode a raw stream (flags byte + bits + tail, without the codec header)
/// that must decompress to exactly `unpacked_len` bytes.
pub fn decode(format: Format, stream: &[u8], unpacked_len: usize) -> Result<Vec<u8>> {
    check_stream(stream)?;
    let cap = stream
        .len()
        .saturating_mul(MAX_RATIO)
        .saturating_add(MAX_LEN);
    if unpacked_len > cap {
        return Err(Error::invalid(format!(
            "decompressed size {unpacked_len} impossible for {} compressed bytes",
            stream.len()
        )));
    }
    // grow on demand: the advertised size is only trusted once data arrives
    let mut out = Vec::with_capacity(unpacked_len.min(1 << 20));
    match format {
        Format::Kcdc => decode_kcdc(stream, unpacked_len, &mut out)?,
        Format::Kcd2 => decode_kcd2(stream, unpacked_len, &mut out)?,
    }
    if out.len() != unpacked_len {
        return Err(Error::invalid(format!(
            "decompressed to {} bytes, expected {unpacked_len}",
            out.len()
        )));
    }
    Ok(out)
}

fn decode_kcdc(src: &[u8], limit: usize, out: &mut Vec<u8>) -> Result<()> {
    let mut r = BitReader { src, pos: 8 };
    loop {
        if !r.bit(0)? {
            if out.len() >= limit {
                return Err(Error::invalid("compressed literal overflows output"));
            }
            out.push(r.bits(1, 8)? as u8);
            r.pos += 9;
            continue;
        }
        let (dib, extra, done) = r.offset()?;
        if done {
            return Ok(());
        }
        let k = r.ones()?;
        if k > MAX_LEN_BITS {
            return Err(Error::invalid("compressed length prefix too long"));
        }
        let cb = 1 + extra + r.log_value(k)?;
        copy_match(out, limit, dib, cb)?;
    }
}

fn decode_kcd2(src: &[u8], limit: usize, out: &mut Vec<u8>) -> Result<()> {
    let lim_src = src.len() - TAIL;
    let mut r = BitReader { src, pos: 8 };
    loop {
        let k = r.ones()?;
        if k > MAX_LEN_BITS {
            return Ok(());
        }
        let mut cb = r.log_value(k)?;
        if !r.bit(0)? {
            // literal run of cb bytes
            r.pos += 1;
            if limit - out.len() < cb {
                return Err(Error::invalid("compressed literal run overflows output"));
            }
            let cur = r.pos >> 3;
            let p = r.pos & 7;
            // the x86 decoder refuses runs whose bytes reach into the tail
            if cur + cb > lim_src {
                return Err(Error::invalid("compressed literal run overruns stream"));
            }
            if p == 0 {
                out.extend_from_slice(&src[cur..cur + cb]);
            } else {
                // low (8-p) bits of the run's last byte share the current
                // byte; the other bytes follow aligned; then its high p bits.
                let low = (src[cur] >> p) as u16;
                out.extend_from_slice(&src[cur + 1..cur + cb]);
                let high = (src[cur + cb] & ((1u8 << p) - 1)) as u16;
                out.push((low | high << (8 - p)) as u8);
            }
            r.pos += 8 * cb;
        } else {
            let (dib, extra, _) = {
                // in KCD2 an all-ones 20-bit offset is not a terminator; it
                // decodes as a (necessarily out of range) offset.
                let sel_is_20 = r.bit(1)? && r.bit(2)? && r.bit(3)?;
                if sel_is_20 {
                    let raw = r.bits(4, DIB_BITS[3])?;
                    r.pos += 4 + DIB_BITS[3] as usize;
                    (raw + DIB_MIN[3], 1, false)
                } else {
                    r.offset()?
                }
            };
            cb += 1 + extra;
            copy_match(out, limit, dib, cb)?;
        }
    }
}

// ---------------------------------------------------------------------------
// Encoding
// ---------------------------------------------------------------------------

/// LSB-first bit writer (Kauai `BITA`).
struct BitWriter {
    out: Vec<u8>,
    acc: u64,
    nbits: u32,
}

impl BitWriter {
    fn new(cap: usize) -> Self {
        Self {
            out: Vec::with_capacity(cap),
            acc: 0,
            nbits: 0,
        }
    }

    fn write(&mut self, v: u32, n: u32) {
        debug_assert!(n <= 32);
        let v = if n == 32 {
            v as u64
        } else {
            (v as u64) & ((1u64 << n) - 1)
        };
        self.acc |= v << self.nbits;
        self.nbits += n;
        while self.nbits >= 8 {
            self.out.push(self.acc as u8);
            self.acc >>= 8;
            self.nbits -= 8;
        }
    }

    /// Bit position within the current byte.
    fn ibit(&self) -> u32 {
        self.nbits
    }

    /// `BITA::FWriteLogEncoded`: k ones, a zero, then the low k bits.
    fn write_log(&mut self, v: usize) {
        debug_assert!((1..MAX_LEN).contains(&v));
        let k = usize::BITS - 1 - v.leading_zeros();
        if k > 0 {
            self.write(u32::MAX, k);
        }
        self.write((v as u32) << 1, k + 1);
    }

    /// Write a match offset code (with its leading `1` marker bit).
    /// Returns true when the 20-bit form was used.
    fn write_offset(&mut self, dib: usize) -> bool {
        let (code, n, long) = if dib < DIB_MIN[1] {
            (
                (((dib - DIB_MIN[0]) as u32) << 2) | 0x1,
                2 + DIB_BITS[0],
                false,
            )
        } else if dib < DIB_MIN[2] {
            (
                (((dib - DIB_MIN[1]) as u32) << 3) | 0x3,
                3 + DIB_BITS[1],
                false,
            )
        } else if dib < DIB_MIN[3] {
            (
                (((dib - DIB_MIN[2]) as u32) << 4) | 0x7,
                4 + DIB_BITS[2],
                false,
            )
        } else {
            (
                (((dib - DIB_MIN[3]) as u32) << 4) | 0xF,
                4 + DIB_BITS[3],
                true,
            )
        };
        self.write(code, n);
        long
    }

    /// Pad the last byte with ones and append the 0xFF tail.
    fn finish(mut self) -> Vec<u8> {
        if self.nbits > 0 {
            let n = 8 - self.nbits;
            self.write(u32::MAX, n);
        }
        self.out.extend_from_slice(&[0xFF; TAIL]);
        self.out
    }
}

const NO_LINK: i64 = i64::MIN / 4;

/// Build Kauai's match-candidate links: for each position, the previous
/// position starting with the same two bytes.
fn build_links(src: &[u8]) -> Vec<i64> {
    let mut start = vec![NO_LINK; 0x10000];
    let mut next = vec![NO_LINK; src.len()];
    for i in 0..src.len().saturating_sub(1) {
        let key = (src[i] as usize) << 8 | src[i + 1] as usize;
        next[i] = start[key];
        start[key] = i as i64;
    }
    next
}

/// Find the match Kauai's greedy encoder would choose at `pos`.
/// Returns `(match_pos, length)`; length 1 means "emit a literal".
fn find_match(src: &[u8], links: &[i64], pos: usize, chain_limit: usize) -> (usize, usize) {
    let mut cb_match = 1usize;
    let mut ib_match = pos;
    let ib_min = pos as i64 - DIB_MIN[4] as i64;
    let mut test = links[pos];
    if test <= ib_min {
        return (ib_match, cb_match);
    }
    let cb_max = MAX_LEN.min(src.len() - pos);
    let target = &src[pos..pos + cb_max];
    let mut b_new = src[pos + 1];
    let mut b_last = src[pos];
    let mut steps = 0;
    while test > ib_min && steps < chain_limit {
        steps += 1;
        let t = test as usize;
        test = links[t];
        if src[t + cb_match] != b_new || src[t + cb_match - 1] != b_last {
            continue;
        }
        let cb_t = src[t..t + cb_max]
            .iter()
            .zip(target)
            .take_while(|(a, b)| a == b)
            .count();
        if cb_match >= cb_t {
            continue;
        }
        // a 20 bit offset must beat a shorter one by 2 bytes
        if pos - t < DIB_MIN[3] || cb_t - cb_match > 1 || pos - ib_match >= DIB_MIN[2] {
            cb_match = cb_t;
            ib_match = t;
            if cb_match == cb_max {
                break;
            }
            b_new = src[pos + cb_match];
            b_last = src[pos + cb_match - 1];
        }
    }
    (ib_match, cb_match)
}

/// Encode `src` into a raw stream (flags byte + bits + tail, no header).
///
/// The match search mirrors `KCDC::_FEncode` / `_FEncode2` (greedy, longest
/// match via 2-byte hash chains), so for ordinary data the output is
/// byte-for-byte what Kauai produces (verified on all 51,935 packed chunks
/// of the original 3DMM data). Like Kauai it searches candidate chains
/// exhaustively, which is quadratic on adversarial input; use
/// [`encode_with_chain_limit`] to bound the work.
pub fn encode(format: Format, src: &[u8]) -> Vec<u8> {
    encode_with_chain_limit(format, src, None)
}

/// [`encode`] with an explicit cap on match candidates examined per
/// position; `None` searches exhaustively exactly like Kauai (which can be
/// very slow on adversarial input).
pub fn encode_with_chain_limit(format: Format, src: &[u8], chain_limit: Option<usize>) -> Vec<u8> {
    let limit = chain_limit.unwrap_or(usize::MAX).max(1);
    let links = build_links(src);
    let mut w = BitWriter::new(src.len() / 2 + 16);
    w.write(0, 8); // flags byte
    match format {
        Format::Kcdc => encode_kcdc(src, &links, limit, &mut w),
        Format::Kcd2 => encode_kcd2(src, &links, limit, &mut w),
    }
    w.finish()
}

fn encode_kcdc(src: &[u8], links: &[i64], limit: usize, w: &mut BitWriter) {
    let mut pos = 0;
    while pos < src.len() {
        let (m, cb) = find_match(src, links, pos, limit);
        if cb == 1 {
            w.write((src[pos] as u32) << 1, 9);
        } else {
            let long = w.write_offset(pos - m);
            w.write_log(cb - 1 - long as usize);
        }
        pos += cb;
    }
}

/// Write a KCD2 literal run of `src[end - n..end]`.
fn kcd2_literal_run(src: &[u8], end: usize, n: usize, w: &mut BitWriter) {
    w.write_log(n);
    w.write(0, 1);
    let last = src[end - 1] as u32;
    let mut ibit = w.ibit();
    if ibit > 0 {
        w.write(last, 8 - ibit);
    } else {
        ibit = 8;
    }
    for &b in &src[end - n..end - 1] {
        w.write(b as u32, 8);
    }
    w.write(last >> (8 - ibit), ibit);
}

fn encode_kcd2(src: &[u8], links: &[i64], limit: usize, w: &mut BitWriter) {
    let mut pos = 0;
    let mut run = 0usize;
    while pos < src.len() {
        let (m, cb) = find_match(src, links, pos, limit);
        if cb == 1 {
            // Kauai never splits literal runs and so mis-encodes runs of
            // 4096+ bytes; we split them to stay within the length code.
            if run == MAX_LEN - 1 {
                kcd2_literal_run(src, pos, run, w);
                run = 0;
            }
            run += 1;
        } else {
            if run > 0 {
                kcd2_literal_run(src, pos, run, w);
                run = 0;
            }
            let dib = pos - m;
            let long = dib >= DIB_MIN[3];
            w.write_log(cb - 1 - long as usize);
            w.write_offset(dib);
        }
        pos += cb;
    }
    if run > 0 {
        kcd2_literal_run(src, pos, run, w);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roundtrip(data: &[u8]) {
        for f in [Format::Kcdc, Format::Kcd2] {
            let s = encode(f, data);
            let d = decode(f, &s, data.len()).unwrap_or_else(|e| panic!("{f}: {e}"));
            assert_eq!(d, data, "{f} roundtrip");
        }
    }

    #[test]
    fn doc_example_37_as() {
        // From the comment at the top of CODKAUAI.CPP.
        let data = [b'a'; 37];
        let s = encode(Format::Kcdc, &data);
        // 0 | 0x61 | 1 0 000000 | 11111 0 00011 then ones
        let mut w = BitWriter::new(0);
        w.write(0, 8);
        w.write(0x61 << 1, 9);
        w.write(0b01, 2);
        w.write(0, 6);
        w.write_log(35);
        assert_eq!(s, w.finish());
        assert_eq!(decode(Format::Kcdc, &s, 37).unwrap(), data);
    }

    #[test]
    fn doc_example_abaab() {
        let data = b"abaabaaabaaaab";
        roundtrip(data);
        assert_eq!(encode(Format::Kcdc, data).len(), 1 + 8 + 6);
    }

    #[test]
    fn roundtrips() {
        roundtrip(b"x");
        roundtrip(b"xy");
        roundtrip(&[0u8; 10000]);
        let mut v = Vec::new();
        let mut x = 12345u32;
        for _ in 0..100_000 {
            x = x.wrapping_mul(1_103_515_245).wrapping_add(12345);
            v.push((x >> 16) as u8 & 0x0f);
        }
        roundtrip(&v);
        // long incompressible literal runs (> 4095) for KCD2
        let mut r: Vec<u8> = Vec::new();
        for _ in 0..20_000 {
            x = x.wrapping_mul(1_103_515_245).wrapping_add(12345);
            r.push((x >> 23) as u8);
        }
        roundtrip(&r);
        // far matches (20 bit offsets)
        let mut far = r.clone();
        far.extend(vec![7u8; 5000]);
        far.extend_from_slice(&r[..3000]);
        roundtrip(&far);
    }

    #[test]
    fn header_roundtrip() {
        let data = vec![42u8; 1000];
        for f in [Format::Kcdc, Format::Kcd2] {
            let c = compress(f, &data).unwrap();
            assert_eq!(parse_header(&c).unwrap().format, Some(f));
            assert_eq!(decompress(&c).unwrap(), data);
        }
        assert!(compress(Format::Kcdc, b"abc").is_none());
    }

    #[test]
    fn rejects_garbage() {
        assert!(decompress(b"").is_err());
        assert!(decompress(b"KCDC\0\0\0\x05").is_err());
        assert!(decompress(b"XXXX\0\0\0\x05\0\xff\xff\xff\xff\xff\xff\xff").is_err());
        // size too large for the stream
        assert!(decompress(b"KCDC\x7f\0\0\0\0\xff\xff\xff\xff\xff\xff").is_err());
        // wrong size
        let mut c = compress(Format::Kcdc, &[1u8; 100]).unwrap();
        c[7] = 99;
        assert!(decompress(&c).is_err());
        // KCD2: match before any output
        let mut w = BitWriter::new(0);
        w.write(0, 8);
        w.write_log(1);
        w.write_offset(1);
        assert!(decode(Format::Kcd2, &w.finish(), 2).is_err());
    }
}
