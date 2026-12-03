//! For the GUI apps' `build.rs`: when building for Windows, embed the 3dmm-rs icon
//! (`assets/icons/icon.ico`) and version information (product name, description, version,
//! licence) in the executable. Does nothing for other targets.

#![forbid(unsafe_code)]

use std::path::PathBuf;

/// Escape a string for an `.rc` file's double-quoted literal.
fn rc_string(s: &str) -> String {
    s.replace('"', "\"\"")
}

/// The `.rc` script for `exe` (file name) described as `description`, version `version`
/// (`MAJOR.MINOR.PATCH`), with the icon at `icon`.
pub fn rc_script(exe: &str, description: &str, version: &str, icon: &str) -> String {
    let nums: Vec<u16> = version
        .split(['.', '-', '+'])
        .take(3)
        .map(|p| p.parse().unwrap_or(0))
        .chain(std::iter::repeat(0))
        .take(4)
        .collect();
    let comma = format!("{},{},{},{}", nums[0], nums[1], nums[2], nums[3]);
    let icon = icon.replace('\\', "\\\\");
    format!(
        "#pragma code_page(65001)\n\
         1 ICON \"{icon}\"\n\
         1 VERSIONINFO\n\
         FILEVERSION {comma}\n\
         PRODUCTVERSION {comma}\n\
         FILEOS 0x40004\n\
         FILETYPE 0x1\n\
         BEGIN\n\
         \x20 BLOCK \"StringFileInfo\"\n\
         \x20 BEGIN\n\
         \x20   BLOCK \"040904B0\"\n\
         \x20   BEGIN\n\
         \x20     VALUE \"CompanyName\", \"3dmm-rs\"\n\
         \x20     VALUE \"FileDescription\", \"{desc}\"\n\
         \x20     VALUE \"FileVersion\", \"{version}\"\n\
         \x20     VALUE \"InternalName\", \"{exe}\"\n\
         \x20     VALUE \"LegalCopyright\", \"MIT License; see LICENSE\"\n\
         \x20     VALUE \"OriginalFilename\", \"{exe}.exe\"\n\
         \x20     VALUE \"ProductName\", \"3dmm-rs\"\n\
         \x20     VALUE \"ProductVersion\", \"{version}\"\n\
         \x20   END\n\
         \x20 END\n\
         \x20 BLOCK \"VarFileInfo\"\n\
         \x20 BEGIN\n\
         \x20   VALUE \"Translation\", 0x409, 1200\n\
         \x20 END\n\
         END\n",
        desc = rc_string(description),
        version = rc_string(version),
        exe = rc_string(exe),
    )
}

/// Call from `build.rs`: embeds the icon and version information when the target is
/// Windows. `exe` is the executable's name without `.exe`; `description` its
/// `FileDescription` (shown by Explorer and Task Manager).
pub fn embed(exe: &str, description: &str) {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let icon = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/icons/icon.ico");
    let icon = std::fs::canonicalize(&icon).unwrap_or(icon);
    println!("cargo:rerun-if-changed={}", icon.display());
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR is set by cargo"));
    let rc = out.join(format!("{exe}.rc"));
    let version = std::env::var("CARGO_PKG_VERSION").unwrap_or_default();
    let script = rc_script(exe, description, &version, &icon.to_string_lossy());
    std::fs::write(&rc, script).expect("write the .rc file");
    embed_resource::compile(&rc, embed_resource::NONE)
        .manifest_optional()
        .expect("compile the Windows resources (icon, version information)");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn script_has_icon_and_version() {
        let s = rc_script(
            "movie-player",
            "3DMM \"Movie\" Player",
            "0.1.0",
            "C:\\a\\icon.ico",
        );
        assert!(s.contains("FILEVERSION 0,1,0,0"));
        assert!(s.contains("1 ICON \"C:\\\\a\\\\icon.ico\""));
        assert!(s.contains("\"3DMM \"\"Movie\"\" Player\""));
        assert!(s.contains("\"OriginalFilename\", \"movie-player.exe\""));
    }
}
