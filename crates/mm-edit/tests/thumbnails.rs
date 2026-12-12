//! Scene thumbnails drawn like retail's (feature `render`). Needs `MM_CONTENT_DIR` and,
//! for the comparison with stored thumbnails, `MM_MOVIES_DIR`.
#![cfg(feature = "render")]

mod common;

use std::sync::Arc;

use mm_chunky::ChunkyFile;
use mm_core::Tag;
use mm_edit::thumb::{
    THUM_SIZE, THUMB_TRANSPARENT, ThumbnailRenderer, encode_thumbnail, redraw_thumbnails, reduce,
};
use mm_edit::{BackgroundInfo, MovieDoc, SaveOptions, Thumb};
use mm_image::Mbmp;
use mm_movie::file::tags;
use mm_movie::{Movie, MovieFile};

fn library() -> Option<mm_content::Library> {
    let Some(dir) = common::env_dir("MM_CONTENT_DIR") else {
        eprintln!("MM_CONTENT_DIR not set (absolute); skipping");
        return None;
    };
    Some(mm_content::Library::open_dir(dir).unwrap())
}

/// Our drawing of each sample scene's first frame against the thumbnail retail stored.
/// Where we draw the frame exactly as BRender did, the `MBMP` is byte for byte retail's
/// (same sampling, colour matching and encoding); the rest differ where our renderer
/// or text drawing differs, or where the stored thumbnail is older than the scene.
#[test]
fn drawn_thumbnails_match_retail() {
    let (Some(samples), Some(lib)) = (common::samples(), library()) else {
        return;
    };
    let (mut same_px, mut px, mut same_scenes, mut scenes) = (0usize, 0usize, 0, 0);
    for (name, bytes) in &samples {
        let movie = Arc::new(Movie::load_bytes(&lib, bytes.clone()).unwrap());
        let mut r = ThumbnailRenderer::new(movie.clone()).unwrap();
        for (i, s) in movie.data.scenes.iter().enumerate() {
            let Some(th) = s.thumbnail else { continue };
            let stored_bytes = movie.file.data_of(th.tag, th.number).unwrap().into_owned();
            let stored = Mbmp::parse(&stored_bytes).unwrap().to_image();
            let Ok(stage) = r.stage(i) else { continue };
            let mine = reduce(&stage);
            assert_eq!((mine.width, mine.height), THUM_SIZE);
            let n = (0..THUM_SIZE.1)
                .flat_map(|y| (0..THUM_SIZE.0).map(move |x| (x, y)))
                .filter(|&(x, y)| stored.get(x, y) == mine.get(x, y))
                .count();
            scenes += 1;
            same_px += n;
            px += mine.pixels.len();
            if n == mine.pixels.len() {
                same_scenes += 1;
                let ours = encode_thumbnail(&mine).unwrap();
                assert!(
                    ours == stored_bytes,
                    "{name} scene {i}: same pixels, other MBMP"
                );
            }
        }
    }
    eprintln!(
        "{scenes} thumbnails: {same_scenes} identical, {:.1}% of pixels identical",
        same_px as f64 * 100.0 / px.max(1) as f64
    );
    if scenes > 0 {
        // all 24 samples: 13 of 132 identical, 71.5% of the pixels; the CD's 16: 13 of
        // 126, 70.2%; McZee's Cut's 6: 7 of 59, 69.0%
        assert!(
            same_scenes * 20 >= scenes,
            "{same_scenes} identical thumbnails"
        );
        assert!(same_px * 100 >= px * 65, "{same_px} of {px} pixels");
    }
}

#[test]
fn saving_draws_thumbnails_of_changed_scenes() {
    let Some(lib) = library() else { return };
    let bkgd = |cno: u32| BackgroundInfo::from_library(&lib, Tag::new(2, tags::BKGD, cno));
    let (Ok(a), Ok(b)) = (bkgd(0), bkgd(6)) else {
        eprintln!("backgrounds 0 and 6 not in the content; skipping");
        return;
    };
    let mut doc = MovieDoc::new("Thumbs").unwrap();
    doc.add_scene(0, &a).unwrap();
    doc.add_scene(1, &b).unwrap();
    doc.change_camera(1, 1, 1).unwrap();
    let (drawn, warnings) = redraw_thumbnails(&doc, &lib).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    let saved = drawn.to_bytes(&SaveOptions::default()).unwrap();
    let f = ChunkyFile::from_bytes(saved.clone()).unwrap();
    let m = MovieFile::parse(&f).unwrap();
    for s in &m.scenes {
        let th = s.thumbnail.expect("a thumbnail");
        let mbmp = Mbmp::parse(&f.data_of(th.tag, th.number).unwrap()).unwrap();
        assert_eq!((mbmp.width(), mbmp.height()), THUM_SIZE);
        // retail's MBMP: not a mask; index 250 is transparent
        assert!(!mbmp.is_mask());
        let img = mbmp.to_image();
        assert!(
            (0..img.pixels.len()).all(|i| !img.is_opaque(i) || img.pixels[i] != THUMB_TRANSPARENT)
        );
    }
    // the scenes differ, and so do their thumbnails
    let t = |i: usize| {
        let th = m.scenes[i].thumbnail.unwrap();
        f.data_of(th.tag, th.number).unwrap().into_owned()
    };
    assert_ne!(t(0), t(1));
    // a saved scene that is not changed again keeps its thumbnail
    let mut again = MovieDoc::open(saved.clone()).unwrap();
    again.set_title("Renamed");
    let (same, _) = redraw_thumbnails(&again, &lib).unwrap();
    let opts = SaveOptions::default();
    assert!(same.to_bytes(&opts).unwrap() == again.to_bytes(&opts).unwrap());
}

/// A scene whose content can't be fully resolved keeps its thumbnail, with a warning.
#[test]
fn unresolved_content_keeps_the_thumbnail() {
    let Some(lib) = library() else { return };
    let gone = BackgroundInfo {
        tag: Tag::new(2, tags::BKGD, 0x7fff_0000),
        name: "Gone".into(),
        cameras: 1,
        sound: None,
        products: Vec::new(),
    };
    let mut doc = MovieDoc::new("Missing").unwrap();
    doc.add_scene(0, &gone).unwrap();
    let old = Thumb::Fresh(mm_edit::blank_thumbnail().unwrap());
    doc.set_thumbnail(0, old.clone()).unwrap();
    let (drawn, warnings) = redraw_thumbnails(&doc, &lib).unwrap();
    assert_eq!(drawn.scene(0).unwrap().thumbnail, old);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(
        warnings[0].starts_with("scene 0: thumbnail not redrawn: content missing"),
        "{warnings:?}"
    );
}
