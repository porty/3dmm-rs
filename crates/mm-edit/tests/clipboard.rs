//! Cut, copy and paste (milestone M10): actors, paths, text boxes and scenes, within a
//! movie and into another one (sounds, 3-D text and source titles carried along).
//! Every paste and cut undoes and redoes to the same saved bytes, keeps the invariants
//! and plays without warnings. Needs `MM_CONTENT_DIR` (and `MM_MOVIES_DIR` for the
//! sample test); skipped when unset.

mod common;

use std::sync::Arc;

use mm_content::{EntryKind, Library};
use mm_edit::clip::{COPY_OF, copy_name};
use mm_edit::diff::playback_digests;
use mm_edit::{
    ActorCommand, ActorEnv, ActorOp, BackgroundInfo, Clip, CutCommand, CutWhat, Editor, MovieDoc,
    PasteCommand, Pasted, PathCommand, PathInput, PathOp, PathPoint, Place, SaveOptions,
    SceneCommand, SoundCommand, SoundOp, SoundTarget, TextCommand, TextOp, TextTemplate,
};
use mm_movie::file::{ActorEventKind, ActorFile, SoundType, Xyz};
use mm_movie::{Movie, MovieFile};

const ONE: i32 = 0x10000;

fn library() -> Option<Library> {
    let Some(dir) = common::env_dir("MM_CONTENT_DIR") else {
        eprintln!("MM_CONTENT_DIR not set (absolute); skipping");
        return None;
    };
    Some(Library::open_dir(dir).unwrap())
}

fn bytes(doc: &MovieDoc) -> Vec<u8> {
    doc.to_bytes(&SaveOptions::default()).unwrap()
}

fn plays_clean(lib: &Library, b: &[u8]) {
    let (_, m) = MovieFile::from_bytes(b.to_vec()).unwrap();
    assert!(m.warnings.is_empty(), "{:?}", m.warnings);
    let reopened = MovieDoc::open(b.to_vec()).unwrap();
    assert!(bytes(&reopened) == b, "reopens to the same bytes");
    let movie = Arc::new(Movie::load_bytes(lib, b.to_vec()).unwrap());
    assert!(movie.warnings.is_empty(), "{:?}", movie.warnings);
    let (_, nwarn) = playback_digests(movie);
    assert_eq!(nwarn, 0, "playback warnings");
}

/// Run a command; check undo and redo by bytes, the invariants and playback.
fn run(lib: &Library, ed: &mut Editor, cmd: &mut dyn mm_edit::Command, what: &str) {
    let before = bytes(ed.doc());
    ed.run(cmd).unwrap_or_else(|e| panic!("{what}: {e}"));
    let after = bytes(ed.doc());
    assert!(after != before, "{what}: nothing changed");
    let problems = ed.doc().validate();
    assert!(problems.is_empty(), "{what}: {problems:?}");
    assert!(ed.undo());
    assert!(bytes(ed.doc()) == before, "{what}: undo");
    assert!(ed.redo());
    assert!(bytes(ed.doc()) == after, "{what}: redo");
    plays_clean(lib, &after);
}

fn actor(ed: &Editor, scene: usize, arid: i32) -> ActorFile {
    let s = ed.doc().scene(scene).unwrap();
    s.actors[s.actor_index(arid).unwrap()].actor.clone()
}

fn new_movie(lib: &Library, title: &str, bkgd: usize) -> Editor {
    let bkgd = lib.entries_of(EntryKind::Background).nth(bkgd).unwrap().tag;
    let bkgd = BackgroundInfo::from_library(lib, bkgd).unwrap();
    let mut ed = Editor::new(MovieDoc::new(title).unwrap());
    ed.run(&mut SceneCommand::Add {
        at: 0,
        background: bkgd,
        camera: 0,
    })
    .unwrap();
    ed.run(&mut SceneCommand::Extend {
        scene: 0,
        frame: 20,
    })
    .unwrap();
    ed
}

/// A walking actor that walked eight steps from frame 1; returns its arid.
fn walker(lib: &Library, env: &ActorEnv<'_>, ed: &mut Editor) -> i32 {
    let (template, anid) =
        lib.entries_of(EntryKind::Actor)
            .find_map(|e| {
                let b = env.body(ed.doc(), &e.tag).ok()?;
                let anid = b.template.actions.iter().position(|a| {
                    a.cels.len() > 2 && a.cels.iter().all(|c| c.distance > ONE / 2)
                })?;
                Some((e.tag, anid as i32))
            })
            .unwrap();
    let mut cmd = ActorCommand::new(
        env,
        0,
        1,
        ActorOp::Add {
            template,
            place: Place::At { x: 0, z: 0 },
        },
    );
    ed.run(&mut cmd).unwrap();
    let arid = cmd.arid.unwrap();
    ed.run(&mut ActorCommand::new(
        env,
        0,
        1,
        ActorOp::Action {
            arid,
            anid,
            cel: 0,
            freeze: false,
        },
    ))
    .unwrap();
    let (start, step) = ed.doc().actor_position(env, 0, 1, arid).unwrap();
    let step = step.unwrap();
    ed.run(&mut PathCommand::new(
        env,
        0,
        1,
        PathOp::Record {
            arid,
            input: PathInput::Points(vec![PathPoint {
                at: start.plus(Xyz::new(step * 3, 0, 8 * step)),
                hold: 0,
            }]),
            freeze: false,
            ground: true,
            rejoin: false,
            cycle: false,
        },
    ))
    .unwrap();
    arid
}

/// A WAVE of a short tone.
fn tone() -> Vec<u8> {
    let data: Vec<u8> = (0..4000)
        .map(|i| (128.0 + 60.0 * (i as f64 * 0.2).sin()) as u8)
        .collect();
    let mut w = Vec::new();
    w.extend_from_slice(b"RIFF");
    w.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
    w.extend_from_slice(b"WAVEfmt ");
    w.extend_from_slice(&16u32.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes());
    w.extend_from_slice(&11_025u32.to_le_bytes());
    w.extend_from_slice(&11_025u32.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes());
    w.extend_from_slice(&8u16.to_le_bytes());
    w.extend_from_slice(b"data");
    w.extend_from_slice(&(data.len() as u32).to_le_bytes());
    w.extend_from_slice(&data);
    w
}

#[test]
fn copy_name_keeps_copies() {
    assert_eq!(copy_name("Ben"), "Copy of Ben");
    assert_eq!(copy_name("Copy of Ben"), "Copy of Ben");
    assert!(COPY_OF.len() == 7);
}

#[test]
fn actors_paths_and_text_boxes_in_a_movie() {
    let Some(lib) = library() else { return };
    let env = ActorEnv::new(&lib).unwrap();
    let mut ed = new_movie(&lib, "Clips", 0);
    let a = walker(&lib, &env, &mut ed);
    let name = ed.doc().roll_call_entry(a).unwrap().name.clone();

    // Copy from frame 3 (the rest of the walk) and paste at frame 5.
    let clip = ed.doc().copy_actor(&env, 0, 3, a, false, false).unwrap();
    let Clip::Actor(c) = &clip else { panic!() };
    assert_eq!(c.name, format!("Copy of {name}"));
    let walked = actor(&ed, 0, a);
    assert_eq!(c.actor.route.len(), walked.route.len() - 2);
    let mut cmd = PasteCommand::new(Some(&env), 0, 5, clip.clone());
    run(&lib, &mut ed, &mut cmd, "paste actor");
    let Some(Pasted::Actor(b)) = cmd.pasted else {
        panic!()
    };
    assert_ne!(a, b);
    let copy = actor(&ed, 0, b);
    assert_eq!(copy.first_frame, 5);
    assert_eq!(ed.doc().roll_call_entry(b).unwrap().name, c.name);
    // The same walk from its new place: the same node-to-node distances.
    assert_eq!(copy.route.len(), c.actor.route.len());
    for (x, y) in copy.route.iter().zip(&c.actor.route) {
        assert_eq!(x.dwr, y.dwr);
    }
    // It lasts as long as the rest of the walk did.
    assert_eq!(
        copy.last_frame.unwrap() - copy.first_frame,
        walked.last_frame.unwrap() - 3
    );

    // The whole actor (Shift) from its first frame, pasted again: "Copy of" once.
    let clip = ed.doc().copy_actor(&env, 0, 5, b, true, false).unwrap();
    let Clip::Actor(c2) = &clip else { panic!() };
    assert_eq!(c2.name, c.name);
    let mut cmd = PasteCommand::new(Some(&env), 0, 2, clip);
    run(&lib, &mut ed, &mut cmd, "paste a copy");

    // A path: actor a's walk from frame 2 pasted onto the copy at frame 6.
    let clip = ed.doc().copy_actor(&env, 0, 2, a, false, true).unwrap();
    let Clip::Path(route) = &clip else { panic!() };
    assert_eq!(route.len(), walked.route.len() - 1);
    let before = actor(&ed, 0, b);
    let mut cmd = PasteCommand::new(Some(&env), 0, 6, clip.clone());
    cmd.onto = Some(b);
    run(&lib, &mut ed, &mut cmd, "paste path");
    let after = actor(&ed, 0, b);
    // Up to frame 6's node it is the same; then the pasted shape.
    let at = 1; // frame 6 is one node into the copy
    assert_eq!(after.route[..at], before.route[..at]);
    assert_eq!(after.route.len(), at + route.len());
    for k in 1..route.len() {
        let d = |r: &[mm_movie::file::RoutePoint], i: usize| {
            Xyz::new(
                r[i].xyz.x - r[i - 1].xyz.x,
                r[i].xyz.y - r[i - 1].xyz.y,
                r[i].xyz.z - r[i - 1].xyz.z,
            )
        };
        if k > 1 {
            assert_eq!(d(&after.route, at + k), d(route, k), "segment {k}");
        }
    }
    assert!(
        after
            .events
            .iter()
            .any(|e| e.rtel.irpt as usize == after.route.len() - 1
                && e.kind == ActorEventKind::Freeze(true))
    );
    // Without an actor to paste onto, a path is refused.
    let mut cmd = PasteCommand::new(Some(&env), 0, 6, clip);
    assert!(ed.run(&mut cmd).is_err());

    // A text box: typed, copied, pasted at frame 4 at the Studio's place.
    let mut cmd = TextCommand::new(
        0,
        1,
        TextOp::Add {
            rect: [20, 30, 220, 130],
            story: false,
        },
    );
    ed.run(&mut cmd).unwrap();
    let t = cmd.tbox.unwrap();
    ed.run(&mut TextCommand::new(
        0,
        1,
        TextOp::Text {
            tbox: t,
            range: None,
            text: "Hello, world".into(),
        },
    ))
    .unwrap();
    let clip = ed.doc().copy_text_box(0, t).unwrap();
    let mut cmd = PasteCommand::new(None, 0, 4, clip);
    run(&lib, &mut ed, &mut cmd, "paste text box");
    let Some(Pasted::TextBox(u)) = cmd.pasted else {
        panic!()
    };
    let s = ed.doc().scene(0).unwrap();
    let (orig, new) = (&s.tboxes[t].text_box, &s.tboxes[u].text_box);
    assert_eq!(new.rect, [177, 78, 377, 178]);
    assert_eq!(new.first_frame, 4);
    assert_eq!(new.text.text, orig.text.text);
    assert!(!new.story);

    // Cuts: the actor from frame 4 (off stage there), the text box (hidden), the scene.
    let mut cmd = CutCommand::new(
        Some(&env),
        0,
        4,
        CutWhat::Actor {
            arid: a,
            all: false,
        },
    );
    run(&lib, &mut ed, &mut cmd, "cut actor");
    assert!(matches!(cmd.clip, Some(Clip::Actor(_))));
    let cut = actor(&ed, 0, a);
    assert!(cut.events.iter().any(|e| e.kind == ActorEventKind::Remove));
    let mut cmd = CutCommand::new(None, 0, 6, CutWhat::TextBox(t));
    run(&lib, &mut ed, &mut cmd, "cut text box");
    assert_eq!(ed.doc().scene(0).unwrap().tboxes[t].text_box.end_frame, 6);
    // The cut actor pasted back.
    let mut cmd = PasteCommand::new(Some(&env), 0, 4, cmd_clip(&ed, &env, a));
    run(&lib, &mut ed, &mut cmd, "paste the cut");
    // A scene: copied, then pasted at the end (a duplicate with the same cast).
    let clip = ed.doc().copy_scene(Some(&env), 0).unwrap();
    let mut cmd = PasteCommand::new(Some(&env), 1, 0, clip);
    run(&lib, &mut ed, &mut cmd, "paste scene");
    assert_eq!(ed.doc().scene_count(), 2);
    assert_eq!(
        ed.doc().scene_arids(1).unwrap(),
        ed.doc().scene_arids(0).unwrap()
    );
    let mut cmd = CutCommand::new(Some(&env), 1, 0, CutWhat::Scene);
    run(&lib, &mut ed, &mut cmd, "cut scene");
    assert_eq!(ed.doc().scene_count(), 1);
}

fn cmd_clip(ed: &Editor, env: &ActorEnv<'_>, arid: i32) -> Clip {
    ed.doc().copy_actor(env, 0, 1, arid, true, false).unwrap()
}

#[test]
fn paste_into_another_movie() {
    let Some(lib) = library() else { return };
    let env = ActorEnv::new(&lib).unwrap();
    let mut a = new_movie(&lib, "From", 0);
    let walker_a = walker(&lib, &env, &mut a);
    // An imported sound on the walker, one in the scene, and a 3-D text actor.
    let mut cmd = SoundCommand::new(
        Some(&env),
        0,
        1,
        SoundOp::Import {
            name: "Tone".into(),
            sty: SoundType::Effect,
            file: tone().into(),
            pcm: false,
        },
    );
    a.run(&mut cmd).unwrap();
    let tone_tag = a.doc().sounds()[0].id;
    let tag = mm_core::Tag::new(mm_core::SID_USE_CRF, tone_tag.tag, tone_tag.number);
    for target in [
        SoundTarget::Actor {
            arid: walker_a,
            motion_match: false,
        },
        SoundTarget::Scene,
    ] {
        a.run(&mut SoundCommand::new(
            Some(&env),
            0,
            2,
            SoundOp::Add {
                target,
                sound: tag,
                looping: false,
                queue: false,
                volume: None,
                sty: None,
            },
        ))
        .unwrap();
    }
    let font = lib.entries_of(EntryKind::Font).next().unwrap().tag;
    let mut cmd = ActorCommand::new(
        &env,
        0,
        3,
        ActorOp::AddText {
            text: TextTemplate {
                text: "Hello".into(),
                shape: 1,
                font,
            },
            material: None,
            place: Place::default(),
        },
    );
    a.run(&mut cmd).unwrap();
    let text_a = cmd.arid.unwrap();
    // Saved and reopened, so the sound and the template are chunks of the file.
    let a = Editor::new(MovieDoc::open(bytes(a.doc())).unwrap());

    let mut b = new_movie(&lib, "To", 1);
    let _ = walker(&lib, &env, &mut b);
    let arid_lim = b.doc().arid_lim();

    // The walker with its sound.
    let clip = a
        .doc()
        .copy_actor(&env, 0, 1, walker_a, true, false)
        .unwrap();
    let Clip::Actor(c) = &clip else { panic!() };
    assert_eq!(c.carry.sounds.len(), 1);
    let mut cmd = PasteCommand::new(Some(&env), 0, 2, clip);
    run(&lib, &mut b, &mut cmd, "paste actor with sound");
    let Some(Pasted::Actor(w)) = cmd.pasted else {
        panic!()
    };
    assert_eq!(b.doc().sounds().len(), 1);
    assert_eq!(b.doc().sounds()[0].info.name, "Tone");
    let new_tag = b.doc().sounds()[0].id.number;
    assert!(actor(&b, 0, w).events.iter().any(|e| matches!(
        &e.kind,
        ActorEventKind::Sound(s) if s.tag.cno == new_tag && s.tag.sid == mm_core::SID_USE_CRF
    )));

    // The 3-D text: a new template in this movie with the same text.
    let clip = a
        .doc()
        .copy_actor(&env, 0, 3, text_a, false, false)
        .unwrap();
    let mut cmd = PasteCommand::new(Some(&env), 0, 1, clip);
    run(&lib, &mut b, &mut cmd, "paste 3-D text");
    let Some(Pasted::Actor(t)) = cmd.pasted else {
        panic!()
    };
    let tmpl = actor(&b, 0, t).template;
    assert_eq!(
        b.doc().text_template_info(&env, &tmpl).unwrap().text,
        "Hello"
    );

    // The whole scene: its actors get new arids above the movie's, the sound and the
    // template come along (again: the clip carries its own).
    let clip = a.doc().copy_scene(Some(&env), 0).unwrap();
    let sounds_before = b.doc().sounds().len();
    let lim = b.doc().arid_lim();
    let mut cmd = PasteCommand::new(Some(&env), 1, 0, clip);
    run(&lib, &mut b, &mut cmd, "paste scene");
    assert_eq!(b.doc().scene_count(), 2);
    let arids = b.doc().scene_arids(1).unwrap();
    assert!(arids.iter().all(|&x| x >= lim), "{arids:?} {lim}");
    assert_eq!(b.doc().sounds().len(), sounds_before + 1);
    assert!(b.doc().arid_lim() >= lim + a.doc().arid_lim());
    assert!(arid_lim < lim);
    for x in arids {
        assert!(b.doc().roll_call_entry(x).is_some());
    }
}

/// Every sample's first scene, and its first actor, pasted into a new movie: the
/// movie saves, reopens and plays without warnings.
#[test]
fn sample_scenes_and_actors_into_a_new_movie() {
    let (Some(samples), Some(lib)) = (common::samples(), library()) else {
        return;
    };
    let env = ActorEnv::new(&lib).unwrap();
    let (mut scenes, mut actors) = (0, 0);
    for (name, data) in &samples {
        let src = MovieDoc::open(data.clone()).unwrap();
        if src.scene_count() == 0 {
            continue;
        }
        let mut ed = new_movie(&lib, "Pasted", 0);
        let clip = match src.copy_scene(Some(&env), 0) {
            Ok(c) => c,
            Err(e) => {
                eprintln!("{name}: scene not copied: {e}");
                continue;
            }
        };
        let mut cmd = PasteCommand::new(Some(&env), 1, 0, clip);
        let before = bytes(ed.doc());
        ed.run(&mut cmd).unwrap_or_else(|e| panic!("{name}: {e}"));
        let after = bytes(ed.doc());
        assert!(
            ed.doc().validate().is_empty(),
            "{name}: {:?}",
            ed.doc().validate()
        );
        assert!(ed.undo());
        assert!(bytes(ed.doc()) == before, "{name}: undo");
        assert!(ed.redo());
        assert!(bytes(ed.doc()) == after, "{name}: redo");
        plays_clean(&lib, &after);
        scenes += 1;
        // Its first actor at its first frame into the new movie's first scene.
        let mut s = src.clone();
        let Ok(sd) = s.open_scene(0) else { continue };
        let Some(ad) = sd.actors.first() else {
            continue;
        };
        let (arid, frame) = (ad.actor.arid, ad.actor.first_frame);
        let clip = match src.copy_actor(&env, 0, frame, arid, true, false) {
            Ok(c) => c,
            Err(e) => {
                eprintln!("{name}: actor {arid} not copied: {e}");
                continue;
            }
        };
        let mut cmd = PasteCommand::new(Some(&env), 0, 1, clip);
        ed.run(&mut cmd)
            .unwrap_or_else(|e| panic!("{name} actor {arid}: {e}"));
        assert!(ed.doc().validate().is_empty(), "{name}");
        plays_clean(&lib, &bytes(ed.doc()));
        actors += 1;
    }
    eprintln!("pasted {scenes} sample scenes and {actors} actors into new movies");
    assert!(scenes > 0);
}
