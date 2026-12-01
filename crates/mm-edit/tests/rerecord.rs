//! Path edits of milestone M10 on a movie made from the content: re-recording that
//! rejoins the old path (`FEndRecord` with `_fRejoin`), re-recording from the end of a
//! path (`BUG1961`), motion fill and Ctrl cel cycling with the record tool, the place
//! tool's orientation (`FMoveRoute` with `fmafOrient`), and chopping a scene back
//! across actors (`ACTR::DeleteBackCore`). Every command undoes and redoes to the same
//! saved bytes, the invariants hold, and the movie plays without warnings. Needs
//! `MM_CONTENT_DIR`; skipped when unset.

mod common;

use std::sync::Arc;

use mm_content::{EntryKind, Library};
use mm_edit::diff::playback_digests;
use mm_edit::path::fill_input;
use mm_edit::{
    ActorCommand, ActorEnv, ActorOp, BackgroundInfo, Editor, MovieDoc, PathCommand, PathInput,
    PathOp, PathPoint, Place, SaveOptions, SceneCommand,
};
use mm_movie::file::{ActorEventKind, ActorFile, Xyz};
use mm_movie::fixed::length3;
use mm_movie::play::actor::MoveScope;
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

fn actor(ed: &Editor, arid: i32) -> ActorFile {
    let s = ed.doc().scene(0).unwrap();
    s.actors[s.actor_index(arid).unwrap()].actor.clone()
}

fn plays_clean(lib: &Library, b: &[u8]) {
    let (_, m) = MovieFile::from_bytes(b.to_vec()).unwrap();
    assert!(m.warnings.is_empty(), "{:?}", m.warnings);
    let movie = Arc::new(Movie::load_bytes(lib, b.to_vec()).unwrap());
    assert!(movie.warnings.is_empty(), "{:?}", movie.warnings);
    let (_, nwarn) = playback_digests(movie);
    assert_eq!(nwarn, 0, "playback warnings");
}

fn xyz(x: f64, y: f64, z: f64) -> Xyz {
    let f = |v: f64| (v * 65536.0).round() as i32;
    Xyz::new(f(x), f(y), f(z))
}

fn dist(p: Xyz, q: Xyz) -> i32 {
    let d = p.plus(Xyz::new(-q.x, -q.y, -q.z));
    length3(d.x, d.y, d.z)
}

/// A movie with one scene and a walking actor that walked ten steps ahead from frame 1;
/// returns the editor, the env's arid, the step and the end frame.
fn walked<'l>(lib: &'l Library, env: &ActorEnv<'l>) -> (Editor, i32, i32, i32) {
    let bkgd = lib.entries_of(EntryKind::Background).next().unwrap().tag;
    let bkgd = BackgroundInfo::from_library(lib, bkgd).unwrap();
    let mut ed = Editor::new(MovieDoc::new("Rerecord").unwrap());
    ed.run(&mut SceneCommand::Add {
        at: 0,
        background: bkgd,
        camera: 0,
    })
    .unwrap();
    ed.run(&mut SceneCommand::Extend { scene: 0, frame: 5 })
        .unwrap();
    let (template, anid) =
        lib.entries_of(EntryKind::Actor)
            .find_map(|e| {
                let b = env.body(ed.doc(), &e.tag).ok()?;
                let anid = b.template.actions.iter().position(|a| {
                    a.cels.len() > 2 && a.cels.iter().all(|c| c.distance > ONE / 2)
                })?;
                Some((e.tag, anid as i32))
            })
            .expect("a walking actor");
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
    let mut cmd = PathCommand::new(
        env,
        0,
        1,
        PathOp::Record {
            arid,
            input: PathInput::Points(vec![PathPoint {
                at: start.plus(Xyz::new(0, 0, 10 * step + step / 2)),
                hold: 0,
            }]),
            freeze: false,
            ground: true,
            rejoin: false,
            cycle: false,
        },
    );
    ed.run(&mut cmd).unwrap();
    (ed, arid, step, cmd.end.unwrap())
}

#[test]
fn rerecord_rejoins_the_old_path() {
    let Some(lib) = library() else { return };
    let env = ActorEnv::new(&lib).unwrap();
    let (mut ed, arid, step, end) = walked(&lib, &env);
    let old = actor(&ed, arid);
    assert!(old.route.len() >= 6, "{:?}", old.route);
    // From frame 2, a detour to the side that comes back near the old path ahead.
    let at = 2;
    let (here, _) = ed.doc().actor_position(&env, 0, at, arid).unwrap();
    let side = here.plus(Xyz::new(2 * step, 0, step));
    let back = here.plus(Xyz::new(step / 4, 0, 4 * step));
    let op = PathOp::Record {
        arid,
        input: PathInput::Points(vec![
            PathPoint { at: side, hold: 0 },
            PathPoint { at: back, hold: 0 },
        ]),
        freeze: false,
        ground: true,
        rejoin: true,
        cycle: false,
    };
    assert_eq!(op.label(), "Re-record Path");
    let mut cmd = PathCommand::new(&env, 0, at, op);
    run(&lib, &mut ed, &mut cmd, "re-record with rejoin");
    let new = actor(&ed, arid);
    // The old start is kept, the old end too: the path joined it again.
    assert_eq!(new.route[0], old.route[0]);
    assert_eq!(new.route.last(), old.route.last());
    // No node of the new path is an end except the last.
    let ends = new.route.iter().filter(|r| r.dwr == 0).count();
    assert_eq!(ends, 1, "{:?}", new.route);
    // The detour went sideways.
    let origin = new.origin;
    assert!(
        new.route
            .iter()
            .any(|r| (r.xyz.x + origin.x - here.x).abs() > ONE),
        "{:?}",
        new.route
    );
    // Events stay on the route, the end-of-path freeze is kept.
    for e in &new.events {
        assert!((e.rtel.irpt as usize) < new.route.len());
    }
    assert!(
        new.events
            .iter()
            .any(|e| e.kind == ActorEventKind::Freeze(true))
    );
    // The recording ended where it rejoined: the actor goes on along the old path.
    let last = new.last_frame.unwrap();
    assert!(last > cmd.end.unwrap(), "{last} {:?}", cmd.end);
    // Fewer nodes than the old path plus the detour: the old ones in between went.
    assert!(new.route.len() < old.route.len() + 4, "{:?}", new.route);
    let _ = end;
}

#[test]
fn rerecord_from_the_end_ends_the_path() {
    let Some(lib) = library() else { return };
    let env = ActorEnv::new(&lib).unwrap();
    let (mut ed, arid, _, end) = walked(&lib, &env);
    let (here, _) = ed.doc().actor_position(&env, 0, end, arid).unwrap();
    let mut cmd = PathCommand::new(
        &env,
        0,
        end,
        PathOp::Record {
            arid,
            input: PathInput::Points(vec![PathPoint {
                at: here.plus(xyz(5.0, 0.0, 0.0)),
                hold: 0,
            }]),
            freeze: false,
            ground: true,
            rejoin: true,
            cycle: false,
        },
    );
    run(&lib, &mut ed, &mut cmd, "re-record at the end");
    let a = actor(&ed, arid);
    assert_eq!(a.route.last().unwrap().dwr, 0);
    let stop = cmd.end.unwrap();
    let tail: Vec<_> = a.events.iter().filter(|e| e.frame == stop).collect();
    assert!(tail.iter().any(|e| e.kind == ActorEventKind::Freeze(true)));
    assert!(tail.iter().any(|e| e.kind == ActorEventKind::Step(0)));
}

#[test]
fn motion_fill_and_cel_cycling() {
    let Some(lib) = library() else { return };
    let env = ActorEnv::new(&lib).unwrap();
    let (mut ed, arid, _, _) = walked(&lib, &env);
    let before = actor(&ed, arid);
    // A click with the record tool at the end of the path: the action is set again,
    // the end-of-path freeze put back; nothing else changes the path.
    let at = before.last_frame.unwrap();
    let mut cmd = PathCommand::new(
        &env,
        0,
        at,
        PathOp::Record {
            arid,
            input: fill_input(0),
            freeze: false,
            ground: false,
            rejoin: false,
            cycle: false,
        },
    );
    ed.run(&mut cmd).unwrap();
    let a = actor(&ed, arid);
    assert_eq!(a.route, before.route);
    assert!(ed.doc().validate().is_empty());
    assert!(ed.undo());
    // Ctrl held at frame 2 for three steps: the cel goes on by three.
    let at = 2;
    let mut cmd = PathCommand::new(
        &env,
        0,
        at,
        PathOp::Record {
            arid,
            input: fill_input(3),
            freeze: false,
            ground: false,
            rejoin: false,
            cycle: true,
        },
    );
    run(&lib, &mut ed, &mut cmd, "cycle cels");
    let a = actor(&ed, arid);
    assert_eq!(a.route, before.route);
    let cels: Vec<i32> = a
        .events
        .iter()
        .filter(|e| e.frame == at)
        .filter_map(|e| match e.kind {
            ActorEventKind::Action { cel, .. } => Some(cel),
            _ => None,
        })
        .collect();
    assert_eq!(cels.len(), 1, "{:?}", a.events);
    let old_cel = before
        .events
        .iter()
        .filter(|e| e.frame <= 1)
        .find_map(|e| match e.kind {
            ActorEventKind::Action { cel, .. } => Some(cel),
            _ => None,
        })
        .unwrap();
    // The cel the actor was at in frame 2 (one step on), plus three.
    assert_eq!(cels[0], old_cel + 1 + 3);
}

#[test]
fn place_tool_orients_the_actor() {
    let Some(lib) = library() else { return };
    let env = ActorEnv::new(&lib).unwrap();
    let (mut ed, arid, _, _) = walked(&lib, &env);
    // A new actor, placed with a drag to the right.
    let template = actor(&ed, arid).template;
    let mut cmd = ActorCommand::new(
        &env,
        0,
        3,
        ActorOp::Add {
            template,
            place: Place::At { x: 0, z: 0 },
        },
    );
    ed.run(&mut cmd).unwrap();
    let b = cmd.arid.unwrap();
    let (p0, _) = ed.doc().actor_position(&env, 0, 3, b).unwrap();
    let rot = |a: &ActorFile| match a.events[0].kind {
        ActorEventKind::Add { rotation, .. } => rotation,
        _ => panic!(),
    };
    let r0 = rot(&actor(&ed, b));
    for i in 0..3 {
        let mut cmd = PathCommand::new(
            &env,
            0,
            3,
            PathOp::Move {
                arid: b,
                delta: xyz(1.0, 0.0, 0.0),
                scope: MoveScope::Subroute,
                ground: true,
                orient: true,
            },
        );
        run(&lib, &mut ed, &mut cmd, &format!("place drag {i}"));
    }
    let a = actor(&ed, b);
    let r1 = rot(&a);
    assert_ne!(r0[1], r1[1], "the yaw turned towards +x");
    // Facing +x is a quarter turn (0x4000); each move goes part of the way.
    let toward = |r: u16| {
        (i32::from(r) - 0x4000)
            .rem_euclid(0x10000)
            .min((0x4000 - i32::from(r)).rem_euclid(0x10000))
    };
    assert!(toward(r1[1]) < toward(r0[1]));
    // It moved, but less than the 3 units dragged (it turned on the way).
    let (p1, _) = ed.doc().actor_position(&env, 0, 3, b).unwrap();
    let moved = dist(p0, p1);
    assert!(moved > 0 && moved <= 3 * ONE, "{moved}");
    // Only at the frame it entered.
    let mut cmd = PathCommand::new(
        &env,
        0,
        4,
        PathOp::Move {
            arid: b,
            delta: xyz(1.0, 0.0, 0.0),
            scope: MoveScope::Subroute,
            ground: true,
            orient: true,
        },
    );
    assert!(ed.run(&mut cmd).is_err());
}

#[test]
fn chop_back_across_actors() {
    let Some(lib) = library() else { return };
    let env = ActorEnv::new(&lib).unwrap();
    let (mut ed, arid, _, end) = walked(&lib, &env);
    let at = 3;
    let (here, _) = ed.doc().actor_position(&env, 0, at, arid).unwrap();
    let before = bytes(ed.doc());
    let mut cmd = ActorCommand::new(&env, 0, at, ActorOp::ChopBack);
    run(&lib, &mut ed, &mut cmd, "chop back");
    let s = ed.doc().scene(0).unwrap();
    assert_eq!(s.first_frame, at);
    let a = actor(&ed, arid);
    assert_eq!(a.first_frame, at);
    assert_eq!(a.last_frame, Some(end));
    // The actor starts where it was at that frame.
    let (now, _) = ed.doc().actor_position(&env, 0, at, arid).unwrap();
    assert!(dist(here, now) <= 2, "{here:?} {now:?}");
    assert!(a.events.iter().all(|e| e.frame >= at));
    // Past the end of the actor: it stands at its last place from the cut.
    let mut ed2 = Editor::new(MovieDoc::open(before).unwrap());
    let mut cmd = ActorCommand::new(&env, 0, end, ActorOp::ChopBack);
    run(&lib, &mut ed2, &mut cmd, "chop back at the end");
    let a = actor(&ed2, arid);
    assert_eq!(a.route.len(), 1);
    assert_eq!(a.first_frame, end);
}
