//! The action preview without the GUI. All but [`wrapping`] need `MM_CONTENT_DIR` and are
//! skipped without it.

use mm_edit::{Editor, MouseSample, PathInput};

use super::*;
use crate::preview_tests::{Rt, name_of, press, rect, tap, window_of};
use crate::tool_tests::{at, down, drag, env_of, plane, same_file, setup, up};

/// An action with several cels, for the first actor of the content ("Jump").
const JUMP: usize = 16;

/// The setup of the tool tests, with the preview's box on screen.
fn previewing() -> Option<(Studio, Editor, &'static Library, i32)> {
    let (mut s, ed, lib, _, arid) = setup()?;
    show(&mut s);
    Some((s, ed, lib, arid))
}

/// What the view does: place the box and tell its size.
fn show(s: &mut Studio) {
    s.panel = Panel::Inspector;
    s.layout.inspector = true;
    s.action.placed.set(true);
    s.action.visible.set(true);
    s.action.space = (200, 110);
}

/// A tick at `now`: whether the view is built again, and when it comes back.
fn tick(s: &mut Studio, now: f64) -> (bool, Option<f64>) {
    s.present();
    s.action_tick(now)
}

/// The anid, cel and play state in the box.
fn boxed(s: &Studio) -> (usize, usize, bool) {
    s.previewed().expect("an actor in the box")
}

/// Everything a preview mustn't touch.
fn untouched(s: &Studio) -> impl PartialEq + std::fmt::Debug + use<> {
    (
        s.project.generation,
        s.modified(),
        s.project.editor.undo_label().map(String::from),
        s.project.editor.redo_label().map(String::from),
        s.cursor(),
        s.selected,
        s.project.save_bytes(s.lib.as_deref()).unwrap().0,
    )
}

/// The picture in the box: its pixels of some opacity.
fn drawn(s: &Studio) -> usize {
    s.action
        .pixels
        .rgba()
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|p| p[3] > 0)
        .count()
}

#[test]
fn wrapping() {
    assert_eq!(wrap(0, -1, 12), 11);
    assert_eq!(wrap(11, 1, 12), 0);
    assert_eq!(wrap(3, 1, 12), 4);
    assert_eq!(wrap(0, 1, 1), 0);
    assert_eq!(wrap(0, -1, 0), 0);
}

/// Choosing an action loops it at a cel per sixth of a second, round and round; nothing
/// in the movie changes, and nothing is drawn or asked for that isn't needed.
#[test]
fn choosing_loops_and_changes_nothing() {
    let Some((mut s, _, _, _)) = previewing() else {
        return;
    };
    let before = untouched(&s);
    assert!(tick(&mut s, 0.0).0);
    assert_eq!(boxed(&s), (0, 0, false), "the actor's own action");
    assert_eq!(s.chosen_action(), None);
    assert!(drawn(&s) > 500, "{}", drawn(&s));
    assert_eq!(s.action.pictures, 1);
    for k in 0..10 {
        assert_eq!(tick(&mut s, f64::from(k)), (false, None), "idle");
    }
    assert_eq!(s.action.pictures, 1);

    s.choose_action(JUMP);
    let n = s.cel_count(JUMP);
    assert!(n > 3);
    let (changed, wake) = tick(&mut s, 10.0);
    assert!(changed);
    assert_eq!(boxed(&s), (JUMP, 0, true));
    let mut wake = wake.expect("it plays");
    assert!((wake - 10.0 - CEL_S).abs() < 1e-9);
    // Redraws in between show the same cel and draw nothing.
    let pictures = s.action.pictures;
    assert_eq!(tick(&mut s, 10.05), (false, Some(wake)));
    assert_eq!(s.action.pictures, pictures);
    for k in 1..=2 * n {
        let (changed, next) = tick(&mut s, wake + 0.004);
        assert!(changed);
        assert_eq!(boxed(&s).1, k % n);
        // It keeps time, however late each tick is.
        let next = next.unwrap();
        assert!((next - wake - CEL_S).abs() < 1e-9);
        wake = next;
        // While it loops the action starts at its first cel.
        assert_eq!(s.chosen_action(), Some((JUMP as i32, 0)));
    }
    // Out of sight it stops, and goes on where it was without hurrying.
    s.action.visible.set(false);
    let cel = boxed(&s).1;
    assert_eq!(tick(&mut s, wake + 5.0), (false, None));
    s.action.visible.set(true);
    let (_, next) = tick(&mut s, wake + 60.0);
    assert_eq!(boxed(&s).1, wrap(cel, 1, n));
    assert!((next.unwrap() - (wake + 60.0 + CEL_S)).abs() < 1e-9);
    assert_eq!(untouched(&s), before);
    // Nor does letting it go.
    s.drop_action_choice();
    tick(&mut s, 200.0);
    assert_eq!(boxed(&s), (0, 0, false));
    assert_eq!(untouched(&s), before);
}

/// Pausing, stepping and scrubbing stop at a cel, which is the one the action starts at.
#[test]
fn stopping_chooses_the_start() {
    let Some((mut s, _, _, _)) = previewing() else {
        return;
    };
    tick(&mut s, 0.0);
    s.choose_action(JUMP);
    let n = s.cel_count(JUMP);
    tick(&mut s, 1.0);
    tick(&mut s, 1.2);
    tick(&mut s, 1.4);
    s.toggle_action_play();
    assert_eq!(boxed(&s), (JUMP, 2, false));
    assert_eq!(s.chosen_action(), Some((JUMP as i32, 2)));
    assert_eq!(tick(&mut s, 2.0).1, None, "nothing to wake for");
    s.step_action(1);
    assert_eq!(boxed(&s).1, 3);
    for _ in 0..4 {
        s.step_action(-1);
    }
    assert_eq!(boxed(&s).1, n - 1, "around the loop");
    s.step_action(1);
    assert_eq!(boxed(&s).1, 0);
    s.stop_action_at(5);
    assert_eq!(s.chosen_action(), Some((JUMP as i32, 5)));
    s.stop_action_at(usize::MAX);
    assert_eq!(boxed(&s).1, n - 1);
    s.stop_action_at(2);
    // Pressing the row again (a double-click) keeps it.
    s.choose_action(JUMP);
    assert_eq!(boxed(&s), (JUMP, 2, false));
    // Playing goes on from there.
    s.toggle_action_play();
    tick(&mut s, 3.0);
    assert_eq!(boxed(&s), (JUMP, 2, true));
    // A step stops it at the cel after the one shown.
    s.step_action(1);
    assert_eq!(boxed(&s), (JUMP, 3, false));
    // Another action starts over.
    s.choose_action(JUMP + 1);
    assert_eq!(boxed(&s).1, 0);
    // With less motion asked for, a choice stays still until it is played.
    s.action.note_view(true, None);
    s.choose_action(JUMP);
    assert_eq!(boxed(&s), (JUMP, 0, false));
    s.toggle_action_play();
    assert!(boxed(&s).2);
}

/// Actions of one cel have nothing to play or step through, and can be applied.
#[test]
fn one_cel() {
    let Some((mut s, _, _, _)) = previewing() else {
        return;
    };
    tick(&mut s, 0.0);
    let k = (0..s.catalog.templates.len())
        .find_map(|i| {
            s.choose_template(s.catalog.templates[i].tag);
            s.click_stage(272.0, 250.0);
            tick(&mut s, 0.0);
            let n = s.selected_frame()?.body.template.actions.len();
            let found = (0..n).find(|&k| s.cel_count(k) == 1);
            if found.is_none() {
                s.undo();
                s.present();
            }
            found
        })
        .expect("an action of one cel");
    show(&mut s);
    tick(&mut s, 0.0);
    s.choose_action(k);
    assert_eq!(boxed(&s), (k, 0, false));
    s.toggle_action_play();
    s.step_action(1);
    s.stop_action_at(3);
    assert_eq!(boxed(&s), (k, 0, false));
    assert_eq!(tick(&mut s, 1.0).1, None);
    assert!(drawn(&s) > 0);
    s.apply_action();
    s.present();
    assert_eq!(s.selected_frame().unwrap().action, k as i32);
}

/// Apply is `mm-edit`'s command with the chosen cel: one step, undone and redone, and the
/// box follows the actor before and after.
#[test]
fn apply_from_a_chosen_cel() {
    let Some((mut s, mut ed, lib, arid)) = previewing() else {
        return;
    };
    tick(&mut s, 0.0);
    let steps = s.project.editor.undo_label().map(String::from);
    s.choose_action(JUMP);
    s.stop_action_at(4);
    tick(&mut s, 1.0);
    assert_eq!(s.project.editor.undo_label().map(String::from), steps);
    s.apply_action();
    assert_eq!(s.project.editor.undo_label(), Some("Action"));
    assert_eq!(s.action.choice, None);
    tick(&mut s, 2.0);
    let a = s.selected_frame().unwrap();
    assert_eq!((a.action, a.cel), (JUMP as i32, 4));
    assert_eq!(boxed(&s), (JUMP, 4, false));
    s.undo();
    tick(&mut s, 3.0);
    assert_eq!(boxed(&s), (0, 0, false));
    s.redo();
    tick(&mut s, 4.0);
    assert_eq!(boxed(&s), (JUMP, 4, false));
    let op = ActorOp::Action {
        arid,
        anid: JUMP as i32,
        cel: 4,
        freeze: false,
    };
    ed.run(&mut ActorCommand::new(env_of(&s), 0, 1, op))
        .unwrap();
    same_file(&s, ed, lib);
    // Without a choice there is nothing to apply.
    let generation = s.project.generation;
    s.apply_action();
    assert_eq!(s.project.generation, generation);
}

/// Record with it: nothing changes until the press on the stage; the press puts the
/// action on from the chosen cel and records, in one step, as the two commands do.
#[test]
fn record_with_a_chosen_cel() {
    let Some((mut s, mut ed, lib, arid)) = previewing() else {
        return;
    };
    tick(&mut s, 0.0);
    s.choose_action(JUMP);
    s.stop_action_at(3);
    let before = untouched(&s);
    let saved = s.project.save_bytes(Some(lib)).unwrap().0;
    s.record_with_action();
    assert_eq!(s.tool, Tool::Record);
    tick(&mut s, 1.0);
    assert!(s.action_armed());
    // A press without a move records nothing, and the tool stays ready.
    let (cam, y) = plane(&mut s);
    down(&mut s, 272.0, 250.0, at(5.0));
    s.gesture_tick(5.05);
    up(&mut s, at(5.1));
    tick(&mut s, 5.2);
    assert_eq!(untouched(&s), before);
    assert!(s.action_armed());
    assert_eq!(s.chosen_action(), Some((JUMP as i32, 3)));

    let point = |x: f32, t: f64| MouseSample {
        time: ((t - 10.0) * 1000.0).round() as u32,
        point: tools::xyz(stage::plane_point(&cam, y, x, 250.0).unwrap()),
        freeze: false,
        cycle: false,
    };
    down(&mut s, 272.0, 250.0, at(10.0));
    let mut expect = vec![point(272.0, 10.0)];
    for k in 1..=60 {
        let (x, t) = (272.0 + k as f32 * 2.0, 10.0 + f64::from(k) / 60.0);
        drag(&mut s, x, 250.0, at(t));
        expect.push(point(x, t));
        s.gesture_tick(t);
        assert_eq!(tick(&mut s, t), (false, None), "the preview waits");
    }
    let live = &s.scratch.as_ref().expect("the live picture").state;
    let a = live.actors.iter().find(|a| a.arid == arid).unwrap();
    assert_eq!(a.action, JUMP as i32, "the live picture has the action");
    up(&mut s, at(11.0));
    assert_eq!(s.project.editor.undo_label(), Some("Record Path"));
    assert_eq!(s.armed_action(), None, "the next one goes on with it");
    assert_eq!(s.action.choice, None);
    let end = s.cursor().frame;
    assert!(end > 4, "{end}");
    let cel = |s: &mut Studio, f: i32| {
        s.set_frame(f);
        tick(s, 20.0);
        let a = s.selected_frame().unwrap();
        (a.action, a.cel)
    };
    // It starts at the chosen cel and goes on from there.
    let anid = JUMP as i32;
    assert_eq!(cel(&mut s, 1), (anid, 3));
    assert_eq!(cel(&mut s, 2), (anid, 4));
    assert_eq!(cel(&mut s, 3), (anid, 5));
    let recorded = s.project.save_bytes(Some(lib)).unwrap().0;
    // One step.
    s.undo();
    assert!(s.project.save_bytes(Some(lib)).unwrap().0 == saved);
    s.present();
    assert_eq!(s.selected_frame().unwrap().action, 0);
    s.redo();
    assert!(s.project.save_bytes(Some(lib)).unwrap().0 == recorded);

    ed.run(&mut ActorCommand::new(
        env_of(&s),
        0,
        1,
        ActorOp::Action {
            arid,
            anid,
            cel: 3,
            freeze: false,
        },
    ))
    .unwrap();
    ed.run(&mut PathCommand::new(
        env_of(&s),
        0,
        1,
        PathOp::Record {
            arid,
            input: PathInput::Mouse(expect),
            freeze: false,
            ground: false,
            cycle: false,
            rejoin: false,
        },
    ))
    .unwrap();
    same_file(&s, ed, lib);
}

/// The choice goes with the actor and the action it was made for, not with other edits.
#[test]
fn when_the_choice_goes() {
    let Some((mut s, _, _, first)) = previewing() else {
        return;
    };
    for _ in 0..3 {
        s.extend_scene();
    }
    s.set_frame(1);
    tick(&mut s, 0.0);
    let choose = |s: &mut Studio| {
        s.choose_action(JUMP);
        s.stop_action_at(2);
        tick(s, 1.0);
        assert_eq!(boxed(s), (JUMP, 2, false));
    };
    choose(&mut s);
    // Another frame with the same action, another size, an undo of that: it stays.
    s.set_frame(2);
    tick(&mut s, 2.0);
    s.set_frame(1);
    tick(&mut s, 2.0);
    s.resize(1.25);
    tick(&mut s, 2.0);
    s.undo();
    tick(&mut s, 2.0);
    assert_eq!(boxed(&s), (JUMP, 2, false));

    // Another actor.
    let t = s
        .catalog
        .templates
        .iter()
        .filter(|t| !t.prop)
        .nth(3)
        .unwrap();
    s.choose_template(t.tag);
    s.click_stage(150.0, 250.0);
    show(&mut s);
    let second = s.selected.unwrap();
    assert_ne!(second, first);
    tick(&mut s, 3.0);
    assert_eq!(s.action.choice, None);
    s.choose_action(1);
    s.selected = Some(first);
    tick(&mut s, 4.0);
    assert_eq!(boxed(&s), (0, 0, false));

    // The cursor where the actor does something else.
    s.set_frame(3);
    tick(&mut s, 5.0);
    s.choose_action(JUMP);
    s.apply_action();
    tick(&mut s, 5.0);
    s.choose_action(1);
    s.record_with_action();
    tick(&mut s, 5.1);
    assert!(s.action_armed());
    s.set_frame(1);
    tick(&mut s, 5.2);
    assert_eq!(boxed(&s).0, 0);
    assert_eq!(s.action.choice, None);
    assert!(!s.action_armed());
    assert_eq!(s.tool, Tool::Select, "nothing to record with any more");

    // Undoing the actor away, and deleting it.
    choose(&mut s);
    assert!(s.run_cmd(Cmd::Delete));
    assert_eq!(tick(&mut s, 6.0).1, None);
    assert_eq!((s.action.actor, s.action.choice), (None, None));
    s.apply_action();
    s.undo();
    s.selected = Some(first);
    tick(&mut s, 7.0);
    assert_eq!(boxed(&s), (0, 0, false));
    // Another movie.
    choose(&mut s);
    s.action.error = "This action has no frames".into();
    s.action.reveal = Some(3);
    s.replace_project(Project::new_movie().unwrap());
    tick(&mut s, 8.0);
    assert_eq!((s.action.actor, s.action.choice), (None, None));
    assert_eq!((s.action.error.as_str(), s.action.reveal), ("", None));
    assert!(s.action.poser.is_none());
}

/// Choosing other tools, or pressing again, puts "Record with it" away.
#[test]
fn arming() {
    let Some((mut s, _, _, _)) = previewing() else {
        return;
    };
    tick(&mut s, 0.0);
    s.record_with_action();
    assert_eq!(s.tool, Tool::Record);
    assert!(s.action_armed(), "the button shows pressed");
    assert_eq!(s.armed_action(), None, "nothing chosen: the plain tool");
    s.record_with_action();
    assert_eq!((s.tool, s.action_armed()), (Tool::Select, false));
    s.record_with_action();
    // What is chosen then, and after that, is what it records with, and says so.
    for anid in [1, JUMP] {
        s.choose_action(anid);
        assert_eq!(s.armed_action(), Some((anid as i32, 0)));
        let name = s.action_name(anid as i32);
        assert!(s.status.ends_with(&name), "{}", s.status);
    }
    s.record_with_action();
    assert_eq!((s.tool, s.action_armed()), (Tool::Select, false));
    s.record_with_action();
    s.set_tool(Tool::Record);
    assert!(!s.action_armed(), "the stage's own tool is the plain one");
    s.record_with_action();
    s.drop_action_choice();
    assert_eq!((s.tool, s.action_armed()), (Tool::Select, false));
}

/// The preview's body is the stage's at the same cel, for an actor, a prop and 3-D text;
/// one camera shows every cel whole.
#[test]
fn bodies_and_framing() {
    let Some((mut s, _, _, _)) = previewing() else {
        return;
    };
    let check = |s: &mut Studio| {
        show(s);
        tick(s, 0.0);
        let a = s.selected_frame().unwrap();
        let (actions, name) = (a.body.template.actions.len(), a.body.template.name.clone());
        assert!(actions > 0);
        let text = a.body.is_text();
        let mut seen = 0;
        for anid in 0..actions {
            let n = s.cel_count(anid);
            s.choose_action(anid);
            s.stop_action_at(n / 2);
            tick(s, 1.0);
            assert!(drawn(s) > 50, "{name} {anid}: {}", drawn(s));
            let poser = s.action.poser.as_mut().unwrap().1.as_mut().unwrap();
            let cam = poser.camera(anid, 200.0 / 110.0).unwrap();
            for cel in 0..n {
                let mut b = poser.pose(anid, cel).unwrap();
                let t = poser.body().template.clone();
                for p in b.parts(&t).unwrap() {
                    for v in &p.model.vertices {
                        let v = p.world.transform_point(v.position_f32().into());
                        let at = v - cam.to_world.translation_part();
                        let h = -at.z * (cam.fov / 2.0).tan();
                        assert!(
                            at.y.abs() <= h && at.x.abs() <= h * cam.aspect,
                            "{name}: action {anid}, cel {cel} is cut off"
                        );
                        seen += 1;
                    }
                }
            }
            // As the stage has it once applied.
            let mut b = poser.pose(anid, n / 2).unwrap();
            let t = poser.body().template.clone();
            let posed: Vec<_> = b
                .parts_in_draw_order(&t)
                .unwrap()
                .map(|p| (p.model_chunk, p.world))
                .collect();
            s.choose_action(anid);
            s.set_action(anid as i32, (n / 2) as i32);
            s.present();
            let a = s.selected_frame().unwrap();
            assert_eq!((a.action, a.cel), (anid as i32, (n / 2) as i32));
            assert_eq!(a.parts.len(), posed.len());
            let origin = |m: &mm_math::Mat34| m.translation_part();
            for (p, (model, world)) in a.parts.iter().zip(&posed) {
                assert_eq!(p.model, *model);
                // Turned and moved, but not bent: as far from the first part.
                let stage = (origin(&p.world) - origin(&a.parts[0].world)).length();
                let mine = (origin(world) - origin(&posed[0].1)).length();
                assert!(
                    (stage - mine).abs() < 0.02 * (1.0 + stage),
                    "{name} {anid}: {stage} {mine}"
                );
            }
            tick(s, 2.0);
        }
        assert!(seen > 0);
        (actions, text)
    };
    let (n, _) = check(&mut s);
    assert!(n > 10);
    let prop = s.catalog.templates.iter().find(|t| t.prop).unwrap().tag;
    s.choose_template(prop);
    s.click_stage(150.0, 250.0);
    check(&mut s);
    s.text3d.text = mm_gui::rune::TextEdit::new("Hi".to_string());
    s.choose_text3d();
    s.click_stage(320.0, 250.0);
    let (n, text) = check(&mut s);
    assert!(text && n > 1);
}

/// An action of a damaged template says why the box is empty.
#[test]
fn an_empty_box_says_why() {
    let Some((mut s, _, lib, _)) = previewing() else {
        return;
    };
    tick(&mut s, 0.0);
    let (a, index) = (s.action.actor.unwrap(), s.selected_frame().unwrap().index);
    let bytes = s.project.save_bytes(None).unwrap().0;
    let mut movie = mm_movie::Movie::load_bytes(lib, bytes).unwrap();
    let body = movie.scenes[a.scene].bodies[index].as_mut().unwrap();
    let mut t = (*body.template).clone();
    t.actions[1].cels.clear();
    let bad = mm_math::Mat34::translation(mm_math::Vec3::new(f32::NAN, 0.0, 0.0));
    t.actions[2].matrices.fill(bad);
    Arc::get_mut(body).unwrap().template = Arc::new(t);
    s.action.poser.as_mut().unwrap().1 = ActionPoser::new(&movie, a.scene, index, 1);
    for (anid, says) in [(1, "no frames"), (2, "Nothing of the actor"), (0, "")] {
        s.choose_action(anid);
        tick(&mut s, 1.0);
        assert!(s.action.error.contains(says), "{anid}: {}", s.action.error);
        assert_eq!(s.action.error.is_empty(), says.is_empty());
    }
}

/// What a picture costs (`--nocapture`; meant for `--release`).
#[test]
fn cost() {
    let Some((mut s, _, _, _)) = previewing() else {
        return;
    };
    for size in [(200u32, 110u32), (425, 234), (850, 420)] {
        s.action.reset();
        s.action.space = size;
        s.present();
        s.sync_action();
        s.choose_action(JUMP);
        let t = std::time::Instant::now();
        tick(&mut s, 0.0);
        let first = t.elapsed();
        let n = 100;
        let t = std::time::Instant::now();
        for _ in 0..n {
            s.step_action(1);
            tick(&mut s, 1.0);
        }
        eprintln!("{size:?}: first {first:?}, then {:?} each", t.elapsed() / n);
        // Every action's first picture (its bounds).
        let count = s.selected_frame().unwrap().body.template.actions.len();
        let worst = (0..count)
            .map(|a| {
                s.choose_action(a);
                let t = std::time::Instant::now();
                tick(&mut s, 2.0);
                t.elapsed()
            })
            .max();
        eprintln!("{size:?}: worst first picture of {count} actions {worst:?}");
    }
}

/// What moving through the movie costs with an actor selected (`--nocapture`; meant for
/// `--release`): the preview's share of each frame's tick.
#[test]
fn cost_of_moving() {
    for (what, anid) in [("at rest", 0), ("jumping", JUMP as i32)] {
        let Some((mut s, _, _, _)) = previewing() else {
            return;
        };
        s.action.space = (584, 320);
        for _ in 0..60 {
            s.extend_scene();
        }
        s.set_frame(1);
        s.present();
        s.set_action(anid, 0);
        s.selected_op(|arid| ActorOp::Freeze {
            arid,
            frozen: false,
        });
        tick(&mut s, 0.0);
        for playing in [false, true] {
            let pictures = s.action.pictures;
            let mut spent = std::time::Duration::ZERO;
            for f in 1..=60 {
                s.set_frame(f);
                s.present();
                s.playing = playing;
                let t = std::time::Instant::now();
                s.action_tick(f64::from(f));
                spent += t.elapsed();
            }
            s.playing = false;
            eprintln!(
                "{what}, {}: {:?} a frame, {} pictures",
                if playing { "playing" } else { "scrubbing" },
                spent / 60,
                s.action.pictures - pictures
            );
        }
        // An edit of something else (a keystroke's worth of a new movie).
        let mut spent = std::time::Duration::ZERO;
        for k in 0..20 {
            s.resize(if k % 2 == 0 { 1.25 } else { 0.8 });
            s.present();
            let t = std::time::Instant::now();
            s.action_tick(f64::from(k));
            spent += t.elapsed();
        }
        eprintln!("{what}, after an edit: {:?}", spent / 20);
    }
}

/// A movie with a 3-D text "Hi" selected, a choice made for it, stopped at a cel.
fn text_preview() -> Option<(Studio, i32)> {
    let (mut s, ..) = previewing()?;
    s.text3d.text = mm_gui::rune::TextEdit::new("Hi".to_string());
    s.choose_text3d();
    s.click_stage(320.0, 250.0);
    show(&mut s);
    tick(&mut s, 0.0);
    s.choose_action(1);
    s.stop_action_at(2);
    tick(&mut s, 0.1);
    let arid = s.selected?;
    Some((s, arid))
}

/// Retyped, a 3-D text actor is the same actor: the choice stays, with the new letters in
/// the box, through undo and redo, and with a recording waiting to start.
#[test]
fn the_choice_stays_while_text_is_typed() {
    let Some((mut s, arid)) = text_preview() else {
        return;
    };
    s.record_with_action();
    let hi = s.action.pixels.rgba();
    s.type3d(" you");
    tick(&mut s, 0.2);
    assert_ne!(s.selected, Some(arid));
    assert_eq!(s.action.actor.map(|a| a.arid), s.selected);
    assert_eq!(boxed(&s), (1, 2, false));
    assert_eq!(s.armed_action(), Some((1, 2)));
    assert_eq!(s.tool, Tool::Record);
    let body = s.action.poser.as_ref().unwrap().1.as_ref().unwrap().body();
    assert_eq!(body.text.as_ref().unwrap().text, "Hi you");
    let long = s.action.pixels.rgba();
    assert!(hi != long);
    s.undo();
    tick(&mut s, 0.3);
    assert_eq!((s.selected, boxed(&s)), (Some(arid), (1, 2, false)));
    assert!(s.action.pixels.rgba() == hi);
    s.redo();
    tick(&mut s, 0.4);
    assert_eq!(boxed(&s), (1, 2, false));
    assert!(s.action.pixels.rgba() == long);

    // The press records the actor there is now, though no tick came since the typing, and
    // undo takes the recording and the typing back one by one.
    s.type3d("!");
    let typed = s.selected;
    s.text3d_tick(0.45);
    assert!(s.text3d.run.is_some());
    plane(&mut s);
    down(&mut s, 320.0, 250.0, at(1.0));
    for k in 1..=30 {
        let t = 1.0 + f64::from(k) / 30.0;
        drag(&mut s, 320.0 + k as f32 * 3.0, 250.0, at(t));
        s.gesture_tick(t);
    }
    up(&mut s, at(2.0));
    assert_eq!(s.project.editor.undo_label(), Some("Record Path"));
    assert!(s.text3d.run.is_none() || !s.project.editor.step_is_open());
    s.set_frame(1);
    tick(&mut s, 2.1);
    assert_eq!(s.selected, typed);
    let a = s.selected_frame().unwrap();
    assert_eq!((a.action, a.cel), (1, 2));
    s.undo();
    assert_eq!(
        (s.selected, s.actor_name(typed.unwrap())),
        (typed, "Hi you!".into())
    );
    s.undo();
    tick(&mut s, 2.2);
    assert_eq!(s.picture3d().0, "Hi you");
}

/// Apply while the typing goes on: on the actor as it is, the typing a step before it.
#[test]
fn apply_while_text_is_typed() {
    let Some((mut s, _)) = text_preview() else {
        return;
    };
    let steps = s.project.editor.undo_count();
    s.type3d(" you");
    assert!(s.project.editor.step_is_open());
    // No tick, no picture since.
    s.apply_action();
    assert_eq!(s.project.editor.undo_count(), steps + 2, "{}", s.status);
    s.type3d("!");
    assert_eq!(s.project.editor.undo_count(), steps + 3);
    s.undo();
    tick(&mut s, 1.0);
    let a = s.selected_frame().unwrap();
    assert_eq!(
        (a.action, a.cel, s.picture3d().0.as_str()),
        (1, 2, "Hi you")
    );
    s.undo();
    tick(&mut s, 1.1);
    assert_eq!(s.selected_frame().unwrap().action, 0);
    assert_eq!(s.picture3d().0, "Hi you");
    s.undo();
    tick(&mut s, 1.2);
    assert_eq!(s.picture3d().0, "Hi");
}

/// A choice isn't used for something it wasn't made for, though no tick came since: the
/// cursor moved to another action, the actor went, another was pasted.
#[test]
fn a_stale_choice_is_not_used() {
    let Some((mut s, _, _, first)) = previewing() else {
        return;
    };
    for _ in 0..3 {
        s.extend_scene();
    }
    s.set_frame(3);
    tick(&mut s, 0.0);
    s.choose_action(2);
    s.apply_action();
    tick(&mut s, 0.1);
    let refused = |s: &mut Studio| {
        let before = s.project.generation;
        s.apply_action();
        assert_eq!(s.project.generation, before, "{}", s.status);
        assert!(s.status.starts_with("Not applied"), "{}", s.status);
        assert_eq!(s.action.choice, None);
    };
    s.choose_action(JUMP);
    s.set_frame(1);
    refused(&mut s);
    // The same for the press of a recording.
    tick(&mut s, 0.2);
    s.choose_action(JUMP);
    s.record_with_action();
    s.set_frame(3);
    let before = s.project.generation;
    down(&mut s, 272.0, 250.0, at(1.0));
    drag(&mut s, 372.0, 250.0, at(1.5));
    up(&mut s, at(2.0));
    assert_eq!(s.project.generation, before);
    assert_eq!(s.tool, Tool::Select);
    assert!(s.status.contains("let go"), "{}", s.status);
    // Another actor, the same action.
    s.set_frame(1);
    tick(&mut s, 0.3);
    s.copy(false, false);
    s.choose_action(JUMP);
    s.record_with_action();
    s.paste();
    assert_ne!(s.selected, Some(first));
    assert!(!s.action_armed() && s.armed_action().is_none());
    refused(&mut s);
    // Playing: what the actor does where the movie got to.
    s.set_frame(1);
    s.selected = Some(first);
    tick(&mut s, 0.4);
    s.choose_action(JUMP);
    s.set_frame(3);
    s.playing = true;
    refused(&mut s);
}

/// While the movie plays, and from frame to frame where the actor looks the same, nothing
/// is drawn or worked out again.
#[test]
fn moving_on_costs_nothing() {
    let Some((mut s, _, _, _)) = previewing() else {
        return;
    };
    for _ in 0..8 {
        s.extend_scene();
    }
    s.set_frame(1);
    tick(&mut s, 0.0);
    let n = s.action.pictures;
    for f in 2..6 {
        s.set_frame(f);
        tick(&mut s, f64::from(f));
    }
    s.resize(1.25);
    tick(&mut s, 7.0);
    assert_eq!(s.action.pictures, n, "the same pose");
    // Another costume is another picture.
    let cmid = {
        let a = s.selected_frame().unwrap();
        let worn = |c: u32| {
            a.parts.iter().any(
                |p| matches!(p.material, mm_movie::PartMaterial::Custom { cmid, .. } if cmid == c),
            )
        };
        let sets = &a.body.template.costumes;
        sets.iter().flatten().copied().find(|&c| !worn(c)).unwrap()
    };
    s.set_costume(cmid as i32);
    tick(&mut s, 8.0);
    assert_eq!(s.action.pictures, n + 1);
    // Playing.
    s.set_frame(1);
    tick(&mut s, 9.0);
    let n = s.action.pictures;
    s.choose_action(JUMP);
    s.apply_action();
    tick(&mut s, 9.1);
    let m = s.action.pictures;
    assert!(m > n);
    s.choose_action(1);
    tick(&mut s, 9.2);
    let chosen = s.action.choice;
    let m = s.action.pictures;
    for f in 1..8 {
        s.set_frame(f);
        s.present();
        s.playing = true;
        assert_eq!(s.action_tick(10.0 + f64::from(f)), (false, None));
    }
    assert_eq!((s.action.pictures, s.action.choice), (m, chosen));
}

// ---- in the window ----

/// The app's window, ticked as the app is.
fn window(s: Studio, size: (f32, f32)) -> Rt {
    let mut rt = window_of(s, size);
    rt.poll = mm_gui::spec::<Studio>().poll;
    run(&mut rt, 0.5);
    rt
}

fn run(rt: &mut Rt, seconds: f64) {
    for _ in 0..(seconds / 0.02).round() as usize {
        rt.frame(0.02);
    }
}

fn click(rt: &mut Rt, key: &str) {
    let r = rect(rt, key);
    tap(rt, r);
}

/// The box draws and plays only while it is on screen.
#[test]
fn it_stops_out_of_sight() {
    let Some((s, ..)) = setup() else { return };
    let mut rt = window(s, (1400.0, 860.0));
    assert!(rt.state.action.visible.get());
    assert_eq!(rt.state.action.pictures, 1);
    let r = rect(&rt, "action-box");
    assert_eq!(
        rt.state.action.space,
        (r[2].round() as u32, r[3].round() as u32)
    );
    run(&mut rt, 1.0);
    assert_eq!(rt.state.action.pictures, 1, "idle");
    click(&mut rt, "actions-row-2");
    run(&mut rt, 1.0);
    let n = rt.state.action.pictures;
    assert!((5..=9).contains(&n), "{n} in a second");
    let still = |rt: &mut Rt, why: &str| {
        run(rt, 0.4);
        assert!(!rt.state.action.visible.get(), "{why}");
        let (n, c) = (rt.state.action.pictures, rt.state.action.choice);
        run(rt, 1.0);
        assert_eq!(
            (rt.state.action.pictures, rt.state.action.choice),
            (n, c),
            "{why}"
        );
        assert!(c.is_some_and(|c| c.playing));
    };
    let plays = |rt: &mut Rt, why: &str| {
        run(rt, 0.4);
        let n = rt.state.action.pictures;
        run(rt, 1.0);
        assert!(rt.state.action.pictures > n + 4, "{why}");
    };
    // Scrolled away (the wheel over the header, where there is no list).
    let [x, y, w, _] = rect(&rt, "actor-name");
    for _ in 0..6 {
        rt.wheel(x + w / 2.0, y + 60.0, -120.0);
        rt.frame(0.02);
    }
    if rt.presented("action-box").is_some_and(|b| b.0[1] > y) {
        for _ in 0..6 {
            rt.wheel(x + w / 2.0, y + 60.0, 120.0);
            rt.frame(0.02);
        }
    }
    still(&mut rt, "scrolled away");
    rt.update(|_, tx| tx.scroll_into_view("actor-name"));
    plays(&mut rt, "back");
    click(&mut rt, "sec-action");
    still(&mut rt, "folded");
    click(&mut rt, "sec-action");
    plays(&mut rt, "unfolded");
    rt.update(|s, _| s.layout.inspector = false);
    still(&mut rt, "the inspector hidden");
    rt.update(|s, _| s.layout.inspector = true);
    plays(&mut rt, "the inspector shown");
    rt.update(|s, _| s.panel = Panel::Materials);
    still(&mut rt, "the materials");
}

/// Choosing and applying an action leave the inspector scrolled where it is, and the list
/// with the keyboard; its keys are those of the list of sounds.
#[test]
fn the_panel_stays_and_the_list_keeps_the_keys() {
    let Some((mut s, _)) = text_preview() else {
        return;
    };
    s.drop_action_choice();
    let mut rt = window(s, (1280.0, 720.0));
    rt.update(|_, tx| tx.scroll_into_view("sec-transform"));
    run(&mut rt, 0.5);
    let y = rect(&rt, "actions-row-1")[1];
    click(&mut rt, "actions-row-1");
    run(&mut rt, 0.5);
    assert_eq!(rect(&rt, "actions-row-1")[1], y);
    assert_eq!(rt.state.action.choice.map(|c| c.anid), Some(1));
    let steps = rt.state.project.editor.undo_count();
    press(&mut rt, Key::Enter);
    run(&mut rt, 1.0);
    assert_eq!(rt.state.project.editor.undo_count(), steps + 1);
    assert_eq!(rect(&rt, "actions-row-1")[1], y, "applied");
    assert_eq!(name_of(&rt, "actions-row-1"), {
        let name = rt.state.action_name(1);
        format!("{name} (now)")
    });
    press(&mut rt, Key::Down);
    assert_eq!(rt.state.action.choice.map(|c| c.anid), Some(2));
    press(&mut rt, Key::Home);
    assert_eq!(rt.state.action.choice.map(|c| c.anid), Some(0));
    // Space is the movie's.
    press(&mut rt, Key::Text(" ".into()));
    assert_eq!(rt.state.project.editor.undo_count(), steps + 1);
    press(&mut rt, Key::End);
    let last = rt.state.action.choice.unwrap().anid;
    assert_eq!(
        last + 1,
        rt.state
            .selected_frame()
            .unwrap()
            .body
            .template
            .actions
            .len()
    );
    // A double-click applies it.
    let r = rect(&rt, &row_key(last));
    tap(&mut rt, r);
    tap(&mut rt, r);
    run(&mut rt, 0.5);
    assert_eq!(rt.state.project.editor.undo_count(), steps + 2);
    assert_eq!(rt.state.action.choice, None);
}

/// Every button of the inspector is whole in the narrowest panel.
#[test]
fn nothing_is_cut_off_in_a_narrow_panel() {
    let Some((mut s, ..)) = setup() else { return };
    s.set_inspector_w(prefs::PANEL_MIN_W);
    let mut rt = window(s, (1400.0, 2000.0));
    let check = |rt: &Rt, keys: &[&str]| {
        let panel = rect(rt, "inspector");
        for key in keys {
            let r = rect(rt, key);
            assert!(
                r[2] > 20.0 && r[0] >= panel[0] && r[0] + r[2] <= panel[0] + panel[2] - 9.5,
                "{key}: {r:?} in {panel:?}"
            );
        }
    };
    check(
        &rt,
        &[
            "actor-exit",
            "actor-paste",
            "action-box",
            "action-next",
            "action-apply",
            "action-record",
            "actions-scroll",
            "tilt",
            "normalize",
            "stretch",
            "path-record",
            "path-points",
            "move-scope",
            "actor-copy-path",
        ],
    );
    rt.update(|s, _| s.selected = None);
    run(&mut rt, 0.2);
    check(
        &rt,
        &["scene-dup", "scene-del", "scene-bkgd", "scene-transition"],
    );
}

/// A sound played from a list and a looping preview don't disturb each other, and both
/// rest when they are over.
#[test]
fn with_a_sound_playing() {
    let Some((mut s, ..)) = previewing() else {
        return;
    };
    s.audio = crate::audio::EditorAudio::null();
    s.open_library(LibTab::Sounds);
    show(&mut s);
    let tag = s.import_sound("a.wav", crate::tool_tests::wave()).unwrap();
    tick(&mut s, 0.0);
    s.choose_action(JUMP);
    s.choose_sound(tag);
    let mut cels = std::collections::HashSet::new();
    let mut heard = 0;
    for k in 0..100 {
        let now = 0.1 + f64::from(k) * 0.02;
        s.sound_tick(now);
        tick(&mut s, now);
        cels.insert(boxed(&s).1);
        heard += usize::from(s.audio.previewing());
    }
    assert!((45..=60).contains(&heard), "a second of it: {heard}");
    assert!(cels.len() > 8, "{}", cels.len());
    assert!(!s.audio.previewing() && s.preview_wake(3.0).is_none());
    // Stopped, nothing wants a tick; a sound doesn't start it again.
    s.toggle_action_play();
    assert_eq!(tick(&mut s, 3.0), (false, None));
    s.choose_sound(tag);
    s.sound_tick(3.1);
    assert_eq!(tick(&mut s, 3.1), (false, None));
    assert!(s.preview_wake(3.1).is_some());
    s.stop_sound_preview();
    s.sound_tick(3.2);
    assert_eq!((tick(&mut s, 3.2).1, s.preview_wake(3.2)), (None, None));
}

/// What a keystroke in a 3-D text costs with and without its action playing in the box
/// (`--nocapture`; meant for `--release`).
#[test]
fn cost_of_typing() {
    let Some((mut s, _)) = text_preview() else {
        return;
    };
    s.action.space = (292, 160);
    for looping in [false, true] {
        if looping {
            s.toggle_action_play();
        }
        s.over3d("T");
        tick(&mut s, 1.0);
        let (mut all, mut share, mut worst) = (0.0, 0.0, 0.0f64);
        let text = "he quick brown fox jumps over the lazy dogs";
        for (k, c) in text.chars().enumerate() {
            let now = 2.0 + k as f64 * 0.2;
            let t = std::time::Instant::now();
            s.type3d(&c.to_string());
            s.present();
            let before = t.elapsed().as_secs_f64();
            if looping {
                s.action_tick(now);
            }
            let total = t.elapsed().as_secs_f64();
            all += total;
            share += total - before;
            worst = worst.max(total);
        }
        let n = text.len() as f64 / 1000.0;
        eprintln!(
            "typing, looping {looping}: {:.1} ms a key (worst {:.1}), {:.1} of it the preview",
            all / n,
            worst * 1000.0,
            share / n
        );
    }
}
