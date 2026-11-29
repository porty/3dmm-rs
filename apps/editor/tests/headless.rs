//! Drives the real `mmeditor` binary headless with Rune's `--script` and `--snap` (debug
//! builds have Rune's tooling): a new movie, a scene from the background browser, an
//! actor placed by clicking the floor, its action changed, Save As. The saved file must
//! read back with no invariant problems and play without warnings.
//!
//! Needs `MM_CONTENT_DIR` and a GPU adapter for Rune's headless renderer (Vulkan, Metal or
//! D3D12); skipped without them.

use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use mm_edit::MovieDoc;
use mm_movie::{ActorEventKind, Movie, Player, PlayerOptions};

const SCRIPT: &str = include_str!("../scripts/new-movie.json");

#[test]
fn scripted_session_saves_a_playable_movie() {
    if !cfg!(debug_assertions) {
        // Release builds of Rune ignore the headless flags and would open a window.
        return;
    }
    let Ok(lib) = mm_content::Library::from_env() else {
        eprintln!("skipped: no MM_CONTENT_DIR");
        return;
    };
    let dir = std::env::temp_dir().join(format!("mmeditor-headless-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let movie = dir.join("made.3mm");
    let snap = dir.join("end.png");
    let script = dir.join("script.json");
    let path = movie.to_string_lossy().replace('\\', "/");
    std::fs::write(&script, SCRIPT.replace("target/mmeditor-demo.3mm", &path)).unwrap();

    let mut child = Command::new(env!("CARGO_BIN_EXE_mmeditor"))
        .arg("--script")
        .arg(&script)
        .arg("--snap")
        .arg(&snap)
        .args(["--at", "mark:end", "--size", "1400x860", "--scale", "1"])
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(300);
    let status = loop {
        if let Some(s) = child.try_wait().unwrap() {
            break s;
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            panic!("mmeditor did not finish the script");
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let mut err = String::new();
    std::io::Read::read_to_string(&mut child.stderr.take().unwrap(), &mut err).unwrap();
    if !status.success() && err.contains("no GPU adapter") {
        eprintln!("skipped: no GPU adapter for Rune's headless renderer");
        let _ = std::fs::remove_dir_all(&dir);
        return;
    }
    assert!(status.success(), "mmeditor failed: {err}");
    assert!(
        std::fs::metadata(&snap).unwrap().len() > 1000,
        "no snapshot"
    );
    check_movie(&lib, &movie);
    let _ = std::fs::remove_dir_all(&dir);
}

fn check_movie(lib: &mm_content::Library, path: &Path) {
    let bytes = std::fs::read(path).expect("the script saved the movie");
    let mut doc = MovieDoc::open(bytes.clone()).unwrap();
    assert_eq!(doc.scene_count(), 1);
    let scene = doc.open_scene(0).unwrap();
    assert_eq!((scene.first_frame, scene.last_frame), (1, 3));
    assert_eq!(scene.actors.len(), 1);
    let events = &scene.actors[0].actor.events;
    assert!(
        events
            .iter()
            .any(|e| matches!(e.kind, ActorEventKind::Action { anid: 1, .. })),
        "{events:?}"
    );
    assert!(doc.validate().is_empty(), "{:?}", doc.validate());
    assert_eq!(doc.roll_call().len(), 1);
    let movie = std::sync::Arc::new(Movie::load_bytes(lib, bytes).unwrap());
    assert!(movie.warnings.is_empty(), "{:?}", movie.warnings);
    let mut p = Player::new(movie, PlayerOptions::default());
    assert_eq!(p.by_ref().count(), 3);
    assert!(p.warnings().is_empty(), "{:?}", p.warnings());
}
