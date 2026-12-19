//! Encode arbitrary 16-bit samples as MS ADPCM: never panics, the file has the size
//! the layout predicts, and it decodes to exactly the encoded samples.
#![no_main]
use libfuzzer_sys::fuzz_target;
use mm_audio::adpcm::{Layout, Rounding, wave};

fuzz_target!(|data: &[u8]| {
    let Some((&sel, rest)) = data.split_first() else {
        return;
    };
    let src: Vec<i16> = rest
        .chunks_exact(2)
        .map(|b| i16::from_le_bytes([b[0], b[1]]))
        .collect();
    let layout = Layout::mono(if sel & 1 == 0 { 11_025 } else { 22_050 });
    let r = if sel & 2 == 0 {
        Rounding::Nearest
    } else {
        Rounding::TowardZero
    };
    let w = wave(&src, layout, r).unwrap();
    assert_eq!(w.len() as u64, layout.file_len(src.len() as u64));
    let p = mm_audio::wave::decode(&w).unwrap();
    assert_eq!(
        p.samples.len() as u64,
        layout.encoded_samples(src.len() as u64)
    );
});
