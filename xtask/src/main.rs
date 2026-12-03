//! Repository tasks, run as `cargo xtask <task>` (alias in `.cargo/config.toml`).
//!
//! `cargo xtask dist [--target TRIPLE] [--label NAME] [--out DIR] [--soundfont FILE
//! --soundfont-license FILE]`
//!
//! Builds every app's binaries with the `dist` profile (release, symbols stripped) for
//! `TRIPLE` (default: the host; `universal-apple-darwin` builds both Mac architectures and
//! joins them with `lipo`) and bundles them into `DIR/3dmm-rs-<version>-<NAME>.zip`
//! (default `target/zips`; `NAME` defaults to the triple): one folder holding the programs,
//! `README.md`, `LICENSE`, `THIRD-PARTY-NOTICES.txt` (every bundled crate's licence, from
//! `cargo metadata`), `PORTABLE.txt` and the SoundFont scripts, plus
//!
//! * the SoundFont and its licence in `soundfonts/` when `--soundfont` is given;
//! * on macOS, the GUI apps as `.app` bundles (Info.plist, icon), ad-hoc signed when
//!   built on a Mac;
//! * on Linux, `linux/`: `.desktop` files, the icon and a script that installs them for
//!   the user (run by hand; nothing is installed otherwise).
//!
//! Nothing is installed; unzip anywhere and run. The zip is reproducible: entries are
//! sorted and carry a fixed timestamp.
//!
//! For `*-windows-msvc` the C runtime is linked statically (`.cargo/config.toml`), so the
//! zips run without the Visual C++ redistributable: `dist` refuses `RUSTFLAGS` that
//! would replace that setting, and checks that no executable imports the runtime DLLs
//! (`VCRUNTIME*.dll`, `MSVCP*.dll`, `ucrtbase.dll`, `api-ms-win-crt-*.dll`). The GUI
//! executables carry the icon and version information (`crates/mm-winres`) and use the
//! GUI subsystem. 32-bit Windows (`i686-pc-windows-msvc`) gets the command-line tools only:
//! the GUI framework does not build there yet.

mod bundle;
mod notices;
mod portable;

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

type Result<T> = std::result::Result<T, String>;

/// Packages left out of release bundles.
pub const EXCLUDED: [&str; 2] = ["xtask", "gui-demo"];

/// The GUI apps: (package, executable, display name, what it does).
pub const GUI_APPS: [(&str, &str, &str, &str); 4] = [
    (
        "movie-player",
        "movie-player",
        "3DMM Movie Player",
        "play movies with sound and music; export video",
    ),
    (
        "movie-editor",
        "movie-editor",
        "3DMM Movie Editor",
        "make and edit movies",
    ),
    (
        "actor-viewer",
        "actor-viewer",
        "3DMM Actor Viewer",
        "actors and props: actions, costumes",
    ),
    (
        "bkgd-viewer",
        "bkgd-viewer",
        "3DMM Background Viewer",
        "rooms (backgrounds) from every camera",
    ),
];

/// The GUI apps that play MIDI music (their macOS bundles carry the SoundFont).
pub const MUSIC_APPS: [&str; 2] = ["movie-player", "movie-editor"];

/// The command-line tools and what they do.
pub const CLI_TOOLS: [(&str, &str); 6] = [
    (
        "mmmovie",
        "movie info; render to video (ffmpeg), PNG or WAVE",
    ),
    ("mmedit", "make and edit movies from a script"),
    ("mmactor", "actors and props: render, export, import glTF"),
    ("mmbkgd", "backgrounds: render, export, import glTF rooms"),
    ("mmscene", "render actors over a background to PNG"),
    ("mmchunk", "inspect, extract, rebuild chunky files"),
];

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let res = match args.first().map(String::as_str) {
        Some("dist") => dist(&args[1..]),
        _ => Err(
            "usage: cargo xtask dist [--target TRIPLE] [--label NAME] [--out DIR] \
                  [--soundfont FILE --soundfont-license FILE]"
                .into(),
        ),
    };
    if let Err(e) = res {
        eprintln!("xtask: {e}");
        std::process::exit(1);
    }
}

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("xtask lives in the workspace root")
        .to_path_buf()
}

fn cargo() -> Command {
    Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()))
}

fn host_triple() -> Result<String> {
    let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
    let out = Command::new(rustc)
        .arg("-vV")
        .current_dir(workspace_root())
        .output()
        .map_err(|e| format!("rustc -vV: {e}"))?;
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .find_map(|l| l.strip_prefix("host: ").map(str::to_string))
        .ok_or_else(|| "rustc -vV printed no host".into())
}

/// The zip's files, staged: (path in the zip, bytes, executable).
#[derive(Default)]
pub struct Entries(pub Vec<(String, Vec<u8>, bool)>);

impl Entries {
    pub fn add(&mut self, path: impl Into<String>, data: Vec<u8>, exe: bool) {
        self.0.push((path.into(), data, exe));
    }

    pub fn add_file(&mut self, path: impl Into<String>, file: &Path, exe: bool) -> Result<()> {
        let data = std::fs::read(file).map_err(|e| format!("{}: {e}", file.display()))?;
        self.add(path, data, exe);
        Ok(())
    }
}

/// The Universal macOS "triple" (both architectures, joined with `lipo`).
const UNIVERSAL_MAC: &str = "universal-apple-darwin";

fn dist(args: &[String]) -> Result<()> {
    let (mut target, mut label, mut out) = (None, None, None);
    let (mut soundfont, mut soundfont_license) = (None, None);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut value = || it.next().cloned().ok_or(format!("{a} needs a value"));
        match a.as_str() {
            "--target" => target = Some(value()?),
            "--label" => label = Some(value()?),
            "--out" => out = Some(PathBuf::from(value()?)),
            "--soundfont" => soundfont = Some(PathBuf::from(value()?)),
            "--soundfont-license" => soundfont_license = Some(PathBuf::from(value()?)),
            _ => return Err(format!("unknown argument {a:?}")),
        }
    }
    if soundfont.is_some() != soundfont_license.is_some() {
        return Err("--soundfont and --soundfont-license go together".into());
    }
    let root = workspace_root();
    let target = match target {
        Some(t) => t,
        None => host_triple()?,
    };
    let label = label.unwrap_or_else(|| target.clone());
    let out = out.unwrap_or_else(|| root.join("target").join("zips"));
    let name = format!("3dmm-rs-{}-{label}", env!("CARGO_PKG_VERSION"));
    let mac = target.ends_with("-apple-darwin");
    let windows = target.contains("-windows-");
    let linux = target.contains("-linux-");
    // Rune's win32 code does not build for 32-bit Windows: command-line tools only.
    let gui = target != "i686-pc-windows-msvc";

    let msvc = target.ends_with("-windows-msvc");
    if msvc {
        check_crt_static_flags(
            std::env::var("RUSTFLAGS").ok().as_deref(),
            std::env::var("CARGO_ENCODED_RUSTFLAGS").ok().as_deref(),
        )?;
    }
    let exes = if target == UNIVERSAL_MAC {
        universal_mac(&root, gui)?
    } else {
        build_release(&root, &target, gui)?
    };
    if exes.is_empty() {
        return Err("the build produced no executables".into());
    }
    if msvc {
        for exe in &exes {
            let data = std::fs::read(exe).map_err(|e| format!("{}: {e}", exe.display()))?;
            let dlls = pe_imports(&data).map_err(|e| format!("{}: {e}", exe.display()))?;
            if let Some(d) = dlls.iter().find(|d| is_crt_dll(d)) {
                return Err(format!(
                    "{} imports {d}: the C runtime is not linked statically",
                    exe.display()
                ));
            }
        }
    }

    let mut entries = Entries::default();
    let mut names: Vec<String> = Vec::new();
    for exe in &exes {
        let file = exe.file_name().unwrap().to_string_lossy().into_owned();
        let stem = file.trim_end_matches(".exe");
        let gui_app = GUI_APPS.iter().find(|g| g.1 == stem);
        match gui_app {
            Some(app) if mac => bundle::mac_app(&mut entries, &name, &root, exe, app)?,
            _ => entries.add_file(format!("{name}/{file}"), exe, true)?,
        }
        names.push(file);
    }
    // The SoundFont and its licence: in `soundfonts/` next to the programs, or on macOS
    // inside the bundles that play music (Contents/Resources/soundfonts), where they are
    // found even when macOS runs a quarantined app from a random path (App Translocation);
    // the command-line tools look in those bundles too.
    let font = match (&soundfont, &soundfont_license) {
        (Some(sf), Some(lic)) => {
            let file = sf.file_name().unwrap().to_string_lossy().into_owned();
            let stem = file.rsplit_once('.').map_or(file.as_str(), |(s, _)| s);
            let dirs: Vec<String> = if mac && gui {
                GUI_APPS
                    .iter()
                    .filter(|g| MUSIC_APPS.contains(&g.1))
                    .map(|g| format!("{name}/{}.app/Contents/Resources/soundfonts", g.2))
                    .collect()
            } else {
                vec![format!("{name}/soundfonts")]
            };
            for d in dirs {
                entries.add_file(format!("{d}/{file}"), sf, false)?;
                entries.add_file(format!("{d}/{stem}-LICENSE.txt"), lic, false)?;
            }
            Some(file)
        }
        _ => None,
    };
    if mac && std::env::consts::OS == "macos" {
        bundle::codesign_staged(&mut entries, &name, &root)?;
    } else if mac {
        eprintln!("xtask: not on a Mac: the app bundles are not signed");
    }
    if linux && gui {
        bundle::linux_desktop(&mut entries, &name, &root)?;
    }
    for doc in ["README.md", "LICENSE"] {
        entries.add_file(format!("{name}/{doc}"), &root.join(doc), false)?;
    }
    // The opt-in SoundFont download for the MIDI music (see PORTABLE.txt).
    for (script, exe) in [("get-soundfont.sh", true), ("get-soundfont.ps1", false)] {
        entries.add_file(
            format!("{name}/{script}"),
            &root.join("scripts").join(script),
            exe,
        )?;
    }
    // A universal build links both halves' crates: list the union.
    let notices_targets: Vec<&str> = if target == UNIVERSAL_MAC {
        vec!["aarch64-apple-darwin", "x86_64-apple-darwin"]
    } else {
        vec![&target]
    };
    let notices = notices::third_party_notices(&root, &notices_targets, gui, font.as_deref())?;
    entries.add(
        format!("{name}/THIRD-PARTY-NOTICES.txt"),
        notices.into_bytes(),
        false,
    );
    let platform = if windows {
        portable::Platform::Windows
    } else if mac {
        portable::Platform::Mac
    } else {
        portable::Platform::Linux
    };
    entries.add(
        format!("{name}/PORTABLE.txt"),
        portable::portable_txt(&target, platform, &names, gui, font.as_deref()).into_bytes(),
        false,
    );
    let mut entries = entries.0;
    entries.sort_by(|a, b| a.0.cmp(&b.0));

    std::fs::create_dir_all(&out).map_err(|e| format!("{}: {e}", out.display()))?;
    let zip_path = out.join(format!("{name}.zip"));
    let zip = write_zip(&name, &entries)?;
    std::fs::write(&zip_path, &zip).map_err(|e| format!("{}: {e}", zip_path.display()))?;
    println!(
        "{} ({} files, {:.1} MB)",
        zip_path.display(),
        entries.len(),
        zip.len() as f64 / 1e6
    );
    Ok(())
}

/// Both Mac architectures, each executable joined into a universal one with `lipo`.
fn universal_mac(root: &Path, gui: bool) -> Result<Vec<PathBuf>> {
    let arm = build_release(root, "aarch64-apple-darwin", gui)?;
    let x64 = build_release(root, "x86_64-apple-darwin", gui)?;
    let dir = root.join("target").join(UNIVERSAL_MAC).join("dist");
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let mut out = Vec::new();
    for a in &arm {
        let file = a.file_name().unwrap();
        let x = x64
            .iter()
            .find(|x| x.file_name() == Some(file))
            .ok_or_else(|| format!("{} was not built for x86_64", file.to_string_lossy()))?;
        let joined = dir.join(file);
        let status = Command::new("lipo")
            .arg("-create")
            .arg("-output")
            .arg(&joined)
            .arg(a)
            .arg(x)
            .status()
            .map_err(|e| format!("lipo: {e}"))?;
        if !status.success() {
            return Err(format!("lipo failed for {}", file.to_string_lossy()));
        }
        out.push(joined);
    }
    Ok(out)
}

/// `RUSTFLAGS` (or `CARGO_ENCODED_RUSTFLAGS`, separated by 0x1f), when set at all (even
/// empty), replace the `[target]` rustflags of `.cargo/config.toml`, `+crt-static`
/// included: refused unless they ask for it themselves.
fn check_crt_static_flags(rustflags: Option<&str>, encoded: Option<&str>) -> Result<()> {
    let (name, flags): (&str, Vec<&str>) = match (encoded, rustflags) {
        (Some(e), _) => ("CARGO_ENCODED_RUSTFLAGS", e.split('\x1f').collect()),
        (None, Some(r)) => ("RUSTFLAGS", r.split_whitespace().collect()),
        (None, None) => return Ok(()),
    };
    // The last target-feature list naming crt-static wins.
    let mut crt_static = None;
    let mut prev = "";
    for f in &flags {
        let features = f.strip_prefix("-Ctarget-feature=").or_else(|| {
            (prev == "-C")
                .then(|| f.strip_prefix("target-feature="))
                .flatten()
        });
        for feat in features.into_iter().flat_map(|v| v.split(',')) {
            match feat {
                "+crt-static" => crt_static = Some(true),
                "-crt-static" => crt_static = Some(false),
                _ => {}
            }
        }
        prev = f;
    }
    if crt_static == Some(true) {
        Ok(())
    } else {
        Err(format!(
            "{name} is set and replaces .cargo/config.toml's -C target-feature=+crt-static: \
             the Windows executables would need the Visual C++ runtime (unset it, or add \
             -C target-feature=+crt-static)"
        ))
    }
}

/// Whether `dll` is the dynamic Visual C++ / universal C runtime.
fn is_crt_dll(dll: &str) -> bool {
    let d = dll.to_ascii_lowercase();
    ["vcruntime", "msvcp", "ucrtbase", "api-ms-win-crt-"]
        .iter()
        .any(|p| d.starts_with(p))
}

/// The DLLs a PE executable imports (import and delay-import tables).
fn pe_imports(b: &[u8]) -> Result<Vec<String>> {
    let u16_at = |o: usize| -> Result<u16> {
        b.get(o..o + 2)
            .map(|s| u16::from_le_bytes([s[0], s[1]]))
            .ok_or_else(|| "truncated PE file".to_string())
    };
    let u32_at = |o: usize| -> Result<u32> {
        b.get(o..o + 4)
            .map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
            .ok_or_else(|| "truncated PE file".to_string())
    };
    if b.get(..2) != Some(b"MZ") {
        return Err("not a PE file".into());
    }
    let pe = u32_at(0x3C)? as usize;
    if b.get(pe..pe + 4) != Some(b"PE\0\0") {
        return Err("not a PE file".into());
    }
    let coff = pe + 4;
    let sections = usize::from(u16_at(coff + 2)?);
    let opt = coff + 20;
    let opt_size = usize::from(u16_at(coff + 16)?);
    // Data directories: after 96 bytes in PE32, 112 in PE32+.
    let dirs = match u16_at(opt)? {
        0x10B => opt + 96,
        0x20B => opt + 112,
        m => return Err(format!("unknown optional header {m:#x}")),
    };
    let n_dirs = u32_at(dirs - 4)? as usize;
    let table = opt + opt_size;
    let file_offset = |rva: u32| -> Result<usize> {
        for i in 0..sections {
            let s = table + 40 * i;
            let (vsize, va) = (u32_at(s + 8)?, u32_at(s + 12)?);
            let (raw_size, raw) = (u32_at(s + 16)?, u32_at(s + 20)?);
            if rva >= va && rva - va < vsize.max(raw_size) {
                return Ok((raw + (rva - va)) as usize);
            }
        }
        Err(format!("RVA {rva:#x} in no section"))
    };
    let c_str = |o: usize| -> Result<String> {
        let s = b.get(o..).ok_or("truncated PE file")?;
        let end = s.iter().position(|&c| c == 0).ok_or("unterminated name")?;
        Ok(String::from_utf8_lossy(&s[..end]).into_owned())
    };
    let mut dlls = Vec::new();
    // (data directory, descriptor size, offset of the name's RVA)
    for (dir, size, name_at) in [(1, 20, 12), (13, 32, 4)] {
        if dir >= n_dirs {
            continue;
        }
        let rva = u32_at(dirs + 8 * dir)?;
        if rva == 0 {
            continue;
        }
        let mut d = file_offset(rva)?;
        loop {
            let name = u32_at(d + name_at)?;
            if name == 0 {
                break;
            }
            dlls.push(c_str(file_offset(name)?)?);
            d += size;
        }
    }
    Ok(dlls)
}

/// `cargo build --profile dist` of every app's binaries; returns the executables it produced.
fn build_release(root: &Path, target: &str, gui: bool) -> Result<Vec<PathBuf>> {
    let mut cmd = cargo();
    cmd.current_dir(root)
        .args([
            "build",
            "--profile",
            "dist",
            "--locked",
            "--workspace",
            "--bins",
        ])
        .args([
            "--target",
            target,
            "--message-format=json-render-diagnostics",
        ]);
    for p in EXCLUDED {
        cmd.args(["--exclude", p]);
    }
    if !gui {
        for (p, ..) in GUI_APPS {
            cmd.args(["--exclude", p]);
        }
    }
    eprintln!("running {cmd:?}");
    let output = cmd
        .stderr(Stdio::inherit())
        .output()
        .map_err(|e| format!("cargo: {e}"))?;
    if !output.status.success() {
        return Err(format!("cargo build failed ({})", output.status));
    }
    let mut exes: Vec<PathBuf> = String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter(|l| l.contains(r#""reason":"compiler-artifact""#))
        .filter_map(|l| json_string_field(l, "executable"))
        .map(PathBuf::from)
        .collect();
    exes.sort();
    exes.dedup();
    Ok(exes)
}

/// The string value of `"key":"..."` in one line of cargo's JSON output (`None` if the
/// field is missing or null).
fn json_string_field(line: &str, key: &str) -> Option<String> {
    let pat = format!("\"{key}\":\"");
    let start = line.find(&pat)? + pat.len();
    let mut s = String::new();
    let mut chars = line[start..].chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => return Some(s),
            '\\' => match chars.next()? {
                'n' => s.push('\n'),
                't' => s.push('\t'),
                'r' => s.push('\r'),
                'u' => {
                    let hex: String = chars.by_ref().take(4).collect();
                    s.push(char::from_u32(u32::from_str_radix(&hex, 16).ok()?)?);
                }
                c => s.push(c), // \" \\ \/
            },
            c => s.push(c),
        }
    }
    None
}

/// A zip archive (deflate, no zip64) of `entries` (`path`, data, executable), with
/// directory entries for `top`. Timestamps are fixed at 1980-01-01 for reproducible output.
fn write_zip(top: &str, entries: &[(String, Vec<u8>, bool)]) -> Result<Vec<u8>> {
    const DOS_DATE: u16 = (1 << 5) | 1; // 1980-01-01
    const DOS_TIME: u16 = 0;
    let mut out = Vec::new();
    let mut central = Vec::new();
    let mut count: u16 = 0;
    let too_big = || "archive too large for a zip without zip64".to_string();

    let mut add = |path: &str, data: &[u8], mode: u32, out: &mut Vec<u8>| -> Result<()> {
        let dir = path.ends_with('/');
        let (method, payload) = if dir || data.is_empty() {
            (0u16, Vec::new())
        } else {
            let mut enc =
                flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::best());
            enc.write_all(data).map_err(|e| e.to_string())?;
            (8u16, enc.finish().map_err(|e| e.to_string())?)
        };
        let mut crc = flate2::Crc::new();
        crc.update(data);
        let crc = crc.sum();
        let csize = u32::try_from(payload.len()).map_err(|_| too_big())?;
        let usize_ = u32::try_from(data.len()).map_err(|_| too_big())?;
        let offset = u32::try_from(out.len()).map_err(|_| too_big())?;
        let name = path.as_bytes();
        let name_len = u16::try_from(name.len()).map_err(|_| "path too long".to_string())?;
        let flags: u16 = 0x0800; // UTF-8 names

        let le16 = |v: &mut Vec<u8>, x: u16| v.extend_from_slice(&x.to_le_bytes());
        let le32 = |v: &mut Vec<u8>, x: u32| v.extend_from_slice(&x.to_le_bytes());

        le32(out, 0x0403_4b50);
        le16(out, 20);
        le16(out, flags);
        le16(out, method);
        le16(out, DOS_TIME);
        le16(out, DOS_DATE);
        le32(out, crc);
        le32(out, csize);
        le32(out, usize_);
        le16(out, name_len);
        le16(out, 0);
        out.extend_from_slice(name);
        out.extend_from_slice(&payload);

        le32(&mut central, 0x0201_4b50);
        le16(&mut central, (3 << 8) | 20); // made by: Unix, zip 2.0
        le16(&mut central, 20);
        le16(&mut central, flags);
        le16(&mut central, method);
        le16(&mut central, DOS_TIME);
        le16(&mut central, DOS_DATE);
        le32(&mut central, crc);
        le32(&mut central, csize);
        le32(&mut central, usize_);
        le16(&mut central, name_len);
        le16(&mut central, 0); // extra
        le16(&mut central, 0); // comment
        le16(&mut central, 0); // disk
        le16(&mut central, 0); // internal attributes
        le32(&mut central, (mode << 16) | if dir { 0x10 } else { 0 });
        le32(&mut central, offset);
        central.extend_from_slice(name);
        count = count.checked_add(1).ok_or_else(too_big)?;
        Ok(())
    };

    add(&format!("{top}/"), &[], 0o040_755, &mut out)?;
    for (path, data, exe) in entries {
        let mode = if *exe { 0o100_755 } else { 0o100_644 };
        add(path, data, mode, &mut out)?;
    }
    let cd_offset = u32::try_from(out.len()).map_err(|_| too_big())?;
    let cd_size = u32::try_from(central.len()).map_err(|_| too_big())?;
    out.extend_from_slice(&central);
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&[0; 4]); // disk numbers
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_fields() {
        let l = r#"{"reason":"compiler-artifact","executable":"C:\\t\\a \"b\".exe","x":1}"#;
        assert_eq!(
            json_string_field(l, "executable").as_deref(),
            Some(r#"C:\t\a "b".exe"#)
        );
        assert_eq!(
            json_string_field(r#"{"executable":null}"#, "executable"),
            None
        );
    }

    #[test]
    fn soundfont_scripts_pin_the_same_download() {
        let read = |f: &str| std::fs::read_to_string(workspace_root().join("scripts").join(f));
        let (sh, ps) = (
            read("get-soundfont.sh").unwrap(),
            read("get-soundfont.ps1").unwrap(),
        );
        let pinned = |s: &str, key: &str| {
            s.lines()
                .find_map(|l| l.trim_start_matches('$').strip_prefix(key))
                .map(|v| {
                    v.trim_start_matches([' ', '='])
                        .trim_matches(['"', '\''])
                        .to_string()
                })
        };
        for (a, b) in [("URL", "Url"), ("SHA256", "Sha256")] {
            let (x, y) = (pinned(&sh, a), pinned(&ps, b));
            assert!(x.is_some() && x == y, "{a}: {x:?} vs {y:?}");
        }
    }

    #[test]
    fn rustflags_must_keep_crt_static() {
        assert!(check_crt_static_flags(None, None).is_ok());
        // Set but empty still replaces the config's flags.
        assert!(check_crt_static_flags(Some("  "), None).is_err());
        assert!(check_crt_static_flags(None, Some("")).is_err());
        assert!(check_crt_static_flags(Some("-C target-cpu=native"), None).is_err());
        assert!(check_crt_static_flags(Some("-C target-feature=+crt-static"), None).is_ok());
        assert!(check_crt_static_flags(Some("-Ctarget-feature=+avx2,+crt-static"), None).is_ok());
        let off = "-C target-feature=+crt-static -C target-feature=-crt-static";
        assert!(check_crt_static_flags(Some(off), None).is_err());
        let enc = "-C\x1ftarget-feature=+crt-static";
        assert!(check_crt_static_flags(None, Some(enc)).is_ok());
        assert!(
            check_crt_static_flags(Some("-C target-feature=+crt-static"), Some("-Copt-level=3"))
                .is_err()
        );
    }

    /// A minimal PE32+ file importing `dlls` (and delay-importing `delayed`).
    fn pe(dlls: &[&str], delayed: &[&str]) -> Vec<u8> {
        let mut b = vec![0u8; 0x400];
        b[..2].copy_from_slice(b"MZ");
        b[0x3C..0x40].copy_from_slice(&0x40u32.to_le_bytes());
        b[0x40..0x44].copy_from_slice(b"PE\0\0");
        let coff = 0x44;
        b[coff + 2..coff + 4].copy_from_slice(&1u16.to_le_bytes()); // sections
        b[coff + 16..coff + 18].copy_from_slice(&240u16.to_le_bytes()); // optional header
        let opt = coff + 20;
        b[opt..opt + 2].copy_from_slice(&0x20Bu16.to_le_bytes());
        b[opt + 108..opt + 112].copy_from_slice(&16u32.to_le_bytes());
        let dirs = opt + 112;
        b[dirs + 8..dirs + 12].copy_from_slice(&0x1000u32.to_le_bytes());
        b[dirs + 8 * 13..dirs + 8 * 13 + 4].copy_from_slice(&0x1080u32.to_le_bytes());
        let sec = opt + 240;
        for (o, v) in [(8, 0x200u32), (12, 0x1000), (16, 0x200), (20, 0x200)] {
            b[sec + o..sec + o + 4].copy_from_slice(&v.to_le_bytes());
        }
        // Descriptors at RVA 0x1000 (20 bytes) and 0x1080 (32 bytes), names from 0x1100.
        let mut name_rva = 0x1100u32;
        for (list, at, size, name_at) in [(dlls, 0x200, 20, 12), (delayed, 0x280, 32, 4)] {
            for (i, d) in list.iter().enumerate() {
                let o = at + size * i + name_at;
                b[o..o + 4].copy_from_slice(&name_rva.to_le_bytes());
                let n = 0x200 + (name_rva - 0x1000) as usize;
                b[n..n + d.len()].copy_from_slice(d.as_bytes());
                name_rva += d.len() as u32 + 1;
            }
        }
        b
    }

    #[test]
    fn pe_imports_name_the_c_runtime() {
        let b = pe(
            &["KERNEL32.dll", "VCRUNTIME140.dll"],
            &["api-ms-win-crt-heap-l1-1-0.dll"],
        );
        let dlls = pe_imports(&b).unwrap();
        assert_eq!(
            dlls,
            [
                "KERNEL32.dll",
                "VCRUNTIME140.dll",
                "api-ms-win-crt-heap-l1-1-0.dll"
            ]
        );
        assert_eq!(dlls.iter().filter(|d| is_crt_dll(d)).count(), 2);
        let ok = pe_imports(&pe(&["KERNEL32.dll", "USER32.dll"], &[])).unwrap();
        assert!(!ok.iter().any(|d| is_crt_dll(d)));
        assert!(pe_imports(b"MZ").is_err());
        assert!(pe_imports(&[0; 64]).is_err());
    }

    #[test]
    fn zip_layout() {
        let z = write_zip(
            "top",
            &[
                ("top/a".into(), b"hello hello hello".to_vec(), true),
                ("top/e".into(), vec![], false),
            ],
        )
        .unwrap();
        assert_eq!(&z[..4], b"PK\x03\x04");
        let eocd = &z[z.len() - 22..];
        assert_eq!(&eocd[..4], b"PK\x05\x06");
        assert_eq!(u16::from_le_bytes([eocd[10], eocd[11]]), 3);
        let cd_size = u32::from_le_bytes(eocd[12..16].try_into().unwrap()) as usize;
        let cd_off = u32::from_le_bytes(eocd[16..20].try_into().unwrap()) as usize;
        assert_eq!(cd_off + cd_size, z.len() - 22);
        assert_eq!(&z[cd_off..cd_off + 4], b"PK\x01\x02");
    }
}
