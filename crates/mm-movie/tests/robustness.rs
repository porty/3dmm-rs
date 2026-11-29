//! Corrupted movies must decode, load and play without panicking. Real movies (from
//! `MM_MOVIES_DIR`, skipped when unset) get bytes of their chunk payloads overwritten
//! with deterministic garbage; each variant is decoded and, with `MM_CONTENT_DIR`, played
//! for a while.

use std::path::PathBuf;
use std::sync::Arc;

use mm_chunky::ChunkyFile;
use mm_movie::{Movie, MovieFile, Player, PlayerOptions};

/// xorshift64*.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}

fn sample_movies() -> Vec<PathBuf> {
    let Some(dir) = std::env::var_os("MM_MOVIES_DIR").map(PathBuf::from) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut stack = vec![dir];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                if p.file_name().is_some_and(|n| n != ".git") {
                    stack.push(p);
                }
            } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("3mm")) {
                out.push(p);
            }
        }
    }
    out.sort();
    out.truncate(6);
    out
}

#[test]
fn corrupted_movies_never_panic() {
    let movies = sample_movies();
    if movies.is_empty() {
        eprintln!("MM_MOVIES_DIR not set; skipping");
        return;
    }
    let lib = mm_content::Library::from_env().ok().map(Arc::new);
    let mut rng = Rng(0x3D3D_3D3D_1995);
    let mut variants = 0;
    for path in &movies {
        let bytes = std::fs::read(path).unwrap();
        let Ok(file) = ChunkyFile::from_bytes(bytes.clone()) else {
            continue;
        };
        // Payload ranges of uncompressed chunks (corrupting the index only tests mm-chunky).
        let ranges: Vec<(usize, usize)> = file
            .chunks()
            .iter()
            .filter(|c| !c.flags.packed() && c.size > 0)
            .map(|c| (c.offset as usize, c.size as usize))
            .filter(|&(o, n)| o + n <= bytes.len())
            .collect();
        if ranges.is_empty() {
            continue;
        }
        for _ in 0..20 {
            let mut b = bytes.clone();
            for _ in 0..1 + rng.below(8) {
                let (o, n) = ranges[rng.below(ranges.len())];
                let at = o + rng.below(n);
                b[at] = match rng.below(4) {
                    0 => 0xFF,
                    1 => 0x00,
                    2 => 0x7F,
                    _ => rng.next() as u8,
                };
            }
            variants += 1;
            let Ok(f) = ChunkyFile::from_bytes(b) else {
                continue;
            };
            let _ = MovieFile::parse(&f);
            if let Some(lib) = &lib
                && let Ok(m) = Movie::load(lib, Arc::new(f))
            {
                let p = Player::new(
                    Arc::new(m),
                    PlayerOptions {
                        click_pause_ms: 10.0,
                        ..Default::default()
                    },
                );
                // Bounded: corrupted frame numbers can make scenes very long.
                for f in p.take(200) {
                    assert!(f.hold_ms.is_finite() && f.time_ms.is_finite());
                }
            }
        }
    }
    eprintln!("{variants} corrupted variants survived");
}
