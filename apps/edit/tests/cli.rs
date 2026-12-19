//! End-to-end checks of `mmedit`. The content checks need `MM_CONTENT_DIR` and are
//! skipped when it is unset.

use std::path::Path;
use std::process::Command;

use mm_chunky::ChunkyFile;
use mm_movie::MovieFile;
use mm_movie::file::{SceneEventKind, Transition, Wait};

fn bin() -> Command {
    Command::new(env!("CARGO_BIN_EXE_mmedit"))
}

fn content() -> Option<String> {
    let c = std::env::var("MM_CONTENT_DIR").ok();
    if c.is_none() {
        eprintln!("MM_CONTENT_DIR not set; skipping");
    }
    c
}

fn ok(cmd: &mut Command) -> String {
    let out = cmd.output().unwrap();
    assert!(
        out.status.success(),
        "{cmd:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

fn fails(cmd: &mut Command) -> String {
    let out = cmd.output().unwrap();
    assert!(!out.status.success(), "{cmd:?} should fail");
    String::from_utf8(out.stderr).unwrap()
}

fn parse(path: &Path) -> MovieFile {
    let f = ChunkyFile::open(path).unwrap();
    let m = MovieFile::parse(&f).unwrap();
    assert!(m.warnings.is_empty(), "{:?}", m.warnings);
    m
}

#[test]
fn new_movie_without_content() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("empty.3mm");
    ok(bin()
        .env_remove("MM_CONTENT_DIR")
        .args(["new", "--title", "Empty"])
        .arg(&out));
    let m = parse(&out);
    assert_eq!(m.title, "Empty");
    assert!(m.scenes.is_empty());
    let info = ok(bin().env_remove("MM_CONTENT_DIR").arg("info").arg(&out));
    assert!(info.contains("title: Empty"), "{info}");
    // backgrounds need the content
    let err = fails(
        bin()
            .env_remove("MM_CONTENT_DIR")
            .args(["scene"])
            .arg(&out)
            .args(["add", "--bkgd", "0"]),
    );
    assert!(err.contains("needs the content"), "{err}");
    // a script error names the line
    let script = dir.path().join("bad.txt");
    std::fs::write(&script, "new\n\nscene frobnicate 1\n").unwrap();
    let err = fails(bin().env_remove("MM_CONTENT_DIR").arg("run").arg(&script));
    assert!(err.contains("line 3"), "{err}");
    // a script ending with unsaved changes fails unless they are saved or discarded
    std::fs::write(&script, "new A\ntitle B\n").unwrap();
    let err = fails(bin().env_remove("MM_CONTENT_DIR").arg("run").arg(&script));
    assert!(err.contains("unsaved changes"), "{err}");
    ok(bin()
        .env_remove("MM_CONTENT_DIR")
        .arg("run")
        .arg(&script)
        .arg("--discard"));
    let saved = dir.path().join("b.3mm");
    ok(bin()
        .env_remove("MM_CONTENT_DIR")
        .arg("run")
        .arg(&script)
        .arg("-o")
        .arg(&saved));
    assert_eq!(parse(&saved).title, "B");
}

const SCRIPT: &str = r#"
# three scenes, then some changes and an undo
new "Scripted"
scene add --bkgd 0 --cam 1
scene add --bkgd 6
scene add --bkgd 7 --cam 2
scene extend 0 24
scene cam 0 2 --frame 12
scene pause 0 18 click
scene transition 1 fade-black
scene extend 2 10
scene dup 0 --at 3
scene move 3 1
scene del 2
scene rename 0 "Street \"corner\""
title "Scripted movie"
scene extend 1 99
undo
redo 0
save OUT
"#;

fn run_script(dir: &Path, c: &str, name: &str) -> std::path::PathBuf {
    let out = dir.join(name);
    let script = dir.join(format!("{name}.txt"));
    std::fs::write(&script, SCRIPT.replace("OUT", &out.display().to_string())).unwrap();
    ok(bin().args(["--content", c, "run"]).arg(&script));
    out
}

#[test]
fn scripted_movie_saves_reopens_and_plays() {
    let Some(c) = content() else { return };
    let dir = tempfile::tempdir().unwrap();
    let out = run_script(dir.path(), &c, "a.3mm");
    let m = parse(&out);
    assert_eq!(m.title, "Scripted movie");
    let names: Vec<_> = m.scenes.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "Street \"corner\"",
            "MY-Street Background",
            "HH-Interior Background"
        ]
    );
    let s0 = &m.scenes[0];
    assert_eq!((s0.first_frame, s0.last_frame), (1, 24));
    let cams: Vec<_> = s0
        .frame_events
        .iter()
        .filter_map(|e| match e.kind {
            SceneEventKind::Camera(c) => Some((e.frame, c)),
            _ => None,
        })
        .collect();
    assert_eq!(cams, [(1, 1), (12, 2)]);
    assert!(
        s0.frame_events
            .iter()
            .any(|e| e.frame == 18 && e.kind == SceneEventKind::Pause(Wait::CLICK))
    );
    // the copy (scene 1) was made before the transition of the original HH scene
    assert_eq!(m.scenes[1].last_frame, 24, "the undone extend");
    assert_eq!(m.scenes[2].last_frame, 10);
    assert_eq!(m.scenes[2].transition, Transition::Dissolve);
    // every scene has a thumbnail
    assert!(m.scenes.iter().all(|s| s.thumbnail.is_some()));

    // plays to the end without warnings; the digest is stable
    let check = ok(bin().args(["--content", &c, "check"]).arg(&out));
    assert!(check.contains(" 0 warnings"), "{check}");
    let digest = check.split("digest ").nth(1).unwrap().trim().to_string();

    // the same script gives the same file
    let again = run_script(dir.path(), &c, "b.3mm");
    assert!(std::fs::read(&out).unwrap() == std::fs::read(&again).unwrap());

    // reopened and saved without changes: the same bytes; with a change: the same
    // pictures except what changed
    let copy = dir.path().join("c.3mm");
    ok(bin()
        .args(["--content", &c, "title"])
        .arg(&out)
        .arg("Scripted movie")
        .arg("-o")
        .arg(&copy));
    let check2 = ok(bin().args(["--content", &c, "check"]).arg(&copy));
    assert!(check2.contains(&digest), "{check} vs {check2}");
    let f1 = ChunkyFile::open(&out).unwrap();
    let f2 = ChunkyFile::open(&copy).unwrap();
    let d = mm_edit::semantic_diff(&f1, &f2).unwrap();
    assert!(d.is_empty(), "{d:?}");

    // the one-shot commands give the same movie as the script
    let one = dir.path().join("one.3mm");
    let steps: &[&[&str]] = &[
        &["add", "--bkgd", "0", "--cam", "1"],
        &["add", "--bkgd", "6"],
        &["add", "--bkgd", "7", "--cam", "2"],
        &["extend", "0", "24"],
        &["cam", "0", "2", "--frame", "12"],
        &["pause", "0", "18", "click"],
        &["transition", "1", "fade-black"],
        &["extend", "2", "10"],
        &["dup", "0", "--at", "3"],
        &["move", "3", "1"],
        &["del", "2"],
        &["rename", "0", "Street \"corner\""],
    ];
    ok(bin()
        .args(["--content", &c, "new", "--title", "Scripted movie"])
        .arg(&one));
    for s in steps {
        ok(bin().args(["--content", &c, "scene"]).arg(&one).args(*s));
    }
    let f3 = ChunkyFile::open(&one).unwrap();
    let d = mm_edit::semantic_diff(&f1, &f3).unwrap();
    assert!(d.is_empty(), "{d:?}");

    // thumbnails export
    let th = dir.path().join("thumbs");
    let list = ok(bin().arg("thumbs").arg(&out).arg(&th));
    assert_eq!(list.lines().count(), 3);
}

#[test]
fn bad_edits_are_refused() {
    let Some(c) = content() else { return };
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("m.3mm");
    ok(bin()
        .args(["--content", &c, "new", "--bkgd", "0"])
        .arg(&out));
    let before = std::fs::read(&out).unwrap();
    for args in [
        &["cam", "0", "99"][..],
        &["cam", "0", "1", "--frame", "5"],
        &["del", "3"],
        &["move", "0", "2"],
        &["add", "--bkgd", "no such background"],
    ] {
        fails(bin().args(["--content", &c, "scene"]).arg(&out).args(args));
        assert!(
            std::fs::read(&out).unwrap() == before,
            "{args:?} changed the file"
        );
    }
    // without the content the camera can't be checked: refused unless --force
    let err = fails(
        bin()
            .env_remove("MM_CONTENT_DIR")
            .arg("scene")
            .arg(&out)
            .args(["cam", "0", "99"]),
    );
    assert!(err.contains("--force"), "{err}");
    assert!(std::fs::read(&out).unwrap() == before);
    ok(bin()
        .env_remove("MM_CONTENT_DIR")
        .arg("scene")
        .arg(&out)
        .args(["cam", "0", "99", "--force"]));
    // and the player warns about the view the background doesn't have
    let err = fails(bin().args(["--content", &c, "check"]).arg(&out));
    assert!(err.contains("1 playback warnings"), "{err}");
    let lib = mm_content::Library::open_dir(&c).unwrap();
    let movie = mm_movie::Movie::load_bytes(&lib, std::fs::read(&out).unwrap()).unwrap();
    let mut p = mm_movie::play::Player::new(std::sync::Arc::new(movie), Default::default());
    for _ in p.by_ref() {}
    assert!(
        p.warnings().iter().any(|w| w.contains("has no camera 99")),
        "{:?}",
        p.warnings()
    );
}

const ACTOR_SCRIPT: &str = r#"
new "Actors"
scene add --bkgd "MY-Street Background" --cam 1
scene extend 0 40
actor add 0 Charlie --frame 1     # arid 0
actor action 0 0 "Walk Slowly"
actor costume 0 0 --cmid 8
actor add 0 Cube --frame 5 --at -2,-15   # arid 1
actor size 0 1 1.5
actor stretch 0 1 1 2 0.5
actor rotate 0 1 --y 45
actor rotate 0 1 --x 10 --hold --frame 8
actor freeze 0 0 --frame 10
actor unfreeze 0 0 --frame 12
actor exit 0 1 --frame 20
actor enter 0 1 --frame 25 --point 0
actor normalize 0 1 --frame 25
actor cut 0 1 --frame 30
actor add 0 Cube --frame 2         # arid 2
undo
actor rename 0 Charles
scene chop 0 35
save OUT
"#;

#[test]
fn scripted_actors_save_reopen_and_play() {
    let Some(c) = content() else { return };
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("actors.3mm");
    let script = dir.path().join("actors.txt");
    std::fs::write(
        &script,
        ACTOR_SCRIPT.replace("OUT", &out.display().to_string()),
    )
    .unwrap();
    ok(bin().args(["--content", &c, "run"]).arg(&script));
    let m = parse(&out);
    let names: Vec<_> = m
        .roll_call
        .iter()
        .map(|e| (e.arid, e.name.as_str()))
        .collect();
    assert_eq!(names, [(0, "Charles"), (1, "Cube")]);
    let s = &m.scenes[0];
    assert_eq!(s.last_frame, 35);
    assert_eq!(s.actors.len(), 2);
    assert!(s.actors.iter().all(|a| a.last_frame.unwrap() <= 35));
    let check = ok(bin().args(["--content", &c, "check"]).arg(&out));
    assert!(check.contains("35 pictures, 0 warnings"), "{check}");

    // The same edits as one-shot commands give the same movie.
    let one = dir.path().join("one.3mm");
    ok(bin()
        .args(["--content", &c, "new", "--title", "Actors"])
        .arg(&one));
    let scene: &[&[&str]] = &[
        &["add", "--bkgd", "MY-Street Background", "--cam", "1"],
        &["extend", "0", "40"],
    ];
    for st in scene {
        ok(bin().args(["--content", &c, "scene"]).arg(&one).args(*st));
    }
    let actor: &[&[&str]] = &[
        &["add", "0", "Charlie", "--frame", "1"],
        &["action", "0", "0", "Walk Slowly"],
        &["costume", "0", "0", "--cmid", "8"],
        &["add", "0", "Cube", "--frame", "5", "--at", "-2,-15"],
        &["size", "0", "1", "1.5"],
        &["stretch", "0", "1", "1", "2", "0.5"],
        &["rotate", "0", "1", "--y", "45"],
        &["rotate", "0", "1", "--x", "10", "--hold", "--frame", "8"],
        &["freeze", "0", "0", "--frame", "10"],
        &["unfreeze", "0", "0", "--frame", "12"],
        &["exit", "0", "1", "--frame", "20"],
        &["enter", "0", "1", "--frame", "25", "--point", "0"],
        &["normalize", "0", "1", "--frame", "25"],
        &["cut", "0", "1", "--frame", "30"],
        &["rename", "0", "Charles"],
    ];
    for st in actor {
        ok(bin().args(["--content", &c, "actor"]).arg(&one).args(*st));
    }
    ok(bin()
        .args(["--content", &c, "scene"])
        .arg(&one)
        .args(["chop", "0", "35"]));
    let f1 = ChunkyFile::open(&out).unwrap();
    let f2 = ChunkyFile::open(&one).unwrap();
    let d = mm_edit::semantic_diff(&f1, &f2).unwrap();
    assert!(d.is_empty(), "{d:?}");

    // Bad edits leave the file alone.
    let before = std::fs::read(&one).unwrap();
    fails(
        bin()
            .args(["--content", &c, "actor"])
            .arg(&one)
            .args(["size", "0", "9", "2"]),
    );
    fails(
        bin()
            .args(["--content", &c, "actor"])
            .arg(&one)
            .args(["action", "0", "0", "Moonwalk"]),
    );
    assert!(std::fs::read(&one).unwrap() == before);
}

const PATH_SCRIPT: &str = r#"
new "Paths"
scene add --bkgd "MY-Street Background" --cam 1
actor add 0 Charlie --frame 1
actor action 0 0 "Walk Slowly"
actor path record 0 0 --to 0,15 --to 10,15@2 --relative
actor path move 0 0 1,0,1 --frame 3
actor path move 0 0 -2,0 --subroute
actor path tweak 0 0 0,2,0 --frame 4 --ground
actor path record 0 0 --to -10,0 --relative --frame 6
actor path mouse 0 0 --at 0:0,0,0 --at 200:4,0,0 --at 400:8,0,0 --at 600:12,0,0 --relative --frame 9
save OUT
"#;

#[test]
fn scripted_paths_save_reopen_and_play() {
    let Some(c) = content() else { return };
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("paths.3mm");
    let script = dir.path().join("paths.txt");
    std::fs::write(
        &script,
        PATH_SCRIPT.replace("OUT", &out.display().to_string()),
    )
    .unwrap();
    ok(bin().args(["--content", &c, "run"]).arg(&script));
    let m = parse(&out);
    let s = &m.scenes[0];
    let a = &s.actors[0];
    assert!(a.route.len() > 10, "{:?}", a.route);
    assert!(s.last_frame >= a.last_frame.unwrap() && s.last_frame > 10);
    let check = ok(bin().args(["--content", &c, "check"]).arg(&out));
    assert!(check.contains(" 0 warnings"), "{check}");

    // The same edits as one-shot commands give the same movie.
    let one = dir.path().join("one.3mm");
    ok(bin()
        .args(["--content", &c, "new", "--title", "Paths"])
        .arg(&one));
    ok(bin().args(["--content", &c, "scene"]).arg(&one).args([
        "add",
        "--bkgd",
        "MY-Street Background",
        "--cam",
        "1",
    ]));
    let actor: &[&[&str]] = &[
        &["add", "0", "Charlie", "--frame", "1"],
        &["action", "0", "0", "Walk Slowly"],
        &[
            "path",
            "record",
            "0",
            "0",
            "--to",
            "0,15",
            "--to",
            "10,15@2",
            "--relative",
        ],
        &["path", "move", "0", "0", "1,0,1", "--frame", "3"],
        &["path", "move", "0", "0", "-2,0", "--subroute"],
        &[
            "path", "tweak", "0", "0", "0,2,0", "--frame", "4", "--ground",
        ],
        &[
            "path",
            "record",
            "0",
            "0",
            "--to",
            "-10,0",
            "--relative",
            "--frame",
            "6",
        ],
        &[
            "path",
            "mouse",
            "0",
            "0",
            "--at",
            "0:0,0,0",
            "--at",
            "200:4,0,0",
            "--at",
            "400:8,0,0",
            "--at",
            "600:12,0,0",
            "--relative",
            "--frame",
            "9",
        ],
    ];
    for st in actor {
        ok(bin().args(["--content", &c, "actor"]).arg(&one).args(*st));
    }
    let f1 = ChunkyFile::open(&out).unwrap();
    let f2 = ChunkyFile::open(&one).unwrap();
    let d = mm_edit::semantic_diff(&f1, &f2).unwrap();
    assert!(d.is_empty(), "{d:?}");

    // Bad path edits leave the file alone.
    let before = std::fs::read(&one).unwrap();
    for bad in [
        &["path", "record", "0", "7", "--to", "0,15"][..],
        &["path", "move", "0", "0", "1"],
        &["path", "record", "0", "0", "--to", "1,2@x"],
    ] {
        fails(bin().args(["--content", &c, "actor"]).arg(&one).args(bad));
    }
    assert!(std::fs::read(&one).unwrap() == before);
}

/// A WAVE file: a quarter second of a ramp, 8-bit mono at 22 050 Hz.
fn write_wav(path: &Path) {
    let data: Vec<u8> = (0..5512u32).map(|i| (i % 256) as u8).collect();
    let mut w = Vec::new();
    w.extend_from_slice(b"RIFF");
    w.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
    w.extend_from_slice(b"WAVEfmt ");
    w.extend_from_slice(&16u32.to_le_bytes());
    for v in [1u16, 1] {
        w.extend_from_slice(&v.to_le_bytes());
    }
    for v in [22_050u32, 22_050] {
        w.extend_from_slice(&v.to_le_bytes());
    }
    for v in [1u16, 8] {
        w.extend_from_slice(&v.to_le_bytes());
    }
    w.extend_from_slice(b"data");
    w.extend_from_slice(&(data.len() as u32).to_le_bytes());
    w.extend_from_slice(&data);
    std::fs::write(path, w).unwrap();
}

const SOUND_SCRIPT: &str = r#"
new "Sounds"
scene add --bkgd "MY-Street Background" --cam 1
scene extend 0 30
actor add 0 Charlie --frame 1
actor action 0 0 "Walk Slowly"
sound add 0 "funny moment 1" --loop
sound add 0 "baby laugh" --frame 5
sound add 0 "balloon blast 1" --frame 5 --queue
sound volume 0 effect 40 --frame 5
sound add 0 --wav WAV --name "Hello there" --frame 8
sound add 0 "balloon creak" --actor 0 --frame 3
sound add 0 "balloon blast 2" --actor 0 --match --frame 6
sound add 0 "Hello there" --actor 0 --frame 12 --volume 75
sound del 0 effect --actor 0 --match --frame 6
scene pause 0 8 sound
save OUT
"#;

#[test]
fn scripted_sounds_save_reopen_and_play() {
    let Some(c) = content() else { return };
    let dir = tempfile::tempdir().unwrap();
    let wav = dir.path().join("hello.wav");
    write_wav(&wav);
    let out = dir.path().join("sounds.3mm");
    let script = dir.path().join("sounds.txt");
    std::fs::write(
        &script,
        SOUND_SCRIPT
            .replace("OUT", &out.display().to_string())
            .replace("WAV", &wav.display().to_string()),
    )
    .unwrap();
    ok(bin().args(["--content", &c, "run"]).arg(&script));
    let m = parse(&out);
    assert_eq!(m.sounds.len(), 1);
    assert_eq!(m.sounds[0].info.name, "Hello there");
    let s = &m.scenes[0];
    let snd: Vec<_> = s
        .frame_events
        .iter()
        .filter_map(|e| match &e.kind {
            SceneEventKind::Sound(x) => Some((e.frame, x.sty.name(), x.sounds.len(), x.volume)),
            _ => None,
        })
        .collect();
    assert_eq!(
        snd,
        [
            (1, "music", 1, 52430),
            (5, "effect", 2, 0x6666),
            (8, "speech", 1, 0x10000)
        ]
    );
    assert_eq!(s.sounds.len(), 1, "the scene adopts the user sound");
    let a = &s.actors[0];
    let actor_sounds = a
        .events
        .iter()
        .filter(|e| matches!(e.kind, mm_movie::file::ActorEventKind::Sound(_)))
        .count();
    assert_eq!(actor_sounds, 2);
    let check = ok(bin().args(["--content", &c, "check"]).arg(&out));
    assert!(check.contains("30 pictures, 0 warnings"), "{check}");
    let list = ok(bin()
        .args(["--content", &c, "sound"])
        .arg(&out)
        .args(["list", "0", "--frame", "5"]));
    assert!(
        list.contains("scene effect: \"baby laugh\" then \"balloon blast 1\" volume 40%"),
        "{list}"
    );

    // The same edits as one-shot commands give the same movie.
    let one = dir.path().join("one.3mm");
    ok(bin()
        .args(["--content", &c, "new", "--title", "Sounds"])
        .arg(&one));
    for st in [
        &["add", "--bkgd", "MY-Street Background", "--cam", "1"][..],
        &["extend", "0", "30"],
    ] {
        ok(bin().args(["--content", &c, "scene"]).arg(&one).args(st));
    }
    ok(bin()
        .args(["--content", &c, "actor"])
        .arg(&one)
        .args(["add", "0", "Charlie", "--frame", "1"]));
    ok(bin()
        .args(["--content", &c, "actor"])
        .arg(&one)
        .args(["action", "0", "0", "Walk Slowly"]));
    let imported = ok(bin()
        .args(["--content", &c, "sound"])
        .arg(&one)
        .arg("import")
        .arg(&wav)
        .args(["--name", "Hello there"]));
    assert_eq!(imported.trim(), "user:0");
    let sounds: &[&[&str]] = &[
        &["add", "0", "funny moment 1", "--loop"],
        &["add", "0", "baby laugh", "--frame", "5"],
        &["add", "0", "balloon blast 1", "--frame", "5", "--queue"],
        &["volume", "0", "effect", "40", "--frame", "5"],
        &["add", "0", "user:0", "--frame", "8"],
        &["add", "0", "balloon creak", "--actor", "0", "--frame", "3"],
        &[
            "add",
            "0",
            "balloon blast 2",
            "--actor",
            "0",
            "--match",
            "--frame",
            "6",
        ],
        &[
            "add",
            "0",
            "Hello there",
            "--actor",
            "0",
            "--frame",
            "12",
            "--volume",
            "75",
        ],
        &[
            "del", "0", "effect", "--actor", "0", "--match", "--frame", "6",
        ],
    ];
    for st in sounds {
        ok(bin().args(["--content", &c, "sound"]).arg(&one).args(*st));
    }
    ok(bin()
        .args(["--content", &c, "scene"])
        .arg(&one)
        .args(["pause", "0", "8", "sound"]));
    let f1 = ChunkyFile::open(&out).unwrap();
    let f2 = ChunkyFile::open(&one).unwrap();
    let d = mm_edit::semantic_diff(&f1, &f2).unwrap();
    assert!(d.is_empty(), "{d:?}");

    // Bad edits leave the file alone.
    let before = std::fs::read(&one).unwrap();
    let bad: &[&[&str]] = &[
        &["add", "0", "funny moment 2", "--actor", "0"],
        &["add", "0", "no such sound"],
        &["del", "0", "speech", "--frame", "3"],
        &["volume", "0", "effect", "140", "--frame", "5"],
        &["add", "0", "baby laugh", "--type", "music", "--frame", "5"],
    ];
    for st in bad {
        fails(bin().args(["--content", &c, "sound"]).arg(&one).args(*st));
    }
    let not_wav = dir.path().join("x.wav");
    std::fs::write(&not_wav, b"MThd\0\0\0\x06\0\0\0\x01\0\x60").unwrap();
    let err = fails(
        bin()
            .args(["--content", &c, "sound"])
            .arg(&one)
            .arg("import")
            .arg(&not_wav),
    );
    assert!(err.contains("MIDI"), "{err}");
    assert!(std::fs::read(&one).unwrap() == before);

    // An MP3, by either name.
    for name in ["tune.mp3", "tune.wav"] {
        let mp3 = dir.path().join(name);
        let data = include_bytes!("../../../crates/mm-audio/tests/fixtures/id3-gapless.mp3");
        std::fs::write(&mp3, data).unwrap();
        ok(bin()
            .args(["sound"])
            .arg(&one)
            .args(["add", "0", "--frame", "2", "--wav"])
            .arg(&mp3));
        let movie = std::fs::read(&one).unwrap();
        assert!(movie.windows(name.len()).any(|w| w == name.as_bytes()));
    }
}

const TEXT_SCRIPT: &str = r#"
new "Text"
scene add --bkgd "MY-Street Background" --cam 1
scene extend 0 30
text add 0 "Once upon a time\nin a street" --frame 1
text format 0 0 --bold --italic --range 0..4
text format 0 0 --size 24 --color 35 --range 5..9
text format 0 0 --font Arial --range 18..20
text align 0 0 center --range 18..18
text move 0 0 20,20,300,150
text background 0 0 15
text add 0 "The End" --credits --frame 10
text set 0 1 "The End\n\nThanks for watching" --frame 10
text hide 0 0 20
text add 0 "gone" --frame 5
text del 0 2
save OUT
"#;

#[test]
fn scripted_text_boxes_save_reopen_and_play() {
    let Some(c) = content() else { return };
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("text.3mm");
    let script = dir.path().join("text.txt");
    std::fs::write(
        &script,
        TEXT_SCRIPT.replace("OUT", &out.display().to_string()),
    )
    .unwrap();
    ok(bin().args(["--content", &c, "run"]).arg(&script));
    let m = parse(&out);
    let s = &m.scenes[0];
    assert_eq!(s.text_boxes.len(), 2);
    let a = &s.text_boxes[0];
    assert_eq!(a.text.text, "Once upon a time\r\nin a street");
    assert_eq!(
        (a.first_frame, a.end_frame, a.rect, a.story),
        (1, 20, [20, 20, 300, 150], true)
    );
    assert_eq!(a.text.background, mm_movie::text::Acr::Index(15));
    let b = &s.text_boxes[1];
    assert_eq!((b.first_frame, b.story), (10, false));
    assert_eq!(b.text.text, "The End\r\n\r\nThanks for watching");
    let check = ok(bin().args(["--content", &c, "check"]).arg(&out));
    assert!(check.contains(" 0 warnings"), "{check}");
    let info = ok(bin().args(["--content", &c, "info"]).arg(&out));
    assert!(info.contains("text box 1 credits from frame 10"), "{info}");

    // The same edits as one-shot commands give the same movie.
    let one = dir.path().join("one.3mm");
    ok(bin()
        .args(["--content", &c, "new", "--title", "Text"])
        .arg(&one));
    for st in [
        &["add", "--bkgd", "MY-Street Background", "--cam", "1"][..],
        &["extend", "0", "30"],
    ] {
        ok(bin().args(["--content", &c, "scene"]).arg(&one).args(st));
    }
    let texts: &[&[&str]] = &[
        &["add", "0", "Once upon a time\\nin a street", "--frame", "1"],
        &["format", "0", "0", "--bold", "--italic", "--range", "0..4"],
        &[
            "format", "0", "0", "--size", "24", "--color", "35", "--range", "5..9",
        ],
        &["format", "0", "0", "--font", "Arial", "--range", "18..20"],
        &["align", "0", "0", "center", "--range", "18..18"],
        &["move", "0", "0", "20,20,300,150"],
        &["background", "0", "0", "15"],
        &["add", "0", "The End", "--credits", "--frame", "10"],
        &[
            "set",
            "0",
            "1",
            "The End\\n\\nThanks for watching",
            "--frame",
            "10",
        ],
        &["hide", "0", "0", "20"],
    ];
    for st in texts {
        ok(bin().args(["--content", &c, "text"]).arg(&one).args(*st));
    }
    let d = mm_edit::semantic_diff(
        &ChunkyFile::open(&out).unwrap(),
        &ChunkyFile::open(&one).unwrap(),
    )
    .unwrap();
    assert!(d.is_empty(), "{d:?}");

    // Bad edits leave the file alone.
    let before = std::fs::read(&one).unwrap();
    let bad: &[&[&str]] = &[
        &["move", "0", "0", "0,0,10,10"],
        &["set", "0", "0", "snowman \u{2603}"],
        &["format", "0", "0", "--size", "999"],
        &["format", "0", "0"],
        &["set", "0", "5", "x"],
        &["align", "0", "0", "left", "--range", "0..999"],
    ];
    for st in bad {
        fails(bin().args(["--content", &c, "text"]).arg(&one).args(*st));
    }
    assert!(std::fs::read(&one).unwrap() == before);
}

/// Copy and paste: within a script (the clipboard stays across `open`) and with
/// `mmedit paste` from one file into another; re-recording, motion fill, placing with
/// orientation and chopping back across actors.
#[test]
fn copy_paste_rerecord_and_chop_back() {
    let Some(c) = content() else { return };
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("a.3mm");
    let b = dir.path().join("b.3mm");
    let script = dir.path().join("clip.txt");
    std::fs::write(
        &script,
        format!(
            r#"new "From"
scene add --bkgd "MY-Street Background" --cam 1
scene extend 0 30
actor add 0 Charlie --frame 1
actor action 0 0 "Walk Slowly"
actor path record 0 0 --to 0,15 --relative
actor path record 0 0 --to 4,2 --to 0,6 --relative --rejoin --frame 3
actor path fill 0 0 --cels 2 --frame 2
text add 0 --frame 1
text set 0 0 "Hello"
save {a}
copy actor 0 0 --frame 2
paste --frame 5 --place 3,3
copy path 0 0 --frame 1
paste --frame 6 --onto 1
copy text 0 0
paste --frame 3
cut actor 0 1 --frame 8
copy scene 0
save {a}
new "To"
scene add --bkgd "MY-Street Background"
paste
actor path move 1 0 1,0,0 --subroute --orient
scene chop-back 1 4
save {b}
"#,
            a = a.display(),
            b = b.display()
        ),
    )
    .unwrap();
    let out = ok(bin().args(["--content", &c, "run"]).arg(&script));
    assert!(out.contains("copied actor"), "{out}");
    assert!(out.contains("path onto actor 1"), "{out}");
    assert!(out.contains("scene 1"), "{out}");
    let m = parse(&b);
    assert_eq!(m.scenes.len(), 2);
    assert_eq!(m.scenes[1].first_frame, 4);
    for f in [&a, &b] {
        let check = ok(bin().args(["--content", &c, "check"]).arg(f));
        assert!(check.contains(" 0 warnings"), "{check}");
    }
    // From one file into another.
    let pasted = dir.path().join("pasted.3mm");
    let out = ok(bin()
        .args(["--content", &c, "paste"])
        .arg(&b)
        .arg("--from")
        .arg(&a)
        .arg("-o")
        .arg(&pasted)
        .args(["--scene", "1", "--frame", "5", "actor", "0", "0"]));
    assert!(out.starts_with("actor "), "{out}");
    let m = parse(&pasted);
    assert!(m.roll_call.iter().any(|e| e.name.starts_with("Copy of ")));
    let check = ok(bin().args(["--content", &c, "check"]).arg(&pasted));
    assert!(check.contains(" 0 warnings"), "{check}");
    // A path needs an actor to go onto.
    fails(
        bin()
            .args(["--content", &c, "paste"])
            .arg(&b)
            .arg("--from")
            .arg(&a)
            .args(["path", "0", "0"]),
    );
}

/// `mmedit paste` takes where to paste after what it copies too (the documented form),
/// with `--from-frame` for the frame copied from; SPACE.3MM's scene 3, whose music is a
/// deleted sound, pastes from one file into another.
#[test]
fn paste_options_after_what_is_copied() {
    let Some(c) = content() else { return };
    let Some(movies) = std::env::var_os("MM_MOVIES_DIR") else {
        eprintln!("MM_MOVIES_DIR not set; skipping");
        return;
    };
    let Some(space) = std::fs::read_dir(&movies)
        .ok()
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .find(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.eq_ignore_ascii_case("SPACE.3MM"))
        })
    else {
        eprintln!("no SPACE.3MM in MM_MOVIES_DIR; skipping");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let to = dir.path().join("to.3mm");
    std::fs::copy(&space, &to).unwrap();
    let out = ok(bin()
        .args(["--content", &c, "paste"])
        .arg(&to)
        .arg("--from")
        .arg(&space)
        .args(["actor", "3", "16", "--scene", "1", "--frame", "4"]));
    assert_eq!(out.trim(), "actor 157");
    let m = parse(&to);
    let a = m.scenes[1]
        .actors
        .iter()
        .find(|a| a.arid == 157)
        .expect("pasted into scene 1");
    assert_eq!(a.first_frame, 4);
    // The frame copied from, and a place, after it.
    ok(bin()
        .args(["--content", &c, "paste"])
        .arg(&to)
        .arg("--from")
        .arg(&space)
        .args([
            "actor",
            "3",
            "16",
            "--from-frame",
            "30",
            "--scene",
            "2",
            "--frame",
            "5",
            "--place",
            "1,-2",
        ]));
    let m = parse(&to);
    assert!(m.scenes[2].actors.iter().any(|a| a.first_frame == 5));
    // A path onto an actor, the target options after it.
    let out = ok(bin()
        .args(["--content", &c, "paste"])
        .arg(&to)
        .arg("--from")
        .arg(&space)
        .args([
            "path", "3", "16", "--scene", "3", "--frame", "21", "--onto", "21",
        ]));
    assert_eq!(out.trim(), "path onto actor 21");
    // A scene with a deleted sound, into a new movie.
    let new = dir.path().join("new.3mm");
    ok(bin().args(["new", "--title", "New"]).arg(&new));
    let out = ok(bin()
        .args(["--content", &c, "paste"])
        .arg(&new)
        .arg("--from")
        .arg(&space)
        .args(["scene", "3"]));
    assert_eq!(out.trim(), "scene 0");
    let m = parse(&new);
    assert_eq!(m.scenes.len(), 1);
    let check = ok(bin().args(["--content", &c, "check"]).arg(&new));
    assert!(check.contains(" 0 warnings"), "{check}");
}

#[test]
fn content_pack_actor_records_its_product() {
    let Some(c) = content() else { return };
    let dir = tempfile::tempdir().unwrap();
    // An imported actor in a pack (`mmactor import`; docs/import.md).
    let glb = std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../crates/mm-gltf/tests/fixtures/robot.glb"),
    )
    .unwrap();
    let robot = mm_gltf::import(&glb, None, &mm_gltf::ImportOptions::default()).unwrap();
    let pack_dir = dir.path().join("Robots");
    let mut pack = mm_gltf::Pack::open_or_create(&pack_dir, Some("Robot Pack"), Some(345)).unwrap();
    pack.add(&robot.template, robot.kind).unwrap();
    pack.save().unwrap();

    let out = dir.path().join("robot.3mm");
    ok(bin()
        .args([
            "--content",
            &c,
            "new",
            "--title",
            "Robot",
            "--bkgd",
            "MY-Street Background",
            "--cam",
            "1",
        ])
        .arg(&out));
    let with = || {
        let mut cmd = bin();
        cmd.args(["--content", &c, "--content"]).arg(&pack_dir);
        cmd
    };
    ok(with().arg("actor").arg(&out).args(["add", "0", "Robot"]));
    ok(with()
        .arg("actor")
        .arg(&out)
        .args(["action", "0", "0", "Walk"]));
    ok(with().arg("actor").arg(&out).args([
        "path",
        "record",
        "0",
        "0",
        "--relative",
        "--to",
        "25,0",
    ]));
    // The movie's source list names the pack, as retail's TAGM::FMergeGstSource does.
    let m = parse(&out);
    assert!(
        m.sources.contains(&(345, "Robot Pack/Robots".to_string())),
        "{:?}",
        m.sources
    );
    let check = ok(with().arg("check").arg(&out));
    assert!(check.contains("16 pictures, 0 warnings"), "{check}");
    // MM_EXTRA_CONTENT works like --content.
    let check = ok(bin()
        .env("MM_EXTRA_CONTENT", &pack_dir)
        .args(["--content", &c, "check"])
        .arg(&out));
    assert!(check.contains("0 warnings"), "{check}");
    // Without the pack the product is named.
    let o = bin()
        .env_remove("MM_EXTRA_CONTENT")
        .args(["--content", &c, "check"])
        .arg(&out)
        .output()
        .unwrap();
    assert!(!o.status.success());
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    );
    assert!(said.contains("\"Robot Pack/Robots\" (sid 345)"), "{said}");
}

/// A room imported with `mmbkgd import` (docs/import.md) is a background like the shipped
/// ones: a new movie in it, the robot behind its cube, and `check` passes.
#[test]
fn imported_room_hosts_a_movie() {
    let Some(c) = content() else { return };
    let dir = tempfile::tempdir().unwrap();
    let fixtures =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../crates/mm-gltf/tests/fixtures");
    let pack_dir = dir.path().join("Rooms");
    let mut pack = mm_gltf::Pack::open_or_create(&pack_dir, Some("Room Pack"), Some(346)).unwrap();
    let room = std::fs::read(fixtures.join("room.glb")).unwrap();
    let room = mm_gltf::import_room(
        &room,
        None,
        &mm_gltf::RoomOptions {
            name: Some("Test Room".into()),
            ss: 1,
            ..mm_gltf::RoomOptions::default()
        },
    )
    .unwrap();
    pack.add_background(&room).unwrap();
    let robot = std::fs::read(fixtures.join("robot.glb")).unwrap();
    let robot = mm_gltf::import(&robot, None, &mm_gltf::ImportOptions::default()).unwrap();
    pack.add(&robot.template, robot.kind).unwrap();
    pack.save().unwrap();

    let with = || {
        let mut cmd = bin();
        cmd.args(["--content", &c, "--content"]).arg(&pack_dir);
        cmd
    };
    let out = dir.path().join("room.3mm");
    ok(with()
        .args([
            "new",
            "--title",
            "Room",
            "--bkgd",
            "Test Room Background",
            "--cam",
            "1",
        ])
        .arg(&out));
    // Behind the cube (it spans -5..5 in x and z), seen from the "Front" camera too.
    ok(with()
        .arg("actor")
        .arg(&out)
        .args(["add", "0", "Robot", "--at", "0,-15"]));
    ok(with().arg("scene").arg(&out).args(["cam", "0", "0"]));
    let m = parse(&out);
    assert!(
        m.sources.contains(&(346, "Room Pack/Rooms".to_string())),
        "{:?}",
        m.sources
    );
    let check = ok(with().arg("check").arg(&out));
    assert!(check.contains(" 0 warnings"), "{check}");
    // A room packed before every background got a BDS: retail doesn't open the movie
    // (BKGD::FAddTagsToTagl), so `check` says so and fails.
    let cn = pack_dir.join("Rooms.3cn");
    let mut doc = mm_chunky::ChunkyDoc::open(&cn).unwrap();
    let (bkgd, kids) = doc
        .chunks_with_tag(mm_core::ChunkTag::new(b"BKGD"))
        .map(|(id, c)| (id, c.kids.clone()))
        .next()
        .unwrap();
    let bds = kids
        .iter()
        .find(|k| k.id.tag == mm_core::ChunkTag::new(b"BDS "))
        .unwrap();
    doc.delete_child(bkgd, bds.id, bds.chid).unwrap();
    doc.save(&cn).unwrap();
    let err = fails(with().arg("check").arg(&out));
    assert!(
        err.contains("has no BDS") && err.contains("import the room again"),
        "{err}"
    );
    // Without the pack the background's product is named.
    let o = bin()
        .env_remove("MM_EXTRA_CONTENT")
        .args(["--content", &c, "check"])
        .arg(&out)
        .output()
        .unwrap();
    assert!(!o.status.success());
}

/// The Unreal-style FBX fixtures (`scripts/blender/unreal_fixtures.py`): the robot
/// placed in the room, walking, through a pack made from both FBX files.
#[test]
fn unreal_fbx_robot_walks_in_the_unreal_fbx_room() {
    let Some(c) = content() else { return };
    let dir = tempfile::tempdir().unwrap();
    let fixtures =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../crates/mm-gltf/tests/fixtures");
    let pack_dir = dir.path().join("Unreal");
    let mut pack =
        mm_gltf::Pack::open_or_create(&pack_dir, Some("Unreal Pack"), Some(347)).unwrap();
    let room = std::fs::read(fixtures.join("ue_room.fbx")).unwrap();
    let room = mm_gltf::import_room(
        &room,
        None,
        &mm_gltf::RoomOptions {
            name: Some("UE Room".into()),
            ss: 1,
            ..mm_gltf::RoomOptions::default()
        },
    )
    .unwrap();
    assert_eq!(room.view_names, ["Corner", "Front"]);
    pack.add_background(&room).unwrap();
    let robot = std::fs::read(fixtures.join("ue_robot.fbx")).unwrap();
    let robot = mm_gltf::import(&robot, None, &mm_gltf::ImportOptions::default()).unwrap();
    assert_eq!(robot.template.name, "UE Robot");
    pack.add(&robot.template, robot.kind).unwrap();
    pack.save().unwrap();

    let with = || {
        let mut cmd = bin();
        cmd.args(["--content", &c, "--content"]).arg(&pack_dir);
        cmd
    };
    let out = dir.path().join("ue.3mm");
    ok(with()
        .args([
            "new",
            "--title",
            "UE",
            "--bkgd",
            "UE Room Background",
            "--cam",
            "1",
        ])
        .arg(&out));
    ok(with().arg("actor").arg(&out).args(["add", "0", "UE Robot"]));
    ok(with()
        .arg("actor")
        .arg(&out)
        .args(["action", "0", "0", "Walk"]));
    ok(with().arg("actor").arg(&out).args([
        "path",
        "record",
        "0",
        "0",
        "--relative",
        "--to",
        "25,0",
    ]));
    let m = parse(&out);
    assert!(
        m.sources.contains(&(347, "Unreal Pack/Unreal".to_string())),
        "{:?}",
        m.sources
    );
    let check = ok(with().arg("check").arg(&out));
    assert!(check.contains(" 0 warnings"), "{check}");
}

#[test]
fn renamed_and_unregistered_packs() {
    let Some(c) = content() else { return };
    let dir = tempfile::tempdir().unwrap();
    let glb = std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../crates/mm-gltf/tests/fixtures/robot.glb"),
    )
    .unwrap();
    let robot = mm_gltf::import(&glb, None, &mm_gltf::ImportOptions::default()).unwrap();
    let made = dir.path().join("Robots");
    let mut pack = mm_gltf::Pack::open_or_create(&made, Some("Robot Pack"), Some(345)).unwrap();
    pack.add(&robot.template, robot.kind).unwrap();
    pack.save().unwrap();
    // Renamed: the pack's own products.tsv still registers it.
    let renamed = dir.path().join("my robots");
    std::fs::rename(&made, &renamed).unwrap();
    let out = dir.path().join("robot.3mm");
    ok(bin()
        .args([
            "--content",
            &c,
            "new",
            "--title",
            "Robot",
            "--bkgd",
            "MY-Street Background",
            "--cam",
            "1",
        ])
        .arg(&out));
    ok(bin()
        .args(["--content", &c, "--content"])
        .arg(&renamed)
        .arg("actor")
        .arg(&out)
        .args(["add", "0", "Robot"]));
    assert!(
        parse(&out)
            .sources
            .contains(&(345, "Robot Pack/Robots".to_string()))
    );
    // Without its products.tsv the product has no registration: refused, since the movie
    // could not find the actor again.
    std::fs::remove_file(renamed.join("products.tsv")).unwrap();
    let err = fails(
        bin()
            .args(["--content", &c, "--content"])
            .arg(&renamed)
            .arg("actor")
            .arg(&out)
            .args(["add", "0", "Robot"]),
    );
    assert!(err.contains("has no registration"), "{err}");
}
