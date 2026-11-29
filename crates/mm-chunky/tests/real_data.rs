//! Tests against original 3DMM data. They read the directories named by
//! `MM_CONTENT_DIR` and `MM_MOVIES_DIR` (and any files listed, one per line,
//! in the file named by `MM_CHUNKY_LIST`) and skip when none are set.

use std::path::PathBuf;

use mm_chunky::{ChunkyFile, ChunkyWriter, codec};

fn files() -> Vec<PathBuf> {
    let mut out = Vec::new();
    for var in ["MM_CONTENT_DIR", "MM_MOVIES_DIR"] {
        let Some(dir) = std::env::var_os(var) else {
            continue;
        };
        let Ok(rd) = std::fs::read_dir(&dir) else {
            eprintln!("{var}: cannot read {}", PathBuf::from(&dir).display());
            continue;
        };
        for e in rd.flatten() {
            out.push(e.path());
        }
    }
    if let Some(list) = std::env::var_os("MM_CHUNKY_LIST")
        && let Ok(s) = std::fs::read_to_string(list)
    {
        out.extend(s.lines().filter(|l| !l.is_empty()).map(PathBuf::from));
    }
    out.retain(|p| {
        std::fs::read(p)
            .map(|d| d.starts_with(b"CHN2"))
            .unwrap_or(false)
    });
    out.sort();
    out
}

/// File offsets of the padding bytes after each index entry.
fn index_padding(f: &ChunkyFile) -> std::collections::HashSet<usize> {
    let h = f.header();
    let ix = &f.bytes()[h.index_offset as usize..(h.index_offset + h.index_size) as usize];
    let gg = mm_chunky::group::Group::parse_gg(ix).unwrap();
    let base = h.index_offset as usize + 20;
    (0..gg.len())
        .filter_map(|i| gg.location(i))
        .filter(|&(_, cb)| cb > 0)
        .flat_map(|(bv, cb)| (base + bv + cb)..(base + (bv + cb).next_multiple_of(4)))
        .collect()
}

#[test]
fn real_files_parse_decompress_and_roundtrip() {
    let files = files();
    if files.is_empty() {
        eprintln!("skipping: set MM_CONTENT_DIR / MM_MOVIES_DIR to run");
        return;
    }
    let (mut nchunks, mut npacked, mut same_kcdc, mut same_kcd2) = (0usize, 0usize, 0usize, 0usize);
    let (mut identical, mut near_identical) = (0usize, 0usize);
    let reencode = std::env::var_os("MM_REENCODE").is_some();
    for path in &files {
        let f = ChunkyFile::open(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        let issues = f.validate();
        if !issues.is_empty() {
            eprintln!(
                "{}: {} validation issues, first: {}",
                path.display(),
                issues.len(),
                issues[0]
            );
        }
        for c in f.chunks() {
            nchunks += 1;
            let d = f
                .data(c)
                .unwrap_or_else(|e| panic!("{}: {}: {e}", path.display(), c.id));
            if c.flags.packed() {
                npacked += 1;
                let raw = f.raw_data(c).unwrap();
                let fmt = codec::parse_header(raw).unwrap().format.unwrap();
                if reencode {
                    let re = codec::encode(fmt, &d);
                    assert_eq!(codec::decode(fmt, &re, d.len()).unwrap(), &d[..]);
                    if re != raw[codec::HEADER_LEN..]
                        && std::env::var_os("MM_REENCODE_VERBOSE").is_some()
                    {
                        eprintln!(
                            "DIFF {} {} {fmt} unpacked {} orig {} ours {}",
                            path.display(),
                            c.id,
                            d.len(),
                            raw.len() - 8,
                            re.len()
                        );
                    }
                    if re == raw[codec::HEADER_LEN..] {
                        match fmt {
                            codec::Format::Kcdc => same_kcdc += 1,
                            codec::Format::Kcd2 => same_kcd2 += 1,
                        }
                    }
                }
            }
        }
        // round trip
        let bytes = ChunkyWriter::from_file(&f).unwrap().finish().unwrap();
        let orig = std::fs::read(path).unwrap();
        if bytes == orig {
            identical += 1;
        } else if f.free_map().is_empty() && bytes.len() == orig.len() {
            // Without a free map Kauai's layout is reproduced exactly, except for
            // the version (older files) and the index's padding bytes, which
            // Kauai leaves uninitialized.
            let pad = index_padding(&f);
            for (i, (a, b)) in orig.iter().zip(&bytes).enumerate() {
                assert!(
                    a == b || (8..10).contains(&i) || pad.contains(&i),
                    "{}: byte {i:#x} differs outside padding",
                    path.display()
                );
            }
            near_identical += 1;
        }
        let g = ChunkyFile::from_bytes(bytes).unwrap();
        assert_eq!(f.len(), g.len(), "{}", path.display());
        for (a, b) in f.chunks().iter().zip(g.chunks()) {
            assert_eq!(a.id, b.id);
            assert_eq!(a.name, b.name, "{}", a.id);
            assert_eq!(a.flags, b.flags, "{}", a.id);
            assert_eq!(a.kids, b.kids, "{}", a.id);
            assert_eq!(a.ref_count, b.ref_count, "{}", a.id);
            assert_eq!(f.raw_data(a).unwrap(), g.raw_data(b).unwrap(), "{}", a.id);
        }
        assert!(
            g.validate().is_empty(),
            "{}: {:?}",
            path.display(),
            g.validate()
        );
    }
    eprintln!(
        "{} files, {nchunks} chunks, {npacked} packed; byte-identical re-encodes: KCDC {same_kcdc}, KCD2 {same_kcd2}",
        files.len()
    );
    eprintln!(
        "rewritten files: {identical} byte-identical, {near_identical} identical but for index padding/version"
    );
}
