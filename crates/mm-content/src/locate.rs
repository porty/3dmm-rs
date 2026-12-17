//! Where the apps find 3D Movie Maker's content, and the small settings file that
//! remembers it.
//!
//! [`locate`] goes through these in order and takes the first one there is:
//!
//! 1. paths given on the command line (`--content PATH`, repeatable: the first is the
//!    content, the others content packs), used as given: a wrong one is an error, not a
//!    reason to look elsewhere;
//! 2. `$MM_CONTENT_DIR`, likewise used as given;
//! 3. `content = PATH` in the settings file ([`Settings`]), skipped when that path is
//!    gone (a CD taken out, a moved folder);
//! 4. next to the programs ([`app_dir`]): an ISO image (`*.iso`), a `content` folder (or
//!    an ISO in it), a `3DMOVIE`, `3D Movie Maker`, `Microsoft Kids` or `content-files`
//!    folder, or content files right there, the first that holds content;
//! 5. a 3D Movie Maker CD in a drive or an installed copy ([`detect_candidates`]), the
//!    first that holds content. The GUI apps leave this step out ([`locate_known`]) and
//!    offer what it finds in their content picker instead.
//!
//! Each path may be a folder (a CD's root, an installed `3D Movie Maker` or `Microsoft
//! Kids` folder, McZee's Cut's `content-files`) or an ISO image of the CD
//! ([`Library::open_path`]).
//!
//! The settings file is `3dmm-rs-settings.txt` next to the programs when that folder is
//! a portable install: it has the file already, or the zip's `PORTABLE.txt`. Otherwise,
//! or when that folder can't be written to, it is `settings.txt` in the OS's config folder
//! (`%APPDATA%\3dmm-rs`, `~/Library/Application Support/3dmm-rs`, `$XDG_CONFIG_HOME/3dmm-rs`
//! or `~/.config/3dmm-rs`). `$MM_SETTINGS` names another file. Once written, the file
//! stays where it is (it is read from there first), even if the programs' folder becomes
//! writable later. In the file, `~` is the home folder, and relative paths are relative
//! to the file's own folder; paths inside that folder are written that way, so a portable
//! folder can be moved with its content in it.

use std::path::{Path, PathBuf};

use crate::{Edition, EditionChoice, EditionUse, Library};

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

/// The file marking a portable install (it comes in the release zips).
pub const PORTABLE_MARKER: &str = "PORTABLE.txt";

/// Whether `dir` is a portable install: it has a settings file or `PORTABLE.txt`. (Any
/// writable folder is not enough: `~/.cargo/bin` is one.)
fn is_portable(dir: &Path) -> bool {
    dir.join(SETTINGS_FILE).is_file() || dir.join(PORTABLE_MARKER).is_file()
}

/// The home folder (`~` in the settings file).
fn home_dir() -> Option<PathBuf> {
    let var = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    std::env::var_os(var)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

/// A path from the settings file: `~` expanded, then relative to the file's folder `base`.
fn resolve(value: &Path, base: Option<&Path>) -> PathBuf {
    let text = value.to_string_lossy();
    let expanded = if text == "~" {
        home_dir()
    } else {
        text.strip_prefix("~/")
            .or_else(|| text.strip_prefix("~\\"))
            .and_then(|rest| home_dir().map(|h| h.join(rest)))
    };
    let p = expanded.unwrap_or_else(|| value.to_path_buf());
    match base {
        Some(b) if p.is_relative() => b.join(p),
        _ => p,
    }
}

/// A Windows drive-relative path: a drive letter and `:` with no separator after it.
/// `Some(true)` for the drive alone (`D:`), `Some(false)` with more (`C:foo`).
fn drive_relative(text: &str) -> Option<bool> {
    let b = text.as_bytes();
    if b.len() < 2 || !b[0].is_ascii_alphabetic() || b[1] != b':' {
        return None;
    }
    match b.get(2) {
        None => Some(true),
        Some(b'\\' | b'/') => None,
        Some(_) => Some(false),
    }
}

/// A path as the settings file in folder `base` writes it: relative when it is inside
/// `base`, as given otherwise.
fn relative_to(p: &Path, base: Option<&Path>) -> PathBuf {
    let Some(base) = base else {
        return p.to_path_buf();
    };
    match p.strip_prefix(base) {
        Ok(r) if r.as_os_str().is_empty() => PathBuf::from("."),
        Ok(r) => r.to_path_buf(),
        Err(_) => p.to_path_buf(),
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
    /// The file these came from, if any.
    file: Option<PathBuf>,
    /// Values left out when read, and why.
    problems: Vec<String>,
}

/// The first lines of a new settings file.
const HEADER: &str = "# 3dmm-rs settings (https://github.com/porty/3dmm-rs). Paths may be \
                      folders or\n# ISO images; delete a line to forget it.\n";

/// How settings files are read and locked: `std::fs::read` and some seconds, but in tests.
struct Access<'a> {
    read: &'a mut dyn FnMut(&Path) -> std::io::Result<Vec<u8>>,
    /// How long to wait for another program's lock.
    lock_wait: std::time::Duration,
}

/// How long a write waits for another program's lock. One is held for the milliseconds of
/// a read and a write (half a second more where Windows blocks the rename): only a program
/// that hangs while it writes makes another wait this long, once for each change.
const WRITE_LOCK_WAIT: std::time::Duration = std::time::Duration::from_secs(10);
/// How long a read does, which can do without.
const READ_LOCK_WAIT: std::time::Duration = std::time::Duration::from_secs(2);

/// Runs `f`, on Windows again every 10 ms while another program has the file open in a way
/// that blocks it (a virus scanner, an editor): up to `in_use` times after a sharing or lock
/// violation, `denied` times after "access denied" (which may also be for good).
fn retry_blocked<T>(
    in_use: u32,
    denied: u32,
    mut f: impl FnMut() -> std::io::Result<T>,
) -> std::io::Result<T> {
    let mut tries = 0;
    loop {
        let r = f();
        let limit = match r.as_ref().err().and_then(std::io::Error::raw_os_error) {
            Some(32 | 33) if cfg!(windows) => in_use,
            Some(5) if cfg!(windows) => denied,
            _ => 0,
        };
        if tries >= limit {
            return r;
        }
        tries += 1;
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

/// A settings file's text: `None` when there is no such file, an error when there is one
/// that can't be read or isn't UTF-8 text (which nothing must be written over).
fn read_settings_file(path: &Path, io: &mut Access) -> Result<Option<String>, String> {
    match retry_blocked(20, 3, || (io.read)(path)) {
        Ok(bytes) => String::from_utf8(bytes)
            .map(Some)
            .map_err(|_| format!("{}: not a text file (UTF-8)", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

/// How often [`read_awaited`] looks again for a file that isn't there, 10 ms apart.
const MISSING_TRIES: u32 = 5;

/// [`read_settings_file`] where there are signs of a file: one that isn't there is looked
/// for again for a moment (an editor may be replacing it).
fn read_awaited(path: &Path, io: &mut Access) -> Result<Option<String>, String> {
    for _ in 0..MISSING_TRIES {
        let text = read_settings_file(path, io)?;
        if text.is_some() {
            return Ok(text);
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    read_settings_file(path, io)
}

/// A key [`Settings::update_values`] takes: a plain word (letters, digits, `.`, `_`, `-`),
/// not one of the three paths.
fn plain_key(key: &str) -> bool {
    let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-');
    !key.is_empty() && key.chars().all(plain) && !matches!(key, "content" | "movies" | "soundfont")
}

/// One line's value, kept to one line.
fn one_line(value: &str) -> String {
    let v: String = value.chars().filter(|c| !c.is_control()).collect();
    v.trim().to_string()
}

/// The key of a `key = value` line (not a comment). A byte-order mark before it (the first
/// line of a file saved by some Windows editors) isn't part of it.
fn line_key(line: &str) -> Option<&str> {
    let t = line.trim_start_matches('\u{feff}').trim();
    (!t.starts_with('#'))
        .then(|| t.split_once('='))
        .flatten()
        .map(|(k, _)| k.trim())
}

/// `text` with the `key = value` lines of `changes` set: the first line of each key is
/// replaced where it is, later ones are dropped, and keys not there yet are added at the
/// end. Every other line stays byte for byte (comments, blank lines, paths as written,
/// line endings, lines the reader rejected).
fn edit_values(text: &str, changes: &[(String, String)]) -> String {
    let mut done = vec![false; changes.len()];
    let mut out = String::with_capacity(text.len() + 64);
    for line in text.split_inclusive('\n') {
        let body = line.trim_end_matches(['\n', '\r']);
        let ending = &line[body.len()..];
        let hit = line_key(body).and_then(|k| changes.iter().position(|(c, _)| c == k));
        match hit {
            Some(i) if done[i] => {}
            Some(i) => {
                done[i] = true;
                let bom = if body.starts_with('\u{feff}') {
                    "\u{feff}"
                } else {
                    ""
                };
                out += &format!("{bom}{} = {}{ending}", changes[i].0, changes[i].1);
            }
            None => out += line,
        }
    }
    let crlf = text.contains("\r\n");
    for (i, (k, v)) in changes.iter().enumerate() {
        if !done[i] {
            if !out.is_empty() && !out.ends_with('\n') {
                out += if crlf { "\r\n" } else { "\n" };
            }
            out += &format!("{k} = {v}{}", if crlf { "\r\n" } else { "\n" });
        }
    }
    out
}

/// The file a write to `path` changes: a symbolic link's target, so the link stays a link
/// (also while there is no file there), else `path` itself. An error when that can't be
/// told (writing to `path` might replace a link).
///
/// Not `canonicalize(path)`: on Windows that opens the file and asks for its name, which is
/// no longer this one once another program has replaced it.
fn write_target(path: &Path) -> Result<PathBuf, String> {
    use std::io::ErrorKind;
    let mut p = path.to_path_buf();
    for _ in 0..40 {
        let shown = |e| format!("{}: {e}", p.display());
        match retry_blocked(20, 3, || std::fs::symlink_metadata(&p)) {
            Ok(m) if m.is_symlink() => {}
            Ok(_) => return Ok(p),
            Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
                return Ok(p);
            }
            Err(e) => return Err(shown(e)),
        }
        let link = std::fs::read_link(&p).map_err(shown)?;
        let dir = folder_of(&p);
        p = std::fs::canonicalize(dir)
            .unwrap_or_else(|_| dir.to_path_buf())
            .join(link);
    }
    Err(format!("{}: too many links", path.display()))
}

fn folder_of(path: &Path) -> &Path {
    path.parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

/// The lock file for `target`. These programs make it before they first write there, so
/// where there is none, none of them is replacing the settings file.
fn lock_path(target: &Path) -> PathBuf {
    folder_of(target).join(format!(".{}.lock", name_of(target)))
}

fn name_of(target: &Path) -> String {
    target
        .file_name()
        .map_or_else(|| "settings".into(), |n| n.to_string_lossy().into_owned())
}

/// Held while a settings file is read, changed and written, so two programs saving at once
/// don't lose one's change: an advisory lock on a `.NAME.lock` file beside it (never
/// replaced itself, unlike the settings file). An error when another program still holds it
/// after `wait`. Where no lock file can be made (a folder that can't be written to), or
/// locks aren't supported, there is none.
fn lock_settings(
    target: &Path,
    wait: std::time::Duration,
) -> Result<Option<std::fs::File>, String> {
    let Ok(file) = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(lock_path(target))
    else {
        return Ok(None);
    };
    let until = std::time::Instant::now() + wait;
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(Some(file)),
            Err(std::fs::TryLockError::Error(_)) => return Ok(None),
            Err(std::fs::TryLockError::WouldBlock) if std::time::Instant::now() >= until => {
                let shown = target.display();
                return Err(format!(
                    "{shown}: settings busy (another program is saving)"
                ));
            }
            Err(std::fs::TryLockError::WouldBlock) => {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        }
    }
}

/// The temporary files of [`write_atomic`] for `target`: of a program writing now, or left
/// by one that stopped mid-write.
fn temps(target: &Path) -> impl Iterator<Item = std::fs::DirEntry> {
    let prefix = format!(".{}.", name_of(target));
    let entries = std::fs::read_dir(folder_of(target)).into_iter().flatten();
    entries.flatten().filter(move |e| {
        let file = e.file_name();
        let file = file.to_string_lossy();
        file.starts_with(&prefix) && file.ends_with(".tmp")
    })
}

/// Removes the [`temps`] more than an hour old.
fn remove_stale_temps(target: &Path) {
    let hour = std::time::Duration::from_secs(3600);
    for e in temps(target) {
        let old = e
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age > hour);
        if old {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// A new file for writing, only its owner's; an error when there is one.
fn create_new(path: &Path) -> std::io::Result<std::fs::File> {
    let mut open = std::fs::OpenOptions::new();
    open.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut open, 0o600);
    open.open(path)
}

/// `text` in a new file at `target`, where hard links aren't supported (not atomic, but
/// never over a file that is there).
fn write_new(target: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    let mut f = create_new(target)?;
    let written = f.write_all(text.as_bytes()).and_then(|()| f.sync_all());
    drop(f);
    if written.is_err() {
        let _ = std::fs::remove_file(target);
    }
    written
}

/// Writes `text` to `target` (from [`write_target`]) whole or not at all: into a new file
/// beside it (only its owner can read it until it has the old file's permissions), then
/// renamed over it (which replaces it, on Windows too), so a crash or a full disk never
/// leaves half a file and a reader never sees one. A read-only file is refused rather than
/// replaced. Where the folder can't be written to but the file can (a single file mounted
/// into a container), it is written in place.
///
/// Without `replace`, for a file that isn't there: one that is after all is left as it is,
/// and the result is `false`. Take [`lock_settings`] around reading and writing.
fn write_atomic(target: &Path, text: &str, replace: bool) -> Result<bool, String> {
    use std::io::{ErrorKind, Write};
    use std::sync::atomic::{AtomicU32, Ordering};
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let shown = |e: &dyn std::fmt::Display| format!("{}: {e}", target.display());
    let old = match std::fs::metadata(target) {
        Ok(_) if !replace => return Ok(false),
        Err(e) if replace => return Err(shown(&e)),
        m => m.ok(),
    };
    // WASI has no permission bits: std reports every file there as read-only.
    if cfg!(not(target_os = "wasi")) && old.as_ref().is_some_and(|m| m.permissions().readonly()) {
        return Err(shown(&"the file is read-only"));
    }
    remove_stale_temps(target);
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    let mut tmp;
    let mut tries = 0;
    let mut file = loop {
        // Unique among this program's writes (the counter) and others' (the time).
        tmp = folder_of(target).join(format!(
            ".{}.{}-{stamp:08x}.tmp",
            name_of(target),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        match create_new(&tmp) {
            Ok(f) => break f,
            Err(e) if e.kind() == ErrorKind::AlreadyExists && tries < 16 => tries += 1,
            Err(e) if e.kind() == ErrorKind::PermissionDenied && replace => {
                return write_in_place(target, text)
                    .map(|()| true)
                    .map_err(|e| shown(&e));
            }
            Err(e) => return Err(format!("{}: {e}", tmp.display())),
        }
    };
    let written = file
        .write_all(text.as_bytes())
        .and_then(|()| file.sync_all())
        .and_then(|()| match &old {
            Some(m) if cfg!(not(target_os = "wasi")) => file.set_permissions(m.permissions()),
            _ => Ok(()),
        });
    drop(file);
    let done = written.and_then(|()| {
        if replace {
            return retry_blocked(50, 50, || std::fs::rename(&tmp, target));
        }
        // A rename would replace a file that is there; a link to the new one doesn't.
        match std::fs::hard_link(&tmp, target) {
            Err(e) if e.kind() != ErrorKind::AlreadyExists => write_new(target, text),
            r => r,
        }
    });
    if !replace || done.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    match done {
        Err(e) if !replace && e.kind() == ErrorKind::AlreadyExists => return Ok(false),
        r => r.map_err(|e| shown(&e))?,
    }
    // The rename itself is safe on disk once the folder is.
    #[cfg(unix)]
    if let Ok(d) = std::fs::File::open(folder_of(target)) {
        let _ = d.sync_all();
    }
    Ok(true)
}

/// The file rewritten where it is (not atomic): for a file whose folder can't be written.
fn write_in_place(target: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .truncate(true)
        .open(target)?;
    f.write_all(text.as_bytes())?;
    f.sync_all()
}

/// The lines a write sets, as `(key, value)`, for the settings file they go into.
type Changes<'a> = &'a dyn Fn(&Path) -> Vec<(String, String)>;

/// Sets `changes` in the file at `path`: `None` when there is no such file, else whether it
/// changed.
fn update_file(path: &Path, changes: Changes, io: &mut Access) -> Result<Option<bool>, String> {
    let target = write_target(path)?;
    // No sign of these programs having written here: no waiting, and no lock file made.
    if !lock_path(&target).exists()
        && read_settings_file(&target, io)?.is_none()
        && temps(&target).next().is_none()
    {
        return Ok(None);
    }
    let _lock = lock_settings(&target, io.lock_wait)?;
    // Read holding the lock: what another program wrote meanwhile is kept.
    match read_awaited(&target, io)? {
        Some(text) => write_changes(&target, &text, &changes(path)).map(Some),
        None => Ok(None),
    }
}

/// [`update_file`] where there was no file: writes a new one. When there is one after all,
/// changes that, or is an error if it still can't be read: it is never replaced by a new
/// one. The inner error: no file can be made here, another place may do.
fn create_file(
    path: &Path,
    changes: Changes,
    io: &mut Access,
) -> Result<Result<bool, String>, String> {
    let target = write_target(path)?;
    let dir = folder_of(&target);
    if let Err(e) = std::fs::create_dir_all(dir) {
        return Ok(Err(format!("{}: {e}", dir.display())));
    }
    let _lock = lock_settings(&target, io.lock_wait)?;
    let changes = changes(path);
    let mut text = read_settings_file(&target, io)?;
    if text.is_none() {
        match write_atomic(&target, &edit_values(HEADER, &changes), false) {
            Ok(false) => text = read_awaited(&target, io)?,
            written => return Ok(written),
        }
    }
    let text = text.ok_or_else(|| format!("{}: there, but can't be read", target.display()))?;
    write_changes(&target, &text, &changes).map(Ok)
}

/// Writes `text`, the file's, with `changes` made to it, if they change it; returns whether.
fn write_changes(target: &Path, text: &str, changes: &[(String, String)]) -> Result<bool, String> {
    let new = edit_values(text, changes);
    if new == text {
        return Ok(false);
    }
    write_atomic(target, &new, true)
}

/// Sets `changes` in the first of the files `paths` there is, else in a new one at the
/// first of `new_paths` that can be written. Returns the file and whether it changed.
///
/// A file not found while holding its lock was deleted (none of these programs is replacing
/// it), so the next of `paths` counts, as when reading: a lock file left behind doesn't
/// hold the place. One that can't be told (the lock is busy, reading fails) is an error,
/// not passed over: what went into a later file would be hidden by it.
fn update_in(
    paths: &[PathBuf],
    new_paths: &[PathBuf],
    changes: Changes,
    io: &mut Access,
) -> Result<(PathBuf, bool), String> {
    for path in paths {
        if let Some(changed) = update_file(path, changes, io)? {
            return Ok((path.clone(), changed));
        }
    }
    let mut err = String::from("no folder for the settings file (no HOME or APPDATA)");
    for path in new_paths {
        match create_file(path, changes, io)? {
            Ok(changed) => return Ok((path.clone(), changed)),
            Err(e) => err = e,
        }
    }
    Err(err)
}

impl Settings {
    /// Parse a settings file's text.
    pub fn parse(text: &str) -> Settings {
        let mut s = Settings::default();
        // A byte-order mark (some Windows editors write one) isn't the first key's.
        for line in text.trim_start_matches('\u{feff}').lines() {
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

    /// A remembered value other than the three paths, such as an app's preference
    /// (`player.speed = 2`): the value of the last `key = value` line, trimmed.
    pub fn get(&self, key: &str) -> Option<&str> {
        self.other.iter().rev().find_map(|l| {
            let t = l.trim();
            let (k, v) = (!t.starts_with('#')).then(|| t.split_once('=')).flatten()?;
            (k.trim() == key).then(|| v.trim())
        })
    }

    /// Sets app preferences (`key = value` lines) in the settings file, changing nothing else
    /// in it: each key's line is rewritten where it is (or added at the end), every other
    /// line stays byte for byte. The file is read afresh, so values another program saved
    /// since are kept; only `changes` are written. A key must be a plain word (letters,
    /// digits, `.`, `_`, `-`) and not one of the three paths, else it is ignored; values are
    /// kept to one line. Returns the file written (`None`: nothing to change).
    ///
    /// Refuses (an error, nothing written) a file that is there but can't be read or isn't
    /// text, and a read-only file. With no file yet, writes a new one at
    /// [`save_path`](Self::save_path).
    pub fn update_values(changes: &[(&str, &str)]) -> Result<Option<PathBuf>, String> {
        let changes: Vec<(String, String)> = changes
            .iter()
            .filter(|(k, _)| plain_key(k))
            .map(|(k, v)| (k.to_string(), one_line(v)))
            .collect();
        if changes.is_empty() {
            return Ok(None);
        }
        let (file, changed) = Self::update(&|_| changes.clone())?;
        Ok(changed.then_some(file))
    }

    fn update(changes: Changes) -> Result<(PathBuf, bool), String> {
        let new_paths = Settings::default().save_paths();
        let mut io = Access {
            read: &mut |p| std::fs::read(p),
            lock_wait: WRITE_LOCK_WAIT,
        };
        update_in(&Self::search_paths(), &new_paths, changes, &mut io)
    }

    /// Sets `key` to `path` as the settings file holds it ([`path_value`]).
    fn update_path(key: &str, path: &Path) -> Result<(PathBuf, bool), String> {
        Self::update(&|file| vec![(key.to_string(), one_line(&path_value(path, Some(file))))])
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
    /// exists (defaults when none does), with `~` and relative paths resolved
    /// ([`resolved`](Self::resolved)).
    ///
    /// A file that is there but can't be read (or isn't text) gives defaults with a
    /// [`problem`](Self::problems) saying so.
    pub fn load() -> Settings {
        let mut io = Access {
            read: &mut |p| std::fs::read(p),
            lock_wait: READ_LOCK_WAIT,
        };
        Self::load_from(Self::search_paths(), &mut io)
    }

    fn load_from(paths: Vec<PathBuf>, io: &mut Access) -> Settings {
        for p in paths {
            let mut text = read_settings_file(&p, io);
            if text == Ok(None)
                && let Ok(target) = write_target(&p)
                && lock_path(&target).exists()
            {
                // Another program may be replacing it: look again when it is done.
                let _lock = lock_settings(&target, io.lock_wait);
                text = read_settings_file(&p, io);
            }
            match text {
                Ok(Some(text)) => return Settings::parse(&text).resolved(&p),
                Ok(None) => {}
                Err(e) => {
                    return Settings {
                        file: Some(p),
                        problems: vec![format!("settings not read: {e}")],
                        ..Settings::default()
                    };
                }
            }
        }
        Settings::default()
    }

    /// These settings as read from `file`: `~` is the home folder, and relative paths
    /// are relative to `file`'s folder (not to the current directory).
    ///
    /// On Windows a drive letter alone (`D:`) is that drive's root (`D:\\`), and a drive
    /// letter with a relative path (`C:foo`, relative to the current directory on that
    /// drive) is left out as an error (see [`problems`](Self::problems)).
    pub fn resolved(self, file: &Path) -> Settings {
        self.resolved_as(file, cfg!(windows))
    }

    fn resolved_as(mut self, file: &Path, windows: bool) -> Settings {
        let base = file.parent().map(absolute);
        let mut problems = Vec::new();
        for (key, v) in [
            ("content", &mut self.content),
            ("movies", &mut self.movies),
            ("soundfont", &mut self.soundfont),
        ] {
            let Some(p) = v.take() else { continue };
            let text = p.to_string_lossy().into_owned();
            *v = match windows.then(|| drive_relative(&text)).flatten() {
                Some(true) => Some(PathBuf::from(format!("{text}\\"))),
                Some(false) => {
                    problems.push(format!(
                        "{key} = {text} in {} is relative to the current folder on drive {}; \
                         write the whole path ({}\\{}) instead.",
                        file.display(),
                        &text[..2],
                        &text[..2],
                        &text[2..],
                    ));
                    None
                }
                None => Some(resolve(&p, base.as_deref())),
            };
        }
        // `content.us`, `content.uk`: read when used ([`edition_content`]), checked here.
        for e in Edition::ALL {
            let key = Self::edition_content_key(e);
            if let Some(text) = self.get(&key)
                && windows
                && drive_relative(text) == Some(false)
            {
                problems.push(format!(
                    "{key} = {text} in {} is relative to the current folder on drive {}; \
                     write the whole path ({}\\{}) instead.",
                    file.display(),
                    &text[..2],
                    &text[..2],
                    &text[2..],
                ));
            }
        }
        let (_, bad) = EditionChoice::from_values_checked(
            |k| self.get(k).map(str::to_string),
            |k| k.to_string(),
            &format!(" in {}", file.display()),
        );
        problems.extend(bad);
        self.problems = problems;
        self.file = Some(file.to_path_buf());
        self
    }

    /// Values of the settings file that were left out when it was read, and why.
    pub fn problems(&self) -> &[String] {
        &self.problems
    }

    /// The file these were read from, if any.
    pub fn file(&self) -> Option<&Path> {
        self.file.as_deref()
    }

    /// Where settings are written: the file they came from, else `$MM_SETTINGS`,
    /// else next to the programs when that folder is a portable install, else the config
    /// folder. Nothing is written to find out.
    pub fn save_path(&self) -> Option<PathBuf> {
        self.save_paths().into_iter().next()
    }

    /// [`save_path`](Self::save_path), then where to write instead if that fails (a
    /// portable folder that can't be written to: the config folder).
    fn save_paths(&self) -> Vec<PathBuf> {
        if let Some(f) = &self.file {
            return vec![f.clone()];
        }
        if let Some(p) = std::env::var_os("MM_SETTINGS").filter(|v| !v.is_empty()) {
            return vec![PathBuf::from(p)];
        }
        let mut v = Vec::new();
        v.extend(
            app_dir()
                .filter(|d| is_portable(d))
                .map(|d| d.join(SETTINGS_FILE)),
        );
        v.extend(config_dir().map(|d| d.join("settings.txt")));
        v
    }

    /// Remember `content`, changing only that line of the settings file (as
    /// [`update_values`](Self::update_values)). A path inside the settings file's folder is
    /// written relative to it (a portable folder can be moved). Returns the settings file.
    pub fn remember_content(path: &Path) -> Result<PathBuf, String> {
        Self::update_path("content", path).map(|(file, _)| file)
    }

    /// Remember `soundfont`, as [`remember_content`](Self::remember_content).
    pub fn remember_soundfont(path: &Path) -> Result<PathBuf, String> {
        Self::update_path("soundfont", path).map(|(file, _)| file)
    }

    /// Which edition's sounds and 3-D fonts to use (`edition = us|uk`, `voices = us|uk`;
    /// see [`EditionChoice`]).
    pub fn edition_choice(&self) -> EditionChoice {
        EditionChoice::from_values(|k| self.get(k).map(str::to_string))
    }

    /// The settings file's [`problems`](Self::problems) with `edition`, `voices`,
    /// `content.us` or `content.uk`.
    pub fn edition_problems(&self) -> Vec<String> {
        let keys = [
            EditionChoice::EDITION_KEY.to_string(),
            EditionChoice::VOICES_KEY.to_string(),
            Self::edition_content_key(Edition::Us),
            Self::edition_content_key(Edition::Uk),
        ];
        self.problems
            .iter()
            .filter(|p| keys.iter().any(|k| p.starts_with(&format!("{k} "))))
            .cloned()
            .collect()
    }

    /// The settings key naming where an edition's content is: `content.us`, `content.uk`.
    pub fn edition_content_key(e: Edition) -> String {
        format!("content.{}", e.key())
    }

    /// Where an edition's content is (`content.us = PATH`, `content.uk = PATH`): a folder
    /// or an ISO image, read as `content` is (`~`, relative to the file's folder).
    pub fn edition_content(&self, e: Edition) -> Option<PathBuf> {
        let text = self.get(&Self::edition_content_key(e))?;
        if text.is_empty() {
            return None;
        }
        let base = self.file.as_deref().and_then(Path::parent).map(absolute);
        match cfg!(windows).then(|| drive_relative(text)).flatten() {
            Some(true) => Some(PathBuf::from(format!("{text}\\"))),
            Some(false) => None,
            None => Some(resolve(Path::new(text), base.as_deref())),
        }
    }

    /// Remember where edition `e`'s content is (`content.us` or `content.uk`), as
    /// [`remember_content`](Self::remember_content). Returns the file written (`None`:
    /// nothing to change).
    pub fn remember_edition_content(e: Edition, path: &Path) -> Result<Option<PathBuf>, String> {
        let (file, changed) = Self::update_path(&Self::edition_content_key(e), path)?;
        Ok(changed.then_some(file))
    }

    /// Remember the edition choice (`edition`, `voices`; a `None` is written as `auto`, which
    /// reads as no choice), changing only those lines.
    pub fn remember_edition_choice(c: EditionChoice) -> Result<Option<PathBuf>, String> {
        let v = |e: Option<Edition>| e.map_or("auto", Edition::key);
        Self::update_values(&[
            (EditionChoice::EDITION_KEY, v(c.edition)),
            (EditionChoice::VOICES_KEY, v(c.voices)),
        ])
    }
}

/// `path` as a settings file at `file` holds it: relative to the file's folder when it is
/// inside it ([`relative_to`]), else whole.
fn path_value(path: &Path, file: Option<&Path>) -> String {
    let base = file.and_then(Path::parent).map(absolute);
    relative_to(&absolute(path), base.as_deref())
        .to_string_lossy()
        .into_owned()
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
    /// Other copies of 3D Movie Maker's content that may be the other edition: the
    /// settings file's `content.us` and `content.uk`, and, for content found next to the
    /// programs or on this computer, the other places found there. Nothing is read from
    /// them (not even whether they are there) until an edition asked for is missing
    /// ([`open_as`](Self::open_as)), or a program asks ([`add_editions`]).
    pub alternates: Vec<PathBuf>,
}

impl Located {
    /// Open the library: [`Library::open_path`] on the content, then each extra path
    /// and `$MM_EXTRA_CONTENT`'s, with the edition the settings file and the environment
    /// choose ([`open_as`](Self::open_as)).
    pub fn open(&self) -> Result<Library, String> {
        self.open_as(EditionChoice::default()).map(|(lib, _)| lib)
    }

    /// [`open_for`](Self::open_for), then [`Library::with_edition`] with the edition
    /// chosen by `over`, else `$MM_EDITION` and `$MM_VOICES`, else the settings file's
    /// `edition` and `voices` ([`edition_choice_checked`]). Values there that aren't an
    /// edition are among the notes.
    pub fn open_as(&self, over: EditionChoice) -> Result<(Library, EditionUse), String> {
        let (choice, problems) = edition_choice_checked(over);
        let (lib, mut used) = self.open_for(choice)?.with_edition(choice);
        used.notes.splice(0..0, problems);
        Ok((lib, used))
    }

    /// [`open_for`](Self::open_for), then [`Library::with_edition`] with `choice` alone:
    /// the settings file and the environment are not read. For runs that must not depend
    /// on what someone chose in a program (tests, the corpus harness).
    pub fn open_exact(&self, choice: EditionChoice) -> Result<(Library, EditionUse), String> {
        Ok(self.open_for(choice)?.with_edition(choice))
    }

    /// The library before an edition is chosen, with what `choice` needs: the content,
    /// each extra path, `$MM_EXTRA_CONTENT`'s, and only when `choice` asks for an edition
    /// they don't have, the files the editions differ in from the alternates
    /// ([`add_editions`]).
    pub fn open_for(&self, choice: EditionChoice) -> Result<Library, String> {
        let mut lib = self.open_given()?;
        if missing(&lib, choice) {
            add_editions(&mut lib, &self.alternates);
        }
        Ok(lib)
    }

    /// The library before an edition is chosen: the content, each extra path,
    /// `$MM_EXTRA_CONTENT`'s, and the files the editions differ in from each alternate
    /// ([`alternates`](Self::alternates)) that is an edition not there yet
    /// ([`Library::edition_part`]). An alternate that can't be opened is passed over.
    /// Every alternate may be opened: [`open_for`](Self::open_for) opens them only when
    /// needed.
    pub fn open_all(&self) -> Result<Library, String> {
        let mut lib = self.open_given()?;
        add_editions(&mut lib, &self.alternates);
        Ok(lib)
    }

    /// The content, each extra path and `$MM_EXTRA_CONTENT`'s.
    fn open_given(&self) -> Result<Library, String> {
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
                        .is_some_and(|n| names.iter().any(|w| crate::same_name(n, w)))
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

/// How long [`detect_candidates`] waits for drives and mounts to answer in all: a dead
/// network mount or a sleeping drive is passed over, not waited for.
pub const DETECT_TIME_LIMIT: std::time::Duration = std::time::Duration::from_millis(1500);

/// The paths of `candidates` for which `test` says yes, in order, each tested on its own
/// thread: whatever hasn't answered within `limit` counts as no (its thread is left to
/// finish by itself). Where threads can't start (WASI), tested one after another.
fn probe_all(
    candidates: Vec<PathBuf>,
    test: fn(&Path) -> bool,
    limit: std::time::Duration,
) -> Vec<PathBuf> {
    use std::sync::mpsc;
    let (tx, rx) = mpsc::channel();
    let mut ok = vec![false; candidates.len()];
    let mut waiting = 0;
    for (i, c) in candidates.iter().enumerate() {
        let (tx, c2) = (tx.clone(), c.clone());
        let spawned = std::thread::Builder::new()
            .name("3dmm-rs detect".into())
            .spawn(move || {
                let _ = tx.send((i, test(&c2)));
            });
        match spawned {
            Ok(_) => waiting += 1,
            Err(_) => ok[i] = test(c),
        }
    }
    drop(tx);
    let deadline = std::time::Instant::now() + limit;
    while waiting > 0 {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        match rx.recv_timeout(left) {
            Ok((i, yes)) => {
                ok[i] = yes;
                waiting -= 1;
            }
            Err(_) => break,
        }
    }
    candidates
        .into_iter()
        .zip(ok)
        .filter_map(|(c, yes)| yes.then_some(c))
        .collect()
}

/// Whether `root` has a `3DMOVIE` folder (a CD's root).
fn has_3dmovie(root: &Path) -> bool {
    children(root).iter().any(|c| {
        c.file_name()
            .is_some_and(|n| n.eq_ignore_ascii_case("3DMOVIE"))
            && c.is_dir()
    })
}

/// Where a 3D Movie Maker CD may be mounted, or a copy installed, in the order to try
/// them: on Windows the drives D: to Z: (CDs), then Program Files' `Microsoft Kids\3D
/// Movie Maker`, then `C:\3DMOVIE`; on Linux the mounts under `/media/$USER`,
/// `/run/media/$USER`, `/media`, `/mnt` and `/cdrom`; on macOS `/Volumes/*`. Each drive
/// or mount is looked at on its own thread, within [`DETECT_TIME_LIMIT`] in all.
pub fn detect_candidates() -> Vec<PathBuf> {
    let mut out = Vec::new();
    if cfg!(windows) {
        let drive = |letter: u8| PathBuf::from(format!("{}:\\", letter as char));
        let cds: Vec<PathBuf> = (b'D'..=b'Z').map(drive).collect();
        out.extend(probe_all(cds, has_3dmovie, DETECT_TIME_LIMIT));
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
        if has_3dmovie(&drive(b'C')) {
            out.push(drive(b'C'));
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
        // Listing the mount points' parents is local; looking inside a mount may not be.
        let mut roots: Vec<PathBuf> = mounts.iter().flat_map(|m| children(m)).collect();
        if !cfg!(target_os = "macos") {
            roots.push("/cdrom".into());
        }
        roots.dedup();
        for r in probe_all(roots, has_3dmovie, DETECT_TIME_LIMIT) {
            if !out.contains(&r) {
                out.push(r);
            }
        }
    }
    out
}

/// Find the content (see the module documentation). `args` are the `--content` paths.
pub fn locate(args: &[PathBuf]) -> Result<Located, String> {
    locate_with(args, true)
}

/// [`locate`] without its last step, looking for CDs and installed copies: the GUI apps
/// offer those in their picker rather than take one silently.
pub fn locate_known(args: &[PathBuf]) -> Result<Located, String> {
    locate_with(args, false)
}

fn locate_with(args: &[PathBuf], detect: bool) -> Result<Located, String> {
    let settings = Settings::load();
    if let Some((first, rest)) = args.split_first() {
        return Ok(Located {
            path: first.clone(),
            extra: rest.to_vec(),
            origin: Origin::Argument,
            alternates: edition_paths(&settings, first),
        });
    }
    if let Some(v) = std::env::var_os("MM_CONTENT_DIR").filter(|v| !v.is_empty()) {
        let path = PathBuf::from(v);
        return Ok(Located {
            alternates: edition_paths(&settings, &path),
            path,
            extra: Vec::new(),
            origin: Origin::Environment,
        });
    }
    if let Some(l) = from_settings(&settings) {
        return Ok(l);
    }
    // The first place holding content; the others found there (and the settings file's
    // editions) are alternates, looked at only if an edition is missing.
    let found = |paths: Vec<PathBuf>, origin: Origin| {
        let i = paths.iter().position(|p| looks_like_content(p))?;
        let path = paths[i].clone();
        let mut alternates = edition_paths(&settings, &path);
        alternates.extend(paths[i + 1..].iter().filter(|p| **p != path).cloned());
        Some(Located {
            path,
            extra: Vec::new(),
            origin,
            alternates,
        })
    };
    if let Some(l) = found(beside_app(), Origin::BesideApp) {
        return Ok(l);
    }
    if detect && let Some(l) = found(detect_candidates(), Origin::Detected) {
        return Ok(l);
    }
    Err(not_found_message(&settings))
}

/// The settings file's step of [`locate`]: `content`, else (none, or it is gone) the
/// first of `content.us` and `content.uk` that is there.
fn from_settings(settings: &Settings) -> Option<Located> {
    let f = settings.file()?;
    let c = settings
        .content
        .clone()
        .filter(|c| c.exists())
        .or_else(|| {
            Edition::ALL
                .iter()
                .filter_map(|&e| settings.edition_content(e))
                .find(|c| c.exists())
        })?;
    Some(Located {
        alternates: edition_paths(settings, &c),
        path: c,
        extra: Vec::new(),
        origin: Origin::Settings(f.to_path_buf()),
    })
}

/// [`locate`], then [`Located::open`].
pub fn open_content(args: &[PathBuf]) -> Result<(Library, Located), String> {
    open_content_as(args, EditionChoice::default()).map(|(lib, loc, _)| (lib, loc))
}

/// [`locate`], then [`Located::open_as`]: `choice` (a program's `--edition` and
/// `--voices`) over the environment's and the settings file's.
pub fn open_content_as(
    args: &[PathBuf],
    choice: EditionChoice,
) -> Result<(Library, Located, EditionUse), String> {
    let loc = locate(args)?;
    let (lib, used) = loc
        .open_as(choice)
        .map_err(|e| format!("3D Movie Maker content {}: {e}", loc.describe()))?;
    Ok((lib, loc, used))
}

/// The edition choice: `over`, else `$MM_EDITION` / `$MM_VOICES`, else the settings
/// file's `edition` / `voices`, each layer over the one below as
/// [`EditionChoice::overridden_by`] says (a layer naming the edition decides the voices).
pub fn edition_choice(over: EditionChoice) -> EditionChoice {
    edition_choice_checked(over).0
}

/// [`edition_choice`], and what was ignored: values in the environment or the settings
/// file that aren't an edition, and `content.us` / `content.uk` lines that can't be used.
pub fn edition_choice_checked(over: EditionChoice) -> (EditionChoice, Vec<String>) {
    let settings = Settings::load();
    let (env, env_problems) = EditionChoice::from_env_checked();
    let mut problems = settings.edition_problems();
    problems.extend(env_problems);
    let choice = settings
        .edition_choice()
        .overridden_by(env)
        .overridden_by(over);
    (choice, problems)
}

/// Whether `choice` asks for an edition `lib` doesn't have.
fn missing(lib: &Library, choice: EditionChoice) -> bool {
    let have = lib.editions();
    [choice.sounds(), choice.fonts()]
        .into_iter()
        .flatten()
        .any(|e| !have.contains(&e))
}

/// Add to `lib` the files the editions differ in from each of `paths` that holds an
/// edition `lib` lacks, until both are there. Paths that can't be opened, or hold no
/// recognised edition, are passed over.
pub fn add_editions(lib: &mut Library, paths: &[PathBuf]) {
    for p in paths {
        if lib.editions().len() >= Edition::ALL.len() {
            return;
        }
        let Ok(other) = Library::open_path(p) else {
            continue;
        };
        if let Some(e) = other.edition()
            && !lib.editions().contains(&e)
            && let Some(part) = other.edition_part(false)
        {
            lib.merge(part);
        }
    }
}

/// The settings file's `content.us` and `content.uk` other than `except` (content a
/// program took from elsewhere, such as its content picker): [`Located::alternates`] for
/// it.
pub fn settings_alternates(except: &Path) -> Vec<PathBuf> {
    edition_paths(&Settings::load(), except)
}

/// The settings file's `content.us` and `content.uk` that aren't `except`. Not looked
/// at (a CD drive asleep or a lost network share would hold every program up here):
/// [`add_editions`] passes over those that aren't there, when it is asked to.
fn edition_paths(settings: &Settings, except: &Path) -> Vec<PathBuf> {
    Edition::ALL
        .iter()
        .filter_map(|&e| settings.edition_content(e))
        .filter(|p| absolute(p) != absolute(except))
        .collect()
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
    } else if cfg!(target_os = "macos") {
        "/Volumes/3DMOVIE100 or ~/3DMOVIE.ISO"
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
    let stale = settings
        .problems()
        .iter()
        .fold(stale, |acc, p| acc + p + "\n");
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

/// A movie: `*.3mm`, or v3DMM's `*.vmm`.
fn is_movie(p: &Path) -> bool {
    p.extension()
        .is_some_and(|x| x.eq_ignore_ascii_case("3mm") || x.eq_ignore_ascii_case("vmm"))
}

/// The `*.3mm` and `*.vmm` files under `dir`, at most 8 folders deep.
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

    fn changes(v: &[(&str, &str)]) -> Vec<(String, String)> {
        v.iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    type Read<'a> = &'a mut dyn FnMut(&Path) -> std::io::Result<Vec<u8>>;

    fn io(read: Read) -> Access {
        Access {
            read,
            lock_wait: WRITE_LOCK_WAIT,
        }
    }

    fn real(p: &Path) -> std::io::Result<Vec<u8>> {
        std::fs::read(p)
    }

    /// [`super::update_file`] with the real `read`.
    fn update_file(path: &Path, changes: &[(String, String)]) -> Result<Option<bool>, String> {
        super::update_file(path, &|_| changes.to_vec(), &mut io(&mut real))
    }

    /// A `read` that finds no file the first `times` times.
    fn missing_at_first(times: u32) -> impl FnMut(&Path) -> std::io::Result<Vec<u8>> {
        let mut reads = 0;
        move |p| {
            reads += 1;
            if reads <= times {
                return Err(std::io::ErrorKind::NotFound.into());
            }
            std::fs::read(p)
        }
    }

    #[test]
    fn settings_are_key_value_lines() {
        let s = Settings::parse(
            "# mine\ncontent = D:\\\nfoo = bar\nmovies=\nplayer.speed = 2\nplayer.speed = 4\n",
        );
        assert_eq!(s.content.as_deref(), Some(Path::new("D:\\")));
        assert_eq!(s.movies, None);
        assert_eq!(s.get("player.speed"), Some("4"));
        assert_eq!(s.get("foo"), Some("bar"));
        assert_eq!(s.get("content"), None);
        assert_eq!(one_line(" 0.8\n"), "0.8");
    }

    const MINE: &str = "# mine\ncontent = /c\nmovies = ~/films\nplayer.speed = 2\n";
    const MINE_AT_4: &str = "# mine\ncontent = /c\nmovies = ~/films\nplayer.speed = 4\n";

    #[test]
    fn a_file_missing_for_a_moment_is_changed_not_started_afresh() {
        let d = scratch("missing-moment");
        let f = [d.join("settings.txt")];
        let other = d.join("other.txt");
        let new = [f[0].clone(), other.clone()];
        let speed = |_: &Path| changes(&[("player.speed", "4")]);
        let update = |times| update_in(&f, &new, &speed, &mut io(&mut missing_at_first(times)));
        // For any number of reads, with no lock file yet (even) and with one: changed, or
        // (missing for every read there is) an error and left alone.
        let every = 2 * (MISSING_TRIES + 1) + 1;
        for times in (0..2 * every).chain([u32::MAX - 1, u32::MAX]) {
            let _ = std::fs::remove_file(lock_path(&f[0]));
            if times % 2 == 1 {
                std::fs::write(lock_path(&f[0]), "").unwrap();
            }
            std::fs::write(&f[0], MINE).unwrap();
            let got = update(times);
            let text = std::fs::read_to_string(&f[0]).unwrap();
            if times <= MISSING_TRIES || got.is_ok() {
                assert_eq!(got, Ok((f[0].clone(), true)), "{times}");
                assert_eq!(text, MINE_AT_4, "{times}");
            } else {
                assert_eq!(text, MINE, "{times}");
            }
            assert!(times < every || got.is_err(), "{times}");
            // Not text: always left alone.
            std::fs::write(&f[0], [0xff]).unwrap();
            assert!(update(times).is_err(), "{times}");
            assert_eq!(std::fs::read(&f[0]).unwrap(), [0xff]);
            // Nothing written elsewhere, which this file would hide; nothing left behind.
            assert!(!other.exists());
            assert_eq!(temps(&f[0]).count(), 0);
        }
    }

    #[test]
    fn a_new_file_is_never_written_over_one() {
        let d = scratch("never-over");
        let f = d.join("settings.txt");
        assert_eq!(write_atomic(&f, "a = 1\n", false), Ok(true));
        assert_eq!(write_atomic(&f, "a = 2\n", false), Ok(false));
        // Without hard links.
        let e = write_new(&f, "a = 2\n").unwrap_err();
        assert_eq!(e.kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "a = 1\n");
        write_new(&d.join("new.txt"), "a = 2\n").unwrap();
        assert_eq!(std::fs::read(d.join("new.txt")).unwrap(), b"a = 2\n");
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 2);
    }

    #[test]
    #[cfg_attr(target_os = "wasi", ignore = "no locks")]
    fn a_busy_lock_stops_a_write_not_a_read() {
        let d = scratch("busy");
        let f = [d.join("settings.txt"), d.join("config.txt")];
        let hold = std::fs::File::create(lock_path(&f[0])).unwrap();
        hold.lock().unwrap();
        let speed = |_: &Path| changes(&[("player.speed", "4")]);
        let update = || {
            let mut read = real;
            let mut io = io(&mut read);
            io.lock_wait = std::time::Duration::from_millis(30);
            let updated = update_in(&f, &f[1..], &speed, &mut io);
            let created = create_file(&f[0], &speed, &mut io);
            let loaded = Settings::load_from(f.to_vec(), &mut io);
            (updated, created, loaded)
        };
        // Whether there is a file yet or not.
        let (updated, created, loaded) = update();
        assert!(updated.unwrap_err().contains("settings busy"));
        assert!(created.unwrap_err().contains("settings busy"));
        assert_eq!(loaded, Settings::default());
        assert!(!f[0].exists() && !f[1].exists());
        std::fs::write(&f[0], MINE).unwrap();
        let (updated, created, loaded) = update();
        assert!(updated.is_err() && created.is_err());
        assert_eq!(loaded.get("player.speed"), Some("2"));
        assert_eq!(std::fs::read_to_string(&f[0]).unwrap(), MINE);
        hold.unlock().unwrap();
        assert_eq!(update().0, Ok((f[0].clone(), true)));
        // Deleted, its lock file left: the next place, not an error for ever.
        std::fs::remove_file(&f[0]).unwrap();
        assert_eq!(update().0, Ok((f[1].clone(), true)));
    }

    #[test]
    fn a_file_in_use_for_a_moment_is_read_again_on_windows() {
        let d = scratch("in-use");
        let f = d.join("settings.txt");
        std::fs::write(&f, MINE).unwrap();
        for code in [5, 32, 33] {
            let mut reads = 0;
            let mut read = |p: &Path| {
                reads += 1;
                if reads == 1 {
                    return Err(std::io::Error::from_raw_os_error(code));
                }
                std::fs::read(p)
            };
            let got = read_settings_file(&f, &mut io(&mut read));
            // Elsewhere these numbers are other errors: said at once, never "no file".
            assert_eq!(got.is_ok(), cfg!(windows), "{got:?}");
        }
    }

    #[test]
    fn loading_looks_again_where_another_program_may_be_writing() {
        let d = scratch("load-again");
        let f = d.join("settings.txt");
        std::fs::write(&f, MINE).unwrap();
        let load =
            |times| Settings::load_from(vec![f.clone()], &mut io(&mut missing_at_first(times)));
        // Nothing has written here: no file is no file, at once.
        assert_eq!(load(1), Settings::default());
        assert!(!lock_path(&f).exists());
        std::fs::write(lock_path(&f), "").unwrap();
        assert_eq!(load(1).get("player.speed"), Some("2"));
        assert_eq!(load(1).file(), Some(&*f));
        assert_eq!(load(2), Settings::default());
    }

    #[test]
    fn a_first_run_writes_one_new_file() {
        let d = scratch("first-run");
        let (beside, config) = (d.join("app"), d.join("config/3dmm-rs"));
        std::fs::create_dir_all(&beside).unwrap();
        let paths = [beside.join(SETTINGS_FILE), config.join("settings.txt")];
        let content = config.join("3DMOVIE.ISO");
        let update =
            |changes: Changes| update_in(&paths, &paths[1..], changes, &mut io(&mut real)).unwrap();
        let set = |file: &Path| vec![("content".into(), path_value(&content, Some(file)))];
        assert_eq!(update(&set), (paths[1].clone(), true));
        let text = std::fs::read_to_string(&paths[1]).unwrap();
        assert_eq!(text, format!("{HEADER}content = 3DMOVIE.ISO\n"));
        assert_eq!(update(&set), (paths[1].clone(), false));
        // Nothing, not even a lock file, in the programs' folder.
        assert_eq!(std::fs::read_dir(&beside).unwrap().count(), 0);
        // A folder that can't be made: the next one.
        std::fs::write(d.join("file"), "").unwrap();
        let new = [d.join("file/x/settings.txt"), d.join("b/settings.txt")];
        let got = update_in(&[], &new, &set, &mut io(&mut real));
        assert_eq!(got, Ok((new[1].clone(), true)));
    }

    #[test]
    #[cfg_attr(target_os = "wasi", ignore = "no threads to write at once")]
    fn programs_first_run_at_once_share_the_new_file() {
        let d = scratch("first-at-once");
        let f = [d.join("settings.txt")];
        std::thread::scope(|s| {
            for i in 0..8 {
                let f = &f;
                s.spawn(move || {
                    let set = |_: &Path| vec![(format!("k{i}"), i.to_string())];
                    let got = update_in(f, f, &set, &mut io(&mut real));
                    assert_eq!(got, Ok((f[0].clone(), true)));
                });
            }
        });
        let text = std::fs::read_to_string(&f[0]).unwrap();
        assert!(text.starts_with(HEADER));
        for i in 0..8 {
            assert!(text.contains(&format!("k{i} = {i}\n")), "{text}");
        }
    }

    #[test]
    fn preferences_change_only_their_own_lines() {
        let text = "# mine\r\ncontent = ~/3dmm\r\n\r\nmovies = C:rel\r\nplayer.speed = 2\r\n\
                    foo = bar\r\nplayer.speed = 4\r\nlast line, no ending";
        let new = edit_values(
            text,
            &changes(&[("player.speed", "0.5"), ("player.muted", "yes")]),
        );
        assert_eq!(
            new,
            "# mine\r\ncontent = ~/3dmm\r\n\r\nmovies = C:rel\r\nplayer.speed = 0.5\r\n\
             foo = bar\r\nlast line, no ending\r\nplayer.muted = yes\r\n"
        );
        // Unchanged values change nothing; an empty file gets the lines.
        assert_eq!(edit_values(&new, &changes(&[("player.speed", "0.5")])), new);
        assert_eq!(edit_values("", &changes(&[("a.b", "1")])), "a.b = 1\n");
        // A comment that looks like the key is left alone.
        assert_eq!(
            edit_values("#player.speed = 1\n", &changes(&[("player.speed", "2")])),
            "#player.speed = 1\nplayer.speed = 2\n"
        );
        assert!(plain_key("player.speed") && !plain_key("content") && !plain_key("a b"));
    }

    #[test]
    fn settings_files_are_replaced_whole_and_never_over_an_unreadable_one() {
        let read = |p: &Path| read_settings_file(p, &mut io(&mut real));
        let d = scratch("atomic");
        let f = d.join("settings.txt");
        assert_eq!(read(&f), Ok(None));
        write_atomic(&f, "a = 1\n", false).unwrap();
        write_atomic(&f, "a = 2\n", true).unwrap();
        assert_eq!(read(&f), Ok(Some("a = 2\n".into())));
        // No temporary files left behind.
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 1);
        // Not text: an error, not "no file".
        std::fs::write(&f, [0xff, 0xfe, 0x00]).unwrap();
        assert!(read(&f).is_err());
        // A folder where the file should be can't be read either.
        let dir_file = d.join("dir.txt");
        std::fs::create_dir_all(&dir_file).unwrap();
        assert!(read(&dir_file).is_err());
        assert!(update_file(&f, &changes(&[("a", "1")])).is_err());
        assert_eq!(std::fs::read(&f).unwrap(), [0xff, 0xfe, 0x00]);
        let s = Settings::load_from(vec![f.clone()], &mut io(&mut real));
        assert_eq!((s.file(), s.problems().len()), (Some(&*f), 1));
        // Read-only: refused, left as it was. (WASI has no permission bits.)
        if cfg!(target_os = "wasi") {
            return;
        }
        let ro = d.join("ro.txt");
        std::fs::write(&ro, "a = 1\n").unwrap();
        let mut perm = std::fs::metadata(&ro).unwrap().permissions();
        perm.set_readonly(true);
        std::fs::set_permissions(&ro, perm.clone()).unwrap();
        assert!(
            write_atomic(&ro, "a = 2\n", true)
                .unwrap_err()
                .contains("read-only")
        );
        assert_eq!(std::fs::read_to_string(&ro).unwrap(), "a = 1\n");
        #[allow(clippy::permissions_set_readonly_false)]
        perm.set_readonly(false);
        std::fs::set_permissions(&ro, perm).unwrap();
    }

    #[test]
    fn a_byte_order_mark_is_not_part_of_the_first_key() {
        let s = Settings::parse("\u{feff}content = /c\nplayer.speed = 2\n");
        assert_eq!(s.content.as_deref(), Some(Path::new("/c")));
        let t = "\u{feff}player.speed = 2\r\nfoo = bar\r\n";
        let ch = vec![("player.speed".to_string(), "4".to_string())];
        assert_eq!(
            edit_values(t, &ch),
            "\u{feff}player.speed = 4\r\nfoo = bar\r\n"
        );
    }

    #[test]
    #[cfg_attr(target_os = "wasi", ignore = "no threads to write at once")]
    fn writes_tidy_up_and_dont_lose_each_others_changes() {
        let d = scratch("concurrent");
        let f = d.join("settings.txt");
        std::fs::write(&f, "# mine\n").unwrap();
        // A temporary file left by a crash long ago goes; a fresh one (someone writing
        // now) stays.
        let stale = d.join(".settings.txt.7-0.tmp");
        let fresh = d.join(".settings.txt.8-0.tmp");
        std::fs::write(&stale, "x").unwrap();
        std::fs::write(&fresh, "x").unwrap();
        let long_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(7200);
        std::fs::File::options()
            .write(true)
            .open(&stale)
            .unwrap()
            .set_modified(long_ago)
            .unwrap();
        // Eight writers at once, each its own key.
        let threads: Vec<_> = (0..8)
            .map(|i| {
                let f = f.clone();
                std::thread::spawn(move || {
                    update_file(&f, &[(format!("k{i}"), i.to_string())]).unwrap()
                })
            })
            .collect();
        for t in threads {
            assert_eq!(t.join().unwrap(), Some(true));
        }
        let text = std::fs::read_to_string(&f).unwrap();
        assert!(text.starts_with("# mine\n"));
        for i in 0..8 {
            assert!(text.contains(&format!("k{i} = {i}\n")), "{text}");
        }
        assert!(!stale.exists() && fresh.exists());
        assert_eq!(update_file(&d.join("none.txt"), &[]), Ok(None));
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_settings_file_stays_linked_and_keeps_its_mode() {
        use std::os::unix::fs::PermissionsExt;
        let d = scratch("symlink");
        let real = d.join("real");
        std::fs::create_dir_all(&real).unwrap();
        let target = real.join("settings.txt");
        std::fs::write(&target, "a = 1\n").unwrap();
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o640)).unwrap();
        let link = d.join("settings.txt");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert_eq!(
            update_file(&link, &[("a".into(), "2".into())]),
            Ok(Some(true))
        );
        assert!(
            std::fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "a = 2\n");
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&target), 0o640);
        // Also while there is no file at its end.
        std::fs::remove_file(&target).unwrap();
        std::fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink("real/settings.txt", &link).unwrap();
        let set = |_: &Path| changes(&[("a", "3")]);
        assert_eq!(
            create_file(&link, &set, &mut io(&mut |p| std::fs::read(p))),
            Ok(Ok(true))
        );
        assert!(std::fs::read_link(&link).is_ok());
        assert!(
            std::fs::read_to_string(&target)
                .unwrap()
                .ends_with("a = 3\n")
        );
        // Links in a circle: an error, not a file in place of one.
        let circle = d.join("circle.txt");
        std::os::unix::fs::symlink("circle.txt", &circle).unwrap();
        assert!(update_file(&circle, &set(&circle)).is_err());
        assert!(create_file(&circle, &set, &mut io(&mut |p| std::fs::read(p))).is_err());
        assert!(std::fs::read_link(&circle).is_ok());
        // A new file is its owner's alone.
        let new = d.join("new.txt");
        write_atomic(&new, "b = 1\n", false).unwrap();
        assert_eq!(mode(&new), 0o600);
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
    fn editions_in_the_settings_file() {
        let dir = scratch("editions");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("discs/uk")).unwrap();
        let file = dir.join("settings.txt");
        // `content.uk` alone is the content; `content.us`, not there, is an alternate
        // anyway (nothing is looked at until it is needed).
        let s = Settings::parse("content.uk = discs/uk\ncontent.us = gone.iso\n").resolved(&file);
        let l = from_settings(&s).unwrap();
        assert_eq!(l.path, absolute(&dir.join("discs/uk")));
        assert_eq!(l.alternates, [absolute(&dir.join("gone.iso"))]);
        assert_eq!(l.origin, Origin::Settings(file.clone()));
        // `content` first, when it is there.
        std::fs::create_dir_all(dir.join("us")).unwrap();
        let s = Settings::parse("content = us\ncontent.uk = discs/uk\n").resolved(&file);
        let l = from_settings(&s).unwrap();
        assert_eq!(l.path, absolute(&dir.join("us")));
        assert_eq!(l.alternates, [absolute(&dir.join("discs/uk"))]);
        // Nothing there: not found.
        let s = Settings::parse("content.uk = nowhere\n").resolved(&file);
        assert!(from_settings(&s).is_none());
        // Values that aren't editions are problems, not silently nothing.
        let s = Settings::parse("edition = fr\nvoices = auto\nother = x\n").resolved(&file);
        assert_eq!(s.edition_choice(), EditionChoice::default());
        assert_eq!(s.edition_problems().len(), 1, "{:?}", s.problems());
        assert!(s.edition_problems()[0].starts_with("edition = \"fr\" in "));
        // Remembered inside the settings file's folder: relative, as `content`.
        assert_eq!(
            path_value(&dir.join("discs").join("uk.iso"), Some(&file)),
            Path::new("discs").join("uk.iso").to_string_lossy()
        );
        let elsewhere = dir
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("elsewhere.iso");
        assert_eq!(
            path_value(&elsewhere, Some(&file)),
            absolute(&elsewhere).to_string_lossy()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn drive_relative_paths_are_not_taken_from_the_current_directory() {
        assert_eq!(drive_relative("D:"), Some(true));
        assert_eq!(drive_relative("C:foo"), Some(false));
        assert_eq!(drive_relative("c:3DMOVIE.ISO"), Some(false));
        assert_eq!(drive_relative("D:\\"), None);
        assert_eq!(drive_relative("C:/x"), None);
        assert_eq!(drive_relative("relative"), None);
        assert_eq!(drive_relative("\\\\server\\share"), None);
        let file = Path::new("settings/3dmm-rs.txt");
        let s = Settings::parse("content = C:foo\nmovies = D:\nsoundfont = C:\\gm.sf2\n");
        let r = s.clone().resolved_as(file, true);
        // `content.uk` the same way: a problem said, not a path dropped silently.
        let uk = Settings::parse("content.uk = C:uk.iso\n").resolved_as(file, true);
        assert_eq!(uk.edition_problems().len(), 1, "{:?}", uk.problems());
        assert!(uk.edition_problems()[0].contains("C:\\uk.iso"));
        assert_eq!(r.content, None);
        assert_eq!(r.movies.as_deref(), Some(Path::new("D:\\")));
        // (A whole path is kept; this host may not call it absolute.)
        let sf = r.soundfont.clone().unwrap();
        assert!(sf.to_string_lossy().ends_with("C:\\gm.sf2"), "{sf:?}");
        assert_eq!(r.problems().len(), 1);
        assert!(r.problems()[0].contains("C:\\foo"), "{:?}", r.problems());
        assert!(not_found_message(&r).contains("content = C:foo"));
        // Elsewhere `C:foo` is just a relative name.
        let r = s.resolved_as(file, false);
        assert!(r.problems().is_empty());
        assert!(r.content.unwrap().ends_with("C:foo"));
    }

    #[test]
    fn settings_paths_are_relative_to_the_file_not_the_current_directory() {
        let d = scratch("relative");
        let file = d.join("portable").join(SETTINGS_FILE);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        // The review's case: `content = content` meant ./content of whatever directory the
        // program was started from.
        let sf = absolute(&d).join("gm.sf2"); // absolute, outside the file's folder
        let s = Settings::parse(&format!(
            "content = content\nmovies = ../films\nsoundfont = {}\n",
            sf.display()
        ))
        .resolved(&file);
        let base = absolute(file.parent().unwrap());
        assert_eq!(s.content, Some(base.join("content")));
        assert_eq!(s.movies, Some(base.join("../films")));
        assert_eq!(s.soundfont, Some(sf.clone()));
        // Saved again, paths inside the folder stay relative: the folder can move.
        let set = |f: &Path| {
            let content = base.join("content").join("3DMOVIE.ISO");
            let value = |p: &Path| path_value(p, Some(f));
            changes(&[("content", &value(&content)), ("soundfont", &value(&sf))])
        };
        create_file(&file, &set, &mut io(&mut real))
            .unwrap()
            .unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        let rel = Path::new("content").join("3DMOVIE.ISO");
        assert!(
            text.contains(&format!("content = {}\n", rel.display())),
            "{text}"
        );
        assert!(
            text.contains(&format!("soundfont = {}\n", sf.display())),
            "{text}"
        );
        let moved = d.join("moved").join(SETTINGS_FILE);
        std::fs::create_dir_all(moved.parent().unwrap()).unwrap();
        std::fs::rename(&file, &moved).unwrap();
        let again = Settings::parse(&std::fs::read_to_string(&moved).unwrap()).resolved(&moved);
        assert_eq!(
            again.content,
            Some(absolute(moved.parent().unwrap()).join(&rel))
        );
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_tilde_is_the_home_folder() {
        let Some(home) = home_dir() else { return };
        assert_eq!(
            resolve(Path::new("~/3DMOVIE.ISO"), None),
            home.join("3DMOVIE.ISO")
        );
        assert_eq!(resolve(Path::new("~"), Some(Path::new("/x"))), home);
        assert_eq!(
            resolve(Path::new("~x/a"), Some(Path::new("/b"))),
            Path::new("/b/~x/a")
        );
    }

    #[test]
    fn only_a_marked_folder_is_portable() {
        let d = scratch("portable-marker");
        // Writable, but not a portable install (like ~/.cargo/bin).
        assert!(!is_portable(&d));
        std::fs::write(d.join(PORTABLE_MARKER), "x").unwrap();
        assert!(is_portable(&d));
        std::fs::remove_file(d.join(PORTABLE_MARKER)).unwrap();
        std::fs::write(d.join(SETTINGS_FILE), "").unwrap();
        assert!(is_portable(&d));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn the_message_writes_nothing() {
        let Some(dir) = app_dir() else { return };
        let count = || std::fs::read_dir(&dir).map(|r| r.count()).unwrap_or(0);
        let before = count();
        let m = not_found_message(&Settings::default());
        assert!(m.contains("content = "));
        assert_eq!(count(), before);
    }

    #[test]
    #[cfg_attr(
        target_os = "wasi",
        ignore = "no threads: probes run one after another"
    )]
    fn probes_have_a_time_limit() {
        fn slow(p: &Path) -> bool {
            if p.ends_with("dead-mount") {
                std::thread::sleep(std::time::Duration::from_secs(10));
            }
            true
        }
        let t = std::time::Instant::now();
        let got = probe_all(
            vec!["/a".into(), "/x/dead-mount".into(), "/b".into()],
            slow,
            std::time::Duration::from_millis(300),
        );
        assert_eq!(got, [PathBuf::from("/a"), PathBuf::from("/b")]);
        assert!(t.elapsed().as_secs() < 3);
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
