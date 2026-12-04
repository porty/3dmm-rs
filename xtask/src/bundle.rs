//! Platform packaging inside the zip: macOS app bundles and Linux desktop entries.

use std::path::Path;
use std::process::Command;

use crate::{Entries, GUI_APPS, Result};

/// The bundle identifier prefix.
const BUNDLE_ID: &str = "io.github.porty.3dmm-rs";

/// A macOS app's `Info.plist`.
pub fn info_plist(exe: &str, display: &str, version: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleDevelopmentRegion</key><string>en</string>
  <key>CFBundleDisplayName</key><string>{display}</string>
  <key>CFBundleExecutable</key><string>{exe}</string>
  <key>CFBundleIconFile</key><string>icon.icns</string>
  <key>CFBundleIdentifier</key><string>{BUNDLE_ID}.{exe}</string>
  <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
  <key>CFBundleName</key><string>{display}</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>{version}</string>
  <key>CFBundleVersion</key><string>{version}</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.entertainment</string>
  <key>LSMinimumSystemVersion</key><string>11.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSHumanReadableCopyright</key><string>MIT License (see LICENSE next to the app)</string>
</dict>
</plist>
"#
    )
}

/// `X.app/Contents/{Info.plist, MacOS/exe, Resources/icon.icns}` for a GUI app.
pub fn mac_app(
    entries: &mut Entries,
    top: &str,
    root: &Path,
    exe: &Path,
    app: &(&str, &str, &str, &str),
) -> Result<()> {
    let (_, name, display, _) = *app;
    let base = format!("{top}/{display}.app/Contents");
    entries.add(
        format!("{base}/Info.plist"),
        info_plist(name, display, env!("CARGO_PKG_VERSION")).into_bytes(),
        false,
    );
    entries.add(format!("{base}/PkgInfo"), b"APPL????".to_vec(), false);
    entries.add_file(format!("{base}/MacOS/{name}"), exe, true)?;
    entries.add_file(
        format!("{base}/Resources/icon.icns"),
        &root.join("assets/icons/icon.icns"),
        false,
    )?;
    Ok(())
}

/// Ad-hoc sign the staged app bundles (`codesign --sign -`, on a Mac): written out under
/// `target/`, signed, and read back with their signatures.
pub fn codesign_staged(entries: &mut Entries, top: &str, root: &Path) -> Result<()> {
    let stage = root.join("target").join("dist-sign");
    let _ = std::fs::remove_dir_all(&stage);
    let mut bundles = Vec::new();
    for (path, data, exe) in &entries.0 {
        let Some(rel) = path.strip_prefix(&format!("{top}/")) else {
            continue;
        };
        let Some((bundle, _)) = rel.split_once(".app/") else {
            continue;
        };
        let bundle = format!("{bundle}.app");
        if !bundles.contains(&bundle) {
            bundles.push(bundle);
        }
        let file = stage.join(rel);
        std::fs::create_dir_all(file.parent().unwrap())
            .map_err(|e| format!("{}: {e}", file.display()))?;
        std::fs::write(&file, data).map_err(|e| format!("{}: {e}", file.display()))?;
        if *exe {
            set_executable(&file)?;
        }
    }
    for b in &bundles {
        let status = Command::new("codesign")
            .args(["--force", "--sign", "-", "--timestamp=none"])
            .arg(stage.join(b))
            .status()
            .map_err(|e| format!("codesign: {e}"))?;
        if !status.success() {
            return Err(format!("codesign failed for {b}"));
        }
        let status = Command::new("codesign")
            .args(["--verify", "--strict"])
            .arg(stage.join(b))
            .status()
            .map_err(|e| format!("codesign --verify: {e}"))?;
        if !status.success() {
            return Err(format!("codesign --verify failed for {b}"));
        }
    }
    entries.0.retain(|(p, ..)| {
        !bundles
            .iter()
            .any(|b| p.starts_with(&format!("{top}/{b}/")))
    });
    for b in &bundles {
        read_tree(entries, &stage.join(b), &format!("{top}/{b}"))?;
    }
    Ok(())
}

#[cfg(unix)]
fn set_executable(p: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755))
        .map_err(|e| format!("{}: {e}", p.display()))
}

#[cfg(not(unix))]
fn set_executable(_: &Path) -> Result<()> {
    Ok(())
}

#[cfg(unix)]
fn is_executable(m: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    m.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn is_executable(_: &std::fs::Metadata) -> bool {
    false
}

/// Every file under `dir`, added as `prefix/<relative path>`.
fn read_tree(entries: &mut Entries, dir: &Path, prefix: &str) -> Result<()> {
    let rd = std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    for e in rd.flatten() {
        let p = e.path();
        let name = e.file_name().to_string_lossy().into_owned();
        let m = e
            .metadata()
            .map_err(|err| format!("{}: {err}", p.display()))?;
        if m.is_dir() {
            read_tree(entries, &p, &format!("{prefix}/{name}"))?;
        } else {
            entries.add_file(format!("{prefix}/{name}"), &p, is_executable(&m))?;
        }
    }
    Ok(())
}

/// A `.desktop` file for a GUI app. When it is installed (`install-desktop-entries.sh`),
/// `@EXEC_DIR@` is replaced by the zip folder's path escaped for a quoted `Exec` argument
/// and `@DIR@` by the path escaped as a string value.
pub fn desktop_entry(exe: &str, display: &str, comment: &str) -> String {
    let (categories, mime) = match exe {
        "movie-player" => ("AudioVideo;Video;Player;", "%f"),
        "movie-editor" => ("AudioVideo;Video;Graphics;", "%f"),
        _ => ("Graphics;Viewer;", ""),
    };
    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Version=1.0\n\
         Name={display}\n\
         Comment={comment}\n\
         Exec=\"@EXEC_DIR@/{exe}\" {mime}\n\
         Path=@DIR@\n\
         Icon=3dmm-rs\n\
         Terminal=false\n\
         Categories={categories}\n\
         StartupWMClass=3dmm-rs.{exe}\n"
    )
    .replace(" \n", "\n")
}

const INSTALL_SCRIPT: &str = r##"#!/bin/sh
# Add 3dmm-rs to your desktop's application menu (optional; nothing else installs it).
# Copies the .desktop files, pointing at this folder, to ~/.local/share/applications and
# the icon to ~/.local/share/icons. Run it again after moving the folder; remove with
#   sh install-desktop-entries.sh --uninstall
set -eu
# This folder, exactly (a trailing line break in a name would be lost by $(...) alone).
here="$(CDPATH= cd -- "$(dirname -- "$0")" >/dev/null && pwd && echo x)"
here="${here%x}"
here="${here%?}"
dir="${here%/*}"
[ -n "$dir" ] || dir=/
apps="${XDG_DATA_HOME:-$HOME/.local/share}/applications"
icons="${XDG_DATA_HOME:-$HOME/.local/share}/icons/hicolor/256x256/apps"
if [ "${1:-}" = "--uninstall" ]; then
    for f in "$here"/*.desktop; do rm -f "$apps/$(basename "$f")"; done
    rm -f "$icons/3dmm-rs.png"
    echo "Removed the 3dmm-rs menu entries."
    exit 0
fi
case "$dir" in
    *'
'*) echo "The folder's path contains a line break; move it elsewhere first." >&2; exit 1 ;;
esac
tab="$(printf '\t')"
cr="$(printf '\r')"
# The path as a desktop entry string (Path=): \ doubled, and space, tab and carriage
# return as \s, \t and \r. As a quoted Exec argument: the string escapes applied over
# the quoting rules (\ " ` $ after a backslash), so \ is four backslashes and " is \\",
# tab and carriage return \t and \r, and % is %%.
path_value="$(printf '%s\n' "$dir" | sed -e 's/\\/\\\\/g' -e 's/ /\\s/g' \
    -e "s/$tab/\\\\t/g" -e "s/$cr/\\\\r/g")"
exec_value="$(printf '%s\n' "$dir" | sed -e 's/\\/\\\\\\\\/g' -e 's/["`$]/\\\\&/g' \
    -e 's/%/%%/g' -e "s/$tab/\\\\t/g" -e "s/$cr/\\\\r/g")"
mkdir -p "$apps" "$icons"
cp "$here/3dmm-rs.png" "$icons/3dmm-rs.png"
for f in "$here"/*.desktop; do
    # One pass over the template: text put in is never searched again.
    ENTRY_EXEC="$exec_value" ENTRY_PATH="$path_value" awk '{
        out = ""; s = $0
        while (1) {
            i = index(s, "@EXEC_DIR@"); j = index(s, "@DIR@")
            if (i == 0 && j == 0) break
            if (i > 0 && (j == 0 || i < j)) {
                out = out substr(s, 1, i - 1) ENVIRON["ENTRY_EXEC"]; s = substr(s, i + 10)
            } else {
                out = out substr(s, 1, j - 1) ENVIRON["ENTRY_PATH"]; s = substr(s, j + 5)
            }
        }
        print out s
    }' "$f" > "$apps/$(basename "$f")"
    chmod 644 "$apps/$(basename "$f")"
done
command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database "$apps" || true
echo "Added the 3dmm-rs apps to the menu (pointing at $dir)."
"##;

/// `linux/`: a `.desktop` file per GUI app, the icon and the script installing them.
pub fn linux_desktop(entries: &mut Entries, top: &str, root: &Path) -> Result<()> {
    for (_, exe, display, comment) in GUI_APPS {
        entries.add(
            format!("{top}/linux/3dmm-rs-{exe}.desktop"),
            desktop_entry(exe, display, comment).into_bytes(),
            false,
        );
    }
    entries.add_file(
        format!("{top}/linux/3dmm-rs.png"),
        &root.join("assets/icons/icon-256.png"),
        false,
    )?;
    entries.add(
        format!("{top}/linux/install-desktop-entries.sh"),
        INSTALL_SCRIPT.as_bytes().to_vec(),
        true,
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plist_names_the_executable() {
        let p = info_plist("movie-player", "3DMM Movie Player", "0.1.0");
        assert!(p.contains("<key>CFBundleExecutable</key><string>movie-player</string>"));
        assert!(p.contains("io.github.porty.3dmm-rs.movie-player"));
    }

    #[test]
    fn desktop_entries_are_templates() {
        let d = desktop_entry("movie-player", "3DMM Movie Player", "Play");
        assert!(d.contains("Exec=\"@EXEC_DIR@/movie-player\" %f\n"));
        assert!(d.contains("Path=@DIR@\n"));
        let v = desktop_entry("actor-viewer", "3DMM Actor Viewer", "Look");
        assert!(v.contains("Exec=\"@EXEC_DIR@/actor-viewer\"\n"));
    }

    /// A desktop entry string value, unescaped (`\\s`, `\\n`, `\\t`, `\\r`, `\\\\`).
    #[cfg(unix)]
    fn unescape_string(v: &str) -> String {
        let mut out = String::new();
        let mut it = v.chars();
        while let Some(c) = it.next() {
            if c != '\\' {
                out.push(c);
                continue;
            }
            match it.next() {
                Some('s') => out.push(' '),
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('r') => out.push('\r'),
                Some(o) => out.push(o),
                None => {}
            }
        }
        out
    }

    /// The first argument of an `Exec` value, by the specification's quoting rules.
    #[cfg(unix)]
    fn first_exec_arg(exec: &str) -> String {
        let v = unescape_string(exec);
        let mut it = v.chars();
        assert_eq!(it.next(), Some('"'));
        let mut out = String::new();
        while let Some(c) = it.next() {
            match c {
                '"' => return out.replace("%%", "%"),
                '\\' => {
                    let n = it.next().unwrap();
                    assert!("\"`$\\".contains(n), "{n} escaped");
                    out.push(n);
                }
                '`' | '$' => panic!("{c} unescaped"),
                _ => out.push(c),
            }
        }
        panic!("unterminated quote in {exec}")
    }

    /// Runs the install script from `<base>/<name>/linux` as `sh linux/install…` in
    /// `<name>`, with a CDPATH naming a decoy folder that also has a `linux`; returns the
    /// installed movie-player entry, or None if the script failed.
    #[cfg(unix)]
    fn install_from(base: &Path, name: &str) -> Option<String> {
        let _ = std::fs::remove_dir_all(base);
        let dir = base.join(name);
        let linux = dir.join("linux");
        std::fs::create_dir_all(&linux).unwrap();
        std::fs::create_dir_all(base.join("decoy/linux")).unwrap();
        std::fs::write(linux.join("install-desktop-entries.sh"), INSTALL_SCRIPT).unwrap();
        std::fs::write(linux.join("3dmm-rs.png"), b"png").unwrap();
        let entry = desktop_entry("movie-player", "3DMM Movie Player", "Play");
        std::fs::write(linux.join("3dmm-rs-movie-player.desktop"), &entry).unwrap();
        let data = base.join("data");
        let st = std::process::Command::new("sh")
            .arg("linux/install-desktop-entries.sh")
            .current_dir(&dir)
            .env("XDG_DATA_HOME", &data)
            .env("CDPATH", base.join("decoy"))
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap();
        let out = data.join("applications/3dmm-rs-movie-player.desktop");
        let got = st.success().then(|| std::fs::read_to_string(&out).unwrap());
        if !st.success() {
            assert!(!out.exists(), "{name:?}: failed but wrote an entry");
        }
        got
    }

    /// Installing from folders whose paths have characters special to sed, the shell,
    /// awk or desktop entries, or the template's own placeholders: Exec and Path still
    /// name that folder exactly. A line break can't be written; the script refuses it.
    #[cfg(unix)]
    #[test]
    fn the_install_script_escapes_awkward_paths() {
        let base = crate::workspace_root().join("target/tmp/desktop-install");
        for name in [
            r#"a&b\c"d$e%f|g `h' 100%%"#,
            "has@DIR@inside",
            "x@EXEC_DIR@y@DIR@",
            " leading space",
            "trailing space ",
            "tab\there",
            "cr\rhere",
            "back\\slash\\",
            "ünïcödé 日本語",
        ] {
            let got = install_from(&base, name).unwrap_or_else(|| panic!("{name:?} refused"));
            let line = |k: &str| {
                got.lines()
                    .find_map(|l| l.strip_prefix(k))
                    .unwrap()
                    .to_string()
            };
            let want = base.join(name);
            let want = want.to_str().unwrap();
            let path = line("Path=");
            assert!(!path.starts_with([' ', '\t']), "{name:?}: {path}");
            assert_eq!(unescape_string(&path), want, "{name:?}");
            let exec = line("Exec=");
            assert!(!exec.contains(['\t', '\r']), "{name:?}: raw tab or CR");
            assert!(exec.ends_with(" %f"), "{exec}");
            let arg = first_exec_arg(exec.strip_suffix(" %f").unwrap());
            assert_eq!(arg, format!("{want}/movie-player"), "{name:?}");
            // No lone % in Exec besides the field code.
            assert!(!exec.replace("%%", "").replace(" %f", "").contains('%'));
        }
        for name in ["trailing newline\n", "new\nline"] {
            assert!(install_from(&base, name).is_none(), "{name:?} installed");
        }
        std::fs::remove_dir_all(&base).unwrap();
    }
}
