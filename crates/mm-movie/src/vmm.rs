//! v3DMM movies (`.vmm`).
//!
//! v3DMM (Virtual 3D Movie Maker, 2004) runs retail 3D Movie Maker with community-made
//! *portable expansions* (VXPs: zips holding a `.cfg`, a `.3cn` and a `.3th`). A movie
//! saved through it is a `.vmm`: a `v3dmm` header naming the expansions it needs, the
//! zips of the ones it carries, then the ordinary chunky movie (`.3mm`) unchanged:
//!
//! ```text
//! "v3dmm" 01                          magic, version 1
//! u32 count                           dependencies, the base "3dmm" included
//! count × { u32 size, u16 len, len bytes of name }
//! for each size ≠ 0, in order: F0 0B, size bytes of zip, FE EB
//! the movie (CHN2 …) to the end of the file
//! ```
//!
//! Integers are little-endian. A zero size names content that is not carried: the base
//! product (`3dmm`) or a separately installed library (`3DMM Expansion Pack`,
//! `Nickelodeon`, `Doraemon`). Names are the expansions' display names (their `.cfg`'s
//! `Name=`), in the legacy single-byte code page.
//!
//! v3DMM mounts every portable expansion under one source, `Virtual3dmm/v3dmm`
//! (sid 6), so their `.3cn` and `.3th` files form one product whose chunk numbers the
//! expansions chose themselves. [`open`] reads the container, puts the carried
//! expansions' content files into such a product (in memory, never on disk), adds it to a
//! copy of the library for that movie only, and loads the movie against it.
//!
//! Everything here treats its input as hostile: every size is checked against the
//! bytes there are before use, the zips are read with entry-count and size budgets
//! ([`Limits`]), only top-level `.3cn`, `.3th` and `.cfg` members are taken (no paths,
//! no nested archives), nothing is written to disk and nothing is run.
//!
//! See `docs/formats/vmm.md`.

use std::ops::Range;
use std::sync::Arc;

use mm_content::archive::{self, ZipFiles};
use mm_content::{Library, OnceSource};
use mm_core::{Error, Osk, Result};

use crate::Movie;

/// The first bytes of a `.vmm`.
pub const MAGIC: &[u8; 5] = b"v3dmm";
/// The only container version v3DMM writes.
pub const VERSION: u8 = 1;
/// Before each carried expansion's zip.
pub const BLOCK_START: [u8; 2] = [0xF0, 0x0B];
/// After each carried expansion's zip.
pub const BLOCK_END: [u8; 2] = [0xFE, 0xEB];
/// The dependency name of the base product (3D Movie Maker itself).
pub const BASE_NAME: &str = "3dmm";
/// The source v3DMM registers portable expansions under (`Type=Portable`'s defaults in
/// the v3DMM manager: mount `v3dmm`, `regid` 6, `regname` this).
pub const PORTABLE_TITLE: &str = "Virtual3dmm/v3dmm";
/// The sid of [`PORTABLE_TITLE`].
pub const PORTABLE_SID: i32 = 6;
/// The directory (product) name the carried expansions are mounted as.
pub const PORTABLE_DIR: &str = "v3dmm";

/// Whether `bytes` look like a `.vmm` (start with [`MAGIC`]).
pub fn is_vmm(bytes: &[u8]) -> bool {
    bytes.starts_with(MAGIC)
}

/// One entry of the dependency list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dependency {
    /// The name's bytes, as stored.
    pub name: Vec<u8>,
    /// Where the carried zip is (without its markers); `None` for a dependency that is
    /// not carried (size 0).
    pub package: Option<Range<usize>>,
}

impl Dependency {
    /// The name for display (Windows-1252).
    pub fn display_name(&self) -> String {
        mm_core::stn::decode_single_byte(&self.name, Osk::SbWin)
    }

    /// Whether this is the base product, `3dmm`.
    pub fn is_base(&self) -> bool {
        self.package.is_none() && self.name.eq_ignore_ascii_case(BASE_NAME.as_bytes())
    }

    /// Whether this names separately installed content the file does not carry (a
    /// library such as `3DMM Expansion Pack`, or a portable expansion left out).
    pub fn is_external(&self) -> bool {
        self.package.is_none() && !self.is_base()
    }
}

/// A `.vmm`'s layout: what [`Container::parse`] read. Ranges index the bytes it was
/// parsed from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Container {
    /// The container version (always [`VERSION`] when parsed).
    pub version: u8,
    /// The dependencies, in file order.
    pub dependencies: Vec<Dependency>,
    /// The movie: a whole chunky file, to the end.
    pub movie: Range<usize>,
}

/// Most dependencies a container may list (the largest known has about 600).
pub const MAX_DEPENDENCIES: usize = 8192;

impl Container {
    /// Read the header and check the frame of every carried zip. The zips themselves
    /// are not read. Fails on anything that does not fit: an unknown version, a count
    /// or size past the end, a missing marker, no movie after the last zip.
    pub fn parse(bytes: &[u8]) -> Result<Container> {
        if !is_vmm(bytes) {
            return Err(Error::invalid("not a v3DMM movie (no v3dmm header)"));
        }
        let mut r = Reader { b: bytes, at: 5 };
        let version = r.u8()?;
        if version != VERSION {
            return Err(Error::unsupported(format!(
                "v3DMM container version {version} (only version {VERSION} is known)"
            )));
        }
        let count = r.u32()? as usize;
        // Each entry takes at least 6 bytes: a count the file can't hold is refused
        // before anything is allocated for it.
        if count > MAX_DEPENDENCIES || count > bytes.len().saturating_sub(r.at) / 6 {
            return Err(Error::invalid(format!(
                "v3DMM header: {count} dependencies (at most {MAX_DEPENDENCIES}, and as many as the file can hold)"
            )));
        }
        let mut sized = Vec::with_capacity(count);
        for i in 0..count {
            let size = r.u32()? as usize;
            let len = r.u16()? as usize;
            let name = r
                .take(len)
                .map_err(|_| {
                    Error::invalid(format!(
                        "v3DMM header: dependency {i}'s name runs past the end"
                    ))
                })?
                .to_vec();
            sized.push((name, size));
        }
        let mut dependencies = Vec::with_capacity(count);
        for (name, size) in sized {
            let package = if size == 0 {
                None
            } else {
                let shown = mm_core::stn::decode_single_byte(&name, Osk::SbWin);
                if r.take(2).ok() != Some(&BLOCK_START[..]) {
                    return Err(Error::invalid(format!(
                        "v3DMM: no start marker before \"{shown}\"'s zip at byte {}",
                        r.at
                    )));
                }
                let start = r.at;
                r.take(size).map_err(|_| {
                    Error::invalid(format!(
                        "v3DMM: \"{shown}\"'s zip ({size} bytes at byte {start}) runs past the end"
                    ))
                })?;
                if r.take(2).ok() != Some(&BLOCK_END[..]) {
                    return Err(Error::invalid(format!(
                        "v3DMM: no end marker after \"{shown}\"'s zip"
                    )));
                }
                Some(start..start + size)
            };
            dependencies.push(Dependency { name, package });
        }
        if r.at >= bytes.len() {
            return Err(Error::invalid("v3DMM: no movie after the header"));
        }
        Ok(Container {
            version,
            dependencies,
            movie: r.at..bytes.len(),
        })
    }

    /// The carried expansions: `(index in dependencies, dependency)`.
    pub fn packages(&self) -> impl Iterator<Item = (usize, &Dependency)> {
        self.dependencies
            .iter()
            .enumerate()
            .filter(|(_, d)| d.package.is_some())
    }

    /// The dependencies the file names but does not carry, the base excepted.
    pub fn external(&self) -> impl Iterator<Item = &Dependency> {
        self.dependencies.iter().filter(|d| d.is_external())
    }

    /// Write a container: `dependencies` as `(name, carried zip)` in order, then `movie`.
    pub fn write(dependencies: &[(&[u8], Option<&[u8]>)], movie: &[u8]) -> Result<Vec<u8>> {
        let too_big = |what: &str| Error::too_large(format!("v3DMM: {what} too large"));
        let mut out = Vec::new();
        out.extend_from_slice(MAGIC);
        out.push(VERSION);
        let n = u32::try_from(dependencies.len()).map_err(|_| too_big("dependency list"))?;
        out.extend_from_slice(&n.to_le_bytes());
        for (name, zip) in dependencies {
            let size = zip.map_or(Ok(0), |z| {
                u32::try_from(z.len()).map_err(|_| too_big("zip"))
            })?;
            let len = u16::try_from(name.len()).map_err(|_| too_big("name"))?;
            out.extend_from_slice(&size.to_le_bytes());
            out.extend_from_slice(&len.to_le_bytes());
            out.extend_from_slice(name);
        }
        for zip in dependencies.iter().filter_map(|(_, z)| *z) {
            if zip.is_empty() {
                continue;
            }
            out.extend_from_slice(&BLOCK_START);
            out.extend_from_slice(zip);
            out.extend_from_slice(&BLOCK_END);
        }
        out.extend_from_slice(movie);
        Ok(out)
    }
}

/// A zip of `(name, bytes)` files, stored uncompressed: the form of an expansion
/// (`name.cfg`, `name.3cn`, `name.3th`) for tools and tests that make one.
pub fn stored_zip(files: &[(&str, &[u8])]) -> Result<Vec<u8>> {
    let too_big = || Error::too_large("zip: too large for a plain (non-zip64) archive");
    let mut out = Vec::new();
    let mut dir = Vec::new();
    for (name, data) in files {
        let at = u32::try_from(out.len()).map_err(|_| too_big())?;
        let n = u32::try_from(data.len()).map_err(|_| too_big())?;
        let name_len = u16::try_from(name.len()).map_err(|_| too_big())?;
        let mut common = Vec::with_capacity(26);
        common.extend(20u16.to_le_bytes()); // version needed
        common.extend(0u16.to_le_bytes()); // flags
        common.extend(0u16.to_le_bytes()); // stored
        common.extend([0u8, 0, 0x21, 0]); // 00:00, 1980-01-01
        common.extend(crc32(data).to_le_bytes());
        common.extend(n.to_le_bytes());
        common.extend(n.to_le_bytes());
        common.extend(name_len.to_le_bytes());
        common.extend(0u16.to_le_bytes()); // extra
        out.extend(b"PK\x03\x04");
        out.extend(&common);
        out.extend(name.as_bytes());
        out.extend(*data);
        dir.extend(b"PK\x01\x02");
        dir.extend(20u16.to_le_bytes()); // made by
        dir.extend(&common);
        dir.extend([0u8; 6]); // comment, disk, internal attributes
        dir.extend(0u32.to_le_bytes()); // external attributes
        dir.extend(at.to_le_bytes());
        dir.extend(name.as_bytes());
    }
    let count = u16::try_from(files.len()).map_err(|_| too_big())?;
    let at = u32::try_from(out.len()).map_err(|_| too_big())?;
    let dir_len = u32::try_from(dir.len()).map_err(|_| too_big())?;
    out.extend(&dir);
    out.extend(b"PK\x05\x06");
    out.extend([0u8; 4]); // disk numbers
    out.extend(count.to_le_bytes());
    out.extend(count.to_le_bytes());
    out.extend(dir_len.to_le_bytes());
    out.extend(at.to_le_bytes());
    out.extend(0u16.to_le_bytes()); // comment
    Ok(out)
}

/// CRC-32 (IEEE), as zips use.
fn crc32(data: &[u8]) -> u32 {
    let mut c = !0u32;
    for &b in data {
        c ^= u32::from(b);
        for _ in 0..8 {
            c = if c & 1 != 0 {
                (c >> 1) ^ 0xEDB8_8320
            } else {
                c >> 1
            };
        }
    }
    !c
}

/// Bounded little-endian reads.
struct Reader<'a> {
    b: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let end = self
            .at
            .checked_add(n)
            .filter(|&e| e <= self.b.len())
            .ok_or_else(|| Error::invalid("v3DMM header: truncated"))?;
        let s = &self.b[self.at..end];
        self.at = end;
        Ok(s)
    }
    fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }
    fn u16(&mut self) -> Result<u16> {
        let s = self.take(2)?;
        Ok(u16::from_le_bytes([s[0], s[1]]))
    }
    fn u32(&mut self) -> Result<u32> {
        let s = self.take(4)?;
        Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    }
}

/// Where the movie is in a `.vmm` whose framing [`Container::parse`] refuses (a zip
/// with the wrong size, a damaged marker): the last `CHN2` header whose file size
/// (`fpMac`) reaches exactly to the end. `None` when there is none.
pub fn find_movie(bytes: &[u8]) -> Option<Range<usize>> {
    if !is_vmm(bytes) {
        return None;
    }
    let mut found = None;
    let mut from = MAGIC.len();
    while let Some(i) = bytes
        .get(from..)?
        .windows(4)
        .position(|w| w == b"CHN2")
        .map(|i| i + from)
    {
        from = i + 4;
        let Some(h) = bytes.get(i..i + 20) else {
            break;
        };
        let fp_mac = u32::from_le_bytes([h[16], h[17], h[18], h[19]]) as usize;
        // Little-endian byte order (`0x0001`): every v3DMM save is from Windows.
        if h[12..14] == [1, 0] && i.checked_add(fp_mac) == Some(bytes.len()) {
            found = Some(i..bytes.len());
        }
    }
    found
}

/// The movie inside `bytes`: the whole of it for a `.3mm`, the chunky file at the end
/// of a `.vmm`. Errors only for a `.vmm` whose movie can't be found.
pub fn movie_range(bytes: &[u8]) -> Result<Range<usize>> {
    if !is_vmm(bytes) {
        return Ok(0..bytes.len());
    }
    match Container::parse(bytes) {
        Ok(c) => Ok(c.movie),
        Err(e) => find_movie(bytes).ok_or(e),
    }
}

/// Budgets for reading the carried expansions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Most carried expansions read (later ones are left out).
    pub packages: usize,
    /// Most entries in one expansion's zip (all entries, wanted or not).
    pub package_entries: usize,
    /// Largest uncompressed file taken from an expansion.
    pub file_bytes: u64,
    /// Largest total of uncompressed bytes taken from all of a movie's expansions
    /// (every byte inflated counts, `.cfg` files included).
    pub total_bytes: u64,
    /// Most content files (`.3cn`, `.3th`) taken from one expansion (a real one has 2).
    pub package_files: usize,
    /// Most content files taken from all of a movie's expansions.
    pub files: usize,
    /// Largest `.cfg` read (a real one is a few hundred bytes).
    pub cfg_bytes: u64,
    /// Largest `.vmm` file opened. Its expansions are inflated beside it and the bytes
    /// before the movie are kept while it is open, so a browser tab takes less than a
    /// `.3mm` (the players' own cap, 256 MiB).
    pub vmm_bytes: u64,
}

impl Default for Limits {
    /// Sized for the target: a browser tab (wasm32) gets less than a desktop process.
    fn default() -> Self {
        if cfg!(target_arch = "wasm32") {
            Limits {
                packages: 2048,
                package_entries: 256,
                file_bytes: 128 << 20,
                total_bytes: 384 << 20,
                package_files: 16,
                files: 4096,
                cfg_bytes: 64 << 10,
                vmm_bytes: 128 << 20,
            }
        } else {
            Limits {
                packages: 4096,
                package_entries: 256,
                file_bytes: 256 << 20,
                total_bytes: 1 << 30,
                package_files: 16,
                files: 8192,
                cfg_bytes: 64 << 10,
                vmm_bytes: 4 << 30,
            }
        }
    }
}

/// An expansion's `.cfg`: `Key=Value` lines.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Cfg {
    /// Every field, in file order (keys as written).
    pub fields: Vec<(String, String)>,
}

impl Cfg {
    /// Parse a `.cfg` (Windows-1252 text, LF or CRLF; `#` starts a comment line).
    pub fn parse(bytes: &[u8]) -> Cfg {
        let text = mm_core::stn::decode_single_byte(bytes, Osk::SbWin);
        let fields = text
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .filter_map(|l| l.split_once('='))
            .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
            .take(256)
            .collect();
        Cfg { fields }
    }

    /// A field by case-insensitive key.
    pub fn get(&self, key: &str) -> Option<&str> {
        self.fields
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .map(|(_, v)| v.as_str())
    }

    /// `Type=` (`Portable` for every known expansion; absent means portable to v3DMM).
    pub fn kind(&self) -> Option<&str> {
        self.get("Type")
    }

    /// `Content=` (`Textures`, `Actors`, `Props`, `Backgrounds`, `fonts`, `3D words`…).
    pub fn content(&self) -> Option<&str> {
        self.get("Content").or_else(|| self.get("Contents"))
    }

    /// Whether v3DMM would mount it under the shared portable source: `Type=Portable`,
    /// or a type that names no mount point and registration of its own (it is read the
    /// same way, with a note).
    pub fn is_portable(&self) -> bool {
        self.kind()
            .is_none_or(|t| t.eq_ignore_ascii_case("Portable"))
    }
}

/// What became of one carried expansion.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PackageReport {
    /// Its display name, from the dependency list.
    pub name: String,
    /// Its `.cfg`, if it had one.
    pub cfg: Option<Cfg>,
    /// The content and thumbnail files it added (as mounted).
    pub files: Vec<String>,
    /// Members not taken (other kinds of file, files in folders, duplicates), with why.
    pub ignored: Vec<String>,
    /// Why it could not be used at all.
    pub error: Option<String>,
}

/// The carried expansions read into one product (see [`portable_library`]).
#[derive(Debug, Default)]
pub struct Portable {
    /// A library holding only the product [`PORTABLE_DIR`] at [`PORTABLE_SID`]
    /// (`None` when no expansion gave a file).
    pub library: Option<Library>,
    /// One per carried expansion, in file order.
    pub packages: Vec<PackageReport>,
    /// Problems not tied to one expansion (a budget reached).
    pub warnings: Vec<String>,
    /// Bytes inflated from all the zips, expansions that failed included: what
    /// [`Limits::total_bytes`] bounds.
    pub inflated: u64,
}

/// File name extension, lowercased.
fn ext(name: &str) -> String {
    name.rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default()
}

/// Read the carried expansions of `c` (parsed from `bytes`) into one in-memory
/// product, as v3DMM mounts them: each zip's top-level `.3cn` and `.3th` files side by
/// side under [`PORTABLE_DIR`]; where two expansions hold a file of the same name
/// (ignoring case), the first one's is used. An expansion that can't be read is left
/// out and reported; nothing here fails the movie.
///
/// Members are chosen from the zip's directory before anything is inflated: files in
/// folders, other kinds of file, names already taken, files past
/// [`Limits::package_files`] or [`Limits::files`] and `.cfg` files over
/// [`Limits::cfg_bytes`] are listed as left out and never read. Every byte inflated counts
/// against [`Limits::total_bytes`].
pub fn portable_library(bytes: &[u8], c: &Container, limits: &Limits) -> Portable {
    use std::collections::HashSet;
    let mut out = Portable::default();
    let mut source = OnceSource::new("v3dmm expansions carried by the movie");
    // Lowercased names of the files taken so far (v3DMM's mounts ignore case).
    let mut names: HashSet<String> = HashSet::new();
    let mut taken: u64 = 0;
    for (n, (_, dep)) in c.packages().enumerate() {
        let mut report = PackageReport {
            name: dep.display_name(),
            ..Default::default()
        };
        if n >= limits.packages {
            out.warnings.push(format!(
                "only the first {} carried expansions are read",
                limits.packages
            ));
            break;
        }
        let left = limits.total_bytes.saturating_sub(taken);
        if left == 0 {
            out.warnings.push(format!(
                "the carried expansions hold more than {} MiB; the rest are left out",
                limits.total_bytes >> 20
            ));
            break;
        }
        if names.len() >= limits.files {
            out.warnings.push(format!(
                "the carried expansions hold more than {} files; the rest are left out",
                limits.files
            ));
            break;
        }
        let Some(zip) = dep.package.clone().and_then(|r| bytes.get(r)) else {
            continue;
        };
        let mut skipped = Vec::new();
        // This zip's content files (lowercased) and whether its .cfg was taken.
        let mut mine: HashSet<String> = HashSet::new();
        let mut cfg = false;
        let room = limits.files - names.len();
        let want = |e: &archive::Entry| {
            let name = e.name;
            let why = if e.leaves_archive {
                Some("its path leaves the archive".to_string())
            } else if name.contains(['/', '\\']) {
                Some("in a folder (v3DMM reads only the top level)".into())
            } else {
                match ext(name).as_str() {
                    "cfg" if cfg => Some("a second .cfg".into()),
                    "cfg" if e.size > limits.cfg_bytes => {
                        Some(format!("a .cfg larger than {} KiB", limits.cfg_bytes >> 10))
                    }
                    "cfg" => {
                        cfg = true;
                        None
                    }
                    "3cn" | "3th" => {
                        let key = name.to_ascii_lowercase();
                        if mine.contains(&key) {
                            Some("this expansion has another file of that name".into())
                        } else if names.contains(&key) {
                            Some("an earlier expansion has a file of that name".into())
                        } else if mine.len() >= limits.package_files.min(room) {
                            Some(format!(
                                "more content files than the {} read",
                                limits.package_files.min(room)
                            ))
                        } else {
                            mine.insert(key);
                            None
                        }
                    }
                    _ => Some("not a .3cn, .3th or .cfg".into()),
                }
            };
            match why {
                Some(w) => {
                    skipped.push(format!("{name}: {w}"));
                    false
                }
                None => true,
            }
        };
        let zl = archive::Limits {
            archive_bytes: zip.len() as u64,
            entries: limits.package_entries,
            total_bytes: left,
            entry_bytes: limits.file_bytes,
        };
        let zf = ZipFiles::with_filter(zip.to_vec(), want, zl);
        report.ignored = skipped;
        // Read until done or the first error; every byte inflated is charged, whether
        // the expansion is then used or not, so one that fails (a bad checksum, a size
        // that lies) does not hand the next a fresh budget.
        let files = zf.and_then(|mut zf| {
            let mut files = Vec::new();
            let mut r = Ok(());
            while let Some(f) = zf.next_file() {
                match f {
                    Ok(f) => files.push(f),
                    Err(e) => {
                        r = Err(e);
                        break;
                    }
                }
            }
            let used = zf.inflated_bytes();
            taken = taken.saturating_add(used);
            out.inflated = out.inflated.saturating_add(used);
            r.map(|()| files)
        });
        let files = match files {
            Ok(f) => f,
            Err(e) => {
                report.error = Some(e.to_string());
                out.packages.push(report);
                continue;
            }
        };
        let mut added = Vec::new();
        for (name, data) in files {
            if ext(&name) == "cfg" {
                report.cfg = Some(Cfg::parse(&data));
                continue;
            }
            names.insert(name.to_ascii_lowercase());
            added.push(name.clone());
            source.insert(name, data);
        }
        if let Some(cfg) = &report.cfg
            && !cfg.is_portable()
        {
            report.ignored.push(format!(
                "Type={}: read as a portable expansion",
                cfg.kind().unwrap_or_default()
            ));
        }
        if report.cfg.is_none() {
            report.ignored.push("no .cfg (read anyway)".into());
        }
        report.files = added;
        out.packages.push(report);
    }
    if names.is_empty() {
        return out;
    }
    let mut lib = Library::new();
    if let Err(e) = lib.add_product(PORTABLE_SID, PORTABLE_DIR, source) {
        out.warnings.push(format!("the carried expansions: {e}"));
        return out;
    }
    lib.register(PORTABLE_SID, PORTABLE_TITLE);
    // Open every file now (one pass over the product's files, not a lookup each): one
    // that is not a chunky file is reported (and skipped by lookups) rather than found
    // missing later.
    if let Some(p) = lib.product(PORTABLE_SID) {
        let mut bad = std::collections::HashMap::new();
        for kind in [
            mm_content::FileKind::Content,
            mm_content::FileKind::Thumbnails,
        ] {
            for (name, r) in p.files_of(kind) {
                if let Err(e) = r {
                    bad.insert(name.to_ascii_lowercase(), format!("{name}: {e}"));
                }
            }
        }
        for r in &mut out.packages {
            let mut gone = Vec::new();
            r.files
                .retain(|f| match bad.remove(&f.to_ascii_lowercase()) {
                    None => true,
                    Some(e) => {
                        gone.push(e);
                        false
                    }
                });
            r.ignored.extend(gone);
        }
    }
    out.library = Some(lib);
    out
}

/// Whether `p` is v3DMM's portable source: a folder `v3dmm` (an installed v3DMM's
/// expansions) or a product registered as `Virtual3dmm/v3dmm`.
fn is_portable_product(p: &mm_content::Product) -> bool {
    p.dir_name().eq_ignore_ascii_case(PORTABLE_DIR)
        || p.registered_title()
            .is_some_and(|t| t.eq_ignore_ascii_case(PORTABLE_TITLE))
}

/// A copy of `base` with the carried expansions (`mods`, from [`portable_library`]) for
/// one movie. When `base` already has v3DMM's portable source (an installed v3DMM's
/// `v3dmm` folder), the two become one product, as v3DMM mounts every portable
/// expansion under that one source: the carried files first, so on a name both have
/// the carried one is used (v3DMM activates exactly the movie's own expansions, an
/// installed copy of one standing in for it), then the installed files the movie
/// doesn't carry. Otherwise the carried product is added beside the others (a local sid
/// when 6 is taken; the movie's source list binds it by title).
///
/// Programs that read the expansions themselves ([`split`] against an empty library,
/// then the content) use this too, so every one combines them the same way.
pub fn with_carried(base: &Library, mods: Library, warnings: &mut Vec<String>) -> Library {
    let mut lib = base.clone();
    let installed = base
        .products()
        .iter()
        .find(|p| is_portable_product(p))
        .map(|p| (p.sid, p.describe()));
    if let (Some((sid, what)), Some(carried)) = (installed, mods.product(PORTABLE_SID)) {
        match lib.layer_product(sid, carried) {
            Ok(hidden) => {
                warnings.push(format!(
                    "the carried expansions are used together with the installed v3DMM expansions ({what}){}",
                    if hidden == 0 {
                        String::new()
                    } else {
                        format!("; {hidden} installed file(s) of the same name are replaced by the carried ones")
                    }
                ));
                return lib;
            }
            Err(e) => warnings.push(format!("the installed v3DMM expansions: {e}")),
        }
    }
    lib.merge(mods);
    lib
}

/// What [`open`] found in a `.vmm`.
#[derive(Debug, Clone)]
pub struct VmmInfo {
    /// The layout (`None` when the framing was damaged and the movie was found by
    /// [`find_movie`]; no expansion is read then).
    pub container: Option<Container>,
    /// Everything before the movie, as read: saving the movie again behind these bytes
    /// keeps the expansions ([`VmmInfo::wrap`]). Kept whole for as long as the movie is
    /// open (it holds the carried zips, up to the file's size less the movie): the
    /// editor saves with it, and the player gives the file back whole when it reopens a
    /// movie against other content (`wrap` of the movie it holds).
    pub prefix: Arc<Vec<u8>>,
    /// Per carried expansion.
    pub packages: Vec<PackageReport>,
    /// Named but not carried (libraries such as `3DMM Expansion Pack`), display names.
    pub external: Vec<String>,
    /// Problems reading the container or its expansions.
    pub warnings: Vec<String>,
}

impl VmmInfo {
    /// How many expansions the file carries (whether read or not).
    pub fn carried(&self) -> usize {
        self.container.as_ref().map_or(0, |c| c.packages().count())
    }

    /// How many carried expansions were read and gave at least one file.
    pub fn read(&self) -> usize {
        self.packages
            .iter()
            .filter(|p| p.error.is_none() && !p.files.is_empty())
            .count()
    }

    /// A `.vmm` with the same header and expansions around another movie: with the movie
    /// it was opened with, the file's bytes as read. A stable part of the API (the
    /// player's reopen and the editor's save use it).
    pub fn wrap(&self, movie: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.prefix.len() + movie.len());
        out.extend_from_slice(&self.prefix);
        out.extend_from_slice(movie);
        out
    }

    /// One line per thing worth telling a user: expansions that could not be read,
    /// files left out, libraries not carried.
    pub fn notes(&self) -> Vec<String> {
        let mut out = self.warnings.clone();
        for p in &self.packages {
            if let Some(e) = &p.error {
                out.push(format!("expansion \"{}\" not read: {e}", p.name));
            }
        }
        if !self.external.is_empty() {
            out.push(format!(
                "not carried by the file (install separately): {}",
                self.external.join(", ")
            ));
        }
        out
    }
}

/// A movie file split for loading: the chunky movie, and for a `.vmm` its container.
#[derive(Debug)]
pub struct Split {
    /// The movie (a whole chunky file).
    pub movie: Vec<u8>,
    /// The library with the movie's carried expansions (`None`: use the base library).
    pub library: Option<Library>,
    /// For a `.vmm`.
    pub vmm: Option<VmmInfo>,
}

impl Split {
    /// The library to load and play the movie with.
    pub fn library<'a>(&'a self, base: &'a Library) -> &'a Library {
        self.library.as_ref().unwrap_or(base)
    }
}

/// Split a movie file: a `.3mm` is passed through untouched (no copy, `library` and
/// `vmm` `None`); a `.vmm`'s movie is cut out and its carried expansions are added to
/// a copy of `base` (cheap: products are shared) that only this movie uses.
pub fn split(base: &Library, bytes: Vec<u8>, limits: &Limits) -> Result<Split> {
    if !is_vmm(&bytes) {
        return Ok(Split {
            movie: bytes,
            library: None,
            vmm: None,
        });
    }
    if bytes.len() as u64 > limits.vmm_bytes {
        return Err(Error::too_large(format!(
            "a v3DMM movie larger than {} MB (this one is {} MB)",
            limits.vmm_bytes >> 20,
            bytes.len() >> 20
        )));
    }
    let (container, movie, mut warnings) = match Container::parse(&bytes) {
        Ok(c) => {
            let m = c.movie.clone();
            (Some(c), m, Vec::new())
        }
        Err(e) => match find_movie(&bytes) {
            Some(m) => {
                let w = format!(
                    "{e}; the movie was found at byte {} and is played without the expansions",
                    m.start
                );
                (None, m, vec![w])
            }
            None => return Err(e),
        },
    };
    let (packages, external, library) = match &container {
        Some(c) => {
            let p = portable_library(&bytes, c, limits);
            warnings.extend(p.warnings);
            let library = p
                .library
                .map(|mods| with_carried(base, mods, &mut warnings));
            let external = c.external().map(Dependency::display_name).collect();
            (p.packages, external, library)
        }
        None => (Vec::new(), Vec::new(), None),
    };
    let mut prefix = bytes;
    let movie = prefix.split_off(movie.start);
    prefix.shrink_to_fit();
    Ok(Split {
        movie,
        library,
        vmm: Some(VmmInfo {
            container,
            prefix: Arc::new(prefix),
            packages,
            external,
            warnings,
        }),
    })
}

/// A movie loaded from a `.3mm` or `.vmm`.
#[derive(Debug)]
pub struct Opened {
    pub movie: Movie,
    /// The library the movie was loaded against, when it is not the base one (a `.vmm`
    /// with expansions). Anything resolving through [`Movie::sources`] later must use
    /// this one ([`Opened::library`]).
    pub library: Option<Library>,
    /// For a `.vmm`.
    pub vmm: Option<VmmInfo>,
}

impl Opened {
    /// The library to play or resolve the movie's content with.
    pub fn library<'a>(&'a self, base: &'a Library) -> &'a Library {
        self.library.as_ref().unwrap_or(base)
    }
}

/// [`Movie::load_bytes`] for a `.3mm` or a `.vmm` (see [`split`]), with the default
/// [`Limits`].
pub fn open(base: &Library, bytes: Vec<u8>) -> Result<Opened> {
    let Split {
        movie,
        library,
        vmm,
    } = split(base, bytes, &Limits::default())?;
    let movie = Movie::load_bytes(library.as_ref().unwrap_or(base), movie)?;
    Ok(Opened {
        movie,
        library,
        vmm,
    })
}

#[cfg(test)]
mod tests;
