//! Path operations (editor milestone M4) on a movie made from the content: recording
//! from clicked points, from mouse samples and in place, re-recording from a frame,
//! moving and tweaking. Every command undoes and redoes to the same saved bytes, the
//! invariants hold, and the movie plays without warnings. Needs `MM_CONTENT_DIR`;
//! skipped when unset.

mod common;

use std::sync::Arc;

use mm_content::{EntryKind, Library};
use mm_edit::diff::playback_digests;
use mm_edit::path::FRAME_MS;
use mm_edit::{
    ActorCommand, ActorEnv, ActorOp, BackgroundInfo, Editor, MouseSample, MovieDoc, PathCommand,
    PathInput, PathOp, PathPoint, Place, SaveOptions, SceneCommand,
};
use mm_movie::file::{ActorEventKind, ActorFile, DWR_NIL, Xyz};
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

fn actor(ed: &Editor, arid: i32) -> ActorFile {
    let s = ed.doc().scene(0).unwrap();
    s.actors[s.actor_index(arid).unwrap()].actor.clone()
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

fn plus(a: Xyz, b: Xyz) -> Xyz {
    a.plus(b)
}

fn xyz(x: f64, y: f64, z: f64) -> Xyz {
    let f = |v: f64| (v * 65536.0).round() as i32;
    Xyz::new(f(x), f(y), f(z))
}

/// Every segment of the recorded part is one step long: its `dwr` is the cel's step
/// and the distance between the nodes is that, to the rounding of `BrsDiv`/`BrsMul`
/// (which grows with how far ahead the mouse was).
fn check_steps(a: &ActorFile, from: usize) {
    for w in a.route[from..].windows(2) {
        let d = w[1]
            .xyz
            .plus(Xyz::new(-w[0].xyz.x, -w[0].xyz.y, -w[0].xyz.z));
        let len = length3(d.x, d.y, d.z);
        assert!(w[0].dwr > 0, "{:?}", a.route);
        assert!(
            (len - w[0].dwr).abs() <= 64,
            "segment {len} vs dwr {}",
            w[0].dwr
        );
    }
    assert_eq!(a.route.last().unwrap().dwr, 0);
}

#[test]
fn record_move_tweak_undo_and_play() {
    let Some(lib) = library() else { return };
    let env = ActorEnv::new(&lib).unwrap();
    let bkgd = lib.entries_of(EntryKind::Background).next().unwrap().tag;
    let bkgd = BackgroundInfo::from_library(&lib, bkgd).unwrap();
    let mut ed = Editor::new(MovieDoc::new("Paths").unwrap());
    ed.run(&mut SceneCommand::Add {
        at: 0,
        background: bkgd,
        camera: 0,
    })
    .unwrap();
    ed.run(&mut SceneCommand::Extend { scene: 0, frame: 5 })
        .unwrap();

    // An actor with an action whose every cel moves.
    let (template, anid) =
        lib.entries_of(EntryKind::Actor)
            .find_map(|e| {
                let b = env.body(ed.doc(), &e.tag).ok()?;
                let anid = b.template.actions.iter().position(|a| {
                    a.cels.len() > 1 && a.cels.iter().all(|c| c.distance > ONE / 2)
                })?;
                Some((e.tag, anid as i32))
            })
            .expect("a walking actor");
    let mut cmd = ActorCommand::new(
        &env,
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
        &env,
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
    let (start, step) = ed.doc().actor_position(&env, 0, 1, arid).unwrap();
    let step = step.expect("the action moves");

    // Clicked points: 20 units ahead, then 15 to the side, standing 3 frames there.
    let p1 = plus(start, xyz(0.0, 0.0, 20.0));
    let p2 = plus(p1, xyz(15.0, 0.0, 0.0));
    let points = vec![PathPoint { at: p1, hold: 0 }, PathPoint { at: p2, hold: 3 }];
    let op = PathOp::Record {
        arid,
        input: PathInput::Points(points.clone()),
        freeze: false,
        ground: true,
        cycle: false,
        rejoin: false,
    };
    let mut cmd = PathCommand::new(&env, 0, 1, op);
    run(&mut ed, &mut cmd, "record points");
    let end = cmd.end.unwrap();
    let a = actor(&ed, arid);
    assert!(a.route.len() > 5, "{:?}", a.route);
    check_steps(&a, 0);
    // One node a frame, then the stand.
    assert_eq!(end, 1 + (a.route.len() as i32 - 1) + 3);
    assert_eq!(ed.cursor().frame, end);
    assert!(ed.doc().scene(0).unwrap().last_frame >= end);
    assert_eq!(a.last_frame, Some(end));
    // It got within a step of each point.
    let world = |p: Xyz| p.plus(a.origin);
    let last = a.route.last().unwrap().xyz;
    let near = |p: Xyz, q: Xyz| {
        let d = p.plus(Xyz::new(-q.x, -q.y, -q.z));
        length3(d.x, d.y, d.z)
    };
    let add_offset = match a.events[0].kind {
        ActorEventKind::Add { offset, .. } => offset,
        _ => panic!(),
    };
    assert!(near(world(last).plus(add_offset), p2) < step * 2);
    assert!(
        a.route
            .iter()
            .any(|r| near(world(r.xyz).plus(add_offset), p1) < step * 2)
    );
    // The first frame walks on (Step kdwrNil, unfrozen); the stand is Step 0 then the
    // end of the subroute three frames on.
    let first: Vec<_> = a.events.iter().filter(|e| e.frame == 1).collect();
    assert!(
        first
            .iter()
            .any(|e| e.kind == ActorEventKind::Step(DWR_NIL))
    );
    assert!(
        first
            .iter()
            .any(|e| e.kind == ActorEventKind::Freeze(false))
    );
    let tail: Vec<_> = a.events.iter().filter(|e| e.frame == end).collect();
    assert!(tail.iter().any(|e| e.kind == ActorEventKind::Freeze(true)));
    assert!(tail.iter().any(|e| e.kind == ActorEventKind::Step(0)));
    assert_eq!(tail[0].rtel.dnfrm, 3);
    let recorded = bytes(ed.doc());
    assert!(plays_clean(&lib, &recorded) >= end as usize);

    // Recording is deterministic.
    {
        let mut ed2 = ed.clone();
        assert!(ed2.undo());
        let mut cmd = PathCommand::new(
            &env,
            0,
            1,
            PathOp::Record {
                arid,
                input: PathInput::Points(points.clone()),
                freeze: false,
                ground: true,
                cycle: false,
                rejoin: false,
            },
        );
        ed2.run(&mut cmd).unwrap();
        assert!(bytes(ed2.doc()) == recorded, "points are deterministic");
    }

    // Re-record from the middle: the path up to there stays.
    let mid = 4;
    let before = actor(&ed, arid);
    let (here, _) = ed.doc().actor_position(&env, 0, mid, arid).unwrap();
    let mut cmd = PathCommand::new(
        &env,
        0,
        mid,
        PathOp::Record {
            arid,
            input: PathInput::Points(vec![PathPoint {
                at: plus(here, xyz(-12.0, 0.0, 0.0)),
                hold: 0,
            }]),
            freeze: false,
            ground: false,
            cycle: false,
            rejoin: false,
        },
    );
    run(&mut ed, &mut cmd, "re-record");
    let after = actor(&ed, arid);
    let k = (mid - 1) as usize;
    assert_eq!(after.route[..k], before.route[..k]);
    assert_eq!(after.route[k].xyz, before.route[k].xyz);
    check_steps(&after, k);
    assert!(after.route.len() > k + 3);
    // The press's FSetAction is at the frame it happened.
    assert!(
        after
            .events
            .iter()
            .any(|e| e.frame == mid && matches!(e.kind, ActorEventKind::Action { .. }))
    );
    plays_clean(&lib, &bytes(ed.doc()));

    // Re-record from between two nodes: halve the size (the steps shrink), go a frame
    // on, and record there: a node is put where the actor is.
    ed.run(&mut ActorCommand::new(
        &env,
        0,
        2,
        ActorOp::Size {
            arid,
            factor: ONE / 2,
        },
    ))
    .unwrap();
    let before = actor(&ed, arid);
    let (here, half) = ed.doc().actor_position(&env, 0, 3, arid).unwrap();
    assert!(half.unwrap() < step);
    let mut cmd = PathCommand::new(
        &env,
        0,
        3,
        PathOp::Record {
            arid,
            input: PathInput::Points(vec![PathPoint {
                at: plus(here, xyz(0.0, 0.0, -10.0)),
                hold: 0,
            }]),
            freeze: false,
            ground: false,
            cycle: false,
            rejoin: false,
        },
    );
    run(&mut ed, &mut cmd, "re-record between nodes");
    let after = actor(&ed, arid);
    assert_eq!(after.route[..1], before.route[..1]);
    assert_eq!(after.route[1].xyz, before.route[1].xyz);
    // The node of the frame is between the old second and third nodes, where the
    // half step took the actor.
    let (r1, r2) = (after.route[1], after.route[2]);
    assert!(r2.xyz != before.route[2].xyz);
    assert!(r1.dwr > 0 && r1.dwr < before.route[1].dwr);
    let d = r2.xyz.plus(Xyz::new(-r1.xyz.x, -r1.xyz.y, -r1.xyz.z));
    assert!((length3(d.x, d.y, d.z) - r1.dwr).abs() <= 64);
    check_steps(&after, 2);
    plays_clean(&lib, &bytes(ed.doc()));

    // Moving: from a frame on (a Move event), the whole subroute (the Add offset) and
    // the whole actor (its origin); the ground stops a move down at the floor.
    let a0 = actor(&ed, arid);
    for (scope, what) in [
        (MoveScope::FromHere, "move from here"),
        (MoveScope::Subroute, "move subroute"),
        (MoveScope::Scene, "move everything"),
    ] {
        let mut cmd = PathCommand::new(
            &env,
            0,
            2,
            PathOp::Move {
                arid,
                delta: xyz(1.0, -5.0, 2.0),
                scope,
                ground: true,
                orient: false,
            },
        );
        run(&mut ed, &mut cmd, what);
        let a = actor(&ed, arid);
        match scope {
            MoveScope::FromHere => {
                assert!(a.events.iter().any(|e| e.frame == 2
                && e.kind == ActorEventKind::Move(xyz(1.0, 0.0, 2.0))))
            }
            MoveScope::Subroute => {
                let (
                    ActorEventKind::Add { offset: o1, .. },
                    ActorEventKind::Add { offset: o0, .. },
                ) = (&a.events[0].kind, &a0.events[0].kind)
                else {
                    panic!()
                };
                assert_eq!(*o1, o0.plus(xyz(1.0, 0.0, 2.0)));
            }
            MoveScope::Scene => assert_eq!(a.origin, a0.origin.plus(xyz(1.0, 0.0, 2.0))),
        }
        assert_eq!(a.route, a0.route);
    }
    plays_clean(&lib, &bytes(ed.doc()));

    // Tweak: where the actor shows at this frame.
    let mut cmd = PathCommand::new(
        &env,
        0,
        3,
        PathOp::Tweak {
            arid,
            delta: xyz(0.0, 3.0, 0.0),
            ground: true,
        },
    );
    run(&mut ed, &mut cmd, "tweak");
    assert!(
        actor(&ed, arid)
            .events
            .iter()
            .any(|e| e.frame == 3 && matches!(e.kind, ActorEventKind::Tweak(_)))
    );
    plays_clean(&lib, &bytes(ed.doc()));

    // A move by nothing changes nothing.
    let b = bytes(ed.doc());
    ed.run(&mut PathCommand::new(
        &env,
        0,
        2,
        PathOp::Move {
            arid,
            delta: Xyz::default(),
            scope: MoveScope::FromHere,
            ground: false,
            orient: false,
        },
    ))
    .unwrap();
    assert!(bytes(ed.doc()) == b);

    // Failing operations change nothing: before the actor's first frame, or another
    // actor.
    for (frame, op) in [
        (
            1,
            PathOp::Tweak {
                arid: 99,
                delta: xyz(1.0, 0.0, 0.0),
                ground: false,
            },
        ),
        (
            99_999,
            PathOp::Record {
                arid,
                input: PathInput::Points(vec![]),
                freeze: false,
                ground: false,
                cycle: false,
                rejoin: false,
            },
        ),
    ] {
        let b = bytes(ed.doc());
        assert!(ed.run(&mut PathCommand::new(&env, 0, frame, op)).is_err());
        assert!(bytes(ed.doc()) == b);
    }
}

/// The record tool held still on one point: unfrozen in the first frame, a Step 0,
/// and the end of the subroute (Freeze 1, Step 0) as many frames later as it stood
/// (after `kdtsThreshRte`, a frame each `kdtsFrame`). This is what the samples'
/// "single point with Freeze 0" actors are.
#[test]
fn recording_in_place_leaves_freeze_0() {
    let Some(lib) = library() else { return };
    let env = ActorEnv::new(&lib).unwrap();
    let bkgd = lib.entries_of(EntryKind::Background).next().unwrap().tag;
    let bkgd = BackgroundInfo::from_library(&lib, bkgd).unwrap();
    let mut ed = Editor::new(MovieDoc::new("Stand").unwrap());
    ed.run(&mut SceneCommand::Add {
        at: 0,
        background: bkgd,
        camera: 0,
    })
    .unwrap();
    let template = lib
        .entries_of(EntryKind::Actor)
        .find(|e| {
            env.body(ed.doc(), &e.tag)
                .is_ok_and(|b| b.template.actions[0].cels.iter().all(|c| c.distance > 0))
        })
        .expect("an actor whose first action moves")
        .tag;
    let mut cmd = ActorCommand::new(
        &env,
        0,
        1,
        ActorOp::Add {
            template,
            place: Place::default(),
        },
    );
    ed.run(&mut cmd).unwrap();
    let arid = cmd.arid.unwrap();
    let (at, _) = ed.doc().actor_position(&env, 0, 1, arid).unwrap();
    // The mouse rests for 1.5 s, sampled once a frame.
    let samples: Vec<MouseSample> = (0..=1500 / FRAME_MS)
        .map(|i| MouseSample {
            time: i * FRAME_MS,
            point: at,
            freeze: false,
            cycle: false,
        })
        .collect();
    // A frame for each sample from kdtsThreshRte on.
    let stood = samples
        .iter()
        .skip(1)
        .filter(|m| m.time >= mm_movie::play::actor::RECORD_HOLD_MS)
        .count() as i32;
    let mut cmd = PathCommand::new(
        &env,
        0,
        1,
        PathOp::Record {
            arid,
            input: PathInput::Mouse(samples),
            freeze: false,
            ground: false,
            cycle: false,
            rejoin: false,
        },
    );
    run(&mut ed, &mut cmd, "stand");
    let a = actor(&ed, arid);
    assert_eq!(a.route.len(), 1);
    let kinds: Vec<_> = a
        .events
        .iter()
        .map(|e| (e.frame, e.rtel.dnfrm, e.kind.name()))
        .collect();
    assert_eq!(
        kinds,
        [
            (1, 0, "add"),
            // The press's FSetAction removed the first Actn and added its own.
            (1, 0, "freeze"),
            (1, 0, "step"),
            (1, 0, "action"),
            (1 + stood, stood, "freeze"),
            (1 + stood, stood, "step"),
        ]
    );
    assert_eq!(a.events[1].kind, ActorEventKind::Freeze(false));
    assert_eq!(a.events[2].kind, ActorEventKind::Step(0));
    assert_eq!(a.events[4].kind, ActorEventKind::Freeze(true));
    plays_clean(&lib, &bytes(ed.doc()));

    // A press without motion (motion fill): FSetAction again, nothing recorded.
    let before = actor(&ed, arid);
    let mut cmd = PathCommand::new(
        &env,
        0,
        1,
        PathOp::Record {
            arid,
            input: PathInput::Drags(vec![]),
            freeze: false,
            ground: false,
            cycle: false,
            rejoin: false,
        },
    );
    ed.run(&mut cmd).unwrap();
    assert_eq!(cmd.end, Some(1));
    let after = actor(&ed, arid);
    assert_eq!(
        (after.route.clone(), after.last_frame),
        (before.route, before.last_frame)
    );
    assert!(ed.doc().validate().is_empty());
}

#[test]
fn far_away_input_and_unordered_mouse_samples_are_refused() {
    let Some(lib) = library() else { return };
    let env = ActorEnv::new(&lib).unwrap();
    let bkgd = lib.entries_of(EntryKind::Background).next().unwrap().tag;
    let bkgd = BackgroundInfo::from_library(&lib, bkgd).unwrap();
    let mut ed = Editor::new(MovieDoc::new("Far").unwrap());
    ed.run(&mut SceneCommand::Add {
        at: 0,
        background: bkgd,
        camera: 0,
    })
    .unwrap();
    let template = lib
        .entries_of(EntryKind::Actor)
        .find(|e| {
            env.body(ed.doc(), &e.tag)
                .is_ok_and(|b| b.template.actions[0].cels.iter().all(|c| c.distance > 0))
        })
        .expect("an actor whose first action moves")
        .tag;
    let mut cmd = ActorCommand::new(
        &env,
        0,
        1,
        ActorOp::Add {
            template,
            place: Place::default(),
        },
    );
    ed.run(&mut cmd).unwrap();
    let arid = cmd.arid.unwrap();
    let (at, _) = ed.doc().actor_position(&env, 0, 1, arid).unwrap();
    let n = ed.undo_count();
    let before = bytes(ed.doc());
    let refused = |ed: &mut Editor, op: PathOp| {
        let e = ed
            .run(&mut PathCommand::new(&env, 0, 1, op))
            .unwrap_err()
            .to_string();
        assert_eq!(ed.undo_count(), n, "{e}");
        e
    };
    let max = 32767 << 16;
    // From 32767,32767 to -32767,-32767: the 16.16 differences would wrap.
    let points = vec![
        PathPoint {
            at: Xyz::new(max, 0, max),
            hold: 0,
        },
        PathPoint {
            at: Xyz::new(-max, 0, -max),
            hold: 0,
        },
    ];
    let e = refused(
        &mut ed,
        PathOp::Record {
            arid,
            input: PathInput::Points(points),
            freeze: false,
            ground: false,
            cycle: false,
            rejoin: false,
        },
    );
    assert!(e.contains("too far"), "{e}");
    let mouse = |pts: &[(u32, Xyz)]| {
        PathInput::Mouse(
            pts.iter()
                .map(|&(time, point)| MouseSample {
                    time,
                    point,
                    freeze: false,
                    cycle: false,
                })
                .collect(),
        )
    };
    let e = refused(
        &mut ed,
        PathOp::Record {
            arid,
            input: mouse(&[(0, at), (500, Xyz::new(-max, 0, -max))]),
            freeze: false,
            ground: false,
            cycle: false,
            rejoin: false,
        },
    );
    assert!(e.contains("too far"), "{e}");
    // Mouse samples going back in time.
    let e = refused(
        &mut ed,
        PathOp::Record {
            arid,
            input: mouse(&[
                (0, at),
                (1000, plus(at, xyz(5.0, 0.0, 0.0))),
                (400, plus(at, xyz(10.0, 0.0, 0.0))),
            ]),
            freeze: false,
            ground: false,
            cycle: false,
            rejoin: false,
        },
    );
    assert!(e.contains("back in time"), "{e}");
    // Moving or tweaking off the world.
    for op in [
        PathOp::Move {
            arid,
            delta: Xyz::new(max, 0, 0),
            scope: MoveScope::Scene,
            ground: false,
            orient: false,
        },
        PathOp::Tweak {
            arid,
            delta: Xyz::new(0, 0, -max),
            ground: false,
        },
    ] {
        let e = refused(&mut ed, op);
        assert!(e.contains("too far"), "{e}");
    }
    assert!(bytes(ed.doc()) == before);
    // Within the world, ordered: fine.
    let mut cmd = PathCommand::new(
        &env,
        0,
        1,
        PathOp::Record {
            arid,
            input: mouse(&[
                (0, at),
                (200, plus(at, xyz(5.0, 0.0, 0.0))),
                (400, plus(at, xyz(10.0, 0.0, 0.0))),
            ]),
            freeze: false,
            ground: false,
            cycle: false,
            rejoin: false,
        },
    );
    run(&mut ed, &mut cmd, "ordered mouse");
}
