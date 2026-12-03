//! The FBX reader on arbitrary bytes (binary or ASCII, no external files), with small
//! budgets (arrays of at most 1 M elements, 64 MiB decoded in all), converted and
//! imported as an actor (textures at most 64 px); whatever it accepts must write as a
//! template that loads back and poses for every action.
#![no_main]
use libfuzzer_sys::fuzz_target;
use mm_chunky::{ChunkyDoc, ChunkyFile};
use mm_core::{ChunkNumber, ChunkTag};
use mm_gltf::fbx::{ConvertOptions, Limits, Named, convert};
use mm_gltf::{ImportOptions, import};
use mm_model::{ActorTemplate, WriteOptions};

fuzz_target!(|d: &[u8]| {
    let copts = ConvertOptions {
        limits: Limits {
            max_records: 1 << 18,
            max_depth: 64,
            max_array: 1 << 20,
            max_decoded: 64 << 20,
        },
        ..ConvertOptions::default()
    };
    let Ok(c) = convert(Named { name: "", data: d }, &[], None, &copts) else {
        return;
    };
    let opts = ImportOptions {
        max_texture: 64,
        ..ImportOptions::default()
    };
    let Ok(imp) = import(&c.glb, None, &opts) else {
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
