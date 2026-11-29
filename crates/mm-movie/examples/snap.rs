//! Render chosen pictures: `cargo run -p mm-movie --example snap -- MOVIE.3mm OUTDIR SCENE:FRAME...`.
use std::sync::Arc;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let lib = mm_content::Library::from_env().expect("MM_CONTENT_DIR");
    let movie =
        Arc::new(mm_movie::Movie::load_bytes(&lib, std::fs::read(&args[1]).unwrap()).unwrap());
    let out = std::path::PathBuf::from(&args[2]);
    std::fs::create_dir_all(&out).unwrap();
    let mut r = mm_movie::render::FrameRenderer::new(movie.clone(), Default::default()).unwrap();
    for spec in &args[3..] {
        let mut p = mm_movie::Player::new(movie.clone(), Default::default());
        let (fs, s, f) = if let Some(ms) = spec.strip_prefix('@') {
            let ms: f64 = ms.parse().unwrap();
            let Some(fs) = p.by_ref().find(|f| f.time_ms + f.duration_ms() > ms) else {
                continue;
            };
            let (s, f) = (fs.scene.to_string(), fs.frame.to_string());
            (fs, s, f)
        } else {
            let (s, f) = spec.split_once(':').unwrap();
            let Some(fs) = p.seek(s.parse().unwrap(), f.parse().unwrap()) else {
                continue;
            };
            (fs, s.to_string(), f.to_string())
        };
        let img = r.render(&fs);
        let path = out.join(format!("s{s}_f{f}.png"));
        mm_image::png::save_rgba(&path, &img).unwrap();
        println!(
            "{} at {:.1} ms: {} actors, cam {}",
            path.display(),
            fs.time_ms,
            fs.actors.len(),
            fs.camera
        );
    }
    for e in &r.errors {
        println!("render error: {e}");
    }
}
