//! Arbitrary bytes as a `.3mm` movie: decode, load against a library without content
//! (one empty in-memory 3D Movie Maker product), play a bounded number of frames with
//! posing on, and render the first few.
//!
//! Seed with sample movies and `-max_len=1048576`; they are 20-200 KB.
#![no_main]
use std::sync::{Arc, OnceLock};

use libfuzzer_sys::fuzz_target;
use mm_chunky::ChunkyFile;
use mm_content::{Library, MemorySource, SID_3DMM};
use mm_movie::render::{FrameRenderer, RenderSettings};
use mm_movie::{Movie, MovieFile, Player, PlayerOptions};

fn library() -> &'static Library {
    static LIB: OnceLock<Library> = OnceLock::new();
    LIB.get_or_init(|| {
        let mut lib = Library::new();
        lib.add_product(SID_3DMM, "3D Movie Maker", MemorySource::new("empty"))
            .expect("empty product");
        lib
    })
}

fuzz_target!(|data: &[u8]| {
    let Ok(f) = ChunkyFile::from_bytes(data.to_vec()) else {
        return;
    };
    let _ = MovieFile::parse(&f);
    let Ok(m) = Movie::load(library(), Arc::new(f)) else {
        return;
    };
    let m = Arc::new(m);
    let opts = PlayerOptions {
        pose: true,
        click_pause_ms: 10.0,
        ..Default::default()
    };
    let mut r = FrameRenderer::new(m.clone(), RenderSettings::default()).ok();
    // Bounded: corrupt frame numbers can make scenes very long.
    for (i, fs) in Player::new(m.clone(), opts.clone()).take(300).enumerate() {
        assert!(fs.time_ms.is_finite() && fs.hold_ms.is_finite());
        if i < 3
            && let Some(r) = r.as_mut()
        {
            let _ = r.render(&fs);
        }
    }
    // Seeking to each scene's start and past its end.
    let mut p = Player::new(m.clone(), opts);
    for s in 0..m.data.scenes.len().min(8) {
        let _ = p.seek(s, 0);
        let _ = p.seek(s, i32::MAX / 2);
    }
});
