//! The GUI apps' browser front: getting 3D Movie Maker's content and movies into memory.
//!
//! In a browser there is no content directory, so a [`Content`] (wasm32 only) offers three
//! ways to fill the library: download the original content that the site bundles ("Load
//! original content", kept in Cache Storage so a reload doesn't download it again), a `.zip`
//! of a content folder, or a folder picked with the browser's folder chooser. Movies found
//! in a zip or folder are listed, as are the site's sample movies.
//!
//! The site's data lives under `data/` next to the apps (`globalThis.MM_DATA_URL` overrides
//! it), one folder per data set with a `files.tsv` manifest: `content/`, `samples/`,
//! `soundfont/`. See `docs/web.md`.
//!
//! The parts below this line are plain logic and build everywhere (tested natively).

#![forbid(unsafe_code)]

#[cfg(target_arch = "wasm32")]
mod content;
#[cfg(target_arch = "wasm32")]
pub use content::{
    Content, MovieItem, MovieSrc, content_file_cached, data_url, fetch_content_file, fetch_data,
    fetch_soundfont,
};

use mm_content::memory::is_content_file;

/// One file of a data set's manifest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestFile {
    pub name: String,
    pub size: u64,
    /// SHA-256 of the file (lowercase hex), when the manifest gives it.
    pub sha256: Option<String>,
}

/// A data set's `files.tsv`: one `name<TAB>size<TAB>sha256` per line (the hash may be left
/// out; `#` comments and blank lines ignored). Downloads are checked against the size and
/// hash before they are used or cached.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    pub files: Vec<ManifestFile>,
    /// Identifies this version of the data set (a hash of the manifest's text, so of every
    /// file's size and SHA-256): the name of the cache its files are kept in ends with it.
    pub version: String,
}

impl Manifest {
    pub fn parse(text: &str) -> Result<Manifest, String> {
        let mut files = Vec::new();
        for (i, line) in text.lines().enumerate() {
            let line = line.trim_end_matches('\r');
            if line.trim().is_empty() || line.starts_with('#') {
                continue;
            }
            let mut cols = line.split('\t');
            let name = cols.next().unwrap_or_default();
            let size = cols
                .next()
                .ok_or_else(|| format!("files.tsv line {}: no tab", i + 1))?;
            let size = size
                .trim()
                .parse()
                .map_err(|_| format!("files.tsv line {}: bad size {size:?}", i + 1))?;
            let sha256 = match cols.next().map(str::trim) {
                None => None,
                Some(h) if h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()) => {
                    Some(h.to_ascii_lowercase())
                }
                Some(h) => return Err(format!("files.tsv line {}: bad SHA-256 {h:?}", i + 1)),
            };
            if cols.next().is_some() {
                return Err(format!("files.tsv line {}: too many columns", i + 1));
            }
            if name.is_empty() || name.contains(['/', '\\']) || name.starts_with('.') {
                return Err(format!("files.tsv line {}: bad name {name:?}", i + 1));
            }
            files.push(ManifestFile {
                name: name.to_string(),
                size,
                sha256,
            });
        }
        Ok(Manifest {
            files,
            version: format!("{:016x}", fnv1a(text.as_bytes())),
        })
    }

    /// Total size of the files.
    pub fn total(&self) -> u64 {
        self.files.iter().map(|f| f.size).sum()
    }
}

fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, &b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// Whether a path names a movie (`*.3mm`).
pub fn is_movie(path: &str) -> bool {
    path.rsplit_once('.')
        .is_some_and(|(_, e)| e.eq_ignore_ascii_case("3mm"))
}

/// Whether a picked folder's or a zip's file is worth reading: content files and movies.
pub fn wanted(path: &str) -> bool {
    is_content_file(path) || is_movie(path)
}

/// A movie found among picked files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundMovie {
    /// The file's name without the extension.
    pub name: String,
    /// The folder it is in (its last component; empty at the top).
    pub folder: String,
    pub bytes: Vec<u8>,
}

/// Split picked files into content files and movies (sorted by name).
pub fn split_movies(files: Vec<(String, Vec<u8>)>) -> (Vec<(String, Vec<u8>)>, Vec<FoundMovie>) {
    let mut content = Vec::new();
    let mut movies = Vec::new();
    for (path, bytes) in files {
        if !is_movie(&path) {
            content.push((path, bytes));
            continue;
        }
        let mut parts = path.rsplit(['/', '\\']);
        let file = parts.next().unwrap_or_default();
        let folder = parts.find(|p| !p.is_empty()).unwrap_or_default();
        let name = file.rsplit_once('.').map_or(file, |(n, _)| n);
        movies.push(FoundMovie {
            name: name.to_string(),
            folder: folder.to_string(),
            bytes,
        });
    }
    movies.sort_by_key(|m| (m.name.to_lowercase(), m.folder.to_lowercase()));
    (content, movies)
}

/// `n` bytes in MB with one decimal.
pub fn mb(n: f64) -> String {
    format!("{:.1} MB", n / 1e6)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifests() {
        let m = Manifest::parse("# x\nbkgds.3cn\t30012681\r\n\ntmpls.3cn\t5\n").unwrap();
        assert_eq!(m.files.len(), 2);
        assert_eq!(m.total(), 30012686);
        assert_eq!(m.version.len(), 16);
        assert_ne!(m.version, Manifest::parse("a\t1").unwrap().version);
        assert!(Manifest::parse("a 1").is_err());
        assert!(Manifest::parse("a\tx").is_err());
        assert!(Manifest::parse("../a\t1").is_err());
        assert!(Manifest::parse("d/a\t1").is_err());
        let h = "9575028c7a1f589f5770fccc8cff2734566af40cd26ed836944e9a5152688cfe";
        let m = Manifest::parse(&format!("a.sf2\t5\t{}\n", h.to_uppercase())).unwrap();
        assert_eq!(m.files[0].sha256.as_deref(), Some(h));
        assert_eq!(m.files[0].size, 5);
        // The hash is part of the version: new bytes of the same size are a new cache.
        let other = Manifest::parse(&format!("a.sf2\t5\t{}\n", h.replace('9', "8"))).unwrap();
        assert_ne!(m.version, other.version);
        assert!(Manifest::parse("a\t1\tnothex").is_err());
        assert!(Manifest::parse(&format!("a\t1\t{h}\tx")).is_err());
    }

    #[test]
    fn movies_are_split_off() {
        let f = |p: &str| (p.to_string(), p.as_bytes().to_vec());
        let (c, m) = split_movies(vec![
            f("top/tmpls.3cn"),
            f("top/SAMPLES/VENUS31.3MM"),
            f("Jungle.3mm"),
        ]);
        assert_eq!(c, [f("top/tmpls.3cn")]);
        let names: Vec<_> = m
            .iter()
            .map(|m| (m.name.as_str(), m.folder.as_str()))
            .collect();
        assert_eq!(names, [("Jungle", ""), ("VENUS31", "SAMPLES")]);
        assert!(wanted("a/b.3MM") && wanted("x.3th") && !wanted("x.avi"));
        assert_eq!(mb(80_000_000.0), "80.0 MB");
    }
}
