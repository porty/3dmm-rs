//! Decodes every image chunk (MBMP, MASK, TMAP, ZBMP, GLCR) in the original data and checks
//! byte-exact round trips. Reads the directories named by `MM_CONTENT_DIR` and
//! `MM_MOVIES_DIR`; skips when neither is set.

use std::collections::BTreeMap;
use std::path::PathBuf;

use mm_chunky::ChunkyFile;
use mm_image::{EncodeOptions, ImageChunk, Mbmp, decode_chunk, is_image_tag};

fn files() -> Vec<PathBuf> {
    let mut out = Vec::new();
    for var in ["MM_CONTENT_DIR", "MM_MOVIES_DIR"] {
        let Some(dir) = std::env::var_os(var) else {
            continue;
        };
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        out.extend(rd.flatten().map(|e| e.path()));
    }
    out.retain(|p| {
        std::fs::read(p)
            .map(|d| d.starts_with(b"CHN2"))
            .unwrap_or(false)
    });
    out.sort();
    out
}

#[test]
fn all_image_chunks_decode_and_roundtrip() {
    let files = files();
    if files.is_empty() {
        eprintln!("skipping: set MM_CONTENT_DIR / MM_MOVIES_DIR to run");
        return;
    }
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    let (mut reencoded_same, mut reencoded_total, mut masks) = (0usize, 0usize, 0usize);
    let mut index_use: BTreeMap<String, [u64; 256]> = BTreeMap::new();
    for path in &files {
        let f = ChunkyFile::open(path).unwrap();
        let fname = path.file_name().unwrap().to_string_lossy().to_lowercase();
        for c in f.chunks().iter().filter(|c| is_image_tag(c.id.tag)) {
            let data = f.data(c).unwrap();
            let what = format!("{} {}", path.display(), c.id);
            let dec = decode_chunk(c.id.tag, &data).unwrap_or_else(|e| panic!("{what}: {e}"));
            assert_eq!(dec.to_bytes().unwrap(), &data[..], "{what}: round trip");
            *counts.entry(c.id.tag.to_string()).or_default() += 1;
            match &dec {
                ImageChunk::Mbmp(m) => {
                    masks += m.is_mask() as usize;
                    let img = m.to_image();
                    let (rx, ry) = m.reference_point();
                    let re = Mbmp::from_image(
                        &img,
                        EncodeOptions {
                            ref_x: rx,
                            ref_y: ry,
                            mask: m.is_mask(),
                            fill: m.fill(),
                            order: m.order(),
                        },
                    )
                    .unwrap();
                    reencoded_total += 1;
                    if re.to_bytes() == data[..] {
                        reencoded_same += 1;
                    } else if std::env::var_os("MM_VERBOSE").is_some() {
                        eprintln!("re-encode differs: {what} rect {:?}", m.rect());
                    }
                    let h = img.histogram();
                    let e = index_use.entry(format!("MBMP {fname}")).or_insert([0; 256]);
                    for (a, b) in e.iter_mut().zip(h) {
                        *a += b;
                    }
                }
                ImageChunk::Tmap(t) => {
                    let img = t.to_image().unwrap_or_else(|e| panic!("{what}: {e}"));
                    assert!(t.trailing.is_empty(), "{what}: trailing bytes");
                    let h = img.histogram();
                    let e = index_use.entry(format!("TMAP {fname}")).or_insert([0; 256]);
                    for (a, b) in e.iter_mut().zip(h) {
                        *a += b;
                    }
                }
                ImageChunk::Zbmp(z) => {
                    assert_eq!(z.depth.len(), z.width as usize * z.height as usize);
                }
                ImageChunk::Palette(p) => assert!(!p.entries.is_empty()),
            }
        }
    }
    eprintln!("decoded and round-tripped: {counts:?}");
    eprintln!(
        "MBMP re-encoded bit-exactly from pixels: {reencoded_same}/{reencoded_total} ({masks} masks)"
    );
    for (k, h) in &index_use {
        let used: Vec<usize> = (0..256).filter(|&i| h[i] > 0).collect();
        let ranges = ranges(&used);
        eprintln!("indices used by {k}: {ranges}");
    }
    assert_eq!(
        reencoded_same, reencoded_total,
        "set MM_VERBOSE=1 to list differences"
    );
}

fn ranges(v: &[usize]) -> String {
    let mut out = Vec::new();
    let mut i = 0;
    while i < v.len() {
        let s = v[i];
        while i + 1 < v.len() && v[i + 1] == v[i] + 1 {
            i += 1;
        }
        out.push(if s == v[i] {
            format!("{s}")
        } else {
            format!("{s}-{}", v[i])
        });
        i += 1;
    }
    out.join(",")
}
