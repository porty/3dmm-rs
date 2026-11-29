//! Everything we encode must decode to the input.
#![no_main]
use libfuzzer_sys::fuzz_target;
use mm_chunky::codec::{self, Format};

fuzz_target!(|data: &[u8]| {
    if data.is_empty() || data.len() > 1 << 16 {
        return;
    }
    for f in [Format::Kcdc, Format::Kcd2] {
        let s = codec::encode_with_chain_limit(f, data, Some(4096));
        assert_eq!(codec::decode(f, &s, data.len()).unwrap(), data);
    }
});
