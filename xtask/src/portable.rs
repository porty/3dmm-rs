//! `PORTABLE.txt`, the first thing to read in a zip.

use crate::{CLI_TOOLS, GUI_APPS};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    Windows,
    Mac,
    Linux,
}

/// The text. `exes` are the executables' file names; `gui` whether the GUI apps are
/// included; `soundfont` the bundled SoundFont's file name.
pub fn portable_txt(
    target: &str,
    platform: Platform,
    exes: &[String],
    gui: bool,
    soundfont: Option<&str>,
) -> String {
    let version = env!("CARGO_PKG_VERSION");
    let exe = |name: &str| match platform {
        Platform::Windows => format!("{name}.exe"),
        _ => name.to_string(),
    };
    let gui_name = |exe_name: &str, display: &str| match platform {
        Platform::Mac => format!("{display}.app"),
        Platform::Windows => format!("{exe_name}.exe"),
        Platform::Linux => exe_name.to_string(),
    };
    let player = gui_name("movie-player", "3DMM Movie Player");
    let start = match platform {
        Platform::Windows => format!("double-click {player}"),
        Platform::Mac => format!("double-click {player}"),
        Platform::Linux => format!("run ./{player} (or double-click it in a file manager)"),
    };
    let kids = match platform {
        Platform::Windows => "Microsoft Kids\\3D Movie Maker",
        _ => "Microsoft Kids/3D Movie Maker",
    };
    let mut t = format!("3dmm-rs {version} for {target}: portable, nothing to install.\n\n");
    t += "3dmm-rs plays, makes and converts Microsoft 3D Movie Maker (1995) movies. It needs\n\
          the original 3D Movie Maker content (actors, rooms, sounds), which is not\n\
          included: you need the 3D Movie Maker CD, an ISO image of it, or a copy\n\
          installed on a computer.\n\n";
    let mac_step = if platform == Platform::Mac {
        "\n   On a Mac, then remove the download quarantine from it, once (see MACOS below):\n\
         \x20    xattr -dr com.apple.quarantine FOLDER\n\
         \x20  (in Terminal; type the start and drag this folder onto the window for FOLDER)."
    } else {
        ""
    };
    if gui {
        t += &format!(
            "GETTING STARTED\n\
             1. Unzip this folder anywhere you like (a USB stick works too) and keep its files\n\
             \x20  together.{mac_step}\n\
             2. Start the movie player: {start}.\n\
             3. The first time, it asks you to \"Locate your 3D Movie Maker CD, ISO or\n\
             \x20  installed folder\": choose the CD's drive, the .iso file, or the installed\n\
             \x20  3D Movie Maker folder ({kids}; McZee's Cut's\n\
             \x20  content-files works too). The CD or ISO is read in place, nothing is copied.\n\
             \x20  Your choice is remembered for every program here (see SETTINGS).\n\
             4. Pick one of the CD's sample movies on the left and press Play. To make your\n\
             \x20  own, start the movie editor.\n\n"
        );
    } else {
        t += "This build has the command-line tools only (the GUI framework does not support\n\
              this platform yet). Point them at the content with --content PATH (below).\n\n";
    }
    if gui {
        t += "THE PROGRAMS\n";
        for (_, e, display, what) in GUI_APPS {
            t += &format!("  {:<27} {what}\n", gui_name(e, display));
        }
    } else {
        t += "THE PROGRAMS\n";
    }
    t += "Command-line tools (run them in a terminal; --help lists what each can do):\n";
    for (e, what) in CLI_TOOLS {
        if exes.iter().any(|x| x.trim_end_matches(".exe") == e) {
            t += &format!("  {:<27} {what}\n", exe(e));
        }
    }
    let ex = |s: &str| match platform {
        Platform::Windows => s.replace("PROG", ".\\mmmovie.exe"),
        _ => s.replace("PROG", "./mmmovie"),
    };
    // The discs' volume labels: 3DMOVIE100 (US), 3DMOVIEMAKER (UK).
    let iso = match platform {
        Platform::Windows => "D:\\",
        Platform::Mac => "/Volumes/3DMOVIE100",
        Platform::Linux => "/run/media/$USER/3DMOVIE100",
    };
    let setting = match platform {
        Platform::Windows => "D:\\",
        Platform::Mac => "/Volumes/3DMOVIE100",
        Platform::Linux => "~/Games/3DMOVIE.ISO",
    };
    t += &format!(
        "  For example:\n\
         \x20   {}\n\
         \x20   {}\n\
         \x20   {}\n\
         \x20 (The US CD is called 3DMOVIE100, the UK CD 3DMOVIEMAKER.)\n\n",
        ex("PROG info MOVIE.3mm"),
        ex("PROG video MOVIE.3mm -o movie.mp4      (needs ffmpeg installed)"),
        ex(&format!("PROG --content {iso} info MOVIE.3mm")),
    );
    let drives = match platform {
        Platform::Windows => {
            "a 3D Movie Maker CD in a drive, or an installed copy in Program Files"
        }
        Platform::Mac => "a 3D Movie Maker CD (or a mounted .iso) under /Volumes",
        Platform::Linux => "a 3D Movie Maker CD mounted under /media, /run/media, /mnt or /cdrom",
    };
    t += &format!(
        "WHERE THE CONTENT IS FOUND (in this order)\n\
         \x20 1. --content PATH on the command line (a folder or an .iso)\n\
         \x20 2. the MM_CONTENT_DIR environment variable\n\
         \x20    These two are used as given: if the path is wrong, that is the error.\n\
         \x20 3. \"content = PATH\" in the settings file (the GUI apps write it for you),\n\
         \x20    unless that path is gone (a CD taken out)\n\
         \x20 4. next to the programs: an .iso file, a folder named \"content\" (holding the\n\
         \x20    files or an .iso), or a 3DMOVIE / \"3D Movie Maker\" / \"Microsoft Kids\" folder\n\
         \x20 5. {drives}\n\
         \x20    (the command-line tools use it; the GUI apps offer it in their first window)\n\
         Add-on content packs: repeat --content, or list them in MM_EXTRA_CONTENT.\n\n"
    );
    let config = match platform {
        Platform::Windows => "%APPDATA%\\3dmm-rs\\settings.txt",
        Platform::Mac => "~/Library/Application Support/3dmm-rs/settings.txt",
        Platform::Linux => "~/.config/3dmm-rs/settings.txt ($XDG_CONFIG_HOME)",
    };
    t += &format!(
        "SETTINGS\n\
         3dmm-rs-settings.txt next to the programs (portable: it travels with the folder),\n\
         or, when this folder can't be written to,\n\
         \x20 {config}\n\
         Once written, it stays where it is. It is a text file with lines like\n\
         \x20 content = {setting}\n\
         \x20 movies = FOLDER        (where the player lists movies from)\n\
         \x20 soundfont = FILE\n\
         \x20 edition = uk           (with both the US and the UK CD: whose voices and 3-D\n\
         \x20                         letters to use; voices = us|uk for the voices alone)\n\
         \x20 content.uk = PATH      (where the other edition's CD, folder or .iso is)\n\
         ~ is your home folder; a relative path is relative to the settings file's folder\n\
         (so \"content = 3DMOVIE.ISO\" is the .iso next to the programs). Delete a line to\n\
         forget it. MM_SETTINGS=FILE uses another file.\n\n"
    );
    t += "MUSIC\n";
    match soundfont {
        Some(sf) if platform == Platform::Mac => {
            t += &format!(
                "The movies' MIDI music plays with the General MIDI SoundFont {sf}\n\
                 (GeneralUser GS by S. Christian Collins), kept inside the movie player and\n\
                 the movie editor (Contents/Resources/soundfonts, with its licence), so it is\n\
                 found wherever macOS runs them from. To use another .sf2, put it in a\n\
                 \"soundfonts\" folder next to the apps, choose it with the movie player's\n\
                 \"SoundFont...\" button, set MM_SOUNDFONT=FILE, or pass --soundfont FILE.\n\n"
            )
        }
        Some(sf) => {
            t += &format!(
                "The movies' MIDI music plays with the General MIDI SoundFont in\n\
                 soundfonts/{sf} (GeneralUser GS by S. Christian Collins; its licence is\n\
                 next to it). To use another .sf2, put it in the soundfonts folder, choose it\n\
                 with the movie player's \"SoundFont...\" button, set MM_SOUNDFONT=FILE, or pass\n\
                 --soundfont FILE.\n\n"
            )
        }
        None => {
            t += "MIDI music needs a General MIDI SoundFont (.sf2), not included in this build;\n\
                  without one the movies play with their sound effects and voices only. To get\n\
                  GeneralUser GS (31 MB, free to use), run, from this folder:\n\
                  \x20 Windows:      powershell -ExecutionPolicy Bypass -File get-soundfont.ps1 soundfonts\n\
                  \x20 macOS, Linux: sh get-soundfont.sh soundfonts\n\
                  It goes into a \"soundfonts\" folder next to the programs, where it is found by\n\
                  itself. Any other GM SoundFont works too: put it there, set MM_SOUNDFONT=FILE,\n\
                  pass --soundfont FILE, or pick it with the player's \"SoundFont...\" button.\n\n"
        }
    }
    match platform {
        Platform::Windows => {
            t += "WINDOWS\n\
                  The programs are not code-signed: if SmartScreen says \"Windows protected your\n\
                  PC\", choose More info, then Run anyway. No Visual C++ runtime is needed. The\n\
                  GUI apps open no console window; the command-line tools run in PowerShell or\n\
                  cmd (cd to this folder first).\n\n"
        }
        Platform::Mac => {
            t += "MACOS\n\
                  One download for Apple silicon and Intel Macs (universal), macOS 11 or later.\n\
                  The apps are ad-hoc signed but not notarized. Before the first start, remove\n\
                  the download quarantine from the whole folder, once, in Terminal:\n\
                  \x20 xattr -dr com.apple.quarantine FOLDER\n\
                  (type the start, then drag this folder onto the Terminal window for FOLDER).\n\
                  Without it, macOS refuses to open the apps (\"damaged\" or \"unidentified\n\
                  developer\") and the command-line tools; if you open an app anyway (right-click,\n\
                  Open), macOS runs it from a random read-only copy of the app alone, so:\n\
                  \x20 - an .iso or content folder next to the apps is not found (pick it in the\n\
                  \x20   first-run window instead),\n\
                  \x20 - the settings go to ~/Library/Application Support/3dmm-rs, not next to\n\
                  \x20   the apps, and a SoundFont put in the soundfonts folder is not found.\n\
                  The bundled music works either way.\n\n"
        }
        Platform::Linux => {
            t += "LINUX\n\
                  Needs glibc 2.35 or later (Ubuntu 22.04, Debian 12, Fedora 36 and newer).\n\
                  The command-line tools need nothing else. The GUI apps need libasound2 (ALSA,\n\
                  also for PipeWire/PulseAudio systems) and a desktop: Wayland\n\
                  (libwayland-client0) or X11 (libx11-6, libx11-xcb1, libxcursor1, libxi6), plus\n\
                  libxkbcommon0 / libxkbcommon-x11-0; they draw with Vulkan when there is a\n\
                  driver and on the CPU otherwise. Every desktop distribution has these.\n\
                  linux/install-desktop-entries.sh adds the apps to your application menu if you\n\
                  want that (run it yourself; nothing is installed otherwise).\n\n"
        }
    }
    t += "LICENCES\n\
          3dmm-rs is MIT licensed (LICENSE). THIRD-PARTY-NOTICES.txt lists the open-source\n\
          libraries inside the programs and their licences. README.md has more; source code:\n\
          https://github.com/porty/3dmm-rs\n";
    t
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explains_content_and_midi() {
        for (p, sf) in [
            (Platform::Windows, None),
            (Platform::Mac, Some("GeneralUser-GS.sf2")),
            (Platform::Linux, Some("GeneralUser-GS.sf2")),
        ] {
            let t = portable_txt("x", p, &["mmmovie".into(), "mmmovie.exe".into()], true, sf);
            assert!(t.contains("Locate your 3D Movie Maker CD, ISO"));
            assert!(t.contains("--content") && t.contains("MM_CONTENT_DIR"));
            assert!(t.contains("THIRD-PARTY-NOTICES.txt"));
            if sf.is_none() {
                assert!(t.contains("get-soundfont.ps1") && t.contains("get-soundfont.sh"));
            } else if p != Platform::Mac {
                assert!(t.contains("soundfonts/GeneralUser-GS.sf2"));
            }
            assert!(t.lines().all(|l| l.chars().count() <= 92), "{t}");
            // Nothing expands $USER in the settings file: no such example there.
            let example = t.lines().find(|l| l.starts_with("  content = ")).unwrap();
            assert!(!example.contains('$'), "{example}");
            if p == Platform::Mac {
                assert!(t.contains("xattr -dr com.apple.quarantine FOLDER"), "{t}");
                assert!(t.contains("Contents/Resources/soundfonts"), "{t}");
                assert!(t.contains("/Volumes/3DMOVIE100"), "{t}");
            }
            // Each system's own paths only.
            let windowsy =
                t.contains("D:\\") || t.contains("Program Files") || t.contains("Kids\\");
            assert_eq!(windowsy, p == Platform::Windows, "{t}");
        }
        let cli = portable_txt("i686-pc-windows-msvc", Platform::Windows, &[], false, None);
        assert!(cli.contains("command-line tools only"));
    }
}
