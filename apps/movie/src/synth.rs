//! MIDI music for `video`: the converted standard MIDI files are rendered to WAVE with
//! FluidSynth and a General MIDI SoundFont, when both are found, so they can be mixed
//! like the WAVE sounds. 3DMM played its MIDI through the Windows synthesizer (General
//! MIDI), so any GM SoundFont sounds about right.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// An executable on PATH (or the path in `env`).
fn find_exe(env: &str, name: &str) -> Option<PathBuf> {
    if let Some(p) = std::env::var_os(env) {
        let p = PathBuf::from(p);
        return p.is_file().then_some(p);
    }
    let exe = if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_string()
    };
    std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .map(|d| d.join(&exe))
        .find(|p| p.is_file())
}

/// FluidSynth: `$FLUIDSYNTH` or `fluidsynth` on PATH.
pub fn fluidsynth() -> Option<PathBuf> {
    find_exe("FLUIDSYNTH", "fluidsynth")
}

/// Where SoundFonts are usually installed.
fn soundfont_dirs() -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = [
        "/usr/share/soundfonts",
        "/usr/share/sounds/sf2",
        "/usr/share/sounds/sf3",
        "/usr/share/sounds/soundfonts",
        "/usr/local/share/soundfonts",
        "/usr/share/fluidsynth",
        "/opt/homebrew/share/soundfonts",
        "/opt/homebrew/share/fluid-synth",
        "/usr/local/share/fluid-synth",
        "/Library/Audio/Sounds/Banks",
        "C:\\soundfonts",
    ]
    .iter()
    .map(PathBuf::from)
    .collect();
    if let Some(h) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
        let h = PathBuf::from(h);
        v.push(h.join(".local/share/soundfonts"));
        v.push(h.join(".soundfonts"));
        v.push(h.join("Library/Audio/Sounds/Banks"));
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

/// Pick the best SoundFont among `files`.
pub fn pick<'a>(files: impl IntoIterator<Item = &'a Path>) -> Option<PathBuf> {
    files
        .into_iter()
        .filter(|p| {
            p.extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("sf2") || e.eq_ignore_ascii_case("sf3"))
        })
        .min_by_key(|p| {
            (
                rank(&p.file_name().unwrap_or_default().to_string_lossy()),
                p.to_path_buf(),
            )
        })
        .map(Path::to_path_buf)
}

/// A General MIDI SoundFont: `explicit`, `$MM_SOUNDFONT`, or the best one in the usual
/// places.
pub fn soundfont(explicit: Option<&Path>) -> Result<PathBuf, String> {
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
    for d in soundfont_dirs() {
        if let Ok(rd) = std::fs::read_dir(&d) {
            found.extend(rd.flatten().map(|e| e.path()).filter(|p| p.is_file()));
        }
    }
    pick(found.iter().map(PathBuf::as_path)).ok_or_else(|| {
        "no General MIDI SoundFont found (looked in /usr/share/soundfonts and the usual \
         places; install e.g. FluidR3_GM or pass --soundfont FILE / set MM_SOUNDFONT)"
            .to_string()
    })
}

/// Render `mid` to a 44.1 kHz WAVE `wav` with FluidSynth.
pub fn render(fluidsynth: &Path, soundfont: &Path, mid: &Path, wav: &Path) -> Result<(), String> {
    let out = Command::new(fluidsynth)
        .args([
            "-n", "-i", "-q", "-g", "0.6", "-r", "44100", "-T", "wav", "-F",
        ])
        .arg(wav)
        .arg(soundfont)
        .arg(mid)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("starting {}: {e}", fluidsynth.display()))?;
    if !out.status.success() || !wav.is_file() {
        return Err(format!(
            "fluidsynth failed on {} ({}): {}",
            mid.display(),
            out.status,
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_general_midi_fonts_first() {
        let v = [
            PathBuf::from("/x/Zelda.sf2"),
            PathBuf::from("/x/notes.txt"),
            PathBuf::from("/x/FluidR3_GM.sf2"),
            PathBuf::from("/x/GeneralUser GS.sf2"),
        ];
        assert_eq!(
            pick(v.iter().map(PathBuf::as_path)),
            Some(PathBuf::from("/x/FluidR3_GM.sf2"))
        );
        assert_eq!(
            pick(v[..2].iter().map(PathBuf::as_path)),
            Some(PathBuf::from("/x/Zelda.sf2"))
        );
        assert_eq!(pick(v[1..2].iter().map(PathBuf::as_path)), None);
    }

    #[test]
    fn missing_explicit_font_is_an_error() {
        assert!(soundfont(Some(Path::new("/nonexistent/x.sf2"))).is_err());
    }
}
