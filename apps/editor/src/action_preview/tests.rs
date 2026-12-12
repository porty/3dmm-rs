//! The action preview without the GUI. All but [`wrapping`] need `MM_CONTENT_DIR` and are
//! skipped without it.

use mm_edit::{Editor, MouseSample, PathInput};

use super::*;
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
    assert!(!s.action_armed());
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
    s.replace_project(Project::new_movie().unwrap());
    tick(&mut s, 8.0);
    assert_eq!((s.action.actor, s.action.choice), (None, None));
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
    assert!(!s.action_armed(), "nothing chosen: the plain tool");
    s.choose_action(JUMP);
    s.record_with_action();
    assert!(s.action_armed());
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

    // Editing the text gives it another arid: the preview follows, and its actions apply.
    let arid = s.selected.unwrap();
    s.choose_action(1);
    tick(&mut s, 3.0);
    let font = s.text3d.font;
    s.text3d.editing = Some(arid);
    s.text3d.edit_font = font;
    s.text3d.edit_text = mm_gui::rune::TextEdit::new("Bye".to_string());
    s.apply_text3d(arid);
    tick(&mut s, 4.0);
    assert_ne!(s.selected, Some(arid));
    assert_eq!(s.action.actor.map(|a| a.arid), s.selected);
    assert_eq!(s.action.choice, None);
    s.choose_action(1);
    s.stop_action_at(1);
    s.apply_action();
    s.present();
    let a = s.selected_frame().unwrap();
    assert_eq!((a.action, a.cel), (1, 1), "{}", s.status);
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
