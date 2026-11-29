//! Play a movie and print its timeline: `cargo run -p mm-movie --example play -- MOVIE.3mm`.
use std::sync::Arc;

fn main() {
    let path = std::env::args().nth(1).expect("movie path");
    let lib = mm_content::Library::from_env().expect("MM_CONTENT_DIR");
    let movie = Arc::new(mm_movie::Movie::load_bytes(&lib, std::fs::read(&path).unwrap()).unwrap());
    for w in &movie.data.warnings {
        println!("decode warning: {w}");
    }
    for w in &movie.warnings {
        println!("load warning: {w}");
    }
    let verbose = std::env::args().any(|a| a == "-v");
    let mut p = mm_movie::Player::new(movie.clone(), mm_movie::PlayerOptions::default());
    while let Some(f) = p.next_frame() {
        if verbose
            || f.transition.is_some()
            || f.pause.is_some()
            || !f.sounds_started.is_empty()
            || f.last
        {
            println!(
                "{:9.1} s{} f{:4} cam {} actors {} tbox {} trans {:?} hold {:.1} pause {:?} snd+{} -{} {}",
                f.time_ms,
                f.scene,
                f.frame,
                f.camera,
                f.actors.len(),
                f.text_boxes.len(),
                f.transition.map(|t| (t.kind.name(), t.duration_ms)),
                f.hold_ms,
                f.pause.map(|p| p.duration_ms),
                f.sounds_started.len(),
                f.sounds_stopped.len(),
                if f.last { "END" } else { "" }
            );
        }
    }
    for w in p.warnings() {
        println!("play warning: {w}");
    }
}
