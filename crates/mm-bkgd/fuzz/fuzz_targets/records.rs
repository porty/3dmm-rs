//! BKGD, CAM, GLLT and BDS records from arbitrary bytes: whatever parses must write
//! back to the same bytes.
#![no_main]
use libfuzzer_sys::fuzz_target;
use mm_bkgd::{BkgdHeader, CameraRecord, DefaultSound, Light};

fuzz_target!(|d: &[u8]| {
    if let Ok(r) = BkgdHeader::parse(d) {
        assert_eq!(r.to_bytes(), d);
    }
    if let Ok(r) = CameraRecord::parse(d) {
        assert_eq!(r.to_bytes(), d);
        let _ = (r.position(), r.forward(), r.placement_points().count());
    }
    if let Ok((o, k, l)) = Light::parse_gllt(d) {
        assert_eq!(Light::write_gllt(o, k, &l).unwrap(), d);
        for x in &l {
            let _ = (x.kind(), x.view_space(), x.direction());
        }
    }
    if let Ok(r) = DefaultSound::parse(d) {
        assert_eq!(r.to_bytes(), d);
    }
});
