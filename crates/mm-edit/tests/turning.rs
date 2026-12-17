//! What a rotation turns an actor about (`ActorTrial::rotation_axes`, which the editor
//! draws): the points of the axis stay where they are when the operation runs, and the
//! others go round it the way the axes say, however the actor is turned, sized and moved.
//! And a trial gives what the operation on the movie gives. Needs `MM_CONTENT_DIR`.

mod common;

use std::sync::Arc;

use mm_content::{EntryKind, Library};
use mm_edit::{
    ActorCommand, ActorEnv, ActorOp, BackgroundInfo, Editor, MovieDoc, PathCommand, PathInput,
    PathOp, PathPoint, Place, SaveOptions, SceneCommand,
};
use mm_math::{Mat34, Vec3};
use mm_movie::file::Xyz;
use mm_movie::{Movie, Player, PlayerOptions};

const ONE: i32 = 0x10000;

fn turn(arid: i32, axis: usize, degrees: f64, forward: bool) -> ActorOp {
    let a = |i| {
        if i == axis {
            (degrees.rem_euclid(360.0) / 360.0 * 65536.0).round() as i64 as u16
        } else {
            0
        }
    };
    ActorOp::Rotate {
        arid,
        x: a(0),
        y: a(1),
        z: a(2),
        forward,
    }
}

/// The root of `arid` at `frame` as the movie plays from its saved bytes.
fn played(lib: &Library, ed: &Editor, frame: i32, arid: i32) -> Mat34 {
    let b = ed.doc().to_bytes(&SaveOptions::default()).unwrap();
    let movie = Arc::new(Movie::load_bytes(lib, b).unwrap());
    let f = Player::new(movie, PlayerOptions::default())
        .seek(0, frame)
        .unwrap();
    f.actors.iter().find(|a| a.arid == arid).unwrap().root
}

/// (BRender's angles and 16.16 matrices are off by a few thousandths at 20 units.)
fn near(a: Vec3, b: Vec3, what: &str) {
    assert!((a - b).length() < 0.012, "{what}: {a:?}, not {b:?}");
}

/// At `frame`: each axis, from here on and for this frame, against the operation.
/// Where an actor stands at the end of a slope its action pitches it along, retail's
/// rotation from here on pitches it once more (`FRotate` takes only the turn of the path
/// out of the matrix it stands with): then (`jumps`) only the rotation itself is checked.
fn check(
    (lib, env, ed): (&Library, &ActorEnv<'_>, &mut Editor),
    frame: i32,
    arid: i32,
    jumps: bool,
    what: &str,
) {
    let root = played(lib, ed, frame, arid);
    let trial = ed.doc().actor_trial(env, 0, frame, arid).unwrap();
    assert!(trial.on_stage());
    assert_eq!(trial.root(), root, "{what}: the trial is the actor played");
    for forward in [true, false] {
        let axes = trial.rotation_axes(forward);
        let c = axes.translation_part();
        near(c, root.translation_part(), what);
        for axis in 0..3 {
            let what = format!("{what}, frame {frame}, axis {axis}, forward {forward}");
            let dir = |i: usize| axes.row(i % 3);
            for i in 0..3 {
                assert!((dir(i).length() - 1.0).abs() < 2e-3, "{what}: {axes:?}");
            }
            let (from, to) = (25.0f64, 62.0f64);
            let op = turn(arid, axis, to, forward);
            let a = trial.root_after(&turn(arid, axis, from, forward)).unwrap();
            let b = trial.root_after(&op).unwrap();
            // The movie with the operation run shows the very same.
            let mut cmd = ActorCommand::new(env, 0, frame, op);
            ed.run(&mut cmd).unwrap();
            assert_eq!(played(lib, ed, frame, arid), b, "{what}: the operation");
            ed.undo();
            let mut turns = vec![(a.inverse().unwrap().then(&b), to - from)];
            if !(jumps && forward) {
                turns.push((root.inverse().unwrap().then(&b), to));
            }
            for (m, angle) in turns {
                let what = format!("{what}, {angle} degrees");
                let (s, co) = (angle.to_radians() as f32).sin_cos();
                for k in [-10.0, 0.0, 5.0, 20.0] {
                    let p = c + dir(axis) * k;
                    near(m.transform_point(p), p, &what);
                }
                let (u, v) = (dir(axis + 1), dir(axis + 2));
                near(m.transform_point(c + u), c + u * co + v * s, &what);
                near(m.transform_point(c + v), c + v * co - u * s, &what);
            }
        }
    }
}

#[test]
fn the_axis_is_the_one_it_turns_about() {
    let Some(dir) = common::env_dir("MM_CONTENT_DIR") else {
        eprintln!("MM_CONTENT_DIR not set (absolute); skipping");
        return;
    };
    let lib = Library::open_dir(dir).unwrap();
    let env = ActorEnv::new(&lib).unwrap();
    let bkgd = lib.entries_of(EntryKind::Background).next().unwrap().tag;
    let mut ed = Editor::new(MovieDoc::new("").unwrap());
    ed.run(&mut SceneCommand::Add {
        at: 0,
        background: BackgroundInfo::from_library(&lib, bkgd).unwrap(),
        camera: 0,
    })
    .unwrap();
    // One whose walk follows the slope of its path (it pitches), and one that only turns.
    let pitches = |tag: &mm_core::Tag| {
        env.body(ed.doc(), tag).ok().and_then(|b| {
            let f = |a: &&mm_model::Action| {
                a.flags & mm_model::tmpl::FACTN_ROTATE_X != 0 && a.cels.len() > 1
            };
            b.template.actions.iter().find(f).map(|a| a.id as i32)
        })
    };
    let pitching = lib
        .entries_of(EntryKind::Actor)
        .chain(lib.entries_of(EntryKind::Prop))
        .find_map(|e| Some((e.tag, pitches(&e.tag)?)));
    let plain = lib
        .entries_of(EntryKind::Actor)
        .find(|e| pitches(&e.tag).is_none())
        .unwrap()
        .tag;
    eprintln!("a template that pitches: {pitching:?}");
    for (template, anid) in [(plain, None)]
        .into_iter()
        .chain(pitching.map(|(t, a)| (t, Some(a))))
    {
        let run = |ed: &mut Editor, frame: i32, op: ActorOp| {
            let mut cmd = ActorCommand::new(&env, 0, frame, op);
            ed.run(&mut cmd).unwrap();
            cmd.arid.unwrap()
        };
        let place = Place::At {
            x: 3 * ONE,
            z: -10 * ONE,
        };
        let arid = run(&mut ed, 1, ActorOp::Add { template, place });
        check((&lib, &env, &mut ed), 1, arid, false, "as placed");
        if let Some(anid) = anid {
            let op = ActorOp::Action {
                arid,
                anid,
                cel: 0,
                freeze: false,
            };
            run(&mut ed, 1, op);
        }
        let at = |x: i32, y: i32, z: i32| PathPoint {
            at: Xyz::new(x * ONE, y * ONE, z * ONE),
            hold: 0,
        };
        // Round a corner, and up.
        let mut cmd = PathCommand::new(
            &env,
            0,
            1,
            PathOp::Record {
                arid,
                input: PathInput::Points(vec![at(40, 0, 5), at(45, 30, 60), at(-20, 35, 70)]),
                freeze: false,
                ground: false,
                cycle: false,
                rejoin: false,
            },
        );
        ed.run(&mut cmd).unwrap();
        let end = cmd.end.unwrap();
        assert!(end > 8, "{end}");
        let frames = [1, 3, end / 2, end - 2];
        for f in frames {
            check((&lib, &env, &mut ed), f, arid, false, "on a path");
        }
        // Turned about each axis, and sized.
        run(&mut ed, 2, turn(arid, 0, 40.0, true));
        run(&mut ed, 2, turn(arid, 2, -75.0, true));
        run(&mut ed, end / 2, turn(arid, 1, 130.0, true));
        run(
            &mut ed,
            3,
            ActorOp::Size {
                arid,
                factor: ONE * 2,
            },
        );
        let (x, y, z) = (ONE / 2, ONE * 2, ONE / 2);
        run(&mut ed, 1, ActorOp::Stretch { arid, x, y, z });
        let end = ed.doc().scene(0).unwrap().last_frame.min(end);
        for f in [1, 2, 3, end / 2, end - 2] {
            let stands = anid.is_some() && f > end / 2;
            check(
                (&lib, &env, &mut ed),
                f,
                arid,
                stands,
                "turned and sized on a path",
            );
        }
        run(&mut ed, 1, ActorOp::Delete { arid });
    }
}
