//! Arbitrary bytes as a `.3mm`: whatever decodes must survive encoding. Every structure is
//! rebuilt from its decoded form (`encode::rebuild_from_decoded`) and the result must
//! decode to the same `MovieFile` (warnings and unknown rich-text sprms aside); every
//! stored rich text must write back to the same stored form.
//!
//! Seed with the sample movies and `-max_len=1048576`.
#![no_main]
use libfuzzer_sys::fuzz_target;
use mm_chunky::ChunkyFile;
use mm_movie::MovieFile;
use mm_movie::encode::{self, Format, RichTextRecord};
use mm_movie::file::tags;

fuzz_target!(|data: &[u8]| {
    let Ok(f) = ChunkyFile::from_bytes(data.to_vec()) else {
        return;
    };
    let Ok(m) = MovieFile::parse(&f) else {
        return;
    };
    for c in f.chunks_with_tag(tags::TBOX) {
        for (k, _) in f.children(c.id) {
            if k.id.tag != tags::RTXT {
                continue;
            }
            if let Ok(rec) = RichTextRecord::load(&f, k.id)
                && let Ok(chunks) = rec.encode()
            {
                let back = RichTextRecord::parse(
                    &chunks.rtxt,
                    &chunks.text,
                    &chunks.glmp,
                    chunks.agpa.as_deref(),
                )
                .expect("encoded rich text parses");
                assert_eq!(back, rec, "stored rich text changed");
            }
        }
    }
    let Ok(doc) = encode::rebuild_from_decoded(&f, &m, Format::RETAIL) else {
        return;
    };
    let Ok(bytes) = doc.to_bytes() else {
        return;
    };
    let f2 = ChunkyFile::from_bytes(bytes).expect("rebuilt movie parses");
    let m2 = MovieFile::parse(&f2).expect("rebuilt movie decodes");
    assert_eq!(
        normalise(m2),
        normalise(m),
        "rebuilt movie decodes differently"
    );
});

/// Warnings, and rich-text sprms the decoder does not understand (the canonical form has
/// no values for them), are not expected to survive.
fn normalise(mut m: MovieFile) -> MovieFile {
    m.warnings.clear();
    for s in &mut m.scenes {
        for t in &mut s.text_boxes {
            t.text.unknown_sprms.clear();
        }
    }
    m
}
