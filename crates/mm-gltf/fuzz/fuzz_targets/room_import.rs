//! The room importer on arbitrary bytes (`.glb` or `.gltf` JSON, no external files), with
//! small budgets (no supersampling, at most three views' worth of rasterising, 1 M
//! texels of textures); whatever it accepts must write as a background that loads back,
//! every view decoding to a 544 × 306 picture and depth buffer. (Stored uncompressed: KCD2 under
//! ASan takes seconds per view, and the codec has fuzz targets of its own.)
#![no_main]
use libfuzzer_sys::fuzz_target;
use mm_bkgd::{Background, WriteOptions};
use mm_chunky::{ChunkyDoc, ChunkyFile};
use mm_core::{ChunkNumber, ChunkTag};
use mm_gltf::{RoomOptions, import_room};

fuzz_target!(|d: &[u8]| {
    let opts = RoomOptions {
        ss: 1,
        // Full-size textures under a small texel budget, so libFuzzer's malloc limit
        // sees what the budget lets through.
        max_texture: 1024,
        max_texels: 1 << 20,
        auto_cameras: Some(1),
        max_raster: 1_200_000,
        ..RoomOptions::default()
    };
    let Ok(room) = import_room(d, None, &opts) else {
        return;
    };
    assert_eq!(room.thumbnails.len(), room.background.views.len());
    let mut doc = ChunkyDoc::new(ChunkTag::new(b"CHMR"));
    room.background
        .write(
            &mut doc,
            ChunkNumber(0x1000),
            WriteOptions { compress: false },
        )
        .expect("an imported room writes");
    let file = ChunkyFile::from_bytes(doc.to_bytes().expect("bytes")).expect("parses");
    let b = Background::load(&file, ChunkNumber(0x1000)).expect("an imported room loads");
    assert_eq!(b.cameras.len(), room.background.views.len());
    for i in 0..b.cameras.len() {
        let v = b.view(&file, i).expect("a view decodes");
        assert_eq!(v.size(), (544, 306));
    }
});
