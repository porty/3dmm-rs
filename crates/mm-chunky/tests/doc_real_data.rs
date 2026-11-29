//! `ChunkyDoc` against original 3DMM movies (`MM_MOVIES_DIR`) and content (`MM_CONTENT_DIR`).
//! Skips when neither is set.

use std::path::PathBuf;

use mm_chunky::{ChunkData, ChunkId, ChunkyDoc, ChunkyFile, ChunkyWriter};
use mm_core::ChunkTag;

fn files(var: &str, ext: Option<&str>) -> Vec<PathBuf> {
    let Some(dir) = std::env::var_os(var) else {
        return Vec::new();
    };
    let mut out: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|rd| rd.flatten().map(|e| e.path()).collect())
        .unwrap_or_default();
    out.retain(|p| {
        ext.is_none_or(|x| p.extension().is_some_and(|e| e.eq_ignore_ascii_case(x)))
            && std::fs::read(p).is_ok_and(|d| d.starts_with(b"CHN2"))
    });
    out.sort();
    out
}

fn same_chunks(a: &ChunkyFile, b: &ChunkyFile) {
    assert_eq!(a.len(), b.len());
    for (x, y) in a.chunks().iter().zip(b.chunks()) {
        assert_eq!(x.id, y.id);
        assert_eq!(x.name, y.name, "{}", x.id);
        assert_eq!(x.flags, y.flags, "{}", x.id);
        assert_eq!(x.kids, y.kids, "{}", x.id);
        assert_eq!(x.ref_count, y.ref_count, "{}", x.id);
        assert_eq!(a.raw_data(x).unwrap(), b.raw_data(y).unwrap(), "{}", x.id);
    }
}

#[test]
fn movies_and_content_survive_load_save() {
    let mut all = files("MM_MOVIES_DIR", Some("3mm"));
    all.extend(files("MM_CONTENT_DIR", None));
    if all.is_empty() {
        eprintln!("skipping: set MM_MOVIES_DIR / MM_CONTENT_DIR to run");
        return;
    }
    for path in &all {
        let f = ChunkyFile::open(path).unwrap();
        let doc = ChunkyDoc::from_file(&f);
        assert_eq!(doc.len(), f.len(), "{}", path.display());
        let saved = doc.to_bytes().unwrap();
        // same bytes as the strict writer, and the same chunk graph as the original
        let strict = ChunkyWriter::from_file(&f).unwrap().finish().unwrap();
        assert!(
            saved == strict,
            "{}: doc and writer disagree",
            path.display()
        );
        let g = ChunkyFile::from_bytes(saved).unwrap();
        same_chunks(&f, &g);
        assert!(
            g.validate().is_empty(),
            "{}: {:?}",
            path.display(),
            g.validate()
        );
    }
}

#[test]
fn edited_movies_stay_valid() {
    let movies = files("MM_MOVIES_DIR", Some("3mm"));
    if movies.is_empty() {
        eprintln!("skipping: set MM_MOVIES_DIR to run");
        return;
    }
    let mvie = ChunkTag::new(b"MVIE");
    let gst = ChunkTag::new(b"GST ");
    for path in &movies {
        let mut doc = ChunkyDoc::open(path).unwrap();
        let (root, _) = doc
            .chunks_with_tag(mvie)
            .next()
            .unwrap_or_else(|| panic!("{}: no MVIE", path.display()));
        let before = doc.len();
        // add a string table under the movie, rename the movie, then undo the addition
        let id = doc
            .add(
                gst,
                ChunkData::Raw(vec![
                    1, 0, 3, 3, 4, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xff, 0xff, 0xff, 0xff,
                ]),
            )
            .unwrap();
        doc.adopt_child(root, id, 0x7777).unwrap();
        doc.set_name(root, "Edited by 3dmm-rs").unwrap();
        let f = ChunkyFile::from_bytes(doc.to_bytes().unwrap()).unwrap();
        assert!(
            f.validate().is_empty(),
            "{}: {:?}",
            path.display(),
            f.validate()
        );
        assert_eq!(
            f.get_id(root).unwrap().name.as_deref(),
            Some("Edited by 3dmm-rs")
        );
        assert!(
            f.children(root)
                .any(|(c, chid)| c.id == id && chid.0 == 0x7777)
        );
        doc.delete_child(root, id, 0x7777).unwrap();
        assert!(!doc.contains(id));
        assert_eq!(doc.len(), before);
        // renumber a scene and check every reference followed it
        let scen = ChunkTag::new(b"SCEN");
        let first = doc.chunks_with_tag(scen).next().map(|(s, _)| s);
        if let Some(s) = first {
            let to = ChunkId::new(scen, doc.free_number(scen));
            let parents = doc.parents(s).len();
            doc.move_chunk(s, to).unwrap();
            assert_eq!(doc.parents(to).len(), parents);
            let f = ChunkyFile::from_bytes(doc.to_bytes().unwrap()).unwrap();
            assert!(
                f.validate().is_empty(),
                "{}: {:?}",
                path.display(),
                f.validate()
            );
        }
    }
}
