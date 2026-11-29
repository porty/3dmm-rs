//! Histogram of the WAVE formats in chunky files: `cargo run -p mm-audio --example survey -- FILES...`
use std::collections::BTreeMap;
fn main() {
    let mut hist: BTreeMap<String, (usize, f64)> = BTreeMap::new();
    for p in std::env::args().skip(1) {
        let Ok(f) = mm_chunky::ChunkyFile::open(&p) else {
            eprintln!("{p}: not chunky");
            continue;
        };
        for c in f.chunks_with_tag(mm_core::ChunkTag::new(b"WAVE")) {
            let Ok(d) = f.data(c) else { continue };
            let key = if d.len() < 12 || &d[..4] != b"RIFF" {
                "not RIFF".to_string()
            } else {
                // fmt
                let mut pos = 12;
                let mut k = String::from("no fmt");
                while pos + 8 <= d.len() {
                    let len = u32::from_le_bytes(d[pos + 4..pos + 8].try_into().unwrap()) as usize;
                    if &d[pos..pos + 4] == b"fmt " && pos + 24 <= d.len() {
                        let b = &d[pos + 8..];
                        let u16_ = |i: usize| u16::from_le_bytes([b[i], b[i + 1]]);
                        let rate = u32::from_le_bytes(b[4..8].try_into().unwrap());
                        k = format!(
                            "fmt {} ch {} rate {} align {} bits {} fmtlen {}",
                            u16_(0),
                            u16_(2),
                            rate,
                            u16_(12),
                            u16_(14),
                            len
                        );
                        if len > 16 && pos + 8 + 20 <= d.len() {
                            k += &format!(" cb {} spb {}", u16_(16), u16_(18));
                        }
                    }
                    pos += 8 + len + (len & 1);
                }
                k
            };
            let ms = mm_movie::sound::wave_info(&d).map(|x| x.1).unwrap_or(0.0);
            let e = hist.entry(key).or_default();
            e.0 += 1;
            e.1 += ms / 1000.0;
        }
        let n = f.chunks_with_tag(mm_core::ChunkTag::new(b"MIDS")).count();
        if n > 0 {
            let e = hist.entry("MIDS".into()).or_default();
            e.0 += n;
        }
    }
    for (k, (n, s)) in hist {
        println!("{n:5}  {s:8.1} s  {k}");
    }
}
