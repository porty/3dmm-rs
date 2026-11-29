//! Round trips on every sample movie (`docs/editor-design.md` §8.2, §8.3). Needs
//! `MM_MOVIES_DIR` (searched recursively, duplicates by content skipped); the playback
//! comparison also needs `MM_CONTENT_DIR`. Skipped when unset.

mod common;

use std::collections::BTreeMap;
use std::sync::Arc;

use mm_chunky::{ChunkId, ChunkyFile};
use mm_core::ChunkTag;
use mm_edit::diff::playback_digests;
use mm_edit::{MovieDoc, SaveOptions, playback_diff, semantic_diff};
use mm_movie::Movie;
use mm_movie::file::tags;

fn file(b: &[u8]) -> ChunkyFile {
    ChunkyFile::from_bytes(b.to_vec()).unwrap()
}

/// Rewrite every scene.
fn rewrite_all(bytes: &[u8]) -> Vec<u8> {
    let mut doc = MovieDoc::open(bytes.to_vec()).unwrap();
    for i in 0..doc.scene_count() {
        doc.mark_scene_dirty(i).unwrap();
    }
    doc.to_bytes(&SaveOptions::default()).unwrap()
}

#[test]
fn untouched_saves_are_identical() {
    let Some(samples) = common::samples() else {
        return;
    };
    let mut reserialised = 0;
    for (name, bytes) in &samples {
        let mut doc = MovieDoc::open(bytes.clone()).unwrap();
        for i in 0..doc.scene_count() {
            doc.open_scene(i).unwrap(); // opening alone changes nothing
        }
        assert!(!doc.is_dirty());
        assert_eq!(
            doc.to_bytes(&SaveOptions::default()).unwrap(),
            *bytes,
            "{name}"
        );
        // For comparison: the chunk graph serialised again (ChunkyDoc keeps the heap and
        // index order) loses only meaningless bytes.
        let again = doc.chunks().to_bytes().unwrap();
        if again != *bytes {
            let (a, b) = (file(bytes), file(&again));
            for (x, y) in a.chunks().iter().zip(b.chunks()) {
                assert_eq!(
                    (x.id, &x.kids, &x.name, x.flags),
                    (y.id, &y.kids, &y.name, y.flags),
                    "{name}"
                );
                assert_eq!(
                    a.raw_data(x).unwrap(),
                    b.raw_data(y).unwrap(),
                    "{name} {}",
                    x.id
                );
            }
            let why = if common::canonical_layout(&a) {
                "padding garbage in the index"
            } else {
                "not in retail's layout (free map)"
            };
            eprintln!("{name}: re-serialised differs: {why}");
            reserialised += 1;
        }
    }
    eprintln!(
        "{} untouched saves byte-identical; {reserialised} would differ if re-serialised",
        samples.len()
    );
}

#[test]
fn forced_rewrite_is_the_same_movie() {
    let Some(samples) = common::samples() else {
        return;
    };
    for (name, bytes) in &samples {
        let doc = MovieDoc::open(bytes.clone()).unwrap();
        // 3DMMForever's textbox-acid.3mm has scenes without a THUM, which retail's
        // scene sorter needs: the rewrite gives them a blank one.
        let problems = doc.validate();
        assert!(
            problems.iter().all(|p| p.message == "no thumbnail (THUM)"),
            "{name}: {problems:?}"
        );
        let out = rewrite_all(bytes);
        let (a, b) = (file(bytes), file(&out));
        assert!(common::canonical_layout(&b), "{name}: layout");
        if doc.scene_count() > 0 {
            assert_eq!(b.header().creator, ChunkTag::new(b"SOC "), "{name}");
        }
        // Retail never packs: the packed thumbnails of rewritten scenes are stored
        // unpacked, which is the only reason a rewrite changes size.
        let packed = |f: &ChunkyFile| f.chunks().iter().filter(|c| c.flags.packed()).count();
        let unpacked_size =
            |f: &ChunkyFile| -> usize { f.chunks().iter().map(|c| f.data(c).unwrap().len()).sum() };
        assert_eq!(packed(&b), 0, "{name}");
        let mut diffs = semantic_diff(&a, &b).unwrap();
        let blank = problems.len();
        diffs.retain(|d| !(blank > 0 && d.to_string().contains("THUM")));
        assert!(
            diffs.is_empty(),
            "{name}: {:#?}",
            diffs.iter().map(|d| d.to_string()).collect::<Vec<_>>()
        );
        // Every scene has new chunks; reopened, it saves unchanged.
        let doc2 = MovieDoc::open(out.clone()).unwrap();
        assert!(doc2.validate().is_empty(), "{name}: {:?}", doc2.validate());
        assert_eq!(
            doc2.to_bytes(&SaveOptions::default()).unwrap(),
            out,
            "{name}"
        );
        // Saving the rewrite again rewrites it the same way, except for the numbers.
        let twice = rewrite_all(&out);
        assert!(
            semantic_diff(&b, &file(&twice)).unwrap().is_empty(),
            "{name}"
        );
        assert_eq!(a.chunks().len() + blank, b.chunks().len(), "{name}");
        eprintln!(
            "{name}: {} scenes rewritten, {} chunks, {} -> {} bytes, {} packed thumbnails, \
             data {} -> {} bytes unpacked",
            doc.scene_count(),
            b.chunks().len(),
            bytes.len(),
            out.len(),
            packed(&a),
            unpacked_size(&a),
            unpacked_size(&b)
        );
    }
}

#[test]
fn forced_rewrite_plays_identically() {
    let Some(content) = common::env_dir("MM_CONTENT_DIR") else {
        eprintln!("MM_CONTENT_DIR not set (absolute); skipping");
        return;
    };
    let Some(samples) = common::samples() else {
        return;
    };
    let lib = mm_content::Library::open_dir(content).unwrap();
    for (name, bytes) in &samples {
        let load = |b: &[u8]| Arc::new(Movie::load_bytes(&lib, b.to_vec()).unwrap());
        let (a, b) = (load(bytes), load(&rewrite_all(bytes)));
        let pictures = playback_digests(a.clone()).0.len();
        let diffs = playback_diff(a, b);
        assert!(diffs.is_empty(), "{name}: {diffs:?}");
        eprintln!("{name}: {pictures} pictures identical");
    }
}

/// The last scene a file's last save wrote: its `SCEN` was created last.
fn last_written_scene(f: &ChunkyFile, doc: &MovieDoc) -> Option<usize> {
    let order = common::index_data_order(f);
    let rank: BTreeMap<ChunkId, usize> = order.iter().enumerate().map(|(i, id)| (*id, i)).collect();
    (0..doc.scene_count()).max_by_key(|&i| {
        doc.scene_info(i)
            .ok()
            .and_then(|s| s.id)
            .and_then(|id| rank.get(&id).copied())
    })
}

/// How a rewrite compares with the stored file, chunk for chunk.
#[derive(Debug, Default, PartialEq, Eq)]
struct Layout {
    ids: bool,
    graph: bool,
    names: bool,
    index_order: bool,
    /// Chunks with the same size but different bytes (garbage the encoders zero).
    garbage: BTreeMap<String, usize>,
    /// Chunks of different sizes.
    resized: Vec<String>,
}

fn compare(a: &ChunkyFile, b: &ChunkyFile) -> Layout {
    let ids = |f: &ChunkyFile| f.chunks().iter().map(|c| c.id).collect::<Vec<_>>();
    let mut l = Layout {
        ids: ids(a) == ids(b),
        index_order: common::index_data_order(a) == common::index_data_order(b),
        ..Layout::default()
    };
    l.graph = l.ids
        && a.chunks()
            .iter()
            .zip(b.chunks())
            .all(|(x, y)| x.kids == y.kids);
    l.names = l.ids
        && a.chunks()
            .iter()
            .zip(b.chunks())
            .all(|(x, y)| x.name == y.name);
    if l.ids {
        for (x, y) in a.chunks().iter().zip(b.chunks()) {
            let (dx, dy) = (a.data(x).unwrap(), b.data(y).unwrap());
            if dx.len() != dy.len() {
                l.resized.push(x.id.to_string());
            } else if dx != dy {
                *l.garbage.entry(x.id.tag.to_string()).or_default() += 1;
            }
        }
    }
    l
}

/// The check against retail itself (§8.3 (c)): a file's last save rewrote (at least)
/// one scene, with retail's cno allocation. Rewriting that scene twice puts it back at
/// the lowest free numbers with the other copy present, which are the numbers retail
/// chose, and the creation order of the index's data area must come out the same.
#[test]
fn last_saved_scene_rewritten_twice_matches_retail() {
    let Some(samples) = common::samples() else {
        return;
    };
    let mut matched = 0;
    let mut retail = 0;
    for (name, bytes) in &samples {
        let a = file(bytes);
        if a.header().creator != ChunkTag::new(b"SOC ") || !common::canonical_layout(&a) {
            eprintln!(
                "{name}: not saved by retail ({}), skipped",
                a.header().creator
            );
            continue;
        }
        retail += 1;
        let mut doc = MovieDoc::open(bytes.clone()).unwrap();
        let Some(k) = last_written_scene(&a, &doc) else {
            continue;
        };
        for _ in 0..2 {
            doc.mark_scene_dirty(k).unwrap();
            doc.save(&SaveOptions::default()).unwrap();
        }
        let out = doc.to_bytes(&SaveOptions::default()).unwrap();
        let b = file(&out);
        assert!(semantic_diff(&a, &b).unwrap().is_empty(), "{name}");
        let l = compare(&a, &b);
        let ok = l.ids && l.graph && l.names && l.index_order && l.resized.is_empty();
        matched += usize::from(ok);
        eprintln!(
            "{name}: scene {k} of {}: {} {l:?}",
            doc.scene_count(),
            if ok { "matches retail" } else { "DIFFERS" }
        );
        if !ok {
            let ids = |f: &ChunkyFile| {
                common::index_data_order(f)
                    .iter()
                    .rev()
                    .take(40)
                    .map(|c| c.to_string())
                    .collect::<Vec<_>>()
            };
            eprintln!("  stored tail  {:?}\n  rewrite tail {:?}", ids(&a), ids(&b));
        }
    }
    eprintln!("{matched} of {retail} retail-saved samples match");
    assert_eq!(matched, retail);
}

#[test]
fn malformed_samples_never_panic() {
    let Some(samples) = common::samples() else {
        return;
    };
    // Flip bytes all over each sample; opening, rewriting and diffing must not panic.
    for (name, bytes) in samples.iter().take(6) {
        let mut seed = 0x9E37_79B9_7F4A_7C15u64 ^ bytes.len() as u64;
        for round in 0..40 {
            let mut b = bytes.clone();
            for _ in 0..(1 + round % 8) {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                let i = (seed % b.len() as u64) as usize;
                b[i] = (seed >> 32) as u8;
            }
            exercise(&b);
        }
        eprintln!("{name}: 40 mutations");
    }
    let _ = tags::MVIE;
}

fn exercise(b: &[u8]) {
    let Ok(mut doc) = MovieDoc::open(b.to_vec()) else {
        return;
    };
    let _ = doc.validate();
    for i in 0..doc.scene_count() {
        let _ = doc.scene_info(i);
        let _ = doc.mark_scene_dirty(i);
    }
    if let Ok(out) = doc.to_bytes(&SaveOptions::default())
        && let (Ok(x), Ok(y)) = (
            ChunkyFile::from_bytes(b.to_vec()),
            ChunkyFile::from_bytes(out),
        )
    {
        let _ = semantic_diff(&x, &y);
    }
}
