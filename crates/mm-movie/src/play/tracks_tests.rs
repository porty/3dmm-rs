use super::*;
use crate::file::{ActorEvent, ActorFile, DWR_NIL, RoutePoint, Rtel, Xyz};
use crate::fixed::ONE;
use crate::play::actor::{ActorPlay, ActorSink, ActorSoundRequest};

use mm_model::template::Action;
use mm_model::tmpl::{Cel, CelPart};

const WALK: i32 = 0;
const WAVE: i32 = 1;
const POSE: i32 = 2;

struct Quiet;
impl ActorSink for Quiet {
    fn sound(&mut self, _: i32, _: ActorSoundRequest) {}
    fn material(&self, _: &mm_core::Tag) -> Option<Arc<crate::load::LoadedMaterial>> {
        None
    }
    fn warn(&mut self, msg: String) {
        panic!("{msg}");
    }
}

/// One part; a walk of 4 cels that steps a unit each, a wave of 4 on the spot, a pose.
fn body() -> Arc<crate::load::Body> {
    let bytes = mm_chunky::ChunkyWriter::new(mm_core::ChunkTag::new(b"TEST"))
        .finish()
        .unwrap();
    let file = Arc::new(mm_chunky::ChunkyFile::from_bytes(bytes).unwrap());
    let action = |id: u32, cels: usize, distance| Action {
        id,
        chunk: mm_chunky::ChunkId::new(mm_core::ChunkTag::new(b"ACTN"), id),
        name: ["walk", "wave", "pose"][id as usize].into(),
        flags: 0,
        cels: (0..cels)
            .map(|_| Cel {
                sound: 0,
                distance,
                parts: vec![CelPart {
                    model: -1,
                    matrix: 0,
                }],
            })
            .collect(),
        matrices: vec![mm_math::Mat34::IDENTITY],
        matrices_fixed: vec![],
        sounds: vec![],
    };
    let template = mm_model::ActorTemplate {
        cno: mm_core::ChunkNumber(1),
        name: "test".into(),
        header: Default::default(),
        parents: vec![-1],
        part_sets: vec![0],
        set_count: 1,
        costumes: Vec::new(),
        costumes_rebuilt: false,
        actions: vec![action(0, 4, ONE), action(1, 4, 0), action(2, 1, 0)],
        models: Default::default(),
        custom_materials: Default::default(),
    };
    Arc::new(crate::load::Body::new(
        mm_core::Tag::default(),
        file,
        crate::load::Source::Movie,
        template,
        None,
    ))
}

/// Where on the route: at node `irpt`, after `dnfrm` frames there.
fn at(irpt: i32, dnfrm: i32) -> Rtel {
    Rtel {
        irpt,
        offset: 0,
        dnfrm,
    }
}

fn add(frame: i32, rtel: Rtel) -> ActorEvent {
    event(
        frame,
        rtel,
        ActorEventKind::Add {
            offset: Xyz::default(),
            rotation: [0; 3],
        },
    )
}

fn event(frame: i32, rtel: Rtel, kind: ActorEventKind) -> ActorEvent {
    ActorEvent { frame, rtel, kind }
}

fn does(rtel: Rtel, anid: i32) -> ActorEvent {
    event(0, rtel, ActorEventKind::Action { anid, cel: 0 })
}

fn step(rtel: Rtel, dwr: i32) -> ActorEvent {
    event(0, rtel, ActorEventKind::Step(dwr))
}

/// The track of an actor with these events on a straight route of `nodes` nodes a unit
/// apart, over frames 1 to `last`.
fn played(nodes: i32, events: Vec<ActorEvent>, last: i32) -> (Vec<ActorSpan>, Vec<i32>) {
    let file = ActorFile {
        chid: 0,
        cno: mm_core::ChunkNumber(1),
        arid: 1,
        origin: Xyz::default(),
        first_frame: events[0].frame,
        last_frame: Some(last),
        template: mm_core::Tag::default(),
        route: (0..nodes)
            .map(|i| RoutePoint {
                xyz: Xyz::new(i * ONE, 0, 0),
                dwr: if i + 1 < nodes { ONE } else { 0 },
            })
            .collect(),
        events,
    };
    let mut a = ActorPlay::new(body(), 0, &file);
    let shots: Vec<_> = (1..=last)
        .map(|f| {
            a.goto_frame(f, &mut Quiet);
            Shot::of(&a)
        })
        .collect();
    track(1, &shots)
}

fn span(first: i32, last: i32, action: i32, doing: Doing) -> ActorSpan {
    ActorSpan {
        first,
        last,
        action,
        doing,
    }
}

#[test]
fn a_walk_then_still() {
    // Nine steps from frame 1: at the last node at frame 10, where the cels stop too.
    let start = at(0, 0);
    let (spans, stops) = played(
        10,
        vec![add(1, start), does(start, WALK), step(start, DWR_NIL)],
        16,
    );
    assert_eq!(
        spans,
        [
            span(1, 10, WALK, Doing::Moving),
            span(11, 16, WALK, Doing::Still)
        ]
    );
    assert_eq!(stops, [10]);
}

#[test]
fn an_action_on_the_spot_and_a_pose() {
    let start = at(0, 0);
    // A wave for three frames at the end of the walk, then a pose.
    let (spans, stops) = played(
        4,
        vec![
            add(1, start),
            does(start, WALK),
            step(start, DWR_NIL),
            does(at(3, 0), WAVE),
            step(at(3, 0), 0),
            does(at(3, 3), POSE),
        ],
        12,
    );
    assert_eq!(
        spans,
        [
            span(1, 3, WALK, Doing::Moving),
            span(4, 6, WAVE, Doing::InPlace),
            span(7, 12, POSE, Doing::Still)
        ]
    );
    // It arrives at frame 4, which already shows the wave.
    assert_eq!(stops, [4]);
}

#[test]
fn a_frozen_action_is_still_and_can_still_slide() {
    let start = at(0, 0);
    let freeze = |r| event(0, r, ActorEventKind::Freeze(true));
    let (spans, stops) = played(
        4,
        vec![
            add(1, start),
            does(start, WAVE),
            freeze(start),
            step(start, 0),
        ],
        5,
    );
    assert_eq!(spans, [span(1, 5, WAVE, Doing::Still)]);
    assert!(stops.is_empty());
    // Pushed along its path in one pose: moving.
    let (spans, stops) = played(
        4,
        vec![
            add(1, start),
            does(start, POSE),
            freeze(start),
            step(start, ONE),
        ],
        6,
    );
    assert_eq!(
        spans,
        [
            span(1, 4, POSE, Doing::Moving),
            span(5, 6, POSE, Doing::Still)
        ]
    );
    assert_eq!(stops, [4]);
}

#[test]
fn off_stage_is_a_gap() {
    let start = at(0, 0);
    let back = at(4, 0);
    let (spans, stops) = played(
        7,
        vec![
            add(3, start),
            does(start, WALK),
            step(start, DWR_NIL),
            event(0, at(3, 0), ActorEventKind::Remove),
            add(10, back),
            does(back, WALK),
            step(back, DWR_NIL),
        ],
        14,
    );
    assert_eq!(spans[0].first, 3, "nothing before the entrance: {spans:?}");
    let entrance = spans.iter().position(|s| s.first == 10).unwrap();
    assert!(spans[entrance - 1].last < 9, "a gap before it: {spans:?}");
    // Walking off the stage stops at the last frame it is seen, and the jump to the next
    // entrance is no motion.
    assert_eq!(stops, [spans[entrance - 1].last, 12]);
}

/// Shots at `places`, one a frame, of one action whose cel never changes.
fn shots(places: &[i32]) -> Vec<Option<Shot>> {
    places
        .iter()
        .map(|&p| {
            (p >= 0).then_some(Shot {
                entrance: 0,
                place: (p, 0),
                action: WALK,
                cel: 0,
            })
        })
        .collect()
}

#[test]
fn short_pauses_belong_to_the_motion() {
    // Still for two steps: one walk. For three: a stop.
    let (spans, stops) = track(5, &shots(&[0, 1, 1, 1, 2, 3]));
    assert_eq!(spans, [span(5, 10, WALK, Doing::Moving)]);
    assert_eq!(stops, [10]);
    let (spans, stops) = track(5, &shots(&[0, 1, 1, 1, 1, 2, 3]));
    assert_eq!(
        spans,
        [
            span(5, 6, WALK, Doing::Moving),
            span(7, 8, WALK, Doing::Still),
            span(9, 11, WALK, Doing::Moving)
        ]
    );
    assert_eq!(stops, [6, 11]);
    // However short, it is a stop if another action begins at it, or goes on from it.
    let mut other = shots(&[0, 1, 2, 2, 3, 4]);
    for s in other[2..].iter_mut().flatten() {
        s.action = WAVE;
    }
    let (spans, stops) = track(8, &other);
    assert_eq!(
        spans,
        [
            span(8, 9, WALK, Doing::Moving),
            span(10, 10, WAVE, Doing::Still),
            span(11, 13, WAVE, Doing::Moving)
        ]
    );
    assert_eq!(stops, [10, 13]);
    let mut other = shots(&[0, 1, 2, 2, 3, 4]);
    for s in other[4..].iter_mut().flatten() {
        s.action = WAVE;
    }
    assert_eq!(track(8, &other).1, [10, 13]);
    // Leaving the stage ends it.
    let (_, stops) = track(1, &shots(&[0, 1, 2, -1, -1, 2, 3]));
    assert_eq!(stops, [3, 7]);
    assert_eq!(track(1, &[]), (vec![], vec![]));
    assert_eq!(
        track(1, &shots(&[0])).0,
        [span(1, 1, WALK, Doing::Still)],
        "a scene of one frame"
    );
}

/// The axes of a rotation ([`ActorPlay::rotation_axes`]) are those it turns about: their
/// points stay, and a turn of x takes y's direction to z's. Here the actor is off the
/// origin, turned already and squashed; `tests/turning.rs` of mm-edit has the paths.
#[test]
fn rotation_axes_stay_put() {
    let file = ActorFile {
        chid: 0,
        cno: mm_core::ChunkNumber(1),
        arid: 1,
        origin: Xyz::new(3 * ONE, ONE, -7 * ONE),
        first_frame: 1,
        last_frame: Some(5),
        template: mm_core::Tag::default(),
        route: vec![RoutePoint::default()],
        events: vec![event(
            1,
            at(0, 0),
            ActorEventKind::Add {
                offset: Xyz::default(),
                rotation: [0, 0x2800, 0],
            },
        )],
    };
    let mut a = ActorPlay::new(body(), 0, &file);
    a.goto_frame(3, &mut Quiet);
    a.rotate(0x1300, 0, 0x2100, true, &mut Quiet).unwrap();
    a.pull(ONE / 2, 2 * ONE, ONE / 2, &mut Quiet).unwrap();
    let near = |p: mm_math::Vec3, q: mm_math::Vec3| (p - q).length() < 2e-3;
    for forward in [true, false] {
        let axes = a.rotation_axes(forward);
        let c = axes.translation_part();
        assert!(near(c, a.root.translation_part()) && c.length() > 7.0);
        for axis in 0..3 {
            let mut t = [0u16; 3];
            t[axis] = 0x4000;
            let mut b = a.clone();
            b.rotate(t[0], t[1], t[2], forward, &mut Quiet).unwrap();
            let m = a.root.inverse().unwrap().then(&b.root);
            let dir = |i: usize| axes.row(i % 3);
            assert!(near(m.transform_point(c), c));
            assert!(near(m.transform_vector(dir(axis)), dir(axis)));
            assert!(near(m.transform_vector(dir(axis + 1)), dir(axis + 2)));
        }
    }
}
