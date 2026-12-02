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

/// A [`mm_model::Body`] posed for its first cel matches the stateless (fresh body)
/// `pose_with`, and playing every action through one persistent body works. Also counts
/// how often a `chidNil` part keeps a model from an earlier cel (what `pose_with` cannot
/// show).
#[test]
fn persistent_body_matches_fresh_pose_and_plays_every_cel() {
    let files = content_files();
    if files.is_empty() {
        return;
    }
    let (mut templates, mut kept) = (0usize, 0usize);
    for path in &files {
        let f = ChunkyFile::open(path).expect("open");
        for c in f.chunks().iter().filter(|c| c.id.tag == tag(b"TMPL")) {
            let Ok(t) = ActorTemplate::load(&f, c.id.number) else {
                continue;
            };
            templates += 1;
            let mut scratch = mm_model::template::PoseScratch::default();
            let mut out = Vec::new();
            let mut played: mm_model::Body = mm_model::Body::new(&t).unwrap();
            for a in 0..t.actions.len() {
                for cel in 0..t.actions[a].cels.len() as i64 {
                    let mut fresh: mm_model::Body = mm_model::Body::new(&t).unwrap();
                    fresh.set_action_cel(&t, a, cel).unwrap();
                    t.pose_into(
                        a,
                        cel,
                        &t.default_costume(),
                        &mm_model::Mat34::IDENTITY,
                        &mut scratch,
                        &mut out,
                    )
                    .unwrap();
                    let stateless = t
                        .pose_with(a, cel, &t.default_costume(), &mm_model::Mat34::IDENTITY)
                        .unwrap();
                    assert_eq!(out.len(), stateless.len());
                    let body: Vec<_> = fresh
                        .parts(&t)
                        .unwrap()
                        .filter(|p| !p.model_inherited)
                        .collect();
                    assert_eq!(body.len(), out.len(), "{} action {a} cel {cel}", t.name);
                    for (b, p) in body.iter().zip(&out) {
                        assert_eq!((b.part, b.model_chunk), (p.part, p.model_chunk));
                        assert_eq!(b.world, p.world);
                        assert_eq!(
                            b.material.custom().map(|m| m.cno),
                            p.material.map(|m| m.cno)
                        );
                    }
                    played.set_action_cel(&t, a, cel).unwrap();
                    for p in played.parts(&t).unwrap() {
                        let fresh_model = fresh.part_model(p.part);
                        if !p.model_inherited && fresh_model != Some(p.model_ref) {
                            kept += 1;
                        }
                    }
                }
            }
        }
    }
    eprintln!("{templates} templates; {kept} part-cels keep a model from an earlier cel");
    assert!(templates > 60);
}

/// Every model, material, cel, matrix, part and costume chunk below the shipped templates
/// re-encodes (`mm_model::write`) byte for byte (13,774 chunks).
#[test]
fn every_template_chunk_reencodes() {
    use mm_model::{MaterialRecord, write};
    let files = content_files();
    if files.is_empty() {
        return;
    }
    let (mut same, mut total) = (0usize, 0usize);
    for path in &files {
        let f = ChunkyFile::open(path).expect("open");
        for c in f.chunks() {
            let d = f.data(c).unwrap();
            let t = c.id.tag;
            let re = if t == tag(b"BMDL") {
                let m = Model::parse(&d).unwrap();
                let b = write::model(&m).unwrap();
                assert_eq!(Model::parse(&b).unwrap(), m, "{}", c.id);
                b
            } else if t == tag(b"GGCL") {
                let v = tmpl::parse_cels(&d).unwrap();
                let b = write::cels(&v).unwrap();
                assert_eq!(tmpl::parse_cels(&b).unwrap(), v, "{}", c.id);
                b
            } else if t == tag(b"GLXF") {
                let v = tmpl::parse_matrices(&d).unwrap();
                let b = write::matrices(&v).unwrap();
                assert_eq!(tmpl::parse_matrices(&b).unwrap(), v, "{}", c.id);
                b
            } else if t == tag(b"GLPI") || t == tag(b"GLBS") {
                let v = tmpl::parse_i16_list(&d, "GL").unwrap();
                let b = write::i16_list(&v).unwrap();
                assert_eq!(tmpl::parse_i16_list(&b, "GL").unwrap(), v, "{}", c.id);
                b
            } else if t == tag(b"GGCM") {
                let v = tmpl::parse_costume_lists(&d).unwrap();
                let b = write::costume_lists(&v).unwrap();
                assert_eq!(tmpl::parse_costume_lists(&b).unwrap(), v, "{}", c.id);
                b
            } else if t == tag(b"MTRL") {
                let v = MaterialRecord::parse(&d).unwrap();
                let b = write::material(&v);
                assert_eq!(MaterialRecord::parse(&b).unwrap(), v, "{}", c.id);
                b
            } else if t == tag(b"ACTN") {
                let v = tmpl::parse_action_header(&d).unwrap();
                write::action_header(v)
            } else {
                continue;
            };
            total += 1;
            same += usize::from(re == *d);
        }
    }
    eprintln!("{same} of {total} template chunks re-encode byte for byte");
    assert_eq!(same, total);
}
