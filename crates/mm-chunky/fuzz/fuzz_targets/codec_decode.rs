//! Decode arbitrary bytes with both codecs.
#![no_main]
use libfuzzer_sys::fuzz_target;
use mm_chunky::codec::{self, Format};

fuzz_target!(|data: &[u8]| {
    let _ = codec::decompress(data);
    if let Some((&n, rest)) = data.split_first() {
        for f in [Format::Kcdc, Format::Kcd2] {
            let _ = codec::decode(f, rest, n as usize * 37 + 1);
        }
    }
});
