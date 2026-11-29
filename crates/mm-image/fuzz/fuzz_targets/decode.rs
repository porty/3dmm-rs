//! Parse arbitrary bytes as every image chunk kind; whatever parses must re-serialize to the
//! same bytes and decode to pixels without panicking.
#![no_main]
use libfuzzer_sys::fuzz_target;
use mm_image::{ImageChunk, decode_chunk, tags};

fuzz_target!(|data: &[u8]| {
    for tag in [tags::MBMP, tags::TMAP, tags::ZBMP, tags::GLCR] {
        if let Ok(c) = decode_chunk(tag, data) {
            assert_eq!(c.to_bytes().unwrap(), data);
            match c {
                ImageChunk::Mbmp(m) => {
                    let img = m.to_image();
                    let _ = m.hit_test(0, 0);
                    assert_eq!(img.len(), (m.width() * m.height()) as usize);
                }
                ImageChunk::Tmap(t) => {
                    let _ = t.to_image();
                }
                ImageChunk::Zbmp(z) => {
                    let _ = z.to_gray(true);
                }
                ImageChunk::Palette(p) => {
                    let _ = p.to_palette();
                }
            }
        }
    }
});
