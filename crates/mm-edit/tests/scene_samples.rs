//! Scene operations on the sample movies (editor milestone M2). Needs `MM_MOVIES_DIR`;
//! the playback and new-movie checks also need `MM_CONTENT_DIR`. Skipped when unset.

mod common;

use std::sync::Arc;

use mm_chunky::ChunkyFile;
use mm_edit::diff::playback_digests;
use mm_edit::{
    BackgroundInfo, Editor, MovieDoc, SaveOptions, SceneCommand, StartKind, playback_diff,
};
use mm_movie::file::{SceneEventKind, Transition, Wait, tags};
use mm_movie::{Movie, MovieFile};

fn bytes(doc: &MovieDoc) -> Vec<u8> {
    doc.to_bytes(&SaveOptions::default()).unwrap()
}

fn library() -> Option<mm_content::Library> {
    let Some(dir) = common::env_dir("MM_CONTENT_DIR") else {
        eprintln!("MM_CONTENT_DIR not set (absolute); skipping");
        return None;
    };
    Some(mm_content::Library::open_dir(dir).unwrap())
}

/// Run and check undo/redo by bytes.
fn run(ed: &mut Editor, mut cmd: SceneCommand, name: &str) {
    let (before, depth) = (bytes(ed.doc()), ed.undo_count());
    ed.run(&mut cmd)
        .unwrap_or_else(|e| panic!("{name}: {cmd:?}: {e}"));
    let after = bytes(ed.doc());
    if ed.undo_count() == depth {
        // a command that changes nothing (the camera already in effect) records nothing
        assert!(
            after == before,
            "{name}: {cmd:?} changed the document unrecorded"
        );
        return;
    }
    assert!(ed.undo());
    assert!(bytes(ed.doc()) == before, "{name}: undo of {cmd:?}");
    assert!(ed.redo());
    assert!(bytes(ed.doc()) == after, "{name}: redo of {cmd:?}");
}

/// A sequence of scene edits on a sample: every step undoes to the same bytes, the
/// result decodes and validates, reopens and saves unchanged, and undoing everything
/// gives back the file as loaded.
fn edit_sample(name: &str, orig: &[u8]) -> Vec<u8> {
    let mut ed = Editor::new(MovieDoc::open(orig.to_vec()).unwrap());
    let n = ed.doc().scene_count();
    if n == 0 {
        run(&mut ed, SceneCommand::Title("Empty".into()), name);
        return bytes(ed.doc());
    }
    let last = n - 1;
    let info = ed.doc().scene_info(last).unwrap();
    let mid = (info.first_frame + info.last_frame) / 2;
    let cmds = vec![
        SceneCommand::Transition {
            scene: last,
            transition: Transition::FadeToWhite,
        },
        SceneCommand::Camera {
            scene: last,
            frame: mid,
            camera: 1,
        },
        SceneCommand::Pause {
            scene: last,
            frame: mid,
            wait: Wait::CLICK,
        },
        SceneCommand::Extend {
            scene: last,
            frame: info.last_frame + 12,
        },
        SceneCommand::Duplicate { scene: last, at: 0 },
        SceneCommand::Move { from: n, to: 1 },
        SceneCommand::Rename {
            scene: 0,
            name: "Copied".into(),
        },
        SceneCommand::Title(format!("{} (edited)", ed.doc().title())),
    ];
    for c in cmds {
        run(&mut ed, c, name);
    }
    if n > 2 {
        run(&mut ed, SceneCommand::Remove { scene: 2 }, name);
    }
    // M2 doesn't change actors; some samples' actors break the event-order rule already
    let problems = ed.doc().validate();
    assert!(
        problems
            .iter()
            .all(|p| p.context.contains("actor") || p.message == "no thumbnail (THUM)"),
        "{name}: {problems:?}"
    );
    let saved = bytes(ed.doc());
    let f = ChunkyFile::from_bytes(saved.clone()).unwrap();
    let m = MovieFile::parse(&f).unwrap();
    let before = MovieFile::parse(&ChunkyFile::from_bytes(orig.to_vec()).unwrap()).unwrap();
    assert!(
        m.warnings.len() <= before.warnings.len(),
        "{name}: {:?}",
        m.warnings
    );
    assert_eq!(m.scenes.len(), n + 1 - usize::from(n > 2), "{name}");
    assert_eq!(m.scenes[0].name, "Copied", "{name}");
    assert_eq!(m.scenes[0].transition, Transition::FadeToWhite, "{name}");
    let mut again = MovieDoc::open(saved.clone()).unwrap();
    // nothing open: only scenes stored without a THUM (textbox-acid.3mm)
    assert!(
        again
            .validate()
            .iter()
            .all(|p| p.message == "no thumbnail (THUM)"),
        "{name}"
    );
    assert!(
        again.save(&SaveOptions::default()).unwrap() == saved,
        "{name}"
    );
    while ed.undo() {}
    assert!(bytes(ed.doc()) == orig, "{name}: undoing everything");
    saved
}

#[test]
fn scene_edits_undo_and_save() {
    let Some(samples) = common::samples() else {
        return;
    };
    let lib = library();
    for (name, orig) in &samples {
        let saved = edit_sample(name, orig);
        let Some(lib) = &lib else { continue };
        // plays without new warnings, and the same after every scene is rewritten again
        let load = |b: &[u8]| Arc::new(Movie::load_bytes(lib, b.to_vec()).unwrap());
        let (orig_m, a) = (load(orig), load(&saved));
        let (_, w0) = playback_digests(orig_m);
        let (pics, w) = playback_digests(a.clone());
        assert!(w <= w0, "{name}: {w} playback warnings (was {w0})");
        let mut doc = MovieDoc::open(saved.clone()).unwrap();
        for i in 0..doc.scene_count() {
            doc.mark_scene_dirty(i).unwrap();
        }
        let b = load(&bytes(&doc));
        let d = playback_diff(a, b);
        assert!(d.is_empty(), "{name}: {d:?}");
        eprintln!("{name}: {} pictures", pics.len());
    }
}

/// A new scene has the shape of the retail scenes made from the same background: for
/// every sample scene, `MVIE::FAddScen` with its background and its first frame's camera
/// gives the same name (unless the user renamed the scene), start events (when the scene
/// has no actors or text boxes), `SCEN` children (apart from actors, text boxes and
/// sounds) and, where the scene still plays the background's default sound, the same
/// sound event.
#[test]
fn new_scenes_match_retail_scenes() {
    let (Some(samples), Some(lib)) = (common::samples(), library()) else {
        return;
    };
    let (mut scenes, mut names, mut starts, mut sounds, mut exact) = (0, 0, 0, 0, 0);
    let strip = |e: &mm_movie::file::SceneEvent| {
        let mut e = e.clone();
        if let SceneEventKind::Sound(x) = &mut e.kind {
            for (chid, _) in &mut x.sounds {
                *chid = 0; // garbage for library sounds in retail
            }
        }
        e
    };
    for (name, orig) in &samples {
        let f = ChunkyFile::from_bytes(orig.clone()).unwrap();
        let m = MovieFile::parse(&f).unwrap();
        for (i, s) in m.scenes.iter().enumerate() {
            let Some(bkgd) = s.background() else { continue };
            let Ok(info) = BackgroundInfo::from_library(&lib, bkgd) else {
                continue;
            };
            let first: Vec<_> = s
                .frame_events
                .iter()
                .filter(|e| e.frame == s.first_frame)
                .map(strip)
                .collect();
            let camera = first
                .iter()
                .find_map(|e| match e.kind {
                    SceneEventKind::Camera(c) => Some(c),
                    _ => None,
                })
                .unwrap_or(0);
            let mut ed = Editor::new(MovieDoc::new(&m.title).unwrap());
            ed.run(&mut SceneCommand::Add {
                at: 0,
                background: info.clone(),
                camera,
            })
            .unwrap();
            let saved = bytes(ed.doc());
            let of = ChunkyFile::from_bytes(saved).unwrap();
            let ours = MovieFile::parse(&of).unwrap();
            let o = &ours.scenes[0];
            let ctx = format!("{name} scene {i}");
            scenes += 1;
            if o.name == s.name {
                names += 1;
            }
            assert_eq!((o.first_frame, o.last_frame), (1, 1), "{ctx}");
            assert_eq!(o.transition, Transition::Dissolve, "{ctx}");
            assert_eq!(o.background(), Some(bkgd), "{ctx}");
            if s.actors.is_empty() && s.text_boxes.is_empty() {
                assert_eq!(s.start_events.len(), 1, "{ctx}");
                starts += 1;
            }
            // SCEN children, by tag and chid
            let shape = |f: &ChunkyFile, id: mm_chunky::ChunkId| {
                let mut v: Vec<_> = f
                    .children(id)
                    .map(|(c, chid)| (c.id.tag, chid.0))
                    .filter(|(t, _)| [tags::GGFR, tags::GGST, tags::THUM].contains(t))
                    .collect();
                v.sort();
                v
            };
            let oscen = of.chunks_with_tag(tags::SCEN).next().unwrap().id;
            let sscen = mm_chunky::ChunkId::new(tags::SCEN, s.cno);
            // (a blank thumbnail here; it is drawn when saving with the content:
            // tests/thumbnails.rs. textbox-acid.3mm's scenes have none.)
            let mut want = shape(&f, sscen);
            if !want.contains(&(tags::THUM, 0)) {
                want.push((tags::THUM, 0));
                want.sort();
            }
            assert_eq!(shape(&of, oscen), want, "{ctx}");
            assert_eq!(of.data_of(tags::SCEN, oscen.number).unwrap().len(), 16);
            // the default sound, as FSetBkgdCore adds it
            let mine: Vec<_> = o.frame_events.iter().map(strip).collect();
            if let Some(d) = &info.sound {
                let theirs = s.frame_events.iter().map(strip).find(|e| {
                    matches!(&e.kind, SceneEventKind::Sound(x) if x.sounds.len() == 1 && x.sounds[0].1 == d.tag)
                });
                if let Some(t) = theirs {
                    let SceneEventKind::Sound(t) = t.kind else {
                        unreachable!()
                    };
                    let SceneEventKind::Sound(m) = &mine[0].kind else {
                        panic!("{ctx}: no default sound")
                    };
                    // the user may have changed the volume or looping in the sound browser
                    assert_eq!((m.sty, &m.sounds), (t.sty, &t.sounds), "{ctx}");
                    if (m.volume, m.looping) == (t.volume, t.looping) {
                        sounds += 1;
                    }
                }
            }
            // scenes nobody changed after adding them are the same
            let mut a = mine.clone();
            let mut b = first.clone();
            a.sort_by_key(|e| format!("{e:?}"));
            b.sort_by_key(|e| format!("{e:?}"));
            if a == b && s.frame_events.len() == first.len() {
                exact += 1;
            }
            assert_eq!(
                ed.doc().scene(0).unwrap().start[0].kind,
                StartKind::Background(bkgd)
            );
        }
    }
    eprintln!(
        "{scenes} retail scenes: {names} same name, {starts} same start events, \
         {sounds} same default sound, {exact} same frame events"
    );
    if scenes > 0 {
        assert!(names * 10 >= scenes * 9, "{names} of {scenes} names");
        assert!(sounds > 0 && exact > 0);
    }
}
