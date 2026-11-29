//! Play a movie's sound on the default output for a few seconds, driven like the player
//! drives it: `play MOVIE.3mm [SECONDS] [START_S]` (needs `--features cpal`).
use std::sync::Arc;
use std::time::{Duration, Instant};

use mm_audio::output::AudioOut;

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let secs: f64 = a.get(1).and_then(|s| s.parse().ok()).unwrap_or(5.0);
    let from: f64 = a.get(2).and_then(|s| s.parse().ok()).unwrap_or(0.0) * 1000.0;
    let lib = mm_content::Library::from_env().expect("MM_CONTENT_DIR");
    let movie = Arc::new(mm_movie::Movie::load_bytes(&lib, std::fs::read(&a[0]).unwrap()).unwrap());
    let opts = mm_movie::PlayerOptions {
        pose: false,
        ..Default::default()
    };
    let states: Vec<_> = mm_movie::Player::new(movie, opts).collect();
    let tl = Arc::new(mm_audio::Timeline::from_states(&states));
    let (out, mut ctl) = mm_audio::output::CpalOut::open().expect("audio output");
    println!("output: {}", out.description());
    let font = mm_audio::soundfont::find(None, false)
        .ok()
        .and_then(|p| mm_audio::soundfont::load(&p).ok());
    ctl.load(mm_audio::Mixer::new(tl, ctl.rate(), font.as_ref()));
    let t0 = Instant::now();
    while t0.elapsed().as_secs_f64() < secs {
        let pos = from + t0.elapsed().as_secs_f64() * 1000.0;
        ctl.update(pos, true, 1.0);
        std::thread::sleep(Duration::from_millis(16));
    }
    println!(
        "{} callbacks, latency {:.1} ms, audio at {:.0} ms vs clock {:.0} ms, error {:?}",
        ctl.callbacks(),
        ctl.latency_ms(),
        ctl.audio_pos_ms(),
        from + t0.elapsed().as_secs_f64() * 1000.0,
        out.error()
    );
}
