//! The crates share one `TAG` type (`mm_core::Tag`); the old per-crate names are aliases.

#[test]
fn tag_is_one_type() {
    let t = mm_core::Tag::new(2, mm_core::ChunkTag::new(b"TMPL"), 0x2010u32);
    let a: mm_content::Tag = t;
    let b: mm_model::Tag = a;
    let c: mm_bkgd::Tag = b;
    assert_eq!(c, t);
    assert_eq!(mm_content::SID_USE_CRF, mm_core::SID_USE_CRF);
}
