//! The transform tools through the stage's mouse handlers: a drag makes the same file as
//! one `mm-edit` operation, its handles are round what the actor really turns about, and
//! it never lands on another movie, scene, frame or actor than it was pressed on. They need
//! `MM_CONTENT_DIR` and are skipped without it.

use mm_edit::{MouseSample, PathCommand, PathInput, PathOp};
use mm_gui::{Modifiers, ViewInput};

use super::*;
use crate::gizmo::Handle;
use crate::tool_tests::{actor_point, at, down, drag, env_of, same_file, setup, up};

const SHIFT: Modifiers = Modifiers {
    shift: true,
    command: false,
    alt: false,
};
const CTRL: Modifiers = Modifiers {
    shift: false,
    command: true,
    alt: false,
};

fn with(mods: Modifiers) -> ViewInput {
    ViewInput { time: 1.0, mods }
}

fn tool(s: &mut Studio, k: Kind) {
    s.set_tool(Tool::Transform(k));
    s.present();
    assert!(s.gizmo.is_some(), "{k:?}");
}

/// Where the tool's own ring is at `angle`.
fn ring_px(s: &mut Studio, angle: f32) -> Pixel {
    let (cam, _) = s.shown_camera().unwrap();
    s.gizmo
        .as_ref()
        .unwrap()
        .ring()
        .unwrap()
        .at(&cam, angle)
        .unwrap()
}

/// An angle where the tool's ring shows and is the nearest thing to take hold of, about
/// `before` degrees before its front.
fn grip_angle(s: &mut Studio, before: f32) -> f32 {
    let own = s.gizmo.as_ref().unwrap().ring().unwrap();
    let (axis, front) = (own.axis, own.front - before.to_radians());
    (0..40)
        .map(|i| front + i as f32 * 0.1 * if i % 2 == 0 { 1.0 } else { -1.0 })
        .find(|a| {
            let p = ring_px(s, *a);
            (5.0..539.0).contains(&p.0)
                && (5.0..301.0).contains(&p.1)
                && s.gizmo.as_ref().unwrap().hit(p, 4.0) == Some(Grab::Ring(axis))
        })
        .unwrap()
}

/// Take hold of the tool's ring and go round by `by` degrees; not let go yet.
fn turn(s: &mut Studio, by: f32, mods: Modifiers) {
    let a = grip_angle(s, if by.abs() < 120.0 { by / 2.0 } else { 0.0 });
    let n = (by.abs() / 10.0).ceil() as i32;
    let way: Vec<Pixel> = (0..=n)
        .map(|i| ring_px(s, a + (by * i as f32 / n as f32).to_radians()))
        .collect();
    down(s, way[0].0, way[0].1, with(mods));
    for p in &way[1..] {
        drag(s, p.0, p.1, with(mods));
        s.present();
    }
}

fn pull(s: &mut Studio, from: Pixel, by: Pixel, mods: Modifiers) {
    down(s, from.0, from.1, with(mods));
    for i in 1..=5 {
        let t = i as f32 / 5.0;
        drag(s, from.0 + by.0 * t, from.1 + by.1 * t, with(mods));
        s.present();
    }
}

fn bytes(s: &Studio) -> Vec<u8> {
    s.project.save_bytes(s.lib.as_deref()).unwrap().0
}

fn amount(s: &Studio) -> Amount {
    s.transform_drag().expect("a drag").amount
}

fn handle(s: &Studio, i: usize) -> Handle {
    s.gizmo.as_ref().unwrap().handles[i]
}

fn walk(s: &mut Studio, ed: &mut mm_edit::Editor, lib: &'static Library, arid: i32) {
    let root = s.selected_frame().unwrap().root.translation_part();
    let env: &ActorEnv = Box::leak(Box::new(ActorEnv::new(lib).unwrap()));
    let points: Vec<MouseSample> = (0..=12)
        .map(|i| {
            let t = i as f32 / 12.0;
            let p = Vec3::new(root.x - 30.0 * t, root.y, root.z + 15.0 * t * t);
            MouseSample {
                time: i * 170,
                point: tools::xyz(p),
                freeze: false,
                cycle: false,
            }
        })
        .collect();
    let op = PathOp::Record {
        arid,
        input: PathInput::Mouse(points),
        freeze: false,
        ground: false,
        cycle: false,
        rejoin: false,
    };
    let mut cmd = PathCommand::new(env, 0, 1, op.clone());
    ed.run(&mut cmd).unwrap();
    let mut cmd = PathCommand::new(env, 0, 1, op);
    let e = s.project.editor.run(&mut cmd).unwrap();
    s.changed(e);
    s.present();
}

/// A drag of each rotation's ring, with and without Shift and Ctrl, is one operation with
/// the angle the pointer went round, and one undo.
#[test]
fn a_ring_turns_by_the_pointers_angle() {
    for (kind, by, mods, want) in [
        (Kind::Spin, 74.0, Modifiers::default(), 74),
        (Kind::Spin, -98.0, Modifiers::default(), -98),
        (Kind::Roll, 400.0, Modifiers::default(), 400),
        (Kind::Roll, 50.0, Modifiers::default(), 50),
        (Kind::Roll, -40.0, SHIFT, -45),
        (Kind::Spin, 33.0, CTRL, 33),
    ] {
        let Some((mut s, mut ed, lib, _, arid)) = setup() else {
            return;
        };
        let before = bytes(&s);
        tool(&mut s, kind);
        let axis = kind.axis().unwrap();
        turn(&mut s, by, mods);
        let Amount::Turn(got) = amount(&s) else {
            panic!("{kind:?} {by}: {:?}", amount(&s));
        };
        assert!((got - want).abs() <= 1, "{kind:?} {by}: {got}");
        assert!(s.transform_drag().unwrap().readout().contains('°'));
        let live = s.transform_pose().unwrap().clone();
        up(&mut s, with(mods));
        assert!(matches!(s.gesture, tools::Gesture::None));
        let mut v = [0; 3];
        v[axis] = degrees(got.into());
        ed.run(&mut ActorCommand::new(
            env_of(&s),
            0,
            1,
            ActorOp::Rotate {
                arid,
                x: v[0],
                y: v[1],
                z: v[2],
                forward: !mods.command,
            },
        ))
        .unwrap();
        same_file(&s, ed, lib);
        s.present();
        same_pose(&live, &s.shown.as_ref().unwrap().state);
        s.undo();
        assert_eq!(bytes(&s), before, "{kind:?}");
    }
}

/// What was shown while dragging is what the movie then shows.
fn same_pose(a: &FrameState, b: &FrameState) {
    assert_eq!(a.actors.len(), b.actors.len());
    for (a, b) in a.actors.iter().zip(&b.actors) {
        assert_eq!((a.arid, a.parts.len()), (b.arid, b.parts.len()));
        let pairs = a
            .parts
            .iter()
            .zip(&b.parts)
            .map(|(p, q)| (p.world, q.world));
        for (p, q) in pairs.chain([(a.root, b.root)]) {
            for (x, y) in p.m.iter().flatten().zip(q.m.iter().flatten()) {
                assert!((x - y).abs() < 0.02, "{p:?} {q:?}");
            }
        }
    }
}

/// Size and stretch by their handles, and by a drag on the actor; live as committed.
#[test]
fn handles_size_and_stretch() {
    for (kind, on_actor, mods) in [
        (Kind::Size, false, Modifiers::default()),
        (Kind::Size, false, SHIFT),
        (Kind::Size, true, Modifiers::default()),
        (Kind::Stretch, false, Modifiers::default()),
        (Kind::Stretch, true, SHIFT),
    ] {
        for out in [1.0, -1.0] {
            let Some((mut s, mut ed, lib, _, arid)) = setup() else {
                return;
            };
            let before = bytes(&s);
            tool(&mut s, kind);
            let (from, way) = if on_actor {
                (actor_point(&mut s, arid), (0.6, -0.8))
            } else {
                let h = handle(&s, if kind == Kind::Size { 1 } else { 0 });
                (h.at, h.out)
            };
            let by = (way.0 * 20.0 * out, way.1 * 20.0 * out);
            pull(&mut s, from, by, mods);
            let (Amount::Size(p, false) | Amount::Stretch(p, false)) = amount(&s) else {
                panic!("{kind:?}: {:?}", amount(&s));
            };
            assert!(if out > 0.0 { p > 103 } else { p < 97 }, "{kind:?} {p}");
            assert!(!mods.shift || p % 10 == 0, "{p}");
            let live = s.transform_pose().unwrap().clone();
            up(&mut s, with(mods));
            let op = match kind {
                Kind::Size => ActorOp::Size {
                    arid,
                    factor: fixed(f64::from(p) / 100.0),
                },
                _ => squash_op(arid, 100.0 / f64::from(p)),
            };
            ed.run(&mut ActorCommand::new(env_of(&s), 0, 1, op))
                .unwrap();
            same_file(&s, ed, lib);
            s.present();
            same_pose(&live, &s.shown.as_ref().unwrap().state);
            s.undo();
            assert_eq!(bytes(&s), before);
        }
    }
}

/// On the actor a drag goes as in retail: right and up one way, left and down the other.
#[test]
fn a_drag_on_the_actor_turns_as_retail() {
    let Some((mut s, _, _, _, arid)) = setup() else {
        return;
    };
    for (kind, sign) in [(Kind::Spin, 1), (Kind::Tip, -1)] {
        for (by, way) in [
            ((50.0, 0.0), 1),
            ((0.0, -50.0), 1),
            ((-50.0, 0.0), -1),
            ((0.0, 50.0), -1),
        ] {
            tool(&mut s, kind);
            let from = actor_point(&mut s, arid);
            let (cam, _) = s.shown_camera().unwrap();
            let g = s.gizmo.clone();
            let f = follow_from(g.as_ref(), None, from, &cam);
            let Follow::Along { way: w, rate, .. } = f else {
                panic!("{f:?}")
            };
            let raw = (by.0 * w.0 + by.1 * w.1) * rate;
            assert!(raw * (sign * way) as f32 > 0.2, "{kind:?} {by:?}: {raw}");
        }
    }
}

/// The ring drawn is the circle the actor's points really go round, whatever turned it
/// before, at any frame of a walk, from the frame on or at it only; and its axis stays.
#[test]
fn the_ring_is_what_the_actor_turns_about() {
    let Some((mut s, mut ed, lib, _, arid)) = setup() else {
        return;
    };
    walk(&mut s, &mut ed, lib, arid);
    let (first, last) = s.frames().unwrap();
    assert!(last > first + 6, "{first} {last}");
    let mut checked = 0;
    for before in [None, Some((0, 40, 0)), Some((35, 70, -20))] {
        if let Some((x, y, z)) = before {
            s.set_frame(first + 2);
            s.selected_op(|arid| ActorOp::Rotate {
                arid,
                x: degrees(x.into()),
                y: degrees(y.into()),
                z: degrees(z.into()),
                forward: true,
            });
        }
        for frame in [first, first + 3, first + 6] {
            s.set_frame(frame);
            for kind in [Kind::Spin, Kind::Tip, Kind::Roll] {
                for hold in [false, true] {
                    tool(&mut s, kind);
                    let a = s.selected_frame().unwrap().clone();
                    let (cam, _) = s.shown_camera().unwrap();
                    let turn = s.rig.as_ref().unwrap().trial.rotation_axes(!hold);
                    let ring = Gizmo::new(kind, &a, &turn, &turn, None, &cam)
                        .unwrap()
                        .ring()
                        .unwrap()
                        .clone();
                    let mut v = [0; 3];
                    v[kind.axis().unwrap()] = degrees(40.0);
                    let op = ActorOp::Rotate {
                        arid,
                        x: v[0],
                        y: v[1],
                        z: v[2],
                        forward: !hold,
                    };
                    assert!(s.actor_op_at(op, frame).is_some());
                    s.present();
                    let b = s.selected_frame().unwrap().clone();
                    let change = a.root.inverse().unwrap().then(&b.root);
                    for angle in [0.0f32, 1.0, 2.5, 4.0] {
                        let went = change.transform_point(ring.point(angle));
                        let drawn = ring.point(angle + 40f32.to_radians());
                        let off = (went - drawn).length() / ring.r;
                        assert!(off < 0.03, "{kind:?} {hold} {frame} {before:?}: {off}");
                    }
                    checked += 1;
                    s.undo();
                    s.present();
                }
            }
        }
    }
    assert_eq!(checked, 3 * 3 * 3 * 2);
}

/// On a walk a drag starts from what the frame shows, and the frames before it stay.
#[test]
fn a_drag_on_a_walk() {
    let Some((mut s, mut ed, lib, _, arid)) = setup() else {
        return;
    };
    walk(&mut s, &mut ed, lib, arid);
    s.set_frame(5);
    tool(&mut s, Kind::Spin);
    turn(&mut s, 60.0, Modifiers::default());
    let Amount::Turn(d) = amount(&s) else {
        panic!()
    };
    assert!((d - 60).abs() <= 1, "{d}");
    let live = s.transform_pose().unwrap().clone();
    up(&mut s, at(1.0));
    ed.run(&mut ActorCommand::new(
        env_of(&s),
        0,
        5,
        ActorOp::Rotate {
            arid,
            x: 0,
            y: degrees(d.into()),
            z: 0,
            forward: true,
        },
    ))
    .unwrap();
    same_file(&s, ed, lib);
    s.present();
    same_pose(&live, &s.shown.as_ref().unwrap().state);
}

/// Back where it began, or never farther than a click: nothing changes, no undo step.
#[test]
fn no_change_is_no_step() {
    let Some((mut s, _, _, _, arid)) = setup() else {
        return;
    };
    let (before, label) = (bytes(&s), s.project.editor.undo_label().map(str::to_string));
    for kind in Kind::ALL {
        tool(&mut s, kind);
        let p = actor_point(&mut s, arid);
        pull(&mut s, p, (1.0, 1.0), Modifiers::default());
        up(&mut s, at(1.0));
        pull(&mut s, p, (40.0, -20.0), Modifiers::default());
        assert_ne!(amount(&s), Amount::Nothing);
        drag(&mut s, p.0, p.1, at(1.0));
        up(&mut s, at(1.0));
        assert_eq!(bytes(&s), before, "{kind:?}");
        assert_eq!(s.project.editor.undo_label(), label.as_deref());
    }
    // A whole turn round is none.
    tool(&mut s, Kind::Roll);
    turn(&mut s, 360.0, SHIFT);
    assert_eq!(amount(&s), Amount::Turn(360));
    up(&mut s, with(SHIFT));
    assert_eq!(bytes(&s), before);
}

/// A drag ends, changing nothing, when what it was pressed on goes or is another: Escape,
/// the system taking the pointer, undo, another frame, scene, selection or movie, playing.
#[test]
fn a_drag_never_lands_elsewhere() {
    type Event = fn(&mut Studio);
    let events: [(&str, Event); 13] = [
        ("escape", |s| {
            s.key(&KeyEvent {
                key: Key::Escape,
                mods: Default::default(),
            });
        }),
        ("cancelled", |s| {
            s.on_stage(
                mm_gui::ViewEvent::DragEnd {
                    button: mm_gui::MouseButton::Left,
                    cancelled: true,
                },
                at(2.0),
            )
        }),
        ("undo", Studio::undo),
        ("frame", |s| s.step_frame(1)),
        ("frame and back", |s| {
            s.set_frame(2);
            s.present();
            s.set_frame(1);
        }),
        ("scene", |s| s.goto_scene(1)),
        ("deselect", |s| s.selected = None),
        ("other actor", |s| s.selected = Some(99)),
        ("delete", Studio::delete_actor),
        ("edit", |s| s.rotate(0.0, 45.0)),
        ("movie", |s| {
            s.replace_project(Project::new_movie().unwrap())
        }),
        ("play", Studio::toggle_play),
        ("tool", |s| s.set_tool(Tool::Select)),
    ];
    for (what, event) in events {
        for kind in [Kind::Spin, Kind::Size, Kind::Stretch] {
            let Some((mut s, mut ed, lib, bg, arid)) = setup() else {
                return;
            };
            walk(&mut s, &mut ed, lib, arid);
            s.add_scene(bg, 1);
            s.goto_scene(0);
            s.set_frame(1);
            s.selected = Some(arid);
            tool(&mut s, kind);
            let p = actor_point(&mut s, arid);
            pull(&mut s, p, (40.0, -10.0), Modifiers::default());
            assert_ne!(amount(&s), Amount::Nothing);
            assert!(s.gesture_live(), "an autosave waits for it");
            event(&mut s);
            let after = bytes(&s);
            s.gesture_tick(2.0);
            s.present();
            assert!(s.transform_drag().is_none(), "{what} {kind:?}");
            // The mouse goes on, and is let go.
            drag(&mut s, p.0 + 60.0, p.1, at(2.0));
            s.present();
            up(&mut s, at(2.0));
            s.present();
            assert_eq!(bytes(&s), after, "{what} {kind:?}");

            // Also when nothing is drawn between it and the release.
            let Some((mut s, mut ed, lib, bg, arid)) = setup() else {
                return;
            };
            walk(&mut s, &mut ed, lib, arid);
            s.add_scene(bg, 1);
            s.goto_scene(0);
            s.set_frame(1);
            s.selected = Some(arid);
            tool(&mut s, kind);
            let p = actor_point(&mut s, arid);
            pull(&mut s, p, (40.0, -10.0), Modifiers::default());
            event(&mut s);
            let after = bytes(&s);
            if what == "frame and back" {
                continue; // (It is where it was pressed again.)
            }
            up(&mut s, at(2.0));
            assert_eq!(bytes(&s), after, "{what} {kind:?}");
        }
    }
}

/// A ring seen from the side: what is held stays under the pointer on both halves, and a
/// drag past its ends goes on.
#[test]
fn a_flat_ring_goes_on_past_its_ends() {
    let Some((mut s, ..)) = setup() else {
        return;
    };
    tool(&mut s, Kind::Spin);
    let (cam, _) = s.shown_camera().unwrap();
    let ring = s.gizmo.as_ref().unwrap().ring().unwrap().clone();
    assert!(ring.facing < EDGE_ON, "{}", ring.facing);
    for half in [0.0, std::f32::consts::PI] {
        let flat = Flat::new(&ring, &cam, ring.front + half + 0.3).unwrap();
        for i in -6..=6 {
            let a = ring.front + half + i as f32 * 0.25;
            let off = (flat.angle(flat.x(a)) - a).rem_euclid(std::f32::consts::TAU);
            assert!(off < 1e-3 || off > std::f32::consts::TAU - 1e-3, "{off}");
        }
        let all: Vec<f32> = (-40..=40)
            .map(|i| flat.angle(i as f32 * 0.1 * ring.r_px))
            .collect();
        let even = |w: &[f32]| w[1] - w[0] > 0.05 && w[1] - w[0] < 0.3;
        assert!(all.windows(2).all(even), "{all:?}");
    }
}

/// As far as an actor can be sized and stretched, and it says so.
#[test]
fn limits_stop_a_drag() {
    for kind in [Kind::Size, Kind::Stretch] {
        for out in [3000.0, -3000.0] {
            let Some((mut s, _, _, _, arid)) = setup() else {
                return;
            };
            // Over and over: it stops at the end, and never fails.
            for _ in 0..4 {
                tool(&mut s, kind);
                let p = actor_point(&mut s, arid);
                down(&mut s, p.0, p.1, at(1.0));
                drag(&mut s, p.0 + out, p.1, at(1.0));
                s.present();
                let status = s.status.clone();
                up(&mut s, at(1.0));
                s.present();
                assert!(
                    !s.status.contains("outside") && !s.status.contains("limit"),
                    "{status} / {}",
                    s.status
                );
            }
            s.present();
            let trial = &s.rig.as_ref().unwrap().trial;
            let (v, range) = match kind {
                Kind::Size => (one(trial.size()), SIZE_RANGE),
                _ => (one(trial.stretch()[1]), STRETCH_RANGE),
            };
            let end = if out > 0.0 { range.1 } else { range.0 };
            assert!((v / end - 1.0).abs() < 0.02, "{kind:?} {out}: {v}");
            assert!(s.gizmo.is_some());
        }
    }
    let Some((mut s, _, _, _, arid)) = setup() else {
        return;
    };
    tool(&mut s, Kind::Size);
    let p = actor_point(&mut s, arid);
    pull(&mut s, p, (3000.0, 0.0), Modifiers::default());
    let said = s.transform_drag().unwrap().readout();
    assert!(said.contains("as big as it goes"), "{said}");
}

/// Another axis's ring turns about that one; another actor is selected and turned, the
/// tool staying; a press on neither changes nothing.
#[test]
fn what_a_press_finds() {
    let Some((mut s, _, _, _, arid)) = setup() else {
        return;
    };
    tool(&mut s, Kind::Spin);
    let (cam, _) = s.shown_camera().unwrap();
    let g = s.gizmo.clone().unwrap();
    let roll = g.rings.iter().find(|r| r.axis == 2).unwrap();
    let at_roll = (0..60)
        .filter_map(|i| roll.at(&cam, i as f32 * 0.1))
        .find(|p| (20.0..280.0).contains(&p.1) && g.hit(*p, s.slack()) == Some(Grab::Ring(2)))
        .unwrap();
    // It lights up under the pointer first.
    let (ox, oy, k) = s.picture.get();
    assert!(s.hover_stage(ox + at_roll.0 * k, oy + at_roll.1 * k));
    assert_eq!(s.hot, Some(Grab::Ring(2)));
    assert!(!s.hover_stage(ox + at_roll.0 * k, oy + at_roll.1 * k));
    down(&mut s, at_roll.0, at_roll.1, at(1.0));
    assert_eq!(s.tool, Tool::Transform(Kind::Roll));
    assert_eq!(s.transform_drag().unwrap().kind, Kind::Roll);
    up(&mut s, at(1.0));

    // Empty floor: the selection stays, and it says what to do.
    let before = bytes(&s);
    down(&mut s, 60.0, 20.0, at(1.0));
    drag(&mut s, 90.0, 20.0, at(1.0));
    up(&mut s, at(1.0));
    assert_eq!((s.selected, bytes(&s) == before), (Some(arid), true));

    // A second actor: clicked, it is the selected one, and turns.
    let t = s.catalog.templates.iter().find(|t| !t.prop).unwrap().tag;
    s.choose_template(t);
    s.click_stage(420.0, 250.0);
    s.present();
    let second = s.selected.unwrap();
    assert_ne!(second, arid);
    tool(&mut s, Kind::Size);
    let p = actor_point(&mut s, arid);
    pull(&mut s, p, (30.0, 0.0), Modifiers::default());
    assert_eq!(s.selected, Some(arid));
    assert_eq!(s.tool, Tool::Transform(Kind::Size));
    assert_eq!(s.transform_drag().unwrap().at.3, arid);
    up(&mut s, at(1.0));
    s.selected = Some(second);
    s.present();
    assert_eq!(s.rig.as_ref().unwrap().trial.size(), mm_movie::fixed::ONE);
}

/// With no actor, or one that isn't there at the frame, it says so and does nothing.
#[test]
fn an_actor_that_is_not_there() {
    let Some((mut s, _, _, _, arid)) = setup() else {
        return;
    };
    // It comes on at frame 3 only.
    s.set_frame(1);
    s.selected = None;
    s.set_tool(Tool::Transform(Kind::Spin));
    s.present();
    assert!(s.gizmo.is_none());
    assert!(s.transform_hint().0.contains("Click an actor"));
    down(&mut s, 60.0, 20.0, at(1.0));
    up(&mut s, at(1.0));
    s.selected = Some(arid);
    s.actor_op(ActorOp::RemoveFromStage { arid });
    s.selected = Some(arid);
    s.present();
    if s.selected_frame().is_some() {
        s.step_frame(1);
        s.selected = Some(arid);
        s.present();
    }
    assert!(s.selected_frame().is_none());
    assert!(s.gizmo.is_none());
    assert!(
        s.transform_hint().0.contains("not on the stage"),
        "{:?}",
        s.transform_hint()
    );
    let before = bytes(&s);
    down(&mut s, 272.0, 220.0, at(1.0));
    drag(&mut s, 300.0, 220.0, at(1.0));
    up(&mut s, at(1.0));
    assert_eq!(bytes(&s), before);
    assert!(s.status.contains("not on the stage"), "{}", s.status);
}

/// Handles can be taken hold of for an actor tiny, huge, near the camera or half off the
/// picture, and whole numbers are drawn.
#[test]
fn handles_stay_in_reach() {
    let Some((mut s, _, _, _, arid)) = setup() else {
        return;
    };
    let mut seen = 0;
    for size in [0.25, 1.0, 10.0] {
        for (dx, dz) in [
            (0.0, 0.0),
            (-14.0, 0.0),
            (14.0, -30.0),
            (0.0, 14.0),
            (3.0, 22.0),
        ] {
            s.present();
            let (cam, _) = s.shown_camera().unwrap();
            let mut state = s.shown.as_ref().unwrap().state.clone();
            let mut root = state.actors.iter().find(|a| a.arid == arid).unwrap().root;
            let pos = root.translation_part() + Vec3::new(dx, 0.0, dz);
            root = Mat34::scale(Vec3::new(size, size, size))
                .then(&root.then(&Mat34::translation(-root.translation_part())))
                .then(&Mat34::translation(pos));
            with_root(&mut state, arid, &root);
            let a = state.actors.iter().find(|a| a.arid == arid).unwrap();
            let mut axes = a.root;
            for i in 0..3 {
                let n = axes.row(i).normalized();
                axes.m[i] = [n.x, n.y, n.z];
            }
            for kind in Kind::ALL {
                let Some(g) = Gizmo::new(kind, a, &axes, &axes, None, &cam) else {
                    continue;
                };
                for h in &g.handles {
                    assert!((0.0..=544.0).contains(&h.at.0) && (0.0..=306.0).contains(&h.at.1));
                    assert!(h.len >= 30.0 && h.out.0.hypot(h.out.1) > 0.99);
                }
                if let Some(r) = g.ring() {
                    assert!((39.0..=106.0).contains(&r.r_px), "{}", r.r_px);
                }
                for sweep in [None, Some((0.0, 1.0)), Some((1.0, -20.0))] {
                    let _ = g.shape(1.4, g.hit((272.0, 150.0), 10.0), sweep);
                }
                for grab in [None, Some(Grab::Ring(kind.axis().unwrap_or(0)))] {
                    match follow_from(Some(&g), grab, (272.0, 200.0), &cam) {
                        Follow::Round { last, .. } => assert!(last.is_finite()),
                        Follow::Flat { flat, x0, .. } => {
                            assert!(flat.angle(x0 + 900.0).is_finite() && flat.r > 0.0)
                        }
                        Follow::Along { way, rate, .. } => {
                            assert!((way.0 * rate).is_finite() && (way.1 * rate).is_finite())
                        }
                    }
                }
                seen += 1;
            }
        }
    }
    assert!(seen > 40, "{seen}");
}

/// Reset, next to the tools, undoes what the tool that is out does, and only that.
#[test]
fn reset_goes_with_the_tool() {
    let Some((mut s, _, _, _, arid)) = setup() else {
        return;
    };
    s.rotate(30.0, 0.0);
    s.resize(2.0);
    s.reset_transform(false, true);
    s.tool = Tool::Transform(Kind::Size);
    s.present();
    assert_eq!(s.rig.as_ref().unwrap().trial.size(), fixed(2.0));
    s.reset_transform(true, false);
    s.present();
    let rig = s.rig.as_ref().unwrap();
    assert_eq!((rig.at.3, rig.trial.size()), (arid, mm_movie::fixed::ONE));
}
