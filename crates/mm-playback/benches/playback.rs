//! `cargo bench -p mm-playback`: plays movies headlessly through [`Session`] the way the
//! movie player does, one 60 Hz display tick at a time, and reports CPU time and heap
//! allocations per tick and per presented picture. See docs/performance.md.
//!
//! ```text
//! MM_CONTENT_DIR=… MM_MOVIES_DIR=… cargo bench -p mm-playback -- [OPTIONS] [MOVIE…]
//!   MOVIE          file names under MM_MOVIES_DIR (default: every *.3mm there)
//!   --smooth       smooth (truecolor, 2× supersampled) rendering instead of faithful
//!   --motion       smooth motion (a new picture every tick)
//!   --scale N      render scale (544N × 306N)
//!   --secs S       play at most S seconds of each movie
//!   --hz H         display rate (default 60)
//!   --audio        also time the sound mixer (waves only, no SoundFont)
//! ```
//!
//! A tick is what `movie-player`'s `App::tick` does for the stage: advance the session
//! to the movie time, plan smooth motion, and, if what is shown changed, get the picture
//! and copy it into the framebuffer (`present`). Each movie's line ends with a hash of
//! every presented picture: optimisations must leave it unchanged. The same program
//! runs as wasm (`--target wasm32-wasip1`, under wasmtime).

// The counting allocator wraps the system one (unsafe by nature).
#![allow(unsafe_code)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Instant;

use mm_movie::render::{Mode, RenderSettings};
use mm_playback::{Session, Shown};

struct Counting;

static ALLOCS: AtomicU64 = AtomicU64::new(0);
static BYTES: AtomicU64 = AtomicU64::new(0);

// SAFETY: forwards every call to `System` unchanged; only counts.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        ALLOCS.fetch_add(1, Relaxed);
        BYTES.fetch_add(l.size() as u64, Relaxed);
        // SAFETY: the caller's contract is System's.
        unsafe { System.alloc(l) }
    }
    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        ALLOCS.fetch_add(1, Relaxed);
        BYTES.fetch_add(l.size() as u64, Relaxed);
        // SAFETY: as above.
        unsafe { System.alloc_zeroed(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        // SAFETY: as above.
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        ALLOCS.fetch_add(1, Relaxed);
        BYTES.fetch_add(n as u64, Relaxed);
        // SAFETY: as above.
        unsafe { System.realloc(p, l, n) }
    }
}

#[global_allocator]
static GLOBAL: Counting = Counting;

fn counters() -> (u64, u64) {
    (ALLOCS.load(Relaxed), BYTES.load(Relaxed))
}

#[derive(Default)]
struct Samples {
    ms: Vec<f64>,
    allocs: Vec<u64>,
    bytes: Vec<u64>,
}

impl Samples {
    fn push(&mut self, ms: f64, allocs: u64, bytes: u64) {
        self.ms.push(ms);
        self.allocs.push(allocs);
        self.bytes.push(bytes);
    }
    fn extend(&mut self, o: &Samples) {
        self.ms.extend(&o.ms);
        self.allocs.extend(&o.allocs);
        self.bytes.extend(&o.bytes);
    }
    fn n(&self) -> usize {
        self.ms.len()
    }
    /// `mean p50 p95 max` of the times, then mean allocations and KiB.
    fn line(&self) -> String {
        if self.ms.is_empty() {
            return "-".into();
        }
        let mut v = self.ms.clone();
        v.sort_by(f64::total_cmp);
        let q = |p: f64| v[((v.len() - 1) as f64 * p).round() as usize];
        let n = v.len() as f64;
        format!(
            "{:7.3} {:7.3} {:7.3} {:8.3} ms | {:8.1} allocs {:9.1} KiB",
            v.iter().sum::<f64>() / n,
            q(0.5),
            q(0.95),
            v[v.len() - 1],
            self.allocs.iter().sum::<u64>() as f64 / n,
            self.bytes.iter().sum::<u64>() as f64 / n / 1024.0,
        )
    }
}

struct Opts {
    smooth: bool,
    motion: bool,
    scale: u32,
    secs: f64,
    hz: f64,
    audio: bool,
    movies: Vec<String>,
}

fn args() -> Opts {
    let mut o = Opts {
        smooth: false,
        motion: false,
        scale: 1,
        secs: f64::INFINITY,
        hz: 60.0,
        audio: false,
        movies: Vec::new(),
    };
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        let mut num = |what: &str| -> f64 {
            it.next()
                .and_then(|v| v.parse().ok())
                .unwrap_or_else(|| panic!("{what} needs a number"))
        };
        match a.as_str() {
            "--smooth" => o.smooth = true,
            "--motion" => o.motion = true,
            "--audio" => o.audio = true,
            "--scale" => o.scale = num("--scale") as u32,
            "--secs" => o.secs = num("--secs"),
            "--hz" => o.hz = num("--hz"),
            // `cargo bench` passes --bench.
            "--bench" => {}
            s if s.starts_with("--") => panic!("unknown option {s}"),
            s => o.movies.push(s.to_string()),
        }
    }
    o
}

/// FNV-1a over the presented pictures.
fn hash(h: &mut u64, bytes: &[u8]) {
    for &b in bytes {
        *h ^= u64::from(b);
        *h = h.wrapping_mul(0x0100_0000_01b3);
    }
}

fn main() {
    let o = args();
    let Some(movies_dir) = std::env::var_os("MM_MOVIES_DIR") else {
        eprintln!("set MM_CONTENT_DIR and MM_MOVIES_DIR (see docs/performance.md); nothing to do");
        return;
    };
    let lib = match mm_content::Library::from_env() {
        Ok(l) => l,
        Err(e) => {
            eprintln!("no content library ({e}); nothing to do");
            return;
        }
    };
    let dir = std::path::PathBuf::from(movies_dir);
    let mut names = o.movies.clone();
    if names.is_empty() {
        let mut all: Vec<String> = std::fs::read_dir(&dir)
            .map(|d| {
                d.filter_map(|e| e.ok())
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .filter(|n| n.to_ascii_lowercase().ends_with(".3mm"))
                    .collect()
            })
            .unwrap_or_default();
        all.sort();
        names = all;
    }
    let settings = RenderSettings {
        scale: o.scale,
        mode: if o.smooth {
            Mode::Smooth
        } else {
            Mode::Faithful
        },
        supersample: if o.smooth { 2 } else { 1 },
        ..RenderSettings::default()
    };
    println!(
        "{} {}x, {}{} at {} Hz; times: mean p50 p95 max",
        if o.smooth { "smooth" } else { "faithful" },
        o.scale,
        if o.motion { "smooth motion, " } else { "" },
        std::env::consts::ARCH,
        o.hz
    );
    let mut all_ticks = Samples::default();
    let mut all_pics = Samples::default();
    let (mut all_movie_ms, mut all_cpu_ms) = (0.0, 0.0);
    for name in &names {
        let bytes = match std::fs::read(dir.join(name)) {
            Ok(b) => b,
            Err(e) => {
                eprintln!("{name}: {e}");
                continue;
            }
        };
        let t0 = Instant::now();
        let mut s = match Session::open(&lib, name.clone(), bytes, settings, None) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("{e}");
                continue;
            }
        };
        let open_ms = t0.elapsed().as_secs_f64() * 1e3;
        s.smooth_motion = o.motion;
        let end = s.total_ms.min(o.secs * 1000.0);
        let dt = 1000.0 / o.hz;
        let (w, h) = (544 * o.scale as usize, 306 * o.scale as usize);
        let mut fb = vec![0u8; w * h * 4];
        let mut presented: Option<Shown> = None;
        let mut ticks = Samples::default();
        let mut pics = Samples::default();
        let mut h = 0xcbf2_9ce4_8422_2325u64;
        let mut pos = 0.0;
        loop {
            let (a0, b0) = counters();
            let t = Instant::now();
            // App::tick: advance, then present (prepare_step, shown, image, copy).
            s.advance_to(pos);
            s.prepare_step();
            let shown = s.shown(pos);
            let mut new_pic = false;
            if presented != Some(shown) {
                let img = s.image(shown);
                if img.rgba.len() == fb.len() {
                    fb.copy_from_slice(&img.rgba);
                }
                presented = Some(shown);
                new_pic = true;
            }
            let ms = t.elapsed().as_secs_f64() * 1e3;
            let (a1, b1) = counters();
            ticks.push(ms, a1 - a0, b1 - b0);
            if new_pic {
                pics.push(ms, a1 - a0, b1 - b0);
                hash(&mut h, &fb);
            }
            if pos >= end {
                break;
            }
            pos = (pos + dt).min(end);
        }
        // CPU time of the ticks themselves (not the hashing).
        let cpu_ms: f64 = ticks.ms.iter().sum();
        if !s.problems.is_empty() {
            eprintln!(
                "{name}: {} problems, first: {}",
                s.problems.len(),
                s.problems[0]
            );
        }
        println!(
            "{name:<14} {:6.1}s open {:6.1}ms  cpu {:6.2} ms/s  hash {h:016x}",
            end / 1000.0,
            open_ms,
            cpu_ms / (end / 1000.0).max(1e-9)
        );
        println!("  tick {:5} {}", ticks.n(), ticks.line());
        println!("  pic  {:5} {}", pics.n(), pics.line());
        if o.audio {
            audio(&s, end);
        }
        all_ticks.extend(&ticks);
        all_pics.extend(&pics);
        all_movie_ms += end;
        all_cpu_ms += cpu_ms;
    }
    println!(
        "ALL            {:6.1}s              cpu {:6.2} ms/s",
        all_movie_ms / 1000.0,
        all_cpu_ms / (all_movie_ms / 1000.0).max(1e-9)
    );
    println!("  tick {:5} {}", all_ticks.n(), all_ticks.line());
    println!("  pic  {:5} {}", all_pics.n(), all_pics.line());
}

/// The mixer's cost per second of sound (waves only), in 2048-frame buffers at 48 kHz as
/// the web player's output asks for them.
fn audio(s: &Session, end_ms: f64) {
    let mut m = mm_audio::Mixer::new(s.timeline.clone(), 48_000, None);
    let frames = m.frame_at(end_ms);
    let mut buf = vec![0f32; 2048 * 2];
    let (a0, b0) = counters();
    let t = Instant::now();
    let mut n = 0;
    while n < frames {
        m.render(n, &mut buf);
        n += 2048;
    }
    let ms = t.elapsed().as_secs_f64() * 1e3;
    let (a1, b1) = counters();
    let secs = (end_ms / 1000.0).max(1e-9);
    println!(
        "  audio {:6.2} ms/s, {:.1} allocs/s, {:.1} KiB/s",
        ms / secs,
        (a1 - a0) as f64 / secs,
        (b1 - b0) as f64 / secs / 1024.0
    );
}
