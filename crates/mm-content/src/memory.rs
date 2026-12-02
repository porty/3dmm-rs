//! Content trees held in memory: the files of a zip archive, of a folder picked in a
//! browser, or downloaded ones, given as `(relative path, bytes)` pairs
//! ([`Library::from_files`](crate::Library::from_files)).
//!
//! Product directories are found the way [`find_product_dirs`](crate::Library::open_dir)
//! finds them on disk, after skipping wrapper directories: a tree whose top holds nothing
//! but one directory (`content-files/…` in a zip, or the folder's own name in a browser
//! pick) is looked at from inside that directory.

use std::collections::BTreeMap;
use std::sync::Mutex;

use mm_core::{Error, Result};

use crate::source::{KIDS_DIR, PRODUCT_3DMM};
use crate::{ContentSource, FileKind};

/// Files in memory that are handed over (moved out) on their first read, so a
/// [`Library`](crate::Library), which opens each file once and keeps it, does not hold the
/// bytes twice. A second read of the same file is an error.
#[derive(Debug, Default)]
pub struct OnceSource {
    label: String,
    files: Mutex<BTreeMap<String, Option<Vec<u8>>>>,
}

impl OnceSource {
    /// An empty source.
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            files: Mutex::new(BTreeMap::new()),
        }
    }

    /// Add (or replace) a file.
    pub fn insert(&mut self, name: impl Into<String>, data: Vec<u8>) -> &mut Self {
        self.files
            .get_mut()
            .unwrap_or_else(|e| e.into_inner())
            .insert(name.into(), Some(data));
        self
    }

    /// Total size of the files not read yet.
    pub fn unread_bytes(&self) -> u64 {
        let g = self.files.lock().unwrap_or_else(|e| e.into_inner());
        g.values().flatten().map(|v| v.len() as u64).sum()
    }
}

impl ContentSource for OnceSource {
    fn describe(&self) -> String {
        format!("memory:{}", self.label)
    }
    fn list(&self) -> Result<Vec<String>> {
        let g = self.files.lock().unwrap_or_else(|e| e.into_inner());
        Ok(g.keys().cloned().collect())
    }
    fn read(&self, name: &str) -> Result<Vec<u8>> {
        let mut g = self.files.lock().unwrap_or_else(|e| e.into_inner());
        match g.get_mut(name) {
            Some(slot) => slot
                .take()
                .ok_or_else(|| Error::invalid(format!("{name} in {}: already read", self.label))),
            None => Err(Error::not_found(format!("{name} in {}", self.describe()))),
        }
    }
}

/// Whether a file (by name) belongs in a content library: `*.3cn`, `*.3th`, `*.chk`, or a
/// `products.tsv` manifest. Loaders can skip everything else (videos, movies, ...).
pub fn is_content_file(name: &str) -> bool {
    let base = name.rsplit(['/', '\\']).next().unwrap_or(name);
    base.eq_ignore_ascii_case("products.tsv")
        || matches!(
            FileKind::of(base),
            FileKind::Content | FileKind::Thumbnails | FileKind::App
        )
}

/// The components of a relative path (`/` or `\` separated; empty and `.` parts dropped).
/// `None` for paths that leave the tree (`..`).
pub fn components(path: &str) -> Option<Vec<&str>> {
    let mut out = Vec::new();
    for (i, c) in path.split(['/', '\\']).enumerate() {
        match c {
            "" | "." => {}
            ".." => return None,
            // A drive prefix (`C:`) at the start.
            c if i == 0 && c.len() == 2 && c.ends_with(':') => {}
            c => out.push(c),
        }
    }
    Some(out)
}

/// Deepest path taken from a tree, in components (`a/b/c.3cn` is 3). Real content trees are
/// 2–4 deep (`Microsoft Kids/3D Movie Maker/x.3cn` in a zip's top folder); deeper paths
/// are refused, so nothing walks an unbounded tree.
pub const MAX_PATH_DEPTH: usize = 16;

/// Most files taken from a tree (the original content is a few dozen; an installed
/// product a few hundred).
pub const MAX_FILES: usize = 20_000;

/// The components of `path`, refusing paths deeper than [`MAX_PATH_DEPTH`]. `Ok(None)`
/// for paths that leave the tree (`..`), which loaders skip.
pub fn checked_components(path: &str) -> Result<Option<Vec<&str>>> {
    match components(path) {
        Some(parts) if parts.len() > MAX_PATH_DEPTH => Err(Error::invalid(format!(
            "{}…: nested deeper than {MAX_PATH_DEPTH} folders",
            path.chars().take(80).collect::<String>()
        ))),
        parts => Ok(parts),
    }
}

/// Check a tree's paths before building it: at most [`MAX_FILES`] files, none deeper than
/// [`MAX_PATH_DEPTH`].
pub fn check_paths<'a>(paths: impl IntoIterator<Item = &'a str>) -> Result<()> {
    for (n, p) in paths.into_iter().enumerate() {
        if n >= MAX_FILES {
            return Err(Error::too_large(format!("more than {MAX_FILES} files")));
        }
        checked_components(p)?;
    }
    Ok(())
}

/// A directory of the tree: its files (name → bytes) and sub-directories.
#[derive(Default)]
struct Dir {
    files: BTreeMap<String, Vec<u8>>,
    dirs: BTreeMap<String, Dir>,
}

impl Dir {
    /// The tree of `files`; paths deeper than [`MAX_PATH_DEPTH`] are an error, so the
    /// tree (and every walk of it, including its drop) stays shallow.
    fn build(files: impl IntoIterator<Item = (String, Vec<u8>)>) -> Result<Dir> {
        let mut root = Dir::default();
        for (path, bytes) in files {
            let Some(parts) = checked_components(&path)? else {
                continue;
            };
            let Some((name, dirs)) = parts.split_last() else {
                continue;
            };
            if dirs.iter().any(|d| d.eq_ignore_ascii_case("__MACOSX")) {
                continue;
            }
            let mut d = &mut root;
            for part in dirs {
                d = d.dirs.entry((*part).to_string()).or_default();
            }
            d.files.insert((*name).to_string(), bytes);
        }
        Ok(root)
    }

    fn has_content(&self) -> bool {
        self.files
            .keys()
            .any(|n| matches!(FileKind::of(n), FileKind::Content | FileKind::Thumbnails))
    }

    /// Whether this directory or one below it holds content (an explicit stack, not
    /// recursion).
    fn has_content_below(&self) -> bool {
        let mut stack = vec![self];
        while let Some(d) = stack.pop() {
            if d.has_content() {
                return true;
            }
            stack.extend(d.dirs.values());
        }
        false
    }

    /// The path of the tree's top, skipping wrapper directories (no content or manifest
    /// here, exactly one sub-directory, holding content somewhere and not named
    /// `Microsoft Kids`).
    fn top_path(&self) -> Vec<String> {
        let mut path = Vec::new();
        let mut d = self;
        loop {
            let manifest = d
                .files
                .keys()
                .any(|n| n.eq_ignore_ascii_case("products.tsv"));
            if d.has_content() || manifest || d.dirs.len() != 1 {
                return path;
            }
            let Some((name, child)) = d.dirs.iter().next() else {
                return path;
            };
            if !child.has_content_below() || KIDS_DIR.iter().any(|k| name.eq_ignore_ascii_case(k)) {
                return path;
            }
            path.push(name.clone());
            d = child;
        }
    }

    fn at_mut(&mut self, path: &[String]) -> &mut Dir {
        let mut d = self;
        for p in path {
            d = d.dirs.entry(p.clone()).or_default();
        }
        d
    }

    fn child_named(&mut self, names: &[&str]) -> Option<String> {
        self.dirs
            .keys()
            .find(|k| names.iter().any(|n| k.eq_ignore_ascii_case(n)))
            .cloned()
    }
}

/// One product directory found in a tree.
pub struct ProductFiles {
    /// Product name (the directory's name, or `3D Movie Maker`).
    pub name: String,
    /// The directory's own name (matched against registrations).
    pub dir_name: String,
    /// Its content files.
    pub source: OnceSource,
    /// The directory's own `products.tsv` (a content pack's registration), if any.
    pub manifest: Option<String>,
}

fn product(name: String, dir_name: String, dir: Dir) -> ProductFiles {
    let mut source = OnceSource::new(dir_name.clone());
    let mut manifest = None;
    for (n, bytes) in dir.files {
        if n.eq_ignore_ascii_case("products.tsv") {
            manifest = Some(String::from_utf8_lossy(&bytes).into_owned());
        } else if is_content_file(&n) {
            source.insert(n, bytes);
        }
    }
    ProductFiles {
        name,
        dir_name,
        source,
        manifest,
    }
}

/// The product directories of a tree, in search order (3D Movie Maker first), and
/// whether the tree's top is itself the only product directory (then an unregistered
/// name is taken to be 3D Movie Maker, as for [`open_dir`](crate::Library::open_dir)).
pub fn group_products(
    files: impl IntoIterator<Item = (String, Vec<u8>)>,
) -> Result<(Vec<ProductFiles>, bool)> {
    let mut root = Dir::build(files)?;
    let path = root.top_path();
    let top = root.at_mut(&path);
    let top_name = path.last().cloned().unwrap_or_default();
    if top.has_content() {
        let dir = std::mem::take(top);
        return Ok((vec![product(top_name.clone(), top_name, dir)], true));
    }
    let kids = match top.child_named(&KIDS_DIR) {
        Some(k) => top.dirs.get_mut(&k).unwrap_or_else(|| unreachable!()),
        None => top,
    };
    let mut out = Vec::new();
    if let Some(name) = kids.child_named(&PRODUCT_3DMM)
        && kids.dirs.get(&name).is_some_and(Dir::has_content)
        && let Some(dir) = kids.dirs.remove(&name)
    {
        out.push(product("3D Movie Maker".into(), name, dir));
    }
    for (name, dir) in std::mem::take(&mut kids.dirs) {
        if dir.has_content() {
            out.push(product(name.clone(), name, dir));
        }
    }
    if out.is_empty() {
        return Err(Error::not_found(
            "no 3D Movie Maker content (*.3cn / *.3th) in these files",
        ));
    }
    Ok((out, false))
}

/// The text of a `products.tsv` at the tree's top (after wrapper directories) or at its
/// very top, if there is one (`None` too for a tree [`group_products`] refuses).
pub fn top_manifest(files: &[(String, Vec<u8>)]) -> Option<String> {
    let tops: Vec<Vec<String>> = {
        let names = files.iter().map(|(p, _)| (p.clone(), Vec::new()));
        vec![Vec::new(), Dir::build(names).ok()?.top_path()]
    };
    files.iter().find_map(|(p, bytes)| {
        let parts = components(p)?;
        let (name, dirs) = parts.split_last()?;
        let at_top = tops
            .iter()
            .any(|t| t.len() == dirs.len() && t.iter().zip(dirs).all(|(a, b)| a == b));
        (at_top && name.eq_ignore_ascii_case("products.tsv"))
            .then(|| String::from_utf8_lossy(bytes).into_owned())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files(paths: &[&str]) -> Vec<(String, Vec<u8>)> {
        paths
            .iter()
            .map(|p| ((*p).to_string(), p.as_bytes().to_vec()))
            .collect()
    }

    fn dirs(paths: &[&str]) -> (Vec<(String, String, Vec<String>)>, bool) {
        let (g, direct) = group_products(files(paths)).unwrap();
        let g = g
            .into_iter()
            .map(|p| (p.name, p.dir_name, p.source.list().unwrap()))
            .collect();
        (g, direct)
    }

    #[test]
    fn once_source_hands_over() {
        let mut s = OnceSource::new("t");
        s.insert("a.3cn", vec![1, 2]);
        assert_eq!(s.unread_bytes(), 2);
        assert_eq!(s.read("a.3cn").unwrap(), [1, 2]);
        assert!(s.read("a.3cn").is_err());
        assert!(s.read("b.3cn").is_err());
        assert_eq!(s.list().unwrap(), ["a.3cn"]);
        assert_eq!(s.unread_bytes(), 0);
    }

    #[test]
    fn paths() {
        assert_eq!(components("a/./b\\c.3cn"), Some(vec!["a", "b", "c.3cn"]));
        assert_eq!(components("/x/y"), Some(vec!["x", "y"]));
        assert_eq!(components("C:\\x"), Some(vec!["x"]));
        assert_eq!(components("a/../b"), None);
        assert!(is_content_file("x/TMPLS.3CN") && is_content_file("products.tsv"));
        assert!(!is_content_file("a.avi") && !is_content_file("m.3mm"));
    }

    #[test]
    fn flat_and_wrapped_trees_are_direct() {
        let (g, direct) = dirs(&["tmpls.3cn", "actor.3th", "x.avi", "a.3mm"]);
        assert!(direct);
        assert_eq!(g[0].2, ["actor.3th", "tmpls.3cn"], "only content files");
        let (g, direct) = dirs(&[
            "content-files/tmpls.3cn",
            "content-files/sub/readme.txt",
            "__MACOSX/content-files/._tmpls.3cn",
        ]);
        assert!(direct);
        assert_eq!(g[0].1, "content-files");
        let (_, direct) = dirs(&["pick/inner/tmpls.3cn", "pick/notes.txt"]);
        assert!(
            direct,
            "files beside a single directory don't stop the descent"
        );
    }

    #[test]
    fn product_trees() {
        let (g, direct) = dirs(&[
            "Microsoft Kids/Other/o.3cn",
            "Microsoft Kids/3DMOVIE/tmpls.3cn",
            "Microsoft Kids/Empty/x.txt",
        ]);
        assert!(!direct);
        let names: Vec<_> = g.iter().map(|p| (p.0.as_str(), p.1.as_str())).collect();
        assert_eq!(names, [("3D Movie Maker", "3DMOVIE"), ("Other", "Other")]);
        let (g, _) = dirs(&["top/3D Movie Maker/a.3th", "top/Playdo/b.3cn"]);
        assert_eq!(g.len(), 2);
        assert!(group_products(files(&["a.txt", "b/c.avi"])).is_err());
    }

    #[test]
    fn manifest_at_the_top() {
        let mut f = files(&["w/products.tsv", "w/MSKIDS/3DMOVIE/a.3cn"]);
        f[0].1 = b"3\tPlaydo/Playdo\n".to_vec();
        assert_eq!(top_manifest(&f).as_deref(), Some("3\tPlaydo/Playdo\n"));
        let f = files(&["w/x/products.tsv", "w/MSKIDS/3DMOVIE/a.3cn"]);
        assert_eq!(top_manifest(&f), None);
    }

    fn nested(depth: usize, file: &str) -> String {
        let mut p = "d/".repeat(depth);
        p.push_str(file);
        p
    }

    #[test]
    fn deep_trees_are_refused_not_walked() {
        // At the limit: fine (the file is one component).
        let ok = nested(MAX_PATH_DEPTH - 1, "tmpls.3cn");
        let (g, direct) = group_products(vec![(ok, vec![1])]).unwrap();
        assert!(direct && g[0].source.list().unwrap() == ["tmpls.3cn"]);
        // One deeper: a clean error.
        let deep = nested(MAX_PATH_DEPTH, "tmpls.3cn");
        let e = group_products(vec![(deep.clone(), vec![1])]).err().unwrap();
        assert!(e.to_string().contains("deeper than"), "{e}");
        assert!(check_paths([deep.as_str()]).is_err());
        assert_eq!(top_manifest(&[(deep, vec![])]), None);
        // Far deeper (a stack overflow before the limit): still just an error, quickly.
        let very = nested(200_000, "products.tsv");
        assert!(group_products(vec![(very.clone(), vec![])]).is_err());
        assert_eq!(top_manifest(&[(very, vec![])]), None);
    }

    #[test]
    fn too_many_files_are_refused() {
        let names: Vec<String> = (0..=MAX_FILES).map(|i| format!("{i}.3cn")).collect();
        assert!(check_paths(names.iter().map(String::as_str).take(MAX_FILES)).is_ok());
        let e = check_paths(names.iter().map(String::as_str)).unwrap_err();
        assert!(e.to_string().contains("more than"), "{e}");
    }
}
