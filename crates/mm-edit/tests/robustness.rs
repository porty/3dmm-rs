//! Malformed movies: opening, decoding scenes, rewriting and diffing never panic.

mod common;

use std::sync::OnceLock;

use mm_chunky::ChunkyFile;
use mm_edit::{MovieDoc, SaveOptions, semantic_diff};
use proptest::prelude::*;

fn synthetic() -> &'static [u8] {
    static S: OnceLock<Vec<u8>> = OnceLock::new();
    S.get_or_init(common::synthetic)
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
    let _ = doc.validate();
    let Ok(out) = doc.to_bytes(&SaveOptions::default()) else {
        return;
    };
    // What we write is a chunky file we can read again.
    let saved = ChunkyFile::from_bytes(out.clone()).expect("a save that parses");
    if let Ok(orig) = ChunkyFile::from_bytes(b.to_vec()) {
        let _ = semantic_diff(&orig, &saved);
    }
    if let Ok(mut again) = MovieDoc::open(out) {
        for i in 0..again.scene_count() {
            let _ = again.mark_scene_dirty(i);
        }
        let _ = again.to_bytes(&SaveOptions {
            purge_unused_sounds: true,
        });
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    #[test]
    fn random_bytes(b in proptest::collection::vec(any::<u8>(), 0..512)) {
        exercise(&b);
    }

    #[test]
    fn damaged_synthetic_movie(
        edits in proptest::collection::vec((any::<usize>(), any::<u8>()), 1..12),
        cut in proptest::option::of(any::<usize>()),
    ) {
        let mut b = synthetic().to_vec();
        for (i, v) in edits {
            let n = b.len();
            b[i % n] = v;
        }
        if let Some(c) = cut {
            b.truncate(c % (b.len() + 1));
        }
        exercise(&b);
    }
}

#[test]
fn synthetic_survives_every_single_byte_change() {
    let base = synthetic();
    for i in 0..base.len() {
        for v in [0x00, 0xFF, base[i] ^ 0x01] {
            let mut b = base.to_vec();
            b[i] = v;
            exercise(&b);
        }
    }
}

/// A v3DMM movie is refused with a reason, not opened without its expansions.
#[test]
fn vmm_movies_are_refused() {
    let v = mm_movie::vmm::Container::write(&[(b"3dmm", None)], synthetic()).unwrap();
    let e = MovieDoc::open(v).unwrap_err().to_string();
    assert!(e.contains("v3DMM"), "{e}");
}
