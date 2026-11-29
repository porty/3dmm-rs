//! Loads every background in the files of `MM_CONTENT_DIR` (skips when unset): records
//! round-trip byte-exactly, every camera view decodes, pictures match their depth buffers.

use std::path::PathBuf;

use mm_bkgd::{Background, BkgdHeader, CameraRecord, DefaultSound, Light, tags};
use mm_chunky::ChunkyFile;
use mm_image::Palette;

fn files() -> Vec<PathBuf> {
    let Some(dir) = std::env::var_os("MM_CONTENT_DIR") else {
        return Vec::new();
    };
    let mut out: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|rd| rd.flatten().map(|e| e.path()).collect())
        .unwrap_or_default();
    out.retain(|p| {
        std::fs::read(p)
            .map(|d| d.starts_with(b"CHN2"))
            .unwrap_or(false)
    });
    out.sort();
    out
}

#[test]
fn every_background_loads() {
    let files = files();
    if files.is_empty() {
        eprintln!("skipping: set MM_CONTENT_DIR to run");
        return;
    }
    let (mut nbk, mut ncam, mut nlight, mut ncam_records) = (0, 0, 0, 0);
    for path in &files {
        let f = ChunkyFile::open(path).unwrap();
        // every CAM record in the file, including any not reachable from a BKGD
        for c in f.chunks_with_tag(tags::CAM) {
            let d = f.data(c).unwrap();
            let r = CameraRecord::parse(&d).unwrap_or_else(|e| panic!("{}: {e}", c.id));
            assert_eq!(r.to_bytes(), &d[..]);
            ncam_records += 1;
        }
        for c in f.chunks_with_tag(tags::GLLT) {
            let d = f.data(c).unwrap();
            let (o, k, l) = Light::parse_gllt(&d).unwrap();
            assert_eq!(Light::write_gllt(o, k, &l).unwrap(), &d[..]);
        }
        for c in f.chunks_with_tag(tags::BDS) {
            let d = f.data(c).unwrap();
            assert_eq!(DefaultSound::parse(&d).unwrap().to_bytes(), &d[..]);
        }
        for b in Background::load_all(&f).unwrap() {
            nbk += 1;
            let d = f.data_of(b.id.tag, b.id.number).unwrap();
            assert_eq!(BkgdHeader::parse(&d).unwrap().to_bytes(), &d[..]);
            assert!(!b.cameras.is_empty(), "{}", b.name);
            nlight += b.lights.len();
            let pal = b.screen_palette(&Palette::studio());
            for i in 0..b.cameras.len() {
                let v = b
                    .view(&f, i)
                    .unwrap_or_else(|e| panic!("{} cam {i}: {e}", b.name));
                assert_eq!(
                    (v.picture.width(), v.picture.height()),
                    v.size(),
                    "{} cam {i}: picture and depth sizes differ",
                    b.name
                );
                let img = v.rgba(&pal);
                assert_eq!(img.rgba.len(), (img.width * img.height * 4) as usize);
                ncam += 1;
            }
            eprintln!(
                "{:>3} {:<28} cams {:>2} lights {} index base {} palette {} entries",
                b.id.number.0,
                b.name,
                b.cameras.len(),
                b.lights.len(),
                b.header.index_base,
                b.palette.as_ref().map_or(0, |p| p.entries.len())
            );
        }
    }
    eprintln!("{nbk} backgrounds, {ncam} views, {ncam_records} CAM records, {nlight} lights");
}
