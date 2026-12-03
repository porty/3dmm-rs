//! Open arbitrary bytes as an ISO 9660 image and read every file: never a panic, every
//! listed path is a list of safe components, and every read stays within the image.
#![no_main]
use std::io::Cursor;

use libfuzzer_sys::fuzz_target;
use mm_iso::{IsoImage, Limits};

fuzz_target!(|data: &[u8]| {
    let limits = Limits {
        max_entries: 4096,
        max_file_bytes: 1 << 20,
        ..Limits::default()
    };
    let len = data.len() as u64;
    let Ok(mut img) = IsoImage::with_limits(Cursor::new(data), limits) else {
        return;
    };
    let entries = img.entries().to_vec();
    assert!(entries.len() <= 4096);
    for e in &entries {
        assert!(!e.path.is_empty() && !e.path.starts_with('/'));
        for part in e.path.split('/') {
            assert!(!part.is_empty() && part != "." && part != "..");
            assert!(!part.contains('\\') && !part.chars().any(char::is_control));
        }
        assert!(e.offset + u64::from(e.size) <= len);
        if !e.is_dir
            && let Ok(bytes) = img.read(e)
        {
            assert_eq!(bytes.len(), e.size as usize);
        }
    }
    let _ = img.find("3DMOVIE/TMPLS.3CN");
    let _ = img.list("SAMPLES").count();
});
