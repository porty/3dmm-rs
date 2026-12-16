//! Finishing with another actor, "Stop there" and the way back, as they are used in the
//! window. All need `MM_CONTENT_DIR` and are skipped without it.

use super::*;
use crate::preview_tests::{Rt, name_of, press, rect, tap};
use crate::scene_time::tests::{click, saved, settle, walk_for, window};
use crate::tool_tests::{at, down, drag, plane, setup, up};

/// A scene of 30 frames where the first actor walks until `stop` and another one, selected,
/// waits at frame 1. `(studio, [first, second], stop)`.
fn two() -> Option<(Studio, [i32; 2], i32)> {
    let (mut s, _, _, _, first) = setup()?;
    walk_for(&mut s, 2.0);
    let stop = s.frames().unwrap().1;
    for _ in stop..30 {
        s.extend_scene();
    }
    s.set_frame(1);
    let actor = s.catalog.templates.iter().find(|t| !t.prop).unwrap().tag;
    s.choose_template(actor);
    s.click_stage(330.0, 260.0);
    let second = s.selected.unwrap();
    assert_ne!(first, second);
    assert_eq!((s.frames(), s.cursor().frame), (Some((1, 30)), 1));
    s.present();
    s.finish = Default::default();
    Some((s, [first, second], stop))
}

fn target(arid: i32, frame: i32) -> Option<Target> {
    Some(Target {
        arid: Some(arid),
        frame,
    })
}

/// Holds the record tool from `t0` and drags, a report each `dt` seconds, until `until`
/// says so; returns the time then.
fn walk(s: &mut Studio, dt: f64, mut until: impl FnMut(&Studio, f64) -> bool) -> f64 {
    plane(s);
    s.set_tool(Tool::Record);
    let t0 = s.clock + 1.0;
    down(s, 272.0, 250.0, at(t0));
    for k in 1..2000 {
        let t = f64::from(k) * dt;
        let x = 120.0 - ((t * 120.0) as f32 % 240.0 - 120.0).abs();
        drag(s, 272.0 + x, 250.0, at(t0 + t));
        s.gesture_tick(t0 + t);
        if until(s, t) {
            return t0 + t;
        }
    }
    panic!("never");
}

/// The other actor's stop is what a recording finishes with at first; its choices are
/// those after the cursor, and they go with what they name.
#[test]
fn what_there_is_to_finish_with() {
    let Some((mut s, [first, second], stop)) = two() else {
        return;
    };
    let end = Target {
        arid: None,
        frame: 30,
    };
    assert_eq!(s.finish_options(), [target(first, stop).unwrap(), end]);
    assert_eq!(s.finish_target(), target(first, stop));
    assert_eq!(
        s.finish_name(s.finish_target()),
        format!("{} · {stop}", s.actor_name(first))
    );

    s.choose_finish(Some(end));
    assert_eq!(s.finish_target(), Some(end));
    // The scene's end is wherever it is.
    s.extend_scene();
    s.set_frame(1);
    assert_eq!(s.finish_target().unwrap().frame, 31);
    s.undo();
    s.set_frame(1);
    s.choose_finish(None);
    assert_eq!(s.finish_target(), None);

    // It was for that actor: not for the other, which has none to finish with.
    s.select_actor(first);
    assert_eq!(s.finish_options(), [end]);
    assert_eq!(s.finish_target(), None);
    s.select_actor(second);
    s.choose_finish(target(first, stop));

    // Past it there is only the scene's end; back before it, it is there again.
    s.set_frame(stop);
    assert_eq!((s.finish_options(), s.finish_target()), (vec![end], None));
    s.set_frame(2);
    assert_eq!(s.finish_target(), target(first, stop));

    // Without that actor there is nothing to finish with; undone, there is again.
    s.select_actor(first);
    s.delete_actor();
    s.present();
    s.select_actor(second);
    s.set_frame(2);
    assert_eq!(s.finish_target(), None);
    s.undo();
    s.present();
    s.select_actor(second);
    s.set_frame(2);
    assert_eq!(s.finish_target(), target(first, stop));

    // Another scene, and another movie.
    s.finish.stop_there = true;
    s.choose_finish(None);
    s.recorded_from(0, second, 1);
    s.new_movie();
    assert!(s.finish.choice.is_none() && s.finish.backs.is_empty() && !s.finish.stop_there);
}

/// It is a guide: the count is to that frame and past it, and the recording goes on.
#[test]
fn counting_to_it() {
    let Some((mut s, [first, _], stop)) = two() else {
        return;
    };
    let name = s.actor_name(first);
    let mut seen = Vec::new();
    let t = walk(&mut s, 1.0 / 30.0, |s, _| {
        let end = s.recording().unwrap().end;
        let (text, _) = s.countdown((1, 30), end);
        if seen.last() != Some(&text) {
            seen.push(text);
        }
        end == stop + 2
    });
    up(&mut s, at(t));
    let n = seen.len();
    assert_eq!(
        seen[n - 4..],
        [
            "1 frame left".to_string(),
            "At its stop".into(),
            format!("+1 past {name}’s stop"),
            format!("+2 past {name}’s stop"),
        ]
    );
    assert_eq!(s.cursor().frame, stop + 2);
}

/// "Stop there" ends the recording at that frame with the mouse still down, and what comes
/// out is that of a mouse let go there: the same movie, one step.
#[test]
fn stopping_there() {
    for chosen in [false, true] {
        let Some((mut a, [first, second], stop)) = two() else {
            return;
        };
        let (mut b, ..) = two().unwrap();
        if chosen {
            // (With an action of its own put on first.)
            for s in [&mut a, &mut b] {
                s.choose_action(1);
                s.record_with_action();
            }
        }
        let go = |s: &mut Studio, until: &mut dyn FnMut(&Studio) -> bool| {
            plane(s);
            if !chosen {
                s.set_tool(Tool::Record);
            }
            let t0 = s.clock + 1.0;
            down(s, 272.0, 250.0, at(t0));
            for k in 1..400 {
                let t = t0 + f64::from(k) / 30.0;
                drag(s, 272.0 + (k % 100) as f32, 250.0, at(t));
                s.gesture_tick(t);
                if until(s) {
                    return t;
                }
            }
            panic!("never");
        };
        // Let go at that frame.
        let t = go(&mut a, &mut |s| s.recording().unwrap().end == stop);
        up(&mut a, at(t));

        b.finish.stop_there = true;
        let steps = saved(&b).1;
        let t = go(&mut b, &mut |s| s.recording().is_none());
        assert_eq!(saved(&b).1, steps + 1);
        assert!(b.status.ends_with(&b.finish_text(Target {
            arid: Some(first),
            frame: stop
        })));
        let done = saved(&b);
        assert_eq!(b.cursor().frame, stop);
        // The hand is still on the mouse: nothing more happens, nor when it lets go.
        for k in 1..40 {
            drag(&mut b, 300.0 + k as f32, 260.0, at(t + f64::from(k) / 30.0));
            b.gesture_tick(t + f64::from(k) / 30.0);
        }
        up(&mut b, at(t + 2.0));
        assert!(saved(&b) == done);
        assert!(saved(&a) == saved(&b), "the same as let go there");
        b.present();
        let spans = b.rows().unwrap();
        assert_eq!(spans.tracks.actor(second).unwrap().stops, [stop]);
        b.undo();
        assert_eq!(saved(&b).1, steps);
    }
}

/// A slow computer's reports are further apart than a frame: it still stops at that frame,
/// also if the mouse is let go before the next picture.
#[test]
fn stopping_there_late() {
    let Some((mut s, _, stop)) = two() else {
        return;
    };
    s.finish.stop_there = true;
    walk(&mut s, 0.47, |s, _| s.recording().is_none());
    assert_eq!((s.cursor().frame, s.frames()), (stop, Some((1, 30))));

    let (mut s, ..) = two().unwrap();
    s.finish.stop_there = true;
    plane(&mut s);
    s.set_tool(Tool::Record);
    let t0 = s.clock + 1.0;
    down(&mut s, 272.0, 250.0, at(t0));
    for k in 1..180 {
        drag(
            &mut s,
            272.0 + 8.0 * (k % 12) as f32,
            250.0,
            at(t0 + 0.1 * f64::from(k)),
        );
    }
    up(&mut s, at(t0 + 18.0));
    assert_eq!((s.cursor().frame, s.frames()), (stop, Some((1, 30))));

    // Without it nothing stops.
    let (mut s, ..) = two().unwrap();
    s.choose_finish(None);
    s.finish.stop_there = true;
    let t = walk(&mut s, 1.0 / 30.0, |_, t| t > 7.0);
    up(&mut s, at(t));
    assert!(s.cursor().frame > 30);
}

fn pick(rt: &mut Rt, i: usize) {
    click(rt, "finish-pick");
    click(rt, &format!("finish-item-{i}"));
}

/// In the window: the chooser, the line and its flag at the frame, what is said while
/// recording, and the way back.
#[test]
fn in_the_window() {
    for size in [(1440.0, 900.0), (900.0, 600.0)] {
        let Some((s, [first, second], stop)) = two() else {
            return;
        };
        let name = s.actor_name(first);
        let mut rt = window(s, size);
        let line = |rt: &Rt| rt.presented("finish-line").map(|r| r.0[0] + 1.0);
        let place = |rt: &Rt, f: i32| rect(rt, "lanes")[0] + rt.state.scale.get().line(f);
        assert!((line(&rt).unwrap() - place(&rt, stop)).abs() < 0.6);
        assert_eq!(
            name_of(&rt, "finish-note"),
            format!("{name} stops at {stop}")
        );
        assert_eq!(
            name_of(&rt, "finish-pick"),
            format!("Finish with: {name} · {stop}")
        );
        pick(&mut rt, 1);
        assert!((line(&rt).unwrap() - place(&rt, 30)).abs() < 0.6);
        pick(&mut rt, 2);
        assert!(line(&rt).is_none() && rt.presented("finish-note").is_none());
        pick(&mut rt, 0);
        assert!(rt.state.menu.is_none() && line(&rt).is_some());

        // Record, with the panel's button.
        assert!(name_of(&rt, "action-record").starts_with("Record "));
        click(&mut rt, "action-record");
        assert!(rt.state.action_armed());
        rt.update(|s, _| {
            s.finish.stop_there = false;
            plane(s);
            let t0 = s.clock + 1.0;
            down(s, 272.0, 250.0, at(t0));
            for k in 1..=30 {
                let t = t0 + f64::from(k) / 30.0;
                drag(s, 272.0 + 3.0 * k as f32, 250.0, at(t));
                s.gesture_tick(t);
            }
            s.present();
        });
        settle(&mut rt);
        let end = rt.state.recording().unwrap().end;
        let left = format!("{} frames left", stop - end);
        for key in ["panel-left", "frames-left", "walk-note"] {
            assert_eq!(name_of(&rt, key), left, "{key} at {size:?}");
        }
        let over = rect(&rt, "recording-panel");
        let body = rect(&rt, "inspector-body");
        assert!((over[3] - body[3]).abs() < 1.0 && (over[2] - body[2]).abs() < 1.5);
        // Who is finished with has its name and frame over it.
        let tag = format!("{name} · {stop}");
        assert!(rt.state.tags.iter().any(|t| t.name == tag && !t.selected));
        rt.update(|s, _| {
            let t = s.clock;
            up(s, at(t));
            s.set_tool(Tool::Select);
            s.present();
        });
        settle(&mut rt);
        assert!(rt.presented("recording-panel").is_none());
        let f = rt.state.cursor().frame;
        assert!(f > 1);

        // Back to where it began, with one press; not offered there.
        assert_eq!(name_of(&rt, "back-to-start"), "Back to 1");
        click(&mut rt, "back-to-start");
        assert_eq!(rt.state.cursor().frame, 1);
        settle(&mut rt);
        assert!(rt.presented("back-to-start").is_none());
        rt.update(|s, _| s.set_frame(4));
        press(&mut rt, Key::Text("b".into()));
        assert_eq!(rt.state.cursor().frame, 1);
        // An undone recording has no start.
        rt.update(|s, _| {
            s.set_frame(4);
            s.undo();
        });
        settle(&mut rt);
        assert!(rt.presented("back-to-start").is_none());
        assert_eq!(rt.state.selected, Some(second));
    }
}

/// The switch, and that it is off at first.
#[test]
fn the_switch() {
    let Some((s, ..)) = two() else { return };
    let mut rt = window(s, (900.0, 600.0));
    assert!(!rt.state.finish.stop_there);
    let r = rect(&rt, "finish-stop");
    tap(&mut rt, r);
    assert!(rt.state.finish.stop_there);
    let e = rt.elements();
    let e = e.iter().find(|e| e.key.as_deref() == Some("finish-stop"));
    assert_eq!(e.unwrap().role, "switch");
}

/// Let go by hand at the very frame to finish with: nothing stopped by itself, and the
/// status line doesn't say so.
#[test]
fn let_go_at_the_stop_by_hand() {
    let Some((mut s, _, stop)) = two() else {
        return;
    };
    // (The switch goes on once the mouse is there, so that only the release sees it.)
    let t = walk(&mut s, 1.0 / 30.0, |s, _| {
        s.recording().unwrap().end == stop
    });
    s.finish.stop_there = true;
    let text = s.finish_text(s.finish_target().unwrap());
    up(&mut s, at(t));
    assert_eq!(s.cursor().frame, stop);
    assert!(!s.status.contains(&text), "{}", s.status);
}

/// Where the last recording began is known as long as it is in the movie: through other
/// changes and their undoing, and in its scene wherever that goes.
#[test]
fn the_way_back_lasts() {
    let Some((mut s, _, _)) = two() else { return };
    let start = |s: &mut Studio| {
        let (scene, last) = (s.cursor().scene, s.frames().unwrap().1);
        s.set_frame(last);
        let f = s.back_to();
        assert_eq!(s.cursor().scene, scene);
        f
    };
    s.set_frame(3);
    walk_for(&mut s, 1.0);
    s.present();
    assert_eq!(start(&mut s), Some(3));
    // A later step, undone.
    s.extend_scene();
    assert_eq!(start(&mut s), Some(3));
    s.undo();
    assert_eq!(start(&mut s), Some(3));
    // Undone itself, the one before it is the last; redone, it is back.
    s.undo();
    assert_eq!(
        start(&mut s),
        None,
        "(that one began at 1, and was another actor's)"
    );
    s.redo();
    assert_eq!(start(&mut s), Some(3));
    // Another scene before it, after it, and away for a while.
    let bg = s.catalog.backgrounds[0].tag;
    s.add_scene(bg, 0);
    assert_eq!((s.cursor().scene, start(&mut s)), (Some(1), None));
    s.run_cmd(Cmd::MoveScene(1, -1));
    assert_eq!((s.cursor().scene, start(&mut s)), (Some(0), None));
    s.goto_scene(1);
    assert_eq!(start(&mut s), Some(3));
    s.run_cmd(Cmd::MoveScene(1, -1));
    assert_eq!((s.cursor().scene, start(&mut s)), (Some(0), Some(3)));
    s.run_cmd(Cmd::DeleteScene(0));
    assert_eq!(start(&mut s), None);
    s.undo();
    s.goto_scene(0);
    assert_eq!(start(&mut s), Some(3));
    // Without its actor there is no such recording.
    s.set_frame(1);
    let arid = s.scene_arids()[1];
    s.select_actor(arid);
    s.delete_actor();
    assert_eq!(start(&mut s), None);
}

/// The choice is the scene's and the actor's, whatever number the scene gets.
#[test]
fn the_choice_moves_with_its_scene() {
    let Some((mut s, [_, second], _)) = two() else {
        return;
    };
    s.choose_finish(None);
    let bg = s.catalog.backgrounds[0].tag;
    s.add_scene(bg, 0);
    s.run_cmd(Cmd::MoveScene(0, 1));
    s.goto_scene(1);
    s.select_actor(second);
    s.set_frame(1);
    s.present();
    assert!(s.finish_options().len() > 1);
    assert_eq!(s.finish_target(), None);
    s.undo();
    s.goto_scene(0);
    s.select_actor(second);
    s.set_frame(1);
    s.present();
    assert!(s.finish_options().len() > 1);
    assert_eq!(s.finish_target(), None);
}

/// A chosen actor's stop is followed when it moves; when it has gone there is nothing to
/// finish with, and that is said: never another actor's stop.
#[test]
fn a_chosen_stop_is_followed() {
    let Some((mut s, [first, second], _)) = two() else {
        return;
    };
    // A third one, that stops much sooner.
    let actor = s.catalog.templates.iter().find(|t| !t.prop).unwrap().tag;
    s.choose_template(actor);
    s.click_stage(200.0, 260.0);
    let third = s.selected.unwrap();
    walk_for(&mut s, 0.7);
    let walk_first = |s: &mut Studio, seconds: f64| {
        s.select_actor(first);
        s.set_frame(1);
        walk_for(s, seconds);
        let end = s.cursor().frame;
        s.select_actor(second);
        s.set_frame(1);
        s.present();
        end
    };
    let a = walk_first(&mut s, 2.0);
    assert_eq!(s.finish_target().unwrap().arid, Some(third), "the soonest");
    s.choose_finish(target(first, a));
    s.finish.stop_there = true;
    for seconds in [3.0, 1.5, 3.5] {
        let b = walk_first(&mut s, seconds);
        assert_ne!(a, b);
        assert_eq!(s.finish_target(), target(first, b));
    }
    // Past it, and back.
    let b = s.finish_target().unwrap().frame;
    s.set_frame(b);
    s.present();
    assert_eq!(s.finish_target(), None);
    s.set_frame(1);
    s.present();
    assert_eq!(s.finish_target(), target(first, b));
    assert!(!s.status.contains("Finish with is None"), "{}", s.status);

    s.select_actor(first);
    s.delete_actor();
    s.select_actor(second);
    s.set_frame(1);
    s.present();
    assert_eq!(s.finish_target(), None);
    assert!(s.status.contains("Finish with is None"), "{}", s.status);
    s.undo();
    s.select_actor(second);
    s.set_frame(1);
    s.present();
    assert_eq!(s.finish_target(), target(first, b));
}

/// Many stops scroll in a menu that stays in the window; the scene's end and None show.
#[test]
fn many_stops() {
    let Some((mut s, [_, second], _)) = two() else {
        return;
    };
    let actor = s.catalog.templates.iter().find(|t| !t.prop).unwrap().tag;
    for i in 0..24 {
        s.set_frame(1);
        s.choose_template(actor);
        s.click_stage(60.0 + 18.0 * i as f32, 255.0);
        walk_for(&mut s, 0.6 + 0.1 * f64::from(i));
    }
    s.select_actor(second);
    s.set_frame(1);
    s.present();
    let n = s.finish_options().len();
    assert!(n > 10, "{n}");
    let mut s = Some(s);
    for size in [(1440.0, 900.0), (900.0, 600.0), (1100.0, 520.0)] {
        let mut rt = window(s.take().unwrap(), size);
        click(&mut rt, "finish-pick");
        let within = |rt: &Rt, key: &str| {
            let [x, y, w, h] = rect(rt, key);
            assert!(
                x >= 0.0 && y >= 0.0 && x + w <= size.0 && y + h <= size.1,
                "{key} at {:?} in {size:?}",
                [x, y, w, h]
            );
        };
        within(&rt, "finish-list");
        within(&rt, "finish-item-0");
        within(&rt, &format!("finish-item-{}", n - 1));
        within(&rt, &format!("finish-item-{n}"));
        click(&mut rt, &format!("finish-item-{n}"));
        assert_eq!((rt.state.menu, rt.state.finish_target()), (None, None));
        click(&mut rt, "finish-pick");
        click(&mut rt, &format!("finish-item-{}", n - 1));
        assert_eq!(rt.state.finish_target().unwrap().arid, None);
        s = Some(std::mem::replace(
            &mut rt.state,
            Studio::new(None, String::new()),
        ));
    }
}
