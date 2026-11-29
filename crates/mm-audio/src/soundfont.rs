//! Finding and loading a General MIDI SoundFont for the MIDI music.
//!
//! 3DMM played its MIDI through the Windows synthesizer (General MIDI), so any GM
//! SoundFont sounds about right. None is bundled (see `docs/audio.md` for licensing
//! and `scripts/get-soundfont.sh` for an opt-in download). Looked for, in order: an
//! explicit path (`--soundfont`, a setting), `$MM_SOUNDFONT`, then the usual
//! install locations of Linux distributions, Homebrew, macOS and Windows.

use std::path::{Path, PathBuf};
use std::sync::Arc;

pub use rustysynth::SoundFont;

/// Where SoundFonts are usually installed.
pub fn search_dirs() -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = [
        "/usr/share/soundfonts",
        "/usr/share/sounds/sf2",
        "/usr/share/sounds/sf3",
        "/usr/share/sounds/soundfonts",
        "/usr/local/share/soundfonts",
        "/usr/share/fluidsynth",
        "/usr/share/timidity",
        "/opt/homebrew/share/soundfonts",
        "/opt/homebrew/share/fluid-synth",
        "/usr/local/share/fluid-synth",
        "/Library/Audio/Sounds/Banks",
        "C:\\soundfonts",
        "C:\\SoundFonts",
    ]
    .iter()
    .map(PathBuf::from)
    .collect();
    if let Some(h) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
        let h = PathBuf::from(h);
        v.push(h.join(".local/share/soundfonts"));
        v.push(h.join(".local/share/3dmm-rs"));
        v.push(h.join(".soundfonts"));
        v.push(h.join("Library/Audio/Sounds/Banks"));
        v.push(h.join("soundfonts"));
    }
    if let Some(d) = std::env::var_os("APPDATA") {
        v.push(PathBuf::from(d).join("3dmm-rs"));
    }
    // Next to the executable (portable installs).
    if let Some(dir) = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
    {
        v.push(dir.join("soundfonts"));
        v.push(dir);
    }
    v
}

/// Rank SoundFont file names: General MIDI sets first.
fn rank(name: &str) -> u32 {
    let n = name.to_ascii_lowercase();
    if n.contains("fluidr3_gm") || n.contains("fluidr3-gm") {
        0
    } else if n.contains("generaluser") {
        1
    } else if n.contains("default") {
        2
    } else if n.contains("gm") {
        3
    } else {
        4
    }
}

/// Pick the best SoundFont among `files` (SF2 first: SF3 is compressed and needs a
/// synthesizer that decodes Vorbis, which FluidSynth does and the built-in one does not).
pub fn pick<'a>(files: impl IntoIterator<Item = &'a Path>, sf3: bool) -> Option<PathBuf> {
    files
        .into_iter()
        .filter(|p| {
            p.extension().is_some_and(|e| {
                e.eq_ignore_ascii_case("sf2") || (sf3 && e.eq_ignore_ascii_case("sf3"))
            })
        })
        .min_by_key(|p| {
            let sf3 = p.extension().is_some_and(|e| e.eq_ignore_ascii_case("sf3"));
            (
                sf3,
                rank(&p.file_name().unwrap_or_default().to_string_lossy()),
                p.to_path_buf(),
            )
        })
        .map(Path::to_path_buf)
}

/// A General MIDI SoundFont: `explicit`, `$MM_SOUNDFONT`, or the best one in
/// [`search_dirs`]. `sf3` allows compressed SoundFonts.
pub fn find(explicit: Option<&Path>, sf3: bool) -> Result<PathBuf, String> {
    if let Some(p) = explicit
        .map(Path::to_path_buf)
        .or_else(|| std::env::var_os("MM_SOUNDFONT").map(PathBuf::from))
    {
        return if p.is_file() {
            Ok(p)
        } else {
            Err(format!("SoundFont {}: no such file", p.display()))
        };
    }
    let mut found = Vec::new();
    for d in search_dirs() {
        if let Ok(rd) = std::fs::read_dir(&d) {
            found.extend(rd.flatten().map(|e| e.path()).filter(|p| p.is_file()));
        }
    }
    pick(found.iter().map(PathBuf::as_path), sf3).ok_or_else(|| {
        "no General MIDI SoundFont (.sf2) found: set MM_SOUNDFONT or pass a path, install \
         one (e.g. FluidR3_GM, GeneralUser GS) in /usr/share/soundfonts, or run \
         scripts/get-soundfont.sh"
            .to_string()
    })
}

/// Largest SoundFont loaded (the big GM sets are about 150 MB).
pub const MAX_BYTES: u64 = 1 << 30;

/// Largest `pdta` sub-chunk (the big GM sets have about 2 MB of them).
const MAX_PDTA_CHUNK: usize = 64 << 20;

/// A cursor over the file, as `rustysynth` reads it.
struct Walk<'a> {
    b: &'a [u8],
    pos: usize,
}

impl Walk<'_> {
    fn take(&mut self, n: usize) -> Result<&[u8], String> {
        let end = self
            .pos
            .checked_add(n)
            .filter(|&e| e <= self.b.len())
            .ok_or("a chunk runs past the end of the file")?;
        let s = &self.b[self.pos..end];
        self.pos = end;
        Ok(s)
    }

    fn id(&mut self) -> Result<[u8; 4], String> {
        let s = self.take(4)?;
        Ok([s[0], s[1], s[2], s[3]])
    }

    fn u32(&mut self) -> Result<usize, String> {
        let s = self.take(4)?;
        usize::try_from(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
            .map_err(|_| "chunk size".to_string())
    }

    /// A `LIST` of type `kind`: calls `sub(walk, id, size)` for each sub-chunk until the
    /// list's length is read (sub-chunks are not padded).
    fn list(
        &mut self,
        kind: &[u8; 4],
        mut sub: impl FnMut(&mut Self, [u8; 4], usize) -> Result<(), String>,
    ) -> Result<(), String> {
        if &self.id()? != b"LIST" {
            return Err("missing LIST chunk".into());
        }
        let end = self.u32()?;
        let start = self.pos;
        if &self.id()? != kind {
            return Err(format!("expected a {} list", String::from_utf8_lossy(kind)));
        }
        while self.pos - start < end {
            let id = self.id()?;
            let size = self.u32()?;
            sub(self, id, size)?;
        }
        Ok(())
    }
}

/// The little-endian `u16` at `off` of every `rec`-byte record of `table`.
fn u16_column(table: &[u8], rec: usize, off: usize) -> Vec<u16> {
    table
        .chunks_exact(rec)
        .map(|r| u16::from_le_bytes([r[off], r[off + 1]]))
        .collect()
}

/// Indices into a table of `len` entries: non-decreasing (as the SF2 specification
/// requires) and in range.
fn check_index(name: &str, idx: &[u16], len: usize) -> Result<(), String> {
    if idx.windows(2).any(|w| w[1] < w[0]) || idx.last().is_some_and(|&l| usize::from(l) > len) {
        return Err(format!("bad {name} indices"));
    }
    Ok(())
}

/// Check that `bytes` is a SoundFont `rustysynth` can read without allocating more than
/// the file holds: it allocates every chunk at its declared size before reading it (a
/// failed allocation aborts the process, which `catch_unwind` cannot catch), and copies
/// generators per zone from the bag indices (quadratic if they go backwards). This walks
/// the file exactly as `rustysynth` reads it, checking every length against what is
/// left, and the preset/instrument/bag indices.
pub fn validate(bytes: &[u8]) -> Result<(), String> {
    if bytes.len() as u64 > MAX_BYTES {
        return Err("larger than 1 GB".into());
    }
    let mut w = Walk { b: bytes, pos: 0 };
    if &w.id()? != b"RIFF" {
        return Err("not a RIFF file".into());
    }
    w.u32()?;
    if &w.id()? != b"sfbk" {
        return Err("not a SoundFont (sfbk)".into());
    }
    w.list(b"INFO", |w, id, size| match &id {
        // Read as two 16-bit numbers whatever the size says.
        b"ifil" | b"iver" => w.take(4).map(drop),
        b"isng" | b"INAM" | b"irom" | b"ICRD" | b"IENG" | b"IPRD" | b"ICOP" | b"ICMT" | b"ISFT" => {
            w.take(size).map(drop)
        }
        _ => Err("unknown INFO chunk".into()),
    })?;
    w.list(b"sdta", |w, id, size| match &id {
        b"smpl" if size % 2 == 0 => w.take(size).map(drop),
        b"sm24" => w.take(size).map(drop),
        _ => Err("bad sample data".into()),
    })?;
    let mut tables: [Option<&[u8]>; 9] = [None; 9];
    const PDTA: [(&[u8; 4], usize); 9] = [
        (b"phdr", 38),
        (b"pbag", 4),
        (b"pmod", 1),
        (b"pgen", 4),
        (b"inst", 22),
        (b"ibag", 4),
        (b"imod", 1),
        (b"igen", 4),
        (b"shdr", 46),
    ];
    w.list(b"pdta", |w, id, size| {
        let k = PDTA
            .iter()
            .position(|(n, _)| **n == id)
            .ok_or("unknown pdta chunk")?;
        let rec = PDTA[k].1;
        if size > MAX_PDTA_CHUNK || (rec > 1 && (size == 0 || size % rec != 0)) {
            return Err(format!("bad {} chunk", String::from_utf8_lossy(&id)));
        }
        let start = w.pos;
        w.take(size)?;
        tables[k] = Some(&bytes[start..start + size]);
        Ok(())
    })?;
    let [phdr, pbag, _, pgen, inst, ibag, _, igen, _] = tables;
    let records = |t: Option<&[u8]>, rec: usize| t.map_or(0, |t| t.len() / rec);
    if let Some(t) = pbag {
        // Generators exclude the terminal record.
        check_index(
            "preset bag",
            &u16_column(t, 4, 0),
            records(pgen, 4).saturating_sub(1),
        )?;
    }
    if let Some(t) = ibag {
        let len = records(igen, 4).saturating_sub(1);
        check_index("instrument bag", &u16_column(t, 4, 0), len)?;
    }
    if let Some(t) = phdr {
        let len = records(pbag, 4).saturating_sub(1);
        check_index("preset", &u16_column(t, 38, 24), len)?;
    }
    if let Some(t) = inst {
        let len = records(ibag, 4).saturating_sub(1);
        check_index("instrument", &u16_column(t, 22, 20), len)?;
    }
    Ok(())
}

/// Parse a SoundFont from bytes. A malformed file is an error, never a panic or an abort
/// ([`validate`] first).
pub fn parse(bytes: &[u8]) -> Result<Arc<SoundFont>, String> {
    validate(bytes).map_err(|e| format!("not a usable SoundFont: {e}"))?;
    let r = std::panic::catch_unwind(|| SoundFont::new(&mut std::io::Cursor::new(bytes)));
    match r {
        Ok(Ok(sf)) => Ok(Arc::new(sf)),
        Ok(Err(e)) => Err(format!("not a usable SoundFont: {e}")),
        Err(_) => Err("not a usable SoundFont (malformed)".into()),
    }
}

/// Load the SoundFont at `path`.
pub fn load(path: &Path) -> Result<Arc<SoundFont>, String> {
    use std::io::Read as _;
    let f = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut bytes = Vec::new();
    f.take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(format!("{}: larger than 1 GB", path.display()));
    }
    parse(&bytes).map_err(|e| format!("{}: {e}", path.display()))
}

/// A minimal valid SoundFont: one preset (bank 0, program 0, on every key) of one
/// looped 64-sample tone. For tests and fuzzing seeds; not for listening.
#[doc(hidden)]
pub fn test_font() -> Vec<u8> {
    fn chunk(id: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut v = id.to_vec();
        v.extend((body.len() as u32).to_le_bytes());
        v.extend(body);
        v
    }
    fn list(kind: &[u8; 4], subs: &[Vec<u8>]) -> Vec<u8> {
        let mut body = kind.to_vec();
        for s in subs {
            body.extend(s);
        }
        chunk(b"LIST", &body)
    }
    fn name(n: &str) -> Vec<u8> {
        let mut v = n.as_bytes().to_vec();
        v.resize(20, 0);
        v
    }
    let le16 = |v: &mut Vec<u8>, x: u16| v.extend(x.to_le_bytes());
    let le32 = |v: &mut Vec<u8>, x: u32| v.extend(x.to_le_bytes());
    let info = list(
        b"INFO",
        &[
            chunk(b"ifil", &[2, 0, 1, 0]),
            chunk(b"isng", b"EMU8000\0"),
            chunk(b"INAM", b"test\0\0"),
        ],
    );
    // A triangle wave, then the 46 zero samples the specification asks for.
    let mut smpl = Vec::new();
    for i in 0..64i32 {
        let v = (i32::abs(i % 32 - 16) - 8) * 2000;
        smpl.extend((v as i16).to_le_bytes());
    }
    smpl.extend([0u8; 92]);
    let sdta = list(b"sdta", &[chunk(b"smpl", &smpl)]);
    let mut phdr = Vec::new();
    for (n, bag) in [("tone", 0u16), ("EOP", 1)] {
        phdr.extend(name(n));
        le16(&mut phdr, 0); // program
        le16(&mut phdr, 0); // bank
        le16(&mut phdr, bag);
        phdr.extend([0; 12]);
    }
    let bag = |gens: [u16; 2]| {
        let mut v = Vec::new();
        for g in gens {
            le16(&mut v, g);
            le16(&mut v, 0);
        }
        v
    };
    let gen_list = |gens: &[(u16, u16)]| {
        let mut v = Vec::new();
        for &(op, amount) in gens {
            le16(&mut v, op);
            le16(&mut v, amount);
        }
        v
    };
    let mut inst = Vec::new();
    for (n, bag) in [("tone", 0u16), ("EOI", 1)] {
        inst.extend(name(n));
        le16(&mut inst, bag);
    }
    let mut shdr = Vec::new();
    for (n, end) in [("tone", 64u32), ("EOS", 0)] {
        shdr.extend(name(n));
        let (start, ls, le) = if end > 0 { (0, 8, 56) } else { (0, 0, 0) };
        for x in [start, end, ls, le, if end > 0 { 22050 } else { 0 }] {
            le32(&mut shdr, x);
        }
        shdr.extend([60, 0]); // original key, correction
        le16(&mut shdr, 0); // link
        le16(&mut shdr, u16::from(end > 0)); // mono
    }
    let pdta = list(
        b"pdta",
        &[
            chunk(b"phdr", &phdr),
            chunk(b"pbag", &bag([0, 1])),
            chunk(b"pmod", &[0; 10]),
            // instrument 0, terminal
            chunk(b"pgen", &gen_list(&[(41, 0), (0, 0)])),
            chunk(b"inst", &inst),
            chunk(b"ibag", &bag([0, 2])),
            chunk(b"imod", &[0; 10]),
            // loop continuously, sample 0, terminal
            chunk(b"igen", &gen_list(&[(54, 1), (53, 0), (0, 0)])),
            chunk(b"shdr", &shdr),
        ],
    );
    let mut body = b"sfbk".to_vec();
    body.extend(info);
    body.extend(sdta);
    body.extend(pdta);
    chunk(b"RIFF", &body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_general_midi_sf2_first() {
        let v = [
            PathBuf::from("/x/Zelda.sf2"),
            PathBuf::from("/x/notes.txt"),
            PathBuf::from("/x/FluidR3_GM.sf3"),
            PathBuf::from("/x/GeneralUser GS.sf2"),
        ];
        let p = |v: &[PathBuf], sf3| pick(v.iter().map(PathBuf::as_path), sf3);
        assert_eq!(p(&v, false), Some(PathBuf::from("/x/GeneralUser GS.sf2")));
        assert_eq!(p(&v[2..3], true), Some(PathBuf::from("/x/FluidR3_GM.sf3")));
        assert_eq!(p(&v[2..3], false), None);
        assert_eq!(p(&v[..2], false), Some(PathBuf::from("/x/Zelda.sf2")));
    }

    #[test]
    fn the_test_font_loads() {
        let f = test_font();
        validate(&f).unwrap();
        let sf = parse(&f).unwrap();
        assert_eq!(sf.get_presets().len(), 1);
    }

    /// Offsets of every chunk size field in `f` (RIFF, lists and their sub-chunks).
    fn size_fields(f: &[u8]) -> Vec<usize> {
        let mut v = vec![4];
        let mut pos = 12;
        while pos + 8 <= f.len() {
            // rustysynth reads ifil and iver as 4 bytes whatever their size says.
            if !matches!(&f[pos..pos + 4], b"ifil" | b"iver") {
                v.push(pos + 4);
            }
            let len = u32::from_le_bytes(f[pos + 4..pos + 8].try_into().unwrap()) as usize;
            if &f[pos..pos + 4] == b"LIST" {
                pos += 12; // into the list
            } else {
                pos += 8 + len;
            }
        }
        v
    }

    #[test]
    fn huge_declared_sizes_are_refused_before_rustysynth() {
        // Any chunk claiming more than the file holds would make rustysynth allocate it
        // (4 GB here) before failing to read it: an abort on a failed allocation.
        let f = test_font();
        let fields = size_fields(&f);
        assert!(fields.len() > 10);
        for &at in &fields[1..] {
            let mut g = f.clone();
            g[at..at + 4].copy_from_slice(&0xFFFF_FFF0u32.to_le_bytes());
            assert!(validate(&g).is_err(), "size at {at}");
            assert!(parse(&g).is_err());
        }
        // Truncated anywhere: an error.
        for cut in (0..f.len()).step_by(7) {
            assert!(parse(&f[..cut]).is_err());
        }
    }

    #[test]
    fn backwards_bag_indices_are_refused() {
        // pbag going 1, 0: rustysynth would copy generators per zone (quadratic).
        let f = test_font();
        let at = f.windows(4).position(|w| w == b"pbag").unwrap() + 8;
        let mut g = f.clone();
        g[at..at + 2].copy_from_slice(&1u16.to_le_bytes());
        g[at + 4..at + 6].copy_from_slice(&0u16.to_le_bytes());
        assert!(validate(&g).unwrap_err().contains("bag"));
        // Out of range.
        let mut g = f.clone();
        g[at + 4..at + 6].copy_from_slice(&9u16.to_le_bytes());
        assert!(validate(&g).is_err());
    }

    #[test]
    fn bad_fonts_are_errors() {
        assert!(find(Some(Path::new("/nonexistent/x.sf2")), false).is_err());
        assert!(parse(b"RIFF\0\0\0\0sfbk").is_err());
        assert!(parse(&[0xff; 100]).is_err());
    }
}
