//! Trim, the camera button and marks, and the live counter. All but the first need
//! `MM_CONTENT_DIR` and are skipped without it.

use super::*;
use crate::preview_tests::{Rt, name_of, press, rect, tap, window_of};
use crate::tool_tests::{at, down, drag, env_of, plane, same_file, setup, up, wave};

#[test]
fn how_far_the_end_is() {
    assert_eq!(left_text((1, 13), 1), "12 frames left");
    assert_eq!(left_text((1, 13), 12), "1 frame left");
    assert_eq!(left_text((1, 13), 13), "Last frame");
    assert_eq!(left_text((1, 13), 16), "+3 past the end");
    assert_eq!(
        left_text((i32::MIN, i32::MAX), i32::MIN),
        "4294967295 frames left"
    );
    let pace = |end| Pace::of((1, 13), end);
    assert_eq!(
        (pace(9), pace(10), pace(13)),
        (Pace::Calm, Pace::Near, Pace::Near)
    );
    assert_eq!(pace(14), Pace::Past);
    // A new scene has no end to keep to.
    assert_eq!(left_text((4, 4), 4), "Now 1 frame");
    assert_eq!(left_text((4, 4), 15), "Now 12 frames");
    assert_eq!(Pace::of((4, 4), 15), Pace::Calm);
    assert_eq!(
        (length_shown((4, 4), 15), length_shown((1, 13), 15)),
        (12, 13)
    );
    // Room past the end, the same until a walk comes near it, then more at once.
    let room = |end| lanes_room(1, 121, end);
    assert_eq!((room(1), room(121), room(135)), (136, 136, 136));
    assert!(room(136) > 160 && room(136) == room(150));
    assert_eq!(lanes_room(-5, -5, -5), 7);
    assert_eq!(lanes_room(0, i32::MAX, i32::MAX), i32::MAX);
    let mut steps: Vec<i32> = (121..1000).map(room).collect();
    steps.dedup();
    assert!(steps.len() < 14, "{steps:?}");
}

/// What the movie saves as, and where it is in its history.
pub(crate) fn saved(s: &Studio) -> (Vec<u8>, usize) {
    (
        s.project.save_bytes(s.lib.as_deref()).unwrap().0,
        s.project.editor.undo_count(),
    )
}

/// A scene of 21 frames: an actor walking, a second one entering at frame 15, a sound and
/// a story box at 12, and camera 3 from frame 10. The cursor is on frame 1.
pub(crate) fn busy() -> Option<(Studio, &'static Library, [i32; 2])> {
    let (mut s, _, lib, _, first) = setup()?;
    walk_for(&mut s, 3.0);
    let (_, last) = s.frames().unwrap();
    s.trim_end(21);
    assert!(last > 10);
    assert_eq!(s.frames(), Some((1, 21)));
    let actor = s.catalog.templates.iter().find(|t| !t.prop).unwrap().tag;
    s.set_frame(15);
    s.choose_template(actor);
    s.click_stage(330.0, 260.0);
    let late = s.selected.unwrap();
    assert_ne!(late, first);
    s.set_frame(12);
    let t = s.import_sound("a.wav", wave()).unwrap();
    s.choose_sound(t);
    s.add_sound();
    s.set_frame(12);
    s.add_text_box([40, 30, 240, 130], true).unwrap();
    s.text_edit.insert("Hi");
    s.end_text_edit();
    s.set_frame(10);
    s.set_camera(2);
    s.set_frame(1);
    s.present();
    s.status.clear();
    Some((s, lib, [first, late]))
}

/// Records the selected actor for `seconds`, walking to and fro.
pub(crate) fn walk_for(s: &mut Studio, seconds: f64) {
    let t = record(s, seconds);
    up(s, at(t));
    s.set_tool(Tool::Select);
}

/// The same, still held at the end; returns the time it is then.
pub(crate) fn record(s: &mut Studio, seconds: f64) -> f64 {
    plane(s);
    s.set_tool(Tool::Record);
    let t0 = s.clock + 1.0;
    down(s, 272.0, 250.0, at(t0));
    let n = (seconds * 30.0) as i32;
    for k in 1..=n {
        let t = t0 + f64::from(k) / 30.0;
        // To the right and back.
        let x = 120 - (k * 4 % 240 - 120).abs();
        drag(s, 272.0 + x as f32, 250.0, at(t));
        s.gesture_tick(t);
    }
    t0 + seconds
}

/// "End scene here" keeps the frame it is at as the last; what comes after goes, in one
/// step that undo takes back whole.
#[test]
fn the_scene_ends_here() {
    let Some((mut s, lib, [first, late])) = busy() else {
        return;
    };
    s.set_frame(16);
    s.set_camera(0);
    s.set_frame(1);
    let before = saved(&s);
    let mut ed = s.project.editor.clone();
    ed.run(&mut ActorCommand::new(env_of(&s), 0, 11, ActorOp::Chop))
        .unwrap();

    s.select_actor(late);
    s.set_frame(11);
    s.selected = Some(late);
    assert!(s.run_cmd(Cmd::EndHere));
    assert_eq!(s.frames(), Some((1, 11)));
    assert_eq!(s.cursor().frame, 11);
    assert_eq!(s.scene_arids(), [first], "the other only came later");
    assert_eq!(s.selected, None);
    assert_eq!(s.box_count(), Some(0));
    assert_eq!(s.camera_changes_now(), [(10, 2)]);
    assert_eq!(s.status, "The scene ends at frame 11 (10 frames cut)");
    assert_eq!(saved(&s).1, before.1 + 1);
    assert_eq!(s.project.editor.undo_label(), Some("Trim Scene End"));
    same_file(&s, ed, lib);

    // At the last frame there is nothing to cut.
    let now = saved(&s);
    assert!(!s.trim_end(11));
    assert!(s.run_cmd(Cmd::EndHere));
    assert!(saved(&s) == now);

    s.undo();
    assert!(saved(&s) == before, "everything is back");
    assert_eq!(s.camera_changes_now(), [(10, 2), (16, 0)]);
    assert_eq!(s.frames(), Some((1, 21)));
    s.redo();
    assert!(saved(&s) == now);
}

/// "Start scene here": this frame is the first, and everything is on it as it was.
#[test]
fn the_scene_starts_here() {
    let Some((mut s, lib, arids)) = busy() else {
        return;
    };
    let before = saved(&s);
    assert!(!s.trim_start(1), "the first frame already");
    assert!(saved(&s) == before);
    let mut ed = s.project.editor.clone();
    ed.run(&mut ActorCommand::new(env_of(&s), 0, 11, ActorOp::ChopBack))
        .unwrap();
    s.set_frame(11);
    s.present();
    let places = |s: &Studio| {
        let a = &s.shown.as_ref().unwrap().state.actors;
        a.iter()
            .map(|a| a.root.translation_part())
            .collect::<Vec<_>>()
    };
    let there = places(&s);
    assert!(!there.is_empty());
    assert!(s.run_cmd(Cmd::StartHere));
    s.present();
    let (first, last) = s.frames().unwrap();
    assert_eq!((last - first, s.cursor().frame), (10, first));
    assert_eq!(places(&s), there);
    assert_eq!(s.scene_arids(), arids);
    // The view it had there is what it starts with, not a change.
    assert_eq!(s.camera_changes_now(), []);
    assert_eq!(s.shown.as_ref().unwrap().state.camera, 2);
    assert_eq!(s.position_text(), "Frame 1/11 · Scene 1/1");
    same_file(&s, ed, lib);

    // Numbers are counted from that first frame, whatever the file calls it.
    s.set_frame(first + 4);
    s.trim_end(s.cursor().frame);
    assert_eq!(s.status, "The scene ends at frame 5 (6 frames cut)");
    assert_eq!(s.position_text(), "Frame 5/5 · Scene 1/1");
    s.undo();
    s.undo();
    assert!(saved(&s) == before);
}

/// Trimming while the movie plays, with typing not committed yet, and with a walk of
/// points begun.
#[test]
fn trimming_in_the_middle_of_things() {
    let Some((mut s, _, [first, _])) = busy() else {
        return;
    };
    s.toggle_play();
    assert!(s.playing);
    assert!(s.trim_end(18));
    assert!(!s.playing);

    // Typing is a step of its own before it.
    s.set_frame(12);
    s.begin_text_edit(0);
    s.text_edit.insert(" there");
    assert!(s.typing_pending());
    let n = s.project.editor.undo_count();
    assert!(s.trim_end(16));
    assert_eq!(s.project.editor.undo_count(), n + 2);
    s.undo();
    assert_eq!(s.frames(), Some((1, 18)));
    s.refresh_preview();
    assert!(s.text_file(0).unwrap().text.text.contains("there"));

    // The box selected goes with the frames it is on.
    s.set_frame(12);
    s.select_text(0);
    assert!(s.trim_end(11));
    assert_eq!((s.selected_text, s.editing), (None, None));
    assert_eq!(s.cursor().frame, 11, "the cursor is on the last frame");
    s.undo();

    s.select_actor(first);
    // Points clicked from a frame that goes are dropped.
    s.set_tool(Tool::Points);
    s.set_frame(8);
    plane(&mut s);
    down(&mut s, 300.0, 250.0, at(1.0));
    up(&mut s, at(1.1));
    assert!(s.points.is_some());
    assert!(s.trim_end(5));
    assert!(s.points.is_none());
    assert_eq!(s.frames(), Some((1, 5)));
}

/// A 3-D text being typed: the typing is a step, the trim another.
#[test]
fn trimming_while_a_text_actor_is_typed() {
    let Some((mut s, ..)) = setup() else { return };
    s.trim_end(9);
    s.text3d.text = mm_gui::rune::TextEdit::new("Hi".to_string());
    s.choose_text3d();
    s.click_stage(320.0, 250.0);
    let n = s.project.editor.undo_count();
    s.type3d(" you");
    assert!(s.project.editor.step_is_open());
    assert!(s.trim_end(4));
    assert!(!s.project.editor.step_is_open());
    assert_eq!(s.project.editor.undo_count(), n + 2);
    s.undo();
    s.present();
    assert_eq!(s.frames(), Some((1, 9)));
    assert_eq!(s.picture3d().0, "Hi you");
}

/// Choosing a view changes it from this frame to the next change, in one step; taking a
/// change away lets the view before it go on.
#[test]
fn camera_changes_come_and_go() {
    let Some((mut s, _, _, _, arid)) = setup() else {
        return;
    };
    s.trim_end(20);
    let start = saved(&s);
    assert_eq!(s.camera_changes_now(), [], "its first view is no change");
    s.select_actor(arid);
    s.present();
    let root = s.selected_frame().unwrap().root;
    s.set_frame(5);
    s.set_camera(0);
    assert_eq!(s.status, "Camera 1 from frame 5");
    assert_eq!(saved(&s).1, start.1 + 1);
    s.present();
    assert_eq!(s.shown.as_ref().unwrap().state.camera, 0);
    assert_eq!(s.selected_frame().unwrap().root, root, "the actor stays");
    s.set_frame(12);
    s.set_camera(3);
    assert_eq!(s.camera_changes_now(), [(5, 0), (12, 3)]);

    // The view there is now is no step.
    let two = saved(&s);
    s.set_camera(3);
    assert_eq!(s.status, "Camera 4 is the view here already");
    assert!(saved(&s) == two);

    // The first goes: view 2 (the scene's own) up to the second.
    s.set_frame(9);
    assert!(s.run_cmd(Cmd::RemoveCamera(5)));
    assert_eq!(s.camera_changes_now(), [(12, 3)]);
    assert_eq!(s.cursor().frame, 9, "the cursor stays");
    assert_eq!(s.camera_here(), 1);
    assert_eq!(
        s.status,
        "Camera change at frame 5 removed: camera 2 goes on"
    );
    let one = saved(&s);
    assert!(!s.remove_camera(5), "gone already");
    assert!(saved(&s) == one);
    s.undo();
    assert!(saved(&s) == two);

    // With the same view before and after it, the one after is no change any more.
    s.set_frame(16);
    s.set_camera(0);
    s.refresh_preview();
    assert!(s.remove_camera(12));
    assert_eq!(s.camera_changes_now(), [(5, 0)]);
    s.undo();
    assert_eq!(s.camera_changes_now(), [(5, 0), (12, 3), (16, 0)]);
    for _ in 0..3 {
        s.undo();
    }
    assert!(saved(&s) == start);
}

impl Studio {
    fn camera_changes_now(&mut self) -> Vec<(i32, i32)> {
        self.refresh_preview();
        self.camera_changes()
    }
}

/// While recording, the counters, the lanes and the status follow it; the document
/// doesn't change until the release, and the cursor then is on the last frame recorded.
#[test]
fn the_counter_follows_a_recording() {
    let Some((mut s, _, _, _, arid)) = setup() else {
        return;
    };
    s.trim_end(13);
    s.set_frame(3);
    let before = (saved(&s), s.project.generation, s.cursor(), s.modified());
    assert_eq!(s.position_text(), "Frame 3/13 · Scene 1/1");
    let t = record(&mut s, 1.0);
    let w = s.recording().unwrap();
    assert_eq!((w.arid, w.from), (arid, 3));
    assert!((5..13).contains(&w.end), "{w:?}");
    assert_eq!(s.frame_shown(), w.end);
    assert_eq!(s.position_text(), format!("Frame {}/13", w.end));
    assert!(s.status.contains(&format!(
        "frames 3–{}, {}; release",
        w.end,
        left_text((1, 13), w.end)
    )));
    // Resting the mouse goes on, past the end.
    for k in 1..=10 {
        s.gesture_tick(t + f64::from(k) * crate::tools::FRAME_S);
    }
    let w = s.recording().unwrap();
    assert!(w.end > 13, "{w:?}");
    assert!(s.status.contains(&format!("+{} past the end", w.end - 13)));
    let now = (saved(&s), s.project.generation, s.cursor(), s.modified());
    assert!(now == before, "nothing is in the movie yet");
    up(&mut s, at(t + 10.0 * crate::tools::FRAME_S));
    assert_eq!(s.recording(), None);
    let last = s.frames().unwrap().1;
    assert!(last >= w.end);
    assert_eq!(s.cursor().frame, last);
    assert_eq!(saved(&s).1, before.0.1 + 1);
    // Given up, the counter is the cursor's again.
    s.set_frame(2);
    record(&mut s, 0.5);
    assert!(s.frame_shown() > 2);
    s.cancel_gesture();
    assert_eq!(s.frame_shown(), 2);
}

/// Re-recording counts the same way; cycling the cels at rest stays at its frame.
#[test]
fn rejoining_and_cycling_count_too() {
    let Some((mut s, ..)) = setup() else { return };
    walk_for(&mut s, 3.0);
    let last = s.frames().unwrap().1;
    for shift in [true, false] {
        s.set_tool(Tool::Record);
        s.set_frame(2);
        plane(&mut s);
        let key = |t: f64| {
            let mut i = at(t);
            (i.mods.command, i.mods.shift) = (true, shift);
            i
        };
        let t0 = s.clock + 1.0;
        down(&mut s, 300.0, 250.0, key(t0));
        for k in 1..=8 {
            let t = t0 + f64::from(k) * crate::tools::FRAME_S;
            if shift {
                drag(&mut s, 300.0 + k as f32 * 20.0, 250.0, key(t));
            }
            s.gesture_tick(t);
        }
        let w = s.recording().unwrap();
        if shift {
            assert!(w.end > 4 && w.end <= last, "{w:?} of {last}");
        } else {
            // The cels go by at the same frame.
            assert_eq!(w.end, 2);
        }
        assert_eq!(s.position_text(), format!("Frame {}/{last}", w.end));
        s.cancel_gesture();
    }
}

/// The walk through clicked points has its end worked out, and ends there.
#[test]
fn points_say_where_they_end() {
    let Some((mut s, ..)) = setup() else { return };
    s.trim_end(5);
    s.set_tool(Tool::Points);
    plane(&mut s);
    let before = saved(&s);
    for (k, x) in [(0, 330.0), (1, 400.0)] {
        down(&mut s, x, 255.0, at(f64::from(k)));
        up(&mut s, at(f64::from(k) + 0.1));
    }
    let two = s.walk().unwrap();
    assert_eq!((two.from, s.frame_shown()), (1, 1));
    s.hold_point();
    let end = s.walk().unwrap().end;
    assert_eq!(end, two.end + 6, "a second's stand");
    assert!(saved(&s) == before);
    assert!(s.finish_points());
    assert_eq!(s.cursor().frame, end);
}

// ---- in the window ----

pub(crate) fn window(s: Studio, size: (f32, f32)) -> Rt {
    let mut rt = window_of(s, size);
    rt.poll = mm_gui::spec::<Studio>().poll;
    settle(&mut rt);
    rt
}

pub(crate) fn settle(rt: &mut Rt) {
    for _ in 0..25 {
        rt.frame(0.02);
    }
}

pub(crate) fn click(rt: &mut Rt, key: &str) {
    let r = rect(rt, key);
    tap(rt, r);
    settle(rt);
}

/// Presses the end's handle and moves it by `dx`.
pub(crate) fn pull(rt: &mut Rt, dx: f32) {
    let [x, y, w, h] = rect(rt, "end-handle");
    let (x, y) = (x + w / 2.0, y + h - 4.0);
    rt.pointer_move(x, y);
    rt.frame(0.02);
    rt.pointer_down(x, y);
    for k in 1..=8 {
        rt.pointer_move(x + dx * k as f32 / 8.0, y);
        rt.frame(0.02);
    }
}

pub(crate) fn let_go(rt: &mut Rt) {
    let [x, y, w, h] = rect(rt, "end-handle");
    rt.pointer_up(x + w / 2.0, y + h - 4.0);
    settle(rt);
}

/// The scene's end drags: left to cut, right to add, shown as it goes, done once on the
/// release; Escape gives it up.
#[test]
fn dragging_the_end() {
    let Some((s, ..)) = busy() else { return };
    let before = saved(&s);
    let mut rt = window(s, (1400.0, 860.0));
    let lanes = rect(&rt, "lanes");
    let pitch = {
        let a = rect(&rt, "cam-mark-10")[0];
        (a - lanes[0]) / 9.0
    };
    pull(&mut rt, -pitch * 8.0);
    let d = rt.state.end_drag.unwrap();
    assert_eq!((d.last, d.to), (21, 13));
    assert!(rt.presented("end-cut").is_some());
    assert_eq!(name_of(&rt, "walk-note"), "Ends at frame 13 · 8 frames cut");
    assert!(saved(&rt.state) == before, "only shown");
    let_go(&mut rt);
    assert_eq!(rt.state.frames(), Some((1, 13)));
    assert_eq!(saved(&rt.state).1, before.1 + 1);
    assert_eq!(rt.state.cursor().frame, 1);
    assert!(rt.presented("end-cut").is_none());

    pull(&mut rt, 60.0);
    let to = rt.state.end_drag.unwrap().to;
    assert!(to > 13);
    let_go(&mut rt);
    assert_eq!(rt.state.frames(), Some((1, to)));
    assert_eq!(saved(&rt.state).1, before.1 + 2);
    rt.update(|s, _| {
        s.undo();
        s.undo();
    });
    settle(&mut rt);
    assert!(saved(&rt.state) == before);

    pull(&mut rt, -100.0);
    press(&mut rt, Key::Escape);
    assert_eq!(rt.state.end_drag, None);
    let_go(&mut rt);
    assert!(saved(&rt.state) == before, "given up");
    assert_eq!(rt.state.frames(), Some((1, 21)));

    // Undone while it is held: the release does nothing.
    rt.update(|s, _| {
        s.trim_end(19);
    });
    settle(&mut rt);
    pull(&mut rt, -100.0);
    rt.update(|s, _| s.undo());
    let_go(&mut rt);
    assert!(saved(&rt.state) == before);

    // As far left as it goes, one frame is left.
    pull(&mut rt, -2000.0);
    let_go(&mut rt);
    assert_eq!(rt.state.frames(), Some((1, 1)));
}

/// The camera button, its views and the marks, with an actor selected, at both window
/// sizes; and Trim's menu, which says why it can't.
#[test]
fn the_buttons_by_the_timeline() {
    for size in [(1400.0, 860.0), (900.0, 600.0)] {
        let Some((s, _, [first, _])) = busy() else {
            return;
        };
        let mut rt = window(s, size);
        rt.update(|s, _| {
            s.select_actor(first);
            s.set_frame(5);
        });
        settle(&mut rt);
        let n = rt.state.project.editor.undo_count();
        assert_eq!(name_of(&rt, "camera"), "Camera view: Camera 2");
        click(&mut rt, "camera");
        assert_eq!(rt.state.menu, Some(Menu::Cameras));
        let [x, y, w, h] = rect(&rt, "camera-view-0");
        assert!(x >= 0.0 && y >= 0.0 && x + w <= size.0 && y + h <= size.1);
        click(&mut rt, "camera-view-0");
        assert_eq!(rt.state.menu, None);
        assert_eq!(rt.state.project.editor.undo_count(), n + 1);
        assert_eq!(rt.state.selected, Some(first), "still selected");
        assert_eq!(name_of(&rt, "camera"), "Camera view: Camera 1");
        assert_eq!(name_of(&rt, "cam-mark-5"), "Camera 1 from frame 5");

        // A click on a mark goes there; a right-click has its menu.
        click(&mut rt, "cam-mark-10");
        assert_eq!(rt.state.cursor().frame, 10);
        let [x, y, w, h] = rect(&rt, "cam-mark-5");
        let (x, y) = (x + w / 2.0, y + h / 2.0);
        rt.pointer_move(x, y);
        rt.frame(0.02);
        rt.secondary_down(x, y);
        rt.secondary_up(x, y);
        settle(&mut rt);
        assert_eq!(rt.state.menu, Some(Menu::CameraMark(5)));
        click(&mut rt, "camera-remove");
        assert!(rt.presented("cam-mark-5").is_none());
        assert_eq!(rt.state.camera_changes(), [(10, 2)]);
        assert_eq!(rt.state.cursor().frame, 10);

        // Trim, at the last frame: no end to cut, but a start.
        rt.update(|s, _| s.set_frame(21));
        settle(&mut rt);
        let n = rt.state.project.editor.undo_count();
        click(&mut rt, "trim-menu");
        click(&mut rt, "trim-end");
        assert_eq!(rt.state.project.editor.undo_count(), n);
        assert_eq!(rt.state.frames(), Some((1, 21)));
        rt.update(|s, _| {
            s.menu = None;
            s.set_frame(15);
        });
        settle(&mut rt);
        click(&mut rt, "trim-menu");
        click(&mut rt, "trim-end");
        assert_eq!(rt.state.frames(), Some((1, 15)));
        assert_eq!(rt.state.project.editor.undo_count(), n + 1);
    }
}

/// Recording in the window: the red lane grows with it and the others stay, and the
/// transport says how many frames are left.
#[test]
fn a_recording_in_the_lanes() {
    let Some((s, _, [first, late])) = busy() else {
        return;
    };
    let mut rt = window(s, (900.0, 600.0));
    let before = saved(&rt.state);
    let key = format!("lane-{late}-bar");
    let other = rect(&rt, &key);
    rt.update(|s, _| {
        s.select_actor(first);
        record(s, 1.0);
    });
    settle(&mut rt);
    let early = rect(&rt, "walk-bar");
    assert!(name_of(&rt, "frames-left").ends_with("frames left"));
    rt.update(|s, _| s.gesture_tick(s.clock + 1.0));
    settle(&mut rt);
    let later = rect(&rt, "walk-bar");
    assert!(later[0] == early[0] && later[2] > early[2], "it grows");
    assert_eq!(rect(&rt, &key), other);
    // The playhead is on its last frame.
    let (line, right) = (middle(&rt, "playhead"), later[0] + later[2]);
    let pitch = rt.state.scale.get().pitch();
    assert!((right - line - pitch / 2.0).abs() < 1.6, "{line} {right}");
    assert_eq!(name_of(&rt, "frames-left"), name_of(&rt, "walk-note"));
    assert!(saved(&rt.state) == before);
}

/// A background with one view: the button says why it can't.
#[test]
fn one_view_is_no_choice() {
    let Some((mut s, ..)) = setup() else { return };
    let one = s
        .catalog
        .backgrounds
        .iter()
        .map(|b| b.tag)
        .find(|b| s.catalog.cameras_of(b).len() == 1);
    let Some(bg) = one else { return };
    s.add_scene(bg, 0);
    let mut rt = window(s, (1400.0, 860.0));
    click(&mut rt, "camera");
    assert_eq!(rt.state.menu, None);
}

/// A background that has come to have one view under a camera change: its mark can't
/// change it either.
#[test]
fn one_view_on_a_mark() {
    let Some((s, ..)) = busy() else { return };
    let bg = s.scene_background().unwrap();
    let mut rt = window(s, (1400.0, 860.0));
    rt.update(|s, _| {
        assert!(s.one_view().is_none());
        s.catalog.keep_cameras(&bg, 1);
        assert!(s.one_view().is_some());
        s.menu = Some(Menu::CameraMark(10));
    });
    settle(&mut rt);
    click(&mut rt, "camera-change");
    assert_ne!(rt.state.menu, Some(Menu::Cameras));
    assert_eq!(rt.state.cursor().frame, 1);
}

/// An action being looked at stays so; the trim is of the scene only.
#[test]
fn trimming_with_an_action_chosen() {
    let Some((mut s, _, [first, _])) = busy() else {
        return;
    };
    s.select_actor(first);
    s.set_frame(5);
    let mut rt = window(s, (1400.0, 860.0));
    click(&mut rt, "actions-row-2");
    assert!(rt.state.chosen_action().is_some());
    let n = rt.state.project.editor.undo_count();
    rt.update(|s, _| {
        s.trim_end(5);
    });
    settle(&mut rt);
    assert_eq!(rt.state.frames(), Some((1, 5)));
    assert_eq!(rt.state.project.editor.undo_count(), n + 1);
    assert_eq!(rt.state.selected, Some(first));
    assert!(rt.presented("action-box").is_some());
}

/// Playing gives up a drag of the scene's end; and one that is of another scene, or of one
/// that ends elsewhere now, does nothing.
#[test]
fn a_drag_stays_in_its_scene() {
    let Some((mut s, ..)) = busy() else { return };
    let bg = s.catalog.backgrounds[0].tag;
    let stale = EndDrag {
        generation: s.project.generation,
        scene: 0,
        last: 21,
        to: 15,
        from: 15,
        pitch: 5.0,
        room: 33,
    };
    s.add_scene(bg, 0);
    // The other scene starts past the drag's room.
    s.trim_end(60);
    s.set_frame(50);
    assert!(s.trim_start(50));
    let before = saved(&s);
    s.end_drag = Some(stale);
    s.drag_end(-20.0);
    assert_eq!(s.end_drag, None);
    s.end_drag = Some(stale);
    s.drop_end(false);
    assert!(saved(&s) == before);
    assert_eq!(s.cursor().scene, Some(1));

    s.goto_scene(0);
    s.end_drag = Some(stale);
    s.toggle_play();
    assert!(s.playing);
    assert_eq!(s.end_drag, None);
    s.drag_end(-20.0);
    s.drop_end(false);
    assert!(saved(&s) == before);
}

/// The camera's status is right with the history full, where a step more is none.
#[test]
fn a_full_history_still_tells_a_change() {
    let Some((mut s, ..)) = setup() else { return };
    s.trim_end(9);
    s.project.editor.set_limits(1, usize::MAX);
    s.set_frame(5);
    s.set_camera(0);
    assert_eq!(s.status, "Camera 1 from frame 5");
    s.set_camera(0);
    assert_eq!(s.status, "Camera 1 is the view here already");
}

/// The end shown for clicked points is of the movie as it is now.
#[test]
fn points_follow_the_movie() {
    let Some((mut s, ..)) = setup() else { return };
    s.trim_end(30);
    s.set_tool(Tool::Points);
    plane(&mut s);
    down(&mut s, 420.0, 255.0, at(1.0));
    up(&mut s, at(1.1));
    let end = s.walk().unwrap().end;
    assert!(!s.points_tick(), "as it was");
    assert!(
        s.actor_op(ActorOp::Size {
            arid: s.selected.unwrap(),
            factor: 2 << 16,
        })
        .is_some()
    );
    assert!(s.points_tick());
    let bigger = s.walk().unwrap().end;
    assert!(bigger < end, "longer steps: {bigger} of {end}");
    s.undo();
    assert!(s.points_tick());
    assert_eq!(s.walk().unwrap().end, end);
    s.redo();
    s.points_tick();
    s.finish_points();
    assert_eq!(s.cursor().frame, bigger);
}

/// Without the content an actor's path can't be cut, so Trim says why; adding frames works.
#[test]
fn no_trim_without_the_content() {
    let Some((mut s, ..)) = busy() else { return };
    s.env = None;
    let before = saved(&s);
    assert!(!s.trim_end(9));
    assert!(s.status.contains("needs the 3D Movie Maker content"));
    s.set_frame(9);
    assert!(!s.trim_start(9));
    let mut rt = window(s, (1400.0, 860.0));
    pull(&mut rt, -100.0);
    assert_eq!(rt.state.end_drag.map(|d| d.to), Some(21));
    let_go(&mut rt);
    assert!(rt.state.status.contains("needs the 3D"));
    // Trimming doesn't start.
    click(&mut rt, "trim");
    assert_eq!(rt.state.trimming(), None);
    click(&mut rt, "trim-menu");
    click(&mut rt, "trim-end");
    assert!(saved(&rt.state) == before);
    rt.update(|s, _| s.menu = None);
    pull(&mut rt, 100.0);
    let_go(&mut rt);
    assert!(rt.state.frames().unwrap().1 > 21);
}

/// The Edit menu stops the movie as it opens, so that its trims are where it was seen.
#[test]
fn the_edit_menu_stops_the_movie() {
    let Some((s, ..)) = busy() else { return };
    let mut rt = window(s, (1400.0, 860.0));
    rt.update(|s, _| s.toggle_play());
    for _ in 0..40 {
        rt.frame(0.02);
    }
    assert!(rt.state.playing);
    click(&mut rt, "menu-edit");
    assert!(!rt.state.playing && rt.state.menu == Some(Menu::Edit));
    let f = rt.state.cursor().frame;
    assert!(f > 1);
    settle(&mut rt);
    click(&mut rt, "trim-end");
    assert_eq!(rt.state.frames(), Some((1, f)));
    // Played again under the menu, it closes.
    rt.update(|s, _| s.set_frame(1));
    click(&mut rt, "menu-edit");
    rt.update(|s, _| s.toggle_play());
    rt.frame(0.02);
    assert_eq!(rt.state.menu, None);
}

pub(crate) fn middle(rt: &Rt, key: &str) -> f32 {
    let [x, _, w, _] = rect(rt, key);
    x + w / 2.0
}

/// The playhead and its number are in the middle of their frame at both window sizes,
/// while recording past the end and while the end is dragged; a press on the rows goes to
/// the frame there, and the scrubber's ends are the scene's.
#[test]
fn the_playhead_is_on_its_frame() {
    for size in [(1400.0, 860.0), (900.0, 600.0)] {
        let Some((s, _, [first, _])) = busy() else {
            return;
        };
        let mut rt = window(s, size);
        let on = |rt: &Rt, what: &str| {
            let (a, b) = (middle(rt, "playhead-number"), middle(rt, "playhead"));
            assert!((a - b).abs() < 0.6, "{what} at {size:?}: {a} and {b}");
            let cell = rt.state.scale.get().line(rt.state.frame_shown());
            let x = rect(rt, "lanes")[0] + cell;
            assert!((x - b).abs() < 0.6, "{what} at {size:?}: {x} and {b}");
            b
        };
        let mut seen = Vec::new();
        for f in 1..=21 {
            rt.update(|s, _| s.set_frame(f));
            settle(&mut rt);
            seen.push(on(&rt, "a frame"));
        }
        assert!(seen.windows(2).all(|w| w[1] > w[0]));
        let pitch = rt.state.scale.get().pitch();
        let end = rect(&rt, "end-handle")[0] + 1.0;
        assert!((end - seen[20] - pitch / 2.0).abs() < 0.6, "after the last");
        for f in [1, 8, 21] {
            let [_, y, _, h] = rect(&rt, "lanes");
            tap(&mut rt, [seen[f - 1], y, 0.0, h - 4.0]);
            settle(&mut rt);
            assert_eq!(rt.state.cursor().frame, f as i32);
        }
        // The scrubber has the scene's frames and no others.
        let [x, y, w, h] = rect(&rt, "scrub");
        for (at, f) in [(x + 2.0, 1), (x + w - 2.0, 21), (x + w / 2.0, 11)] {
            tap(&mut rt, [at, y, 0.0, h]);
            assert_eq!(rt.state.cursor().frame, f);
        }

        pull(&mut rt, -60.0);
        on(&rt, "the end dragged");
        press(&mut rt, Key::Escape);
        let_go(&mut rt);

        rt.update(|s, _| {
            s.set_frame(1);
            s.select_actor(first);
            record(s, 1.0);
        });
        for _ in 0..40 {
            rt.update(|s, _| s.gesture_tick(s.clock + 0.17));
            settle(&mut rt);
            on(&rt, "recording");
        }
        assert!(
            rt.state.recording().unwrap().end > 36,
            "past the first room"
        );
    }
}

/// The first walk of a new scene makes its length: no warning, a count.
#[test]
fn the_first_walk_of_a_scene() {
    let Some((s, ..)) = setup() else { return };
    let mut rt = window(s, (900.0, 600.0));
    rt.update(|s, _| {
        record(s, 2.0);
    });
    settle(&mut rt);
    let end = rt.state.recording().unwrap().end;
    assert!(end > 3);
    assert_eq!(name_of(&rt, "frames-left"), format!("Now {end} frames"));
    assert_eq!(rt.state.position_text(), format!("Frame {end}/{end}"));
    assert!(!rt.state.status.contains("past"), "{}", rt.state.status);
}

/// What drawing the window costs with many actors (run with `--ignored --nocapture` in a
/// release build): a frame of the movie shown while the timeline is up, and one live
/// picture of a recording.
#[test]
#[ignore = "a measurement"]
fn what_the_timeline_costs() {
    for actors in [1, 10, 40] {
        let Some((mut s, _, _, _, first)) = setup() else {
            return;
        };
        let tmpl = s.catalog.templates.iter().find(|t| !t.prop).unwrap().tag;
        walk_for(&mut s, 8.0);
        for i in 1..actors {
            s.set_frame(1 + i % 7);
            s.choose_template(tmpl);
            s.click_stage(60.0 + (i * 37 % 420) as f32, 250.0);
            walk_for(&mut s, 2.0 + f64::from(i % 5));
        }
        s.select_actor(first);
        let (a, b) = s.frames().unwrap();
        let mut rt = window(s, (1440.0, 900.0));
        let mut view = std::time::Duration::ZERO;
        let mut all = std::time::Duration::ZERO;
        let mut n = 0;
        for _ in 0..4 {
            for f in a..=b {
                // The stage's picture first, as a tick does: what is left is the window.
                rt.update(move |s, _| {
                    s.set_frame(f);
                });
                let t0 = std::time::Instant::now();
                rt.update(|s, _| {
                    s.present();
                });
                let t1 = std::time::Instant::now();
                rt.frame(0.02);
                view += t1.elapsed();
                all += t0.elapsed();
                n += 1;
            }
        }
        let ms = |d: std::time::Duration, n: u32| d.as_secs_f64() * 1000.0 / f64::from(n);
        println!(
            "{actors} actors, {} frames: window {:.2} ms, with the picture {:.2} ms",
            b - a + 1,
            ms(view, n),
            ms(all, n)
        );
        let s = &mut rt.state;
        s.set_frame(1);
        record(s, 4.0);
        let t0 = std::time::Instant::now();
        for _ in 0..20 {
            s.rebuild_scratch();
        }
        println!(
            "  a recording's live picture: {:.2} ms",
            ms(t0.elapsed(), 20)
        );
        let t0 = std::time::Instant::now();
        for _ in 0..20 {
            s.timeline_cache.get_mut().clear();
            s.live_rows();
        }
        println!("  and its timeline: {:.2} ms", ms(t0.elapsed(), 20));
        s.cancel_gesture();
    }
}
