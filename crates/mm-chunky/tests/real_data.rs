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

#[test]
fn real_files_parse_decompress_and_roundtrip() {
    let files = files();
    if files.is_empty() {
        eprintln!("skipping: set MM_CONTENT_DIR / MM_MOVIES_DIR to run");
        return;
    }
    let (mut nchunks, mut npacked, mut same_kcdc, mut same_kcd2) = (0usize, 0usize, 0usize, 0usize);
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
}
