//! Every BMDL/MTRL/TMPL/ACTN/TDF record parser on arbitrary bytes; models that parse
//! are turned into meshes.
#![no_main]
use libfuzzer_sys::fuzz_target;
use mm_model::{Mesh, Model, TextureTransform, mtrl, tdf, tmpl};

fuzz_target!(|d: &[u8]| {
    if let Ok(m) = Model::parse(d) {
        let _ = m.bounds();
        let _ = m.computed_bounds();
        let _ = m.face_normals();
        let mesh = Mesh::from_model(&m);
        let _ = (mesh.bounds(), m.prepare().bounds());
    }
    let _ = mm_model::MaterialRecord::parse(d);
    let _ = TextureTransform::parse(d);
    let _ = mtrl::parse_cmtl_header(d);
    let _ = tmpl::TemplateHeader::parse(d);
    let _ = tmpl::parse_action_header(d);
    let _ = tmpl::parse_cels(d);
    let _ = tmpl::parse_matrices(d);
    let _ = tmpl::parse_sound_tags(d);
    let _ = tmpl::parse_i16_list(d, "x");
    let _ = tmpl::parse_costume_lists(d);
    let _ = tdf::FontMetrics::parse(d);
});
