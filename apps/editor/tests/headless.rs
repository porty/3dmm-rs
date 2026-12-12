//! Drives the real `movie-editor` binary headless with Rune's `--script` and `--snap` (debug
//! builds have Rune's tooling), and checks the movies the scripts save:
//!
//! * `new-movie.json`: a scene from the background browser, an actor placed by clicking
//!   the floor, its action changed;
//! * `record-path.json`: an actor's walk recorded by dragging on the stage;
//! * `add-sound.json`: a looping scene effect and a speech sound on the actor from the
//!   sound panel;
//! * `type-text.json`: a text box dragged on the stage, typed in place, styled;
//! * `text3d.json`: a 3-D text actor's text, font and shape changed in the inspector.
//!
//! Each saved file must read back with no invariant problems and play without warnings.
//! Needs `MM_CONTENT_DIR` and a GPU adapter for Rune's headless renderer (Vulkan, Metal or
//! D3D12); skipped without them.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use mm_edit::MovieDoc;
use mm_movie::file::SceneEventKind;
use mm_movie::{ActorEventKind, Movie, Player, PlayerOptions};

/// Run `script` (its `target/movie-editor-….3mm` save path redirected to a temporary
/// folder); returns the saved movie's path, or `None` when skipped.
fn run(name: &str, script: &str, saves: &str) -> Option<(PathBuf, PathBuf)> {
    if !cfg!(debug_assertions) {
        // Release builds of Rune ignore the headless flags and would open a window.
        return None;
    }
    if mm_content::Library::from_env().is_err() {
        eprintln!("skipped: no MM_CONTENT_DIR");
        return None;
    }
    let dir = std::env::temp_dir().join(format!("movie-editor-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let movie = dir.join("made.3mm");
    let snap = dir.join("end.png");
    let script_file = dir.join("script.json");
    let path = movie.to_string_lossy().replace('\\', "/");
    std::fs::write(&script_file, script.replace(saves, &path)).unwrap();

    let mut child = Command::new(env!("CARGO_BIN_EXE_movie-editor"))
        .arg("--script")
        .arg(&script_file)
        .arg("--snap")
        .arg(&snap)
        .args(["--at", "mark:end", "--size", "1400x860", "--scale", "1"])
        .args(["--no-audio"])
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
            panic!("movie-editor did not finish the script");
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let mut err = String::new();
    std::io::Read::read_to_string(&mut child.stderr.take().unwrap(), &mut err).unwrap();
    if !status.success() && err.contains("no GPU adapter") {
        eprintln!("skipped: no GPU adapter for Rune's headless renderer");
        let _ = std::fs::remove_dir_all(&dir);
        return None;
    }
    assert!(status.success(), "movie-editor failed: {err}");
    assert!(
        std::fs::metadata(&snap).unwrap().len() > 1000,
        "no snapshot"
    );
    Some((dir, movie))
}

/// The saved movie reads back cleanly and plays without warnings; returns it and the
/// number of pictures.
fn check(path: &Path) -> (MovieDoc, usize) {
    let lib = mm_content::Library::from_env().unwrap();
    let bytes = std::fs::read(path).expect("the script saved the movie");
    let doc = MovieDoc::open(bytes.clone()).unwrap();
    assert!(doc.validate().is_empty(), "{:?}", doc.validate());
    let movie = std::sync::Arc::new(Movie::load_bytes(&lib, bytes).unwrap());
    assert!(movie.warnings.is_empty(), "{:?}", movie.warnings);
    let mut p = Player::new(movie, PlayerOptions::default());
    let n = p.by_ref().count();
    assert!(p.warnings().is_empty(), "{:?}", p.warnings());
    (doc, n)
}

#[test]
fn scripted_session_saves_a_playable_movie() {
    let Some((dir, path)) = run(
        "new",
        include_str!("../scripts/new-movie.json"),
        "target/movie-editor-demo.3mm",
    ) else {
        return;
    };
    let (mut doc, n) = check(&path);
    assert_eq!(n, 3);
    assert_eq!(doc.scene_count(), 1);
    assert_eq!(doc.roll_call().len(), 1);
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
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn scripted_recording_by_dragging() {
    let Some((dir, path)) = run(
        "path",
        include_str!("../scripts/record-path.json"),
        "target/movie-editor-path.3mm",
    ) else {
        return;
    };
    let (mut doc, n) = check(&path);
    let scene = doc.open_scene(0).unwrap();
    assert!(scene.last_frame > 8, "{}", scene.last_frame);
    assert_eq!(n as i32, scene.last_frame);
    let route = &scene.actors[0].actor.route;
    assert!(route.len() > 8, "{} nodes", route.len());
    let _ = std::fs::remove_dir_all(&dir);
}

/// Previewing, stepping and "Record with it" from the panel: one walk, with the action
/// from the frame it was paused at.
#[test]
fn scripted_action_preview() {
    let Some((dir, path)) = run(
        "action",
        include_str!("../scripts/action-preview.json"),
        "target/movie-editor-action.3mm",
    ) else {
        return;
    };
    let (mut doc, _) = check(&path);
    let scene = doc.open_scene(0).unwrap();
    assert!(scene.last_frame > 6, "{}", scene.last_frame);
    let actor = &scene.actors[0].actor;
    assert!(actor.route.len() > 6, "{} nodes", actor.route.len());
    let actions: Vec<_> = actor
        .events
        .iter()
        .filter_map(|e| match e.kind {
            ActorEventKind::Action { anid, cel } => Some((anid, cel)),
            _ => None,
        })
        .collect();
    // The middle of its five frames, and one back.
    assert_eq!(actions.first(), Some(&(2, 1)), "{actions:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn scripted_sounds() {
    let Some((dir, path)) = run(
        "sound",
        include_str!("../scripts/add-sound.json"),
        "target/movie-editor-sound.3mm",
    ) else {
        return;
    };
    let (mut doc, _) = check(&path);
    let scene = doc.open_scene(0).unwrap();
    let looping = scene.frame.iter().any(|e| {
        matches!(&e.kind, SceneEventKind::Sound(s) if s.looping
            && s.sty == mm_movie::file::SoundType::Effect)
    });
    assert!(looping, "{:?}", scene.frame);
    assert!(
        scene.actors[0]
            .actor
            .events
            .iter()
            .any(|e| matches!(e.kind, ActorEventKind::Sound(_))),
        "an actor sound"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn scripted_text_box() {
    let Some((dir, path)) = run(
        "text",
        include_str!("../scripts/type-text.json"),
        "target/movie-editor-text.3mm",
    ) else {
        return;
    };
    let (mut doc, _) = check(&path);
    let scene = doc.open_scene(0).unwrap();
    assert_eq!(scene.tboxes.len(), 1);
    let rt = &scene.tboxes[0].text_box.text;
    assert_eq!(rt.text, "Once upon a time\r\nin a city far away...");
    assert!(
        rt.runs
            .iter()
            .all(|r| r.props.style & mm_movie::text::style::BOLD != 0 && r.props.size == 18),
        "{:?}",
        rt.runs
    );
    assert_eq!(
        rt.paragraphs[0].props.justify,
        mm_movie::text::Justify::Center
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn scripted_3d_text() {
    let Some((dir, path)) = run(
        "text3d",
        include_str!("../scripts/text3d.json"),
        "target/movie-editor-text3d.3mm",
    ) else {
        return;
    };
    let lib = mm_content::Library::from_env().unwrap();
    let env = mm_edit::ActorEnv::new(&lib).unwrap();
    // The saved actor's text, shape and font, and whether it has the action.
    let saved = |path: &Path| {
        let (mut doc, _) = check(path);
        assert_eq!(doc.roll_call().len(), 1);
        let actor = doc.open_scene(0).unwrap().actors[0].actor.clone();
        let t = doc.text_template_info(&env, &actor.template).unwrap();
        let font = lib
            .entries_of(mm_content::EntryKind::Font)
            .find(|e| e.tag == t.font)
            .map(|e| e.name.clone())
            .unwrap();
        let action =
            (actor.events.iter()).any(|e| matches!(e.kind, ActorEventKind::Action { anid: 2, .. }));
        (t.text, t.shape, font, action)
    };
    // Typed, undone, redone and typed on, all in the field; then the font and the shape.
    let want = |text: &str, shape, font: &str, action| (text.into(), shape, font.into(), action);
    assert_eq!(saved(&path), want("Hi there!", 3, "Gill Sans", true));
    let _ = std::fs::remove_dir_all(&dir);

    // Undone from there before saving: the action, the shape's two clicks and the font
    // are a step each; then the "!", and the typing before it.
    let menu = r#"  {"t": 9.4, "type": "tap", "key": "menu-file"},"#;
    let script = include_str!("../scripts/text3d.json");
    assert!(script.contains(menu));
    for (undos, want) in [
        (2, want("Hi there!", 1, "Gill Sans", false)),
        (4, want("Hi there", 1, "Comic", false)),
        (5, want("3D Movie Maker", 1, "Comic", false)),
    ] {
        let undo: String = (0..undos)
            .map(|i| {
                let t = 9.32 + 0.015 * f64::from(i);
                format!("  {{\"t\": {t}, \"type\": \"key\", \"name\": \"z\", \"cmd\": true}},\n")
            })
            .collect();
        let script = script.replace(menu, &format!("{undo}{menu}"));
        let saves = "target/movie-editor-text3d.3mm";
        let Some((dir, path)) = run("text3d-undo", &script, saves) else {
            return;
        };
        assert_eq!(saved(&path), want, "{undos} undos");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
