//! Arbitrary bytes as a chunky file: list and load every background, decode every
//! camera view and its images.
#![no_main]
use libfuzzer_sys::fuzz_target;
use mm_bkgd::Background;
use mm_chunky::ChunkyFile;
use mm_image::Palette;

fuzz_target!(|data: &[u8]| {
    let Ok(f) = ChunkyFile::from_bytes(data.to_vec()) else {
        return;
    };
    let _ = mm_bkgd::list(&f);
    let Ok(all) = Background::load_all(&f) else {
        return;
    };
    for b in all {
        let pal = b.screen_palette(&Palette::studio());
        for i in 0..b.cameras.len().min(8) {
            if let Ok(v) = b.view(&f, i) {
                let _ = v.size();
                let _ = v.indexed();
                let _ = v.rgba(&pal);
                let _ = v.depth_gray();
            }
        }
    }
});
