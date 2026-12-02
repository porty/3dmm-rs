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

/// The subtree under `id` as `(path of (tag, chid), name, unpacked data)`, children in
/// (tag, chid) order.
fn subtree(f: &ChunkyFile, id: mm_chunky::ChunkId) -> Vec<(String, Option<String>, Vec<u8>)> {
    let mut out = Vec::new();
    let mut stack = vec![(id, id.tag.to_string())];
    while let Some((id, path)) = stack.pop() {
        let c = f.get_id(id).unwrap();
        out.push((path.clone(), c.name.clone(), f.data(c).unwrap().to_vec()));
        let mut kids: Vec<_> = f.children(id).map(|(k, chid)| (k.id, chid)).collect();
        kids.sort_by_key(|(k, chid)| (k.tag.0, chid.0));
        for (k, chid) in kids.into_iter().rev() {
            stack.push((k, format!("{path}/{}#{}", k.tag, chid.0)));
        }
    }
    out.sort();
    out
}

/// Every shipped background rebuilt from its decoded form — the `CAM` records from their
/// fields as floats, the lights from theirs, each picture re-encoded from its pixels, each
/// depth buffer from its words, the palette from its colours — and written by
/// `NewBackground::write` gives the same chunk graph and the same bytes in every chunk.
#[test]
fn backgrounds_rebuild_byte_for_byte() {
    use mm_bkgd::build::{self, NewBackground, NewView};
    use mm_image::{ColorTable, EncodeOptions, Mbmp, Zbmp};
    let files = files();
    let Some(path) = files.iter().find(|p| {
        p.file_name()
            .is_some_and(|n| n.eq_ignore_ascii_case("bkgds.3cn"))
    }) else {
        eprintln!("skipping: set MM_CONTENT_DIR to run");
        return;
    };
    let f = ChunkyFile::open(path).unwrap();
    let (mut nbk, mut nchunks) = (0, 0);
    for b in Background::load_all(&f).unwrap() {
        let stored = NewBackground::from_background(&f, &b).unwrap();
        let views = stored
            .views
            .iter()
            .map(|v| {
                let r = &v.camera;
                let m = r.matrix.m.map(|row| row.map(|x| x.to_f64()));
                let places: Vec<[f64; 3]> = r
                    .placement_points()
                    .map(|p| [p.x.to_f64(), p.y.to_f64(), p.z.to_f64()])
                    .collect();
                let fov = f64::from(r.fov.0) / 65536.0 * std::f64::consts::TAU;
                let camera =
                    CameraRecord::from_fields(m, r.hither.to_f64(), r.yon.to_f64(), fov, &places)
                        .unwrap();
                assert_eq!(
                    camera.to_bytes(),
                    r.to_bytes(),
                    "{}: CAM from fields",
                    b.name
                );
                let (rx, ry) = v.picture.reference_point();
                let picture = Mbmp::from_image(
                    &v.picture.to_image(),
                    EncodeOptions {
                        ref_x: rx,
                        ref_y: ry,
                        mask: false,
                        fill: v.picture.fill(),
                        order: v.picture.order(),
                    },
                )
                .unwrap();
                let mut depth = Zbmp::new(v.depth.width, v.depth.height).unwrap();
                depth.depth.copy_from_slice(&v.depth.depth);
                NewView {
                    camera,
                    picture,
                    depth,
                }
            })
            .collect();
        let lights = stored
            .lights
            .iter()
            .map(|l| {
                let m = l.matrix.m.map(|row| row.map(|x| x.to_f64()));
                build::light(m, l.light_type, l.intensity.to_f64()).unwrap()
            })
            .collect();
        // The colours as decoded: a few shipped entries have a stray `zero` byte (0x77 in
        // MY-Street's entry 190), which a table built from RGB alone would lose.
        let palette = stored.palette.as_ref().map(|p| {
            let mut t = ColorTable::from_rgb(&p.colors());
            t.entries.clone_from(&p.entries);
            t
        });
        let rebuilt = NewBackground {
            name: b.name.clone(),
            header: build::shipped_header(),
            sound: stored.sound,
            lights,
            lights_osk: build::OSK_WIN,
            palette,
            views,
        };
        let mut doc = mm_chunky::ChunkyDoc::new(mm_core::ChunkTag::new(b"CHMR"));
        let id = rebuilt
            .write(
                &mut doc,
                b.id.number,
                mm_bkgd::WriteOptions { compress: true },
            )
            .unwrap();
        let back = ChunkyFile::from_bytes(doc.to_bytes().unwrap()).unwrap();
        let (a, c) = (subtree(&f, b.id), subtree(&back, id));
        assert_eq!(a.len(), c.len(), "{}: chunk count", b.name);
        for (x, y) in a.iter().zip(&c) {
            assert_eq!((&x.0, &x.1), (&y.0, &y.1), "{}: graph", b.name);
            if x.2 != y.2 {
                let at = x.2.iter().zip(&y.2).position(|(p, q)| p != q);
                panic!(
                    "{}: {} differs ({} vs {} bytes, first at {at:?}: {:02x?} vs {:02x?})",
                    b.name,
                    x.0,
                    x.2.len(),
                    y.2.len(),
                    at.map(|i| &x.2[i..(i + 8).min(x.2.len())]),
                    at.map(|i| &y.2[i..(i + 8).min(y.2.len())]),
                );
            }
        }
        // And it loads back the same.
        let again = Background::load(&back, id.number).unwrap();
        assert_eq!(again.cameras.len(), b.cameras.len());
        nbk += 1;
        nchunks += a.len();
    }
    eprintln!("{nbk} backgrounds rebuilt, {nchunks} chunks byte for byte");
    assert_eq!(nbk, 12);
}

/// The depth formula the room importer writes (`Zbmp::depth_for`, `floor(32768·(A −
/// B/d))` with each view's own hither and yon) gives back every word of every shipped
/// `ZBMP` from the distance it stands for.
#[test]
fn shipped_depth_words_follow_the_formula() {
    let files = files();
    let Some(path) = files.iter().find(|p| {
        p.file_name()
            .is_some_and(|n| n.eq_ignore_ascii_case("bkgds.3cn"))
    }) else {
        eprintln!("skipping: set MM_CONTENT_DIR to run");
        return;
    };
    let f = ChunkyFile::open(path).unwrap();
    let (mut words, mut checked) = (std::collections::BTreeSet::new(), 0usize);
    for b in Background::load_all(&f).unwrap() {
        for (i, c) in b.cameras.iter().enumerate() {
            let (h, y) = (c.record.hither.to_f32(), c.record.yon.to_f32());
            let (a, bb) = mm_image::zbmp::depth_constants(h, y);
            let v = b.view(&f, i).unwrap();
            let mut seen = std::collections::BTreeSet::new();
            for &w in v
                .depth
                .depth
                .iter()
                .filter(|&&w| w != mm_image::Zbmp::EMPTY)
            {
                if !seen.insert(w) {
                    continue;
                }
                // The middle of the word's bucket, as a distance.
                let ndc = (f64::from(w) + 0.5) / 32768.0;
                let d = f64::from(bb) / (f64::from(a) - ndc);
                assert_eq!(
                    mm_image::Zbmp::depth_for(d as f32, h, y),
                    Some(w),
                    "{} cam {i}: word {w} (d = {d})",
                    b.name
                );
                checked += 1;
            }
            words.extend(seen);
        }
    }
    eprintln!(
        "{checked} (view, word) pairs, {} distinct words",
        words.len()
    );
}

/// Every shipped GLCR agrees on the shared range 10..=155: the studio palette except
/// index 12, which is (239, 239, 239) in all of them (`build::shipped_shared_colours`).
#[test]
fn shipped_palettes_share_indices_10_to_155() {
    let files = files();
    if files.is_empty() {
        eprintln!("skipping: set MM_CONTENT_DIR to run");
        return;
    }
    let want = mm_bkgd::build::shipped_shared_colours();
    let mut n = 0;
    for path in &files {
        let f = ChunkyFile::open(path).unwrap();
        for b in Background::load_all(&f).unwrap() {
            let p = b.palette.as_ref().expect("a GLCR");
            assert_eq!(b.header.index_base, 10);
            let got: Vec<[u8; 3]> = p.colors()[..146].to_vec();
            assert_eq!(got, want, "{}", b.name);
            n += 1;
        }
    }
    assert_eq!(n, 12);
}
