//! Writing into an output directory that may already contain files, possibly planted by
//! someone else (a shared or world-writable directory), without following their symlinks
//! or writing through their hard links.
//!
//! The output directory itself is trusted (the user named it). Below it:
//!
//! * a directory we need must be a real directory: an existing symlink is refused;
//! * a file we write is first unlinked if present (so a hard link to some other file is never
//!   truncated, and a symlink is removed rather than followed), then created with
//!   `create_new` (`O_CREAT | O_EXCL`), which fails instead of following a symlink or
//!   reusing a file that reappeared in between.
//!
//! What remains is a race on the directories: someone who can write to the output directory
//! can swap a checked subdirectory for a symlink between the check and the file creation.
//! Do not extract into directories that untrusted users can write to.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::Path;

/// Make sure `dir` exists as a real directory (not a symlink), creating it if missing.
pub fn ensure_dir(dir: &Path) -> io::Result<()> {
    match fs::symlink_metadata(dir) {
        Ok(m) if m.file_type().is_symlink() => Err(io::Error::other(
            "refusing to write through a symbolic link in the output directory",
        )),
        Ok(m) if m.is_dir() => Ok(()),
        Ok(_) => Err(io::Error::other("exists and is not a directory")),
        Err(e) if e.kind() == io::ErrorKind::NotFound => fs::create_dir(dir),
        Err(e) => Err(e),
    }
}

/// Write `data` to a fresh file at `path`, replacing (unlinking) whatever non-directory entry
/// is there, never following a symlink.
pub fn write_new(path: &Path, data: &[u8]) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => return Err(io::Error::other("exists and is a directory")),
        Ok(_) => fs::remove_file(path)?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let mut f = OpenOptions::new().write(true).create_new(true).open(path)?;
    f.write_all(data)?;
    f.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("mmchunk-safefs-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn replaces_files_and_hard_links() {
        let d = tmp("hard");
        let victim = d.join("victim");
        fs::write(&victim, b"keep").unwrap();
        let p = d.join("out");
        if fs::hard_link(&victim, &p).is_ok() {
            write_new(&p, b"new").unwrap();
            assert_eq!(fs::read(&victim).unwrap(), b"keep");
            assert_eq!(fs::read(&p).unwrap(), b"new");
        }
        write_new(&p, b"again").unwrap();
        assert_eq!(fs::read(&p).unwrap(), b"again");
        ensure_dir(&d.join("sub")).unwrap();
        ensure_dir(&d.join("sub")).unwrap();
        assert!(ensure_dir(&p).is_err());
        assert!(write_new(&d.join("sub"), b"x").is_err());
        fs::remove_dir_all(&d).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn never_follows_symlinks() {
        let d = tmp("sym");
        let outside = tmp("sym-outside");
        let target = outside.join("target");
        fs::write(&target, b"keep").unwrap();
        let link = d.join("file");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        write_new(&link, b"new").unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"keep");
        assert!(
            !fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        let dlink = d.join("dir");
        std::os::unix::fs::symlink(&outside, &dlink).unwrap();
        assert!(ensure_dir(&dlink).is_err());
        fs::remove_dir_all(&d).unwrap();
        fs::remove_dir_all(&outside).unwrap();
    }
}
