//! Where the apps find 3D Movie Maker's content, and the small settings file that
//! remembers it.
//!
//! [`locate`] tries, in order:
//!
//! 1. paths given on the command line (`--content PATH`, repeatable: the first is the
//!    content, the others content packs);
//! 2. `$MM_CONTENT_DIR`;
//! 3. `content = PATH` in the settings file ([`Settings`]);
//! 4. next to the programs ([`app_dir`]): an ISO image (`*.iso`), a `content` folder (or
//!    an ISO in it), a `3DMOVIE`, `3D Movie Maker`, `Microsoft Kids` or `content-files`
//!    folder, or content files right there;
//! 5. a 3D Movie Maker CD in a drive (`D:\3DMOVIE`; `/media/$USER/*`, `/run/media/$USER/*`,
//!    `/mnt/*`, `/cdrom` on Linux; `/Volumes/*` on macOS) or an installed copy
//!    (`Program Files\Microsoft Kids\3D Movie Maker`).
//!
//! Each path may be a folder (a CD's root, an installed `3D Movie Maker` or `Microsoft
//! Kids` folder, McZee's Cut's `content-files`) or an ISO image of the CD
//! ([`Library::open_path`]).
//!
//! The settings file is `3dmm-rs-settings.txt` next to the programs when that folder is
//! writable or already has one (portable mode), else `settings.txt` in the OS's config
//! folder (`%APPDATA%\3dmm-rs`, `~/Library/Application Support/3dmm-rs`,
//! `$XDG_CONFIG_HOME/3dmm-rs` or `~/.config/3dmm-rs`). `$MM_SETTINGS` names another file.

use std::path::{Path, PathBuf};

use crate::Library;

/// The portable settings file's name, next to the programs.
pub const SETTINGS_FILE: &str = "3dmm-rs-settings.txt";

/// The folder holding the programs: the executable's folder, or for a macOS app bundle
/// (`X.app/Contents/MacOS/x`) the folder holding the bundle.
pub fn app_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?.to_path_buf();
    Some(bundle_parent(&dir).unwrap_or(dir))
}

/// `X.app/Contents/MacOS` → the folder holding `X.app`.
fn bundle_parent(dir: &Path) -> Option<PathBuf> {
    let contents = dir.parent()?;
    let app = contents.parent()?;
    let is_bundle = dir.file_name()? == "MacOS"
        && contents.file_name()? == "Contents"
        && app
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("app"));
    is_bundle.then(|| app.parent().map(Path::to_path_buf))?
}

/// The OS's per-user config folder for 3dmm-rs.
pub fn config_dir() -> Option<PathBuf> {
    let env = |k: &str| {
        std::env::var_os(k)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    let base = if cfg!(windows) {
        env("APPDATA")?
    } else if cfg!(target_os = "macos") {
        env("HOME")?.join("Library").join("Application Support")
    } else {
        env("XDG_CONFIG_HOME").or_else(|| env("HOME").map(|h| h.join(".config")))?
    };
    Some(base.join("3dmm-rs"))
}

/// Whether files can be created in `dir` (tried, then removed).
fn writable(dir: &Path) -> bool {
    // A unique-enough name without `std::process::id`, which panics on WASI.
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    let probe = dir.join(format!(".3dmm-rs-write-test-{nanos:09}"));
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
    {
        Ok(f) => {
            drop(f);
            let _ = std::fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

/// Remembered choices: `key = value` lines, `#` comments; unknown keys are kept.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Settings {
    /// The content: a folder or an ISO image.
    pub content: Option<PathBuf>,
    /// Where the players list movies from.
    pub movies: Option<PathBuf>,
    /// A General MIDI SoundFont (`.sf2`).
    pub soundfont: Option<PathBuf>,
    /// Other lines, kept as they were.
    other: Vec<String>,
    /// The file these came from (and are saved to), if any.
    file: Option<PathBuf>,
}

impl Settings {
    /// Parse a settings file's text.
    pub fn parse(text: &str) -> Settings {
        let mut s = Settings::default();
        for line in text.lines() {
            let t = line.trim();
            let kv = (!t.starts_with('#'))
                .then(|| t.split_once('='))
                .flatten()
                .map(|(k, v)| (k.trim(), v.trim()));
            match kv {
                Some(("content", v)) if !v.is_empty() => s.content = Some(v.into()),
                Some(("movies", v)) if !v.is_empty() => s.movies = Some(v.into()),
                Some(("soundfont", v)) if !v.is_empty() => s.soundfont = Some(v.into()),
                Some(("content" | "movies" | "soundfont", _)) => {}
                _ if !t.is_empty() => s.other.push(line.to_string()),
                _ => {}
            }
        }
        s
    }

    /// The file's text.
    pub fn to_text(&self) -> String {
        let mut out = String::from(
            "# 3dmm-rs settings (https://github.com/porty/3dmm-rs). Paths may be folders or\n\
             # ISO images; delete a line to forget it.\n",
        );
        for l in &self.other {
            if !l.trim_start().starts_with("# 3dmm-rs settings")
                && !l.trim_start().starts_with("# ISO images;")
            {
                out += l;
                out.push('\n');
            }
        }
        for (k, v) in [
            ("content", &self.content),
            ("movies", &self.movies),
            ("soundfont", &self.soundfont),
        ] {
            if let Some(v) = v {
                out += &format!("{k} = {}\n", v.display());
            }
        }
        out
    }

    /// Where settings are read from, in order: `$MM_SETTINGS`, the portable file, the
    /// config folder's file.
    pub fn search_paths() -> Vec<PathBuf> {
        if let Some(p) = std::env::var_os("MM_SETTINGS").filter(|v| !v.is_empty()) {
            return vec![PathBuf::from(p)];
        }
        let mut v = Vec::new();
        v.extend(app_dir().map(|d| d.join(SETTINGS_FILE)));
        v.extend(config_dir().map(|d| d.join("settings.txt")));
        v
    }

    /// The settings in the first file of [`search_paths`](Self::search_paths) that
    /// exists (defaults when none does).
    pub fn load() -> Settings {
        for p in Self::search_paths() {
            if let Ok(text) = std::fs::read_to_string(&p) {
                let mut s = Settings::parse(&text);
                s.file = Some(p);
                return s;
            }
        }
        Settings::default()
    }

    /// The file these were read from, if any.
    pub fn file(&self) -> Option<&Path> {
        self.file.as_deref()
    }

    /// Where [`save`](Self::save) writes: the file they came from, else `$MM_SETTINGS`,
    /// else next to the programs when that folder is writable (portable), else the config
    /// folder.
    pub fn save_path(&self) -> Option<PathBuf> {
        if let Some(f) = &self.file {
            return Some(f.clone());
        }
        if let Some(p) = std::env::var_os("MM_SETTINGS").filter(|v| !v.is_empty()) {
            return Some(PathBuf::from(p));
        }
        if let Some(d) = app_dir().filter(|d| writable(d)) {
            return Some(d.join(SETTINGS_FILE));
        }
        config_dir().map(|d| d.join("settings.txt"))
    }

    /// Write the settings; returns the file.
    pub fn save(&mut self) -> Result<PathBuf, String> {
        let path = self
            .save_path()
            .ok_or("no folder for the settings file (no HOME or APPDATA)")?;
        if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        std::fs::write(&path, self.to_text()).map_err(|e| format!("{}: {e}", path.display()))?;
        self.file = Some(path.clone());
        Ok(path)
    }

    /// Remember `content` (and save). Returns the settings file.
    pub fn remember_content(path: &Path) -> Result<PathBuf, String> {
        let mut s = Settings::load();
        s.content = Some(absolute(path));
        s.save()
    }
}

fn absolute(p: &Path) -> PathBuf {
    std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf())
}

/// How the content was found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Origin {
    /// `--content`.
    Argument,
    /// `$MM_CONTENT_DIR`.
    Environment,
    /// The settings file.
    Settings(PathBuf),
    /// Next to the programs.
    BesideApp,
    /// A CD in a drive or an installed copy.
    Detected,
}

/// Content found by [`locate`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Located {
    /// The content: a folder or an ISO image.
    pub path: PathBuf,
    /// Content packs and add-ons (further `--content` paths).
    pub extra: Vec<PathBuf>,
    pub origin: Origin,
}

impl Located {
    /// Open the library: [`Library::open_path`] on the content, then each extra path
    /// and `$MM_EXTRA_CONTENT`'s.
    pub fn open(&self) -> Result<Library, String> {
        let mut lib =
            Library::open_path(&self.path).map_err(|e| format!("{}: {e}", self.path.display()))?;
        for p in &self.extra {
            lib.add_path(p)
                .map_err(|e| format!("{}: {e}", p.display()))?;
        }
        lib.add_env_extras().map_err(|e| e.to_string())?;
        Ok(lib)
    }

    /// Where it came from, for messages: `D:\ (a CD in a drive)`.
    pub fn describe(&self) -> String {
        let how = match &self.origin {
            Origin::Argument => "--content".to_string(),
            Origin::Environment => "MM_CONTENT_DIR".to_string(),
            Origin::Settings(f) => format!("remembered in {}", f.display()),
            Origin::BesideApp => "next to the program".to_string(),
            Origin::Detected => "found on this computer".to_string(),
        };
        format!("{} ({how})", self.path.display())
    }
}

/// Whether `path` holds 3D Movie Maker content: a folder [`find_product_dirs`]
/// accepts, or an ISO image with a product directory.
///
/// [`find_product_dirs`]: crate::find_product_dirs
pub fn looks_like_content(path: &Path) -> bool {
    if path.is_dir() {
        return crate::find_product_dirs(path).is_ok();
    }
    is_iso_file(path)
        && crate::iso::open_image(path).is_ok_and(|img| {
            let g = img.lock().unwrap_or_else(|e| e.into_inner());
            crate::iso::product_dirs(&g).is_ok()
        })
}

/// Whether `path` is a file named `*.iso`.
fn is_iso_file(path: &Path) -> bool {
    path.is_file()
        && path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("iso"))
}

/// The entries of `dir`, sorted (none when it can't be read).
fn children(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|rd| rd.flatten().map(|e| e.path()).collect())
        .unwrap_or_default();
    v.sort();
    v
}

/// Folder names that hold content when found next to the programs.
const CONTENT_DIRS: [&str; 6] = [
    "content",
    "3DMOVIE",
    "3D Movie Maker",
    "Microsoft Kids",
    "MSKIDS",
    "content-files",
];

/// Content next to the programs, in the order [`locate`] tries them.
pub fn beside_app() -> Vec<PathBuf> {
    let Some(dir) = app_dir() else {
        return Vec::new();
    };
    beside(&dir)
}

fn beside(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let named = |d: &Path, names: &[&str]| -> Vec<PathBuf> {
        children(d)
            .into_iter()
            .filter(|p| {
                p.is_dir()
                    && p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| names.iter().any(|w| n.eq_ignore_ascii_case(w)))
            })
            .collect()
    };
    let isos =
        |d: &Path| -> Vec<PathBuf> { children(d).into_iter().filter(|p| is_iso_file(p)).collect() };
    out.extend(isos(dir));
    for content in named(dir, &["content"]) {
        out.extend(isos(&content));
        out.push(content);
    }
    out.extend(named(dir, &CONTENT_DIRS[1..]));
    out.push(dir.to_path_buf());
    out
}

/// Where a 3D Movie Maker CD may be mounted, or a copy installed.
pub fn detect_candidates() -> Vec<PathBuf> {
    let mut out = Vec::new();
    if cfg!(windows) {
        for letter in b'C'..=b'Z' {
            let root = PathBuf::from(format!("{}:\\", letter as char));
            if root.join("3DMOVIE").is_dir() {
                out.push(root);
            }
        }
        let mut program_files: Vec<PathBuf> = ["ProgramFiles(x86)", "ProgramFiles", "ProgramW6432"]
            .iter()
            .filter_map(|k| std::env::var_os(k).map(PathBuf::from))
            .collect();
        program_files.dedup();
        for pf in program_files {
            let p = pf.join("Microsoft Kids").join("3D Movie Maker");
            if p.is_dir() && !out.contains(&p) {
                out.push(p);
            }
        }
    } else {
        let user = std::env::var_os("USER").map(PathBuf::from);
        let mut mounts: Vec<PathBuf> = Vec::new();
        if cfg!(target_os = "macos") {
            mounts.push("/Volumes".into());
        } else {
            if let Some(u) = &user {
                mounts.push(Path::new("/media").join(u));
                mounts.push(Path::new("/run/media").join(u));
            }
            mounts.push("/media".into());
            mounts.push("/mnt".into());
        }
        let mut roots: Vec<PathBuf> = mounts.iter().flat_map(|m| children(m)).collect();
        if !cfg!(target_os = "macos") {
            roots.push("/cdrom".into());
        }
        for r in roots {
            let has_3dmovie = children(&r).iter().any(|c| {
                c.is_dir()
                    && c.file_name()
                        .is_some_and(|n| n.eq_ignore_ascii_case("3DMOVIE"))
            });
            if has_3dmovie && !out.contains(&r) {
                out.push(r);
            }
        }
    }
    out
}

/// Find the content (see the module documentation). `args` are the `--content` paths.
pub fn locate(args: &[PathBuf]) -> Result<Located, String> {
    if let Some((first, rest)) = args.split_first() {
        return Ok(Located {
            path: first.clone(),
            extra: rest.to_vec(),
            origin: Origin::Argument,
        });
    }
    if let Some(v) = std::env::var_os("MM_CONTENT_DIR").filter(|v| !v.is_empty()) {
        return Ok(Located {
            path: v.into(),
            extra: Vec::new(),
            origin: Origin::Environment,
        });
    }
    let settings = Settings::load();
    if let (Some(c), Some(f)) = (&settings.content, settings.file())
        && c.exists()
    {
        return Ok(Located {
            path: c.clone(),
            extra: Vec::new(),
            origin: Origin::Settings(f.to_path_buf()),
        });
    }
    let found = |paths: Vec<PathBuf>, origin: Origin| {
        paths
            .into_iter()
            .find(|p| looks_like_content(p))
            .map(|path| Located {
                path,
                extra: Vec::new(),
                origin,
            })
    };
    if let Some(l) = found(beside_app(), Origin::BesideApp) {
        return Ok(l);
    }
    if let Some(l) = found(detect_candidates(), Origin::Detected) {
        return Ok(l);
    }
    Err(not_found_message(&settings))
}

/// [`locate`], then [`Located::open`].
pub fn open_content(args: &[PathBuf]) -> Result<(Library, Located), String> {
    let loc = locate(args)?;
    let lib = loc
        .open()
        .map_err(|e| format!("3D Movie Maker content {}: {e}", loc.describe()))?;
    Ok((lib, loc))
}

/// What to tell someone whose content wasn't found.
pub fn not_found_message(settings: &Settings) -> String {
    let settings_file = settings
        .file()
        .map(Path::to_path_buf)
        .or_else(|| settings.save_path())
        .map_or_else(|| SETTINGS_FILE.to_string(), |p| p.display().to_string());
    let beside = app_dir().map_or_else(|| "the programs".to_string(), |d| d.display().to_string());
    let example = if cfg!(windows) {
        "D:\\ or C:\\Games\\3DMOVIE.ISO"
    } else {
        "/media/cdrom or ~/3DMOVIE.ISO"
    };
    let stale = settings
        .content
        .as_ref()
        .filter(|c| !c.exists())
        .map(|c| {
            format!(
                "The remembered content, {}, is not there any more.\n",
                c.display()
            )
        })
        .unwrap_or_default();
    format!(
        "3D Movie Maker's content was not found. {stale}These programs need the files from \
         the original 3D Movie Maker CD: the CD itself, an ISO image of it, or an installed \
         3D Movie Maker folder. Tell them where it is with any of:\n\
         \x20 --content PATH        a folder or an .iso (for example {example})\n\
         \x20 MM_CONTENT_DIR=PATH   the environment variable\n\
         \x20 content = PATH        a line in {settings_file} (the GUI apps write it when you pick the content)\n\
         \x20 or put the .iso, or a folder named \"content\" holding it, next to the programs in {beside}."
    )
}

/// Where a listed movie is.
#[derive(Clone)]
pub enum MovieRef {
    /// A file.
    File(PathBuf),
    /// A file in an ISO image.
    Iso {
        image: crate::iso::SharedImage<std::fs::File>,
        path: String,
    },
}

impl std::fmt::Debug for MovieRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            MovieRef::File(p) => write!(f, "File({})", p.display()),
            MovieRef::Iso { path, .. } => write!(f, "Iso({path})"),
        }
    }
}

impl MovieRef {
    /// Read the movie, refusing anything larger than `max` bytes.
    pub fn read(&self, max: u64) -> Result<Vec<u8>, String> {
        match self {
            MovieRef::File(p) => {
                use std::io::Read as _;
                let f = std::fs::File::open(p).map_err(|e| format!("{}: {e}", p.display()))?;
                let mut bytes = Vec::new();
                f.take(max + 1)
                    .read_to_end(&mut bytes)
                    .map_err(|e| format!("{}: {e}", p.display()))?;
                if bytes.len() as u64 > max {
                    return Err(format!("{}: larger than {} MB", p.display(), max >> 20));
                }
                Ok(bytes)
            }
            MovieRef::Iso { image, path } => {
                let mut img = image.lock().unwrap_or_else(|e| e.into_inner());
                let e = img
                    .find(path)
                    .cloned()
                    .ok_or_else(|| format!("{path}: not in the image"))?;
                if u64::from(e.size) > max {
                    return Err(format!("{path}: larger than {} MB", max >> 20));
                }
                img.read(&e).map_err(|e| format!("{path}: {e}"))
            }
        }
    }

    /// The file path, for a movie on disk.
    pub fn path(&self) -> Option<&Path> {
        match self {
            MovieRef::File(p) => Some(p),
            MovieRef::Iso { .. } => None,
        }
    }
}

/// A movie to list: its name (no extension), the folder it is in, and where it is.
#[derive(Clone, Debug)]
pub struct MovieEntry {
    pub name: String,
    pub folder: String,
    pub source: MovieRef,
}

fn is_movie(p: &Path) -> bool {
    p.extension().is_some_and(|x| x.eq_ignore_ascii_case("3mm"))
}

/// The `*.3mm` files under `dir`, at most 8 folders deep.
pub fn movies_in_dir(dir: &Path) -> Vec<MovieEntry> {
    fn walk(dir: &Path, depth: u32, out: &mut Vec<MovieEntry>) {
        for p in children(dir) {
            let name = p
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            if p.is_dir() {
                if depth < 8 && !name.starts_with('.') {
                    walk(&p, depth + 1, out);
                }
            } else if is_movie(&p) {
                out.push(MovieEntry {
                    name: p
                        .file_stem()
                        .map_or(name.clone(), |s| s.to_string_lossy().into_owned()),
                    folder: dir
                        .file_name()
                        .map(|s| s.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                    source: MovieRef::File(p),
                });
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, 0, &mut out);
    out
}

/// The sample movies that come with the content: `SAMPLES/*.3MM` in an ISO image, or
/// in the `SAMPLES` folder of a CD's root (the content's folder or its parent).
pub fn sample_movies(content: &Path) -> Vec<MovieEntry> {
    if content.is_file() {
        let Ok(image) = crate::iso::open_image(content) else {
            return Vec::new();
        };
        let paths = crate::iso::movies(&image.lock().unwrap_or_else(|e| e.into_inner()));
        return paths
            .into_iter()
            .map(|path| {
                let (folder, file) = path.rsplit_once('/').unwrap_or(("", &path));
                MovieEntry {
                    name: file.rsplit_once('.').map_or(file, |(n, _)| n).to_string(),
                    folder: folder.rsplit('/').next().unwrap_or("").to_string(),
                    source: MovieRef::Iso {
                        image: image.clone(),
                        path: path.clone(),
                    },
                }
            })
            .collect();
    }
    let mut out = Vec::new();
    for root in [Some(content), content.parent()].into_iter().flatten() {
        for c in children(root) {
            if c.is_dir()
                && c.file_name()
                    .is_some_and(|n| n.eq_ignore_ascii_case("SAMPLES"))
            {
                out.extend(movies_in_dir(&c));
            }
        }
        if !out.is_empty() {
            break;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_round_trip_and_keep_other_lines() {
        let s = Settings::parse("# mine\ncontent = D:\\\nfoo = bar\nmovies=\n");
        assert_eq!(s.content.as_deref(), Some(Path::new("D:\\")));
        assert_eq!(s.movies, None);
        let text = s.to_text();
        assert!(text.contains("content = D:\\\n") && text.contains("foo = bar"));
        assert_eq!(Settings::parse(&text).content, s.content);
        assert_eq!(
            Settings::parse(&Settings::parse(&text).to_text()).to_text(),
            text
        );
    }

    #[test]
    fn bundles_live_beside_the_cli_tools() {
        assert_eq!(
            bundle_parent(Path::new("/x/3dmm-rs/Movie Player.app/Contents/MacOS")),
            Some(PathBuf::from("/x/3dmm-rs"))
        );
        assert_eq!(bundle_parent(Path::new("/x/3dmm-rs")), None);
        assert_eq!(bundle_parent(Path::new("/x/Contents/MacOS")), None);
    }

    fn scratch(name: &str) -> PathBuf {
        let base = std::env::var_os("CARGO_TARGET_TMPDIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/tmp"));
        // No process id: `std::process::id` panics on WASI. Each test has its own name.
        let d = base.join(format!("locate-{name}"));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn finds_content_beside_the_programs() {
        let d = scratch("beside");
        assert!(beside(&d).iter().all(|p| !looks_like_content(p)));
        // An ISO of the CD, next to the programs.
        let iso = mm_iso::write::build(
            "3DMOVIE",
            &[
                ("3DMOVIE/TMPLS.3CN", b"x".to_vec()),
                ("SAMPLES/JUNGLE.3MM", b"movie".to_vec()),
            ],
            false,
        );
        std::fs::write(d.join("3DMOVIE.ISO"), iso).unwrap();
        std::fs::create_dir_all(d.join("content/3DMOVIE")).unwrap();
        std::fs::write(d.join("content/3DMOVIE/tmpls.3cn"), b"x").unwrap();
        let found: Vec<PathBuf> = beside(&d)
            .into_iter()
            .filter(|p| looks_like_content(p))
            .collect();
        assert_eq!(found[0], d.join("3DMOVIE.ISO"));
        assert!(found.contains(&d.join("content")));
        let movies = sample_movies(&found[0]);
        assert_eq!(movies.len(), 1);
        assert_eq!(
            (movies[0].name.as_str(), movies[0].folder.as_str()),
            ("JUNGLE", "SAMPLES")
        );
        assert_eq!(movies[0].source.read(1 << 20).unwrap(), b"movie");
        assert!(movies[0].source.read(2).is_err());
        // A CD copied to disk: SAMPLES beside 3DMOVIE.
        std::fs::create_dir_all(d.join("content/SAMPLES")).unwrap();
        std::fs::write(d.join("content/SAMPLES/A.3MM"), b"a").unwrap();
        assert_eq!(sample_movies(&d.join("content")).len(), 1);
        assert_eq!(sample_movies(&d.join("content/3DMOVIE")).len(), 1);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn the_message_names_every_way() {
        let m = not_found_message(&Settings::default());
        for w in [
            "--content",
            "MM_CONTENT_DIR",
            "content = ",
            "ISO",
            "next to the programs",
        ] {
            assert!(m.contains(w), "{w}: {m}");
        }
    }
}
