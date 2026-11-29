//! Actor operations (editor milestone M3) on a movie made from the content: every
//! operation undoes and redoes to the same saved bytes, the invariants hold, and the
//! result decodes, saves, reopens and plays without warnings. Needs `MM_CONTENT_DIR`;
//! skipped when unset.

mod common;

use std::sync::Arc;

use mm_content::{EntryKind, Library};
use mm_edit::diff::playback_digests;
use mm_edit::{
    ActorCommand, ActorEnv, ActorOp, BackgroundInfo, Costume, Editor, MovieDoc, Place, SaveOptions,
    SceneCommand,
};
use mm_movie::file::{ActorEventKind, ActorFile};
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

/// Run a command; check undo and redo by bytes, and the invariants.
fn run(ed: &mut Editor, cmd: &mut dyn mm_edit::Command, what: &str) {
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
}

fn actor(ed: &Editor, arid: i32) -> &ActorFile {
    let s = ed.doc().scene(0).unwrap();
    &s.actors[s.actor_index(arid).unwrap()].actor
}

fn kinds(a: &ActorFile) -> Vec<&'static str> {
    a.events.iter().map(|e| e.kind.name()).collect()
}

/// Play saved bytes: no load or playback warnings.
fn plays_clean(lib: &Library, b: &[u8]) -> usize {
    let (_, m) = MovieFile::from_bytes(b.to_vec()).unwrap();
    assert!(m.warnings.is_empty(), "{:?}", m.warnings);
    let movie = Arc::new(Movie::load_bytes(lib, b.to_vec()).unwrap());
    assert!(movie.warnings.is_empty(), "{:?}", movie.warnings);
    let (pics, nwarn) = playback_digests(movie);
    assert_eq!(nwarn, 0, "playback warnings");
    pics.len()
}

#[test]
fn actor_operations_undo_save_and_play() {
    let Some(lib) = library() else { return };
    let env = ActorEnv::new(&lib).unwrap();
    let bkgd = lib.entries_of(EntryKind::Background).next().unwrap().tag;
    let bkgd = BackgroundInfo::from_library(&lib, bkgd).unwrap();
    let mut ed = Editor::new(MovieDoc::new("Actors").unwrap());
    let mut add = SceneCommand::Add {
        at: 0,
        background: bkgd,
        camera: 0,
    };
    ed.run(&mut add).unwrap();
    ed.run(&mut SceneCommand::Extend {
        scene: 0,
        frame: 60,
    })
    .unwrap();

    // An actor with several actions and costumes, and a prop.
    let template = lib
        .entries_of(EntryKind::Actor)
        .find(|e| {
            env.body(ed.doc(), &e.tag).is_ok_and(|b| {
                b.template.actions.len() > 3 && b.template.costumes.iter().any(|c| c.len() > 1)
            })
        })
        .expect("an actor template")
        .tag;
    let prop = lib.entries_of(EntryKind::Prop).next().expect("a prop").tag;
    let body = env.body(ed.doc(), &template).unwrap();

    let mut cmd = ActorCommand::new(
        &env,
        0,
        1,
        ActorOp::Add {
            template,
            place: Place::default(),
        },
    );
    run(&mut ed, &mut cmd, "add actor");
    let arid = cmd.arid.unwrap();
    assert_eq!(arid, 0);
    assert_eq!(kinds(actor(&ed, arid)), ["add", "action", "freeze", "step"]);
    let rc = ed.doc().roll_call_entry(arid).unwrap();
    assert_eq!((rc.ref_count, rc.browser_flags), (1, 0));
    assert_eq!(rc.name, body.name());

    let mut cmd = ActorCommand::new(
        &env,
        0,
        5,
        ActorOp::Add {
            template: prop,
            place: Place::At {
                x: 3 * ONE,
                z: -10 * ONE,
            },
        },
    );
    run(&mut ed, &mut cmd, "add prop");
    let prop_arid = cmd.arid.unwrap();
    assert_eq!(
        ed.doc().roll_call_entry(prop_arid).unwrap().browser_flags,
        1
    );
    {
        let s = ed.doc().scene(0).unwrap();
        // FAddActrCore inserts the newest actor's start event first.
        assert!(matches!(s.start[0].kind, mm_edit::StartKind::Actor(1)));
        let a = actor(&ed, prop_arid);
        assert_eq!(a.first_frame, 5);
        let ActorEventKind::Add { offset, .. } = a.events[0].kind else {
            panic!()
        };
        assert_eq!((offset.x, offset.y, offset.z), (3 * ONE, 0, -10 * ONE));
    }

    // A moving action (one with a step) and a costume per kind.
    let anid = body
        .template
        .actions
        .iter()
        .enumerate()
        .skip(1)
        .find(|(_, a)| a.cels.iter().any(|c| c.distance != 0))
        .map_or(1, |(i, _)| i) as i32;
    let set = body
        .template
        .costumes
        .iter()
        .position(|c| c.len() > 1)
        .unwrap();
    let cmid = body.template.costumes[set][1] as i32;
    let material = lib.entries_of(EntryKind::Material).next().unwrap().tag;
    let ops: Vec<(i32, ActorOp)> = vec![
        (
            1,
            ActorOp::Action {
                arid,
                anid,
                cel: 0,
                freeze: false,
            },
        ),
        (
            1,
            ActorOp::Costume {
                arid,
                costume: Costume::Custom(cmid),
            },
        ),
        (
            1,
            ActorOp::Costume {
                arid,
                costume: Costume::Generic { set: 0, material },
            },
        ),
        (
            1,
            ActorOp::Rotate {
                arid,
                x: 0,
                y: 0x2000,
                z: 0,
                forward: true,
            },
        ),
        (
            1,
            ActorOp::Rotate {
                arid,
                x: 0x0800,
                y: 0,
                z: 0x0400,
                forward: false,
            },
        ),
        (
            1,
            ActorOp::Size {
                arid,
                factor: ONE * 3 / 2,
            },
        ),
        (
            1,
            ActorOp::Stretch {
                arid,
                x: ONE,
                y: ONE * 2,
                z: ONE / 2,
            },
        ),
        (8, ActorOp::Freeze { arid, frozen: true }),
        (
            12,
            ActorOp::Freeze {
                arid,
                frozen: false,
            },
        ),
        (
            14,
            ActorOp::Normalize {
                arid,
                size: true,
                rotate: true,
            },
        ),
        (20, ActorOp::RemoveFromStage { arid }),
        (
            25,
            ActorOp::AddOnStage {
                arid,
                place: Place::Point(0),
            },
        ),
        (
            30,
            ActorOp::Action {
                arid,
                anid: 0,
                cel: 2,
                freeze: true,
            },
        ),
        (
            40,
            ActorOp::DeleteForward {
                arid: prop_arid,
                all: false,
            },
        ),
        (
            1,
            ActorOp::Rename {
                arid,
                name: "Star".into(),
            },
        ),
    ];
    for (frame, op) in ops {
        let what = format!("{op:?} at {frame}");
        run(&mut ed, &mut ActorCommand::new(&env, 0, frame, op), &what);
    }
    let a = actor(&ed, arid);
    let adds = a
        .events
        .iter()
        .filter(|e| matches!(e.kind, ActorEventKind::Add { .. }))
        .count();
    assert_eq!(adds, 2, "{:?}", kinds(a));
    assert!(a.events.iter().any(|e| e.kind == ActorEventKind::Remove));
    assert_eq!(ed.doc().roll_call_entry(arid).unwrap().name, "Star");
    assert!(
        a.events
            .iter()
            .any(|e| matches!(e.kind, ActorEventKind::Action { anid: x, .. } if x == anid))
    );

    // Saved: decodes, plays, reopens to the same bytes.
    let saved = bytes(ed.doc());
    let pictures = plays_clean(&lib, &saved);
    assert_eq!(pictures, 60);
    let mut reopened = MovieDoc::open(saved.clone()).unwrap();
    assert!(bytes(&reopened) == saved);
    assert!(reopened.validate().is_empty());
    reopened.mark_scene_dirty(0).unwrap();
    assert!(
        mm_edit::semantic_diff(
            &mm_chunky::ChunkyFile::from_bytes(saved.clone()).unwrap(),
            &mm_chunky::ChunkyFile::from_bytes(bytes(&reopened)).unwrap()
        )
        .unwrap()
        .is_empty()
    );

    // Deleting the actor leaves the roll call entry unreferenced, dropped on save.
    run(
        &mut ed,
        &mut ActorCommand::new(&env, 0, 1, ActorOp::Delete { arid }),
        "delete",
    );
    assert_eq!(ed.doc().roll_call_entry(arid).unwrap().ref_count, 0);
    let saved = bytes(ed.doc());
    let (_, m) = MovieFile::from_bytes(saved.clone()).unwrap();
    assert!(m.roll_call.iter().all(|e| e.arid != arid));
    plays_clean(&lib, &saved);

    // Bring the prop into a second scene from the roll call.
    let mut add = SceneCommand::Add {
        at: 1,
        background: BackgroundInfo::from_library(
            &lib,
            lib.entries_of(EntryKind::Background).next().unwrap().tag,
        )
        .unwrap(),
        camera: 0,
    };
    ed.run(&mut add).unwrap();
    run(
        &mut ed,
        &mut ActorCommand::new(
            &env,
            1,
            1,
            ActorOp::AddFromRollCall {
                arid: prop_arid,
                place: Place::default(),
            },
        ),
        "roll call",
    );
    assert_eq!(ed.doc().roll_call_entry(prop_arid).unwrap().ref_count, 2);
    plays_clean(&lib, &bytes(ed.doc()));

    // Chopping the scene cuts the prop's path (SCEN::FChopCore).
    run(
        &mut ed,
        &mut ActorCommand::new(&env, 0, 30, ActorOp::Chop),
        "chop",
    );
    let s = ed.doc().scene(0).unwrap();
    assert_eq!(s.last_frame, 30);
    let p = &s.actors[s.actor_index(prop_arid).unwrap()].actor;
    assert_eq!(p.last_frame, Some(30));
    assert!(p.events.iter().all(|e| e.frame <= 30));
    plays_clean(&lib, &bytes(ed.doc()));

    // Failing operations change nothing.
    let before = bytes(ed.doc());
    for op in [
        ActorOp::Action {
            arid: prop_arid,
            anid: 999,
            cel: 0,
            freeze: false,
        },
        ActorOp::Size {
            arid: 77,
            factor: ONE,
        },
        ActorOp::AddFromRollCall {
            arid: prop_arid,
            place: Place::default(),
        },
    ] {
        assert!(ed.run(&mut ActorCommand::new(&env, 1, 1, op)).is_err());
        assert!(bytes(ed.doc()) == before);
    }
}
