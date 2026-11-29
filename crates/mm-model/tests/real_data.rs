//! Decode every model-related chunk in the original content and pose every
//! cel of every action of every template. Reads `MM_CONTENT_DIR` (absolute
//! path to a directory of `.3cn` files); skipped when unset.

use std::collections::BTreeMap;
use std::path::PathBuf;

use mm_chunky::ChunkyFile;
use mm_core::ChunkTag;
use mm_model::{ActorTemplate, CustomMaterial, Material, Model, tdf, tmpl};

fn content_files() -> Vec<PathBuf> {
    let Some(dir) = std::env::var_os("MM_CONTENT_DIR") else {
        eprintln!("MM_CONTENT_DIR not set; skipping");
        return Vec::new();
    };
    let mut out: Vec<PathBuf> = std::fs::read_dir(&dir)
        .map(|rd| rd.flatten().map(|e| e.path()).collect())
        .unwrap_or_default();
    out.retain(|p| {
        p.extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("3cn") || e.eq_ignore_ascii_case("ms"))
    });
    out.sort();
    out
}

fn tag(s: &[u8; 4]) -> ChunkTag {
    ChunkTag::new(s)
}

#[test]
fn every_model_chunk_decodes_and_every_cel_poses() {
    let files = content_files();
    if files.is_empty() {
        return;
    }
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    let mut failures = Vec::new();
    let mut poses = 0usize;
    let mut cels_total = 0usize;
    let mut prepared = 0usize;
    let mut nonzero_pivot = 0usize;
    for path in &files {
        let f = ChunkyFile::open(path).expect("open");
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        for c in f.chunks() {
            let t = c.id.tag;
            let res: Result<&str, String> = (|| {
                let d = f.data(c).map_err(|e| e.to_string())?;
                let r = if t == tag(b"BMDL") {
                    let m = Model::parse(&d).map_err(|e| e.to_string())?;
                    if m.is_prepared() {
                        prepared += 1;
                    }
                    if m.pivot != [0; 3] {
                        nonzero_pivot += 1;
                    }
                    "BMDL"
                } else if t == tag(b"MTRL") {
                    Material::load(&f, c.id.number).map_err(|e| e.to_string())?;
                    "MTRL"
                } else if t == tag(b"CMTL") {
                    CustomMaterial::load(&f, c.id.number).map_err(|e| e.to_string())?;
                    "CMTL"
                } else if t == tag(b"TMPL") {
                    tmpl::TemplateHeader::parse(&d).map_err(|e| e.to_string())?;
                    "TMPL"
                } else if t == tag(b"ACTN") {
                    tmpl::parse_action_header(&d).map_err(|e| e.to_string())?;
                    "ACTN"
                } else if t == tag(b"GGCL") {
                    tmpl::parse_cels(&d).map_err(|e| e.to_string())?;
                    "GGCL"
                } else if t == tag(b"GLXF") {
                    tmpl::parse_matrices(&d).map_err(|e| e.to_string())?;
                    "GLXF"
                } else if t == tag(b"GLBS") {
                    tmpl::parse_i16_list(&d, "GLBS").map_err(|e| e.to_string())?;
                    "GLBS"
                } else if t == tag(b"GLPI") {
                    let p = tmpl::parse_i16_list(&d, "GLPI").map_err(|e| e.to_string())?;
                    mm_model::template::check_tree(&p)?;
                    "GLPI"
                } else if t == tag(b"GGCM") {
                    tmpl::parse_costume_lists(&d).map_err(|e| e.to_string())?;
                    "GGCM"
                } else if t == tag(b"GLMS") {
                    tmpl::parse_sound_tags(&d).map_err(|e| e.to_string())?;
                    "GLMS"
                } else if t == tag(b"TXXF") {
                    mm_model::TextureTransform::parse(&d).map_err(|e| e.to_string())?;
                    "TXXF"
                } else if t == tag(b"TDF ") {
                    tdf::Font::load(&f, c.id.number).map_err(|e| e.to_string())?;
                    "TDF"
                } else {
                    return Ok("");
                };
                Ok(r)
            })();
            match res {
                Ok("") => {}
                Ok(k) => *counts.entry(k).or_default() += 1,
                Err(e) => failures.push(format!("{name} {}: {e}", c.id)),
            }
        }

        // Templates: load and pose everything (TDT templates are skipped).
        for c in f.chunks_with_tag(tag(b"TMPL")) {
            let t = match ActorTemplate::load(&f, c.id.number) {
                Ok(t) => t,
                Err(mm_core::Error::Unsupported(_)) => {
                    *counts.entry("TMPL (3-D text)").or_default() += 1;
                    continue;
                }
                Err(e) => {
                    failures.push(format!("{name} {}: {e}", c.id));
                    continue;
                }
            };
            *counts.entry("ActorTemplate").or_default() += 1;
            for (ai, a) in t.actions.iter().enumerate() {
                for ci in 0..a.cels.len() {
                    cels_total += 1;
                    // Default costume and every costume variant.
                    let variants = t.costumes.iter().map(Vec::len).max().unwrap_or(1).max(1);
                    for v in 0..variants {
                        let costume = if v == 0 {
                            t.default_costume()
                        } else {
                            t.costume_variant(v)
                        };
                        match t.pose_with(ai, ci as i64, &costume, &mm_model::Mat34::IDENTITY) {
                            Ok(parts) => {
                                poses += 1;
                                for p in parts {
                                    assert!(
                                        mm_model::math::is_finite(&p.world),
                                        "{} non-finite",
                                        t.name
                                    );
                                }
                            }
                            Err(e) => failures.push(format!(
                                "{name} {} {:?} action {ai} cel {ci} costume {v}: {e}",
                                c.id, t.name
                            )),
                        }
                    }
                }
            }
        }
    }
    eprintln!("decoded: {counts:?}");
    eprintln!(
        "cels: {cels_total}, poses: {poses}, prepared models: {prepared}, non-zero pivots: {nonzero_pivot}"
    );
    for f in failures.iter().take(50) {
        eprintln!("FAIL {f}");
    }
    assert!(failures.is_empty(), "{} failures", failures.len());
}
