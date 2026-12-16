//! The ruler's numbers, the rows and their spans, trimming, the zoom and the scenes' panel.
//! Those in the window need `MM_CONTENT_DIR` and are skipped without it.

use super::*;
use crate::preview_tests::{Rt, name_of, press, rect, tap};
use crate::scene_time::tests::{
    busy, click, let_go, pull, record, saved, settle, walk_for, window,
};
use crate::tool_tests::{at, down, drag, plane, setup, up};

#[test]
fn ruler_numbers_fit_any_scene() {
    assert_eq!(ruler_step(50.0), 1);
    assert_eq!(ruler_step(8.0), 6);
    assert_eq!(ruler_step(0.5), 120);
    assert_eq!(ruler_step(0.0001), 360_000);
    assert_eq!(
        ruler_numbers(48, 60, 6),
        [1, 6, 12, 18, 24, 30, 36, 42, 48, 54, 60]
    );
    // None so close to the first or the last that they run into it.
    assert_eq!(
        ruler_numbers(103, 115, 12),
        [1, 12, 24, 36, 48, 60, 72, 84, 103]
    );
    assert_eq!(ruler_numbers(1, 13, 1), (1..=13).collect::<Vec<_>>());
    assert_eq!(ruler_numbers(3, 24, 6), [3, 12, 18, 24]);
    // Any length and zoom: they keep apart.
    for n in [1, 2, 7, 40, 500, 12_345] {
        for zoom in [1.0, 3.0, 32.0] {
            let room = lanes_room(1, n, n);
            let pitch = 700.0 * zoom / room as f32;
            let v = ruler_numbers(n, room, ruler_step(pitch));
            assert!(v.contains(&n));
            for w in v.windows(2) {
                let px = (w[1] - w[0]) as f32 * pitch;
                assert!(px >= 33.0, "{n} frames, zoom {zoom}: {w:?} {px}");
            }
        }
    }
}

#[test]
fn frames_and_places_go_together() {
    let s = Scale {
        first: 5,
        room: 64,
        w: 600.0,
        zoom: 4.0,
        pan: 333.0,
    };
    assert_eq!(s.pitch(), 40.0);
    for f in 5..=64 {
        assert_eq!(s.frame_at(s.line(f)), f);
        assert_eq!(s.frame_at(s.left(f) + 0.1), f);
    }
    assert_eq!((s.frame_at(-1e9), s.frame_at(1e9)), (5, 64));
    let huge = Scale {
        first: i32::MIN,
        room: i32::MAX,
        ..s
    };
    assert!(huge.line(0).is_finite() && huge.pitch() > 0.0);
}

fn tap_span(rt: &mut Rt, key: &str, at: f32) {
    let [x, y, w, h] = rect(rt, key);
    tap(rt, [x + w * at, y, 0.0, h]);
    settle(rt);
}

/// The rows say what happens: the walk with its action and frames, the still rest, the
/// second actor from where it enters, the text box and the sound; a press goes there and
/// selects.
#[test]
fn the_rows_and_their_spans() {
    let Some((s, _, [first, late])) = busy() else {
        return;
    };
    // (High enough for all the rows.)
    let mut rt = window(s, (1400.0, 1000.0));
    let rows = rt.state.rows().unwrap();
    let list = rt.state.row_list(Some(&rows));
    assert_eq!(
        list,
        [
            Row::Camera,
            Row::Actor(first),
            Row::Actor(late),
            Row::Text(0),
            // The sound, and the steps of the walk it overlaps.
            Row::Sound(0),
            Row::Sound(1)
        ]
    );
    let walk = rows.tracks.actor(first).unwrap();
    let moving = walk.spans.iter().position(|s| s.doing == Doing::Moving);
    let span = walk.spans[moving.unwrap()];
    let key = format!("span-{first}-{}", span.first);
    let action = &rows.actors[0].labels[moving.unwrap()];
    assert_eq!(
        name_of(&rt, &key),
        format!("{action}, frames {} to {}", span.first, span.last)
    );
    // It is as wide as its frames.
    let pitch = rt.state.scale.get().pitch();
    let [x, _, w, _] = rect(&rt, &key);
    let lanes = rect(&rt, "lanes")[0];
    assert!((x - lanes - (span.first - 1) as f32 * pitch).abs() < 0.6);
    assert!((w + 1.0 - (span.last - span.first + 1) as f32 * pitch).abs() < 0.6);
    // Off stage until frame 15.
    let late_first = rows.tracks.actor(late).unwrap().spans[0].first;
    assert_eq!(late_first, 15);
    assert!(rt.presented(&format!("span-{late}-1")).is_none());

    tap_span(&mut rt, &format!("span-{late}-15"), 0.5);
    assert_eq!(rt.state.selected, Some(late));
    assert!(rt.state.cursor().frame >= 15);
    // A sound: to its start.
    let k = rows.sounds.iter().position(|s| s.name == "a").unwrap();
    let key = format!("sound-span-{k}");
    assert!(name_of(&rt, &key).starts_with("a, frames 12"));
    tap_span(&mut rt, &key, 0.9);
    assert_eq!(rt.state.cursor().frame, 12);
    // A text box is selected.
    assert!(name_of(&rt, "text-span-0").starts_with("Story text: Hi, frames 12"));
    tap_span(&mut rt, "text-span-0", 0.5);
    assert_eq!(rt.state.selected_text, Some(0));
    // The camera's: the first view has no mark, the other goes on to the end.
    assert_eq!(name_of(&rt, "cam-span-10"), "Camera 3, frames 10 to 21");
    assert!(rt.presented("cam-mark-1").is_none());
    let n = rt.state.project.editor.undo_count();
    tap_span(&mut rt, "cam-span-10", 0.9);
    assert!(rt.state.cursor().frame > 18);
    assert_eq!(rt.state.project.editor.undo_count(), n);

    // The name selects too, and goes where the actor is.
    rt.update(|s, _| s.set_frame(3));
    settle(&mut rt);
    click(&mut rt, &format!("lane-{late}"));
    assert_eq!(
        (rt.state.selected, rt.state.cursor().frame),
        (Some(late), 15)
    );
}

/// The rows are worked out once for a state of the movie: not for the frames shown, nor
/// for each picture of a recording.
#[test]
fn rows_are_kept() {
    let Some((s, ..)) = busy() else { return };
    let mut rt = window(s, (1400.0, 860.0));
    let made = |rt: &Rt| rt.state.timeline_cache.borrow().made;
    let n = made(&rt);
    for f in 1..=21 {
        rt.update(|s, _| s.set_frame(f));
        rt.frame(0.02);
    }
    rt.update(|s, _| {
        s.toggle_play();
    });
    settle(&mut rt);
    assert_eq!(made(&rt), n);
    rt.update(|s, _| {
        s.playing = false;
        s.trim_end(19);
    });
    settle(&mut rt);
    assert_eq!(made(&rt), n + 1);
    // Every wave's loudness is known once it was looked at.
    assert!(rt.state.timeline_cache.borrow().waves_known() > 0);
}

/// Trim scene: the bar shows what is kept and cut; nothing changes until Apply, which is
/// one step; Cancel and Escape leave everything, as does anything that changes the scene.
#[test]
fn trimming_the_scene() {
    for size in [(1400.0, 860.0), (900.0, 600.0)] {
        let Some((s, ..)) = busy() else { return };
        let mut rt = window(s, size);
        rt.update(|s, _| s.set_frame(15));
        settle(&mut rt);
        let before = saved(&rt.state);
        click(&mut rt, "trim");
        assert_eq!(rt.state.trimming().map(|t| t.to), Some(15));
        assert_eq!(name_of(&rt, "trim-keep"), "Keep frames 1 to 15");
        assert_eq!(name_of(&rt, "trim-cut"), "Cut 6 frames");
        assert!(rt.presented("end-cut").is_some());
        assert!(rt.presented("timeline-head").is_none());

        // The handle and the slider move where, and the stage shows it.
        let pitch = rt.state.scale.get().pitch();
        pull(&mut rt, -pitch * 3.0);
        let_go(&mut rt);
        assert_eq!(rt.state.trimming().map(|t| t.to), Some(12));
        assert_eq!(rt.state.cursor().frame, 12);
        let [x, y, w, h] = rect(&rt, "trim-slider");
        tap(&mut rt, [x + w / 2.0, y, 0.0, h]);
        settle(&mut rt);
        assert_eq!(rt.state.trimming().map(|t| t.to), Some(11));
        assert!(saved(&rt.state) == before, "only shown");

        press(&mut rt, Key::Escape);
        settle(&mut rt);
        assert!(rt.state.trimming().is_none() && rt.presented("trim-bar").is_none());
        click(&mut rt, "trim");
        click(&mut rt, "trim-cancel");
        assert!(saved(&rt.state) == before && rt.presented("trim-bar").is_none());

        // Another change of the scene ends it.
        click(&mut rt, "trim");
        rt.update(|s, _| s.extend_scene());
        settle(&mut rt);
        assert!(rt.state.trimming.is_none());
        rt.update(|s, _| s.undo());
        settle(&mut rt);

        rt.update(|s, _| s.set_frame(15));
        settle(&mut rt);
        click(&mut rt, "trim");
        click(&mut rt, "trim-apply");
        assert_eq!(rt.state.frames(), Some((1, 15)));
        assert_eq!(saved(&rt.state).1, before.1 + 1);
        rt.update(|s, _| s.undo());
        assert!(saved(&rt.state) == before);

        // From the last frame there is nothing to cut yet: Apply waits.
        rt.update(|s, _| s.set_frame(21));
        settle(&mut rt);
        click(&mut rt, "trim");
        assert_eq!(name_of(&rt, "trim-cut"), "Cut 0 frames");
        click(&mut rt, "trim-apply");
        assert!(rt.state.trimming().is_some());
        assert!(saved(&rt.state) == before);
    }
}

/// Zoomed in, the frames move along with the bar and the wheel, and follow the playhead.
#[test]
fn zoomed_in() {
    let Some((s, ..)) = busy() else { return };
    let mut rt = window(s, (1400.0, 860.0));
    assert!(rt.presented("lanes-pan").is_none());
    click(&mut rt, "zoom-in");
    click(&mut rt, "zoom-in");
    assert_eq!((rt.state.zoom, rt.state.pan), (4.0, 0.0));
    let [x, y, w, h] = rect(&rt, "lanes-pan");
    tap(&mut rt, [x + w - 2.0, y, 0.0, h]);
    settle(&mut rt);
    assert_eq!(rt.state.pan, 3.0 * rt.state.scale.get().w);
    assert!(
        rt.presented("playhead").is_none(),
        "frame 1 is out of sight"
    );
    tap(&mut rt, [x + w / 2.0, y, 0.0, h]);
    settle(&mut rt);
    // A press is at the frame under it.
    let x = rect(&rt, "lanes")[0] + rt.state.scale.get().line(18);
    let [_, y, _, _] = rect(&rt, "lanes");
    tap(&mut rt, [x, y, 0.0, 20.0]);
    settle(&mut rt);
    assert_eq!(rt.state.cursor().frame, 18);
    // Stepping on takes the view along.
    rt.update(|s, _| s.goto_first_frame());
    settle(&mut rt);
    let line = rect(&rt, "playhead")[0];
    let lanes = rect(&rt, "lanes");
    assert!(line >= lanes[0] && line <= lanes[0] + lanes[2]);
    assert_eq!(rt.state.pan, 0.0);
    click(&mut rt, "zoom-fit");
    assert_eq!(rt.state.zoom, 1.0);
}

/// Many actors: the rows get lower, then scroll under the ruler, which stays; a selected
/// actor's row comes into view.
#[test]
fn many_rows() {
    let Some((mut s, _, [first, _])) = busy() else {
        return;
    };
    let t = s.catalog.templates[0].tag;
    for i in 0..12 {
        s.choose_template(t);
        s.click_stage(100.0 + 25.0 * i as f32, 255.0);
    }
    let last = s.selected.unwrap();
    s.select_actor(first);
    for size in [(1400.0, 860.0), (900.0, 600.0)] {
        let mut rt = window(
            {
                let mut again = Studio::new(None, String::new());
                std::mem::swap(&mut again, &mut s);
                again
            },
            size,
        );
        let ruler = rect(&rt, "ruler");
        let boxed = rect(&rt, "lanes-box");
        rt.update(move |s, tx| {
            s.select_actor(last);
            s.show_selected_row(tx);
        });
        settle(&mut rt);
        settle(&mut rt);
        assert_eq!(rect(&rt, "ruler"), ruler);
        let row = rect(&rt, &format!("lane-{last}"));
        assert!(row[3] >= 24.0);
        assert!(
            row[1] >= boxed[1] - 1.0 && row[1] + row[3] <= boxed[1] + boxed[3] + 1.0,
            "{row:?} in {boxed:?}"
        );
        s = std::mem::replace(&mut rt.state, Studio::new(None, String::new()));
        s.select_actor(first);
    }
}

/// The scenes' picker and panel: to another scene, a new one, a copy, its place, its
/// transition, and away with it.
#[test]
fn the_scenes() {
    for size in [(1400.0, 860.0), (900.0, 600.0)] {
        let Some((mut s, ..)) = busy() else { return };
        let bg = s.catalog.backgrounds[1].tag;
        s.add_scene(bg, 0);
        let mut rt = window(s, size);
        assert_eq!(name_of(&rt, "scene-pick"), "Scene 2 of 2: go to another");
        click(&mut rt, "scene-pick");
        click(&mut rt, "scene-item-0");
        assert_eq!(rt.state.cursor().scene, Some(0));
        assert_eq!(rt.state.menu, None);

        click(&mut rt, "scenes-button");
        assert!(rt.state.scenes_open);
        let [x, y, w, h] = rect(&rt, "scenes-panel");
        assert!(x >= 0.0 && y >= 0.0 && x + w <= size.0 && y + h <= size.1);
        click(&mut rt, "mgr-dup");
        assert_eq!(rt.state.scene_count(), 3);
        assert_eq!(rt.state.cursor().scene, Some(1));
        click(&mut rt, "mgr-right");
        assert_eq!(rt.state.cursor().scene, Some(2));
        click(&mut rt, "mgr-left");
        assert_eq!(rt.state.cursor().scene, Some(1));
        let was = rt.state.project.doc().scene_info(1).unwrap().transition;
        click(&mut rt, "mgr-transition");
        let now = rt.state.project.doc().scene_info(1).unwrap().transition;
        assert_ne!(was, now);
        click(&mut rt, "mgr-del");
        assert_eq!(rt.state.scene_count(), 2);
        click(&mut rt, "scene-0");
        assert_eq!(rt.state.cursor().scene, Some(0));
        // Right-click: a scene's own menu, over the panel.
        let [x, y, w, h] = rect(&rt, "scene-1");
        let (x, y) = (x + w / 2.0, y + h / 2.0);
        rt.pointer_move(x, y);
        rt.frame(0.02);
        rt.secondary_down(x, y);
        rt.secondary_up(x, y);
        settle(&mut rt);
        assert_eq!(rt.state.menu, Some(Menu::Scene(1)));
        click(&mut rt, "ctx-scene-left");
        assert_eq!(rt.state.cursor().scene, Some(0));
        click(&mut rt, "mgr-bkgd");
        assert!(!rt.state.scenes_open && rt.state.library_shows(LibTab::Backgrounds));
        rt.update(|s, _| {
            s.set_library_open(false);
            s.scenes_open = true;
        });
        settle(&mut rt);
        press(&mut rt, Key::Escape);
        assert!(!rt.state.scenes_open);
        click(&mut rt, "scenes-button");
        click(&mut rt, "scene-add");
        assert!(rt.state.library_shows(LibTab::Backgrounds));
    }
}

/// Trimming, by the bar or by the handle, is of the movie it began in: with the scene
/// deleted, moved, copied or undone, another one may have its number and its length.
#[test]
fn trimming_is_not_another_scenes() {
    type Change = fn(&mut Studio);
    let changes: [(&str, Change); 5] = [
        ("delete", |s| {
            s.run_cmd(Cmd::DeleteScene(0));
        }),
        ("move", |s| {
            s.run_cmd(Cmd::MoveScene(0, 1));
            s.goto_scene(0);
        }),
        ("copy", |s| {
            s.run_cmd(Cmd::DuplicateScene(0));
            s.goto_scene(0);
        }),
        ("undo", |s| s.undo()),
        ("new", |s| {
            let bytes = s.project.doc().to_bytes(&Default::default()).unwrap();
            s.open_bytes_now("b.3mm".into(), None, bytes);
        }),
    ];
    for (what, change) in changes {
        let Some((mut s, ..)) = busy() else { return };
        s.run_cmd(Cmd::DuplicateScene(0));
        s.goto_scene(0);
        // (The last step, for "undo": one that leaves the length as it is.)
        s.set_frame(5);
        s.set_camera(1);
        s.set_frame(9);
        s.present();
        let drag = |s: &Studio| EndDrag {
            generation: s.project.generation,
            scene: 0,
            last: 21,
            to: 9,
            from: 21,
            pitch: 5.0,
            room: 33,
        };
        s.start_trim();
        s.end_drag = Some(drag(&s));
        assert_eq!(s.trimming().map(|t| t.to), Some(9));
        let held = s.end_drag;
        change(&mut s);
        s.goto_scene(0);
        s.end_drag = held;
        assert_eq!(
            s.frames(),
            Some((1, 21)),
            "{what}: the same number and length"
        );
        assert!(s.trimming().is_none(), "{what}");
        let after = saved(&s);
        s.apply_trim();
        s.trim_to(4);
        s.drag_end(-20.0);
        s.end_drag = held;
        s.drop_end(false);
        assert!(saved(&s) == after, "{what}");
    }
}

/// Escape while the handle is dragged takes the trim back to where the drag began, not away.
#[test]
fn escape_gives_up_the_drag_not_the_trim() {
    let Some((s, ..)) = busy() else { return };
    let mut rt = window(s, (1400.0, 860.0));
    rt.update(|s, _| s.set_frame(15));
    settle(&mut rt);
    click(&mut rt, "trim");
    let pitch = rt.state.scale.get().pitch();
    pull(&mut rt, -pitch * 4.0);
    assert_eq!(rt.state.trimming().map(|t| t.to), Some(11));
    press(&mut rt, Key::Escape);
    assert_eq!(rt.state.trimming().map(|t| t.to), Some(15));
    let_go(&mut rt);
    assert_eq!(rt.state.trimming().map(|t| t.to), Some(15));
    assert_eq!(rt.state.end_drag, None);
    press(&mut rt, Key::Escape);
    assert!(rt.state.trimming().is_none());
}

/// Escape cancels the recording first, and only then closes the library over the stage.
#[test]
fn escape_cancels_the_recording_first() {
    let Some((mut s, _, [first, _])) = busy() else {
        return;
    };
    s.select_actor(first);
    let mut rt = window(s, (900.0, 600.0));
    rt.update(|s, _| {
        record(s, 1.0);
        s.lib_over = true;
    });
    let before = saved(&rt.state);
    press(&mut rt, Key::Escape);
    assert!(rt.state.recording().is_none() && rt.state.lib_over);
    press(&mut rt, Key::Escape);
    assert!(!rt.state.lib_over);
    assert!(saved(&rt.state) == before);
}

/// The names of what is on the timeline now.
fn spans(rt: &Rt, key: &str) -> Vec<String> {
    let mut v: Vec<(f32, String)> = (rt.elements().iter())
        .filter(|e| e.key.as_deref().is_some_and(|k| k.starts_with(key)))
        .map(|e| (e.rect[0], e.label.clone().unwrap_or_default()))
        .collect();
    v.sort_by(|a, b| a.0.total_cmp(&b.0));
    v.into_iter().map(|s| s.1).collect()
}

/// While recording, the rows are those the release would leave: the old walk gone on with
/// (Ctrl+Shift), a later entrance, and the scene grown with the walk.
#[test]
fn a_recording_shows_what_it_would_leave() {
    for rejoin in [false, true] {
        let Some((mut s, ..)) = setup() else { return };
        walk_for(&mut s, 5.0);
        let arid = s.selected.unwrap();
        let last = s.frames().unwrap().1;
        assert!(last > 24);
        // Off the stage, and on again later.
        s.set_frame(last - 8);
        s.actor_op(ActorOp::RemoveFromStage { arid }).unwrap();
        s.set_frame(last - 4);
        s.actor_op(ActorOp::AddOnStage {
            arid,
            place: Place::default(),
        })
        .unwrap();
        s.set_frame(3);
        s.present();
        let mut rt = window(s, (1440.0, 900.0));
        let t = {
            let s = &mut rt.state;
            plane(s);
            s.set_tool(Tool::Record);
            let key = |t: f64| {
                let mut i = at(t);
                (i.mods.command, i.mods.shift) = (rejoin, rejoin);
                i
            };
            let t0 = s.clock + 1.0;
            down(s, 300.0, 250.0, key(t0));
            let mut t = t0;
            for k in 1..=30 {
                t = t0 + f64::from(k) / 30.0;
                drag(s, 300.0 + 4.0 * k as f32, 250.0, key(t));
                s.gesture_tick(t);
            }
            s.rebuild_scratch();
            s.present();
            t
        };
        rt.update(|_, _| {});
        settle(&mut rt);
        let end = rt.state.recording().unwrap().end;
        assert!(end > 4 && end < last - 8);
        let key = format!("span-{arid}-");
        let live = spans(&rt, &key);
        rt.update(move |s, _| {
            up(s, at(t));
            s.present();
        });
        settle(&mut rt);
        assert_eq!(rt.state.cursor().frame, end);
        let track = rt.state.rows().unwrap().tracks.actor(arid).unwrap().clone();
        // Frames that are in a span after the walk, live and as it came out.
        let frames = |from: i32, names: &[String]| -> Vec<i32> {
            let n = |w: &str| w.parse::<i32>().unwrap();
            let mut v = Vec::new();
            for s in names {
                let w: Vec<&str> = s.rsplit(' ').collect();
                v.extend((n(w[2])..=n(w[0])).filter(|f| *f > from));
            }
            v
        };
        let after: Vec<i32> = (end + 1..=last)
            .filter(|&f| track.at(f).is_some())
            .collect();
        assert_eq!(frames(end, &live), after, "rejoin {rejoin}: {live:?}");
        assert!(after.contains(&last), "the later entrance");
        if rejoin {
            // (Without it the new walk's end is where the actor stays.)
            assert!(after.len() < (last - end) as usize, "{:?}", track.spans);
            assert!(track.at(end + 1).unwrap().doing == Doing::Moving);
        }
    }
}

/// A recording past the scene's end takes the camera's, the sounds' and the text's rows
/// along.
#[test]
fn the_rows_grow_with_a_recording() {
    let Some((mut s, _, [_, late])) = busy() else {
        return;
    };
    s.set_frame(15);
    s.select_actor(late);
    s.present();
    let mut rt = window(s, (1440.0, 900.0));
    let t = {
        let s = &mut rt.state;
        let t = record(s, 2.5);
        s.rebuild_scratch();
        s.present();
        t
    };
    rt.update(|_, _| {});
    settle(&mut rt);
    let end = rt.state.recording().unwrap().end;
    assert!(end > 22);
    let all = |rt: &Rt| {
        [
            spans(rt, "cam-span-"),
            spans(rt, "text-span-"),
            spans(rt, "sound-span-"),
        ]
    };
    let live = all(&rt);
    for row in &live[..2] {
        assert!(
            row.last().unwrap().ends_with(&format!(" to {end}")),
            "{row:?}"
        );
    }
    rt.update(move |s, _| {
        up(s, at(t));
        s.present();
    });
    settle(&mut rt);
    assert_eq!(rt.state.frames(), Some((1, end)));
    assert_eq!(live, all(&rt));
}
