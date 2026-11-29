//! Encode an arbitrary small image as an MBMP and check it decodes back to the same pixels.
#![no_main]
use libfuzzer_sys::fuzz_target;
use mm_image::{EncodeOptions, IndexedImage, Mbmp};

fuzz_target!(|data: &[u8]| {
    if data.len() < 2 {
        return;
    }
    let w = (data[0] as u32 % 64) + 1;
    let px: Vec<u8> = data[1..].iter().copied().take((w * 64) as usize).collect();
    let h = px.len() as u32 / w;
    let px = px[..(w * h) as usize].to_vec();
    let img = IndexedImage::from_pixels(w, h, px).unwrap().with_color_key(0);
    let m = Mbmp::from_image(&img, EncodeOptions::default()).unwrap();
    let p = Mbmp::parse(&m.to_bytes()).unwrap();
    let mut canvas = IndexedImage::transparent(w, h).unwrap();
    p.draw(&mut canvas, 0, 0);
    for y in 0..h {
        for x in 0..w {
            assert_eq!(canvas.get(x, y), img.get(x, y));
        }
    }
});
