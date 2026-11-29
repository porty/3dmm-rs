//! The `manifest.json` written by `extract` and read by `pack`, plus the
//! file-name sanitizing that keeps extraction inside the output directory.

use std::path::{Component, Path, PathBuf};

use mm_core::ChunkTag;
use serde::{Deserialize, Serialize};

/// Value of [`Manifest::format`].
pub const FORMAT: &str = "mmchunk-manifest";

#[derive(Debug, Serialize, Deserialize)]
pub struct Manifest {
    /// Always [`FORMAT`].
    pub format: String,
    /// Manifest version (1).
    pub version: u32,
    /// File the chunks were extracted from (informational).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// Creator tag written into the header.
    pub creator: String,
    pub chunks: Vec<ManifestChunk>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Storage {
    /// The file holds the chunk data; store it uncompressed.
    Raw,
    /// The file holds already-packed data (codec header + stream); store as-is.
    Packed,
    /// The file holds uncompressed data; compress it with `compression` on pack.
    Compress,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ManifestChunk {
    /// Chunk tag: four characters, or `0x........` when not printable.
    pub ctg: String,
    pub cno: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Path of the data file, relative to the manifest's directory.
    pub file: String,
    pub storage: Storage,
    /// `KCDC` or `KCD2` (for `compress`; informational for `packed`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compression: Option<String>,
    #[serde(default)]
    pub loner: bool,
    #[serde(default)]
    pub forest: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub kids: Vec<ManifestKid>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ManifestKid {
    pub ctg: String,
    pub cno: u32,
    pub chid: u32,
}

const RESERVED: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// A directory name for a chunk tag that is safe on every platform: only
/// `[A-Za-z0-9_%-]`, never `.`/`..`, never a Windows device name, and
/// unique even on case-insensitive file systems.
pub fn tag_dir_name(tag: ChunkTag) -> String {
    let mut s = String::new();
    for b in tag.to_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' => s.push(b as char),
            b' ' => s.push('_'),
            _ => s.push_str(&format!("%{b:02X}")),
        }
    }
    if tag.to_bytes().iter().any(u8::is_ascii_lowercase) {
        s.push_str(&format!("-{:08X}", tag.0));
    }
    let base = s.split('.').next().unwrap_or("").to_ascii_uppercase();
    if RESERVED.contains(&base.as_str()) {
        s.push('_');
    }
    s
}

/// Resolve a manifest-relative path, refusing anything that could escape
/// `root` (absolute paths, `..`, drive prefixes, symlinks pointing out).
///
/// This is a check at one moment: if someone else can write to the manifest's directory
/// they can swap a component for a symlink before the file is read. [`read_checked`]
/// narrows that to the directories (it refuses a final component that changed or became a
/// symlink); pack directories that untrusted users can write to remain unsafe.
pub fn safe_join(root: &Path, rel: &str) -> Result<PathBuf, String> {
    let p = Path::new(rel);
    if rel.is_empty() {
        return Err(format!("unsafe path {rel:?} in manifest"));
    }
    for c in p.components() {
        match c {
            Component::Normal(_) => {}
            Component::CurDir => {}
            _ => return Err(format!("unsafe path {rel:?} in manifest")),
        }
    }
    let joined = root.join(p);
    let canon_root = root
        .canonicalize()
        .map_err(|e| format!("{}: {e}", root.display()))?;
    let canon = joined
        .canonicalize()
        .map_err(|e| format!("{}: {e}", joined.display()))?;
    if !canon.starts_with(&canon_root) {
        return Err(format!("path {rel:?} escapes the manifest directory"));
    }
    Ok(canon)
}

/// Read a file resolved by [`safe_join`], refusing it if it is not a regular file or if it
/// was replaced between the check and the read (on Unix: device and inode must match).
pub fn read_checked(path: &Path) -> std::io::Result<Vec<u8>> {
    use std::io::Read;
    let before = std::fs::symlink_metadata(path)?;
    if !before.is_file() {
        return Err(std::io::Error::other("not a regular file"));
    }
    let mut f = std::fs::File::open(path)?;
    let after = f.metadata()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if (before.dev(), before.ino()) != (after.dev(), after.ino()) {
            return Err(std::io::Error::other(
                "file changed while it was being opened",
            ));
        }
    }
    if !after.is_file() {
        return Err(std::io::Error::other("not a regular file"));
    }
    let mut data = Vec::with_capacity(after.len().min(1 << 30) as usize);
    f.read_to_end(&mut data)?;
    Ok(data)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dir_names_are_safe() {
        assert_eq!(tag_dir_name(ChunkTag::new(b"MVIE")), "MVIE");
        assert_eq!(tag_dir_name(ChunkTag::new(b"GST ")), "GST_");
        assert_eq!(tag_dir_name(ChunkTag::new(b"../.")), "%2E%2E%2F%2E");
        assert_eq!(tag_dir_name(ChunkTag::new(b"COM1")), "COM1_");
        assert_eq!(tag_dir_name(ChunkTag::new(b"Abcd")), "Abcd-41626364");
        assert_eq!(tag_dir_name(ChunkTag(0)), "%00%00%00%00");
    }

    #[test]
    fn join_refuses_escapes() {
        let d = std::env::temp_dir();
        for bad in ["../x", "/etc/passwd", "a/../../b", ""] {
            assert!(safe_join(&d, bad).is_err(), "{bad}");
        }
    }
}
