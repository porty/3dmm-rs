//! Parse arbitrary bytes as every kind of group, plus forests and strings.
#![no_main]
use libfuzzer_sys::fuzz_target;
use mm_chunky::forest;
use mm_chunky::group::{AnyGroup, GroupKind};

fuzz_target!(|data: &[u8]| {
    for k in GroupKind::ALL {
        if let Ok(g) = AnyGroup::parse(k, data) {
            let _ = format!("{g:?}");
        }
    }
    let _ = forest::parse_forest(data);
    let _ = mm_core::stn::decode_stn(data);
});
