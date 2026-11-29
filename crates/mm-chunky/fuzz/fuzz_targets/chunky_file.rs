//! Parse arbitrary bytes as a chunky file and touch everything.
#![no_main]
use libfuzzer_sys::fuzz_target;
use mm_chunky::{ChunkyFile, ChunkyWriter};

fuzz_target!(|data: &[u8]| {
    if let Ok(f) = ChunkyFile::from_bytes(data.to_vec()) {
        for c in f.chunks() {
            let _ = f.data(c);
            let _ = f.parents(c.id).count();
            let _ = f.children(c.id).count();
        }
        let _ = f.validate();
        if let Ok(w) = ChunkyWriter::from_file(&f)
            && let Ok(out) = w.finish()
        {
            // anything we write must read back
            ChunkyFile::from_bytes(out).expect("writer output must parse");
        }
    }
});
