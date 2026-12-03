//! `THIRD-PARTY-NOTICES.txt`: every crate compiled into the shipped programs, with its
//! licence and the licence texts it ships, from `cargo metadata` and the crates' sources
//! in Cargo's cache. Identical texts are printed once, with the crates that use them.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::{EXCLUDED, GUI_APPS, Result, cargo};

/// A crate in the shipped dependency graph.
struct Pkg {
    name: String,
    version: String,
    license: String,
    repository: String,
    authors: String,
    dir: PathBuf,
    license_file: Option<String>,
}

/// Files in a crate's root that hold licence texts.
fn is_license_file(name: &str) -> bool {
    let n = name.to_ascii_uppercase();
    [
        "LICENSE",
        "LICENCE",
        "COPYING",
        "NOTICE",
        "COPYRIGHT",
        "UNLICENSE",
        "AUTHORS",
    ]
    .iter()
    .any(|p| n.starts_with(p))
        && !n.ends_with(".RS")
        && !n.ends_with(".PY")
        && !n.ends_with(".SH")
}

/// The licence text files of a crate (its `license-file`, and `LICENSE*`-like files at
/// its root), `(file name, text)`.
fn license_texts(p: &Pkg) -> Vec<(String, String)> {
    let mut names: BTreeSet<String> = std::fs::read_dir(&p.dir)
        .map(|rd| {
            rd.flatten()
                .filter(|e| e.path().is_file())
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| is_license_file(n))
                .collect()
        })
        .unwrap_or_default();
    if let Some(f) = &p.license_file {
        names.insert(f.clone());
    }
    names
        .into_iter()
        .filter_map(|n| {
            let text = std::fs::read(p.dir.join(&n)).ok()?;
            let text = String::from_utf8_lossy(&text).replace("\r\n", "\n");
            (!text.trim().is_empty()).then(|| (n, text.trim_end().to_string()))
        })
        .collect()
}

fn s(v: &Value, k: &str) -> String {
    v.get(k)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// The packages the shipped binaries link, for `target`.
fn shipped_packages(root: &Path, target: &str, gui: bool) -> Result<Vec<Pkg>> {
    let out = cargo()
        .current_dir(root)
        .args([
            "metadata",
            "--format-version",
            "1",
            "--locked",
            "--filter-platform",
            target,
        ])
        .output()
        .map_err(|e| format!("cargo metadata: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "cargo metadata failed: {}",
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    let meta: Value =
        serde_json::from_slice(&out.stdout).map_err(|e| format!("cargo metadata: {e}"))?;
    let packages: HashMap<String, &Value> = meta["packages"]
        .as_array()
        .ok_or("cargo metadata: no packages")?
        .iter()
        .map(|p| (s(p, "id"), p))
        .collect();
    let members: BTreeSet<String> = meta["workspace_members"]
        .as_array()
        .ok_or("cargo metadata: no workspace_members")?
        .iter()
        .filter_map(|v| v.as_str().map(str::to_string))
        .collect();
    let nodes: HashMap<String, &Value> = meta["resolve"]["nodes"]
        .as_array()
        .ok_or("cargo metadata: no resolve graph")?
        .iter()
        .map(|n| (s(n, "id"), n))
        .collect();
    // Roots: the workspace's app packages that ship (those with binaries).
    let skip: Vec<&str> = EXCLUDED
        .iter()
        .copied()
        .chain(GUI_APPS.iter().filter(|_| !gui).map(|g| g.0))
        .collect();
    let mut stack: Vec<String> = members
        .iter()
        .filter(|id| {
            let p = packages[*id];
            let name = s(p, "name");
            let bin = p["targets"].as_array().is_some_and(|t| {
                t.iter().any(|t| {
                    t["kind"]
                        .as_array()
                        .is_some_and(|k| k.iter().any(|k| k == "bin"))
                })
            });
            bin && !skip.contains(&name.as_str())
        })
        .cloned()
        .collect();
    let mut seen: BTreeSet<String> = stack.iter().cloned().collect();
    while let Some(id) = stack.pop() {
        let Some(node) = nodes.get(&id) else { continue };
        for d in node["deps"].as_array().into_iter().flatten() {
            // Normal dependencies only: build scripts' and tests' dependencies don't ship.
            let normal = d["dep_kinds"]
                .as_array()
                .is_some_and(|ks| ks.iter().any(|k| k["kind"].is_null()));
            let dep = s(d, "pkg");
            if normal && seen.insert(dep.clone()) {
                stack.push(dep);
            }
        }
    }
    let mut out: Vec<Pkg> = seen
        .iter()
        .filter(|id| !members.contains(*id))
        .filter_map(|id| packages.get(id))
        .map(|p| Pkg {
            name: s(p, "name"),
            version: s(p, "version"),
            license: s(p, "license"),
            repository: s(p, "repository"),
            authors: p["authors"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join(", ")
                })
                .unwrap_or_default(),
            dir: PathBuf::from(s(p, "manifest_path"))
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_default(),
            license_file: p["license_file"].as_str().map(|f| {
                Path::new(f)
                    .file_name()
                    .map_or_else(|| f.to_string(), |n| n.to_string_lossy().into_owned())
            }),
        })
        .collect();
    out.sort_by(|a, b| (&a.name, &a.version).cmp(&(&b.name, &b.version)));
    Ok(out)
}

/// The notices file. `soundfont` names the bundled SoundFont, if any.
pub fn third_party_notices(
    root: &Path,
    target: &str,
    gui: bool,
    soundfont: Option<&str>,
) -> Result<String> {
    let pkgs = shipped_packages(root, target, gui)?;
    let mut out = String::new();
    out += "THIRD-PARTY NOTICES for 3dmm-rs\n\
            ================================\n\n\
            3dmm-rs itself is under the MIT License (LICENSE). The programs include the\n\
            open-source crates (libraries) listed below, each under its own licence. Where a\n\
            crate offers a choice (\"A OR B\"), 3dmm-rs uses it under the permissive option.\n\
            Each crate's source is available from crates.io (https://crates.io/crates/NAME)\n\
            or the repository listed; for MPL-2.0 crates this is where their source code is\n\
            available, as that licence requires. The licence texts follow the list, each\n\
            printed once with the crates it comes from.\n\n";
    if let Some(sf) = soundfont {
        out += &format!(
            "The SoundFont soundfonts/{sf} (GeneralUser GS by S. Christian Collins,\n\
             https://www.schristiancollins.com/generaluser) is not part of the programs; its\n\
             licence is in the soundfonts folder next to it.\n\n"
        );
    }
    out += &format!("{} crates:\n\n", pkgs.len());
    // Texts grouped: text -> crates.
    let mut texts: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut without: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for p in &pkgs {
        let id = format!("{} {}", p.name, p.version);
        let repo = if p.repository.is_empty() {
            format!("https://crates.io/crates/{}", p.name)
        } else {
            p.repository.clone()
        };
        let lic = if p.license.is_empty() {
            "see its licence file".to_string()
        } else {
            p.license.clone()
        };
        out += &format!("  {id:<40} {lic}  ({repo})\n");
        let found = license_texts(p);
        if found.is_empty() {
            let who = if p.authors.is_empty() {
                format!("the {} authors", p.name)
            } else {
                p.authors.clone()
            };
            without
                .entry(lic)
                .or_default()
                .push(format!("{id} (copyright {who})"));
        } else {
            for (_, t) in found {
                texts.entry(t).or_default().push(id.clone());
            }
        }
    }
    out += "\n\nLICENCE TEXTS\n=============\n";
    // In the order of their first crate.
    let mut ordered: Vec<(&String, &Vec<String>)> = texts.iter().collect();
    ordered.sort_by(|a, b| a.1[0].cmp(&b.1[0]));
    for (text, users) in ordered {
        out += "\n----------------------------------------------------------------------\n";
        out += &format!("Used by: {}\n\n", users.join(", "));
        out += text;
        out.push('\n');
    }
    if !without.is_empty() {
        out += "\n----------------------------------------------------------------------\n\
                These crates ship no licence file of their own; their licence is named\n\
                by the SPDX identifier in their package metadata (texts:\n\
                https://spdx.org/licenses/), and the same licences' full texts appear above,\n\
                with these crates' copyright holders in place of the ones named there:\n";
        for (lic, users) in &without {
            out += &format!("\n  {lic}:\n");
            for u in users {
                out += &format!("    {u}\n");
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn license_file_names() {
        for n in [
            "LICENSE",
            "LICENSE-MIT",
            "license-apache",
            "COPYING",
            "NOTICE.md",
            "UNLICENSE",
        ] {
            assert!(is_license_file(n), "{n}");
        }
        for n in ["license.rs", "README.md", "Cargo.toml"] {
            assert!(!is_license_file(n), "{n}");
        }
    }
}
