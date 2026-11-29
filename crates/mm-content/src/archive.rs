//! Reading content from a zip archive (feature `zip`): pure Rust, deflate through
//! `miniz_oxide`, so it works on every target including the web.
//!
//! [`ZipFiles`] hands the wanted entries out one at a time, so a caller without threads
//! (a browser tab) can spread the inflating over several frames.

use std::io::{Cursor, Read};

use mm_core::{Error, Result};

/// Largest total of uncompressed bytes taken from one archive (2 GiB; the original
/// content is about 80 MB).
pub const MAX_TOTAL_BYTES: u64 = 2 << 30;

/// The entries of a zip archive that a filter wants, read one at a time.
pub struct ZipFiles {
    archive: zip::ZipArchive<Cursor<Vec<u8>>>,
    /// Indexes, names and declared sizes of the wanted entries, in archive order.
    wanted: Vec<(usize, String, u64)>,
    next: usize,
    taken: u64,
}

impl ZipFiles {
    /// Open an archive, keeping the files whose path `want` accepts (directories and
    /// paths leaving the archive, `..`, are skipped).
    pub fn new(bytes: Vec<u8>, want: impl Fn(&str) -> bool) -> Result<ZipFiles> {
        let mut archive = zip::ZipArchive::new(Cursor::new(bytes))
            .map_err(|e| Error::invalid(format!("not a zip archive: {e}")))?;
        let mut wanted = Vec::new();
        for i in 0..archive.len() {
            let f = archive
                .by_index_raw(i)
                .map_err(|e| Error::invalid(format!("zip entry {i}: {e}")))?;
            let name = f.name().map_or_else(
                |_| String::from_utf8_lossy(f.name_raw()).into_owned(),
                |n| n.into_owned(),
            );
            if f.is_dir() || crate::memory::components(&name).is_none() || !want(&name) {
                continue;
            }
            wanted.push((i, name, f.size()));
        }
        Ok(ZipFiles {
            archive,
            wanted,
            next: 0,
            taken: 0,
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
        self.wanted.iter().map(|w| w.2).sum()
    }

    /// Read and inflate every remaining file.
    pub fn read_all(mut self) -> Result<Vec<(String, Vec<u8>)>> {
        let mut out = Vec::with_capacity(self.len());
        while let Some(f) = self.next_file() {
            out.push(f?);
        }
        Ok(out)
    }

    /// Read and inflate the next wanted file: `(path in the archive, bytes)`.
    pub fn next_file(&mut self) -> Option<Result<(String, Vec<u8>)>> {
        let (i, name, size) = self.wanted.get(self.next)?.clone();
        self.next += 1;
        Some(self.read(i, name, size))
    }

    fn read(&mut self, i: usize, name: String, size: u64) -> Result<(String, Vec<u8>)> {
        let left = MAX_TOTAL_BYTES.saturating_sub(self.taken);
        let mut f = self
            .archive
            .by_index(i)
            .map_err(|e| Error::invalid(format!("{name}: {e}")))?;
        if size > left {
            return Err(Error::too_large(format!(
                "{name}: the archive holds more than {} MB",
                MAX_TOTAL_BYTES >> 20
            )));
        }
        // The declared size is only a hint; never read past the limit whatever it says.
        let mut bytes = Vec::with_capacity(size.min(left) as usize);
        (&mut f)
            .take(left + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| Error::invalid(format!("{name}: {e}")))?;
        if bytes.len() as u64 > left {
            return Err(Error::too_large(format!("{name}: larger than declared")));
        }
        self.taken += bytes.len() as u64;
        Ok((name, bytes))
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    fn zip_of(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let opt = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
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

    #[test]
    fn reads_wanted_entries() {
        let big = vec![7u8; 100_000];
        let z = zip_of(&[
            ("content/", b""),
            ("content/tmpls.3cn", &big),
            ("content/a.avi", b"video"),
            ("content/actor.3th", b"th"),
        ]);
        let mut files = ZipFiles::new(z, crate::memory::is_content_file).unwrap();
        assert_eq!((files.len(), files.total_bytes()), (2, 100_002));
        let first = files.next_file().unwrap().unwrap();
        assert_eq!(first.0, "content/tmpls.3cn");
        assert_eq!(first.1, big);
        assert_eq!(files.done(), 1);
        let rest = files.read_all().unwrap();
        assert_eq!(rest, [("content/actor.3th".to_string(), b"th".to_vec())]);
        assert!(ZipFiles::new(b"not a zip".to_vec(), |_| true).is_err());
    }
}
