//! The glTF importer on arbitrary bytes (`.glb` or `.gltf` JSON, no external files);
//! whatever it accepts must write as a template that loads back.
#![no_main]
use libfuzzer_sys::fuzz_target;
use mm_chunky::{ChunkyDoc, ChunkyFile};
use mm_core::{ChunkNumber, ChunkTag};
use mm_gltf::{ImportOptions, import};
use mm_model::{ActorTemplate, WriteOptions};

fuzz_target!(|d: &[u8]| {
    let opts = ImportOptions {
        max_texture: 64,
        ..ImportOptions::default()
    };
    let Ok(imp) = import(d, None, &opts) else {
        return;
    };
    let mut doc = ChunkyDoc::new(ChunkTag::new(b"CHMR"));
    imp.template
        .write(
            &mut doc,
            ChunkNumber(0x1000),
            WriteOptions { compress: false },
        )
        .expect("an imported template writes");
    let file = ChunkyFile::from_bytes(doc.to_bytes().expect("bytes")).expect("parses");
    let t = ActorTemplate::load(&file, 0x1000).expect("an imported template loads");
    for a in 0..t.actions.len() {
        let _ = t.pose(a, 0).expect("poses");
    }
});
