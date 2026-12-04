//! Read-only ISO 9660 images (CD images such as 3D Movie Maker's `3DMOVIE.ISO`), pure
//! Rust, for any `Read + Seek` (a file, a CD device, or bytes in memory).
//!
//! [`IsoImage::open`] reads the volume descriptors and walks the directory tree once,
//! preferring a Joliet tree (long Unicode names) when the image has one, else the primary
//! tree (8.3 names; the `;1` version suffix is dropped). [`IsoImage::read`] then reads one
//! file's bytes. Rock Ridge, multi-extent and interleaved files, and multi-session images
//! are not supported: such files are left out of the listing.
//!
//! Images are untrusted input. Every offset is checked against the image's length,
//! directories are visited at most once (no loops), and [`Limits`] caps the directory
//! sizes, the depth, the number of entries and the size of a file read. Names are checked
//! to be single path components (no `/`, `\`, `..`, control characters); entries with
//! other names are left out. A directory whose bytes overlap a directory already read is
//! listed but not read again, so each byte of directory data is parsed at most once per
//! tree. Opening has an overall budget, shared by the Joliet tree and the primary tree it
//! falls back to: directory bytes read ([`Limits::max_total_dir_bytes`]), directory
//! records parsed, skipped ones included ([`Limits::max_records`]), and the bytes of the
//! paths listed ([`Limits::max_path_bytes`]). The default limits bound a hostile image to
//! about a second of work and a few hundred megabytes of memory (the listing and its
//! index; 16 MiB of paths at most). Lookups ([`IsoImage::list`],
//! [`IsoImage::find`]) use an index made during the walk. Nothing panics on malformed
//! input (`fuzz/`).
//!
//! [`write::build`] makes small images (tests, fuzz seeds).

#![forbid(unsafe_code)]

use std::collections::{HashMap, HashSet};
use std::io::{Read, Seek, SeekFrom};

pub use mm_core::{Error, Result};

pub mod write;

/// The sector size of the volume descriptors (always 2048).
pub const SECTOR: u64 = 2048;

/// The first volume descriptor's sector.
const FIRST_DESCRIPTOR: u64 = 16;

/// Volume descriptors read at most (real images have 2 to 4).
const MAX_DESCRIPTORS: u64 = 32;

/// Caps on what an image may make the reader do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Largest directory (bytes) read.
    pub max_dir_bytes: u32,
    /// Most entries (files and directories) listed in all.
    pub max_entries: usize,
    /// Deepest directory level walked (the root's children are level 1).
    pub max_depth: usize,
    /// Largest file [`IsoImage::read`] returns.
    pub max_file_bytes: u64,
    /// Most directory bytes read while opening, in all (both trees).
    pub max_total_dir_bytes: u64,
    /// Most directory records parsed while opening, skipped ones included.
    pub max_records: usize,
    /// Most bytes of paths listed while opening, in all (both trees).
    pub max_path_bytes: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_dir_bytes: 4 << 20,
            max_entries: 100_000,
            max_depth: 16,
            max_file_bytes: 1 << 30,
            max_total_dir_bytes: 64 << 20,
            max_records: 1_000_000,
            max_path_bytes: 16 << 20,
        }
    }
}

/// A file or directory in the image.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// The path from the image's root, `/`-separated, without a leading `/`
    /// (`3DMOVIE/TMPLS.3CN`).
    pub path: String,
    /// A directory (else a file).
    pub is_dir: bool,
    /// The first byte of the data in the image.
    pub offset: u64,
    /// The size in bytes.
    pub size: u32,
}

impl Entry {
    /// The last path component.
    pub fn name(&self) -> &str {
        self.path.rsplit('/').next().unwrap_or(&self.path)
    }

    /// The directory holding it (`""` at the root).
    pub fn parent(&self) -> &str {
        self.path.rsplit_once('/').map_or("", |(d, _)| d)
    }
}

/// An opened ISO 9660 image.
#[derive(Debug)]
pub struct IsoImage<R> {
    reader: R,
    len: u64,
    volume_id: String,
    joliet: bool,
    entries: Vec<Entry>,
    /// Lower-cased (ASCII) path → index in `entries`.
    by_path: HashMap<String, usize>,
    /// Lower-cased (ASCII) directory path → its children's indices in `entries`, in order.
    children: HashMap<String, Vec<usize>>,
    limits: Limits,
}

/// What is left of the work budget while opening.
struct Budget {
    dir_bytes: u64,
    records: usize,
    path_bytes: u64,
}

/// Whether `r` holds an ISO 9660 image (`CD001` at the first volume descriptor). Leaves
/// the position anywhere.
pub fn is_iso<R: Read + Seek>(r: &mut R) -> bool {
    let mut b = [0u8; 6];
    r.seek(SeekFrom::Start(FIRST_DESCRIPTOR * SECTOR + 1))
        .is_ok()
        && r.read_exact(&mut b[..5]).is_ok()
        && &b[..5] == b"CD001"
}

/// The parts of a volume descriptor this reader uses.
struct Volume {
    root: Record,
    block: u64,
    id: String,
}

/// A parsed directory record.
#[derive(Clone, Debug)]
struct Record {
    name: Vec<u8>,
    extent: u64,
    size: u32,
    flags: u8,
    interleaved: bool,
}

const FLAG_DIR: u8 = 0x02;
const FLAG_MULTI_EXTENT: u8 = 0x80;

fn le32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn le16(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

/// One directory record at the start of `b`; `None` when malformed.
fn parse_record(b: &[u8]) -> Option<Record> {
    let len = usize::from(*b.first()?);
    if len < 34 || len > b.len() {
        return None;
    }
    let ext_attr = u64::from(b[1]);
    let extent = u64::from(le32(b, 2)?) + ext_attr;
    let size = le32(b, 10)?;
    let flags = b[25];
    let interleaved = b[26] != 0 || b[27] != 0;
    let name_len = usize::from(b[32]);
    let name = b.get(33..33 + name_len)?;
    if 33 + name_len > len {
        return None;
    }
    Some(Record {
        name: name.to_vec(),
        extent,
        size,
        flags,
        interleaved,
    })
}

/// A record's name as one safe path component: the `;N` version and a trailing `.`
/// dropped. `None` for `.`/`..` records and unsafe names.
fn decode_name(raw: &[u8], joliet: bool) -> Option<String> {
    if raw == [0] || raw == [1] || raw.is_empty() {
        return None;
    }
    let mut name = if joliet {
        if !raw.len().is_multiple_of(2) {
            return None;
        }
        let units = raw
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&c| u16::from_be_bytes(c));
        char::decode_utf16(units)
            .collect::<std::result::Result<String, _>>()
            .ok()?
    } else {
        if !raw.is_ascii() {
            return None;
        }
        String::from_utf8(raw.to_vec()).ok()?
    };
    if let Some((stem, version)) = name.rsplit_once(';')
        && version.bytes().all(|c| c.is_ascii_digit())
    {
        name.truncate(stem.len());
    }
    if name.ends_with('.') && name.len() > 1 {
        name.pop();
    }
    let unsafe_name = name.is_empty()
        || name == "."
        || name == ".."
        || name
            .chars()
            .any(|c| c.is_control() || matches!(c, '/' | '\\'));
    (!unsafe_name).then_some(name)
}

impl<R: Read + Seek> IsoImage<R> {
    /// Open an image with the default [`Limits`].
    pub fn open(reader: R) -> Result<Self> {
        Self::with_limits(reader, Limits::default())
    }

    /// Open an image with explicit limits.
    pub fn with_limits(mut reader: R, limits: Limits) -> Result<Self> {
        let len = reader.seek(SeekFrom::End(0))?;
        if len < (FIRST_DESCRIPTOR + 1) * SECTOR {
            return Err(Error::invalid("not an ISO 9660 image (too small)"));
        }
        let mut primary = None;
        let mut joliet = None;
        let mut buf = vec![0u8; SECTOR as usize];
        for s in FIRST_DESCRIPTOR..FIRST_DESCRIPTOR + MAX_DESCRIPTORS {
            if (s + 1) * SECTOR > len {
                break;
            }
            reader.seek(SeekFrom::Start(s * SECTOR))?;
            reader.read_exact(&mut buf)?;
            if &buf[1..6] != b"CD001" {
                if s == FIRST_DESCRIPTOR {
                    return Err(Error::invalid("not an ISO 9660 image (no CD001)"));
                }
                break;
            }
            match buf[0] {
                255 => break,
                1 if primary.is_none() => primary = Self::volume(&buf, false),
                2 if joliet.is_none() && is_joliet_escape(&buf[88..120]) => {
                    joliet = Self::volume(&buf, true)
                }
                _ => {}
            }
        }
        let mut img = IsoImage {
            reader,
            len,
            volume_id: String::new(),
            joliet: false,
            entries: Vec::new(),
            by_path: HashMap::new(),
            children: HashMap::new(),
            limits,
        };
        // Joliet first; a Joliet tree that can't be read falls back to the primary one,
        // with what is left of the budget.
        let mut budget = Budget {
            dir_bytes: limits.max_total_dir_bytes,
            records: limits.max_records,
            path_bytes: limits.max_path_bytes,
        };
        let mut last_err = None;
        for (vol, is_joliet) in [(joliet, true), (primary, false)] {
            let Some(vol) = vol else { continue };
            match img.walk(&vol, is_joliet, &mut budget) {
                Ok(entries) => {
                    img.index(entries);
                    img.joliet = is_joliet;
                    img.volume_id = vol.id;
                    return Ok(img);
                }
                Err(e) => last_err = Some(e),
            }
        }
        Err(last_err
            .unwrap_or_else(|| Error::invalid("ISO image has no primary volume descriptor")))
    }

    fn volume(d: &[u8], joliet: bool) -> Option<Volume> {
        let block = u64::from(le16(d, 128)?);
        if !(512..=2048).contains(&block) || !block.is_power_of_two() {
            return None;
        }
        let root = parse_record(&d[156..190])?;
        if root.flags & FLAG_DIR == 0 {
            return None;
        }
        let id = &d[40..72];
        let id = if joliet {
            let units = id.as_chunks::<2>().0.iter().map(|&c| u16::from_be_bytes(c));
            char::decode_utf16(units)
                .map(|c| c.unwrap_or('?'))
                .collect::<String>()
        } else {
            id.iter()
                .map(|&c| {
                    if c.is_ascii_graphic() || c == b' ' {
                        c as char
                    } else {
                        '?'
                    }
                })
                .collect()
        };
        Some(Volume {
            root,
            block,
            id: id.trim_end_matches([' ', '\0']).to_string(),
        })
    }

    /// Byte offset and checked bounds of an extent.
    fn span(&self, extent: u64, block: u64, size: u64) -> Option<u64> {
        let start = extent.checked_mul(block)?;
        (start.checked_add(size)? <= self.len).then_some(start)
    }

    /// Keep `entries` (sorted by path) and index them by path and by directory.
    fn index(&mut self, entries: Vec<Entry>) {
        self.by_path = HashMap::with_capacity(entries.len());
        self.children = HashMap::new();
        for (i, e) in entries.iter().enumerate() {
            self.by_path.insert(e.path.to_ascii_lowercase(), i);
            self.children
                .entry(e.parent().to_ascii_lowercase())
                .or_default()
                .push(i);
        }
        self.entries = entries;
    }

    /// Every entry under the volume's root, breadth first, sorted by path at the end.
    fn walk(&mut self, vol: &Volume, joliet: bool, budget: &mut Budget) -> Result<Vec<Entry>> {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        // (extent, size, path, depth)
        let mut queue = std::collections::VecDeque::new();
        queue.push_back((vol.root.extent, vol.root.size, String::new(), 0usize));
        seen.insert(vol.root.extent);
        // The byte ranges of the directories read, disjoint: start -> end.
        let mut read: std::collections::BTreeMap<u64, u64> = std::collections::BTreeMap::new();
        let mut buf = Vec::new();
        while let Some((extent, size, path, depth)) = queue.pop_front() {
            if size > self.limits.max_dir_bytes {
                return Err(Error::too_large(format!(
                    "ISO directory /{path} is {size} bytes"
                )));
            }
            let start = self
                .span(extent, vol.block, u64::from(size))
                .ok_or_else(|| {
                    Error::invalid(format!("ISO directory /{path} lies outside the image"))
                })?;
            // Directories don't share bytes in real images; one that overlaps another
            // (shifted by a sector, say) would list the same records again.
            let end = start + u64::from(size);
            if size > 0 {
                if read
                    .range(..end)
                    .next_back()
                    .is_some_and(|(_, &e)| e > start)
                {
                    continue;
                }
                read.insert(start, end);
            }
            budget.dir_bytes = budget
                .dir_bytes
                .checked_sub(u64::from(size))
                .ok_or_else(|| {
                    Error::too_large(format!(
                        "ISO image's directories add up to more than {} bytes",
                        self.limits.max_total_dir_bytes
                    ))
                })?;
            buf.resize(size as usize, 0);
            self.reader.seek(SeekFrom::Start(start))?;
            self.reader.read_exact(&mut buf)?;
            let mut names: HashSet<String> = HashSet::new();
            let mut multi: HashSet<Vec<u8>> = HashSet::new();
            let mut off = 0usize;
            let sector = vol.block as usize;
            while off < buf.len() {
                let sector_end = ((off / sector) + 1) * sector;
                let sector_end = sector_end.min(buf.len());
                if buf[off] == 0 {
                    // Records don't cross sectors; the rest of this one is padding.
                    off = sector_end;
                    continue;
                }
                budget.records = budget.records.checked_sub(1).ok_or_else(|| {
                    Error::too_large(format!(
                        "ISO image has more than {} directory records",
                        self.limits.max_records
                    ))
                })?;
                let rec = parse_record(&buf[off..sector_end]).ok_or_else(|| {
                    Error::invalid(format!("bad ISO directory record in /{path} at {off}"))
                })?;
                off += usize::from(buf[off]);
                // Multi-extent files: every record of that name is left out.
                if rec.flags & FLAG_MULTI_EXTENT != 0 {
                    multi.insert(rec.name.clone());
                    continue;
                }
                if multi.contains(&rec.name) || rec.interleaved {
                    continue;
                }
                let Some(name) = decode_name(&rec.name, joliet) else {
                    continue;
                };
                if !names.insert(name.to_ascii_lowercase()) {
                    continue; // the first of names that differ only in case
                }
                let child = if path.is_empty() {
                    name
                } else {
                    format!("{path}/{name}")
                };
                budget.path_bytes = budget
                    .path_bytes
                    .checked_sub(child.len() as u64)
                    .ok_or_else(|| {
                        Error::too_large(format!(
                            "ISO image's paths add up to more than {} bytes",
                            self.limits.max_path_bytes
                        ))
                    })?;
                if out.len() >= self.limits.max_entries {
                    return Err(Error::too_large(format!(
                        "ISO image has more than {} entries",
                        self.limits.max_entries
                    )));
                }
                let is_dir = rec.flags & FLAG_DIR != 0;
                let Some(offset) = self.span(rec.extent, vol.block, u64::from(rec.size)) else {
                    continue; // data outside the image
                };
                if is_dir {
                    if depth + 1 > self.limits.max_depth || !seen.insert(rec.extent) {
                        continue;
                    }
                    queue.push_back((rec.extent, rec.size, child.clone(), depth + 1));
                }
                out.push(Entry {
                    path: child,
                    is_dir,
                    offset,
                    size: rec.size,
                });
            }
        }
        out.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(out)
    }

    /// The volume label.
    pub fn volume_id(&self) -> &str {
        &self.volume_id
    }

    /// Whether the names come from a Joliet tree.
    pub fn is_joliet(&self) -> bool {
        self.joliet
    }

    /// Every file and directory, sorted by path.
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// The files and directories directly in `dir` (`""` for the root), matched without
    /// regard to ASCII case.
    pub fn list<'a>(&'a self, dir: &str) -> impl Iterator<Item = &'a Entry> + use<'a, R> {
        let key = dir
            .trim_matches(['/', '\\'])
            .replace('\\', "/")
            .to_ascii_lowercase();
        self.children
            .get(&key)
            .map_or(&[][..], Vec::as_slice)
            .iter()
            .map(|&i| &self.entries[i])
    }

    /// The entry at `path` (`/` or `\` separated), matched without regard to ASCII case.
    pub fn find(&self, path: &str) -> Option<&Entry> {
        let want = path.trim_matches(['/', '\\']).replace('\\', "/");
        self.by_path
            .get(&want.to_ascii_lowercase())
            .map(|&i| &self.entries[i])
    }

    /// Read a file's bytes (at most [`Limits::max_file_bytes`]).
    pub fn read(&mut self, e: &Entry) -> Result<Vec<u8>> {
        if e.is_dir {
            return Err(Error::invalid(format!("{} is a directory", e.path)));
        }
        if u64::from(e.size) > self.limits.max_file_bytes {
            return Err(Error::too_large(format!("{}: {} bytes", e.path, e.size)));
        }
        if e.offset
            .checked_add(u64::from(e.size))
            .is_none_or(|end| end > self.len)
        {
            return Err(Error::invalid(format!("{} lies outside the image", e.path)));
        }
        let mut data = vec![0u8; e.size as usize];
        self.reader.seek(SeekFrom::Start(e.offset))?;
        self.reader.read_exact(&mut data)?;
        Ok(data)
    }

    /// Read the file at `path` ([`find`](Self::find), then [`read`](Self::read)).
    pub fn read_path(&mut self, path: &str) -> Result<Vec<u8>> {
        let e = self
            .find(path)
            .cloned()
            .ok_or_else(|| Error::not_found(format!("{path} in the ISO image")))?;
        self.read(&e)
    }

    /// The image's length in bytes.
    pub fn len(&self) -> u64 {
        self.len
    }

    /// Never true for an opened image (kept for the `len`/`is_empty` pair).
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Give back the reader.
    pub fn into_inner(self) -> R {
        self.reader
    }
}

/// A Joliet supplementary volume descriptor's escape sequence (UCS-2 level 1, 2 or 3).
fn is_joliet_escape(esc: &[u8]) -> bool {
    esc.len() >= 3 && esc[0] == b'%' && esc[1] == b'/' && matches!(esc[2], b'@' | b'C' | b'E')
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn files() -> Vec<(&'static str, Vec<u8>)> {
        vec![
            ("3DMOVIE/TMPLS.3CN", b"templates".to_vec()),
            ("3DMOVIE/ACTOR.3TH", vec![7u8; 5000]),
            ("SAMPLES/JUNGLE.3MM", b"movie".to_vec()),
            ("SETUP.EXE", Vec::new()),
            ("A/B/C/DEEP.TXT", b"deep".to_vec()),
        ]
    }

    #[test]
    fn primary_and_joliet_round_trip() {
        for joliet in [false, true] {
            let iso = write::build("3DMOVIE", &files(), joliet);
            let mut img = IsoImage::open(Cursor::new(iso)).unwrap();
            assert_eq!(img.is_joliet(), joliet);
            assert_eq!(img.volume_id(), "3DMOVIE");
            for (path, data) in files() {
                assert_eq!(img.read_path(path).unwrap(), data, "{path}");
            }
            assert_eq!(img.read_path("3dmovie\\tmpls.3cn").unwrap(), b"templates");
            let top: Vec<&str> = img.list("").map(|e| e.name()).collect();
            assert_eq!(top, ["3DMOVIE", "A", "SAMPLES", "SETUP.EXE"]);
            let movies: Vec<&str> = img.list("samples").map(|e| e.name()).collect();
            assert_eq!(movies, ["JUNGLE.3MM"]);
            assert!(img.read_path("3DMOVIE").is_err());
            assert!(img.read_path("NOPE").is_err());
        }
    }

    #[test]
    fn joliet_keeps_long_names() {
        let iso = write::build(
            "X",
            &[("3D Movie Maker/Long name.3cn", b"x".to_vec())],
            true,
        );
        let mut img = IsoImage::open(Cursor::new(iso)).unwrap();
        assert_eq!(img.read_path("3D Movie Maker/Long name.3cn").unwrap(), b"x");
    }

    #[test]
    fn many_files_span_several_directory_sectors() {
        let many: Vec<(String, Vec<u8>)> = (0..300)
            .map(|i| (format!("D/F{i:05}.BIN"), vec![i as u8; i]))
            .collect();
        let refs: Vec<(&str, Vec<u8>)> =
            many.iter().map(|(p, d)| (p.as_str(), d.clone())).collect();
        let iso = write::build("V", &refs, false);
        let mut img = IsoImage::open(Cursor::new(iso)).unwrap();
        assert_eq!(img.list("D").count(), 300);
        assert_eq!(
            img.read_path("D/F00299.BIN").unwrap(),
            vec![(299 % 256) as u8; 299]
        );
    }

    #[test]
    fn rejects_non_iso_and_truncated() {
        assert!(IsoImage::open(Cursor::new(vec![0u8; 100])).is_err());
        assert!(IsoImage::open(Cursor::new(vec![0u8; 40000])).is_err());
        let iso = write::build("V", &files(), false);
        assert!(is_iso(&mut Cursor::new(&iso)));
        assert!(!is_iso(&mut Cursor::new(vec![0u8; 40000])));
        // Cut off in the file data: files past the end are left out, the rest read.
        let cut = iso.len() - SECTOR as usize;
        let mut img = IsoImage::open(Cursor::new(iso[..cut].to_vec())).unwrap();
        let mut missing = 0;
        for (path, data) in files() {
            match img.find(path).cloned() {
                Some(e) => assert_eq!(img.read(&e).unwrap(), data),
                None => missing += 1,
            }
        }
        assert_eq!(missing, 1);
    }

    #[test]
    fn limits_hold() {
        let iso = write::build("V", &files(), false);
        let tight = Limits {
            max_entries: 3,
            ..Limits::default()
        };
        assert!(IsoImage::with_limits(Cursor::new(iso.clone()), tight).is_err());
        let shallow = Limits {
            max_depth: 1,
            ..Limits::default()
        };
        let img = IsoImage::with_limits(Cursor::new(iso.clone()), shallow).unwrap();
        assert!(img.find("A").is_some() && img.find("A/B").is_none());
        let small = Limits {
            max_file_bytes: 10,
            ..Limits::default()
        };
        let mut img = IsoImage::with_limits(Cursor::new(iso), small).unwrap();
        assert!(img.read_path("3DMOVIE/ACTOR.3TH").is_err());
        assert!(img.read_path("3DMOVIE/TMPLS.3CN").is_ok());
    }

    #[test]
    fn a_directory_loop_is_walked_once() {
        let mut iso = write::build("V", &[("A/F.TXT", b"f".to_vec())], false);
        // Point A's record in the root at the root directory itself.
        let root = u32::from_le_bytes(iso[16 * 2048 + 158..16 * 2048 + 162].try_into().unwrap());
        let root_at = root as usize * 2048;
        let mut off = root_at + 68; // after "." and ".."
        while iso[off] != 0 {
            let name_len = iso[off + 32] as usize;
            if &iso[off + 33..off + 33 + name_len] == b"A" {
                iso[off + 2..off + 6].copy_from_slice(&root.to_le_bytes());
                iso[off + 6..off + 10].copy_from_slice(&root.to_be_bytes());
            }
            off += iso[off] as usize;
        }
        let img = IsoImage::open(Cursor::new(iso)).unwrap();
        assert!(img.entries().len() <= 2);
    }

    /// The offsets of the root directory's records other than `.` and `..`.
    fn root_records(b: &[u8]) -> Vec<usize> {
        let root = 16 * 2048 + 156;
        let start = u32::from_le_bytes(b[root + 2..root + 6].try_into().unwrap()) as usize * 2048;
        let size = u32::from_le_bytes(b[root + 10..root + 14].try_into().unwrap()) as usize;
        let (mut out, mut o) = (Vec::new(), start);
        while o < start + size {
            if b[o] == 0 {
                o = (o / 2048 + 1) * 2048;
                continue;
            }
            if b[o + 32] != 1 || b[o + 33] > 1 {
                out.push(o);
            }
            o += b[o] as usize;
        }
        out
    }

    /// Counts the bytes read through it.
    struct Counting(Cursor<Vec<u8>>, u64);
    impl Read for Counting {
        fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
            let n = self.0.read(b)?;
            self.1 += n as u64;
            Ok(n)
        }
    }
    impl Seek for Counting {
        fn seek(&mut self, p: SeekFrom) -> std::io::Result<u64> {
            self.0.seek(p)
        }
    }

    #[test]
    fn overlapping_directories_are_read_once() {
        // 64 directories, each a 4 MiB directory over the same zero-filled sectors, one
        // sector apart: 256 MiB to read for a 5 MiB image if each were read in full.
        let names: Vec<String> = (0..64).map(|i| format!("D{i:04}/X")).collect();
        let files: Vec<(&str, Vec<u8>)> = names.iter().map(|n| (n.as_str(), vec![])).collect();
        let mut b = write::build("X", &files, false);
        for (i, o) in root_records(&b).into_iter().enumerate() {
            b[o + 2..o + 6].copy_from_slice(&(128 + i as u32).to_le_bytes());
            b[o + 10..o + 14].copy_from_slice(&(4u32 << 20).to_le_bytes());
        }
        b.resize(5 << 20, 0);
        b[128 * 2048..].fill(0);
        let t = std::time::Instant::now();
        let img = IsoImage::open(Counting(Cursor::new(b), 0)).unwrap();
        assert!(t.elapsed().as_secs() < 5);
        assert_eq!(img.list("").count(), 64, "all are listed");
        // The first one is read; the rest overlap it.
        assert!(img.into_inner().1 < (4 << 20) + (1 << 20));
    }

    #[test]
    fn total_directory_bytes_have_a_budget() {
        // 8 directories of 1 MiB each, apart: more than a 4 MiB budget.
        let names: Vec<String> = (0..8).map(|i| format!("D{i:04}/X")).collect();
        let files: Vec<(&str, Vec<u8>)> = names.iter().map(|n| (n.as_str(), vec![])).collect();
        let mut b = write::build("X", &files, false);
        for (i, o) in root_records(&b).into_iter().enumerate() {
            b[o + 2..o + 6].copy_from_slice(&(128 + 512 * i as u32).to_le_bytes());
            b[o + 10..o + 14].copy_from_slice(&(1u32 << 20).to_le_bytes());
        }
        b.resize((128 + 512 * 8) * 2048, 0);
        b[128 * 2048..].fill(0);
        let small = Limits {
            max_total_dir_bytes: 4 << 20,
            ..Limits::default()
        };
        assert!(IsoImage::with_limits(Cursor::new(b.clone()), small).is_err());
        assert!(IsoImage::open(Cursor::new(b)).is_ok());
    }

    #[test]
    fn path_bytes_have_a_budget() {
        // Long names, deep: each entry's path repeats its parents'.
        let deep: Vec<String> = (1..=8)
            .map(|d| vec!["N".repeat(60); d].join("/") + "/F")
            .collect();
        let files: Vec<(&str, Vec<u8>)> = deep.iter().map(|n| (n.as_str(), vec![])).collect();
        let b = write::build("X", &files, true);
        let img = IsoImage::open(Cursor::new(b.clone())).unwrap();
        let total: usize = img.entries().iter().map(|e| e.path.len()).sum();
        let tight = Limits {
            max_path_bytes: total as u64 - 1,
            ..Limits::default()
        };
        // Both trees are over it (the primary tree's 8.3 names are shorter, but not
        // enough once the Joliet walk has spent its share).
        assert!(IsoImage::with_limits(Cursor::new(b.clone()), tight).is_err());
        let enough = Limits {
            max_path_bytes: total as u64,
            ..Limits::default()
        };
        assert!(IsoImage::with_limits(Cursor::new(b), enough).is_ok());
    }

    #[test]
    fn skipped_records_count_against_the_budget() {
        // Multi-extent records are skipped, but still parsed.
        let names: Vec<String> = (0..300).map(|i| format!("F{i:04}")).collect();
        let files: Vec<(&str, Vec<u8>)> = names.iter().map(|n| (n.as_str(), vec![1])).collect();
        let mut b = write::build("X", &files, false);
        for o in root_records(&b) {
            b[o + 25] |= FLAG_MULTI_EXTENT;
        }
        let few = Limits {
            max_records: 100,
            ..Limits::default()
        };
        assert!(IsoImage::with_limits(Cursor::new(b.clone()), few).is_err());
        let img = IsoImage::open(Cursor::new(b)).unwrap();
        assert!(img.entries().is_empty());
    }

    #[test]
    fn the_budget_is_shared_with_the_fallback() {
        // Enough for one tree but not two: a Joliet tree that fails at its end leaves
        // the primary tree what is left.
        let iso = write::build("V", &files(), true);
        let img = IsoImage::open(Cursor::new(iso.clone())).unwrap();
        assert!(img.is_joliet());
        // Each tree has 7 directories of one 2048-byte sector.
        let one_tree = Limits {
            max_total_dir_bytes: 7 * 2048,
            ..Limits::default()
        };
        assert!(IsoImage::with_limits(Cursor::new(iso.clone()), one_tree).is_ok());
        // Break the Joliet tree's deepest directory: Joliet reads all 7, then fails; the
        // primary tree then has no budget left.
        let mut broken = iso;
        let img = IsoImage::open(Cursor::new(broken.clone())).unwrap();
        let deep = img.find("A/B/C").unwrap().offset as usize;
        broken[deep + 68] = 40; // a record longer than the rest of the sector allows
        broken[deep + 68 + 32] = 250;
        assert!(IsoImage::with_limits(Cursor::new(broken.clone()), one_tree).is_err());
        let two_trees = Limits {
            max_total_dir_bytes: 14 * 2048,
            ..Limits::default()
        };
        let img = IsoImage::with_limits(Cursor::new(broken), two_trees).unwrap();
        assert!(!img.is_joliet());
    }

    #[test]
    fn lookups_are_indexed() {
        let names: Vec<String> = (0..20_000).map(|i| format!("D{i:05}/F.3CN")).collect();
        let files: Vec<(&str, Vec<u8>)> = names.iter().map(|n| (n.as_str(), vec![])).collect();
        let img = IsoImage::open(Cursor::new(write::build("X", &files, false))).unwrap();
        let t = std::time::Instant::now();
        let mut n = 0;
        for d in img.list("") {
            n += img.list(&d.path).count();
            assert!(
                img.find(&format!("{}/f.3cn", d.path.to_lowercase()))
                    .is_some()
            );
        }
        assert_eq!(n, 20_000);
        // A scan per lookup is 20 000 x 40 000 comparisons: tens of seconds unoptimized.
        assert!(t.elapsed().as_secs() < 3, "{:?}", t.elapsed());
        assert_eq!(img.list("d00007\\").count(), 1);
    }

    #[test]
    fn names_are_single_safe_components() {
        assert_eq!(
            decode_name(b"TMPLS.3CN;1", false).as_deref(),
            Some("TMPLS.3CN")
        );
        assert_eq!(decode_name(b"README.;1", false).as_deref(), Some("README"));
        assert_eq!(decode_name(b"DIR", false).as_deref(), Some("DIR"));
        for bad in [
            &b"\0"[..],
            b"\x01",
            b"..",
            b".",
            b"A/B",
            b"A\\B",
            b"\x1b",
            b"",
        ] {
            assert_eq!(decode_name(bad, false), None, "{bad:?}");
        }
        assert_eq!(decode_name(&[0, b'a', 0, b'/', 0, b'b'], true), None);
        assert_eq!(decode_name(&[0, b'a', 0], true), None);
        assert_eq!(decode_name(&[0xD8, 0], true), None);
    }
}
