//! Cut, copy and paste (milestone M10): actors, paths, text boxes and scenes, within a
//! movie and into another one (sounds, 3-D text and source titles carried along).
//! Every paste and cut undoes and redoes to the same saved bytes, keeps the invariants
//! and plays without warnings. Needs `MM_CONTENT_DIR` (and `MM_MOVIES_DIR` for the
//! sample test); skipped when unset.

mod common;

use std::sync::Arc;

use mm_content::{EntryKind, Library};
use mm_edit::clip::{COPY_OF, copy_name};
use mm_edit::diff::playback_digests;
use mm_edit::{
    ActorCommand, ActorEnv, ActorOp, BackgroundInfo, Clip, CutCommand, CutWhat, Editor, MovieDoc,
    PasteCommand, Pasted, PathCommand, PathInput, PathOp, PathPoint, Place, SaveOptions,
    SceneCommand, SoundCommand, SoundOp, SoundTarget, TextCommand, TextOp, TextTemplate,
};
use mm_movie::file::{ActorEventKind, ActorFile, SoundType, Xyz};
use mm_movie::{Movie, MovieFile};

const ONE: i32 = 0x10000;

fn library() -> Option<Library> {
    let Some(dir) = common::env_dir("MM_CONTENT_DIR") else {
        eprintln!("MM_CONTENT_DIR not set (absolute); skipping");
        return None;
    };
    Some(Library::open_dir(dir).unwrap())
}

fn bytes(doc: &MovieDoc) -> Vec<u8> {
    doc.to_bytes(&SaveOptions::default()).unwrap()
}

fn plays_clean(lib: &Library, b: &[u8]) {
    let (_, m) = MovieFile::from_bytes(b.to_vec()).unwrap();
    assert!(m.warnings.is_empty(), "{:?}", m.warnings);
    let reopened = MovieDoc::open(b.to_vec()).unwrap();
    assert!(bytes(&reopened) == b, "reopens to the same bytes");
    let movie = Arc::new(Movie::load_bytes(lib, b.to_vec()).unwrap());
    assert!(movie.warnings.is_empty(), "{:?}", movie.warnings);
    let (_, nwarn) = playback_digests(movie);
    assert_eq!(nwarn, 0, "playback warnings");
}

/// Run a command; check undo and redo by bytes, the invariants and playback.
fn run(lib: &Library, ed: &mut Editor, cmd: &mut dyn mm_edit::Command, what: &str) {
    let before = bytes(ed.doc());
    ed.run(cmd).unwrap_or_else(|e| panic!("{what}: {e}"));
    let after = bytes(ed.doc());
    assert!(after != before, "{what}: nothing changed");
    let problems = ed.doc().validate();
    assert!(problems.is_empty(), "{what}: {problems:?}");
    assert!(ed.undo());
    assert!(bytes(ed.doc()) == before, "{what}: undo");
    assert!(ed.redo());
    assert!(bytes(ed.doc()) == after, "{what}: redo");
    plays_clean(lib, &after);
}

fn actor(ed: &Editor, scene: usize, arid: i32) -> ActorFile {
    let s = ed.doc().scene(scene).unwrap();
    s.actors[s.actor_index(arid).unwrap()].actor.clone()
}

fn new_movie(lib: &Library, title: &str, bkgd: usize) -> Editor {
    let bkgd = lib.entries_of(EntryKind::Background).nth(bkgd).unwrap().tag;
    let bkgd = BackgroundInfo::from_library(lib, bkgd).unwrap();
    let mut ed = Editor::new(MovieDoc::new(title).unwrap());
    ed.run(&mut SceneCommand::Add {
        at: 0,
        background: bkgd,
        camera: 0,
    })
    .unwrap();
    ed.run(&mut SceneCommand::Extend {
        scene: 0,
        frame: 20,
    })
    .unwrap();
    ed
}

/// A walking actor that walked eight steps from frame 1; returns its arid.
fn walker(lib: &Library, env: &ActorEnv<'_>, ed: &mut Editor) -> i32 {
    let (template, anid) =
        lib.entries_of(EntryKind::Actor)
            .find_map(|e| {
                let b = env.body(ed.doc(), &e.tag).ok()?;
                let anid = b.template.actions.iter().position(|a| {
                    a.cels.len() > 2 && a.cels.iter().all(|c| c.distance > ONE / 2)
                })?;
                Some((e.tag, anid as i32))
            })
            .unwrap();
    let mut cmd = ActorCommand::new(
        env,
        0,
        1,
        ActorOp::Add {
            template,
            place: Place::At { x: 0, z: 0 },
        },
    );
    ed.run(&mut cmd).unwrap();
    let arid = cmd.arid.unwrap();
    ed.run(&mut ActorCommand::new(
        env,
        0,
        1,
        ActorOp::Action {
            arid,
            anid,
            cel: 0,
            freeze: false,
        },
    ))
    .unwrap();
    let (start, step) = ed.doc().actor_position(env, 0, 1, arid).unwrap();
    let step = step.unwrap();
    ed.run(&mut PathCommand::new(
        env,
        0,
        1,
        PathOp::Record {
            arid,
            input: PathInput::Points(vec![PathPoint {
                at: start.plus(Xyz::new(step * 3, 0, 8 * step)),
                hold: 0,
            }]),
            freeze: false,
            ground: true,
            rejoin: false,
            cycle: false,
        },
    ))
    .unwrap();
    arid
}

/// A WAVE of a short tone.
fn tone() -> Vec<u8> {
    let data: Vec<u8> = (0..4000)
        .map(|i| (128.0 + 60.0 * (i as f64 * 0.2).sin()) as u8)
        .collect();
    let mut w = Vec::new();
    w.extend_from_slice(b"RIFF");
    w.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
    w.extend_from_slice(b"WAVEfmt ");
    w.extend_from_slice(&16u32.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes());
    w.extend_from_slice(&11_025u32.to_le_bytes());
    w.extend_from_slice(&11_025u32.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes());
    w.extend_from_slice(&8u16.to_le_bytes());
    w.extend_from_slice(b"data");
    w.extend_from_slice(&(data.len() as u32).to_le_bytes());
    w.extend_from_slice(&data);
    w
}

#[test]
fn copy_name_keeps_copies() {
    assert_eq!(copy_name("Ben"), "Copy of Ben");
    assert_eq!(copy_name("Copy of Ben"), "Copy of Ben");
    assert!(COPY_OF.len() == 7);
}

#[test]
fn actors_paths_and_text_boxes_in_a_movie() {
    let Some(lib) = library() else { return };
    let env = ActorEnv::new(&lib).unwrap();
    let mut ed = new_movie(&lib, "Clips", 0);
    let a = walker(&lib, &env, &mut ed);
    let name = ed.doc().roll_call_entry(a).unwrap().name.clone();

    // Copy from frame 3 (the rest of the walk) and paste at frame 5.
    let clip = ed.doc().copy_actor(&env, 0, 3, a, false, false).unwrap();
    let Clip::Actor(c) = &clip else { panic!() };
    assert_eq!(c.name, format!("Copy of {name}"));
    let walked = actor(&ed, 0, a);
    assert_eq!(c.actor.route.len(), walked.route.len() - 2);
    let mut cmd = PasteCommand::new(Some(&env), 0, 5, clip.clone());
    run(&lib, &mut ed, &mut cmd, "paste actor");
    let Some(Pasted::Actor(b)) = cmd.pasted else {
        panic!()
    };
    assert_ne!(a, b);
    let copy = actor(&ed, 0, b);
    assert_eq!(copy.first_frame, 5);
    assert_eq!(ed.doc().roll_call_entry(b).unwrap().name, c.name);
    // The same walk from its new place: the same node-to-node distances.
    assert_eq!(copy.route.len(), c.actor.route.len());
    for (x, y) in copy.route.iter().zip(&c.actor.route) {
        assert_eq!(x.dwr, y.dwr);
    }
    // It lasts as long as the rest of the walk did.
    assert_eq!(
        copy.last_frame.unwrap() - copy.first_frame,
        walked.last_frame.unwrap() - 3
    );

    // The whole actor (Shift) from its first frame, pasted again: "Copy of" once.
    let clip = ed.doc().copy_actor(&env, 0, 5, b, true, false).unwrap();
    let Clip::Actor(c2) = &clip else { panic!() };
    assert_eq!(c2.name, c.name);
    let mut cmd = PasteCommand::new(Some(&env), 0, 2, clip);
    run(&lib, &mut ed, &mut cmd, "paste a copy");

    // A path: actor a's walk from frame 2 pasted onto the copy at frame 6.
    let clip = ed.doc().copy_actor(&env, 0, 2, a, false, true).unwrap();
    let Clip::Path(route) = &clip else { panic!() };
    assert_eq!(route.len(), walked.route.len() - 1);
    let before = actor(&ed, 0, b);
    let mut cmd = PasteCommand::new(Some(&env), 0, 6, clip.clone());
    cmd.onto = Some(b);
    run(&lib, &mut ed, &mut cmd, "paste path");
    let after = actor(&ed, 0, b);
    // Up to frame 6's node it is the same; then the pasted shape.
    let at = 1; // frame 6 is one node into the copy
    assert_eq!(after.route[..at], before.route[..at]);
    assert_eq!(after.route.len(), at + route.len());
    for k in 1..route.len() {
        let d = |r: &[mm_movie::file::RoutePoint], i: usize| {
            Xyz::new(
                r[i].xyz.x - r[i - 1].xyz.x,
                r[i].xyz.y - r[i - 1].xyz.y,
                r[i].xyz.z - r[i - 1].xyz.z,
            )
        };
        if k > 1 {
            assert_eq!(d(&after.route, at + k), d(route, k), "segment {k}");
        }
    }
    assert!(
        after
            .events
            .iter()
            .any(|e| e.rtel.irpt as usize == after.route.len() - 1
                && e.kind == ActorEventKind::Freeze(true))
    );
    // Without an actor to paste onto, a path is refused.
    let mut cmd = PasteCommand::new(Some(&env), 0, 6, clip);
    assert!(ed.run(&mut cmd).is_err());

    // A text box: typed, copied, pasted at frame 4 at the Studio's place.
    let mut cmd = TextCommand::new(
        0,
        1,
        TextOp::Add {
            rect: [20, 30, 220, 130],
            story: false,
        },
    );
    ed.run(&mut cmd).unwrap();
    let t = cmd.tbox.unwrap();
    ed.run(&mut TextCommand::new(
        0,
        1,
        TextOp::Text {
            tbox: t,
            range: None,
            text: "Hello, world".into(),
        },
    ))
    .unwrap();
    let clip = ed.doc().copy_text_box(0, t).unwrap();
    let mut cmd = PasteCommand::new(None, 0, 4, clip);
    run(&lib, &mut ed, &mut cmd, "paste text box");
    let Some(Pasted::TextBox(u)) = cmd.pasted else {
        panic!()
    };
    let s = ed.doc().scene(0).unwrap();
    let (orig, new) = (&s.tboxes[t].text_box, &s.tboxes[u].text_box);
    assert_eq!(new.rect, [177, 78, 377, 178]);
    assert_eq!(new.first_frame, 4);
    assert_eq!(new.text.text, orig.text.text);
    assert!(!new.story);

    // Cuts: the actor from frame 4 (off stage there), the text box (hidden), the scene.
    let mut cmd = CutCommand::new(
        Some(&env),
        0,
        4,
        CutWhat::Actor {
            arid: a,
            all: false,
        },
    );
    run(&lib, &mut ed, &mut cmd, "cut actor");
    assert!(matches!(cmd.clip, Some(Clip::Actor(_))));
    let cut = actor(&ed, 0, a);
    assert!(cut.events.iter().any(|e| e.kind == ActorEventKind::Remove));
    let mut cmd = CutCommand::new(None, 0, 6, CutWhat::TextBox(t));
    run(&lib, &mut ed, &mut cmd, "cut text box");
    assert_eq!(ed.doc().scene(0).unwrap().tboxes[t].text_box.end_frame, 6);
    // The cut actor pasted back.
    let mut cmd = PasteCommand::new(Some(&env), 0, 4, cmd_clip(&ed, &env, a));
    run(&lib, &mut ed, &mut cmd, "paste the cut");
    // A scene: copied, then pasted at the end (a duplicate with the same cast).
    let clip = ed.doc().copy_scene(Some(&env), 0).unwrap();
    let mut cmd = PasteCommand::new(Some(&env), 1, 0, clip);
    run(&lib, &mut ed, &mut cmd, "paste scene");
    assert_eq!(ed.doc().scene_count(), 2);
    assert_eq!(
        ed.doc().scene_arids(1).unwrap(),
        ed.doc().scene_arids(0).unwrap()
    );
    let mut cmd = CutCommand::new(Some(&env), 1, 0, CutWhat::Scene);
    run(&lib, &mut ed, &mut cmd, "cut scene");
    assert_eq!(ed.doc().scene_count(), 1);
}

fn cmd_clip(ed: &Editor, env: &ActorEnv<'_>, arid: i32) -> Clip {
    ed.doc().copy_actor(env, 0, 1, arid, true, false).unwrap()
}

#[test]
fn paste_into_another_movie() {
    let Some(lib) = library() else { return };
    let env = ActorEnv::new(&lib).unwrap();
    let mut a = new_movie(&lib, "From", 0);
    let walker_a = walker(&lib, &env, &mut a);
    // An imported sound on the walker, one in the scene, and a 3-D text actor.
    let mut cmd = SoundCommand::new(
        Some(&env),
        0,
        1,
        SoundOp::Import {
            name: "Tone".into(),
            sty: SoundType::Effect,
            file: tone().into(),
            pcm: false,
        },
    );
    a.run(&mut cmd).unwrap();
    let tone_tag = a.doc().sounds()[0].id;
    let tag = mm_core::Tag::new(mm_core::SID_USE_CRF, tone_tag.tag, tone_tag.number);
    for target in [
        SoundTarget::Actor {
            arid: walker_a,
            motion_match: false,
        },
        SoundTarget::Scene,
    ] {
        a.run(&mut SoundCommand::new(
            Some(&env),
            0,
            2,
            SoundOp::Add {
                target,
                sound: tag,
                looping: false,
                queue: false,
                volume: None,
                sty: None,
            },
        ))
        .unwrap();
    }
    let font = lib.entries_of(EntryKind::Font).next().unwrap().tag;
    let mut cmd = ActorCommand::new(
        &env,
        0,
        3,
        ActorOp::AddText {
            text: TextTemplate {
                text: "Hello".into(),
                shape: 1,
                font,
            },
            material: None,
            place: Place::default(),
        },
    );
    a.run(&mut cmd).unwrap();
    let text_a = cmd.arid.unwrap();
    // Saved and reopened, so the sound and the template are chunks of the file.
    let a = Editor::new(MovieDoc::open(bytes(a.doc())).unwrap());

    let mut b = new_movie(&lib, "To", 1);
    let _ = walker(&lib, &env, &mut b);
    let arid_lim = b.doc().arid_lim();

    // The walker with its sound.
    let clip = a
        .doc()
        .copy_actor(&env, 0, 1, walker_a, true, false)
        .unwrap();
    let Clip::Actor(c) = &clip else { panic!() };
    assert_eq!(c.carry.sounds.len(), 1);
    let mut cmd = PasteCommand::new(Some(&env), 0, 2, clip);
    run(&lib, &mut b, &mut cmd, "paste actor with sound");
    let Some(Pasted::Actor(w)) = cmd.pasted else {
        panic!()
    };
    assert_eq!(b.doc().sounds().len(), 1);
    assert_eq!(b.doc().sounds()[0].info.name, "Tone");
    let new_tag = b.doc().sounds()[0].id.number;
    assert!(actor(&b, 0, w).events.iter().any(|e| matches!(
        &e.kind,
        ActorEventKind::Sound(s) if s.tag.cno == new_tag && s.tag.sid == mm_core::SID_USE_CRF
    )));

    // The 3-D text: a new template in this movie with the same text.
    let clip = a
        .doc()
        .copy_actor(&env, 0, 3, text_a, false, false)
        .unwrap();
    let mut cmd = PasteCommand::new(Some(&env), 0, 1, clip);
    run(&lib, &mut b, &mut cmd, "paste 3-D text");
    let Some(Pasted::Actor(t)) = cmd.pasted else {
        panic!()
    };
    let tmpl = actor(&b, 0, t).template;
    assert_eq!(
        b.doc().text_template_info(&env, &tmpl).unwrap().text,
        "Hello"
    );

    // The whole scene: its actors get new arids above the movie's, the sound and the
    // template come along (again: the clip carries its own).
    let clip = a.doc().copy_scene(Some(&env), 0).unwrap();
    let sounds_before = b.doc().sounds().len();
    let lim = b.doc().arid_lim();
    let mut cmd = PasteCommand::new(Some(&env), 1, 0, clip);
    run(&lib, &mut b, &mut cmd, "paste scene");
    assert_eq!(b.doc().scene_count(), 2);
    let arids = b.doc().scene_arids(1).unwrap();
    assert!(arids.iter().all(|&x| x >= lim), "{arids:?} {lim}");
    assert_eq!(b.doc().sounds().len(), sounds_before + 1);
    assert!(b.doc().arid_lim() >= lim + a.doc().arid_lim());
    assert!(arid_lim < lim);
    for x in arids {
        assert!(b.doc().roll_call_entry(x).is_some());
    }
}

/// Every sample's first scene, and its first actor, pasted into a new movie: the
/// movie saves, reopens and plays without warnings.
#[test]
fn sample_scenes_and_actors_into_a_new_movie() {
    let (Some(samples), Some(lib)) = (common::samples(), library()) else {
        return;
    };
    let env = ActorEnv::new(&lib).unwrap();
    let (mut scenes, mut actors) = (0, 0);
    for (name, data) in &samples {
        let src = MovieDoc::open(data.clone()).unwrap();
        if src.scene_count() == 0 {
            continue;
        }
        let mut ed = new_movie(&lib, "Pasted", 0);
        let clip = match src.copy_scene(Some(&env), 0) {
            Ok(c) => c,
            Err(e) => {
                eprintln!("{name}: scene not copied: {e}");
                continue;
            }
        };
        let mut cmd = PasteCommand::new(Some(&env), 1, 0, clip);
        let before = bytes(ed.doc());
        ed.run(&mut cmd).unwrap_or_else(|e| panic!("{name}: {e}"));
        let after = bytes(ed.doc());
        assert!(
            ed.doc().validate().is_empty(),
            "{name}: {:?}",
            ed.doc().validate()
        );
        assert!(ed.undo());
        assert!(bytes(ed.doc()) == before, "{name}: undo");
        assert!(ed.redo());
        assert!(bytes(ed.doc()) == after, "{name}: redo");
        plays_clean(&lib, &after);
        scenes += 1;
        // Its first actor at its first frame into the new movie's first scene.
        let mut s = src.clone();
        let Ok(sd) = s.open_scene(0) else { continue };
        let Some(ad) = sd.actors.first() else {
            continue;
        };
        let (arid, frame) = (ad.actor.arid, ad.actor.first_frame);
        let clip = match src.copy_actor(&env, 0, frame, arid, true, false) {
            Ok(c) => c,
            Err(e) => {
                eprintln!("{name}: actor {arid} not copied: {e}");
                continue;
            }
        };
        let mut cmd = PasteCommand::new(Some(&env), 0, 1, clip);
        ed.run(&mut cmd)
            .unwrap_or_else(|e| panic!("{name} actor {arid}: {e}"));
        assert!(ed.doc().validate().is_empty(), "{name}");
        plays_clean(&lib, &bytes(ed.doc()));
        actors += 1;
    }
    eprintln!("pasted {scenes} sample scenes and {actors} actors into new movies");
    assert!(scenes > 0);
}

/// [`tone`] at another pitch.
fn tone_at(pitch: f64) -> Vec<u8> {
    tone()
        .iter()
        .enumerate()
        .map(|(i, &b)| {
            if i < 44 {
                b
            } else {
                (128.0 + 60.0 * (i as f64 * pitch).sin()) as u8
            }
        })
        .collect()
}

/// Import a tone named `name` (a pitch of its own) into the movie; returns its tag.
fn import(env: &ActorEnv<'_>, ed: &mut Editor, name: &str, pitch: f64) -> mm_core::Tag {
    let data = tone_at(pitch);
    let mut cmd = SoundCommand::new(
        Some(env),
        0,
        1,
        SoundOp::Import {
            name: name.into(),
            sty: SoundType::Effect,
            file: data.into(),
            pcm: false,
        },
    );
    ed.run(&mut cmd).unwrap();
    cmd.tag.unwrap()
}

/// Give actor `arid` the user sound `tag` at `frame`.
fn actor_sound(env: &ActorEnv<'_>, ed: &mut Editor, arid: i32, frame: i32, tag: mm_core::Tag) {
    ed.run(&mut SoundCommand::new(
        Some(env),
        0,
        frame,
        SoundOp::Add {
            target: SoundTarget::Actor {
                arid,
                motion_match: false,
            },
            sound: tag,
            looping: false,
            queue: false,
            volume: None,
            sty: None,
        },
    ))
    .unwrap();
}

/// The names of the user sounds actor `arid` of `scene` plays, as saved and reopened.
fn sound_names(b: &[u8], scene: usize, arid: i32) -> Vec<String> {
    let mut doc = MovieDoc::open(b.to_vec()).unwrap();
    let s = doc.open_scene(scene).unwrap().clone();
    let a = &s.actors[s.actor_index(arid).unwrap()].actor;
    a.events
        .iter()
        .filter_map(|e| match &e.kind {
            ActorEventKind::Sound(s) if s.tag.sid == mm_core::SID_USE_CRF => {
                Some(doc.user_sound(s.tag.cno).unwrap().info.name.clone())
            }
            _ => None,
        })
        .collect()
}

/// An actor with two different user sounds keeps both when pasted: each gets a chid of
/// its own in the scene (not both the lowest free one), into another movie and into its
/// own, and they are still both there once saved and reopened.
#[test]
fn pasted_actor_keeps_two_sounds() {
    let Some(lib) = library() else { return };
    let env = ActorEnv::new(&lib).unwrap();
    let mut a = new_movie(&lib, "Two sounds", 0);
    let w = walker(&lib, &env, &mut a);
    let one = import(&env, &mut a, "One", 0.2);
    let two = import(&env, &mut a, "Two", 0.35);
    actor_sound(&env, &mut a, w, 2, one);
    actor_sound(&env, &mut a, w, 4, two);
    let a = Editor::new(MovieDoc::open(bytes(a.doc())).unwrap());
    assert_eq!(sound_names(&bytes(a.doc()), 0, w), ["One", "Two"]);
    let clip = a.doc().copy_actor(&env, 0, 1, w, true, false).unwrap();

    let mut b = new_movie(&lib, "To", 1);
    let mut cmd = PasteCommand::new(Some(&env), 0, 1, clip.clone());
    run(&lib, &mut b, &mut cmd, "paste actor with two sounds");
    let Some(Pasted::Actor(p)) = cmd.pasted else {
        panic!()
    };
    let chids: Vec<u32> = actor(&b, 0, p)
        .events
        .iter()
        .filter_map(|e| match &e.kind {
            ActorEventKind::Sound(s) => Some(s.chid),
            _ => None,
        })
        .collect();
    assert_eq!(chids.len(), 2);
    assert_ne!(chids[0], chids[1]);
    assert_eq!(sound_names(&bytes(b.doc()), 0, p), ["One", "Two"]);

    // Into its own movie, whose scene uses both already: their chids there.
    let mut a = a;
    let mut cmd = PasteCommand::new(Some(&env), 0, 3, clip);
    run(&lib, &mut a, &mut cmd, "paste it back");
    let Some(Pasted::Actor(p)) = cmd.pasted else {
        panic!()
    };
    assert_eq!(sound_names(&bytes(a.doc()), 0, p), ["One", "Two"]);
}

/// A path clip with fewer than two points is refused, not a panic.
#[test]
fn short_paths_are_refused() {
    let Some(lib) = library() else { return };
    let env = ActorEnv::new(&lib).unwrap();
    let mut ed = new_movie(&lib, "Paths", 0);
    let w = walker(&lib, &env, &mut ed);
    let point = actor(&ed, 0, w).route[0];
    for route in [vec![], vec![point]] {
        let mut cmd = PasteCommand::new(Some(&env), 0, 2, Clip::Path(route));
        cmd.onto = Some(w);
        let e = ed.run(&mut cmd).unwrap_err().to_string();
        assert!(e.contains("nothing to paste"), "{e}");
    }
}

/// SPACE.3MM's scene 3 has music of a deleted sound (an `MSND` without data). The scene
/// still cuts, and pastes into another movie with that `MSND` as it is; so does an actor
/// given that sound, with all of its sound events (as retail does: docs/retail-testing.md).
#[test]
fn deleted_sounds_do_not_block_the_clipboard() {
    let Some(lib) = library() else { return };
    let Some(dir) = common::env_dir("MM_MOVIES_DIR") else {
        eprintln!("MM_MOVIES_DIR not set (absolute); skipping");
        return;
    };
    let Some(space) = common::file_ci(&dir, "SPACE.3MM") else {
        eprintln!("no SPACE.3MM in MM_MOVIES_DIR; skipping");
        return;
    };
    let env = ActorEnv::new(&lib).unwrap();
    let space = std::fs::read(space).unwrap();
    let mut src = Editor::new(MovieDoc::open(space).unwrap());
    let deleted: Vec<_> = src
        .doc()
        .sounds()
        .iter()
        .filter(|s| s.info.data.is_none())
        .map(|s| s.id.number)
        .collect();
    assert!(!deleted.is_empty(), "SPACE.3MM has a deleted sound");
    let mut cut = CutCommand::new(Some(&env), 3, 0, CutWhat::Scene);
    run(&lib, &mut src, &mut cut, "cut scene 3");
    let Some(Clip::Scene(c)) = &cut.clip else {
        panic!()
    };
    let gone: Vec<_> = c
        .carry
        .sounds
        .iter()
        .filter(|s| s.data.is_none())
        .map(|s| s.info.name.clone())
        .collect();
    assert_eq!(gone, ["Conquest.mid"]);

    let mut b = new_movie(&lib, "To", 1);
    let mut cmd = PasteCommand::new(Some(&env), 1, 0, cut.clip.clone().unwrap());
    run(&lib, &mut b, &mut cmd, "paste scene with a deleted sound");
    let saved = MovieDoc::open(bytes(b.doc())).unwrap();
    let s = saved
        .sounds()
        .iter()
        .find(|s| s.info.name == "Conquest.mid")
        .expect("the deleted sound came along");
    assert!(s.info.data.is_none());

    // The balloon of scene 3 with two sounds of the movie, one of them deleted since it
    // was copied (as a deleted effect can't be made here, the clip says so).
    src.undo();
    let balloon = 21;
    let mut ids = Vec::new();
    for (name, frame, pitch) in [("Kept", 5, 0.2), ("Deleted", 9, 0.35)] {
        let mut cmd = SoundCommand::new(
            Some(&env),
            3,
            1,
            SoundOp::Import {
                name: name.into(),
                sty: SoundType::Effect,
                file: tone_at(pitch).into(),
                pcm: false,
            },
        );
        src.run(&mut cmd).unwrap();
        let tag = cmd.tag.unwrap();
        src.run(&mut SoundCommand::new(
            Some(&env),
            3,
            frame,
            SoundOp::Add {
                target: SoundTarget::Actor {
                    arid: balloon,
                    motion_match: false,
                },
                sound: tag,
                looping: false,
                queue: false,
                volume: None,
                sty: None,
            },
        ))
        .unwrap();
        ids.push(tag.cno);
    }
    let mut cut = CutCommand::new(
        Some(&env),
        3,
        1,
        CutWhat::Actor {
            arid: balloon,
            all: true,
        },
    );
    src.run(&mut cut).unwrap();
    let mut clip = cut.clip.unwrap();
    let Clip::Actor(ac) = &mut clip else { panic!() };
    let d = ac
        .carry
        .sounds
        .iter_mut()
        .find(|s| s.cno == ids[1])
        .unwrap();
    d.data = None;
    d.info.invalid = true;
    let ac = ac.clone();
    let sounds = |a: &ActorFile, cno| {
        a.events
            .iter()
            .filter(|e| matches!(&e.kind, ActorEventKind::Sound(s) if s.tag.cno == cno && s.tag.sid == mm_core::SID_USE_CRF))
            .count()
    };
    assert_eq!(sounds(&ac.actor, ids[1]), 1);
    let user_events = ac
        .actor
        .events
        .iter()
        .filter(
            |e| matches!(&e.kind, ActorEventKind::Sound(s) if s.tag.sid == mm_core::SID_USE_CRF),
        )
        .count();
    let mut cmd = PasteCommand::new(Some(&env), 0, 1, clip.clone());
    run(&lib, &mut b, &mut cmd, "paste actor with a deleted sound");
    let Some(Pasted::Actor(p)) = cmd.pasted else {
        panic!()
    };
    let pasted = actor(&b, 0, p);
    let user_pasted = pasted
        .events
        .iter()
        .filter(
            |e| matches!(&e.kind, ActorEventKind::Sound(s) if s.tag.sid == mm_core::SID_USE_CRF),
        )
        .count();
    assert_eq!(
        user_pasted, user_events,
        "every sound event, the deleted one's too"
    );
    let saved = MovieDoc::open(bytes(b.doc())).unwrap();
    let d = saved
        .sounds()
        .iter()
        .find(|s| s.info.name == "Deleted")
        .expect("the deleted sound came along");
    assert!(d.info.data.is_none() && d.info.invalid);
    let mut names = sound_names(&bytes(b.doc()), 0, p);
    names.sort();
    assert_eq!(names, ["Deleted", "Kept"]);
}

/// Retail's `MVIE::_DoSndGarbageCollection` always drops, on closing, a deleted sound
/// (an `MSND` without data) that no scene uses any more; the save does the same. A
/// deleted sound still in use, and an unused sound with data, stay.
#[test]
fn save_drops_unused_deleted_sounds() {
    let Some(lib) = library() else { return };
    let Some(dir) = common::env_dir("MM_MOVIES_DIR") else {
        eprintln!("MM_MOVIES_DIR not set (absolute); skipping");
        return;
    };
    let Some(space) = common::file_ci(&dir, "SPACE.3MM") else {
        eprintln!("no SPACE.3MM in MM_MOVIES_DIR; skipping");
        return;
    };
    let env = ActorEnv::new(&lib).unwrap();
    let mut ed = Editor::new(MovieDoc::open(std::fs::read(space).unwrap()).unwrap());
    let names = |b: &[u8]| -> Vec<(String, bool)> {
        let mut v: Vec<_> = MovieDoc::open(b.to_vec())
            .unwrap()
            .sounds()
            .iter()
            .map(|s| (s.info.name.clone(), s.info.data.is_some()))
            .collect();
        v.sort();
        v
    };
    let conquest = ("Conquest.mid".to_string(), false);
    assert!(names(&bytes(ed.doc())).contains(&conquest), "in use: kept");

    // An imported sound nothing uses keeps its data and stays.
    import(&env, &mut ed, "Unused", 0.3);
    let unused = ("Unused".to_string(), true);
    let mut cut = CutCommand::new(Some(&env), 3, 0, CutWhat::Scene);
    ed.run(&mut cut).unwrap();
    let saved = bytes(ed.doc());
    let after = names(&saved);
    assert!(!after.contains(&conquest), "{after:?}");
    assert!(after.contains(&unused), "{after:?}");
    assert!(after.iter().all(|(_, data)| *data), "{after:?}");
    plays_clean(&lib, &saved);
}

/// Pasted into the movie it came from after undoing and redoing other edits: what is at
/// the clip's sound and template numbers, and the arids of its scene's cast, are used
/// only while they are still what the clip had.
#[test]
fn same_movie_paste_after_undo_checks_content() {
    let Some(lib) = library() else { return };
    let env = ActorEnv::new(&lib).unwrap();
    let mut ed = new_movie(&lib, "Undo", 0);
    let w = walker(&lib, &env, &mut ed);

    // A sound: copied with the actor, the import undone, another sound imported at the
    // same chunk number.
    let steps = ed.undo_count();
    let one = import(&env, &mut ed, "One", 0.2);
    actor_sound(&env, &mut ed, w, 2, one);
    let clip = ed.doc().copy_actor(&env, 0, 1, w, true, false).unwrap();
    while ed.undo_count() > steps {
        assert!(ed.undo());
    }
    let other = import(&env, &mut ed, "Other", 0.35);
    assert_eq!(other.cno, one.cno, "the same chunk number again");
    let mut cmd = PasteCommand::new(Some(&env), 0, 3, clip);
    run(&lib, &mut ed, &mut cmd, "paste after undo");
    let Some(Pasted::Actor(p)) = cmd.pasted else {
        panic!()
    };
    assert_eq!(sound_names(&bytes(ed.doc()), 0, p), ["One"]);

    // A 3-D text template: the text actor undone, another text made at its number.
    let font = lib.entries_of(EntryKind::Font).next().unwrap().tag;
    let add_text = |ed: &mut Editor, text: &str| {
        let mut cmd = ActorCommand::new(
            &env,
            0,
            2,
            ActorOp::AddText {
                text: TextTemplate {
                    text: text.into(),
                    shape: 1,
                    font,
                },
                material: None,
                place: Place::default(),
            },
        );
        ed.run(&mut cmd).unwrap();
        cmd.arid.unwrap()
    };
    let t = add_text(&mut ed, "Hello");
    let tmpl = actor(&ed, 0, t).template;
    let clip = ed.doc().copy_actor(&env, 0, 2, t, true, false).unwrap();
    assert!(ed.undo());
    let u = add_text(&mut ed, "Bye");
    assert_eq!(
        actor(&ed, 0, u).template,
        tmpl,
        "the same template number again"
    );
    let mut cmd = PasteCommand::new(Some(&env), 0, 2, clip);
    run(&lib, &mut ed, &mut cmd, "paste text after undo");
    let Some(Pasted::Actor(p)) = cmd.pasted else {
        panic!()
    };
    let pt = actor(&ed, 0, p).template;
    assert_ne!(pt, tmpl);
    assert_eq!(
        ed.doc().text_template_info(&env, &pt).unwrap().text,
        "Hello"
    );

    // A scene: copied with an actor, the actor undone, another actor (another template)
    // added with its arid.
    let mut ed = new_movie(&lib, "Undo scene", 0);
    let actors: Vec<_> = lib
        .entries_of(EntryKind::Actor)
        .take(2)
        .map(|e| e.tag)
        .collect();
    let add = |ed: &mut Editor, template| {
        let mut cmd = ActorCommand::new(
            &env,
            0,
            1,
            ActorOp::Add {
                template,
                place: Place::At { x: 0, z: 0 },
            },
        );
        ed.run(&mut cmd).unwrap();
        cmd.arid.unwrap()
    };
    let x = add(&mut ed, actors[0]);
    let clip = ed.doc().copy_scene(Some(&env), 0).unwrap();
    // Pasted now, the scene is a duplicate with the same cast.
    let mut cmd = PasteCommand::new(Some(&env), 1, 0, clip.clone());
    ed.run(&mut cmd).unwrap();
    assert_eq!(ed.doc().scene_arids(1).unwrap(), [x]);
    assert!(ed.undo());
    assert!(ed.undo());
    let y = add(&mut ed, actors[1]);
    assert_eq!(x, y, "the same arid again");
    let mut cmd = PasteCommand::new(Some(&env), 1, 0, clip);
    run(&lib, &mut ed, &mut cmd, "paste scene after undo");
    let arids = ed.doc().scene_arids(1).unwrap();
    assert_eq!(arids.len(), 1);
    assert_ne!(arids[0], y);
    assert_eq!(
        ed.doc().roll_call_entry(arids[0]).unwrap().template,
        actors[0]
    );
    assert_eq!(ed.doc().roll_call_entry(y).unwrap().template, actors[1]);
}
