//! Reading content from a zip archive (feature `zip`): pure Rust, deflate through
//! `miniz_oxide`, so it works on every target including the web.
//!
//! [`ZipFiles`] hands the wanted entries out one at a time, and inflates each in steps of
//! a bounded size ([`ZipFiles::step`]), so a caller without threads (a browser tab) can
//! spread the work over many frames. Every size is checked against [`Limits`] before
//! anything is allocated for it, and again while inflating (declared sizes are only
//! hints): zip bombs, archives of a hundred thousand tiny files and paths nested
//! thousands of folders deep end in an error, not in an exhausted tab.

use std::io::Cursor;
use std::sync::Arc;

use miniz_oxide::inflate::stream::{InflateState, inflate};
use miniz_oxide::{DataFormat, MZFlush, MZStatus};
use mm_core::{Error, Result};

/// What one archive may hold. [`Limits::default`] is sized for the target: a browser tab
/// (wasm32) gets far less than a desktop process.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Largest archive accepted (compressed bytes).
    pub archive_bytes: u64,
    /// Most entries in the archive's directory (wanted or not).
    pub entries: usize,
    /// Largest total of uncompressed bytes taken from the wanted entries.
    pub total_bytes: u64,
    /// Largest uncompressed size of one wanted entry.
    pub entry_bytes: u64,
}

/// [`Limits::default`] on wasm32: what a browser tab can hold next to the app (the
/// original content is about 80 MB).
pub const WASM_LIMITS: Limits = Limits {
    archive_bytes: 512 << 20,
    entries: 20_000,
    total_bytes: 512 << 20,
    entry_bytes: 256 << 20,
};

/// [`Limits::default`] elsewhere.
pub const NATIVE_LIMITS: Limits = Limits {
    archive_bytes: 4 << 30,
    entries: 20_000,
    total_bytes: 2 << 30,
    entry_bytes: 1 << 30,
};

impl Default for Limits {
    fn default() -> Self {
        if cfg!(target_arch = "wasm32") {
            WASM_LIMITS
        } else {
            NATIVE_LIMITS
        }
    }
}

/// Uncompressed bytes inflated per [`ZipFiles::step`] by [`ZipFiles::next_file`] and
/// [`ZipFiles::read_all`]; callers that yield between steps pick their own.
pub const STEP_BYTES: usize = 4 << 20;

/// First allocation for an entry's bytes, however large it claims to be (it grows, with
/// `try_reserve`, as the data really arrives).
const INITIAL_CAPACITY: u64 = 1 << 20;

/// The archive's bytes, shared by the zip reader and the inflater (no copy).
#[derive(Clone)]
struct Shared(Arc<Vec<u8>>);

impl AsRef<[u8]> for Shared {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

/// A wanted entry.
#[derive(Clone)]
struct Wanted {
    name: String,
    /// Where its compressed data is in the archive.
    data: std::ops::Range<usize>,
    deflated: bool,
    size: u64,
    crc32: u32,
}

/// The entry being inflated.
struct Current {
    entry: Wanted,
    /// Compressed bytes consumed.
    read: usize,
    out: Vec<u8>,
    state: Option<Box<InflateState>>,
}

/// What a [`ZipFiles::step`] did.
pub enum Step {
    /// Inflated part of an entry; call again.
    Partial,
    /// An entry is complete: `(path in the archive, bytes)`.
    File(String, Vec<u8>),
}

/// An entry as [`ZipFiles::with_filter`]'s filter sees it.
#[derive(Clone, Copy, Debug)]
pub struct Entry<'a> {
    /// Its path in the archive, as stored.
    pub name: &'a str,
    /// Its declared uncompressed size (checked again while inflating).
    pub size: u64,
    /// The path leaves the archive (a `..` part): it is skipped.
    pub leaves_archive: bool,
}

/// The entries of a zip archive that a filter wants, read one at a time.
pub struct ZipFiles {
    bytes: Shared,
    limits: Limits,
    /// The wanted entries, in archive order.
    wanted: Vec<Wanted>,
    next: usize,
    current: Option<Current>,
    /// Uncompressed bytes produced so far, entries that failed included: what the
    /// archive's total limit is charged with.
    inflated: u64,
}

impl ZipFiles {
    /// Open an archive, keeping the files whose path `want` accepts (directories and
    /// paths leaving the archive, `..`, are skipped), with the target's [`Limits`].
    pub fn new(bytes: Vec<u8>, want: impl Fn(&str) -> bool) -> Result<ZipFiles> {
        Self::with_limits(bytes, want, Limits::default())
    }

    /// [`new`](Self::new) with explicit limits.
    pub fn with_limits(
        bytes: Vec<u8>,
        want: impl Fn(&str) -> bool,
        limits: Limits,
    ) -> Result<ZipFiles> {
        Self::with_filter(bytes, |e| !e.leaves_archive && want(e.name), limits)
    }

    /// [`with_limits`](Self::with_limits) with a filter that also sees each entry's
    /// declared size, so it can refuse an entry before anything is inflated, and is told
    /// of the entries whose path leaves the archive (a `..` part), which are skipped
    /// whatever it answers. Directories are not passed to it.
    pub fn with_filter(
        bytes: Vec<u8>,
        mut want: impl FnMut(&Entry) -> bool,
        limits: Limits,
    ) -> Result<ZipFiles> {
        if bytes.len() as u64 > limits.archive_bytes {
            return Err(Error::too_large(format!(
                "the archive is larger than {}",
                size(limits.archive_bytes)
            )));
        }
        // The entry count, from the end record, before the directory is parsed.
        if let Some(n) = declared_entries(&bytes)
            && n > limits.entries as u64
        {
            return Err(too_many(limits));
        }
        let bytes = Shared(Arc::new(bytes));
        let mut archive = zip::ZipArchive::new(Cursor::new(bytes.clone()))
            .map_err(|e| Error::invalid(format!("not a zip archive: {e}")))?;
        if archive.len() > limits.entries {
            return Err(too_many(limits));
        }
        let mut wanted = Vec::new();
        let mut declared = 0u64;
        for i in 0..archive.len() {
            let f = archive
                .by_index_raw(i)
                .map_err(|e| Error::invalid(format!("zip entry {i}: {e}")))?;
            let name = f.name().map_or_else(
                |_| String::from_utf8_lossy(f.name_raw()).into_owned(),
                |n| n.into_owned(),
            );
            if f.is_dir() {
                continue;
            }
            let leaves_archive = crate::memory::checked_components(&name)?.is_none();
            let entry = Entry {
                name: &name,
                size: f.size(),
                leaves_archive,
            };
            if !want(&entry) || leaves_archive {
                continue;
            }
            let deflated = match f.compression() {
                zip::CompressionMethod::Stored => false,
                zip::CompressionMethod::Deflated => true,
                m => {
                    return Err(Error::unsupported(format!(
                        "{name}: compressed with {m:?} (only stored and deflated entries are read)"
                    )));
                }
            };
            if f.encrypted() {
                return Err(Error::unsupported(format!("{name}: encrypted")));
            }
            if f.size() > limits.entry_bytes {
                return Err(too_big(&name, limits));
            }
            declared = declared.saturating_add(f.size());
            if declared > limits.total_bytes {
                return Err(too_much(limits));
            }
            let data = data_range(&bytes.0, f.header_start(), f.compressed_size())
                .ok_or_else(|| Error::invalid(format!("{name}: entry data outside the archive")))?;
            wanted.push(Wanted {
                name,
                data,
                deflated,
                size: f.size(),
                crc32: f.crc32(),
            });
        }
        Ok(ZipFiles {
            bytes,
            limits,
            wanted,
            next: 0,
            current: None,
            inflated: 0,
        })
    }

    /// How many wanted files there are.
    pub fn len(&self) -> usize {
        self.wanted.len()
    }

    /// Whether no file was wanted.
    pub fn is_empty(&self) -> bool {
        self.wanted.is_empty()
    }

    /// How many have been read.
    pub fn done(&self) -> usize {
        self.next
    }

    /// Total declared (uncompressed) size of the wanted files.
    pub fn total_bytes(&self) -> u64 {
        self.wanted.iter().map(|w| w.size).sum()
    }

    /// Uncompressed bytes produced so far.
    pub fn inflated_bytes(&self) -> u64 {
        self.inflated
    }

    /// Read and inflate every remaining file.
    pub fn read_all(mut self) -> Result<Vec<(String, Vec<u8>)>> {
        let mut out = Vec::new();
        while let Some(f) = self.next_file() {
            out.push(f?);
        }
        Ok(out)
    }

    /// Read and inflate the next wanted file: `(path in the archive, bytes)`.
    pub fn next_file(&mut self) -> Option<Result<(String, Vec<u8>)>> {
        loop {
            match self.step(STEP_BYTES)? {
                Ok(Step::Partial) => {}
                Ok(Step::File(name, bytes)) => return Some(Ok((name, bytes))),
                Err(e) => return Some(Err(e)),
            }
        }
    }

    /// Inflate up to about `budget` bytes of the current entry (starting the next one if
    /// none is current). `None` when every wanted file has been handed out.
    pub fn step(&mut self, budget: usize) -> Option<Result<Step>> {
        if self.current.is_none() {
            let entry = self.wanted.get(self.next)?.clone();
            self.next += 1;
            let left = self.limits.total_bytes.saturating_sub(self.inflated);
            let cap = entry.size.min(left).min(INITIAL_CAPACITY) as usize;
            let mut out = Vec::new();
            if let Err(e) = out.try_reserve_exact(cap) {
                return Some(Err(Error::too_large(format!("{}: {e}", entry.name))));
            }
            self.current = Some(Current {
                state: entry
                    .deflated
                    .then(|| InflateState::new_boxed(DataFormat::Raw)),
                entry,
                read: 0,
                out,
            });
        }
        let r = self.inflate_some(budget.max(1));
        match r {
            Ok(false) => Some(Ok(Step::Partial)),
            Ok(true) => {
                let cur = self.current.take()?;
                Some(self.finish(cur))
            }
            Err(e) => {
                self.current = None;
                Some(Err(e))
            }
        }
    }

    /// Inflate into the current entry; whether it is complete.
    fn inflate_some(&mut self, budget: usize) -> Result<bool> {
        let limits = self.limits;
        let Some(cur) = self.current.as_mut() else {
            return Ok(true);
        };
        // Everything inflated before this entry counts, entries that failed included
        // (a caller stepping past an error can't get a fresh budget that way).
        let before = self.inflated.saturating_sub(cur.out.len() as u64);
        let left_total = limits.total_bytes.saturating_sub(before);
        let input = &self.bytes.0[cur.entry.data.clone()];
        let name = &cur.entry.name;
        let declared = cur.entry.size;
        // Room left for this entry: its own limit, the archive's, and its declared size
        // (output past what the directory says is refused at once, not after inflating
        // up to the limits).
        let room = limits.entry_bytes.min(left_total).min(declared);
        let over = |len: usize| -> Option<Error> {
            (len as u64 > room).then(|| {
                if room == declared {
                    Error::invalid(format!(
                        "{name}: more than the {declared} bytes the archive says"
                    ))
                } else if room == left_total && left_total < limits.entry_bytes {
                    too_much(limits)
                } else {
                    too_big(name, limits)
                }
            })
        };
        let mut produced = 0usize;
        let mut chunk = [0u8; 64 << 10];
        loop {
            if produced >= budget {
                return Ok(false);
            }
            let space = chunk.len().min(budget - produced);
            let (consumed, written, done) = match cur.state.as_mut() {
                None => {
                    let n = (input.len() - cur.read).min(space);
                    chunk[..n].copy_from_slice(&input[cur.read..cur.read + n]);
                    (n, n, cur.read + n == input.len())
                }
                Some(state) => {
                    let r = inflate(
                        state,
                        &input[cur.read..],
                        &mut chunk[..space],
                        MZFlush::None,
                    );
                    let done = match r.status {
                        Ok(MZStatus::StreamEnd) => true,
                        Ok(_) if r.bytes_consumed == 0 && r.bytes_written == 0 => {
                            return Err(Error::invalid(format!("{name}: truncated data")));
                        }
                        Ok(_) => false,
                        // A full output buffer is not an error: go round again.
                        Err(miniz_oxide::MZError::Buf) if r.bytes_written > 0 => false,
                        Err(miniz_oxide::MZError::Buf) => {
                            return Err(Error::invalid(format!("{name}: truncated data")));
                        }
                        Err(e) => return Err(Error::invalid(format!("{name}: bad data ({e:?})"))),
                    };
                    (r.bytes_consumed, r.bytes_written, done)
                }
            };
            cur.read += consumed;
            if let Some(e) = over(cur.out.len() + written) {
                return Err(e);
            }
            if cur.out.capacity() - cur.out.len() < written {
                // Grow geometrically, but never past what the limits allow.
                let want = (cur.out.capacity().max(written) * 2).min(room as usize + 1);
                let extra = want.saturating_sub(cur.out.len()).max(written);
                cur.out
                    .try_reserve_exact(extra)
                    .map_err(|e| Error::too_large(format!("{name}: {e}")))?;
            }
            cur.out.extend_from_slice(&chunk[..written]);
            produced += written;
            self.inflated += written as u64;
            if done {
                return Ok(true);
            }
        }
    }

    fn finish(&mut self, cur: Current) -> Result<Step> {
        let Current { entry, out, .. } = cur;
        if out.len() as u64 != entry.size {
            return Err(Error::invalid(format!(
                "{}: {} bytes, but the archive says {}",
                entry.name,
                out.len(),
                entry.size
            )));
        }
        if crc32fast::hash(&out) != entry.crc32 {
            return Err(Error::invalid(format!("{}: bad checksum", entry.name)));
        }
        Ok(Step::File(entry.name, out))
    }
}

fn too_many(limits: Limits) -> Error {
    Error::too_large(format!(
        "the archive holds more than {} entries",
        limits.entries
    ))
}

fn too_much(limits: Limits) -> Error {
    Error::too_large(format!(
        "the archive's content files come to more than {}",
        size(limits.total_bytes)
    ))
}

fn too_big(name: &str, limits: Limits) -> Error {
    Error::too_large(format!("{name}: larger than {}", size(limits.entry_bytes)))
}

/// A limit for a message: `512 MB`, or bytes below 1 MB.
fn size(n: u64) -> String {
    if n >= 1 << 20 {
        format!("{} MB", n >> 20)
    } else {
        format!("{n} bytes")
    }
}

/// The byte range of an entry's compressed data, from its local header at `header` (a
/// 30-byte record, then its name and extra field).
fn data_range(bytes: &[u8], header: u64, compressed: u64) -> Option<std::ops::Range<usize>> {
    let h = usize::try_from(header).ok()?;
    let rec = bytes.get(h..h.checked_add(30)?)?;
    if rec[..4] != *b"PK\x03\x04" {
        return None;
    }
    let n = usize::from(u16::from_le_bytes([rec[26], rec[27]]));
    let m = usize::from(u16::from_le_bytes([rec[28], rec[29]]));
    let start = h.checked_add(30 + n + m)?;
    let end = start.checked_add(usize::try_from(compressed).ok()?)?;
    (end <= bytes.len()).then_some(start..end)
}

/// The number of entries an archive's end-of-central-directory record declares (`None`
/// when there is no such record, or it defers to a zip64 one).
fn declared_entries(bytes: &[u8]) -> Option<u64> {
    // The record is 22 bytes plus a comment of up to 65535.
    let from = bytes.len().saturating_sub(22 + 0xFFFF);
    let at = (from..=bytes.len().checked_sub(22)?)
        .rev()
        .find(|&i| bytes[i..i + 4] == *b"PK\x05\x06")?;
    let n = u16::from_le_bytes([bytes[at + 10], bytes[at + 11]]);
    (n != 0xFFFF).then_some(u64::from(n))
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    fn zip_with(files: &[(&str, &[u8])], method: zip::CompressionMethod) -> Vec<u8> {
        let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let opt = zip::write::SimpleFileOptions::default().compression_method(method);
        for (name, data) in files {
            if name.ends_with('/') {
                w.add_directory(*name, opt).unwrap();
            } else {
                w.start_file(*name, opt).unwrap();
                w.write_all(data).unwrap();
            }
        }
        w.finish().unwrap().into_inner()
    }

    fn zip_of(files: &[(&str, &[u8])]) -> Vec<u8> {
        zip_with(files, zip::CompressionMethod::Deflated)
    }

    const SMALL: Limits = Limits {
        archive_bytes: 1 << 20,
        entries: 10,
        total_bytes: 300_000,
        entry_bytes: 200_000,
    };

    #[test]
    fn reads_wanted_entries() {
        let big: Vec<u8> = (0..100_000u32).map(|i| (i * 7 % 251) as u8).collect();
        for method in [
            zip::CompressionMethod::Deflated,
            zip::CompressionMethod::Stored,
        ] {
            let z = zip_with(
                &[
                    ("content/", b""),
                    ("content/tmpls.3cn", &big),
                    ("content/a.avi", b"video"),
                    ("content/actor.3th", b"th"),
                    ("content/empty.3cn", b""),
                ],
                method,
            );
            let mut files = ZipFiles::new(z, crate::memory::is_content_file).unwrap();
            assert_eq!((files.len(), files.total_bytes()), (3, 100_002));
            let first = files.next_file().unwrap().unwrap();
            assert_eq!(first.0, "content/tmpls.3cn");
            assert_eq!(first.1, big);
            assert_eq!(files.done(), 1);
            let rest = files.read_all().unwrap();
            assert_eq!(
                rest,
                [
                    ("content/actor.3th".to_string(), b"th".to_vec()),
                    ("content/empty.3cn".to_string(), Vec::new())
                ]
            );
        }
        assert!(ZipFiles::new(b"not a zip".to_vec(), |_| true).is_err());
    }

    #[test]
    fn inflates_in_steps() {
        let big = vec![3u8; 1_000_000];
        let z = zip_of(&[("a.3cn", &big), ("b.3cn", b"b")]);
        let mut files = ZipFiles::new(z, |_| true).unwrap();
        let mut partial = 0;
        let mut got = Vec::new();
        while let Some(s) = files.step(100_000) {
            match s.unwrap() {
                Step::Partial => partial += 1,
                Step::File(n, b) => got.push((n, b.len())),
            }
        }
        assert!(partial >= 9, "{partial} partial steps");
        assert_eq!(got, [("a.3cn".into(), 1_000_000), ("b.3cn".into(), 1)]);
        assert_eq!(files.inflated_bytes(), 1_000_001);
    }

    #[test]
    fn limits() {
        let ok = vec![0u8; 160_000];
        let z = zip_of(&[("a.3cn", &ok), ("b.3cn", &ok)]);
        let e = ZipFiles::with_limits(z.clone(), |_| true, SMALL)
            .err()
            .unwrap();
        assert!(e.to_string().contains("more than 300000 bytes"), "{e}");
        assert!(ZipFiles::with_limits(z.clone(), |n| n == "a.3cn", SMALL).is_ok());
        let big = Limits {
            archive_bytes: 1000,
            ..SMALL
        };
        assert!(ZipFiles::with_limits(z, |_| true, big).is_err());
        let one = vec![0u8; 250_000];
        let z = zip_of(&[("a.3cn", &one)]);
        assert!(ZipFiles::with_limits(z, |_| true, SMALL).is_err());
        let names: Vec<String> = (0..11).map(|i| format!("{i}.avi")).collect();
        let files: Vec<(&str, &[u8])> = names.iter().map(|n| (n.as_str(), &b""[..])).collect();
        let e = ZipFiles::with_limits(zip_of(&files), |_| false, SMALL)
            .err()
            .unwrap();
        assert!(e.to_string().contains("more than 10 entries"), "{e}");
    }

    /// Patch the declared uncompressed size of every entry (local and central headers).
    fn lie_about_sizes(mut z: Vec<u8>, size: u32) -> Vec<u8> {
        let mut i = 0;
        while i + 4 <= z.len() {
            let off = match &z[i..i + 4] {
                b"PK\x03\x04" => 22,
                b"PK\x01\x02" => 24,
                _ => {
                    i += 1;
                    continue;
                }
            };
            z[i + off..i + off + 4].copy_from_slice(&size.to_le_bytes());
            i += 4;
        }
        z
    }

    /// Entries that fail count in [`ZipFiles::inflated_bytes`], which is what a
    /// caller reading several archives charges against one budget.
    #[test]
    fn failed_entries_are_counted() {
        let data = vec![0u8; 150_000];
        let mut z = zip_of(&[("a.3cn", &data), ("b.3cn", &data)]);
        // Every CRC wrong (central directory: offset 16).
        for i in 0..z.len().saturating_sub(4) {
            if &z[i..i + 4] == b"PK\x01\x02" {
                z[i + 16] ^= 0xFF;
            }
        }
        let mut files = ZipFiles::with_limits(z, |_| true, SMALL).unwrap();
        let mut errors = 0;
        while let Some(r) = files.next_file() {
            errors += usize::from(r.is_err());
        }
        assert_eq!(errors, 2);
        assert_eq!(files.inflated_bytes(), 300_000);
    }

    #[test]
    fn zip_bombs_stop_at_the_limit() {
        // 10 MB of zeros deflates to ~10 kB; the headers claim 100 bytes.
        let bomb = vec![0u8; 10_000_000];
        let z = lie_about_sizes(zip_of(&[("bomb.3cn", &bomb)]), 100);
        let mut files = ZipFiles::with_limits(z, |_| true, SMALL).unwrap();
        // Refused as soon as it passes the declared size, not at the limits.
        let e = files.next_file().unwrap().unwrap_err();
        assert!(
            e.to_string().contains("the 100 bytes the archive says"),
            "{e}"
        );
        assert!(files.inflated_bytes() <= 100);
        assert!(files.next_file().is_none());
        // Honest headers over the limit: refused from the directory.
        let z = zip_of(&[("bomb.3cn", &bomb)]);
        assert!(ZipFiles::with_limits(z, |_| true, SMALL).is_err());
        // Within the limits but lying: a size mismatch, not silently accepted.
        let z = lie_about_sizes(zip_of(&[("a.3cn", &[1u8; 1000])]), 10);
        let e = ZipFiles::with_limits(z, |_| true, SMALL)
            .unwrap()
            .read_all()
            .unwrap_err();
        assert!(e.to_string().contains("archive says"), "{e}");
    }

    #[test]
    fn many_entries_and_deep_paths_are_refused() {
        // 100k empty content files: refused from the end record, before parsing.
        let n = 100_000;
        let names: Vec<String> = (0..n).map(|i| format!("c/{i}.3cn")).collect();
        let files: Vec<(&str, &[u8])> = names.iter().map(|n| (n.as_str(), &b""[..])).collect();
        let z = zip_with(&files, zip::CompressionMethod::Stored);
        let e = ZipFiles::new(z, crate::memory::is_content_file)
            .err()
            .unwrap();
        assert!(e.to_string().contains("entries"), "{e}");
        // A path thousands of folders deep.
        let deep = format!("{}tmpls.3cn", "d/".repeat(5000));
        let e = ZipFiles::new(zip_of(&[(&deep, b"x")]), |_| true)
            .err()
            .unwrap();
        assert!(e.to_string().contains("deeper than"), "{e}");
    }

    #[test]
    fn corrupt_data_is_an_error() {
        let mut z = zip_of(&[("a.3cn", &vec![5u8; 50_000])]);
        // Flip bytes in the middle of the compressed data.
        let mid = 30 + 5 + 20;
        for b in &mut z[mid..mid + 8] {
            *b ^= 0x5a;
        }
        let r = ZipFiles::new(z, |_| true).and_then(ZipFiles::read_all);
        assert!(r.is_err());
    }
}
