//! Mix a whole movie to a WAVE file: `movie_wav MOVIE.3mm OUT.wav [RATE]` (content from
//! `MM_CONTENT_DIR`, SoundFont from `MM_SOUNDFONT` or the usual places). Prints the cues.
use std::sync::Arc;
fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let rate: u32 = a.get(2).and_then(|r| r.parse().ok()).unwrap_or(44100);
    let lib = mm_content::Library::from_env().expect("MM_CONTENT_DIR");
    let movie = Arc::new(mm_movie::Movie::load_bytes(&lib, std::fs::read(&a[0]).unwrap()).unwrap());
    let opts = mm_movie::PlayerOptions {
        pose: false,
        ..Default::default()
    };
    let states: Vec<_> = mm_movie::Player::new(movie, opts).collect();
    let tl = Arc::new(mm_audio::Timeline::from_states(&states));
    for c in &tl.cues {
        let kind = match c.clip {
            mm_audio::Clip::Wave(_) => "wave",
            mm_audio::Clip::Midi(_) => "midi",
        };
        println!(
            "{:10.3} {:10.3} {kind} vol {:.2}{} {}",
            c.start_ms / 1000.0,
            c.end_ms / 1000.0,
            c.volume,
            if c.looping { " loop" } else { "" },
            c.name
        );
    }
    let font = mm_audio::soundfont::find(None, false)
        .ok()
        .and_then(|p| mm_audio::soundfont::load(&p).ok());
    let t = std::time::Instant::now();
    let mut mx = mm_audio::Mixer::new(tl.clone(), rate, font.as_ref());
    if let Some(n) = &mx.midi_notice {
        eprintln!("{n}");
    }
    let s = mx.render_range(0.0, tl.end_ms);
    eprintln!(
        "{:.1} s mixed in {:.2} s",
        tl.end_ms / 1000.0,
        t.elapsed().as_secs_f64()
    );
    std::fs::write(&a[1], mm_audio::wav::encode(&s, 2, rate).unwrap()).unwrap();
}
