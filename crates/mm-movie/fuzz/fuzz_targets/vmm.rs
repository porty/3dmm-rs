//! Arbitrary bytes as a v3DMM movie (`.vmm`): read the container and the expansions it
//! carries (zips) within small budgets, then, if the movie at its end decodes, load it
//! against an empty 3D Movie Maker product plus those expansions and play a few frames.
//! A saved movie wrapped again must give the same container.
//!
//! Seed with `.vmm` files built by `mm_movie::vmm::Container::write` (see `seeds/vmm`)
//! and `-max_len=1048576`.
#![no_main]
use std::sync::{Arc, OnceLock};

use libfuzzer_sys::fuzz_target;
use mm_content::{Library, MemorySource, SID_3DMM};
use mm_movie::vmm::{self, Container, Limits};
use mm_movie::{Player, PlayerOptions};

fn library() -> &'static Library {
    static LIB: OnceLock<Library> = OnceLock::new();
    LIB.get_or_init(|| {
        let mut lib = Library::new();
        lib.add_product(SID_3DMM, "3D Movie Maker", MemorySource::new("empty"))
            .expect("empty product");
        lib
    })
}

const LIMITS: Limits = Limits {
    packages: 16,
    package_entries: 32,
    file_bytes: 4 << 20,
    total_bytes: 16 << 20,
    package_files: 4,
    files: 32,
    cfg_bytes: 4 << 10,
    vmm_bytes: 2 << 20,
};

fuzz_target!(|data: &[u8]| {
    let _ = vmm::find_movie(data);
    let _ = vmm::movie_range(data);
    if let Ok(c) = Container::parse(data) {
        assert!(c.movie.end == data.len() && c.movie.start < c.movie.end);
        for (_, d) in c.packages() {
            let r = d.package.clone().unwrap();
            assert!(r.end <= c.movie.start);
            assert_eq!(&data[r.start - 2..r.start], vmm::BLOCK_START);
        }
        // Written again from what was read: the same bytes.
        let deps: Vec<(&[u8], Option<&[u8]>)> = c
            .dependencies
            .iter()
            .map(|d| (&d.name[..], d.package.clone().map(|r| &data[r])))
            .collect();
        if let Ok(again) = Container::write(&deps, &data[c.movie.clone()]) {
            assert_eq!(again, data);
        }
    }
    let Ok(split) = vmm::split(library(), data.to_vec(), &LIMITS) else {
        return;
    };
    if let Some(v) = &split.vmm {
        let _ = v.notes();
        assert_eq!(v.wrap(&split.movie), data);
    }
    let lib = split.library(library());
    let Ok(m) = mm_movie::Movie::load_bytes(lib, split.movie.clone()) else {
        return;
    };
    let _ = m.missing_products(lib);
    let m = Arc::new(m);
    let opts = PlayerOptions {
        pose: true,
        click_pause_ms: 10.0,
        ..Default::default()
    };
    for fs in Player::new(m, opts).take(100) {
        assert!(fs.time_ms.is_finite() && fs.hold_ms.is_finite());
    }
});
