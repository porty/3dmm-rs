//! Where content files come from: a directory on disk or memory.

use std::collections::BTreeMap;

use mm_core::{Error, Result};

/// A set of named files (one product directory).
///
/// Names are plain file names (no directories). Lookups through
/// [`crate::Library`] are case-insensitive, so a source may report names in
/// any case (`TMPLS.3CN` on a CD, `tmpls.3cn` elsewhere).
pub trait ContentSource: Send + Sync {
    /// A human-readable description (e.g. the directory path).
    fn describe(&self) -> String;
    /// The file names available.
    fn list(&self) -> Result<Vec<String>>;
    /// Read a whole file by one of the names returned by [`list`](Self::list).
    fn read(&self, name: &str) -> Result<Vec<u8>>;
}

/// Files held in memory (for the web build, tests, or archives).
#[derive(Debug, Clone, Default)]
pub struct MemorySource {
    label: String,
    files: BTreeMap<String, Vec<u8>>,
}

impl MemorySource {
    /// An empty source.
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            files: BTreeMap::new(),
        }
    }

    /// Add (or replace) a file.
    pub fn insert(&mut self, name: impl Into<String>, data: Vec<u8>) -> &mut Self {
        self.files.insert(name.into(), data);
        self
    }

    /// Builder form of [`insert`](Self::insert).
    pub fn with(mut self, name: impl Into<String>, data: Vec<u8>) -> Self {
        self.insert(name, data);
        self
    }
}

impl ContentSource for MemorySource {
    fn describe(&self) -> String {
        format!("memory:{}", self.label)
    }
    fn list(&self) -> Result<Vec<String>> {
        Ok(self.files.keys().cloned().collect())
    }
    fn read(&self, name: &str) -> Result<Vec<u8>> {
        self.files
            .get(name)
            .cloned()
            .ok_or_else(|| Error::not_found(format!("{name} in {}", self.describe())))
    }
}

/// Product directory names of 3D Movie Maker (`"3D Movie Maker/3DMOVIE"`,
/// the long and short names `TAGM` accepts).
pub(crate) const PRODUCT_3DMM: [&str; 2] = ["3D Movie Maker", "3DMOVIE"];

/// Names of the directory holding the products (`Microsoft Kids`, short `MSKIDS`).
pub(crate) const KIDS_DIR: [&str; 2] = ["Microsoft Kids", "MSKIDS"];

#[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
pub use fs::{DirSource, find_product_dirs};

#[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
mod fs {
    use std::path::{Path, PathBuf};

    use mm_core::{Error, Result};

    use super::{ContentSource, KIDS_DIR, PRODUCT_3DMM};
    use crate::FileKind;

    /// A directory of content files.
    #[derive(Debug, Clone)]
    pub struct DirSource {
        dir: PathBuf,
    }

    impl DirSource {
        /// Use `dir` as is.
        pub fn new(dir: impl Into<PathBuf>) -> Self {
            Self { dir: dir.into() }
        }

        /// The directory.
        pub fn dir(&self) -> &Path {
            &self.dir
        }
    }

    impl ContentSource for DirSource {
        fn describe(&self) -> String {
            self.dir.display().to_string()
        }
        fn list(&self) -> Result<Vec<String>> {
            let mut out = Vec::new();
            for e in std::fs::read_dir(&self.dir)? {
                let e = e?;
                if e.file_type().is_ok_and(|t| t.is_file() || t.is_symlink())
                    && let Some(n) = e.file_name().to_str()
                {
                    out.push(n.to_string());
                }
            }
            out.sort();
            Ok(out)
        }
        fn read(&self, name: &str) -> Result<Vec<u8>> {
            if name.contains(['/', '\\']) || name == ".." {
                return Err(Error::invalid(format!("bad file name {name:?}")));
            }
            Ok(std::fs::read(self.dir.join(name))?)
        }
    }

    fn has_content(dir: &Path) -> bool {
        std::fs::read_dir(dir).is_ok_and(|rd| {
            rd.flatten().any(|e| {
                matches!(
                    FileKind::of(&e.file_name().to_string_lossy()),
                    FileKind::Content | FileKind::Thumbnails
                )
            })
        })
    }

    fn subdirs(dir: &Path) -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
            .map(|rd| {
                rd.flatten()
                    .filter(|e| e.path().is_dir())
                    .map(|e| e.path())
                    .collect()
            })
            .unwrap_or_default();
        v.sort();
        v
    }

    fn child_named(dir: &Path, names: &[&str]) -> Option<PathBuf> {
        subdirs(dir).into_iter().find(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| names.iter().any(|w| n.eq_ignore_ascii_case(w)))
        })
    }

    /// Find product directories under `root`, accepting:
    ///
    /// * a product directory itself (contains `*.3cn` / `*.3th`);
    /// * a directory containing `3D Movie Maker` / `3DMOVIE`;
    /// * a `Microsoft Kids` / `MSKIDS` directory, or one containing it: every
    ///   sub-directory with content is a product (3DMM first).
    ///
    /// Returns `(product name, directory)` pairs.
    pub fn find_product_dirs(root: &Path) -> Result<Vec<(String, PathBuf)>> {
        if !root.is_dir() {
            return Err(Error::not_found(format!(
                "{} is not a directory",
                root.display()
            )));
        }
        if has_content(root) {
            let name = root
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            return Ok(vec![(name, root.to_path_buf())]);
        }
        let kids = child_named(root, &KIDS_DIR).unwrap_or(root.to_path_buf());
        let mut out = Vec::new();
        if let Some(p) = child_named(&kids, &PRODUCT_3DMM)
            && has_content(&p)
        {
            out.push(("3D Movie Maker".to_string(), p));
        }
        for d in subdirs(&kids) {
            if out.iter().any(|(_, p)| *p == d) || !has_content(&d) {
                continue;
            }
            let name = d
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            out.push((name, d));
        }
        if out.is_empty() {
            return Err(Error::not_found(format!(
                "no 3D Movie Maker content (*.3cn / *.3th) under {}",
                root.display()
            )));
        }
        Ok(out)
    }
}
