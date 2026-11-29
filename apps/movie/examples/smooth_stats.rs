//! Smooth-motion statistics of whole movies without rendering: how many steps are
//! blended, still (nothing moves) or held, and why.
//!
//! ```sh
//! MM_CONTENT_DIR=... cargo run --release -p mm-movie-cli --example smooth_stats -- a.3mm b.3mm
//! ```

use std::sync::Arc;

use mm_movie::smooth::{Blender, Hold, Sampler, SmoothOptions};
use mm_movie::{Movie, Player};

fn main() {
    let lib = match mm_content::Library::from_env() {
        Ok(l) => l,
        Err(e) => {
            eprintln!("content library: {e} (set MM_CONTENT_DIR)");
            std::process::exit(2);
        }
    };
    let fps: f64 = std::env::var("FPS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(24.0);
    println!(
        "| movie | steps | blended | still | held (reasons) | actors held: teleport / cast | flips |"
    );
    println!("|---|---|---|---|---|---|---|");
    for path in std::env::args().skip(1) {
        let Ok(bytes) = std::fs::read(&path) else {
            eprintln!("{path}: cannot read");
            continue;
        };
        let movie = match Movie::load_bytes(&lib, bytes) {
            Ok(m) => Arc::new(m),
            Err(e) => {
                eprintln!("{path}: {e}");
                continue;
            }
        };
        let args = mm_movie_cli::RenderArgs::new(path.clone().into());
        let opts = mm_movie_cli::output::player_options(&args).expect("options");
        let player = Player::new(movie.clone(), opts);
        let mut s = Sampler::new(player, fps, Some(Blender::new(SmoothOptions::default())));
        for _ in s.by_ref() {}
        let st = &s.stats;
        let mut held: Vec<(Hold, u64)> = st.held.iter().map(|(k, v)| (*k, *v)).collect();
        held.sort_by_key(|(k, v)| (std::cmp::Reverse(*v), k.name()));
        let total_held: u64 = held.iter().map(|(_, v)| v).sum();
        let reasons: Vec<String> = held
            .iter()
            .map(|(k, v)| format!("{v} {}", k.name()))
            .collect();
        let name = std::path::Path::new(&path)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        println!(
            "| {name} | {} | {} | {} | {total_held} ({}) | {} / {} | {} |",
            st.steps_blended + st.steps_still + total_held,
            st.steps_blended,
            st.steps_still,
            reasons.join(", "),
            st.actors_teleported,
            st.actors_held,
            st.parts_snapped
        );
    }
}
