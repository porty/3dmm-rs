//! Repository tasks, run as `cargo xtask <task>` (alias in `.cargo/config.toml`).
//!
//! `cargo xtask dist [--target TRIPLE] [--label NAME] [--out DIR]`
//!
//! Builds every app's binaries with the `dist` profile (release, symbols stripped) for
//! `TRIPLE` (default: the host) and bundles them into `DIR/3dmm-rs-<version>-<NAME>.zip`
//! (default `target/zips`; `NAME` defaults to the triple): one folder holding the executables, `README.md`, `LICENSE` and a
//! short `PORTABLE.txt`. Nothing is installed; unzip anywhere and run. The zip is
//! reproducible: entries are sorted and carry a fixed timestamp.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

type Result<T> = std::result::Result<T, String>;

/// Packages left out of release bundles.
const EXCLUDED: [&str; 2] = ["xtask", "gui-demo"];

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let res = match args.first().map(String::as_str) {
        Some("dist") => dist(&args[1..]),
        _ => Err("usage: cargo xtask dist [--target TRIPLE] [--label NAME] [--out DIR]".into()),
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

fn dist(args: &[String]) -> Result<()> {
    let (mut target, mut label, mut out) = (None, None, None);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut value = || it.next().cloned().ok_or(format!("{a} needs a value"));
        match a.as_str() {
            "--target" => target = Some(value()?),
            "--label" => label = Some(value()?),
            "--out" => out = Some(PathBuf::from(value()?)),
            _ => return Err(format!("unknown argument {a:?}")),
        }
    }
    let root = workspace_root();
    let target = match target {
        Some(t) => t,
        None => host_triple()?,
    };
    let label = label.unwrap_or_else(|| target.clone());
    let out = out.unwrap_or_else(|| root.join("target").join("zips"));
    let name = format!("3dmm-rs-{}-{label}", env!("CARGO_PKG_VERSION"));

    let exes = build_release(&root, &target)?;
    if exes.is_empty() {
        return Err("the build produced no executables".into());
    }

    let mut entries: Vec<(String, Vec<u8>, bool)> = Vec::new();
    for exe in &exes {
        let file = exe.file_name().unwrap().to_string_lossy().into_owned();
        let data = std::fs::read(exe).map_err(|e| format!("{}: {e}", exe.display()))?;
        entries.push((format!("{name}/{file}"), data, true));
    }
    for doc in ["README.md", "LICENSE"] {
        let data = std::fs::read(root.join(doc)).map_err(|e| format!("{doc}: {e}"))?;
        entries.push((format!("{name}/{doc}"), data, false));
    }
    // The opt-in SoundFont download for the MIDI music (see PORTABLE.txt).
    for (script, exe) in [("get-soundfont.sh", true), ("get-soundfont.ps1", false)] {
        let path = root.join("scripts").join(script);
        let data = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        entries.push((format!("{name}/{script}"), data, exe));
    }
    let names: Vec<String> = exes
        .iter()
        .map(|e| e.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    entries.push((
        format!("{name}/PORTABLE.txt"),
        portable_txt(&target, &names).into_bytes(),
        false,
    ));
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

/// `cargo build --profile dist` of every app's binaries; returns the executables it produced.
fn build_release(root: &Path, target: &str) -> Result<Vec<PathBuf>> {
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

fn portable_txt(target: &str, exes: &[String]) -> String {
    let list: String = exes.iter().map(|e| format!("  {e}\n")).collect();
    format!(
        "3dmm-rs {version} for {target}: portable build, nothing to install.\n\
         \n\
         Programs:\n{list}\
         \n\
         The tools need the original 3D Movie Maker content files (*.3cn, *.3th, *.chk),\n\
         for example the content-files folder of https://github.com/foone/3DMMForever\n\
         (MIT licensed). Point at them with the MM_CONTENT_DIR environment variable or the\n\
         --content DIR option; MM_MOVIES_DIR is where the players look for .3mm movies.\n\
         \n\
         MIDI music needs a General MIDI SoundFont (.sf2), which is not included\n\
         (licenses: docs/audio.md in the source repository); without one the movies play with their sound effects\n\
         and voices only. To get GeneralUser GS (31 MB, free to use), run, from this folder:\n\
         \x20 Windows:      powershell -ExecutionPolicy Bypass -File get-soundfont.ps1 soundfonts\n\
         \x20 macOS, Linux: sh get-soundfont.sh soundfonts\n\
         It goes into a \"soundfonts\" folder next to the programs, where it is found by\n\
         itself. Any other GM SoundFont works too: put it there, set MM_SOUNDFONT=FILE, pass\n\
         --soundfont FILE, or pick it with movie-player's \"SoundFont...\" button. Both\n\
         scripts check the download against a pinned SHA-256.\n\
         \n\
         Examples:\n\
         \x20 mmmovie info MOVIE.3mm\n\
         \x20 mmmovie video MOVIE.3mm -o movie.mp4      (needs ffmpeg on PATH)\n\
         \x20 movie-player\n\
         \n\
         See README.md; source: the 3dmm-rs repository. MIT licensed (LICENSE).\n",
        version = env!("CARGO_PKG_VERSION"),
    )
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
    fn portable_txt_explains_midi() {
        let t = portable_txt("x86_64-pc-windows-msvc", &["mmmovie.exe".into()]);
        assert!(t.contains("SoundFont") && t.contains("get-soundfont.ps1"));
        assert!(t.contains("get-soundfont.sh") && t.contains("MM_SOUNDFONT"));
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
