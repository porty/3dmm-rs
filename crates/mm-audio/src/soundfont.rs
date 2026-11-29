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

/// Parse a SoundFont from bytes. A malformed file is an error, never a panic.
pub fn parse(bytes: &[u8]) -> Result<Arc<SoundFont>, String> {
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
    fn bad_fonts_are_errors() {
        assert!(find(Some(Path::new("/nonexistent/x.sf2")), false).is_err());
        assert!(parse(b"RIFF\0\0\0\0sfbk").is_err());
        assert!(parse(&[0xff; 100]).is_err());
    }
}
