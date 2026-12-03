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
    if let Some(p) = child_named(img, &kids, &PRODUCT_3DMM)
        && has_content(img, &p)
    {
        out.push(("3D Movie Maker".to_string(), p));
    }
    for e in img.list(&kids) {
        if !e.is_dir || out.iter().any(|(_, p)| *p == e.path) || !has_content(img, &e.path) {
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

/// The files of an image held in memory that `want` accepts, as `(path, bytes)` pairs
/// for [`Library::from_files`] (the web apps' "open an ISO").
pub fn extract(bytes: Vec<u8>, want: impl Fn(&str) -> bool) -> Result<Vec<(String, Vec<u8>)>> {
    let mut img = IsoImage::open(std::io::Cursor::new(bytes))?;
    let wanted: Vec<_> = img
        .entries()
        .iter()
        .filter(|e| !e.is_dir && want(&e.path))
        .cloned()
        .collect();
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
        let got = extract(bytes, crate::memory::is_content_file).unwrap();
        assert_eq!(got, [("3DMOVIE/TMPLS.3CN".to_string(), b"x".to_vec())]);
    }
}
