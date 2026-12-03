//! The retail CDs, when `MM_TEST_ISOS` lists their images (a `PATH`-style list); skipped
//! otherwise. Checks that the content directory and the sample movies are listed and that
//! a content file reads as a Kauai chunky file.

use std::fs::File;

use mm_iso::IsoImage;

#[test]
fn retail_discs() {
    let Some(list) = std::env::var_os("MM_TEST_ISOS") else {
        eprintln!("MM_TEST_ISOS not set; skipping");
        return;
    };
    for path in std::env::split_paths(&list) {
        let mut img = IsoImage::open(File::open(&path).unwrap()).unwrap();
        let content: Vec<String> = img
            .list("3DMOVIE")
            .filter(|e| e.name().to_ascii_uppercase().ends_with(".3CN"))
            .map(|e| e.name().to_string())
            .collect();
        assert!(content.iter().any(|n| n == "TMPLS.3CN"), "{content:?}");
        assert!(img.list("SAMPLES").count() >= 10, "{}", path.display());
        let tmpls = img.read_path("3DMOVIE/TMPLS.3CN").unwrap();
        assert_eq!(&tmpls[..4], b"CHN2", "{}", path.display());
        eprintln!(
            "{}: volume {:?}, {} entries, {} sample movies",
            path.display(),
            img.volume_id(),
            img.entries().len(),
            img.list("SAMPLES").count()
        );
    }
}
