//! Scene operations and undo (editor milestone M2) on the synthetic movie and on new
//! movies; no sample files needed.

mod common;

use mm_chunky::ChunkyFile;
use mm_core::Tag;
use mm_edit::{
    BackgroundInfo, Cursor, DefaultSound, Editor, MovieDoc, SaveOptions, SceneCommand, SceneDoc,
    SceneSlot, StartKind, Thumb,
};
use mm_movie::MovieFile;
use mm_movie::file::{NFRM_INVALID, SceneEvent, SceneEventKind, SoundType, Transition, Wait, tags};
use proptest::prelude::*;

fn bkgd(cno: u32, name: &str, sound: bool) -> BackgroundInfo {
    BackgroundInfo {
        tag: Tag::new(2, tags::BKGD, cno),
        name: name.into(),
        cameras: 4,
        sound: sound.then(|| DefaultSound {
            tag: Tag::new(2, tags::MSND, 0x100 + cno),
            volume: 0x8000,
            looping: true,
            sty: SoundType::Music,
        }),
        products: Vec::new(),
    }
}

fn bytes(doc: &MovieDoc) -> Vec<u8> {
    doc.to_bytes(&SaveOptions::default()).unwrap()
}

/// The saved movie decodes without warnings and reopens to the same bytes.
fn check_saved(b: &[u8]) {
    let f = ChunkyFile::from_bytes(b.to_vec()).unwrap();
    let m = MovieFile::parse(&f).unwrap();
    assert!(m.warnings.is_empty(), "{:?}", m.warnings);
    let mut again = MovieDoc::open(b.to_vec()).unwrap();
    assert_eq!(again.save(&SaveOptions::default()).unwrap(), b);
    assert!(again.validate().is_empty(), "{:?}", again.validate());
}

/// Run `cmd`; undo must give back the bytes and cursor of before, redo those of after.
fn run_checked(ed: &mut Editor, mut cmd: SceneCommand) -> mm_core::Result<()> {
    let (before, cur, depth) = (bytes(ed.doc()), ed.cursor(), ed.undo_count());
    let res = ed.run(&mut cmd);
    if res.is_err() {
        assert_eq!(
            bytes(ed.doc()),
            before,
            "a failed {cmd:?} changed the document"
        );
        assert_eq!(ed.cursor(), cur);
        return res.map(|_| ());
    }
    assert!(
        ed.doc().validate().is_empty(),
        "{cmd:?}: {:?}",
        ed.doc().validate()
    );
    let (after, cur_after) = (bytes(ed.doc()), ed.cursor());
    check_saved(&after);
    // (with the history full, a new step drops the oldest and the count stays)
    if ed.undo_count() > depth || after != before {
        assert!(
            ed.undo(),
            "{cmd:?} changed the document but recorded nothing"
        );
        assert_eq!(bytes(ed.doc()), before, "undo of {cmd:?}");
        assert_eq!(ed.cursor(), cur);
        assert!(ed.redo());
        assert_eq!(bytes(ed.doc()), after, "redo of {cmd:?}");
        assert_eq!(ed.cursor(), cur_after);
    }
    Ok(())
}

#[test]
fn new_movie_is_retail_shaped() {
    let doc = MovieDoc::new("Hello").unwrap();
    assert!(doc.is_dirty());
    assert_eq!(doc.scene_count(), 0);
    let b = bytes(&doc);
    check_saved(&b);
    let f = ChunkyFile::from_bytes(b).unwrap();
    // MVIE (MFP) with the roll call (chid 0) and sources (chid 1), written by the first
    // Save after _FMakeCrfValid's autosave.
    let mvie = f.chunks_with_tag(tags::MVIE).next().unwrap();
    assert_eq!(mvie.name.as_deref(), Some("Hello"));
    assert!(mvie.flags.loner());
    assert_eq!(f.data(mvie).unwrap().len(), 8);
    let kids: Vec<_> = f
        .children(mvie.id)
        .map(|(c, chid)| (c.id.tag, chid.0))
        .collect();
    assert_eq!(kids, vec![(tags::GST, 0), (tags::GST, 1)]);
    let m = MovieFile::parse(&f).unwrap();
    assert_eq!(m.sources, vec![(2, "3D Movie Maker/3DMovie".to_string())]);
    assert!(m.roll_call.is_empty());
    assert_eq!(f.header().creator, mm_core::ChunkTag::new(b"SOC "));
}

#[test]
fn add_scene_like_faddscen() {
    let mut ed = Editor::new(MovieDoc::new("T").unwrap());
    let b = bkgd(6, "HH-Exterior Background", true);
    run_checked(
        &mut ed,
        SceneCommand::Add {
            at: 0,
            background: b.clone(),
            camera: 2,
        },
    )
    .unwrap();
    let s = ed.doc().scene(0).unwrap();
    assert_eq!(s.name, "HH-Exterior Background");
    assert_eq!((s.first_frame, s.last_frame), (1, 1));
    assert_eq!(s.transition, Transition::Dissolve);
    assert_eq!(s.start.len(), 1);
    assert_eq!(s.start[0].kind, StartKind::Background(b.tag));
    // the default sound (FSetBkgdCore), then the camera (FChangeCam)
    assert_eq!(s.frame.len(), 2);
    assert!(matches!(&s.frame[0].kind, SceneEventKind::Sound(x)
        if x.looping && x.volume == 0x8000 && x.sty == SoundType::Music && x.sounds == vec![(0, b.sound.unwrap().tag)]));
    assert_eq!(s.frame[1].kind, SceneEventKind::Camera(2));
    assert_eq!(ed.cursor().scene, Some(0));
    // camera 0 stores no camera change; a camera the background lacks is refused
    run_checked(
        &mut ed,
        SceneCommand::Add {
            at: 1,
            background: bkgd(7, "Other", false),
            camera: 0,
        },
    )
    .unwrap();
    assert!(ed.doc().scene(1).unwrap().frame.is_empty());
    assert!(
        run_checked(
            &mut ed,
            SceneCommand::Add {
                at: 1,
                background: b,
                camera: 4,
            },
        )
        .is_err()
    );
    assert_eq!(ed.doc().scene_count(), 2);
}

#[test]
fn camera_changes_follow_fchangecamcore() {
    let mut s = SceneDoc::new();
    s.set_background(&bkgd(1, "B", false), 1);
    s.extend_to(20).unwrap();
    let cams = |s: &SceneDoc| -> Vec<(i32, i32)> {
        s.frame
            .iter()
            .filter_map(|e| match e.kind {
                SceneEventKind::Camera(c) => Some((e.frame, c)),
                _ => None,
            })
            .collect()
    };
    assert!(!s.change_camera(1, 0).unwrap()); // already camera 0
    assert!(s.change_camera(5, 2).unwrap());
    assert!(s.change_camera(10, 3).unwrap());
    assert_eq!(cams(&s), vec![(5, 2), (10, 3)]);
    assert!(!s.change_camera(7, 2).unwrap()); // view already in effect
    assert!(s.change_camera(10, 1).unwrap()); // replaced in place
    assert_eq!(cams(&s), vec![(5, 2), (10, 1)]);
    assert!(s.change_camera(10, 2).unwrap()); // back to the previous view: removed
    assert_eq!(cams(&s), vec![(5, 2)]);
    assert!(s.change_camera(15, 3).unwrap());
    // a change at 3 to view 3 makes the later change to 3 redundant... only if it is the
    // next one: here the next change (5 → 2) differs, so both stay
    assert!(s.change_camera(3, 3).unwrap());
    assert_eq!(cams(&s), vec![(3, 3), (5, 2), (15, 3)]);
    // a change at 12 to 3 removes the next one (15 → 3)
    assert!(s.change_camera(12, 3).unwrap());
    assert_eq!(cams(&s), vec![(3, 3), (5, 2), (12, 3)]);
    assert_eq!(s.camera_at(11), 2);
    assert_eq!(s.camera_at(20), 3);
    assert!(s.change_camera(21, 0).is_err());
}

#[test]
fn pauses_extend_and_chop() {
    let mut s = SceneDoc::new();
    s.set_background(&bkgd(1, "B", true), 1);
    // the reader's limits: no klwMax, no frame numbers past 2^30, at most
    // MAX_SCENE_FRAMES frames; a refused extension changes nothing
    let before = s.clone();
    for f in [
        i32::MAX,
        i32::MIN,
        1 << 30,
        -(1 << 30) - 1,
        1_000_001,
        -999_999,
    ] {
        assert!(s.extend_to(f).is_err(), "extend to {f}");
        assert_eq!(s, before);
    }
    let mut big = s.clone();
    big.extend_to(1_000_000).unwrap();
    assert_eq!(big.last_frame, 1_000_000);
    s.extend_to(30).unwrap();
    assert_eq!(s.last_frame, 30);
    s.change_camera(1, 2).unwrap();
    assert_eq!(s.set_pause(10, Wait::CLICK).unwrap(), Wait::None);
    assert_eq!(s.set_pause(10, Wait::SOUND).unwrap(), Wait::CLICK);
    assert_eq!(s.set_pause(20, Wait::CLICK).unwrap(), Wait::None);
    assert_eq!(s.set_pause(20, Wait::None).unwrap(), Wait::CLICK);
    assert_eq!(s.set_pause(20, Wait::None).unwrap(), Wait::None); // nothing stored
    let kinds = |s: &SceneDoc| -> Vec<(i32, String)> {
        s.frame
            .iter()
            .map(|e| (e.frame, format!("{:?}", std::mem::discriminant(&e.kind))))
            .collect()
    };
    assert_eq!(s.frame.len(), 3, "{:?}", kinds(&s));
    // _MoveBackFirstFrame: the first frame's camera change moves, the sound stays
    s.extend_to(-4).unwrap();
    assert_eq!(s.first_frame, -4);
    assert_eq!(
        s.frame[0],
        SceneEvent {
            frame: -4,
            kind: SceneEventKind::Camera(2)
        }
    );
    assert_eq!(s.frame[1].frame, 1);
    // chop back at 5: the latest camera change moves to 5, earlier events go
    s.chop_back(5).unwrap();
    assert_eq!(s.first_frame, 5);
    assert_eq!(s.frame.len(), 2);
    assert_eq!(s.frame[0].frame, 5);
    assert_eq!(s.frame[0].kind, SceneEventKind::Camera(2));
    assert_eq!(s.frame[1].kind, SceneEventKind::Pause(Wait::SOUND));
    // chop at 8: the pause at 10 goes
    s.chop(8).unwrap();
    assert_eq!(s.last_frame, 8);
    assert_eq!(s.frame.len(), 1);
}

#[test]
fn chop_text_boxes_and_refuse_actors() {
    let mut doc = MovieDoc::open(common::synthetic()).unwrap();
    // scene 0: an actor living frames 1..=3, a text box from frame 1 to the end
    let s = doc.open_scene(0).unwrap().clone();
    assert_eq!(s.tboxes[0].text_box.first_frame, 1);
    let mut c = s.clone();
    assert!(c.chop_back(2).is_err(), "the actor lives before frame 2");
    assert!(c.chop(2).is_err(), "the actor lives after frame 2");
    assert_eq!(c, s, "failed chops change nothing");
    c.chop(5).unwrap();
    assert_eq!(c.last_frame, 5);
    assert_eq!(c.tboxes[0].text_box.end_frame, NFRM_INVALID);
    let mut c = s.clone();
    c.actors.clear();
    c.start.retain(|e| !matches!(e.kind, StartKind::Actor(_)));
    c.chop_back(4).unwrap();
    assert_eq!(c.tboxes[0].text_box.first_frame, 4);
    // a text box that ends before the cut goes
    let mut c2 = c.clone();
    c2.tboxes[0].text_box.end_frame = 6;
    c2.chop_back(7).unwrap();
    assert!(c2.tboxes.is_empty());
    assert!(
        !c2.start
            .iter()
            .any(|e| matches!(e.kind, StartKind::TextBox(_)))
    );
    // one that starts after the cut goes too
    let mut c3 = c.clone();
    c3.tboxes[0].text_box.first_frame = 8;
    c3.chop(7).unwrap();
    assert!(c3.tboxes.is_empty());
    // an invalid lifetime (TBOX::FGetLifetime fails: end before start) is neither
    // removed nor extended, and the end frame - 1 of i32::MIN doesn't overflow
    for (first, end) in [(i32::MIN, i32::MIN), (3, i32::MIN), (5, 2)] {
        let mut c4 = c.clone();
        c4.tboxes[0].text_box.first_frame = first;
        c4.tboxes[0].text_box.end_frame = end;
        c4.chop(7).unwrap();
        assert_eq!(c4.tboxes.len(), 1);
        assert_eq!(c4.tboxes[0].text_box.end_frame, end);
        let mut c5 = c.clone();
        c5.tboxes[0].text_box.first_frame = first;
        c5.tboxes[0].text_box.end_frame = end;
        c5.chop_back(5).unwrap();
        assert_eq!(c5.tboxes.len(), 1);
    }
}

#[test]
fn every_scene_command_undoes_exactly() {
    let mut ed = Editor::new(MovieDoc::open(common::synthetic()).unwrap());
    let b = bkgd(9, "Nine", true);
    let cmds = vec![
        SceneCommand::Transition {
            scene: 1,
            transition: Transition::FadeToBlack,
        },
        SceneCommand::Camera {
            scene: 0,
            frame: 4,
            camera: 3,
        },
        SceneCommand::Pause {
            scene: 0,
            frame: 6,
            wait: Wait::CLICK,
        },
        SceneCommand::Extend {
            scene: 1,
            frame: 25,
        },
        SceneCommand::Extend {
            scene: 1,
            frame: -3,
        },
        SceneCommand::Rename {
            scene: 0,
            name: "Renamed".into(),
        },
        SceneCommand::Title("New title".into()),
        SceneCommand::Duplicate { scene: 0, at: 2 },
        SceneCommand::Move { from: 0, to: 2 },
        SceneCommand::Add {
            at: 1,
            background: b.clone(),
            camera: 1,
        },
        SceneCommand::SetBackground {
            scene: 0,
            background: b,
            frame: 1,
        },
        SceneCommand::Extend {
            scene: 1,
            frame: 12,
        },
        SceneCommand::Chop { scene: 1, frame: 5 },
        SceneCommand::ChopBack { scene: 1, frame: 2 },
        SceneCommand::Remove { scene: 3 },
        SceneCommand::Remove { scene: 0 },
    ];
    for c in cmds {
        run_checked(&mut ed, c).unwrap();
    }
    // undo everything: the file as loaded
    while ed.undo() {}
    assert_eq!(bytes(ed.doc()), common::synthetic());
    assert!(!ed.is_modified());
    while ed.redo() {}
    assert!(ed.is_modified());
    check_saved(&bytes(ed.doc()));
}

#[test]
fn scene_list_and_roll_call() {
    let mut ed = Editor::new(MovieDoc::open(common::synthetic()).unwrap());
    // both scenes hold actor arid 0 ("Billy"): two references
    let refs = |ed: &Editor| {
        ed.doc()
            .roll_call()
            .iter()
            .map(|e| e.ref_count)
            .collect::<Vec<_>>()
    };
    let before = refs(&ed);
    let arid = ed.doc().scene_arids(0).unwrap()[0];
    let i = ed
        .doc()
        .roll_call()
        .iter()
        .position(|e| e.arid == arid)
        .unwrap();
    run_checked(&mut ed, SceneCommand::Duplicate { scene: 0, at: 2 }).unwrap();
    assert_eq!(refs(&ed)[i], before[i] + 1);
    run_checked(&mut ed, SceneCommand::Remove { scene: 0 }).unwrap();
    run_checked(&mut ed, SceneCommand::Remove { scene: 0 }).unwrap();
    assert_eq!(refs(&ed)[i], before[i]);
    // the copy keeps the original's thumbnail data and is the only scene left
    let saved = bytes(ed.doc());
    let f = ChunkyFile::from_bytes(saved.clone()).unwrap();
    let m = MovieFile::parse(&f).unwrap();
    assert_eq!(m.scenes.len(), 1);
    assert_eq!(m.scenes[0].name, "Scene 0");
    let th = m.scenes[0].thumbnail.unwrap();
    assert_eq!(&*f.data_of(th.tag, th.number).unwrap(), b"thumbnail 0");
    // only the copy's chunks are left: the removed scenes were deleted
    assert_eq!(f.chunks_with_tag(tags::SCEN).count(), 1);
    // the roll call entry is kept while referenced
    assert_eq!(m.roll_call.iter().filter(|e| e.arid == 0).count(), 1);
}

#[test]
fn moving_scenes_relinks_stored_scenes() {
    let mut doc = MovieDoc::open(common::synthetic()).unwrap();
    doc.move_scene(1, 0).unwrap();
    let b = bytes(&doc);
    let f = ChunkyFile::from_bytes(b.clone()).unwrap();
    let m = MovieFile::parse(&f).unwrap();
    let names: Vec<_> = m.scenes.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["Scene 1", "Scene 0"]);
    // no scene was rewritten: the same SCEN chunks, swapped chids
    let orig = ChunkyFile::from_bytes(common::synthetic()).unwrap();
    let scen = |f: &ChunkyFile| {
        f.chunks_with_tag(tags::SCEN)
            .map(|c| c.id)
            .collect::<Vec<_>>()
    };
    assert_eq!(scen(&f), scen(&orig));
    check_saved(&b);
    let back = {
        let mut d = MovieDoc::open(b).unwrap();
        d.move_scene(0, 1).unwrap();
        bytes(&d)
    };
    // the same as saving the movie unchanged (which cleans the roll call, collects
    // the unused material)
    let mut same = MovieDoc::open(common::synthetic()).unwrap();
    same.set_title("Synthetic");
    let (x, y) = (
        ChunkyFile::from_bytes(back).unwrap(),
        ChunkyFile::from_bytes(bytes(&same)).unwrap(),
    );
    let d = mm_edit::semantic_diff(&x, &y).unwrap();
    assert!(d.is_empty(), "{d:?}");
}

/// A command that changes nothing records no step and doesn't make the movie modified;
/// the scenes it opened are stored again.
#[test]
fn no_op_commands_record_nothing() {
    let doc = MovieDoc::open(common::synthetic()).unwrap();
    let orig = bytes(&doc);
    let info = doc.scene_info(1).unwrap();
    let mut ed = Editor::new(doc);
    let noops = [
        SceneCommand::Title("Synthetic".into()),
        SceneCommand::Rename {
            scene: 1,
            name: info.name.clone(),
        },
        SceneCommand::Transition {
            scene: 1,
            transition: info.transition,
        },
        SceneCommand::Extend {
            scene: 1,
            frame: info.last_frame,
        },
        SceneCommand::Pause {
            scene: 1,
            frame: 2,
            wait: Wait::None,
        },
        SceneCommand::Camera {
            scene: 1,
            frame: 1,
            camera: 0,
        },
        SceneCommand::Move { from: 1, to: 1 },
        SceneCommand::Chop {
            scene: 1,
            frame: info.last_frame,
        },
    ];
    for mut c in noops {
        let cam = ed.doc().scene(1).map(|s| s.camera_at(1));
        ed.run(&mut c).unwrap();
        assert!(!ed.can_undo(), "{c:?} recorded a step (camera {cam:?})");
        assert!(!ed.is_modified(), "{c:?}");
        assert!(
            ed.doc()
                .scenes()
                .iter()
                .all(|s| matches!(s, SceneSlot::Stored(_))),
            "{c:?}"
        );
        assert_eq!(bytes(ed.doc()), orig, "{c:?}");
    }
    // a pause set and then removed: two steps, back to the original bytes
    run_checked(
        &mut ed,
        SceneCommand::Pause {
            scene: 1,
            frame: 2,
            wait: Wait::CLICK,
        },
    )
    .unwrap();
    assert!(ed.is_modified());
    let mut remove = SceneCommand::Pause {
        scene: 1,
        frame: 2,
        wait: Wait::None,
    };
    ed.run(&mut remove).unwrap();
    assert!(ed.undo() && ed.undo() && !ed.undo());
    assert!(!ed.is_modified());
    assert_eq!(bytes(ed.doc()), orig);
}

#[test]
fn history_limits_and_failures() {
    let mut ed = Editor::new(MovieDoc::open(common::synthetic()).unwrap());
    ed.set_limits(2, usize::MAX);
    for f in [11, 12, 13] {
        run_checked(&mut ed, SceneCommand::Extend { scene: 0, frame: f }).unwrap();
    }
    assert!(ed.undo() && ed.undo());
    assert!(!ed.undo(), "only two levels kept");
    assert!(ed.is_modified(), "the oldest step can't be undone any more");
    // a failing command records nothing
    let n = bytes(ed.doc());
    assert!(
        ed.run(&mut SceneCommand::Camera {
            scene: 0,
            frame: 99,
            camera: 1
        })
        .is_err()
    );
    assert_eq!(bytes(ed.doc()), n);
    assert!(ed.can_redo(), "a failed command keeps the redo list");
    assert_eq!(ed.redo_label(), Some("Add Frames"));
}

#[test]
fn new_scene_saved_like_fwrite() {
    let mut doc = MovieDoc::new("Saved").unwrap();
    doc.add_scene(0, &bkgd(6, "HH-Exterior Background", true))
        .unwrap();
    doc.change_camera(0, 1, 2).unwrap();
    doc.open_scene(0).unwrap().thumbnail = Thumb::Fresh(b"thumb".to_vec());
    let b = bytes(&doc);
    check_saved(&b);
    let f = ChunkyFile::from_bytes(b).unwrap();
    let mvie = f.chunks_with_tag(tags::MVIE).next().unwrap();
    let mut kids: Vec<_> = f
        .children(mvie.id)
        .map(|(c, chid)| (c.id.tag, chid.0))
        .collect();
    kids.sort();
    assert_eq!(kids, vec![(tags::GST, 0), (tags::GST, 1), (tags::SCEN, 0)]);
    let scen = f.chunks_with_tag(tags::SCEN).next().unwrap();
    assert_eq!(scen.name.as_deref(), Some("HH-Exterior Background"));
    assert_eq!(f.data(scen).unwrap().len(), 16);
    let mut sk: Vec<_> = f
        .children(scen.id)
        .map(|(c, chid)| (c.id.tag, chid.0))
        .collect();
    sk.sort();
    assert_eq!(sk, vec![(tags::GGFR, 0), (tags::GGST, 1), (tags::THUM, 0)]);
    // the first save of a new movie replaces the roll call and source list: GST 2, 3
    let gsts: Vec<u32> = f
        .chunks_with_tag(tags::GST)
        .map(|c| c.id.number.0)
        .collect();
    assert_eq!(gsts, vec![2, 3]);
    let m = MovieFile::parse(&f).unwrap();
    assert_eq!(m.scenes[0].frame_events.len(), 2);
}

/// MVIE::FAddToCmvi needs every scene's THUM: a scene saved without a thumbnail gets a
/// blank one in retail's form, and validate() reports a stored scene that has none.
#[test]
fn scenes_are_never_saved_without_thum() {
    let mut doc = MovieDoc::new("Blank").unwrap();
    doc.add_scene(0, &bkgd(6, "B", false)).unwrap();
    assert_eq!(doc.scene(0).unwrap().thumbnail, Thumb::None);
    let b = bytes(&doc);
    check_saved(&b);
    let f = ChunkyFile::from_bytes(b.clone()).unwrap();
    let m = MovieFile::parse(&f).unwrap();
    let th = m.scenes[0].thumbnail.expect("a THUM");
    let data = f.data_of(th.tag, th.number).unwrap();
    assert_eq!(&*data, &mm_edit::blank_thumbnail().unwrap()[..]);
    let mbmp = mm_image::Mbmp::parse(&data).unwrap();
    assert_eq!((mbmp.width(), mbmp.height()), (144, 81));
    assert!(!mbmp.is_mask());
    let img = mbmp.to_image();
    assert!((0..img.pixels.len()).all(|i| img.is_opaque(i) && img.pixels[i] == 0));
    // the same file with the THUM taken away
    let mut cd = mm_chunky::ChunkyDoc::from_bytes(b).unwrap();
    let scen = cd.ids().find(|id| id.tag == tags::SCEN).unwrap();
    let thum = cd.ids().find(|id| id.tag == tags::THUM).unwrap();
    cd.delete_child(scen, thum, 0u32).unwrap();
    let doc = MovieDoc::open(cd.to_bytes().unwrap()).unwrap();
    let problems = doc.validate();
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert_eq!(problems[0].to_string(), "scene 0: no thumbnail (THUM)");
    // rewriting the scene gives it a blank one again
    let mut doc = doc;
    doc.mark_scene_dirty(0).unwrap();
    let again = MovieDoc::open(bytes(&doc)).unwrap();
    assert!(again.validate().is_empty(), "{:?}", again.validate());
    assert!(again.scene_info(0).unwrap().thumbnail.is_some());
}

#[derive(Debug, Clone)]
enum Step {
    Cmd(u8, u8, u8, i8),
    Undo,
    Redo,
}

fn command(doc: &MovieDoc, k: u8, a: u8, b: u8, f: i8) -> SceneCommand {
    let n = doc.scene_count().max(1);
    let (sa, sb) = (a as usize % n, b as usize % n);
    let frame = i32::from(f);
    match k % 11 {
        0 => SceneCommand::Add {
            at: a as usize % (doc.scene_count() + 1),
            background: bkgd(u32::from(b % 3), "Bg", b.is_multiple_of(2)),
            camera: i32::from(b % 3),
        },
        1 => SceneCommand::Remove { scene: sa },
        2 => SceneCommand::Duplicate {
            scene: sa,
            at: b as usize % (doc.scene_count() + 1),
        },
        3 => SceneCommand::Move { from: sa, to: sb },
        4 => SceneCommand::Camera {
            scene: sa,
            frame,
            camera: i32::from(b % 4),
        },
        5 => SceneCommand::Transition {
            scene: sa,
            transition: Transition::from_raw(i32::from(b % 6) - 1),
        },
        6 => SceneCommand::Pause {
            scene: sa,
            frame,
            wait: [Wait::None, Wait::CLICK, Wait::SOUND][b as usize % 3],
        },
        7 => SceneCommand::Extend { scene: sa, frame },
        8 => SceneCommand::Chop { scene: sa, frame },
        9 => SceneCommand::ChopBack { scene: sa, frame },
        _ => SceneCommand::SetBackground {
            scene: sa,
            background: bkgd(u32::from(b % 3), "Bg", true),
            frame,
        },
    }
}

/// Titles amended one after the other, with what closes the step between them.
#[test]
fn amended_steps_open_and_close() {
    let title = |ed: &mut Editor, t: &str| {
        ed.amend(&mut SceneCommand::Title(t.into())).unwrap();
    };
    let mut ed = Editor::new(MovieDoc::open(common::synthetic()).unwrap());
    let orig = bytes(ed.doc());
    title(&mut ed, "A");
    title(&mut ed, "AB");
    assert!(ed.step_is_open());
    assert_eq!((ed.undo_count(), ed.doc().title()), (1, "AB"));
    // Ended: the next is another step.
    ed.end_step();
    title(&mut ed, "ABC");
    assert_eq!(ed.undo_count(), 2);
    // A save closes it: the saved state stays in the history.
    ed.mark_saved();
    assert!(!ed.step_is_open() && !ed.is_modified());
    title(&mut ed, "ABCD");
    assert!(ed.is_modified());
    assert_eq!(ed.undo_count(), 3);
    // Back at the saved text: no step, nothing unsaved.
    title(&mut ed, "ABC");
    assert!(!ed.is_modified() && !ed.step_is_open());
    assert_eq!(ed.undo_count(), 2);
    title(&mut ed, "ABCD");
    // Undo closes it, and what it undid can be redone until something changes.
    assert!(ed.undo());
    assert!(!ed.step_is_open() && !ed.is_modified() && ed.can_redo());
    assert!(ed.undo());
    assert!(ed.is_modified());
    assert_eq!((ed.doc().title(), ed.undo_count()), ("AB", 1));
    title(&mut ed, "X");
    assert!(!ed.can_redo());
    title(&mut ed, "AB");
    assert!(ed.can_redo(), "nothing was changed after all");
    assert!(
        ed.redo() && !ed.is_modified(),
        "the saved state is there too"
    );
    ed.undo();
    title(&mut ed, "X");
    assert!(!ed.can_redo());
    // Going to another frame, and any other command.
    let c = ed.cursor();
    ed.set_cursor(c);
    assert!(ed.step_is_open());
    ed.set_cursor(Cursor {
        frame: c.frame + 1,
        ..c
    });
    assert!(!ed.step_is_open());
    title(&mut ed, "Y");
    ed.run(&mut SceneCommand::Title("Z".into())).unwrap();
    assert!(!ed.step_is_open());
    assert_eq!(ed.undo_count(), 4);
    ed.redo();
    while ed.undo() {}
    assert!(bytes(ed.doc()) == orig);
}

/// A save that finishes during a run of changes marks the state it wrote, or none if that
/// one was amended away.
#[test]
fn amending_while_a_save_is_written() {
    let mut ed = Editor::new(MovieDoc::open(common::synthetic()).unwrap());
    let title = |ed: &mut Editor, t: &str| {
        ed.amend(&mut SceneCommand::Title(t.into())).unwrap();
    };
    let base = ed.save_point();
    title(&mut ed, "A");
    let a = ed.save_point();
    title(&mut ed, "AB");
    ed.mark_saved_at(a); // "A" is in the file, and nowhere in the history
    assert!(ed.is_modified());
    ed.undo();
    assert!(ed.is_modified());
    title(&mut ed, "C");
    ed.mark_saved_at(base);
    title(&mut ed, "CD");
    assert!(ed.is_modified());
    ed.undo();
    assert!(!ed.is_modified());
    title(&mut ed, "E");
    ed.mark_saved_at(ed.save_point());
    assert!(
        !ed.is_modified() && !ed.step_is_open(),
        "what was saved stays"
    );
    title(&mut ed, "EF");
    assert!(ed.is_modified());
    ed.undo();
    assert!(!ed.is_modified());
}

/// With the history full, a run of changes drops one old step, as one command does.
#[test]
fn amending_keeps_the_history_limit() {
    let mut ed = Editor::new(MovieDoc::open(common::synthetic()).unwrap());
    ed.set_limits(3, usize::MAX);
    for t in ["a", "b", "c"] {
        ed.run(&mut SceneCommand::Title(t.into())).unwrap();
    }
    ed.mark_saved();
    for t in ["cd", "cde", "cdef"] {
        ed.amend(&mut SceneCommand::Title(t.into())).unwrap();
        assert_eq!(ed.undo_count(), 3);
        assert!(ed.is_modified());
    }
    ed.undo();
    assert!(!ed.is_modified());
    ed.undo();
    ed.undo();
    assert!(!ed.can_undo());
    assert_eq!(ed.doc().title(), "a");
}

/// Saved at "c" of a, b, c, d, undone to "b", under each byte budget.
fn saved_in_redo(budget: usize) -> Editor {
    let mut ed = Editor::new(MovieDoc::open(common::synthetic()).unwrap());
    for t in ["a", "b", "c", "d"] {
        ed.run(&mut SceneCommand::Title(t.into())).unwrap();
        if t == "c" {
            ed.mark_saved();
        }
    }
    ed.undo();
    ed.undo();
    ed.set_limits(100, budget);
    ed
}

/// A run that pushes old steps out of the byte budget and comes back to its first values
/// changed nothing: no undo step is lost, and only the saved state reads as saved.
#[test]
fn amending_back_over_the_byte_budget() {
    let mut trimmed = 0;
    for budget in (0..4000).step_by(50) {
        let mut ed = saved_in_redo(budget);
        let before = ed.undo_count();
        let mut without = ed.clone();
        while without.redo() {}
        ed.amend(&mut SceneCommand::Title("x".repeat(200))).unwrap();
        trimmed += usize::from(ed.undo_count() < before + 1);
        ed.amend(&mut SceneCommand::Title("b".into())).unwrap();
        assert!(!ed.step_is_open());
        assert!(ed.is_modified());
        let mut redone = Vec::new();
        while ed.redo() {
            redone.push((ed.doc().title().to_string(), ed.is_modified()));
        }
        let want = [("c".to_string(), false), ("d".to_string(), true)];
        assert_eq!(redone, want, "budget {budget}");
        assert_eq!(
            ed.undo_count(),
            without.undo_count(),
            "{budget}: undo steps were lost"
        );
    }
    assert!(trimmed > 0, "no budget dropped a step");
}

/// At the history's limit a run that ends as no change drops nothing either, whatever
/// failed in it; one that stays drops what one command would.
#[test]
fn amending_at_the_limit_holds_what_it_drops() {
    let mut ed = Editor::new(MovieDoc::open(common::synthetic()).unwrap());
    ed.set_limits(3, usize::MAX);
    for t in ["a", "b", "c"] {
        ed.run(&mut SceneCommand::Title(t.into())).unwrap();
    }
    for t in ["cd", "c"] {
        ed.amend(&mut SceneCommand::Title(t.into())).unwrap();
        assert_eq!(ed.undo_count(), 3);
    }
    ed.amend(&mut SceneCommand::Title("cd".into())).unwrap();
    ed.amend(&mut SceneCommand::Remove { scene: 999 })
        .unwrap_err();
    assert_eq!((ed.undo_count(), ed.doc().title()), (3, "cd"));
    ed.amend(&mut SceneCommand::Title("c".into())).unwrap();
    let mut titles = Vec::new();
    while ed.undo() {
        titles.push(ed.doc().title().to_string());
    }
    assert_eq!(titles[..2], ["b", "a"]);
    assert_eq!(titles.len(), 3);
}

/// A save finishing during a run marks a state that was undone before it: coming back to
/// the first values brings that state back.
#[test]
fn a_save_of_an_undone_state_finishes_during_a_run() {
    let mut ed = Editor::new(MovieDoc::open(common::synthetic()).unwrap());
    let title = |ed: &mut Editor, t: &str| {
        ed.amend(&mut SceneCommand::Title(t.into())).unwrap();
        // (Left open: the caller ends it.)
    };
    title(&mut ed, "a");
    ed.end_step();
    title(&mut ed, "b");
    let b = ed.save_point();
    ed.undo();
    title(&mut ed, "ax");
    ed.mark_saved_at(b);
    assert!(ed.is_modified() && ed.step_is_open());
    title(&mut ed, "a");
    assert!(ed.is_modified());
    assert!(ed.redo());
    assert_eq!((ed.doc().title(), ed.is_modified()), ("b", false));
}

#[derive(Debug, Clone)]
enum SaveStep {
    Run(u8, u8, u8, i8),
    Title(bool, usize),
    Amend(u8, u8, u8, i8),
    /// Amend back to the title the open step started from.
    Back,
    Undo,
    Redo,
    EndStep,
    Saved,
    SaveStarts,
    SaveEnds(usize),
    Limits(usize, usize),
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 1500, ..ProptestConfig::default() })]

    /// Whatever is done, a movie that reads as saved is, byte for byte, what was last
    /// saved; and one that is at a state saved last reads as saved.
    #[test]
    fn modified_is_never_wrong(steps in prop::collection::vec(
        prop_oneof![
            2 => (any::<u8>(), any::<u8>(), any::<u8>(), -6i8..30).prop_map(|(k, a, b, f)| SaveStep::Run(k, a, b, f)),
            8 => (prop::bool::weighted(0.75), 0usize..4).prop_map(|(a, t)| SaveStep::Title(a, t)),
            1 => (any::<u8>(), any::<u8>(), any::<u8>(), -6i8..30).prop_map(|(k, a, b, f)| SaveStep::Amend(k, a, b, f)),
            4 => Just(SaveStep::Undo),
            4 => Just(SaveStep::Redo),
            3 => Just(SaveStep::Back),
            1 => Just(SaveStep::EndStep),
            2 => Just(SaveStep::Saved),
            2 => Just(SaveStep::SaveStarts),
            2 => (0usize..4).prop_map(SaveStep::SaveEnds),
            1 => (1usize..9, 200usize..1500).prop_map(|(n, b)| SaveStep::Limits(n, b)),
        ], 1..60)) {
        let mut ed = Editor::new(MovieDoc::open(common::synthetic()).unwrap());
        let mut saved = (ed.save_point(), bytes(ed.doc()));
        let mut saves = vec![saved.clone()];
        // The document an open step started from, and what undo and redo could reach.
        let mut base = ed.doc().clone();
        for s in steps {
            if !ed.step_is_open() {
                base = ed.doc().clone();
            }
            match s.clone() {
                SaveStep::Title(amend, t) => {
                    let mut c = SceneCommand::Title(["a", "b", "c", &"x".repeat(150)][t].into());
                    if amend { ed.amend(&mut c) } else { ed.run(&mut c) }.unwrap();
                }
                SaveStep::Run(k, a, b, f) if ed.doc().scene_count() > 0 => {
                    let mut c = command(ed.doc(), k, a, b, f);
                    let _ = ed.run(&mut c);
                }
                SaveStep::Amend(k, a, b, f) if base.scene_count() > 0 => {
                    let mut c = command(&base, k, a, b, f);
                    let _ = ed.amend(&mut c);
                }
                SaveStep::Run(..) | SaveStep::Amend(..) => {}
                SaveStep::Back => {
                    let t = base.title().to_string();
                    ed.amend(&mut SceneCommand::Title(t)).unwrap();
                }
                SaveStep::Undo => { ed.undo(); }
                SaveStep::Redo => { ed.redo(); }
                SaveStep::EndStep => ed.end_step(),
                SaveStep::Saved => {
                    ed.mark_saved();
                    saved = (ed.save_point(), bytes(ed.doc()));
                }
                SaveStep::SaveStarts => saves.push((ed.save_point(), bytes(ed.doc()))),
                SaveStep::SaveEnds(i) => {
                    saved = saves[saves.len().saturating_sub(1 + i)].clone();
                    ed.mark_saved_at(saved.0);
                }
                SaveStep::Limits(n, b) => ed.set_limits(n, b),
            }
            let now = bytes(ed.doc());
            if !ed.is_modified() {
                prop_assert!(now == saved.1, "reads as saved, and isn't: {s:?}");
            }
            prop_assert_eq!(ed.is_modified(), ed.save_point() != saved.0, "{:?}", s);
            for (p, b) in &saves {
                prop_assert!(*p != ed.save_point() || *b == now, "one state, two contents");
            }
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 48, ..ProptestConfig::default() })]

    /// A run of changes amended into one step is what the last good one alone makes, byte
    /// for byte: the file, the history, undo, redo, what can be redone and the saved mark.
    #[test]
    fn amending_equals_the_last_command(
        before in prop::collection::vec((any::<u8>(), any::<u8>(), any::<u8>(), -6i8..30), 0..5),
        undone in 0usize..3,
        saved in prop::option::of(0usize..4),
        burst in prop::collection::vec((any::<u8>(), any::<u8>(), any::<u8>(), -6i8..30), 1..7),
    ) {
        let mut one = Editor::new(MovieDoc::open(common::synthetic()).unwrap());
        for (i, (k, a, b, f)) in before.into_iter().enumerate() {
            if one.doc().scene_count() > 0 || k % 11 == 0 {
                let mut c = command(one.doc(), k, a, b, f);
                let _ = one.run(&mut c);
            }
            if saved == Some(i) {
                one.mark_saved();
            }
        }
        for _ in 0..undone {
            one.undo();
        }
        let mut many = one.clone();
        let start = (bytes(one.doc()), one.cursor(), one.undo_count(), one.is_modified());
        let base = one.doc().clone();
        // Commands are made for the document before the run, as an open step asks.
        let cmds: Vec<SceneCommand> = burst
            .into_iter()
            .filter(|(k, ..)| base.scene_count() > 0 || k % 11 == 0)
            .map(|(k, a, b, f)| command(&base, k, a, b, f))
            .collect();
        let mut last = None;
        for c in &cmds {
            let (was, at) = (bytes(many.doc()), many.cursor());
            let open = many.step_is_open();
            if many.amend(&mut c.clone()).is_ok() {
                last = Some(c.clone());
                if !many.step_is_open() {
                    // It changed nothing (but went to its frame, as `run` does).
                    many.set_cursor(start.1);
                }
            } else {
                prop_assert!(bytes(many.doc()) == was, "a failed amend changed the document");
                prop_assert_eq!(many.cursor(), at);
                prop_assert_eq!(many.step_is_open(), open);
            }
            prop_assert!(many.doc().validate().is_empty());
        }
        if let Some(mut c) = last {
            one.run(&mut c).unwrap();
        }
        let end = bytes(one.doc());
        prop_assert!(bytes(many.doc()) == end, "not what one command makes");
        prop_assert_eq!(many.undo_count(), one.undo_count());
        prop_assert_eq!(many.is_modified(), one.is_modified());
        prop_assert_eq!(many.redo_label(), one.redo_label());
        prop_assert_eq!(many.undo_label(), one.undo_label());
        if many.undo_count() > start.2 {
            prop_assert!(many.undo());
            prop_assert!(bytes(many.doc()) == start.0, "undo");
            prop_assert_eq!(many.cursor(), start.1);
            prop_assert!(many.redo());
            prop_assert!(bytes(many.doc()) == end, "redo");
        } else {
            prop_assert!(bytes(many.doc()) == start.0);
            prop_assert_eq!(many.is_modified(), start.3);
            // What was undone is redone as if nothing had happened.
            let (a, b) = (one.redo(), many.redo());
            prop_assert_eq!(a, b);
            prop_assert!(bytes(many.doc()) == bytes(one.doc()));
        }
    }

    /// Random command sequences with undo and redo: the invariants hold after every step,
    /// failures change nothing, and undoing everything gives back the file as loaded.
    #[test]
    fn random_sequences_undo_exactly(steps in prop::collection::vec(
        prop_oneof![
            8 => (any::<u8>(), any::<u8>(), any::<u8>(), -6i8..30).prop_map(|(k, a, b, f)| Step::Cmd(k, a, b, f)),
            1 => Just(Step::Undo),
            1 => Just(Step::Redo),
        ], 1..14)) {
        let orig = common::synthetic();
        let mut ed = Editor::new(MovieDoc::open(orig.clone()).unwrap());
        for s in steps {
            match s {
                Step::Cmd(k, a, b, f) => {
                    if ed.doc().scene_count() == 0 && k % 11 != 0 {
                        continue;
                    }
                    let c = command(ed.doc(), k, a, b, f);
                    let _ = run_checked(&mut ed, c);
                }
                Step::Undo => { ed.undo(); }
                Step::Redo => { ed.redo(); }
            }
            prop_assert!(ed.doc().validate().is_empty(), "{:?}", ed.doc().validate());
        }
        let last = bytes(ed.doc());
        check_saved(&last);
        let mut n = 0;
        while ed.undo() {
            n += 1;
        }
        prop_assert!(bytes(ed.doc()) == orig, "undoing everything");
        for _ in 0..n {
            ed.redo();
        }
        prop_assert!(bytes(ed.doc()) == last, "redoing everything");
    }
}

#[test]
fn stored_slots_stay_cheap() {
    // undo snapshots of untouched scenes are chunk references
    let mut ed = Editor::new(MovieDoc::open(common::synthetic()).unwrap());
    ed.run(&mut SceneCommand::Move { from: 0, to: 1 }).unwrap();
    assert!(
        ed.doc()
            .scenes()
            .iter()
            .all(|s| matches!(s, SceneSlot::Stored(_)))
    );
}

/// [`Editor::follow`] tells where the scene at the cursor went, against a list of ids the
/// same operations are done on: run, undone, redone and amended.
#[test]
fn follow_tells_where_the_scene_went() {
    let mut start = Editor::new(MovieDoc::open(common::synthetic()).unwrap());
    while start.doc().scene_count() < 4 {
        start
            .run(&mut SceneCommand::Duplicate { scene: 0, at: 0 })
            .unwrap();
    }
    type Op = (SceneCommand, fn(&mut Vec<u32>, usize, usize));
    let mut ops: Vec<(Op, usize, usize)> = Vec::new();
    for a in 0..4 {
        ops.push((
            (SceneCommand::Remove { scene: a }, |v, a, _| {
                v.remove(a);
            }),
            a,
            0,
        ));
        ops.push(((SceneCommand::Title("t".into()), |_, _, _| {}), a, 0));
        for b in 0..4 {
            ops.push((
                (SceneCommand::Move { from: a, to: b }, |v, a, b| {
                    let s = v.remove(a);
                    v.insert(b, s);
                }),
                a,
                b,
            ));
            ops.push((
                (SceneCommand::Duplicate { scene: a, at: b }, |v, _, b| {
                    v.insert(b, 99)
                }),
                a,
                b,
            ));
        }
    }
    let ids = vec![0u32, 1, 2, 3];
    let check = |ed: &Editor, at: usize, before: &[u32], after: &[u32], what: &str| {
        let f = ed.follow();
        assert_eq!(f.from, Some(at), "{what}");
        assert_eq!(
            f.to,
            after.iter().position(|i| *i == before[at]),
            "{what} at {at}"
        );
        assert_eq!(f.arid, None);
    };
    let go = |ed: &mut Editor, at: usize| {
        ed.set_cursor(Cursor {
            scene: Some(at),
            frame: 1,
        })
    };
    for ((cmd, model), a, b) in &ops {
        let mut after = ids.clone();
        model(&mut after, *a, *b);
        for at in 0..4 {
            let mut ed = start.clone();
            go(&mut ed, at);
            let n = ed.undo_count();
            ed.run(&mut cmd.clone()).unwrap();
            let what = format!("{cmd:?}");
            check(&ed, at, &ids, &after, &what);
            if ed.undo_count() == n {
                continue; // it changed nothing
            }
            let at2 = at.min(after.len() - 1);
            go(&mut ed, at2);
            ed.undo();
            check(&ed, at2, &after, &ids, &format!("undo {what}"));
            go(&mut ed, at);
            ed.redo();
            check(&ed, at, &ids, &after, &format!("redo {what}"));
            // Amended by another: from the scenes as the step left them.
            for ((cmd2, model2), a2, b2) in &ops {
                let mut ed = start.clone();
                ed.amend(&mut cmd.clone()).unwrap();
                let mut after2 = ids.clone();
                model2(&mut after2, *a2, *b2);
                let at = ed.cursor().scene.unwrap();
                if after[at] == 99 {
                    continue;
                }
                ed.amend(&mut cmd2.clone()).unwrap();
                check(&ed, at, &after, &after2, &format!("{what}, {cmd2:?}"));
            }
        }
    }
}

/// A pack's background puts the pack's title in the movie's source list (as retail's
/// `FMergeGstSource` does), and the one its default sound is from: without them nothing
/// tells which packs the numbers mean. When one can't be listed, nothing changes.
#[test]
fn a_packs_background_names_the_pack() {
    let pack = |sid, title: &str| mm_content::ProductNames {
        sid,
        name: title.split('/').next().unwrap().into(),
        dir_name: title.split('/').next_back().unwrap().into(),
        registration: Some(title.into()),
    };
    let mut b = bkgd(1, "Cellar", true);
    b.tag.sid = 500;
    b.sound.as_mut().unwrap().tag.sid = 501;
    b.products = vec![pack(500, "Robot Pack/Robots"), pack(501, "Noises/NOISE")];
    let attic = || {
        let mut d = MovieDoc::new("m").unwrap();
        d.add_scene(0, &bkgd(1, "Attic", false)).unwrap();
        d
    };
    let named = [
        (500, "Robot Pack/Robots".to_string()),
        (501, "Noises/NOISE".to_string()),
    ];
    let mut d = attic();
    d.add_scene(1, &b).unwrap();
    assert_eq!(d.sources()[1..], named);
    let mut d = attic();
    d.set_background(0, &b, 1).unwrap();
    assert_eq!(d.sources()[1..], named);

    for (i, title) in [
        (0, "音楽/MUSIC".to_string()),
        (1, "音楽/MUSIC".into()),
        (1, format!("{}/LONG", "x".repeat(251))),
    ] {
        let mut b = b.clone();
        b.products[i].registration = Some(title);
        let mut d = attic();
        let before = d.to_bytes(&SaveOptions::default()).unwrap();
        for e in [d.add_scene(1, &b), d.set_background(0, &b, 1)] {
            let e = e.unwrap_err().to_string();
            assert!(e.contains("products.tsv"), "{e}");
        }
        assert!(d.to_bytes(&SaveOptions::default()).unwrap() == before);
    }
    // The sound's number is another pack's in this movie.
    let mut d = attic();
    let mut other = bkgd(1, "Cellar", false);
    other.tag.sid = 501;
    other.products = vec![pack(501, "Squeaks/SQUEAK")];
    d.add_scene(1, &other).unwrap();
    let e = d.add_scene(1, &b).unwrap_err().to_string();
    assert!(e.contains("Noises") && e.contains("Squeaks"), "{e}");
    assert_eq!((d.scene_count(), d.sources().len()), (2, 2));
}

/// The limits hold for what can be undone at every moment, also after they were lowered
/// with steps waiting to be redone: those all stay, and redoing them drops the oldest.
#[test]
fn redo_keeps_to_lowered_limits() {
    let ten = || {
        let mut ed = Editor::new(MovieDoc::open(common::synthetic()).unwrap());
        for i in 0..10 {
            ed.run(&mut SceneCommand::Title(format!("{i}"))).unwrap();
        }
        for _ in 0..8 {
            ed.undo();
        }
        ed
    };
    let mut ed = ten();
    ed.set_limits(3, usize::MAX);
    assert_eq!(ed.undo_count(), 2);
    let mut redone = 0;
    while ed.redo() {
        redone += 1;
        assert!(ed.undo_count() <= 3, "{} after {redone}", ed.undo_count());
    }
    assert_eq!((redone, ed.doc().title()), (8, "9"));
    while ed.undo() {}
    assert_eq!(ed.doc().title(), "6");

    // By size: the last step always stays.
    let mut ed = ten();
    ed.set_limits(100, 1);
    while ed.redo() {
        assert_eq!(ed.undo_count(), 1);
    }
    assert!(ed.undo() && !ed.undo());
    assert_eq!(ed.doc().title(), "8");
}
