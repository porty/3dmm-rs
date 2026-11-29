//! Property tests: no panics on arbitrary input, and encode/decode round trips.

use mm_core::ByteOrder;
use mm_image::{EncodeOptions, IndexedImage, Mbmp, Tmap, Zbmp, decode_chunk, tags};
use proptest::prelude::*;

proptest! {
    #![proptest_config(ProptestConfig { cases: 2000, ..ProptestConfig::default() })]

    #[test]
    fn arbitrary_bytes_never_panic(data in proptest::collection::vec(any::<u8>(), 0..400)) {
        for tag in [tags::MBMP, tags::TMAP, tags::ZBMP, tags::GLCR] {
            if let Ok(c) = decode_chunk(tag, &data) {
                prop_assert_eq!(c.to_bytes().unwrap(), data.clone());
            }
        }
    }

    #[test]
    fn mutated_mbmp_never_panics(
        w in 1u32..40, h in 1u32..20, seed in any::<u64>(),
        flips in proptest::collection::vec((any::<usize>(), any::<u8>()), 1..8),
    ) {
        let img = noisy(w, h, seed);
        let mut b = Mbmp::from_image(&img, EncodeOptions::default()).unwrap().to_bytes();
        for (i, v) in flips {
            let n = b.len();
            b[i % n] = v;
        }
        if let Ok(m) = Mbmp::parse(&b) {
            let d = m.to_image();
            prop_assert_eq!(d.len(), (m.width() * m.height()) as usize);
        }
    }

    #[test]
    fn mbmp_encode_decode(w in 1u32..300, h in 1u32..12, seed in any::<u64>(),
                          rx in -50i32..50, ry in -50i32..50, mask in any::<bool>(), be in any::<bool>()) {
        let img = noisy(w, h, seed);
        let order = if be { ByteOrder::Big } else { ByteOrder::Little };
        let m = Mbmp::from_image(&img, EncodeOptions { ref_x: rx, ref_y: ry, mask, fill: 7, order }).unwrap();
        let p = Mbmp::parse(&m.to_bytes()).unwrap();
        prop_assert_eq!(&p, &m);
        let mut canvas = IndexedImage::transparent(w, h).unwrap();
        p.draw(&mut canvas, rx, ry);
        for y in 0..h {
            for x in 0..w {
                let want = img.get(x, y).map(|v| if mask { 7 } else { v });
                prop_assert_eq!(canvas.get(x, y), want);
            }
        }
    }

    #[test]
    fn tmap_zbmp_roundtrip(w in 0u16..50, h in 0u16..50, seed in any::<u64>()) {
        let img = noisy(w as u32, h as u32, seed);
        let t = Tmap::from_image(&IndexedImage { opaque: None, ..img }).unwrap();
        prop_assert_eq!(Tmap::parse(&t.to_bytes()).unwrap(), t);
        let mut z = Zbmp::new(w, h).unwrap();
        for (i, d) in z.depth.iter_mut().enumerate() {
            *d = (seed as usize).wrapping_mul(i + 1) as u16;
        }
        prop_assert_eq!(Zbmp::parse(&z.to_bytes().unwrap()).unwrap(), z);
    }
}

/// An image with long and short runs of transparency (index 0) and colour.
fn noisy(w: u32, h: u32, seed: u64) -> IndexedImage {
    let mut s = seed | 1;
    let mut px = Vec::with_capacity((w * h) as usize);
    let mut cur = 0u8;
    for _ in 0..w * h {
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        if s.is_multiple_of(37) {
            cur = if cur == 0 { (s >> 8) as u8 | 1 } else { 0 };
        }
        px.push(if cur == 0 {
            0
        } else {
            cur.wrapping_add((s >> 20) as u8 % 3) | 1
        });
    }
    IndexedImage::from_pixels(w, h, px)
        .unwrap()
        .with_color_key(0)
}
