//! Arbitrary bytes as a chunky file: load every chunk as a template (TMPL with its
//! BMDL, GLPI, GLBS, ACTN, GGCL, GLXF children), material and font; pose every action
//! and build a body.
#![no_main]
use libfuzzer_sys::fuzz_target;
use mm_chunky::ChunkyFile;
use mm_model::{ActorTemplate, Body, CustomMaterial, Mat34, Material, tdf};

fuzz_target!(|data: &[u8]| {
    let Ok(f) = ChunkyFile::from_bytes(data.to_vec()) else {
        return;
    };
    for c in f.chunks() {
        let n = c.id.number;
        let _ = Material::load(&f, n);
        let _ = CustomMaterial::load(&f, n);
        let _ = tdf::Font::load(&f, n);
        let Ok(tp) = ActorTemplate::load(&f, n) else {
            continue;
        };
        // Bounded: a corrupt template can claim very many actions.
        for a in 0..(tp.actions.len() + 1).min(16) {
            for cel in -1..3 {
                let _ = tp.pose(a, cel);
                let _ = tp.pose_with(a, cel, &tp.costume_variant(1), &Mat34::IDENTITY);
            }
        }
        let _ = tp.is_accessory_set(0);
        let _ = tp.default_costume();
        if let Ok(mut b) = Body::<mm_model::Tag>::new(&tp) {
            for a in 0..tp.actions.len().min(4) {
                for cel in 0..3 {
                    let _ = b.set_action_cel(&tp, a, cel);
                    if let Ok(parts) = b.parts_in_draw_order(&tp) {
                        let _ = parts.count();
                    }
                }
            }
        }
    }
});
