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
    let env = &ActorEnv::new(lib).unwrap();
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
    let Some((mut s, mut ed, lib, bg, arid)) = setup() else {
        return;
    };
    walk(&mut s, &mut ed, lib, arid);
    s.add_scene(bg, 1);
    // (Without the pictures of the scenes, which a save draws anew each time.)
    let stored = |s: &Studio| {
        let options = mm_edit::SaveOptions::default();
        s.project.doc().to_bytes(&options).unwrap()
    };
    let movie = stored(&s);
    for (what, event) in events {
        for kind in [Kind::Spin, Kind::Size, Kind::Stretch] {
            // With something drawn between it and the release, and without.
            for drawn in [true, false] {
                if what == "frame and back" && !drawn {
                    continue; // (It is where it was pressed again.)
                }
                // The movie opened anew, with a step to undo that leaves the actor there.
                s.playing = false;
                let p = Project::open("a.3mm".into(), None, movie.clone()).unwrap();
                s.replace_project(p);
                s.goto_scene(0);
                s.set_frame(1);
                s.selected = Some(arid);
                s.rotate(0.0, 10.0);
                let opened = stored(&s);
                tool(&mut s, kind);
                let p = actor_point(&mut s, arid);
                pull(&mut s, p, (40.0, -10.0), Modifiers::default());
                assert_ne!(amount(&s), Amount::Nothing);
                assert!(s.gesture_live(), "an autosave waits for it");
                assert_eq!(stored(&s), opened, "nothing is written yet");
                event(&mut s);
                let after = stored(&s);
                if drawn {
                    s.gesture_tick(2.0);
                    s.present();
                    assert!(s.transform_drag().is_none(), "{what} {kind:?}");
                    // The mouse goes on, and is let go.
                    drag(&mut s, p.0 + 60.0, p.1, at(2.0));
                    s.present();
                }
                up(&mut s, at(2.0));
                s.present();
                assert_eq!(stored(&s), after, "{what} {kind:?} {drawn}");
            }
        }
    }
}

/// What is made for one state of the movie goes with it: however often an actor is
/// dragged, that undone, the movie opened again and another scene gone to, only the movie
/// shown is in memory, and a window that is gone keeps nothing of the library.
#[test]
fn nothing_of_the_states_before_is_kept() {
    let Some((mut s, _, _, bg, arid)) = setup() else {
        return;
    };
    s.add_scene(bg, 1);
    let movie = bytes(&s);
    let mut made = Vec::new();
    for i in 0..12 {
        let before = s.project.generation;
        if i % 4 == 3 {
            let p = Project::open("a.3mm".into(), None, movie.clone()).unwrap();
            s.replace_project(p);
        }
        s.goto_scene(1);
        s.present();
        s.goto_scene(0);
        s.selected = Some(arid);
        tool(&mut s, Kind::Size);
        let p = actor_point(&mut s, arid);
        pull(&mut s, p, (30.0, 0.0), Modifiers::default());
        made.push(std::sync::Arc::downgrade(
            &s.preview.as_ref().unwrap().movie,
        ));
        up(&mut s, at(1.0));
        s.present();
        made.push(std::sync::Arc::downgrade(
            &s.preview.as_ref().unwrap().movie,
        ));
        if i % 2 == 0 {
            s.undo();
            s.present();
        }
        assert_ne!(s.project.generation, before);
        let last = std::sync::Arc::downgrade(&s.preview.as_ref().unwrap().movie);
        let kept = (made.iter())
            .filter(|m| m.upgrade().is_some() && !m.ptr_eq(&last))
            .count();
        assert_eq!(kept, 0, "drag {i}");
    }
    let lib = std::sync::Arc::downgrade(s.lib.as_ref().unwrap());
    drop(s);
    assert!(lib.upgrade().is_none());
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

/// Another axis's ring turns about that one; another actor is selected, the tool staying; a press on neither changes nothing.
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
    let before = bytes(&s);
    tool(&mut s, Kind::Size);
    let p = actor_point(&mut s, arid);
    pull(&mut s, p, (30.0, 0.0), Modifiers::default());
    // The press that selects does only that, however the hand shakes.
    assert_eq!(s.selected, Some(arid));
    assert_eq!(s.tool, Tool::Transform(Kind::Size));
    assert!(s.transform_drag().is_none());
    up(&mut s, at(1.0));
    s.present();
    assert_eq!(bytes(&s), before);
    assert!(s.status.starts_with("Selected "), "{}", s.status);
    // The next one sizes.
    pull(&mut s, p, (30.0, 0.0), Modifiers::default());
    assert_eq!(s.transform_drag().unwrap().at.3, arid);
    up(&mut s, at(1.0));
    assert_ne!(bytes(&s), before);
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

/// A point of the actor that is on none of the handles.
fn body_point(s: &mut Studio, arid: i32) -> Pixel {
    let (cam, depth) = s.shown_camera().unwrap();
    let state = &s.shown.as_ref().unwrap().state;
    let g = s.gizmo.as_ref().unwrap();
    let [l, t, r, b] = stage::bounds(state, arid, &cam).unwrap();
    let across = |i: i32, (from, to): (f32, f32)| from + (to - from) * i as f32 / 16.0;
    (1..16)
        .flat_map(|y| (1..16).map(move |x| (across(x, (l, r)), across(y, (t, b)))))
        .find(|&(x, y)| {
            stage::pick(state, &cam, depth.as_deref(), x, y) == Some(arid)
                && g.hit((x, y), s.slack()).is_none()
        })
        .expect("a point beside the handles")
}

/// A scene with an actor whose action follows the slope of its path, walking up one and
/// standing at its end; and the last frame.
fn on_a_slope() -> Option<(Studio, i32, i32)> {
    let (mut s, _, lib, _, _) = setup()?;
    s.delete_actor();
    let env = ActorEnv::new(lib).unwrap();
    let pitches = |t: &Tag| {
        let b = env.body(s.project.doc(), t).ok()?;
        // `factnRotateX`.
        (b.template.actions.iter())
            .find(|a| a.flags & 1 != 0 && a.cels.len() > 1)
            .map(|a| a.id as i32)
    };
    let (template, anid) =
        (s.catalog.templates.iter()).find_map(|t| Some((t.tag, pitches(&t.tag)?)))?;
    s.choose_template(template);
    s.click_stage(272.0, 220.0);
    s.present();
    let arid = s.selected.unwrap();
    s.actor_op(ActorOp::Action {
        arid,
        anid,
        cel: 0,
        freeze: false,
    });
    s.present();
    let from = s.selected_frame().unwrap().root.translation_part();
    let points = [(10.0, 4.0), (22.0, 12.0)].map(|(x, y)| mm_edit::PathPoint {
        at: tools::xyz(from + Vec3::new(x, y, 3.0)),
        hold: 0,
    });
    let op = PathOp::Record {
        arid,
        input: PathInput::Points(points.to_vec()),
        freeze: false,
        ground: false,
        cycle: false,
        rejoin: false,
    };
    let mut cmd = PathCommand::new(&env, 0, 1, op);
    let e = s.project.editor.run(&mut cmd).unwrap();
    let end = cmd.end.unwrap();
    s.changed(e);
    // (It stands from the path's end on.)
    let mut cmd = SceneCommand::Extend {
        scene: 0,
        frame: end + 4,
    };
    s.run(&mut cmd);
    s.selected = Some(arid);
    s.set_frame(end + 4);
    s.present();
    Some((s, arid, end + 4))
}

/// The handles drawn, those the pointer is measured on and the operation are of the same
/// axes: with Ctrl from the press on, and when it is pressed and let go on the way, which
/// keeps what was turned.
#[test]
fn ctrl_takes_the_ring_along() {
    let Some((mut s, _, end)) = on_a_slope() else {
        return;
    };
    for frame in [3, end] {
        for kind in [Kind::Spin, Kind::Roll] {
            s.set_frame(frame);
            tool(&mut s, kind);
            let trial = s.rig.as_ref().unwrap().trial.clone();
            let (free, held) = (trial.rotation_axes(true), trial.rotation_axes(false));
            let apart = (free.row(1) - held.row(1)).length();
            assert!(apart > 0.05, "they differ on a slope: {apart}");
            let a = s.selected_frame().unwrap().clone();
            let (cam, _) = s.shown_camera().unwrap();
            let agree = |s: &Studio, hold: bool, what: &str| {
                let d = s.transform_drag().unwrap();
                assert_eq!(d.hold, hold, "{what}");
                let axes = if hold { &held } else { &free };
                let reach = Reach::of(&a, axes);
                let want = Gizmo::new(kind, &a, axes, &held, Some(&reach), &cam);
                assert_eq!(d.gizmo, want, "{what}: measured");
                assert_eq!(s.gizmo, want, "{what}: drawn");
                match d.op() {
                    Some(ActorOp::Rotate { forward, .. }) => assert_eq!(forward, !hold),
                    op => assert!(op.is_none()),
                }
                // What is marked as turned ends at the pointer's place on the ring.
                if let (Follow::Round { last, .. }, Some((from, by))) = (&d.follow, d.sweep()) {
                    let off = (from + by - last + 3.0).rem_euclid(std::f32::consts::TAU) - 3.0;
                    assert!(off.abs() < 0.02, "{what}: {off}");
                }
            };
            // Ctrl down at the press.
            let angle = grip_angle(&mut s, 0.0);
            let p = ring_px(&mut s, angle);
            down(&mut s, p.0, p.1, with(CTRL));
            s.present();
            agree(&s, true, "at the press");
            let (dx, dy) = (30.0, -12.0);
            for i in 1..=6 {
                let t = i as f32 / 6.0;
                drag(&mut s, p.0 + dx * t, p.1 + dy * t, with(CTRL));
                s.present();
                agree(&s, true, "held");
            }
            let Amount::Turn(d) = amount(&s) else {
                panic!()
            };
            assert_ne!(d, 0);
            // Let go and pressed, the pointer resting: as much as it was.
            for mods in [Modifiers::default(), CTRL, Modifiers::default()] {
                drag(&mut s, p.0 + dx, p.1 + dy, with(mods));
                s.present();
                agree(&s, mods.command, "changed");
                assert_eq!(amount(&s), Amount::Turn(d));
            }
            drag(&mut s, p.0 + dx + 9.0, p.1 + dy, with(Modifiers::default()));
            s.present();
            agree(&s, false, "on");
            let live = s.transform_pose().cloned();
            up(&mut s, at(1.0));
            s.present();
            if let Some(live) = live {
                same_pose(&live, &s.shown.as_ref().unwrap().state);
                s.undo();
            }
            s.present();
        }
    }
}

/// Where an actor stands on a slope, a rotation from there on begins at what is seen: it
/// is one operation that makes up for the pitch retail's puts on again.
#[test]
fn no_jump_at_the_end_of_a_slope() {
    let Some((mut s, arid, end)) = on_a_slope() else {
        return;
    };
    let before = bytes(&s);
    s.set_frame(end - 2);
    s.present();
    let root = s.selected_frame().unwrap().root;
    let apart = |a: &Mat34, b: &Mat34| {
        (0..3).fold(0f32, |m, i| m.max((a.row(i) - b.row(i)).length())) / a.row(0).length()
    };
    // The operation alone would jump.
    let plain = ActorOp::Rotate {
        arid,
        x: 0,
        y: degrees(1.0),
        z: 0,
        forward: true,
    };
    tool(&mut s, Kind::Spin);
    let jumped = s.rig.as_ref().unwrap().trial.root_after(&plain).unwrap();
    assert!(apart(&root, &jumped) > 0.1, "{}", apart(&root, &jumped));
    for kind in [Kind::Spin, Kind::Tip, Kind::Roll] {
        tool(&mut s, kind);
        let p = body_point(&mut s, arid);
        down(&mut s, p.0, p.1, at(1.0));
        for i in 3..40 {
            drag(&mut s, p.0 + i as f32, p.1, at(1.0));
            let Amount::Turn(d) = amount(&s) else {
                panic!()
            };
            let Some(pose) = s.transform_pose() else {
                continue;
            };
            let a = pose.actors.iter().find(|a| a.arid == arid).unwrap();
            let most = (d as f32).to_radians().abs() * 1.05 + 0.01;
            assert!(apart(&root, &a.root) < most, "{kind:?} {d}°");
        }
        let live = s.transform_pose().unwrap().clone();
        let step = s.project.editor.undo_label().map(str::to_string);
        up(&mut s, at(1.0));
        s.present();
        same_pose(&live, &s.shown.as_ref().unwrap().state);
        // And it stays so in the frames after the one it was turned at.
        let turned = s.selected_frame().unwrap().root;
        s.set_frame(end);
        s.present();
        assert_eq!(s.selected_frame().unwrap().root, turned);
        s.undo();
        assert_eq!(s.project.editor.undo_label(), step.as_deref());
        assert_eq!(bytes(&s), before, "one step");
        s.set_frame(end - 2);
        s.present();
    }
    // The buttons begin there too.
    s.rotate(0.0, 1.0);
    s.present();
    assert!(apart(&root, &s.selected_frame().unwrap().root) < 0.03);
}

/// The panel's Tilt leans the actor the way it faces.
#[test]
fn tilt_goes_forward() {
    let Some((mut s, ..)) = setup() else {
        return;
    };
    tool(&mut s, Kind::Tip);
    let axes = s.rig.as_ref().unwrap().trial.rotation_axes(true);
    let before = s.selected_frame().unwrap().root;
    s.tilt();
    s.present();
    let after = s.selected_frame().unwrap().root;
    // Its up goes towards its z, which is what a path points along its way.
    let up = before
        .inverse()
        .unwrap()
        .then(&after)
        .transform_vector(axes.row(1));
    let lean = up.dot(axes.row(2));
    assert!((lean - 0.5).abs() < 0.01, "{lean}");
}

/// When an amount can't be tried, the stage shows the actor as it is: what a release
/// then makes.
#[test]
fn a_failed_trial_shows_nothing() {
    let Some((mut s, _, _, _, arid)) = setup() else {
        return;
    };
    // An actor that has left the stage at frame 2: every operation there fails.
    s.run(&mut SceneCommand::Extend { scene: 0, frame: 3 });
    s.set_frame(2);
    s.selected = Some(arid);
    s.actor_op(ActorOp::RemoveFromStage { arid });
    let env = s.env.as_ref().unwrap();
    let gone = s.project.doc().actor_trial(env, 0, 2, arid).unwrap();
    assert!(!gone.on_stage());
    s.set_frame(1);
    s.selected = Some(arid);
    tool(&mut s, Kind::Spin);
    let p = body_point(&mut s, arid);
    let before = bytes(&s);
    pull(&mut s, p, (40.0, 0.0), Modifiers::default());
    assert!(s.transform_pose().is_some());
    let Gesture::Transform(d) = &mut s.gesture else {
        panic!()
    };
    d.trial = gone;
    drag(&mut s, p.0 + 70.0, p.1, at(1.0));
    s.present();
    assert!(s.transform_pose().is_none());
    assert_eq!(amount(&s), Amount::Nothing);
    assert!(s.status.starts_with("Spin: "), "{}", s.status);
    up(&mut s, at(1.0));
    assert_eq!(bytes(&s), before);
}

/// While the movie plays there are no handles and no actor is worked out for them; they
/// are back when it stops.
#[test]
fn no_handles_while_playing() {
    let Some((mut s, mut ed, lib, _, arid)) = setup() else {
        return;
    };
    walk(&mut s, &mut ed, lib, arid);
    s.set_frame(2);
    tool(&mut s, Kind::Spin);
    s.toggle_play();
    assert!(s.playing);
    s.rig = None;
    s.present();
    assert!(s.gizmo.is_none() && s.rig.is_none());
    s.toggle_play();
    s.present();
    assert!(s.gizmo.is_some() && s.rig.is_some());
}

/// The picture is made again for another amount, not for every motion of the mouse.
#[test]
fn the_picture_is_made_when_the_amount_changes() {
    let Some((mut s, _, _, _, arid)) = setup() else {
        return;
    };
    tool(&mut s, Kind::Spin);
    let p = body_point(&mut s, arid);
    pull(&mut s, p, (40.0, 0.0), SHIFT);
    let (shown, was) = (s.presented, amount(&s));
    for i in 1..=3 {
        drag(&mut s, p.0 + 40.0 + i as f32 * 0.5, p.1, with(SHIFT));
        s.present();
        assert_eq!((s.presented, amount(&s)), (shown, was));
        // (The amount goes with the pointer.)
        assert_eq!(
            s.transform_drag().unwrap().pointer.0,
            p.0 + 40.0 + i as f32 * 0.5
        );
    }
    drag(&mut s, p.0 + 80.0, p.1, with(SHIFT));
    s.present();
    assert!(s.presented != shown && amount(&s) != was);
}
