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
        Platform::Mac => format!("double-click {player}\n   (the first time, see MACOS below)"),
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
    if gui {
        t += &format!(
            "GETTING STARTED\n\
             1. Unzip this folder anywhere you like (a USB stick works too) and keep its files\n\
             \x20  together.\n\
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
    let iso = match platform {
        Platform::Windows => "D:\\",
        Platform::Mac => "/Volumes/3DMOVIE",
        Platform::Linux => "/media/$USER/3DMOVIE",
    };
    t += &format!(
        "  For example:\n\
         \x20   {}\n\
         \x20   {}\n\
         \x20   {}\n\n",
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
        "WHERE THE CONTENT IS FOUND (the first that works)\n\
         \x20 1. --content PATH on the command line (a folder or an .iso)\n\
         \x20 2. the MM_CONTENT_DIR environment variable\n\
         \x20 3. \"content = PATH\" in the settings file (the GUI apps write it for you)\n\
         \x20 4. next to the programs: an .iso file, a folder named \"content\" (holding the\n\
         \x20    files or an .iso), or a 3DMOVIE / \"3D Movie Maker\" / \"Microsoft Kids\" folder\n\
         \x20 5. {drives}\n\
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
         It is a text file with lines like\n\
         \x20 content = {iso}\n\
         \x20 movies = FOLDER        (where the player lists movies from)\n\
         \x20 soundfont = FILE\n\
         Delete a line to forget it.\n\
         MM_SETTINGS=FILE uses another file.\n\n"
    );
    t += "MUSIC\n";
    match soundfont {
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
                  The apps are ad-hoc signed but not notarized, so the first time macOS refuses\n\
                  to open them: right-click (or Control-click) the app, choose Open, then Open.\n\
                  If macOS says the app is damaged, or for the command-line tools, remove the\n\
                  download quarantine once, in Terminal, from this folder:\n\
                  \x20 xattr -dr com.apple.quarantine .\n\
                  Then the settings file can be kept next to the apps too (otherwise macOS runs\n\
                  them from a read-only copy and the settings go to Application Support).\n\n"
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
            } else {
                assert!(t.contains("soundfonts/GeneralUser-GS.sf2"));
            }
            assert!(t.lines().all(|l| l.chars().count() <= 92), "{t}");
            // Each system's own paths only.
            let windowsy =
                t.contains("D:\\") || t.contains("Program Files") || t.contains("Kids\\");
            assert_eq!(windowsy, p == Platform::Windows, "{t}");
        }
        let cli = portable_txt("i686-pc-windows-msvc", Platform::Windows, &[], false, None);
        assert!(cli.contains("command-line tools only"));
    }
}
