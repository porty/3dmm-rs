//! `THIRD-PARTY-NOTICES.txt`: every crate compiled into the shipped programs, with its
//! licence and the licence texts it ships, from `cargo metadata` and the crates' sources
//! in Cargo's cache; and the licences of the fonts and pictures compiled into them.
//! Identical texts are printed once, with the crates that use them, verbatim.
//!
//! A crate's licence texts are the `LICENSE`-like files in its own folder, else (for a
//! crate in a git checkout or another workspace, such as Rune's) those at the root of the
//! workspace it belongs to. NOTICE, AUTHORS and COPYRIGHT files are printed too, but
//! don't count as the licence. A crate with neither gets the standard text of the licence
//! its metadata names (`xtask/licenses/`); one whose licence can't be found that way fails
//! the packaging.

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
    /// Cargo's source: `registry+…`, `git+URL?rev=…#SHA`, or empty for a path.
    source: String,
    authors: String,
    dir: PathBuf,
    license_file: Option<String>,
}

/// Standard licence texts for crates that ship none, by SPDX identifier.
const STANDARD_TEXTS: [(&str, &str); 4] = [
    ("MIT", include_str!("../licenses/MIT.txt")),
    ("Apache-2.0", include_str!("../licenses/Apache-2.0.txt")),
    ("MPL-2.0", include_str!("../licenses/MPL-2.0.txt")),
    ("BSL-1.0", include_str!("../licenses/BSL-1.0.txt")),
];

/// Licence files of assets compiled into a crate (fonts, pictures), relative to the
/// root of the workspace the crate is in: `(crate, files, what they cover)`.
const ASSET_NOTICES: [(&str, &[&str], &str); 3] = [
    (
        "rune-text",
        &[
            "crates/rune/assets/Inter-LICENSE.txt",
            "crates/rune/assets/IBMPlexMono-LICENSE.txt",
        ],
        "The Inter and IBM Plex Mono fonts built into Rune (the GUI framework), under the \
         SIL Open Font License 1.1",
    ),
    (
        "rune",
        &["THIRD_PARTY_NOTICES.md"],
        "Rune's own third-party notices (the cursor pictures built into it, among others)",
    ),
    (
        "mm-movie",
        &["crates/mm-movie/assets/Inter-LICENSE.txt"],
        "The Inter font built into 3dmm-rs (movie titles and text), under the SIL Open \
         Font License 1.1",
    ),
];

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

/// The licence text files in `dir`, plus `extra` (a `license-file`), `(file name, text)`.
fn license_texts_in(dir: &Path, extra: Option<&str>) -> Vec<(String, String)> {
    let mut names: BTreeSet<String> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .filter(|e| e.path().is_file())
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| is_license_file(n))
                .collect()
        })
        .unwrap_or_default();
    if let Some(f) = extra {
        names.insert(f.to_string());
    }
    names
        .into_iter()
        .filter_map(|n| {
            let text = std::fs::read(dir.join(&n)).ok()?;
            let text = String::from_utf8_lossy(&text).replace("\r\n", "\n");
            (!text.trim().is_empty()).then(|| (n, text.trim_end().to_string()))
        })
        .collect()
}

/// The root of the Cargo workspace `dir` is in (a folder above it whose `Cargo.toml`
/// has `[workspace]`), at most 4 levels up.
fn workspace_root_of(dir: &Path) -> Option<PathBuf> {
    dir.ancestors().skip(1).take(4).find_map(|a| {
        let toml = std::fs::read_to_string(a.join("Cargo.toml")).ok()?;
        toml.lines()
            .any(|l| l.trim() == "[workspace]")
            .then(|| a.to_path_buf())
    })
}

/// A crate's licence texts: its own, else its workspace root's.
/// A file that is a licence itself (not only a NOTICE, AUTHORS or COPYRIGHT list).
fn is_licence_proper(name: &str) -> bool {
    let n = name.to_ascii_uppercase();
    ["LICENSE", "LICENCE", "COPYING", "UNLICENSE"]
        .iter()
        .any(|p| n.starts_with(p))
}

/// A crate's licence texts: its own, then (if it has no licence proper) its workspace
/// root's; and whether a licence proper is among them. NOTICE, AUTHORS and COPYRIGHT
/// files are kept with them, but alone they don't count as the licence.
fn license_texts(p: &Pkg) -> (Vec<(String, String)>, bool) {
    let proper = |t: &[(String, String)], extra: Option<&str>| {
        t.iter()
            .any(|(n, _)| is_licence_proper(n) || Some(n.as_str()) == extra)
    };
    let mut texts = license_texts_in(&p.dir, p.license_file.as_deref());
    if proper(&texts, p.license_file.as_deref()) {
        return (texts, true);
    }
    if let Some(root) = workspace_root_of(&p.dir) {
        texts.extend(license_texts_in(&root, None));
    }
    let ok = proper(&texts, p.license_file.as_deref());
    (texts, ok)
}

/// Where a crate's source is, for the list: the pinned git source for a git dependency,
/// else its repository, else crates.io.
fn source_url(p: &Pkg) -> String {
    if let Some(git) = p.source.strip_prefix("git+") {
        let (url, sha) = git.split_once('#').unwrap_or((git, ""));
        let url = url.split_once('?').map_or(url, |(u, _)| u);
        return if sha.is_empty() {
            url.to_string()
        } else {
            format!("{url} at commit {sha}")
        };
    }
    if p.repository.is_empty() {
        format!("https://crates.io/crates/{}", p.name)
    } else {
        p.repository.clone()
    }
}

/// The standard texts for an SPDX expression, when the crate ships none: one licence
/// of an `OR` choice, every licence of an `AND`. `None` when a needed one isn't known.
fn standard_texts(expr: &str) -> Option<Vec<&'static str>> {
    let norm = expr.replace(['(', ')'], " ").replace('/', " OR ");
    let ids_of = |part: &str| -> Vec<String> {
        part.split_whitespace()
            .filter(|t| *t != "OR" && *t != "AND" && *t != "WITH")
            .map(str::to_string)
            .collect()
    };
    let text = |id: &str| STANDARD_TEXTS.iter().find(|(k, _)| *k == id).map(|t| t.0);
    let mut out = Vec::new();
    // Each AND term needs a text; within a term, any of its OR choices will do.
    for term in norm.split(" AND ") {
        let choice = ids_of(term).iter().find_map(|id| text(id))?;
        out.push(choice);
    }
    (!out.is_empty()).then_some(out)
}

fn s(v: &Value, k: &str) -> String {
    v.get(k)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// The packages the shipped binaries link, for `target`, by package id; and the
/// workspace members among them.
fn shipped_packages(
    root: &Path,
    target: &str,
    gui: bool,
) -> Result<(BTreeMap<String, Pkg>, BTreeSet<String>)> {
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
    let shipped_members: BTreeSet<String> = seen
        .iter()
        .filter(|id| members.contains(*id))
        .filter_map(|id| packages.get(id).map(|p| s(p, "name")))
        .collect();
    let out = seen
        .iter()
        .filter(|id| !members.contains(*id))
        .filter_map(|id| packages.get(id).map(|p| (id.clone(), p)))
        .map(|(id, p)| {
            let pkg = Pkg {
                name: s(p, "name"),
                version: s(p, "version"),
                license: s(p, "license"),
                repository: s(p, "repository"),
                source: s(p, "source"),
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
            };
            (id, pkg)
        })
        .collect();
    Ok((out, shipped_members))
}

/// The notices file for the programs built for `targets` (both halves of a universal
/// macOS build: the union of what each links). `soundfont` names the bundled SoundFont.
pub fn third_party_notices(
    root: &Path,
    targets: &[&str],
    gui: bool,
    soundfont: Option<&str>,
) -> Result<String> {
    let mut by_id: BTreeMap<String, Pkg> = BTreeMap::new();
    let mut members = BTreeSet::new();
    for t in targets {
        let (pkgs, m) = shipped_packages(root, t, gui)?;
        by_id.extend(pkgs);
        members.extend(m);
    }
    let mut pkgs: Vec<Pkg> = by_id.into_values().collect();
    pkgs.sort_by(|a, b| (&a.name, &a.version).cmp(&(&b.name, &b.version)));
    let mut out = String::new();
    out += "THIRD-PARTY NOTICES for 3dmm-rs\n\
            ================================\n\n\
            3dmm-rs itself is under the MIT License (LICENSE). The programs include the\n\
            open-source crates (libraries) listed below, each under its own licence. Where a\n\
            crate offers a choice (\"A OR B\"), 3dmm-rs uses it under the permissive option.\n\
            Each crate's source is available from crates.io (https://crates.io/crates/NAME)\n\
            or the source listed; for MPL-2.0 crates this is where their source code is\n\
            available, as that licence requires. The licence texts follow the list, each\n\
            printed once, verbatim, with the crates it comes from; then the licences of the\n\
            fonts and pictures built into the programs.\n\n";
    if let Some(sf) = soundfont {
        out += &format!(
            "The SoundFont {sf} (GeneralUser GS by S. Christian Collins,\n\
             https://www.schristiancollins.com/generaluser) is not part of the programs; its\n\
             licence is next to it, in the soundfonts folder.\n\n"
        );
    }
    out += &format!("{} crates:\n\n", pkgs.len());
    // Texts grouped: text -> crates.
    let mut texts: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut standard: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    let mut missing = Vec::new();
    for p in &pkgs {
        let id = format!("{} {}", p.name, p.version);
        let lic = if p.license.is_empty() {
            "see its licence text".to_string()
        } else {
            p.license.clone()
        };
        out += &format!("  {id:<40} {lic}  ({})\n", source_url(p));
        let (found, has_licence) = license_texts(p);
        for (_, t) in found {
            texts.entry(t).or_default().push(id.clone());
        }
        if has_licence {
            continue;
        }
        // No licence file (perhaps only a NOTICE or AUTHORS): the standard text too.
        match standard_texts(&p.license) {
            Some(ids) => {
                let who = if p.authors.is_empty() {
                    format!("the {} authors", p.name)
                } else {
                    p.authors.clone()
                };
                for spdx in ids {
                    standard
                        .entry(spdx)
                        .or_default()
                        .push(format!("{id} (copyright {who})"));
                }
            }
            None => missing.push(format!("{id} ({lic})")),
        }
    }
    if !missing.is_empty() {
        return Err(format!(
            "no licence text found for: {} (add the text to xtask/licenses/)",
            missing.join(", ")
        ));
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
    for (spdx, users) in &standard {
        let text = STANDARD_TEXTS.iter().find(|t| t.0 == *spdx).unwrap().1;
        out += "\n----------------------------------------------------------------------\n";
        out += &format!(
            "These crates ship no licence file; their metadata names {spdx}, whose standard\n\
             text follows. Their copyright holders (for MIT, in place of the placeholder):\n"
        );
        for u in users {
            out += &format!("  {u}\n");
        }
        out.push('\n');
        out += text.trim_end();
        out.push('\n');
    }
    out += "\n\nFONTS AND PICTURES\n==================\n";
    let mut assets = 0;
    for (krate, files, what) in ASSET_NOTICES {
        let base = if members.contains(krate) {
            Some(root.to_path_buf())
        } else {
            pkgs.iter()
                .find(|p| p.name == krate)
                .map(|p| workspace_root_of(&p.dir).unwrap_or_else(|| p.dir.clone()))
        };
        let Some(base) = base else { continue };
        for f in files {
            let path = base.join(f);
            let text = std::fs::read_to_string(&path)
                .map_err(|e| format!("{} (licence of {krate}'s assets): {e}", path.display()))?;
            out += "\n----------------------------------------------------------------------\n";
            out += &format!("{what} ({f}):\n\n");
            out += text.replace("\r\n", "\n").trim_end();
            out.push('\n');
            assets += 1;
        }
    }
    if gui && assets == 0 {
        return Err("no font licences found for the GUI apps".into());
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

    #[test]
    fn standard_texts_follow_the_expression() {
        assert_eq!(standard_texts("MIT"), Some(vec!["MIT"]));
        assert_eq!(standard_texts("MIT OR Apache-2.0"), Some(vec!["MIT"]));
        assert_eq!(standard_texts("Apache-2.0/MIT"), Some(vec!["Apache-2.0"]));
        assert_eq!(
            standard_texts("Zlib OR Apache-2.0"),
            Some(vec!["Apache-2.0"])
        );
        assert_eq!(
            standard_texts("(MIT OR Apache-2.0) AND Apache-2.0"),
            Some(vec!["MIT", "Apache-2.0"])
        );
        assert_eq!(standard_texts("MIT AND Unicode-3.0"), None);
        assert_eq!(standard_texts("MPL-2.0"), Some(vec!["MPL-2.0"]));
        assert_eq!(standard_texts("Zlib"), None);
        assert_eq!(standard_texts(""), None);
    }

    #[test]
    fn git_sources_name_the_pinned_commit() {
        let p = Pkg {
            name: "rune".into(),
            version: "0.0.1".into(),
            license: String::new(),
            repository: String::new(),
            source: "git+https://github.com/anomalyco/rune?rev=79a187d#79a187d0e481".into(),
            authors: String::new(),
            dir: PathBuf::new(),
            license_file: None,
        };
        assert_eq!(
            source_url(&p),
            "https://github.com/anomalyco/rune at commit 79a187d0e481"
        );
    }

    #[test]
    fn a_crate_without_a_licence_file_takes_its_workspace_root_s() {
        let d = std::env::temp_dir().join("xtask-notices-ws");
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("crates/inner")).unwrap();
        std::fs::write(d.join("Cargo.toml"), "[workspace]\nmembers = []\n").unwrap();
        std::fs::write(
            d.join("LICENSE"),
            "MIT License\n\nCopyright (c) 2026 Anomaly\n",
        )
        .unwrap();
        std::fs::write(d.join("crates/inner/Cargo.toml"), "[package]\n").unwrap();
        let p = Pkg {
            name: "inner".into(),
            version: "0.0.1".into(),
            license: "MIT".into(),
            repository: String::new(),
            source: String::new(),
            authors: String::new(),
            dir: d.join("crates/inner"),
            license_file: None,
        };
        let (t, ok) = license_texts(&p);
        assert!(ok);
        assert_eq!(t.len(), 1);
        assert!(t[0].1.contains("Copyright (c) 2026 Anomaly"));
        // A NOTICE alone in the crate is kept, but the root's licence is still taken.
        std::fs::write(d.join("crates/inner/NOTICE"), "Some notice\n").unwrap();
        let (t, ok) = license_texts(&p);
        assert!(ok);
        assert_eq!(t.len(), 2);
        // With only AUTHORS anywhere, there is no licence: the standard text is needed.
        std::fs::remove_file(d.join("LICENSE")).unwrap();
        std::fs::write(d.join("AUTHORS"), "Someone\n").unwrap();
        let (t, ok) = license_texts(&p);
        assert!(!ok);
        assert_eq!(t.len(), 2);
        assert!(!is_licence_proper("NOTICE") && !is_licence_proper("COPYRIGHT"));
        assert!(is_licence_proper("LICENSE-MIT") && is_licence_proper("copying.txt"));
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Every target a release is built for finds a licence text for every crate (a crate
    /// only Windows links once failed the Windows zips alone).
    #[test]
    fn every_release_target_has_its_licences() {
        let root = crate::workspace_root();
        let release = std::fs::read_to_string(root.join(".github/workflows/release.yml")).unwrap();
        let targets: BTreeSet<&str> = release
            .lines()
            .filter_map(|l| l.split_once("targets: ").map(|t| t.1))
            .flat_map(|t| t.trim_end_matches('}').split_whitespace())
            .collect();
        assert!(targets.len() >= 7, "{targets:?}");
        for t in targets {
            third_party_notices(&root, &[t], true, None).unwrap_or_else(|e| panic!("{t}: {e}"));
        }
    }

    /// The real thing, for this machine's target: Rune's licence (from its checkout's
    /// root) and the fonts' are there, and nothing points Rune at crates.io.
    #[test]
    fn the_notices_have_rune_and_the_fonts() {
        let root = crate::workspace_root();
        let host = crate::host_triple().unwrap();
        let n = third_party_notices(&root, &[&host], true, None).unwrap();
        assert!(n.contains("Copyright (c) 2026 Anomaly"), "Rune's licence");
        assert!(!n.contains("https://crates.io/crates/rune)"));
        assert!(n.contains("github.com/anomalyco/rune at commit"));
        assert!(n.contains("SIL OPEN FONT LICENSE") || n.contains("SIL Open Font License"));
        assert!(n.contains("Inter"));
    }
}
