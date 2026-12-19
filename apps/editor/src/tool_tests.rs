//! The M7b/M7c tools without the GUI: each session through the editor's mouse and panel
//! handlers saves the same file, byte for byte, as the equivalent `mm-edit` commands run
//! directly. They need `MM_CONTENT_DIR` and are skipped without it.

use super::*;
use mm_edit::{
    CharChange, Editor, MouseSample, MovieDoc, PasteCommand, PathCommand, PathInput, PathOp,
    PathPoint, SoundCommand, SoundOp, SoundTarget, TextCommand, TextOp,
};
use mm_gui::{Modifiers, MouseButton, ViewEvent, ViewInput};
use mm_movie::file::SoundType;
use mm_movie::text::{Acr, Justify};
use mm_movie::{Movie, Player, PlayerOptions};

/// A new movie with one scene (background 0, camera 1) and one actor placed by a click
/// on the floor, and the same through mm-edit.
pub(crate) fn setup() -> Option<(Studio, Editor, &'static Library, Tag, i32)> {
    let lib = crate::tests::library()?;
    let mut s = Studio::new(Some(lib.clone()), String::new());
    let bg = s.catalog.backgrounds[0].tag;
    s.add_scene(bg, 1);
    s.present();
    let actor = s.catalog.templates.iter().find(|t| !t.prop).unwrap().tag;
    s.choose_template(actor);
    s.click_stage(272.0, 250.0);
    let arid = s.selected.unwrap();
    s.present();

    let env = &ActorEnv::new(lib).unwrap();
    let mut ed = Editor::new(MovieDoc::new("").unwrap());
    ed.run(&mut SceneCommand::Add {
        at: 0,
        background: BackgroundInfo::from_library(lib, bg).unwrap(),
        camera: 1,
    })
    .unwrap();
    ed.run(&mut ActorCommand::new(
        env,
        0,
        1,
        ActorOp::Add {
            template: actor,
            place: s.last_place.unwrap(),
        },
    ))
    .unwrap();
    Some((s, ed, lib, bg, arid))
}

pub(crate) fn env_of(s: &Studio) -> &ActorEnv<'static> {
    s.env.as_ref().unwrap()
}

/// The studio's movie saves as the editor's, byte for byte, and plays cleanly.
pub(crate) fn same_file(s: &Studio, ed: Editor, lib: &Library) -> Vec<u8> {
    let (mine, _) = s.project.save_bytes(Some(lib)).unwrap();
    let mut q = Project::new_movie().unwrap();
    q.editor = ed;
    let (theirs, _) = q.save_bytes(Some(lib)).unwrap();
    assert!(mine == theirs, "the session's file differs from mm-edit's");
    let doc = MovieDoc::open(mine.clone()).unwrap();
    assert!(doc.validate().is_empty(), "{:?}", doc.validate());
    let movie = std::sync::Arc::new(Movie::load_bytes(lib, mine.clone()).unwrap());
    let mut p = Player::new(movie, PlayerOptions::default());
    assert!(p.by_ref().count() > 0);
    assert!(p.warnings().is_empty(), "{:?}", p.warnings());
    mine
}

pub(crate) fn at(time: f64) -> ViewInput {
    ViewInput {
        time,
        mods: Modifiers::default(),
    }
}

pub(crate) fn down(s: &mut Studio, x: f32, y: f32, inp: ViewInput) {
    s.on_stage(
        ViewEvent::DragStart {
            button: MouseButton::Left,
            x,
            y,
        },
        inp,
    );
}

pub(crate) fn drag(s: &mut Studio, x: f32, y: f32, inp: ViewInput) {
    s.on_stage(
        ViewEvent::DragMove {
            button: MouseButton::Left,
            x,
            y,
            dx: 1.0,
            dy: 1.0,
        },
        inp,
    );
}

pub(crate) fn up(s: &mut Studio, inp: ViewInput) {
    s.on_stage(
        ViewEvent::DragEnd {
            button: MouseButton::Left,
            cancelled: false,
        },
        inp,
    );
}

/// The selected actor's height and the camera of the shown picture.
pub(crate) fn plane(s: &mut Studio) -> (mm_render::Camera, f32) {
    s.present();
    let y = s.selected_frame().unwrap().root.translation_part().y;
    (s.shown_camera().unwrap().0, y)
}

/// Record a walk by dragging: mouse positions on the floor at their times, a sample a
/// frame while the mouse rests; the live picture shows the actor walking.
#[test]
fn record_by_dragging() {
    let Some((mut s, mut ed, lib, _, arid)) = setup() else {
        return;
    };
    let (cam, y) = plane(&mut s);
    s.set_tool(Tool::Record);
    let t0 = 10.0;
    let mut expect = Vec::new();
    let point = |x: f32, py: f32, t: f64| MouseSample {
        time: ((t - t0) * 1000.0).round() as u32,
        point: tools::xyz(stage::plane_point(&cam, y, x, py).unwrap()),
        freeze: false,
        cycle: false,
    };
    down(&mut s, 272.0, 250.0, at(t0));
    expect.push(point(272.0, 250.0, t0));
    // Across the stage at 60 events a second, for 2 s.
    for k in 1..=120 {
        let t = t0 + f64::from(k) / 60.0;
        let x = 272.0 + k as f32 * 1.5;
        drag(&mut s, x, 250.0 - k as f32 * 0.3, at(t));
        expect.push(point(x, 250.0 - k as f32 * 0.3, t));
        if k % 10 == 0 {
            let started = std::time::Instant::now();
            s.gesture_tick(t);
            if k == 60 {
                eprintln!("live picture made in {:?}", started.elapsed());
            }
        }
    }
    assert!(s.scratch.is_some(), "the live picture of the recording");
    // The mouse rests a second: a sample a frame.
    let last = *expect.last().unwrap();
    for k in 1..=6 {
        let t = t0 + 2.0 + f64::from(k) * tools::FRAME_S;
        s.gesture_tick(t);
        expect.push(MouseSample {
            time: ((t - t0) * 1000.0).round() as u32,
            ..last
        });
    }
    up(&mut s, at(t0 + 3.1));
    assert_eq!(s.project.editor.undo_label(), Some("Record Path"));
    let (first, last_frame) = s.frames().unwrap();
    assert!(last_frame > first + 5, "{first}–{last_frame}");
    assert_eq!(s.cursor().frame, last_frame);

    let mut cmd = PathCommand::new(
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
    );
    ed.run(&mut cmd).unwrap();
    assert_eq!(cmd.end, Some(last_frame));
    same_file(&s, ed, lib);

    // Re-record from a frame in the middle: the rest of the path goes.
    let mid = (first + last_frame) / 2;
    s.set_frame(mid);
    let (cam, y) = plane(&mut s);
    down(&mut s, 300.0, 240.0, at(50.0));
    drag(&mut s, 200.0, 240.0, at(51.0));
    s.gesture_tick(51.2);
    up(&mut s, at(51.3));
    assert_eq!(s.project.editor.undo_label(), Some("Record Path"));
    let _ = (cam, y);
}

/// Clicked points, finished with Finish (Enter); the stand button holds at a point.
#[test]
fn record_by_points() {
    let Some((mut s, mut ed, lib, _, arid)) = setup() else {
        return;
    };
    let (cam, y) = plane(&mut s);
    s.set_tool(Tool::Points);
    let pts = [(150.0, 240.0), (120.0, 200.0)];
    let mut expect = Vec::new();
    for (x, py) in pts {
        s.click_stage(x, py);
        let mut at = tools::xyz(stage::plane_point(&cam, y, x, py).unwrap());
        at.y = fixed(f64::from(y));
        expect.push(PathPoint { at, hold: 0 });
    }
    s.hold_point();
    expect[1].hold = 6;
    assert_eq!(s.points.as_ref().unwrap().points.len(), 2);
    assert!(s.finish_points());
    assert!(s.points.is_none());
    ed.run(&mut PathCommand::new(
        env_of(&s),
        0,
        1,
        PathOp::Record {
            arid,
            input: PathInput::Points(expect),
            freeze: false,
            ground: false,
            cycle: false,
            rejoin: false,
        },
    ))
    .unwrap();
    same_file(&s, ed, lib);
}

/// Dragging the actor with the select tool moves its path (and the whole subroute with
/// Shift); Ctrl tweaks this frame; Alt moves it up.
#[test]
fn move_and_tweak_by_dragging() {
    let Some((mut s, mut ed, lib, _, arid)) = setup() else {
        return;
    };
    s.extend_scene();
    ed.run(&mut SceneCommand::Extend { scene: 0, frame: 2 })
        .unwrap();
    s.set_frame(1);
    let (cam, y) = plane(&mut s);
    s.set_tool(Tool::Select);
    let (cam2, depth) = s.shown_camera().unwrap();
    let r = stage::bounds(&s.shown.as_ref().unwrap().state, arid, &cam2).unwrap();
    let (px, py) = ((r[0] + r[2]) / 2.0, r[1] * 0.67 + r[3] * 0.33);
    assert_eq!(
        stage::pick(
            &s.shown.as_ref().unwrap().state,
            &cam2,
            depth.as_deref(),
            px,
            py
        ),
        Some(arid)
    );
    let p0 = stage::plane_point(&cam, y, px, py).unwrap();
    let p1 = stage::plane_point(&cam, y, px + 40.0, py + 10.0).unwrap();
    down(&mut s, px, py, at(1.0));
    drag(&mut s, px + 20.0, py + 5.0, at(1.1));
    s.gesture_tick(1.3);
    assert!(s.scratch.is_some(), "the live picture of the move");
    drag(&mut s, px + 40.0, py + 10.0, at(1.4));
    up(&mut s, at(1.5));
    assert_eq!(s.project.editor.undo_label(), Some("Move Path"));
    let delta = tools::xyz(mm_math::Vec3::new(p1.x - p0.x, 0.0, p1.z - p0.z));
    ed.run(&mut PathCommand::new(
        env_of(&s),
        0,
        1,
        PathOp::Move {
            arid,
            delta,
            scope: MoveScope::FromHere,
            ground: false,
            orient: false,
        },
    ))
    .unwrap();

    // A click without a drag changes nothing.
    s.present();
    let (cam2, _) = s.shown_camera().unwrap();
    let r = stage::bounds(&s.shown.as_ref().unwrap().state, arid, &cam2).unwrap();
    let (px, py) = ((r[0] + r[2]) / 2.0, r[1] * 0.67 + r[3] * 0.33);
    let n = s.project.editor.undo_count();
    s.click_stage(px, py);
    assert_eq!(s.project.editor.undo_count(), n);
    assert_eq!(s.selected, Some(arid));

    // Ctrl: a tweak; Alt: up.
    let (cam, y) = plane(&mut s);
    let ctrl = ViewInput {
        time: 2.0,
        mods: Modifiers {
            command: true,
            ..Modifiers::default()
        },
    };
    let q0 = stage::plane_point(&cam, y, px, py).unwrap();
    let q1 = stage::plane_point(&cam, y, px - 30.0, py).unwrap();
    down(&mut s, px, py, ctrl);
    drag(&mut s, px - 30.0, py, ctrl);
    up(&mut s, ctrl);
    assert_eq!(s.project.editor.undo_label(), Some("Tweak Path"));
    ed.run(&mut PathCommand::new(
        env_of(&s),
        0,
        1,
        PathOp::Tweak {
            arid,
            delta: tools::xyz(mm_math::Vec3::new(q1.x - q0.x, 0.0, q1.z - q0.z)),
            ground: false,
        },
    ))
    .unwrap();
    same_file(&s, ed, lib);
}

/// Squash, stretch, a generic material, and an actor of the cast brought into a second
/// scene.
#[test]
fn squash_materials_and_cast() {
    let Some((mut s, mut ed, lib, bg, arid)) = setup() else {
        return;
    };
    let env = &ActorEnv::new(lib).unwrap();
    s.squash(1.25);
    s.squash(0.8);
    let material = s.catalog.materials[3].tag;
    // A body part set chosen for another actor is not this one's.
    s.costume_set = (Some(arid + 1000), 5);
    s.set_material(material);
    assert_eq!(s.project.editor.undo_label(), Some("Costume"));
    let one = mm_movie::fixed::ONE;
    for brs in [1.25, 0.8] {
        let x = fixed(brs);
        let y = mm_movie::fixed::div(one, x);
        ed.run(&mut ActorCommand::new(
            env,
            0,
            1,
            ActorOp::Stretch { arid, x, y, z: x },
        ))
        .unwrap();
    }
    ed.run(&mut ActorCommand::new(
        env,
        0,
        1,
        ActorOp::Costume {
            arid,
            costume: Costume::Generic { set: 0, material },
        },
    ))
    .unwrap();

    // A second scene; the cast offers the actor; a click on the floor brings it in.
    s.add_scene(bg, 1);
    s.present();
    s.choose_cast(arid);
    s.click_stage(200.0, 250.0);
    assert_eq!(s.selected, Some(arid));
    ed.run(&mut SceneCommand::Add {
        at: 1,
        background: BackgroundInfo::from_library(lib, bg).unwrap(),
        camera: 1,
    })
    .unwrap();
    ed.run(&mut ActorCommand::new(
        env,
        1,
        1,
        ActorOp::AddFromRollCall {
            arid,
            place: s.last_place.unwrap(),
        },
    ))
    .unwrap();
    same_file(&s, ed, lib);
}

/// A one-second 22 kHz 16-bit mono WAVE.
pub(crate) fn wave() -> Vec<u8> {
    let rate = 22_050u32;
    let samples: Vec<i16> = (0..rate)
        .map(|i| ((i as f32 * 0.05).sin() * 8000.0) as i16)
        .collect();
    let data_len = (samples.len() * 2) as u32;
    let mut w = Vec::new();
    w.extend_from_slice(b"RIFF");
    w.extend_from_slice(&(36 + data_len).to_le_bytes());
    w.extend_from_slice(b"WAVEfmt ");
    w.extend_from_slice(&16u32.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes());
    w.extend_from_slice(&rate.to_le_bytes());
    w.extend_from_slice(&(rate * 2).to_le_bytes());
    w.extend_from_slice(&2u16.to_le_bytes());
    w.extend_from_slice(&16u16.to_le_bytes());
    w.extend_from_slice(b"data");
    w.extend_from_slice(&data_len.to_le_bytes());
    for v in samples {
        w.extend_from_slice(&v.to_le_bytes());
    }
    w
}

/// The sound panel: a looping library effect on the scene, a motion-matched one on the
/// actor, a WAVE imported and added, the listener's volume and delete.
#[test]
fn sounds() {
    let Some((mut s, mut ed, lib, _, arid)) = setup() else {
        return;
    };
    let effects: Vec<_> = s.catalog.sounds_of(SoundType::Effect).cloned().collect();
    let fx = effects
        .iter()
        .find(|e| !e.name.contains("stopper"))
        .unwrap()
        .tag;
    let fx2 = effects[effects.len() / 2].tag;
    s.lib_tab = LibTab::Sounds;
    // The filter narrows the list.
    s.sound.filter = mm_gui::rune::TextEdit::new("zzzz-no-such-sound");
    assert!(s.sound_list().is_empty());
    s.sound.filter = mm_gui::rune::TextEdit::default();
    assert_eq!(s.sound_list().len(), effects.len());

    s.sound.pick = Some(fx);
    s.sound.looping = true;
    s.selected = None;
    s.add_sound();
    assert_eq!(s.project.editor.undo_label(), Some("Add Sound"));
    s.selected = Some(arid);
    s.sound.on_actor = true;
    s.sound.motion_match = true;
    s.sound.pick = Some(fx2);
    s.add_sound();
    let env = &ActorEnv::new(lib).unwrap();
    ed.run(&mut SoundCommand::new(
        Some(env),
        0,
        1,
        SoundOp::Add {
            target: SoundTarget::Scene,
            sound: fx,
            looping: true,
            queue: false,
            volume: None,
            sty: None,
        },
    ))
    .unwrap();
    ed.run(&mut SoundCommand::new(
        Some(env),
        0,
        1,
        SoundOp::Add {
            target: SoundTarget::Actor {
                arid,
                motion_match: true,
            },
            sound: fx2,
            looping: false,
            queue: false,
            volume: None,
            sty: None,
        },
    ))
    .unwrap();

    // Import, then add it to the scene's speech... as an effect it replaces the scene's
    // effect.
    s.sound.tab = sound_panel::SoundTab::Class(SoundType::Speech);
    let tag = s.import_sound("hello there.wav", wave()).unwrap();
    assert_eq!(s.sound.tab, sound_panel::SoundTab::Movie);
    assert_eq!(s.sound_list().len(), 1);
    assert_eq!(s.sound_name(&tag), "hello there");
    s.sound.on_actor = false;
    s.add_sound();
    let mut imp = SoundCommand::new(
        Some(env),
        0,
        1,
        SoundOp::Import {
            name: "hello there".into(),
            sty: SoundType::Speech,
            file: std::sync::Arc::from(wave()),
            pcm: false,
        },
    );
    ed.run(&mut imp).unwrap();
    assert_eq!(imp.tag, Some(tag));
    ed.run(&mut SoundCommand::new(
        Some(env),
        0,
        1,
        SoundOp::Add {
            target: SoundTarget::Scene,
            sound: tag,
            // The Looper is still on.
            looping: true,
            queue: false,
            volume: None,
            sty: None,
        },
    ))
    .unwrap();

    // The listener: the scene's speech, effect and (the background's) music, the
    // actor's effect.
    assert!(s.refresh_sounds_here());
    let here = s.sound.here.as_ref().unwrap().1.clone();
    assert_eq!(here.len(), 4, "{here:?}");
    let speech = here.iter().find(|h| h.sty == SoundType::Speech).unwrap();
    s.here_volume(speech, -mm_edit::sound::VOLUME_FULL / 8);
    let actor = here
        .iter()
        .find(|h| matches!(h.target, SoundTarget::Actor { .. }))
        .unwrap();
    s.here_delete(actor);
    ed.run(&mut SoundCommand::new(
        Some(env),
        0,
        1,
        SoundOp::Volume {
            target: SoundTarget::Scene,
            sty: SoundType::Speech,
            volume: mm_edit::sound::VOLUME_FULL * 7 / 8,
        },
    ))
    .unwrap();
    ed.run(&mut SoundCommand::new(
        Some(env),
        0,
        1,
        SoundOp::Remove {
            target: actor.target,
            sty: actor.sty,
        },
    ))
    .unwrap();
    assert!(s.refresh_sounds_here());
    assert_eq!(s.sound.here.as_ref().unwrap().1.len(), 3);

    // A MIDI file imports as music (whatever the tab), and replaces the scene's music.
    let song =
        b"MThd\0\0\0\x06\0\0\0\x01\0\x60MTrk\0\0\0\x0d\0\x90\x3c\x64\x81\x40\x80\x3c\0\0\xff\x2f\0";
    let midi = s.import_sound("tune.mid", song.to_vec()).unwrap();
    assert_eq!(s.sound_name(&midi), "tune");
    s.sound.looping = false;
    s.add_sound();
    let mut imp = SoundCommand::new(
        Some(env),
        0,
        1,
        SoundOp::Import {
            name: "tune".into(),
            sty: SoundType::Effect,
            file: std::sync::Arc::from(&song[..]),
            pcm: false,
        },
    );
    ed.run(&mut imp).unwrap();
    assert_eq!(imp.tag, Some(midi));
    ed.run(&mut SoundCommand::new(
        Some(env),
        0,
        1,
        SoundOp::Add {
            target: SoundTarget::Scene,
            sound: midi,
            looping: false,
            queue: false,
            volume: None,
            sty: None,
        },
    ))
    .unwrap();
    assert!(s.refresh_sounds_here());
    let here = s.sound.here.as_ref().unwrap().1.clone();
    let music = here.iter().find(|h| h.sty == SoundType::Music).unwrap();
    assert_eq!(music.sounds, [midi]);
    same_file(&s, ed, lib);

    // Play makes the sound timeline (no output in tests).
    let movie = s.preview.as_ref().unwrap().movie.clone();
    let tl = audio::timeline(&movie);
    assert!(!tl.cues.is_empty());
}

/// The text tool: a box dragged on the stage, typed in place, styled, moved and resized
/// by its handles, made a credits box, hidden.
#[test]
fn text_boxes() {
    let Some((mut s, mut ed, lib, _, _)) = setup() else {
        return;
    };
    s.extend_scene();
    ed.run(&mut SceneCommand::Extend { scene: 0, frame: 2 })
        .unwrap();
    s.set_frame(1);
    s.present();
    s.set_tool(Tool::Text { story: true });
    down(&mut s, 40.0, 30.0, at(1.0));
    drag(&mut s, 120.0, 60.0, at(1.1));
    drag(&mut s, 240.0, 130.0, at(1.2));
    up(&mut s, at(1.3));
    assert_eq!(s.selected_text, Some(0));
    assert_eq!(s.editing, Some(0));
    assert_eq!(s.tool, Tool::Select);
    let mut cmds = vec![TextOp::Add {
        rect: [40, 30, 240, 130],
        story: true,
    }];

    // Typing goes into the field; a pause commits it.
    s.text_edit.insert("Hello world");
    s.text_tick(2.0);
    s.text_tick(4.0);
    assert_eq!(s.project.editor.undo_label(), Some("Typing"));
    cmds.push(TextOp::Text {
        tbox: 0,
        range: Some(0..0),
        text: "Hello world".into(),
    });
    // More typing: a new line, and a word changed in the middle.
    s.text_edit.insert("\nBye");
    s.commit_text();
    cmds.push(TextOp::Text {
        tbox: 0,
        range: Some(11..11),
        text: "\nBye".into(),
    });
    s.text_edit.replace_text("Hello there\nBye");
    s.end_text_edit();
    assert_eq!(s.editing, None);
    cmds.push(TextOp::Text {
        tbox: 0,
        range: Some(6..11),
        text: "there".into(),
    });
    s.refresh_preview();
    assert_eq!(s.text_file(0).unwrap().text.text, "Hello there\r\nBye");

    // Styles on the whole box, then on a selection while typing.
    s.toggle_style(mm_movie::text::style::BOLD);
    cmds.push(TextOp::Format {
        tbox: 0,
        range: None,
        change: CharChange::Style(mm_movie::text::style::BOLD),
    });
    s.format_text(CharChange::Font("Arial".into()));
    cmds.push(TextOp::Format {
        tbox: 0,
        range: None,
        change: CharChange::Font("Arial".into()),
    });
    s.step_size(1);
    cmds.push(TextOp::Format {
        tbox: 0,
        range: None,
        change: CharChange::Size(16),
    });
    s.begin_text_edit(0);
    s.text_edit.set_selection(0, 5);
    s.format_text(CharChange::Color(Acr::Index(35)));
    cmds.push(TextOp::Format {
        tbox: 0,
        range: Some(0..5),
        change: CharChange::Color(Acr::Index(35)),
    });
    s.end_text_edit();
    s.align_text(Justify::Center);
    cmds.push(TextOp::Align {
        tbox: 0,
        range: None,
        justify: Justify::Center,
    });
    s.text_background(Acr::Index(40));
    cmds.push(TextOp::Background {
        tbox: 0,
        color: Acr::Index(40),
    });
    s.text_story(false);
    cmds.push(TextOp::Story {
        tbox: 0,
        story: false,
    });

    // Move by dragging the box, resize by its bottom-right corner.
    s.present();
    down(&mut s, 100.0, 80.0, at(5.0));
    drag(&mut s, 130.0, 100.0, at(5.1));
    up(&mut s, at(5.2));
    cmds.push(TextOp::SetRect {
        tbox: 0,
        rect: [70, 50, 270, 150],
    });
    s.present();
    down(&mut s, 270.0, 150.0, at(6.0));
    drag(&mut s, 300.0, 170.0, at(6.1));
    up(&mut s, at(6.2));
    cmds.push(TextOp::SetRect {
        tbox: 0,
        rect: [70, 50, 300, 170],
    });

    // Hidden from frame 2.
    s.set_frame(2);
    s.selected_text = Some(0);
    s.show_text(false);
    let mut frames = vec![1; cmds.len()];
    frames.push(2);
    cmds.push(TextOp::Hide { tbox: 0 });
    for (op, frame) in cmds.into_iter().zip(frames) {
        ed.run(&mut TextCommand::new(0, frame, op)).unwrap();
    }
    same_file(&s, ed, lib);
}

/// Recording mouse input in world coordinates: a resting press makes no samples until a
/// frame passes.
#[test]
fn resting_samples() {
    let Some((mut s, _, _, _, _)) = setup() else {
        return;
    };
    s.set_tool(Tool::Record);
    down(&mut s, 272.0, 250.0, at(0.0));
    s.gesture_tick(0.05);
    s.gesture_tick(0.2);
    s.gesture_tick(0.25);
    let tools::Gesture::Record { samples, .. } = &s.gesture else {
        panic!("recording");
    };
    assert_eq!(
        samples.iter().map(|m| m.time).collect::<Vec<_>>(),
        vec![0, 200]
    );
}

fn key(s: &mut Studio, key: Key, cmd: bool) -> bool {
    s.key(&KeyEvent {
        key,
        mods: mm_gui::rune::Mods {
            cmd,
            ..Default::default()
        },
    })
}

/// A story box typed in at frame 1 of a 3-frame scene.
fn typing_box() -> Option<(Studio, &'static Library)> {
    let (mut s, _, lib, _, _) = setup()?;
    s.extend_scene();
    s.extend_scene();
    s.set_frame(1);
    s.present();
    s.add_text_box([40, 30, 240, 130], true)?;
    Some((s, lib))
}

/// Typing edge cases: keys while a style button has the keyboard, uncommitted typing
/// and Save or the unsaved-changes guard, hiding the box being typed in, characters a box
/// can't store, edits in several places, and styling at the caret.
#[test]
fn typing_sessions() {
    let Some((mut s, _)) = typing_box() else {
        return;
    };
    s.text_edit.insert("Hello");
    // A style button took the keyboard: Backspace and letters don't delete the box or
    // switch tools; they edit the field (the first one too), which gets the keyboard
    // back. AltGr characters (Ctrl+Alt) are typed, not taken for shortcuts.
    s.toggle_style(mm_movie::text::style::BOLD);
    assert_eq!(s.editing, Some(0));
    assert!(s.focus_text, "the field gets the keyboard back");
    s.focus_text = false;
    assert!(key(&mut s, Key::Backspace, false));
    assert!(s.focus_text, "the field gets the keyboard back");
    assert_eq!(s.text_edit.text, "Hell", "the first Backspace deletes too");
    s.text_edit.set_caret(0);
    assert!(key(&mut s, Key::Delete, false));
    assert_eq!(s.text_edit.text, "ell");
    s.text_edit.set_caret(3);
    assert!(key(&mut s, Key::Enter, false));
    assert_eq!(s.text_edit.text, "ell\n");
    assert!(key(&mut s, Key::Backspace, false));
    let altgr = KeyEvent {
        key: Key::Text("@".into()),
        mods: mm_gui::rune::Mods {
            cmd: true,
            ctrl: true,
            alt: true,
            ..Default::default()
        },
    };
    assert!(s.key(&altgr));
    assert_eq!(s.text_edit.text, "ell@");
    s.text_edit.replace_text("Hello");
    s.text_edit.set_caret(5);
    assert!(key(&mut s, Key::Text("r".into()), false));
    assert_eq!(s.tool, Tool::Select);
    s.refresh_preview();
    assert!(s.text_file(0).is_some(), "the box is still there");
    assert_eq!(s.text_edit.text, "Hellor");
    // Typing not committed yet counts as a change, and Save commits it first.
    let dir = std::env::temp_dir().join(format!("movie-editor-typing-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("t.3mm");
    assert!(s.save_to(path.clone()));
    s.text_edit.insert("!");
    assert!(s.modified(), "uncommitted typing is a change");
    assert!(!s.guard(Pending::Quit), "asked first");
    assert!(s.typing_pending() || s.project.editor.is_modified());
    s.prompt = None;
    assert!(s.save());
    let doc = MovieDoc::open(std::fs::read(&path).unwrap()).unwrap();
    let mut doc = doc;
    assert_eq!(
        doc.open_scene(0).unwrap().tboxes[0].text_box.text.text,
        "Hellor!"
    );
    let _ = std::fs::remove_dir_all(&dir);

    // Characters outside Windows-1252 are left out; the rest is kept.
    s.text_edit.insert(" \u{3b1}ok\u{1f600}");
    assert!(s.commit_text());
    assert_eq!(s.text_edit.text, "Hellor! ok");
    assert!(s.status.contains("left out"), "{}", s.status);
    s.refresh_preview();
    assert_eq!(s.text_file(0).unwrap().text.text, "Hellor! ok");

    // Edits in two places are one Typing step, and the bold between keeps its style.
    s.end_text_edit();
    s.begin_text_edit(0);
    s.text_edit.set_selection(3, 5);
    s.format_text(CharChange::Size(30));
    let n = s.project.editor.undo_count();
    s.text_edit.replace_text("XHellor! okY");
    assert!(s.commit_text());
    assert_eq!(s.project.editor.undo_count(), n + 1);
    let rt = s.box_text(0).unwrap().clone();
    assert_eq!(rt.text, "XHellor! okY");
    let size = |i: usize| {
        rt.runs
            .iter()
            .find(|r| (r.start..r.end).contains(&i))
            .map(|r| r.props.size)
    };
    assert_eq!((size(4), size(5)), (Some(30), Some(30)), "{:?}", rt.runs);

    // A style at the caret changes no characters; what is typed there takes it.
    let before = s.box_text(0).unwrap().clone();
    s.text_edit.set_caret(1);
    s.toggle_style(mm_movie::text::style::ITALIC);
    assert_eq!(s.box_text(0).unwrap(), &before);
    s.text_edit.insert("i");
    assert!(s.commit_text());
    let rt = s.box_text(0).unwrap().clone();
    let st = rt
        .runs
        .iter()
        .find(|r| (r.start..r.end).contains(&1))
        .unwrap()
        .props
        .style;
    assert_ne!(st & mm_movie::text::style::ITALIC, 0, "{:?}", rt.runs);

    // Hiding the box at its first frame deletes it: the typing ends with it, not moved
    // into another box.
    s.add_text_box([300, 30, 500, 130], true).unwrap();
    s.text_edit.insert("Second");
    s.end_text_edit();
    s.begin_text_edit(0);
    s.text_edit.insert("zz");
    s.show_text(false);
    assert_eq!((s.editing, s.selected_text), (None, None));
    s.refresh_preview();
    assert_eq!(s.text_file(0).unwrap().text.text, "Second");
}

/// The stage shows a text box from its first frame up to the frame it is hidden at, as
/// at edit time (not one frame late, as the player's frame picture has it), and Play
/// shows a box that starts on the scene's last frame.
#[test]
fn text_boxes_on_their_frames() {
    let Some((mut s, ..)) = setup() else {
        return;
    };
    s.extend_scene();
    s.extend_scene();
    assert_eq!(s.frames(), Some((1, 3)));
    let boxes = |s: &mut Studio, f: i32| {
        s.set_frame(f);
        s.present();
        let st = &s.shown.as_ref().unwrap().state;
        assert_eq!(st.frame, f);
        st.text_boxes.iter().map(|b| b.index).collect::<Vec<_>>()
    };
    boxes(&mut s, 2);
    let t = s.add_text_box([40, 30, 240, 130], true).unwrap();
    s.text_edit.insert("Hi");
    s.end_text_edit();
    assert_eq!(boxes(&mut s, 1), Vec::<usize>::new());
    assert_eq!(boxes(&mut s, 2), vec![t], "shown at its first frame");
    assert_eq!(boxes(&mut s, 3), vec![t]);
    // Hidden from frame 3: gone there at once, still shown before.
    boxes(&mut s, 3);
    s.selected_text = Some(t);
    s.show_text(false);
    assert_eq!(boxes(&mut s, 3), Vec::<usize>::new(), "gone where hidden");
    assert_eq!(boxes(&mut s, 2), vec![t]);

    // A box that starts on the last frame shows while playing.
    boxes(&mut s, 3);
    let t2 = s.add_text_box([300, 30, 500, 130], true).unwrap();
    s.text_edit.insert("End");
    s.end_text_edit();
    boxes(&mut s, 1);
    s.toggle_play();
    assert!(s.playing);
    let mut seen = Vec::new();
    let mut now = 0.0;
    while s.playing && now < 60.0 {
        now += 0.05;
        if s.play_tick(now)
            && let Some(sh) = &s.shown
        {
            let b: Vec<usize> = sh.state.text_boxes.iter().map(|b| b.index).collect();
            seen.push((sh.frame, b));
        }
    }
    assert!(
        seen.iter().any(|(f, b)| *f == 3 && b.contains(&t2)),
        "{seen:?}"
    );
    assert!(
        seen.iter().any(|(f, b)| *f == 2 && b.contains(&t)),
        "{seen:?}"
    );
}

/// Dragging towards (and past) the horizon: the floor point under the mouse runs off to
/// a huge distance, so the motion there is mapped as retail maps it; the recording and
/// the move are kept, inside the world. A click records nothing.
#[test]
fn drags_near_the_horizon() {
    let Some((mut s, _, _, _, arid)) = setup() else {
        return;
    };
    s.set_tool(Tool::Record);
    // A click, and a jitter: nothing recorded, nothing changed.
    let n = s.project.editor.undo_count();
    down(&mut s, 272.0, 250.0, at(1.0));
    drag(&mut s, 273.0, 251.0, at(1.05));
    s.gesture_tick(1.3);
    up(&mut s, at(1.4));
    assert_eq!(s.project.editor.undo_count(), n);

    // Up the stage, past the horizon and above the picture, and back.
    down(&mut s, 272.0, 250.0, at(2.0));
    let mut t = 2.0;
    let ys: Vec<f32> = (0..40)
        .map(|k| 250.0 - k as f32 * 8.0)
        .chain((0..33).map(|k| -70.0 + k as f32 * 10.0))
        .collect();
    for (k, y) in ys.iter().enumerate() {
        t += 1.0 / 30.0;
        drag(&mut s, 272.0 + k as f32, *y, at(t));
        if k % 5 == 0 {
            s.gesture_tick(t);
        }
    }
    let tools::Gesture::Record { samples, .. } = &s.gesture else {
        panic!("recording");
    };
    // Coming back down to the press (the last ten moves) stays relative: steps like the ones before,
    // no jump to the floor under the mouse.
    let steps: Vec<f32> = samples
        .windows(2)
        .map(|w| {
            let d = |a: i32, b: i32| (a - b) as f32 / 65536.0;
            let (a, b) = (w[0].point, w[1].point);
            (d(a.x, b.x).powi(2) + d(a.z, b.z).powi(2)).sqrt()
        })
        .collect();
    let back = &steps[steps.len() - 10..];
    let before = &steps[steps.len() - 20..steps.len() - 10];
    let most = before.iter().cloned().fold(0.0f32, f32::max);
    assert!(
        back.iter().all(|&d| d <= most * 3.0 + 1.0),
        "a jump coming back: {back:?} (before: {before:?})"
    );
    let lim = (mm_edit::path::WORLD_MAX >> 1) as i64;
    assert!(samples.iter().all(|m| {
        [m.point.x, m.point.y, m.point.z]
            .iter()
            .all(|v| i64::from(*v).abs() <= lim)
    }));
    up(&mut s, at(t + 0.1));
    assert_eq!(
        s.project.editor.undo_label(),
        Some("Record Path"),
        "{}",
        s.status
    );

    // Moving the actor there too.
    s.set_tool(Tool::Select);
    s.selected = Some(arid);
    let (first, _) = s.frames().unwrap();
    s.set_frame(first);
    s.present();
    let (cam, _) = s.shown_camera().unwrap();
    let r = stage::bounds(&s.shown.as_ref().unwrap().state, arid, &cam).unwrap();
    let (px, py) = ((r[0] + r[2]) / 2.0, r[1] * 0.67 + r[3] * 0.33);
    down(&mut s, px, py, at(20.0));
    assert!(
        matches!(s.gesture, tools::Gesture::Move { .. }),
        "{}",
        s.status
    );
    for k in 0..30 {
        drag(
            &mut s,
            px,
            py - k as f32 * 15.0,
            at(20.0 + f64::from(k) / 30.0),
        );
    }
    up(&mut s, at(22.0));
    assert_eq!(
        s.project.editor.undo_label(),
        Some("Move Path"),
        "{}",
        s.status
    );
}

/// A press of the actor shown at the current frame: its middle.
pub(crate) fn actor_point(s: &mut Studio, arid: i32) -> (f32, f32) {
    s.present();
    let (cam, _) = s.shown_camera().unwrap();
    let r = stage::bounds(&s.shown.as_ref().unwrap().state, arid, &cam).unwrap();
    ((r[0] + r[2]) / 2.0, r[1] * 0.67 + r[3] * 0.33)
}

fn recorded_samples(s: &Studio) -> Vec<MouseSample> {
    let tools::Gesture::Record { samples, .. } = &s.gesture else {
        panic!("recording");
    };
    samples.clone()
}

/// M10's record keys: Ctrl+Shift re-records and rejoins, Ctrl held cycles the cels,
/// Up raises the walk; each session saves as the same `mm-edit` commands.
#[test]
fn rerecord_cycle_and_lift_keys() {
    let Some((mut s, mut ed, lib, _, arid)) = setup() else {
        return;
    };
    let mods = |shift: bool, command: bool, time: f64| ViewInput {
        time,
        mods: Modifiers {
            shift,
            command,
            ..Modifiers::default()
        },
    };
    s.set_tool(Tool::Record);
    let run_record = |s: &mut Studio,
                      ed: &mut Editor,
                      frame: i32,
                      rejoin: bool,
                      cycle: bool,
                      samples: Vec<MouseSample>| {
        let mut cmd = PathCommand::new(
            env_of(s),
            0,
            frame,
            PathOp::Record {
                arid,
                input: PathInput::Mouse(samples),
                freeze: false,
                ground: false,
                rejoin,
                cycle,
            },
        );
        ed.run(&mut cmd).unwrap();
    };
    // A first walk to the right, with Up held a while (it goes up).
    let (px, py) = actor_point(&mut s, arid);
    down(&mut s, px, py, at(1.0));
    for k in 1..=30 {
        drag(
            &mut s,
            px + k as f32 * 3.0,
            py,
            at(1.0 + f64::from(k) / 20.0),
        );
        if k % 5 == 0 {
            s.clock = 1.0 + f64::from(k) / 20.0;
            assert!(key(&mut s, Key::Up, false));
        }
    }
    s.gesture_tick(2.6);
    let samples = recorded_samples(&s);
    assert!(samples.last().unwrap().point.y > samples[0].point.y);
    up(&mut s, at(2.7));
    assert_eq!(s.project.editor.undo_label(), Some("Record Path"));
    run_record(&mut s, &mut ed, 1, false, false, samples);
    same_file(&s, ed.clone(), lib);
    // Up and Down only steer a recording.
    s.gesture = tools::Gesture::None;

    // Re-record from frame 2 with Ctrl+Shift: a detour, joined again.
    s.set_frame(2);
    let (px, py) = actor_point(&mut s, arid);
    down(&mut s, px, py, mods(true, true, 5.0));
    for k in 1..=12 {
        drag(
            &mut s,
            px + k as f32,
            py + k as f32 * 2.0,
            mods(true, true, 5.0 + f64::from(k) / 20.0),
        );
    }
    s.gesture_tick(5.9);
    let samples = recorded_samples(&s);
    up(&mut s, mods(true, true, 6.0));
    assert_eq!(s.project.editor.undo_label(), Some("Re-record Path"));
    run_record(&mut s, &mut ed, 2, true, false, samples);
    same_file(&s, ed.clone(), lib);

    // Ctrl held without moving at frame 1: the cels go on.
    s.set_frame(1);
    let (px, py) = actor_point(&mut s, arid);
    down(&mut s, px, py, mods(false, true, 8.0));
    for k in 1..=8 {
        s.gesture_tick(8.0 + f64::from(k) * tools::FRAME_S);
    }
    let samples = recorded_samples(&s);
    assert!(samples.iter().all(|m| m.cycle));
    up(&mut s, mods(false, true, 9.5));
    assert_eq!(s.project.editor.undo_label(), Some("Record Path"));
    run_record(&mut s, &mut ed, 1, false, true, samples);
    same_file(&s, ed, lib);
}

/// Ctrl+C and Ctrl+V on an actor, the pasted actor placed by a drag (retail's place
/// tool), "Copy path" pasted onto it, Ctrl+X; text boxes and scenes; each as the same
/// `mm-edit` commands.
#[test]
fn cut_copy_paste_and_place() {
    let Some((mut s, mut ed, lib, _, arid)) = setup() else {
        return;
    };
    // A walk to copy.
    s.extend_scene();
    s.extend_scene();
    s.set_frame(1);
    s.set_tool(Tool::Record);
    let (px, py) = actor_point(&mut s, arid);
    down(&mut s, px, py, at(1.0));
    for k in 1..=30 {
        drag(
            &mut s,
            px - k as f32 * 3.0,
            py + k as f32,
            at(1.0 + f64::from(k) / 20.0),
        );
    }
    let samples = recorded_samples(&s);
    up(&mut s, at(2.6));
    ed.run(&mut PathCommand::new(
        env_of(&s),
        0,
        1,
        PathOp::Record {
            arid,
            input: PathInput::Mouse(samples),
            freeze: false,
            ground: false,
            rejoin: false,
            cycle: false,
        },
    ))
    .unwrap();
    ed.run(&mut SceneCommand::Extend { scene: 0, frame: 3 })
        .unwrap();
    same_file(&s, ed.clone(), lib);
    s.set_tool(Tool::Select);

    // Ctrl+C at frame 2, Ctrl+V at frame 3.
    s.set_frame(2);
    assert!(key(&mut s, Key::Command('c'), true));
    let clip = ed
        .doc()
        .copy_actor(env_of(&s), 0, 2, arid, false, false)
        .unwrap();
    match (&s.clipboard, &clip) {
        (Some(mm_edit::Clip::Actor(a)), mm_edit::Clip::Actor(b)) => {
            assert_eq!(a.name, b.name);
            assert_eq!(a.actor, b.actor);
        }
        _ => panic!("an actor on the clipboard"),
    }
    s.set_frame(3);
    s.selected = None;
    assert!(key(&mut s, Key::Command('v'), true));
    let copy = s.selected.unwrap();
    assert_ne!(copy, arid);
    let mut paste = PasteCommand::new(Some(env_of(&s)), 0, 3, clip);
    ed.run(&mut paste).unwrap();
    assert_eq!(paste.pasted, Some(mm_edit::Pasted::Actor(copy)));
    same_file(&s, ed.clone(), lib);

    // The place tool's drag: every motion an FMoveRoute with fmafOrient.
    let (qx, qy) = actor_point(&mut s, copy);
    down(&mut s, qx, qy, at(4.0));
    for k in 1..=10 {
        drag(
            &mut s,
            qx + k as f32 * 4.0,
            qy - k as f32,
            at(4.0 + f64::from(k) / 20.0),
        );
    }
    let tools::Gesture::Move {
        place: Some(moves),
        scope,
        ..
    } = s.gesture.clone()
    else {
        panic!("placing");
    };
    assert_eq!(scope, MoveScope::Scene);
    up(&mut s, at(4.6));
    assert_eq!(s.project.editor.undo_label(), Some("Place Actor"));
    assert!(s.placing.is_none());
    ed.run(&mut PathCommand::new(
        env_of(&s),
        0,
        3,
        PathOp::Place {
            arid: copy,
            moves,
            scope,
            ground: false,
        },
    ))
    .unwrap();
    same_file(&s, ed.clone(), lib);

    // "Copy path" of the first actor from frame 1, pasted onto the copy at frame 4.
    s.selected = Some(arid);
    s.set_frame(1);
    s.copy_path(false);
    let clip = ed
        .doc()
        .copy_actor(env_of(&s), 0, 1, arid, false, true)
        .unwrap();
    s.selected = Some(copy);
    s.set_frame(4);
    assert!(key(&mut s, Key::Command('v'), true));
    let mut paste = PasteCommand::new(Some(env_of(&s)), 0, 4, clip);
    paste.onto = Some(copy);
    ed.run(&mut paste).unwrap();
    same_file(&s, ed.clone(), lib);

    // Ctrl+X on the first actor at frame 2.
    s.selected = Some(arid);
    s.set_frame(2);
    assert!(key(&mut s, Key::Command('x'), true));
    ed.run(&mut mm_edit::CutCommand::new(
        Some(env_of(&s)),
        0,
        2,
        mm_edit::CutWhat::Actor { arid, all: false },
    ))
    .unwrap();
    same_file(&s, ed.clone(), lib);

    // With nothing selected, the scene: copied and pasted after it.
    s.selected = None;
    s.selected_text = None;
    assert!(key(&mut s, Key::Command('c'), true));
    assert!(key(&mut s, Key::Command('v'), true));
    let clip = ed.doc().copy_scene(Some(env_of(&s)), 0).unwrap();
    ed.run(&mut PasteCommand::new(Some(env_of(&s)), 1, 0, clip))
        .unwrap();
    assert_eq!(s.scene_count(), 2);
    same_file(&s, ed, lib);
}

/// Files dropped on the window: a sound is imported and shown in the library; a movie
/// opens, asking about unsaved changes first.
#[test]
fn dropped_files() {
    let Some((mut s, _ed, _lib, _bg, _arid)) = setup() else {
        return;
    };
    s.lib_tab = LibTab::Actors;
    s.dropped("drum.wav".into(), None, wave());
    assert_eq!(s.lib_tab, LibTab::Sounds);
    assert_eq!(s.sound_list().len(), 1);
    assert!(s.toast.as_ref().is_some_and(|t| t.0.contains("drum.wav")));
    // A movie waits for the unsaved changes' answer.
    let bytes = s.project.save_bytes(s.lib.as_deref()).unwrap().0;
    s.dropped("other.3mm".into(), None, bytes);
    assert_eq!(s.prompt, Some(Pending::Open));
    assert!(s.waiting_open.is_some());
}

/// An `.mp3` chosen or dropped becomes a sound of the movie: a short one at once, a long one
/// after the status line has been drawn. What tells it is the content, not the name.
#[test]
fn mp3_files() {
    const SHORT: &[u8] = include_bytes!("../../../crates/mm-audio/tests/fixtures/id3-gapless.mp3");
    let plain = include_bytes!("../../../crates/mm-audio/tests/fixtures/plain.mp3");
    // 78 s; without the last frame, which is cut short.
    let long = plain[..104 * 17].repeat(175);
    let Some((mut s, _ed, _lib, _bg, _arid)) = setup() else {
        return;
    };
    s.lib_tab = LibTab::Actors;
    s.dropped("My Song.MP3".into(), None, SHORT.to_vec());
    assert_eq!(s.lib_tab, LibTab::Sounds);
    let tag = s.sound.pick.unwrap();
    assert_eq!(s.sound_name(&tag), "My Song");
    let sound = s.project.doc().user_sound(tag.cno).unwrap();
    assert_eq!(sound.info.sty, SoundType::Effect);
    let ms = sound.info.duration_ms.unwrap();
    assert!((ms - 9000.0 / 22.05).abs() < 0.2, "{ms}");
    s.import_soon(
        s.sound_for(),
        "named wrong.wav".into(),
        SHORT.to_vec(),
        false,
    );
    s.import_soon(s.sound_for(), "the other way.mp3".into(), wave(), false);
    assert_eq!(s.sound_list().len(), 3);

    // The long one, with a short one after it, through the window's frames.
    let mut rt = crate::scene_time::tests::window(s, (1200.0, 800.0));
    let s = &mut rt.state;
    s.dropped("long.mp3".into(), None, long.clone());
    s.dropped("after.wav".into(), None, wave());
    assert_eq!(s.status, "Importing long.mp3…");
    assert_eq!(s.sound_list().len(), 3);
    crate::scene_time::tests::settle(&mut rt);
    let s = &mut rt.state;
    let names: Vec<String> = s.sound_list().into_iter().map(|l| l.1).collect();
    assert_eq!(names.len(), 5, "{names:?}");
    assert!(names.contains(&"long".into()) && names.contains(&"after".into()));
    assert!(!s.imports_wait());

    // A movie opened before its turn doesn't get it: the old one does, and is asked about.
    let bytes = s.project.save_bytes(s.lib.as_deref()).unwrap().0;
    s.dropped("more.mp3".into(), None, long);
    s.dropped("other.3mm".into(), None, bytes);
    assert_eq!(s.sound_list().len(), 6);
    assert_eq!(s.prompt, Some(Pending::Open));

    s.import_soon(
        s.sound_for(),
        "broken.mp3".into(),
        b"ID3\x03\0\0\0\0\0\x05".to_vec(),
        false,
    );
    assert!(
        s.status.contains("MP3") && s.status.contains("damaged"),
        "{}",
        s.status
    );
    s.import_soon(
        s.sound_for(),
        "text.mp3".into(),
        b"not music".to_vec(),
        false,
    );
    assert!(s.status.contains("not a WAVE, MP3 or MIDI"), "{}", s.status);
    assert_eq!(s.sound_list().len(), 6);
}

/// A sound still waiting to be imported never lands in another movie: what replaces this one
/// takes it in first, and asks about it; given up, it is gone with the movie.
#[test]
fn waiting_imports_stay_with_their_movie() {
    let plain = include_bytes!("../../../crates/mm-audio/tests/fixtures/plain.mp3");
    let long = plain[..104 * 17].repeat(175);
    let Some((mut s, _ed, lib, _bg, _arid)) = setup() else {
        return;
    };
    let dir = std::env::temp_dir().join(format!("mm-editor-imports-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("m.3mm");
    let drop_long = |s: &mut Studio| {
        s.dropped("long.mp3".into(), None, long.clone());
        assert!(s.imports_wait());
    };
    // Saved, there is nothing to ask about but the sound that waits.
    assert!(s.save_to(file.clone()) && !s.modified());
    drop_long(&mut s);
    s.run_cmd(Cmd::New);
    assert_eq!(s.prompt, Some(Pending::New));
    assert_eq!((s.sound_list().len(), s.imports_wait()), (1, false));
    // Save takes one that waits with it, and then the new movie has none.
    drop_long(&mut s);
    assert!(s.save() && !s.modified());
    let saved = std::fs::read(&file).unwrap();
    let f = mm_chunky::ChunkyFile::from_bytes(saved.clone()).unwrap();
    assert_eq!(f.chunks_with_tag(mm_movie::file::tags::MSND).count(), 2);
    s.finish_pending();
    assert_eq!((s.scene_count(), s.sound_list().len()), (0, 0));

    // Opened by name or dropped: asked about too. One dropped while it is asked goes with
    // the changes that are given up.
    for closing in [false, true] {
        s.open_bytes_now("m.3mm".into(), Some(file.clone()), saved.clone());
        drop_long(&mut s);
        if closing {
            assert!(!s.close_requested());
            assert_eq!(s.prompt, Some(Pending::Quit));
            s.prompt = None;
        }
        s.dropped("other.3mm".into(), None, saved.clone());
        assert_eq!(s.prompt, Some(Pending::Open));
        assert_eq!(s.sound_list().len(), 3);
        drop_long(&mut s);
        s.finish_pending();
        assert_eq!(s.project.name, "other.3mm");
        assert!(!s.imports_wait() && !s.modified());
        for _ in 0..4 {
            s.import_tick();
        }
        assert_eq!(s.sound_list().len(), 2);
    }
    // Whatever else puts another movie here (the web's restored one).
    drop_long(&mut s);
    s.replace_project(Project::new_movie().unwrap());
    assert!(!s.imports_wait());
    let _ = lib;
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A sound chosen for one movie and read after another was opened goes into neither.
#[test]
fn a_sound_read_too_late_is_left_out() {
    let Some((mut s, _ed, lib, _bg, _arid)) = setup() else {
        return;
    };
    let file = |name: &str| {
        Ok(Some(mm_gui::files::OpenedFile {
            name: name.into(),
            path: None,
            bytes: wave(),
        }))
    };
    let to = s.sound_for();
    // Changes to the movie, and saving it under a name, don't matter.
    s.extend_scene();
    s.project.name = "other name.3mm".into();
    s.on_wave(to, file("in time.wav"));
    assert_eq!((s.sound_list().len(), s.alerts.len()), (1, 0));
    let bytes = s.project.save_bytes(Some(lib)).unwrap().0;
    s.open_bytes_now("b.3mm".into(), None, bytes);
    s.on_wave(to, file("late.wav"));
    s.dropped_for(to, "late too.wav".into(), None, wave());
    assert_eq!(s.sound_list().len(), 1);
    assert!(!s.imports_wait() && !s.modified());
    let said: Vec<&str> = s.alerts.iter().map(|a| a.0.as_str()).collect();
    assert_eq!(said.len(), 2);
    assert!(said[0].starts_with("late.wav was not imported: another movie was opened"));
    assert!(said[1].starts_with("late too.wav was not imported"));
    s.on_wave(s.sound_for(), file("new.wav"));
    assert_eq!(s.sound_list().len(), 2);
}

/// Speech or an effect: what it was chosen as, though the list shows something else by the
/// time it is imported.
#[test]
fn queued_sounds_keep_their_class() {
    let plain = include_bytes!("../../../crates/mm-audio/tests/fixtures/plain.mp3");
    let long = plain[..104 * 17].repeat(175);
    let Some((mut s, _ed, _lib, _bg, _arid)) = setup() else {
        return;
    };
    s.sound.tab = crate::sound_panel::SoundTab::Class(SoundType::Speech);
    s.import_soon(s.sound_for(), "one.mp3".into(), long.clone(), false);
    s.import_soon(s.sound_for(), "two.mp3".into(), long.clone(), false);
    s.sound.tab = crate::sound_panel::SoundTab::Class(SoundType::Music);
    s.import_soon(s.sound_for(), "three.mp3".into(), long, false);
    s.finish_imports();
    let sounds = s.project.doc().sounds().iter();
    let got: Vec<_> = sounds.map(|s| (s.info.name.as_str(), s.info.sty)).collect();
    assert_eq!(
        got,
        [
            ("one", SoundType::Speech),
            ("two", SoundType::Speech),
            ("three", SoundType::Effect)
        ]
    );
}

/// A waiting sound that can't be imported after all is told over the stage, also when saving
/// or opening has the status line at once; behind a question, until after it.
#[test]
fn a_failed_import_is_seen_after_a_save() {
    let Some((mut s, _ed, _lib, _bg, _arid)) = setup() else {
        return;
    };
    let dir = std::env::temp_dir().join(format!("mm-editor-failed-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let bad = |s: &mut Studio, name: &str| {
        s.import_soon(s.sound_for(), name.into(), vec![7; 300 << 10], false);
        assert!(s.imports_wait());
    };
    bad(&mut s, "bad.mp3");
    assert!(s.save_to(dir.join("m.3mm")));
    assert!(s.status.starts_with("Saved") && s.toast.is_some());
    assert_eq!(s.alerts.len(), 1);
    let text = s.alerts[0].0.clone();
    assert!(
        text.starts_with("bad.mp3 was not imported: ") && text.contains("not a WAVE, MP3 or MIDI"),
        "{text}"
    );
    bad(&mut s, &format!("worse{}.mp3", " and worse".repeat(12)));
    s.extend_scene();
    s.run_cmd(Cmd::New);
    assert_eq!((s.prompt, s.alerts.len()), (Some(Pending::New), 2));

    let mut rt = crate::scene_time::tests::window(s, (1000.0, 700.0));
    let wait = |rt: &mut mm_gui::rune::Runtime<Studio>, s: f32| {
        for _ in 0..(s / 0.1) as usize {
            rt.frame(0.1);
        }
    };
    wait(&mut rt, 2.0 * ALERT_S as f32);
    assert_eq!(rt.state.alerts.len(), 2);
    rt.state.finish_pending();
    wait(&mut rt, 1.0);
    assert_eq!(rt.state.scene_count(), 0);
    let [x, y, w, h] = rt.presented("alerts").unwrap().0;
    assert!(
        x > 0.0 && x + w < 1000.0 && y > 0.0 && (70.0..160.0).contains(&h),
        "{x} {y} {w} {h}"
    );
    wait(&mut rt, 1.5 * ALERT_S as f32);
    assert!(rt.state.alerts.is_empty() && rt.presented("alerts").is_none());
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Waves past what is held of one movie are told when it opens, without decoding them; once
/// dismissed, changes to which ones they are don't bring that back.
#[test]
fn waves_past_the_cap_warn() {
    let Some((mut s, _ed, lib, _bg, _arid)) = setup() else {
        return;
    };
    for i in 0..3 {
        s.import_sound(&format!("hours {i}.wav"), wave()).unwrap();
        s.sound.queue = true;
        s.add_sound();
    }
    let bytes = s.project.save_bytes(Some(lib)).unwrap().0;
    let mut d = mm_chunky::ChunkyDoc::from_bytes(bytes).unwrap();
    // 2^27 samples each, and one and a half times that is held: 24 kHz at 8 kbit/s.
    let mut frame = vec![0xFF, 0xF3, 0x14, 0xC0];
    frame.resize(24, 0);
    let sound = frame.repeat((1 << 27) / 576 + 1);
    let mut w = wave()[..40].to_vec();
    w[20] = 0x55;
    w.extend((sound.len() as u32).to_le_bytes());
    w.extend(sound);
    for i in 0..3 {
        let id = mm_chunky::ChunkId::new(mm_movie::file::tags::WAVE, i);
        d.replace_data(id, mm_chunky::ChunkData::Raw(w.clone()))
            .unwrap();
    }
    s.open_bytes_now("hours.3mm".into(), None, d.to_bytes().unwrap());
    let tick = |s: &mut Studio| {
        s.refresh_preview();
        s.sound_warning_tick();
        s.sound_warning.text.clone()
    };
    let text = tick(&mut s).unwrap().0;
    assert!(
        text.starts_with("2 sounds in this movie can't be played: “hours 1” (too long to hold"),
        "{text}"
    );
    s.sound_warning.dismiss();
    s.set_frame(1);
    s.extend_scene();
    assert!(tick(&mut s).is_none());
    s.duplicate_scene();
    assert!(tick(&mut s).is_none());
    // Opened again, it is told again.
    s.open_bytes_now("hours.3mm".into(), None, d.to_bytes().unwrap());
    assert!(tick(&mut s).is_some());
}

/// Sounds that can't be played are told when a movie with them opens, until dismissed:
/// editing, undo and saving don't bring the warning back, a sound pasted from another movie
/// does. Saving keeps their data.
#[test]
fn unplayable_sounds_warn() {
    let Some((mut s, _ed, lib, _bg, _arid)) = setup() else {
        return;
    };
    // A movie whose sounds are in other formats, made by changing the files' tags.
    let data = |tag: u8| {
        let mut w = wave();
        w[20] = tag;
        w
    };
    let bad = |s: &mut Studio, tags: &[(&str, u8)]| {
        for (name, _) in tags {
            s.import_sound(&format!("{name}.wav"), wave()).unwrap();
            s.sound.queue = true;
            s.add_sound();
        }
        let bytes = s.project.save_bytes(Some(lib)).unwrap().0;
        let mut d = mm_chunky::ChunkyDoc::from_bytes(bytes).unwrap();
        for (i, (_, tag)) in tags.iter().enumerate() {
            let id = mm_chunky::ChunkId::new(mm_movie::file::tags::WAVE, i as u32);
            d.replace_data(id, mm_chunky::ChunkData::Raw(data(*tag)))
                .unwrap();
        }
        d.to_bytes().unwrap()
    };
    assert!(!s.sound_warning_tick() && s.sound_warning.text.is_none());
    let one = bad(&mut s, &[("speech", 0x22), ("chat", 0x32), ("fine", 1)]);
    s.open_bytes_now("one.3mm".into(), None, one);
    assert!(s.sound_warning_tick());
    let text = s.sound_warning.text.clone().unwrap().0;
    assert!(
        text.starts_with(
            "2 sounds in this movie can't be played: “speech” (TrueSpeech) and “chat” (MSN Audio)."
        ),
        "{text}"
    );

    let mut rt = crate::scene_time::tests::window(s, (1000.0, 700.0));
    crate::scene_time::tests::click(&mut rt, "sounds-warning-close");
    assert!(rt.presented("sounds-warning").is_none());
    let s = &mut rt.state;
    let gone = |s: &mut Studio| {
        s.sound_warning_tick();
        s.sound_warning.text.is_none()
    };
    s.import_sound("new.wav", wave()).unwrap();
    assert!(gone(s));
    s.undo();
    assert!(gone(s));
    // Saved, their data is as it was.
    let saved = s.project.save_bytes(Some(lib)).unwrap().0;
    let f = mm_chunky::ChunkyFile::from_bytes(saved.clone()).unwrap();
    for (i, tag) in [0x22, 0x32, 1].into_iter().enumerate() {
        let d = f.data_of(mm_movie::file::tags::WAVE, mm_core::ChunkNumber(i as u32));
        assert_eq!(d.unwrap()[..], data(tag)[..]);
    }
    assert!(gone(s));

    // A scene of another movie, with a sound of its own.
    let clip = s.project.doc().copy_scene(None, 0).unwrap();
    s.new_movie();
    assert!(gone(s), "a new movie has none");
    s.clipboard = Some(clip);
    s.paste();
    assert!(!gone(s), "pasted ones count: {}", s.status);
    s.sound_warning.dismiss();
    s.undo();
    assert!(gone(s));
    s.redo();
    assert!(gone(s), "it was dismissed");

    // Opened again, it is told again.
    s.open_bytes_now("one.3mm".into(), None, saved);
    assert!(s.sound_warning_tick() && s.sound_warning.text.is_some());
}

/// A sound's context menu acts only on the sound it was opened on: opening it pauses,
/// and once the cursor moves (another frame, another scene) its commands do nothing.
#[test]
fn sound_menu_is_bound_to_its_sound() {
    let Some((mut s, _ed, _lib, _, _)) = setup() else {
        return;
    };
    s.extend_scene();
    s.set_frame(1);
    s.selected = None;
    s.import_sound("boom.wav", wave());
    s.add_sound();
    assert!(s.refresh_sounds_here());
    let n = s.sound.here.as_ref().unwrap().1.len();
    assert!(n >= 1);
    // Another scene with a sound of its own at the same row.
    s.duplicate_scene();
    s.goto_scene(0);
    s.set_frame(1);
    s.refresh_sounds_here();

    s.playing = true;
    s.open_sound_menu(0, false);
    assert!(!s.playing, "opening the menu pauses");
    assert!(s.menu.is_some());
    // The cursor moves to the other scene: Delete does nothing there.
    s.goto_scene(1);
    s.set_frame(1);
    s.refresh_sounds_here();
    assert_eq!(s.sound.here.as_ref().unwrap().1.len(), n);
    assert!(s.run_cmd(Cmd::SoundDelete(0)));
    s.refresh_sounds_here();
    assert_eq!(
        s.sound.here.as_ref().unwrap().1.len(),
        n,
        "scene 2 keeps its sound"
    );
    // Opened here, it deletes this sound.
    s.open_sound_menu(0, false);
    assert!(s.run_cmd(Cmd::SoundDelete(0)));
    s.refresh_sounds_here();
    assert_eq!(s.sound.here.as_ref().unwrap().1.len(), n - 1);
    s.goto_scene(0);
    s.set_frame(1);
    s.refresh_sounds_here();
    assert_eq!(
        s.sound.here.as_ref().unwrap().1.len(),
        n,
        "scene 1's are untouched"
    );
}

/// Deleting the scene whose text box is being typed in never puts that typing into the
/// next scene's box of the same number.
#[test]
fn deleting_a_scene_ends_its_typing() {
    let Some((mut s, _ed, _lib, _, _)) = setup() else {
        return;
    };
    let make_box = |s: &mut Studio, text: &str| {
        s.set_tool(Tool::Text { story: true });
        down(s, 40.0, 30.0, at(1.0));
        drag(s, 120.0, 60.0, at(1.1));
        drag(s, 240.0, 130.0, at(1.2));
        up(s, at(1.3));
        s.text_edit.insert(text);
        s.end_text_edit();
    };
    make_box(&mut s, "Kept");
    // Scene 2 (a copy) has box 0 too; scene 1's box 0 is typed in, then scene 1 goes.
    s.duplicate_scene();
    s.goto_scene(0);
    s.present();
    s.selected_text = Some(0);
    s.begin_text_edit(0);
    s.text_edit.insert(" and typed");
    assert!(s.run_cmd(Cmd::DeleteScene(0)));
    assert!(s.editing.is_none() && s.selected_text.is_none());
    s.text_edit.insert("!");
    s.commit_text();
    assert_eq!(s.scene_count(), 1);
    assert_eq!(s.stored_text(0).as_deref().map(str::trim_end), Some("Kept"));
    // Undo brings the scene back; typing doesn't follow into a scene it wasn't in.
    s.goto_scene(0);
    s.begin_text_edit(0);
    s.editing_scene = Some(5);
    s.text_edit.insert("??");
    s.commit_text();
    assert!(s.editing.is_none());
    assert_eq!(s.stored_text(0).as_deref().map(str::trim_end), Some("Kept"));
}
