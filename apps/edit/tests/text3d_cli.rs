//! `mmedit actor text3d`: a script making and changing 3-D text actors equals the same
//! one-shot commands, plays without warnings, and bad edits leave the file alone. Needs
//! `MM_CONTENT_DIR`; skipped when unset.

use std::process::Command;

use mm_chunky::ChunkyFile;
use mm_movie::MovieFile;

fn bin() -> Command {
    Command::new(env!("CARGO_BIN_EXE_mmedit"))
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

const SCRIPT: &str = r#"
new "Words"
scene add --bkgd "MY-Street Background" --cam 1
scene extend 0 20
actor text3d add 0 "Hello World" --frame 1
actor text3d add 0 Arch --shape arch --font Placard --material 25346 --frame 2 --at 0,-10
actor action 0 1 "word rotate Y"
actor text3d edit 0 0 --text "Goodbye" --shape circle-y --frame 3
actor text3d edit 0 1 --material 25349
actor path move 0 2 0,5,0 --subroute
save OUT
"#;

#[test]
fn scripted_text3d_saves_reopens_and_plays() {
    let Ok(c) = std::env::var("MM_CONTENT_DIR") else {
        eprintln!("MM_CONTENT_DIR not set; skipping");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("words.3mm");
    let script = dir.path().join("words.txt");
    std::fs::write(&script, SCRIPT.replace("OUT", &out.display().to_string())).unwrap();
    let log = ok(bin().args(["--content", &c, "run"]).arg(&script));
    assert!(log.contains("actor 2"), "{log}");
    let f = ChunkyFile::open(&out).unwrap();
    let m = MovieFile::parse(&f).unwrap();
    assert!(m.warnings.is_empty(), "{:?}", m.warnings);
    // The changed actor is a new roll-call entry; the old one is dropped at 0.
    let names: Vec<_> = m
        .roll_call
        .iter()
        .map(|e| (e.arid, e.name.as_str(), e.ref_count, e.browser_flags))
        .collect();
    assert_eq!(names, [(1, "Arch", 1, 3), (2, "Goodbye", 1, 3)]);
    // The templates the ACTRs adopted: (text, shape).
    let tmpl = mm_core::ChunkTag::new(b"TMPL");
    let mut texts: Vec<(String, i32)> = f
        .chunks_with_tag(tmpl)
        .map(|c| {
            let info = mm_movie::tdt::TdtInfo::load(&f, c.id).unwrap();
            (c.name.clone().unwrap_or_default(), info.shape)
        })
        .collect();
    texts.sort();
    assert_eq!(texts, [("Arch".into(), 1), ("Goodbye".into(), 2)]);
    let check = ok(bin().args(["--content", &c, "check"]).arg(&out));
    assert!(check.contains("20 pictures, 0 warnings"), "{check}");

    // The same edits as one-shot commands give the same movie.
    let one = dir.path().join("one.3mm");
    ok(bin()
        .args(["--content", &c, "new", "--title", "Words"])
        .arg(&one));
    for st in [
        &["add", "--bkgd", "MY-Street Background", "--cam", "1"][..],
        &["extend", "0", "20"],
    ] {
        ok(bin().args(["--content", &c, "scene"]).arg(&one).args(st));
    }
    let steps: &[&[&str]] = &[
        &["text3d", "add", "0", "Hello World", "--frame", "1"],
        &[
            "text3d",
            "add",
            "0",
            "Arch",
            "--shape",
            "arch",
            "--font",
            "Placard",
            "--material",
            "25346",
            "--frame",
            "2",
            "--at",
            "0,-10",
        ],
        &["action", "0", "1", "word rotate Y"],
        &[
            "text3d", "edit", "0", "0", "--text", "Goodbye", "--shape", "circle-y", "--frame", "3",
        ],
        &["text3d", "edit", "0", "1", "--material", "25349"],
        &["path", "move", "0", "2", "0,5,0", "--subroute"],
    ];
    for st in steps {
        ok(bin().args(["--content", &c, "actor"]).arg(&one).args(*st));
    }
    let f2 = ChunkyFile::open(&one).unwrap();
    let d = mm_edit::semantic_diff(&f, &f2).unwrap();
    assert!(d.is_empty(), "{d:?}");

    // Bad edits leave the file alone.
    let before = std::fs::read(&one).unwrap();
    for bad in [
        &["text3d", "add", "0", "   "][..],
        &["text3d", "add", "0", "x", "--shape", "spiral"],
        &["text3d", "add", "0", "x", "--font", "Wingdings"],
        &["text3d", "add", "0", &"y".repeat(51)],
        &["text3d", "edit", "0", "7", "--text", "nobody"],
        &["text3d", "edit", "0", "2", "--material", "Tartan"],
    ] {
        fails(bin().args(["--content", &c, "actor"]).arg(&one).args(bad));
    }
    assert!(std::fs::read(&one).unwrap() == before);
    // Blank text deletes the actor.
    ok(bin()
        .args(["--content", &c, "actor"])
        .arg(&one)
        .args(["text3d", "edit", "0", "2", "--text", " "]));
    let m = MovieFile::parse(&ChunkyFile::open(&one).unwrap()).unwrap();
    assert_eq!(m.scenes[0].actors.len(), 1);
}
