//! Content straight from an ISO 9660 image of the CD (`mm-iso`), without extracting it.
//!
//! The retail discs (US and UK) hold the product directory `3DMOVIE` at the root and the
//! sample movies in `SAMPLES`. An image of an installed tree (`Microsoft Kids/3D Movie
//! Maker`) or of a bare product directory works too: product directories are found as
//! [`find_product_dirs`](crate::find_product_dirs) finds them on disk.

use std::io::{Read, Seek};
use std::sync::{Arc, Mutex};

use mm_core::{Error, Result};
use mm_iso::IsoImage;

use crate::source::{KIDS_DIR, PRODUCT_3DMM};
use crate::{ContentSource, FileKind, Found, Library, SourceTable};

/// Largest `products.tsv` read from an image.
const MAX_MANIFEST_BYTES: u32 = 64 << 10;

/// An image shared by the sources of its product directories (and its movies).
pub type SharedImage<R> = Arc<Mutex<IsoImage<R>>>;

/// One directory of an ISO image as a [`ContentSource`].
pub struct IsoSource<R> {
    image: SharedImage<R>,
    dir: String,
    label: String,
}

impl<R> IsoSource<R> {
    /// The files of `dir` (a `/`-separated path in the image, `""` for the root).
    pub fn new(image: SharedImage<R>, dir: impl Into<String>, label: impl Into<String>) -> Self {
        IsoSource {
            image,
            dir: dir.into(),
            label: label.into(),
        }
    }
}

impl<R: Read + Seek + Send> ContentSource for IsoSource<R> {
    fn describe(&self) -> String {
        if self.dir.is_empty() {
            self.label.clone()
        } else {
            format!("{}/{}", self.label, self.dir)
        }
    }

    fn list(&self) -> Result<Vec<String>> {
        let img = self.image.lock().unwrap_or_else(|e| e.into_inner());
        Ok(img
            .list(&self.dir)
            .filter(|e| !e.is_dir)
            .map(|e| e.name().to_string())
            .collect())
    }

    fn read(&self, name: &str) -> Result<Vec<u8>> {
        if name.contains(['/', '\\']) || name == ".." {
            return Err(Error::invalid(format!("bad file name {name:?}")));
        }
        let path = if self.dir.is_empty() {
            name.to_string()
        } else {
            format!("{}/{name}", self.dir)
        };
        let mut img = self.image.lock().unwrap_or_else(|e| e.into_inner());
        img.read_path(&path)
    }
}

/// Whether directory `dir` of the image holds content or thumbnail files.
fn has_content<R: Read + Seek>(img: &IsoImage<R>, dir: &str) -> bool {
    img.list(dir).any(|e| {
        !e.is_dir
            && matches!(
                FileKind::of(e.name()),
                FileKind::Content | FileKind::Thumbnails
            )
    })
}

fn child_named<R: Read + Seek>(img: &IsoImage<R>, dir: &str, names: &[&str]) -> Option<String> {
    img.list(dir)
        .find(|e| e.is_dir && names.iter().any(|n| e.name().eq_ignore_ascii_case(n)))
        .map(|e| e.path.clone())
}

/// The product directories of an image, `(product name, path in the image)`, in search
/// order (3D Movie Maker first), and whether the root is itself the only one.
pub fn product_dirs<R: Read + Seek>(img: &IsoImage<R>) -> Result<(Vec<(String, String)>, bool)> {
    if has_content(img, "") {
        return Ok((vec![(img.volume_id().to_string(), String::new())], true));
    }
    let kids = child_named(img, "", &KIDS_DIR).unwrap_or_default();
    let mut out = Vec::new();
    let mut first = None;
    if let Some(p) = child_named(img, &kids, &PRODUCT_3DMM)
        && has_content(img, &p)
    {
        first = Some(p.clone());
        out.push(("3D Movie Maker".to_string(), p));
    }
    for e in img.list(&kids) {
        if !e.is_dir || first.as_ref() == Some(&e.path) || !has_content(img, &e.path) {
            continue;
        }
        out.push((e.name().to_string(), e.path.clone()));
    }
    if out.is_empty() {
        return Err(Error::not_found(
            "no 3D Movie Maker content (a 3DMOVIE folder with *.3cn files) in this ISO image",
        ));
    }
    Ok((out, false))
}

/// A small text file of the image (`products.tsv`), if it is there.
fn manifest<R: Read + Seek>(img: &mut IsoImage<R>, dir: &str) -> Result<Option<String>> {
    let Some(e) = img
        .list(dir)
        .find(|e| !e.is_dir && e.name().eq_ignore_ascii_case("products.tsv"))
        .cloned()
    else {
        return Ok(None);
    };
    if e.size > MAX_MANIFEST_BYTES {
        return Err(Error::too_large(format!("{}: {} bytes", e.path, e.size)));
    }
    Ok(Some(String::from_utf8_lossy(&img.read(&e)?).into_owned()))
}

/// The `.3mm` movies of an image, as paths in it, sorted (the CD's `SAMPLES/*.3MM`
/// among them).
pub fn movies<R: Read + Seek>(img: &IsoImage<R>) -> Vec<String> {
    img.entries()
        .iter()
        .filter(|e| {
            !e.is_dir
                && e.name()
                    .rsplit_once('.')
                    .is_some_and(|(_, x)| x.eq_ignore_ascii_case("3mm"))
        })
        .map(|e| e.path.clone())
        .collect()
}

impl Library {
    /// Open the content of an ISO image already opened (shared with whatever else reads
    /// it, such as its movies). `label` names it in messages (the image's file name).
    pub fn from_iso<R: Read + Seek + Send + 'static>(
        image: SharedImage<R>,
        label: &str,
    ) -> Result<Self> {
        let mut img = image.lock().unwrap_or_else(|e| e.into_inner());
        let (dirs, direct) = product_dirs(&img)?;
        let mut table = SourceTable::builtin();
        if !direct && let Some(text) = manifest(&mut img, "")? {
            table = table.overridden_by(&SourceTable::parse_tsv(&text)?);
        }
        let mut found = Vec::with_capacity(dirs.len());
        for (name, dir) in dirs {
            let dir_name = dir.rsplit('/').next().unwrap_or(&dir).to_string();
            let manifest = manifest(&mut img, &dir)?;
            let source: Arc<dyn ContentSource> =
                Arc::new(IsoSource::new(image.clone(), dir, label));
            found.push(Found {
                name,
                dir_name,
                source,
                manifest,
            });
        }
        drop(img);
        Self::assemble(found, direct, &table)
    }

    /// Open the content of an ISO image file (or a CD device) by path.
    #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
    pub fn open_iso(path: impl AsRef<std::path::Path>) -> Result<Self> {
        let path = path.as_ref();
        let img = open_image(path)?;
        let label = path.file_name().map_or_else(
            || path.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
        Self::from_iso(img, &label)
    }
}

/// Open an image file for sharing ([`Library::from_iso`], movies).
#[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
pub fn open_image(path: &std::path::Path) -> Result<SharedImage<std::fs::File>> {
    let f = std::fs::File::open(path)
        .map_err(|e| Error::invalid(format!("{}: {e}", path.display())))?;
    let img = IsoImage::open(f).map_err(|e| Error::invalid(format!("{}: {e}", path.display())))?;
    Ok(Arc::new(Mutex::new(img)))
}

/// What [`extract`] may take out of an image: the same caps as a zip archive's
/// (`archive::Limits`), which the web apps pass on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExtractLimits {
    /// Most wanted files.
    pub entries: usize,
    /// Largest total of the wanted files' bytes.
    pub total_bytes: u64,
    /// Largest wanted file.
    pub entry_bytes: u64,
}

impl Default for ExtractLimits {
    /// A browser tab's caps on wasm32 (as `archive::WASM_LIMITS`), a desktop process's
    /// elsewhere (as `archive::NATIVE_LIMITS`).
    fn default() -> Self {
        if cfg!(target_arch = "wasm32") {
            ExtractLimits {
                entries: 20_000,
                total_bytes: 512 << 20,
                entry_bytes: 256 << 20,
            }
        } else {
            ExtractLimits {
                entries: 20_000,
                total_bytes: 2 << 30,
                entry_bytes: 1 << 30,
            }
        }
    }
}

/// The files of an image held in memory that `want` accepts, as `(path, bytes)` pairs
/// for [`Library::from_files`] (the web apps' "open an ISO"), within `limits`. A file
/// whose bytes overlap a wanted file's that starts before it (the same extent under
/// another name, or one shifted by a sector) is left out, so the files taken never add up
/// to more than the image: an image can't multiply its size that way.
pub fn extract(
    bytes: Vec<u8>,
    want: impl Fn(&str) -> bool,
    limits: ExtractLimits,
) -> Result<Vec<(String, Vec<u8>)>> {
    let mut img = IsoImage::open(std::io::Cursor::new(bytes))?;
    let mut wanted: Vec<_> = img
        .entries()
        .iter()
        .filter(|e| !e.is_dir && want(&e.path))
        .cloned()
        .collect();
    wanted.sort_by_key(|e| (e.offset, std::cmp::Reverse(e.size)));
    let mut end = 0u64;
    wanted.retain(|e| {
        if e.size == 0 {
            return true;
        }
        if e.offset < end {
            return false;
        }
        end = e.offset + u64::from(e.size);
        true
    });
    wanted.sort_by(|a, b| a.path.cmp(&b.path));
    if wanted.len() > limits.entries {
        return Err(Error::too_large(format!(
            "ISO image: more than {} wanted files",
            limits.entries
        )));
    }
    let mut total = 0u64;
    for e in &wanted {
        if u64::from(e.size) > limits.entry_bytes {
            return Err(Error::too_large(format!("{}: {} bytes", e.path, e.size)));
        }
        total += u64::from(e.size);
        if total > limits.total_bytes {
            return Err(Error::too_large(format!(
                "ISO image: the wanted files add up to more than {} bytes",
                limits.total_bytes
            )));
        }
    }
    let mut out = Vec::with_capacity(wanted.len());
    for e in wanted {
        let data = img.read(&e)?;
        out.push((e.path, data));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn image(files: &[(&str, Vec<u8>)]) -> SharedImage<Cursor<Vec<u8>>> {
        let bytes = mm_iso::write::build("TEST", files, false);
        Arc::new(Mutex::new(IsoImage::open(Cursor::new(bytes)).unwrap()))
    }

    #[test]
    fn finds_the_cd_layout() {
        let img = image(&[
            ("3DMOVIE/TMPLS.3CN", b"x".to_vec()),
            ("3DMOVIE/ACTOR.3TH", b"y".to_vec()),
            ("SAMPLES/JUNGLE.3MM", b"m".to_vec()),
            ("SETUP/SETUP.EXE", b"s".to_vec()),
        ]);
        let g = img.lock().unwrap();
        let (dirs, direct) = product_dirs(&g).unwrap();
        assert_eq!(
            dirs,
            [("3D Movie Maker".to_string(), "3DMOVIE".to_string())]
        );
        assert!(!direct);
        assert_eq!(movies(&g), ["SAMPLES/JUNGLE.3MM"]);
        drop(g);
        let src = IsoSource::new(img, "3DMOVIE", "test.iso");
        assert_eq!(src.list().unwrap(), ["ACTOR.3TH", "TMPLS.3CN"]);
        assert_eq!(src.read("TMPLS.3CN").unwrap(), b"x");
        assert!(src.read("../SETUP/SETUP.EXE").is_err());
    }

    #[test]
    fn finds_installed_trees_and_bare_directories() {
        let img = image(&[
            ("MSKIDS/3DMOVIE/TMPLS.3CN", b"x".to_vec()),
            ("MSKIDS/PACK/PACK.3CN", b"p".to_vec()),
        ]);
        let (dirs, _) = product_dirs(&img.lock().unwrap()).unwrap();
        assert_eq!(dirs.len(), 2);
        assert_eq!(dirs[0].1, "MSKIDS/3DMOVIE");
        let img = image(&[("TMPLS.3CN", b"x".to_vec())]);
        let (dirs, direct) = product_dirs(&img.lock().unwrap()).unwrap();
        assert!(direct && dirs[0].1.is_empty());
        let img = image(&[("README.TXT", b"x".to_vec())]);
        assert!(product_dirs(&img.lock().unwrap()).is_err());
    }

    #[test]
    fn extracts_wanted_files() {
        let bytes = mm_iso::write::build(
            "T",
            &[
                ("3DMOVIE/TMPLS.3CN", b"x".to_vec()),
                ("3DMOVIE/A.AVI", b"v".to_vec()),
            ],
            false,
        );
        let got = extract(
            bytes,
            crate::memory::is_content_file,
            ExtractLimits::default(),
        )
        .unwrap();
        assert_eq!(got, [("3DMOVIE/TMPLS.3CN".to_string(), b"x".to_vec())]);
    }

    /// The offsets of the records named `F*` in the root directory.
    fn file_records(b: &[u8]) -> Vec<usize> {
        let root = 16 * 2048 + 156;
        let start = u32::from_le_bytes(b[root + 2..root + 6].try_into().unwrap()) as usize * 2048;
        let size = u32::from_le_bytes(b[root + 10..root + 14].try_into().unwrap()) as usize;
        let (mut out, mut o) = (Vec::new(), start);
        while o < start + size {
            if b[o] == 0 {
                o = (o / 2048 + 1) * 2048;
                continue;
            }
            if b[o + 33] == b'F' {
                out.push(o);
            }
            o += b[o] as usize;
        }
        out
    }

    #[test]
    fn extraction_has_a_budget_and_skips_aliases() {
        // 64 records naming one 1 MiB extent (the review's reproduction): 64 MiB out of a
        // 1 MiB image before. Now the file comes out once.
        let names: Vec<String> = (0..64).map(|i| format!("F{i:04}.3CN")).collect();
        let files: Vec<(&str, Vec<u8>)> = names
            .iter()
            .enumerate()
            .map(|(i, n)| (n.as_str(), if i == 0 { vec![42; 1 << 20] } else { vec![] }))
            .collect();
        let mut b = mm_iso::write::build("X", &files, false);
        let recs = file_records(&b);
        let extent = b[recs[0] + 2..recs[0] + 10].to_vec();
        for o in recs {
            b[o + 2..o + 10].copy_from_slice(&extent);
            b[o + 10..o + 14].copy_from_slice(&(1u32 << 20).to_le_bytes());
            b[o + 14..o + 18].copy_from_slice(&(1u32 << 20).to_be_bytes());
        }
        let got = extract(b.clone(), |_| true, ExtractLimits::default()).unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].1.len(), 1 << 20);
        // The caps.
        let small = |entries, total_bytes, entry_bytes| ExtractLimits {
            entries,
            total_bytes,
            entry_bytes,
        };
        assert!(extract(b.clone(), |_| true, small(10, 1 << 30, (1 << 20) - 1)).is_err());
        let two = mm_iso::write::build(
            "X",
            &[("A.3CN", vec![1; 3000]), ("B.3CN", vec![2; 3000])],
            false,
        );
        assert!(extract(two.clone(), |_| true, small(1, 1 << 30, 1 << 30)).is_err());
        assert!(extract(two.clone(), |_| true, small(10, 5000, 1 << 30)).is_err());
        assert_eq!(
            extract(two, |_| true, small(10, 6000, 3000)).unwrap().len(),
            2
        );
    }

    #[test]
    fn shifted_extents_come_out_once() {
        // 64 records, each 1 MiB starting one sector after the last (the second review's
        // reproduction): 64 MiB out of a ~1.1 MiB image with only same-extent checks.
        let names: Vec<String> = (0..64).map(|i| format!("F{i:04}.3CN")).collect();
        let files: Vec<(&str, Vec<u8>)> = names
            .iter()
            .enumerate()
            .map(|(i, n)| (n.as_str(), if i == 0 { vec![42; 1 << 20] } else { vec![] }))
            .collect();
        let mut b = mm_iso::write::build("X", &files, false);
        let recs = file_records(&b);
        let first = u32::from_le_bytes(b[recs[0] + 2..recs[0] + 6].try_into().unwrap());
        for (i, o) in recs.into_iter().enumerate() {
            let e = first + i as u32;
            b[o + 2..o + 6].copy_from_slice(&e.to_le_bytes());
            b[o + 6..o + 10].copy_from_slice(&e.to_be_bytes());
            b[o + 10..o + 14].copy_from_slice(&(1u32 << 20).to_le_bytes());
            b[o + 14..o + 18].copy_from_slice(&(1u32 << 20).to_be_bytes());
        }
        b.resize(b.len().max((first as usize + 64) * 2048 + (1 << 20)), 0);
        let len = b.len();
        let got = extract(b, |_| true, ExtractLimits::default()).unwrap();
        let total: usize = got.iter().map(|f| f.1.len()).sum();
        assert!(total <= len, "{total} bytes out of a {len}-byte image");
        assert_eq!(got.len(), 1);
        // Files side by side all come out, in path order.
        let two = mm_iso::write::build(
            "X",
            &[("B.3CN", vec![2; 3000]), ("A.3CN", vec![1; 3000])],
            false,
        );
        let got = extract(two, |_| true, ExtractLimits::default()).unwrap();
        assert_eq!(got[0].0, "A.3CN");
        assert_eq!(got[1].1, vec![2; 3000]);
    }

    #[test]
    fn many_directories_open_in_linear_time() {
        // 20 000 product-like directories at the root: every lookup was a scan.
        let names: Vec<String> = (0..20_000).map(|i| format!("D{i:05}/F.3CN")).collect();
        let files: Vec<(&str, Vec<u8>)> = names.iter().map(|n| (n.as_str(), vec![])).collect();
        let img = image(&files);
        let t = std::time::Instant::now();
        let (dirs, _) = product_dirs(&img.lock().unwrap()).unwrap();
        assert_eq!(dirs.len(), 20_000);
        assert!(t.elapsed().as_secs() < 3, "{:?}", t.elapsed());
    }
}
