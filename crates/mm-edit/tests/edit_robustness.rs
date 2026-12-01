//! Actor and path operations (editor milestones M3, M4) on awkward input: 3-D text
//! brought in from the roll call, corrupt roll calls and routes, placement at the
//! origin, dense or late-timed mouse input, recordings that go nowhere, and failed
//! operations run outside the history. Needs `MM_CONTENT_DIR` (and `MM_MOVIES_DIR` for
//! the sample movies); skipped when unset.

mod common;

use std::sync::Arc;

use mm_chunky::{ChunkData, ChunkyDoc};
use mm_content::{EntryKind, Library};
use mm_core::{ChildId, SID_USE_CRF, Tag};
use mm_edit::diff::playback_digests;
use mm_edit::path::FRAME_MS;
use mm_edit::{
    ActorCommand, ActorEnv, ActorOp, BackgroundInfo, Costume, Editor, MouseSample, MovieDoc,
    PathCommand, PathInput, PathOp, PathPoint, Place, SaveOptions, SceneCommand,
};
use mm_movie::encode::{self, Format};
use mm_movie::file::{ActorFile, RollCallEntry, Xyz, tags};
use mm_movie::{Movie, MovieFile};

fn library() -> Option<Library> {
    let Some(dir) = common::env_dir("MM_CONTENT_DIR") else {
        eprintln!("MM_CONTENT_DIR not set (absolute); skipping");
        return None;
    };
    Some(Library::open_dir(dir).unwrap())
}

fn sample(name: &str) -> Option<Vec<u8>> {
    let s = common::samples()?;
    let found = s
        .into_iter()
        .find(|(n, _)| n.to_ascii_uppercase().ends_with(name));
    if found.is_none() {
        eprintln!("{name} not among the samples; skipping");
    }
    found.map(|(_, b)| b)
}

fn bytes(doc: &MovieDoc) -> Vec<u8> {
    doc.to_bytes(&SaveOptions::default()).unwrap()
}

/// Play saved bytes: no load or playback warnings.
fn plays_clean(lib: &Library, b: &[u8]) {
    let (_, m) = MovieFile::from_bytes(b.to_vec()).unwrap();
    assert!(m.warnings.is_empty(), "{:?}", m.warnings);
    let movie = Arc::new(Movie::load_bytes(lib, b.to_vec()).unwrap());
    assert!(movie.warnings.is_empty(), "{:?}", movie.warnings);
    assert_eq!(playback_digests(movie).1, 0, "playback warnings");
}

fn actor(doc: &MovieDoc, scene: usize, arid: i32) -> ActorFile {
    let s = doc.scene(scene).unwrap();
    s.actors[s.actor_index(arid).unwrap()].actor.clone()
}

/// A new movie with two scenes of the first background, 20 frames each, and one
/// walking actor (the arid returned) in scene 0 from frame 1.
fn movie_with_actor(lib: &Library, env: &ActorEnv<'_>, place: Place) -> (Editor, i32) {
    let bkgd = lib.entries_of(EntryKind::Background).next().unwrap().tag;
    let bkgd = BackgroundInfo::from_library(lib, bkgd).unwrap();
    let mut ed = Editor::new(MovieDoc::new("Robust").unwrap());
    for at in 0..2 {
        ed.run(&mut SceneCommand::Add {
            at,
            background: bkgd.clone(),
            camera: 0,
        })
        .unwrap();
        ed.run(&mut SceneCommand::Extend {
            scene: at,
            frame: 20,
        })
        .unwrap();
    }
    let template = lib
        .entries_of(EntryKind::Actor)
        .find(|e| {
            env.body(ed.doc(), &e.tag).is_ok_and(|b| {
                !b.is_text() && b.template.actions[0].cels.iter().all(|c| c.distance > 0)
            })
        })
        .expect("an actor whose first action moves")
        .tag;
    let mut cmd = ActorCommand::new(env, 0, 1, ActorOp::Add { template, place });
    ed.run(&mut cmd).unwrap();
    (ed, cmd.arid.unwrap())
}

/// The movie with its roll call changed by `f`.
fn with_roll_call(doc: &MovieDoc, f: impl FnOnce(&mut Vec<RollCallEntry>)) -> MovieDoc {
    let mut d = ChunkyDoc::from_bytes(bytes(doc)).unwrap();
    let mvie = d.chunks_with_tag(tags::MVIE).next().unwrap().0;
    let gst = d
        .get(mvie)
        .unwrap()
        .kids
        .iter()
        .find(|k| k.chid == ChildId(0) && k.id.tag == tags::GST)
        .unwrap()
        .id;
    let mut rc = doc.roll_call().to_vec();
    f(&mut rc);
    let data = encode::roll_call(&rc, Format::RETAIL).unwrap();
    d.replace_data(gst, ChunkData::Raw(data)).unwrap();
    MovieDoc::open(d.to_bytes().unwrap()).unwrap()
}

/// Bringing 3-D text in from the roll call, then deleting the actor it came from:
/// the movie still saves (the embedded template moves to the new actor).
#[test]
fn text_from_roll_call_outlives_its_original() {
    let Some(lib) = library() else { return };
    let Some(b) = sample("GRAVEYRD.3MM") else {
        return;
    };
    let env = ActorEnv::new(&lib).unwrap();
    let mut ed = Editor::new(MovieDoc::open(b).unwrap());
    let roll = ActorOp::AddFromRollCall {
        arid: 7,
        place: Place::default(),
    };
    ed.run(&mut ActorCommand::new(&env, 1, 60, roll)).unwrap();
    ed.run(&mut ActorCommand::new(
        &env,
        0,
        23,
        ActorOp::Delete { arid: 7 },
    ))
    .unwrap();
    let a = ed.doc().scene(1).unwrap();
    let a = &a.actors[a.actor_index(7).unwrap()];
    assert_eq!(a.actor.template.sid, SID_USE_CRF);
    assert!(a.template_chunk.is_some());
    let saved = ed
        .doc()
        .to_bytes(&SaveOptions::default())
        .expect("the movie saves");
    plays_clean(&lib, &saved);
    let mut back = MovieDoc::open(saved).unwrap();
    back.open_scene(1).unwrap();
    let a = actor(&back, 1, 7);
    assert_eq!(a.template.sid, SID_USE_CRF);
    assert!(back.validate().is_empty(), "{:?}", back.validate());
}

/// VENUS31's roll call has stale template tags for its 3-D text: the template comes
/// from the actor's own `ACTR` instead.
#[test]
fn text_from_roll_call_takes_its_actors_template() {
    let Some(lib) = library() else { return };
    let Some(b) = sample("VENUS31.3MM") else {
        return;
    };
    let env = ActorEnv::new(&lib).unwrap();
    let mut doc = MovieDoc::open(b).unwrap();
    let mut stale = 0;
    for (arid, home) in [(36, 2), (37, 2), (77, 5), (78, 5), (89, 6)] {
        let s = doc.open_scene(home).unwrap();
        let tmpl = s.actors[s.actor_index(arid).unwrap()]
            .template_chunk
            .expect("an embedded TMPL");
        let rc = doc.roll_call_entry(arid).unwrap().template;
        if (rc.ctg, rc.cno) != (tmpl.tag, tmpl.number) {
            stale += 1;
        }
        let op = ActorOp::AddFromRollCall {
            arid,
            place: Place::default(),
        };
        doc.actor_op(&env, 4, 1, &op).unwrap();
        let s = doc.scene(4).unwrap();
        let a = &s.actors[s.actor_index(arid).unwrap()];
        assert_eq!(
            a.actor.template,
            Tag::new(SID_USE_CRF, tmpl.tag, tmpl.number),
            "{arid}"
        );
        assert_eq!(a.template_chunk, Some(tmpl), "{arid}");
        assert_eq!(
            doc.roll_call_entry(arid).unwrap().template,
            a.actor.template
        );
    }
    assert!(stale > 0, "no stale roll-call tag left to test");
    let saved = bytes(&doc);
    plays_clean(&lib, &saved);
}

/// Reference counts at the ends of `i32` saturate; arids running out at `i32::MAX`
/// make adding fail instead of reusing one.
#[test]
fn corrupt_roll_call_counts_and_arids() {
    let Some(lib) = library() else { return };
    let env = ActorEnv::new(&lib).unwrap();
    let (ed, arid) = movie_with_actor(&lib, &env, Place::default());
    let template = ed.doc().roll_call_entry(arid).unwrap().template;

    let mut doc = with_roll_call(ed.doc(), |rc| rc[0].ref_count = i32::MAX);
    let op = ActorOp::AddFromRollCall {
        arid,
        place: Place::default(),
    };
    doc.actor_op(&env, 1, 1, &op).unwrap();
    assert_eq!(doc.roll_call_entry(arid).unwrap().ref_count, i32::MAX);

    let mut doc = with_roll_call(ed.doc(), |rc| rc[0].ref_count = i32::MIN);
    doc.actor_op(&env, 0, 1, &ActorOp::Delete { arid }).unwrap();
    assert_eq!(doc.roll_call_entry(arid).unwrap().ref_count, 0);

    let mut doc = with_roll_call(ed.doc(), |rc| rc[0].arid = i32::MAX - 1);
    assert_eq!(doc.arid_lim(), i32::MAX);
    let add = ActorOp::Add {
        template,
        place: Place::default(),
    };
    assert_eq!(doc.actor_op(&env, 1, 1, &add).unwrap(), i32::MAX);
    assert_eq!(doc.arid_lim(), i32::MAX);
    let before = doc.roll_call().to_vec();
    let e = doc.actor_op(&env, 1, 2, &add).unwrap_err();
    assert!(e.to_string().contains("no free actor id"), "{e}");
    assert_eq!(doc.roll_call(), &before[..]);
    assert_eq!(doc.scene(1).unwrap().actors.len(), 1);
}

/// An event off the route makes the edits fail (and roll back) instead of panicking.
#[test]
fn malformed_route_locations_are_refused() {
    let Some(lib) = library() else { return };
    let env = ActorEnv::new(&lib).unwrap();
    let (ed, arid) = movie_with_actor(&lib, &env, Place::default());
    // Walk a little, so that a chop lands inside a segment.
    let (at, step) = ed.doc().actor_position(&env, 0, 1, arid).unwrap();
    let step = step.unwrap();
    let mut doc = ed.doc().clone();
    let walk = PathOp::Record {
        arid,
        input: PathInput::Points(vec![PathPoint {
            at: Xyz::new(at.x + 20 * step, at.y, at.z),
            hold: 0,
        }]),
        freeze: false,
        ground: false,
        cycle: false,
        rejoin: false,
    };
    doc.path_op(&env, 0, 1, &walk).unwrap();
    for bad in [i32::MAX, -1, 1000] {
        let mut d = doc.clone();
        let a = &mut d.open_scene(0).unwrap().actors[0];
        let last = a.actor.events.len() - 1;
        a.actor.events[last].rtel.irpt = bad;
        let before = bytes(&d);
        let mut ed = Editor::new(d);
        for op in [
            ActorOp::Chop,
            ActorOp::DeleteForward { arid, all: true },
            ActorOp::RemoveFromStage { arid },
        ] {
            let e = ed
                .run(&mut ActorCommand::new(&env, 0, 3, op.clone()))
                .unwrap_err();
            assert!(e.to_string().contains("route location"), "{op:?}: {e}");
            assert!(bytes(ed.doc()) == before, "{op:?} rolled back");
        }
        let e = ed.run(&mut PathCommand::new(&env, 0, 3, walk.clone()));
        assert!(e.is_err());
    }
}

/// `Place::At` the origin puts the actor there, not in front of the camera.
#[test]
fn placing_at_the_origin() {
    let Some(lib) = library() else { return };
    let env = ActorEnv::new(&lib).unwrap();
    let (ed, arid) = movie_with_actor(&lib, &env, Place::At { x: 0, z: 0 });
    let (at, _) = ed.doc().actor_position(&env, 0, 1, arid).unwrap();
    assert_eq!(at, Xyz::default());
}

/// Mouse samples a millisecond apart walking 2 s: no "does not advance"; and the
/// press's own time is where the clock starts.
#[test]
fn dense_and_late_mouse_input() {
    let Some(lib) = library() else { return };
    let env = ActorEnv::new(&lib).unwrap();
    let (ed, arid) = movie_with_actor(&lib, &env, Place::default());
    let (at, step) = ed.doc().actor_position(&env, 0, 1, arid).unwrap();
    let step = step.unwrap();
    // A step a frame along x, sampled every ms.
    let samples = |t0: u32| -> Vec<MouseSample> {
        (0..=2000u32)
            .map(|t| MouseSample {
                time: t0 + t,
                point: Xyz::new(
                    at.x + (i64::from(step) * i64::from(t) / i64::from(FRAME_MS)) as i32,
                    at.y,
                    at.z,
                ),
                freeze: false,
                cycle: false,
            })
            .collect()
    };
    let record = |input: PathInput| {
        let mut doc = ed.doc().clone();
        let op = PathOp::Record {
            arid,
            input,
            freeze: false,
            ground: false,
            cycle: false,
            rejoin: false,
        };
        let end = doc.path_op(&env, 0, 1, &op).unwrap();
        (end, actor(&doc, 0, arid))
    };
    let (end, a) = record(PathInput::Mouse(samples(0)));
    assert!(end > 5, "recorded to frame {end}");
    assert!(a.route.len() > 5);
    assert_eq!(record(PathInput::Mouse(samples(1000))), (end, a.clone()));
    // A press at 1000 ms with samples 166 ms apart is the press at 0.
    let sparse = |t0: u32| -> Vec<MouseSample> {
        samples(t0).into_iter().step_by(FRAME_MS as usize).collect()
    };
    assert_eq!(
        record(PathInput::Mouse(sparse(0))),
        record(PathInput::Mouse(sparse(1000)))
    );
    // The same density as motions.
    let drags = (1..=2000u32)
        .map(|t| mm_edit::Drag {
            time: t,
            delta: Xyz::new(
                (i64::from(step) * i64::from(t % FRAME_MS) / i64::from(FRAME_MS)) as i32,
                0,
                0,
            ),
            freeze: false,
            cycle: false,
        })
        .collect();
    let (end, _) = record(PathInput::Drags(drags));
    assert!(end > 1, "recorded to frame {end}");
}

/// Points within a step of the actor record nothing: an error, nothing changed.
#[test]
fn points_within_a_step_record_nothing() {
    let Some(lib) = library() else { return };
    let env = ActorEnv::new(&lib).unwrap();
    let (mut ed, arid) = movie_with_actor(&lib, &env, Place::default());
    let (at, _) = ed.doc().actor_position(&env, 0, 1, arid).unwrap();
    let before = bytes(ed.doc());
    for points in [vec![], vec![PathPoint { at, hold: 0 }]] {
        let op = PathOp::Record {
            arid,
            input: PathInput::Points(points),
            freeze: false,
            ground: false,
            cycle: false,
            rejoin: false,
        };
        let e = ed.run(&mut PathCommand::new(&env, 0, 1, op)).unwrap_err();
        assert!(e.to_string().contains("record"), "{e}");
        assert!(bytes(ed.doc()) == before);
    }
}

/// A failed costume change run outside the history leaves the movie as it was (the
/// material's source is not added).
#[test]
fn failed_actor_op_changes_nothing() {
    let Some(lib) = library() else { return };
    let env = ActorEnv::new(&lib).unwrap();
    let (ed, arid) = movie_with_actor(&lib, &env, Place::default());
    let mut doc = ed.doc().clone();
    assert!(!doc.sources().iter().any(|(s, _)| *s == 6));
    let before = bytes(&doc);
    let op = ActorOp::Costume {
        arid,
        costume: Costume::Generic {
            set: 99,
            material: Tag::new(6, tags::MTRL, 1u32),
        },
    };
    doc.actor_op(&env, 0, 1, &op).unwrap_err();
    assert!(!doc.sources().iter().any(|(s, _)| *s == 6));
    assert!(bytes(&doc) == before);
}
