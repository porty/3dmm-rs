//! The GUI apps' browser front: getting 3D Movie Maker's content and movies into memory.
//!
//! In a browser there is no content directory, so a [`Content`] (wasm32 only) offers three
//! ways to fill the library: download the original content that the site bundles ("Load
//! original content", kept in Cache Storage so a reload doesn't download it again), a `.zip`
//! of a content folder, or a folder picked with the browser's folder chooser. Movies found
//! in a zip or folder are listed, as are the site's sample movies.
//!
//! Content packs (`mmactor import`, `docs/import.md`) can be added on top, from a `.zip`
//! or a folder holding the pack's `.3cn`, `.3th` and `products.tsv`; they are kept in the
//! browser's IndexedDB ([`encode_pack`]) and added to every library loaded afterwards.
//!
//! The site's data lives under `data/` next to the apps (`globalThis.MM_DATA_URL` overrides
//! it), one folder per data set with a `files.tsv` manifest: `content/`, `samples/`,
//! `soundfont/`. See `docs/web.md`.
//!
//! The player can list more sets of movies than the samples: a page that sets
//! `globalThis.MM_MOVIES_URL` to a list of movies ([`parse_movie_list`]) gets them as folders
//! (`fetch_movie_list`). The public site has none; `scripts/serve-local.py` makes one.
//!
//! The parts below this line are plain logic and build everywhere (tested natively).

#![forbid(unsafe_code)]

#[cfg(target_arch = "wasm32")]
mod content;
#[cfg(target_arch = "wasm32")]
pub use content::{
    Content, MovieItem, MovieSrc, content_file_cached, data_url, fetch_content_file, fetch_data,
    fetch_movie_list, fetch_soundfont,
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

/// A movie of a movie list ([`parse_movie_list`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListedMovie {
    /// Its folders and file name, `/` between them.
    pub path: String,
    pub size: u64,
    /// A word on it for the list, such as why it won't open; mostly empty.
    pub note: String,
    /// Where it is, relative to the list, percent-encoded.
    pub url: String,
}

impl ListedMovie {
    /// Its folders (`Holidays/1998`; empty when it is in none).
    pub fn folder(&self) -> &str {
        self.path.rsplit_once('/').map_or("", |(f, _)| f)
    }

    /// The file's name without the extension.
    pub fn name(&self) -> &str {
        let file = self.path.rsplit_once('/').map_or(&*self.path, |(_, f)| f);
        file.rsplit_once('.').map_or(file, |(n, _)| n)
    }
}

/// A list of movies in folders, one `path<TAB>size[<TAB>note[<TAB>url]]` per line (UTF-8; `#`
/// comments and blank lines ignored). The path's folders are shown as folders, the first one
/// naming the set. Without a URL the movie is at its path beside the list. Files that aren't
/// movies are left out.
pub fn parse_movie_list(text: &str) -> Result<Vec<ListedMovie>, String> {
    let mut out = Vec::new();
    for (i, line) in text.lines().enumerate() {
        let line = line.trim_end_matches('\r');
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        let bad = |what: &str| format!("line {}: {what}", i + 1);
        let cols: Vec<&str> = line.split('\t').collect();
        let (path, size, note, url) = match cols[..] {
            [p, s] => (p, s, "", ""),
            [p, s, n] => (p, s, n, ""),
            [p, s, n, u] => (p, s, n, u),
            _ => return Err(bad("not path<TAB>size[<TAB>note[<TAB>url]]")),
        };
        if path.split('/').any(|p| matches!(p, "" | "." | "..")) {
            return Err(bad("bad path"));
        }
        let size = size.trim().parse().map_err(|_| bad("bad size"))?;
        if is_movie(path) {
            out.push(ListedMovie {
                path: path.to_string(),
                size,
                note: note.trim().to_string(),
                url: match url.trim() {
                    "" => encode_path(path),
                    u => u.to_string(),
                },
            });
        }
    }
    Ok(out)
}

/// A path as part of a URL: everything but `/` and the characters URLs leave alone is
/// percent-encoded, so that `#`, `%` and `?` in a file's name stay part of it.
pub fn encode_path(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for b in path.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~/".contains(&b) {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, &b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// Whether a path names a movie (`*.3mm`, or v3DMM's `*.vmm`).
pub fn is_movie(path: &str) -> bool {
    path.rsplit_once('.')
        .is_some_and(|(_, e)| e.eq_ignore_ascii_case("3mm") || e.eq_ignore_ascii_case("vmm"))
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

/// `(path, bytes)` pairs.
pub type Files = Vec<(String, Vec<u8>)>;

/// The IndexedDB key prefix of stored content packs.
pub const PACK_KEY_PREFIX: &str = "pack:";

/// Largest stored pack.
pub const MAX_PACK_BYTES: usize = 256 << 20;

/// A content pack's files as one product directory: `(name, files)` with every path
/// `name/<file>`. Accepts the files of a zip or picked folder holding a pack (any wrapper
/// folders) or loose `.3cn`/`.3th`/`products.tsv` files; the name is the folder's, else
/// the registration's short name, else the `.3cn`'s. Movies and other files are dropped.
pub fn pack_files(files: Vec<(String, Vec<u8>)>) -> Result<(String, Files), String> {
    let mut kept: Vec<(Vec<String>, Vec<u8>)> = Vec::new();
    for (path, bytes) in files {
        let Some(parts) = mm_content::memory::components(&path) else {
            continue;
        };
        if parts.is_empty()
            || !is_content_file(&path)
            || parts.iter().any(|p| p.eq_ignore_ascii_case("__MACOSX"))
        {
            continue;
        }
        kept.push((parts.iter().map(|p| (*p).to_string()).collect(), bytes));
    }
    if !kept.iter().any(|(p, _)| {
        p.last()
            .is_some_and(|f| f.to_ascii_lowercase().ends_with(".3cn"))
    }) {
        return Err("no .3cn content file".into());
    }
    // Strip folders every file shares, keeping the innermost as the product's name.
    let mut dir = None;
    while kept.iter().all(|(p, _)| p.len() > 1) && kept.iter().all(|(p, _)| p[0] == kept[0].0[0]) {
        dir = Some(kept[0].0[0].clone());
        for (p, _) in &mut kept {
            p.remove(0);
        }
    }
    if kept.iter().any(|(p, _)| p.len() > 1) {
        return Err("a pack is one folder of .3cn, .3th and products.tsv files".into());
    }
    // The registration's short name first: it is the product directory's name in a
    // retail install (`TAGM::_FBuildFniHD`), whatever the zip's folder is called.
    let registered = kept
        .iter()
        .find(|(p, _)| p[0].eq_ignore_ascii_case("products.tsv"))
        .and_then(|tsv| mm_content::SourceTable::parse_tsv(&String::from_utf8_lossy(&tsv.1)).ok())
        .and_then(|table| {
            let mut it = table.iter();
            match (it.next(), it.next()) {
                (Some(only), None) => Some(only.short.clone()),
                _ => None,
            }
        });
    let name = registered
        .or(dir)
        .or_else(|| {
            kept.iter().find_map(|(p, _)| {
                p[0].rsplit_once('.')
                    .filter(|(_, e)| e.eq_ignore_ascii_case("3cn"))
                    .map(|(n, _)| n.to_string())
            })
        })
        .unwrap_or_else(|| "Pack".into());
    let files = kept
        .into_iter()
        .map(|(p, b)| (format!("{name}/{}", p[0]), b))
        .collect();
    Ok((name, files))
}

const PACK_MAGIC: &[u8; 8] = b"3DMMPAK1";

/// A pack's files as one blob for the browser's store.
pub fn encode_pack(files: &[(String, Vec<u8>)]) -> Vec<u8> {
    let mut out = PACK_MAGIC.to_vec();
    out.extend_from_slice(&(files.len() as u32).to_le_bytes());
    for (name, bytes) in files {
        out.extend_from_slice(&(name.len() as u32).to_le_bytes());
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
        out.extend_from_slice(bytes);
    }
    out
}

/// [`encode_pack`]'s files back.
pub fn decode_pack(blob: &[u8]) -> Result<Vec<(String, Vec<u8>)>, String> {
    let bad = || "not a stored content pack".to_string();
    let rest = blob.strip_prefix(PACK_MAGIC.as_slice()).ok_or_else(bad)?;
    let mut at = 0usize;
    let mut take = |n: usize| -> Result<&[u8], String> {
        let end = at
            .checked_add(n)
            .filter(|&e| e <= rest.len())
            .ok_or_else(bad)?;
        let s = &rest[at..end];
        at = end;
        Ok(s)
    };
    let u32_at = |b: &[u8]| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize;
    let count = u32_at(take(4)?);
    if count > mm_content::memory::MAX_FILES {
        return Err(bad());
    }
    let mut files = Vec::with_capacity(count);
    for _ in 0..count {
        let n = u32_at(take(4)?);
        let name = String::from_utf8(take(n)?.to_vec()).map_err(|_| bad())?;
        let n = u32_at(take(4)?);
        files.push((name, take(n)?.to_vec()));
    }
    Ok(files)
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
    fn movie_lists() {
        let l = parse_movie_list(
            "# movies\nClub/A/50% off #1?.3mm\t12\r\n\nClub/notes.txt\t1\n\
             Top.VMM\t7\twon't open\nClub/B/?.3mm\t3\t\tClub/B/%FF.3mm\n",
        )
        .unwrap();
        assert_eq!(l.len(), 3);
        assert_eq!((l[0].folder(), l[0].name()), ("Club/A", "50% off #1?"));
        assert_eq!(l[0].url, "Club/A/50%25%20off%20%231%3F.3mm");
        assert_eq!((l[1].folder(), l[1].name()), ("", "Top"));
        assert_eq!((l[1].size, &*l[1].note), (7, "won't open"));
        assert_eq!((&*l[2].url, &*l[2].note), ("Club/B/%FF.3mm", ""));
        assert!(parse_movie_list("").unwrap().is_empty());
        for bad in [
            "a.3mm",
            "a.3mm\tx",
            "../a.3mm\t1",
            "a//b.3mm\t1",
            "a.3mm\t1\t\t\tx",
        ] {
            assert!(parse_movie_list(bad).is_err(), "{bad}");
        }
        assert_eq!(encode_path("a/É 'x'"), "a/%C3%89%20%27x%27");
        assert_eq!(encode_path("samples/VENUS31.3MM"), "samples/VENUS31.3MM");
    }

    #[test]
    fn packs() {
        let f = |p: &str| (p.to_string(), p.as_bytes().to_vec());
        // A zip of the pack folder (wrappers and junk dropped).
        let (name, files) = pack_files(vec![
            f("dl/Robots/Robots.3cn"),
            f("dl/Robots/Robots.3th"),
            f("dl/Robots/products.tsv"),
            f("dl/Robots/readme.txt"),
            f("__MACOSX/dl/Robots/._Robots.3cn"),
        ])
        .unwrap();
        assert_eq!(name, "Robots");
        let paths: Vec<&str> = files.iter().map(|(p, _)| p.as_str()).collect();
        assert_eq!(
            paths,
            [
                "Robots/Robots.3cn",
                "Robots/Robots.3th",
                "Robots/products.tsv"
            ]
        );
        assert_eq!(files[0].1, b"dl/Robots/Robots.3cn");
        // Loose files: named by the registration.
        let (name, files) = pack_files(vec![
            f("Robots.3cn"),
            (
                "products.tsv".into(),
                b"345\tRobot Pack/RoboShort\n".to_vec(),
            ),
        ])
        .unwrap();
        assert_eq!(name, "RoboShort");
        assert_eq!(files[0].0, "RoboShort/Robots.3cn");
        assert_eq!(pack_files(vec![f("x.3cn")]).unwrap().0, "x");
        // A renamed folder: the registration names the pack.
        let (name, files) = pack_files(vec![
            f("Robots (1)/Robots.3cn"),
            (
                "Robots (1)/products.tsv".into(),
                b"# pack\n345\tRobot Pack/Robots\n".to_vec(),
            ),
        ])
        .unwrap();
        assert_eq!(name, "Robots");
        assert_eq!(files[0].0, "Robots/Robots.3cn");
        let lib = mm_content::Library::from_files(files.clone()).unwrap();
        assert_eq!(lib.products()[0].sid, 345);
        assert!(pack_files(vec![f("a.3th")]).is_err());
        assert!(pack_files(vec![f("a/x.3cn"), f("b/y.3cn")]).is_err());
        let blob = encode_pack(&files);
        assert_eq!(decode_pack(&blob).unwrap(), files);
        assert!(decode_pack(&blob[..blob.len() - 1]).is_err());
        assert!(decode_pack(b"nope").is_err());
    }

    #[test]
    fn movies_are_split_off() {
        let f = |p: &str| (p.to_string(), p.as_bytes().to_vec());
        let (c, m) = split_movies(vec![
            f("top/tmpls.3cn"),
            f("top/SAMPLES/VENUS31.3MM"),
            f("Jungle.3mm"),
            f("mods/Modded.VMM"),
        ]);
        assert_eq!(c, [f("top/tmpls.3cn")]);
        let names: Vec<_> = m
            .iter()
            .map(|m| (m.name.as_str(), m.folder.as_str()))
            .collect();
        assert_eq!(
            names,
            [("Jungle", ""), ("Modded", "mods"), ("VENUS31", "SAMPLES")]
        );
        assert!(wanted("a/b.3MM") && wanted("x.3th") && !wanted("x.avi"));
        assert_eq!(mb(80_000_000.0), "80.0 MB");
    }
}
