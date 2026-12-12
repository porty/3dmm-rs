//! 3-D text actors (editor milestone M10): new and changed 3-D text templates, written as
//! retail writes them, with the roll call kept as `FChangeActrTdt` keeps it. Needs
//! `MM_CONTENT_DIR` (the sample tests also `MM_MOVIES_DIR`); skipped when unset.

mod common;

use std::sync::Arc;

use mm_chunky::{ChunkId, ChunkyFile};
use mm_content::{EntryKind, Library};
use mm_core::{ChildId, ChunkTag, SID_USE_CRF, Tag};
use mm_edit::diff::playback_digests;
use mm_edit::text3d::{SHAPE_COUNT, SHAPE_KEYS, TextTemplate};
use mm_edit::{
    ActorCommand, ActorEnv, ActorOp, BackgroundInfo, Editor, MovieDoc, Place, SaveOptions,
    SceneCommand,
};
use mm_movie::encode::{self, Format};
use mm_movie::file::{ActorEventKind, tags};
use mm_movie::tdt::TdtInfo;
use mm_movie::{Movie, MovieFile};

const TDT: ChunkTag = ChunkTag::new(b"TDT ");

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

/// Run a command; check undo and redo by bytes, and the invariants.
fn run(ed: &mut Editor, cmd: &mut dyn mm_edit::Command, what: &str) {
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
}

/// Play saved bytes: no load or playback warnings.
fn plays_clean(lib: &Library, b: &[u8]) -> usize {
    let (_, m) = MovieFile::from_bytes(b.to_vec()).unwrap();
    assert!(m.warnings.is_empty(), "{:?}", m.warnings);
    let movie = Arc::new(Movie::load_bytes(lib, b.to_vec()).unwrap());
    assert!(movie.warnings.is_empty(), "{:?}", movie.warnings);
    let (pics, nwarn) = playback_digests(movie);
    assert_eq!(nwarn, 0, "playback warnings");
    pics.len()
}

fn fonts(lib: &Library) -> Vec<Tag> {
    let mut v: Vec<Tag> = lib.entries_of(EntryKind::Font).map(|e| e.tag).collect();
    v.sort_by_key(|t| (t.sid, t.cno));
    v
}

fn new_movie(lib: &Library) -> Editor {
    let bkgd = lib.entries_of(EntryKind::Background).next().unwrap().tag;
    let bkgd = BackgroundInfo::from_library(lib, bkgd).unwrap();
    let mut ed = Editor::new(MovieDoc::new("3-D text").unwrap());
    ed.run(&mut SceneCommand::Add {
        at: 0,
        background: bkgd,
        camera: 0,
    })
    .unwrap();
    ed.run(&mut SceneCommand::Extend {
        scene: 0,
        frame: 30,
    })
    .unwrap();
    ed
}

/// The `TMPL` an `ACTR` of `arid` adopted in saved movie `f`.
fn text_tmpl(f: &ChunkyFile, arid: i32) -> Vec<ChunkId> {
    let mut out = Vec::new();
    for c in f.chunks_with_tag(tags::ACTR) {
        let d = f.data(c).unwrap();
        if i32::from_le_bytes(d[16..20].try_into().unwrap()) == arid
            && let Some(t) = f.child_by_chid(c.id, ChildId(0), tags::TMPL)
        {
            out.push(t.id);
        }
    }
    out
}

#[test]
fn text_actors_add_edit_delete() {
    let Some(lib) = library() else { return };
    let env = ActorEnv::new(&lib).unwrap();
    let fonts = fonts(&lib);
    assert!(fonts.len() >= 2, "fonts: {fonts:?}");
    let material = lib.entries_of(EntryKind::Material).nth(3).unwrap().tag;
    let mut ed = new_movie(&lib);

    // A new actor in every shape (the easel's default font, the product name).
    let mut arids = Vec::new();
    for shape in 0..SHAPE_COUNT {
        let text = TextTemplate {
            text: "3D Movie Maker".into(),
            shape,
            font: fonts[0],
        };
        let mut cmd = ActorCommand::new(
            &env,
            0,
            shape + 1,
            ActorOp::AddText {
                text: text.clone(),
                material: (shape % 2 == 1).then_some(material),
                place: Place::default(),
            },
        );
        run(&mut ed, &mut cmd, SHAPE_KEYS[shape as usize]);
        let arid = cmd.arid.unwrap();
        let s = ed.doc().scene(0).unwrap();
        let a = &s.actors[s.actor_index(arid).unwrap()].actor;
        let kinds: Vec<_> = a.events.iter().map(|e| e.kind.name()).collect();
        if shape % 2 == 1 {
            assert_eq!(kinds, ["add", "action", "freeze", "step", "costume"]);
            assert!(matches!(
                a.events[4].kind,
                ActorEventKind::Costume { set: 0, custom: false, tag, .. } if tag == material
            ));
        } else {
            assert_eq!(kinds, ["add", "action", "freeze", "step"]);
        }
        // A meter up (_GetNewOrigin for 3-D text: 10 units).
        let ActorEventKind::Add { offset, .. } = a.events[0].kind else {
            panic!()
        };
        let pt = env
            .placement(
                ed.doc(),
                &ed.doc().scene(0).unwrap().background().unwrap(),
                0,
                Place::default(),
            )
            .unwrap()
            .point;
        assert_eq!(offset.y, pt.y + (10 << 16));
        assert_eq!(a.template.sid, SID_USE_CRF);
        assert_eq!(a.template.cno.0, shape as u32, "lowest free TMPL number");
        assert_eq!(
            ed.doc().text_template_info(&env, &a.template).unwrap(),
            text
        );
        let rc = ed.doc().roll_call_entry(arid).unwrap();
        assert_eq!(
            (
                rc.name.as_str(),
                rc.ref_count,
                rc.browser_flags,
                rc.template
            ),
            ("3D Movie Maker", 1, 3, a.template)
        );
        arids.push(arid);
    }
    let saved = bytes(ed.doc());
    assert!(plays_clean(&lib, &saved) > 0);
    let f = ChunkyFile::from_bytes(saved.clone()).unwrap();
    for (shape, &arid) in arids.iter().enumerate() {
        let t = text_tmpl(&f, arid);
        assert_eq!(t.len(), 1);
        let c = f.get_id(t[0]).unwrap();
        assert_eq!(c.name.as_deref(), Some("3D Movie Maker"));
        assert_eq!(&*f.data(c).unwrap(), &mm_edit::text3d::template_data());
        let k = f.child_by_chid(t[0], ChildId(0), TDT).unwrap();
        let info = TdtInfo::load(&f, t[0]).unwrap();
        assert_eq!((info.shape, info.font), (shape as i32, fonts[0]));
        assert_eq!(
            &*f.data(k).unwrap(),
            &encode::tdt_header(&info, Format::RETAIL)
        );
    }
    // Reopened, it saves unchanged; rewriting every scene gives the same movie.
    let mut re = MovieDoc::open(saved.clone()).unwrap();
    assert!(bytes(&re) == saved);
    re.mark_scene_dirty(0).unwrap();
    assert!(diff(&saved, &bytes(&re)).is_empty());

    // Change the text of the first: a new template, a new roll-call entry and arid; the
    // old entry keeps a reference less (dropped on save at 0), the old template goes.
    let first = arids[0];
    let old_tag = ed.doc().roll_call_entry(first).unwrap().template;
    let mut cmd = ActorCommand::new(
        &env,
        0,
        3,
        ActorOp::EditText {
            arid: first,
            text: Some("Hello".into()),
            shape: None,
            font: Some(fonts[1]),
            material: None,
        },
    );
    run(&mut ed, &mut cmd, "change text");
    let new_arid = cmd.arid.unwrap();
    assert_eq!(new_arid, *arids.last().unwrap() + 1);
    let doc = ed.doc();
    assert_eq!(doc.roll_call_entry(first).unwrap().ref_count, 0);
    let rc = doc.roll_call_entry(new_arid).unwrap();
    assert_eq!(
        (rc.name.as_str(), rc.ref_count, rc.browser_flags),
        ("Hello", 1, 3)
    );
    assert_eq!(rc.template.cno.0, SHAPE_COUNT as u32);
    assert_ne!(rc.template, old_tag);
    let s = doc.scene(0).unwrap();
    assert!(s.actor_index(first).is_none());
    let info = doc.text_template_info(&env, &rc.template).unwrap();
    assert_eq!(
        (info.text.as_str(), info.shape, info.font),
        ("Hello", 0, fonts[1])
    );
    let saved = bytes(doc);
    plays_clean(&lib, &saved);
    let f = ChunkyFile::from_bytes(saved.clone()).unwrap();
    assert!(
        f.get_id(ChunkId::new(tags::TMPL, old_tag.cno)).is_none(),
        "collected"
    );
    let (_, m) = MovieFile::from_bytes(saved).unwrap();
    assert!(
        m.roll_call.iter().all(|e| e.arid != first),
        "dropped at 0 references"
    );

    // Only a material: the same arid and template, a costume event.
    let mut cmd = ActorCommand::new(
        &env,
        0,
        3,
        ActorOp::EditText {
            arid: new_arid,
            text: Some("Hello".into()),
            shape: Some(0),
            font: None,
            material: Some(material),
        },
    );
    run(&mut ed, &mut cmd, "material");
    assert_eq!(cmd.arid, Some(new_arid));
    assert_eq!(ed.doc().roll_call().len(), arids.len() + 1);

    // Text of only spaces deletes the actor.
    let mut cmd = ActorCommand::new(
        &env,
        0,
        3,
        ActorOp::EditText {
            arid: arids[1],
            text: Some("   ".into()),
            shape: None,
            font: None,
            material: None,
        },
    );
    run(&mut ed, &mut cmd, "blank text");
    assert!(ed.doc().scene(0).unwrap().actor_index(arids[1]).is_none());
    assert_eq!(ed.doc().roll_call_entry(arids[1]).unwrap().ref_count, 0);

    // Back from the roll call into a new scene: the template is shared.
    ed.run(&mut SceneCommand::Duplicate { scene: 0, at: 1 })
        .unwrap();
    let saved = bytes(ed.doc());
    plays_clean(&lib, &saved);
    let mut doc = MovieDoc::open(saved.clone()).unwrap();
    assert!(bytes(&doc) == saved);
    doc.mark_scene_dirty(0).unwrap();
    assert!(diff(&saved, &bytes(&doc)).is_empty());

    // Undo everything: the empty scene again.
    while ed.undo() {}
    assert!(ed.doc().text_template_info(&env, &old_tag).is_err());
}

#[test]
fn bad_text_is_refused() {
    let Some(lib) = library() else { return };
    let env = ActorEnv::new(&lib).unwrap();
    let font = fonts(&lib)[0];
    let mut ed = new_movie(&lib);
    let before = bytes(ed.doc());
    let bad = [
        TextTemplate {
            text: "   ".into(),
            shape: 0,
            font,
        },
        TextTemplate {
            text: "x".repeat(51),
            shape: 0,
            font,
        },
        TextTemplate {
            text: "ok".into(),
            shape: SHAPE_COUNT,
            font,
        },
        TextTemplate {
            text: "\u{4e2d}".into(),
            shape: 0,
            font,
        },
        TextTemplate {
            text: "ok".into(),
            shape: 0,
            font: Tag::new(2, ChunkTag::new(b"TDF "), mm_core::ChunkNumber(999)),
        },
        TextTemplate {
            text: "ok".into(),
            shape: 0,
            font: Tag::new(2, tags::TMPL, mm_core::ChunkNumber(0)),
        },
    ];
    for t in bad {
        let mut cmd = ActorCommand::new(
            &env,
            0,
            1,
            ActorOp::AddText {
                text: t.clone(),
                material: None,
                place: Place::default(),
            },
        );
        assert!(ed.run(&mut cmd).is_err(), "{t:?}");
        assert!(bytes(ed.doc()) == before);
    }
    // A material that isn't one.
    let mut cmd = ActorCommand::new(
        &env,
        0,
        1,
        ActorOp::AddText {
            text: TextTemplate {
                text: "ok".into(),
                shape: 0,
                font,
            },
            material: Some(font),
            place: Place::default(),
        },
    );
    assert!(ed.run(&mut cmd).is_err());
    assert!(bytes(ed.doc()) == before);
    // A 50-character text is fine.
    let mut cmd = ActorCommand::new(
        &env,
        0,
        1,
        ActorOp::AddText {
            text: TextTemplate {
                text: "M".repeat(50),
                shape: 2,
                font,
            },
            material: None,
            place: Place::default(),
        },
    );
    ed.run(&mut cmd).unwrap();
    plays_clean(&lib, &bytes(ed.doc()));
}

/// Every 3-D text template of the samples, made again from its text, shape and font
/// (`TDT::FWrite` as `MVIE::FInsTdt` writes it), and every sample 3-D text actor
/// changed to new text, undone and played.
#[test]
fn sample_text_templates_rebuild() {
    let (Some(samples), Some(lib)) = (common::samples(), library()) else {
        return;
    };
    let env = ActorEnv::new(&lib).unwrap();
    let (mut total, mut tmplf_same, mut tdt_same, mut checked) = (0, 0, 0, 0);
    let mut tdt_exact = 0;
    let mut edits = 0;
    for (name, orig) in &samples {
        let f = ChunkyFile::from_bytes(orig.clone()).unwrap();
        for c in f.chunks_with_tag(tags::TMPL) {
            let Ok(info) = TdtInfo::load(&f, c.id) else {
                continue;
            };
            total += 1;
            let text = c.name.clone().unwrap_or_default();
            let t = TextTemplate {
                text: text.clone(),
                shape: info.shape,
                font: info.font,
            };
            if f.data(c).unwrap()[..] == mm_edit::text3d::template_data() {
                tmplf_same += 1;
            }
            let k = f.child_by_chid(c.id, ChildId(0), TDT).unwrap();
            // TAG.pcrf (bytes 12..16) is a pointer in retail's memory; written as 0.
            let mut stored = f.data(k).unwrap().to_vec();
            let ours = encode::tdt_header(&t_info(&t), Format::RETAIL);
            if stored == ours {
                tdt_exact += 1;
            }
            stored[12..16].fill(0);
            if stored == ours {
                tdt_same += 1;
            }
            // The easel would let the user type it.
            let doc = MovieDoc::open(orig.clone()).unwrap();
            let tag = Tag::new(SID_USE_CRF, tags::TMPL, c.id.number);
            assert_eq!(doc.text_template_info(&env, &tag).unwrap(), t, "{name}");
            checked += 1;
        }
        // Change the first 3-D text actor of each scene that has one.
        let mut ed = Editor::new(MovieDoc::open(orig.clone()).unwrap());
        let (_, m) = MovieFile::from_bytes(orig.clone()).unwrap();
        let base_warnings = {
            let movie = Arc::new(Movie::load_bytes(&lib, orig.clone()).unwrap());
            playback_digests(movie).1
        };
        for (si, s) in m.scenes.iter().enumerate() {
            let Some(a) = s.actors.iter().find(|a| a.template.sid == SID_USE_CRF) else {
                continue;
            };
            let frame = a.first_frame;
            let mut cmd = ActorCommand::new(
                &env,
                si,
                frame,
                ActorOp::EditText {
                    arid: a.arid,
                    text: Some(format!("Scene {si}")),
                    shape: Some(1),
                    font: None,
                    material: None,
                },
            );
            run(&mut ed, &mut cmd, &format!("{name} scene {si}"));
            edits += 1;
        }
        let saved = bytes(ed.doc());
        let (_, re) = MovieFile::from_bytes(saved.clone()).unwrap();
        assert!(re.warnings.is_empty(), "{name}: {:?}", re.warnings);
        let movie = Arc::new(Movie::load_bytes(&lib, saved.clone()).unwrap());
        assert!(
            playback_digests(movie).1 <= base_warnings,
            "{name}: new warnings"
        );
        assert!(
            bytes(&MovieDoc::open(saved.clone()).unwrap()) == saved,
            "{name}"
        );
        while ed.undo() {}
        assert!(bytes(ed.doc()) == *orig, "{name}: undo all");
    }
    eprintln!(
        "{total} sample 3-D text templates: {tmplf_same} TMPL and {tdt_same} TDT chunks \
         rebuilt byte for byte ({tdt_exact} TDT with TAG.pcrf too), {checked} read back; \
         {edits} text changes"
    );
    assert_eq!(tdt_same, total);
    assert!(tmplf_same + 2 >= total);
}

fn diff(a: &[u8], b: &[u8]) -> Vec<mm_edit::Difference> {
    let a = ChunkyFile::from_bytes(a.to_vec()).unwrap();
    let b = ChunkyFile::from_bytes(b.to_vec()).unwrap();
    mm_edit::semantic_diff(&a, &b).unwrap()
}

fn t_info(t: &TextTemplate) -> TdtInfo {
    TdtInfo {
        shape: t.shape,
        font: t.font,
    }
}

/// Sample 3-D text actors placed and then given actions, materials, sizes or squashes at
/// their first frame, made again by `AddText` and the same operations in the sample
/// movie: the new actor's events equal the original's byte for byte (data order
/// included), and its template the original's.
#[test]
fn sample_text_actors_rebuild() {
    let (Some(samples), Some(lib)) = (common::samples(), library()) else {
        return;
    };
    let env = ActorEnv::new(&lib).unwrap();
    let (mut total, mut same, mut candidates) = (0, 0, 0);
    for (name, orig) in &samples {
        let doc = MovieDoc::open(orig.clone()).unwrap();
        for si in 0..doc.scene_count() {
            let mut doc = MovieDoc::open(orig.clone()).unwrap();
            let Ok(s) = doc.open_scene(si) else { continue };
            let s = s.clone();
            for ad in &s.actors {
                let a = &ad.actor;
                if a.template.sid != SID_USE_CRF {
                    continue;
                }
                candidates += 1;
                let Some(ActorEventKind::Add { offset, rotation }) =
                    a.events.first().map(|e| e.kind.clone())
                else {
                    continue;
                };
                let simple = a.route.len() == 1
                    && a.events.iter().all(|e| {
                        let later = matches!(
                            e.kind,
                            ActorEventKind::Remove
                                | ActorEventKind::Freeze(true)
                                | ActorEventKind::Step(0)
                        );
                        (later || (e.frame == a.first_frame && e.rtel == Default::default()))
                            && matches!(
                                e.kind,
                                ActorEventKind::Add { .. }
                                    | ActorEventKind::Action { .. }
                                    | ActorEventKind::Freeze(_)
                                    | ActorEventKind::Step(_)
                                    | ActorEventKind::Costume { .. }
                                    | ActorEventKind::Size(_)
                                    | ActorEventKind::Pull(_)
                                    | ActorEventKind::Remove
                            )
                    });
                let Some(bkgd) = s.background() else { continue };
                let camera = s.camera_at(a.first_frame);
                let Ok(pl) = env.placement(
                    &doc,
                    &bkgd,
                    camera,
                    Place::At {
                        x: offset.x,
                        z: offset.z,
                    },
                ) else {
                    continue;
                };
                if !simple || rotation != [0, pl.yaw, 0] || offset.x == 0 && offset.z == 0 {
                    continue;
                }
                total += 1;
                let text = doc.text_template_info(&env, &a.template).unwrap();
                let mut d = doc.clone();
                let arid = d
                    .actor_op(
                        &env,
                        si,
                        a.first_frame,
                        &ActorOp::AddText {
                            text: text.clone(),
                            material: None,
                            place: Place::At {
                                x: offset.x,
                                z: offset.z,
                            },
                        },
                    )
                    .unwrap();
                // Placed higher or lower: the place tool's drag (FMoveRoute of the subroute).
                let dy = offset.y.wrapping_sub(10 << 16);
                if dy != 0 {
                    let op = mm_edit::PathOp::Move {
                        arid,
                        delta: mm_movie::file::Xyz::new(0, dy, 0),
                        scope: mm_movie::play::actor::MoveScope::Subroute,
                        ground: false,
                        orient: false,
                    };
                    d.path_op(&env, si, a.first_frame, &op).unwrap();
                }
                for e in a.events.iter().skip(1) {
                    let f = e.frame;
                    let op = match e.kind {
                        ActorEventKind::Freeze(_) if f != a.first_frame => {
                            Some((f + 1, ActorOp::DeleteForward { arid, all: false }))
                        }
                        ActorEventKind::Remove => Some((f, ActorOp::RemoveFromStage { arid })),
                        ActorEventKind::Action { anid, cel } if (anid, cel) != (0, 0) => Some((
                            f,
                            ActorOp::Action {
                                arid,
                                anid,
                                cel,
                                freeze: false,
                            },
                        )),
                        ActorEventKind::Costume { set, tag, .. } => Some((
                            f,
                            ActorOp::Costume {
                                arid,
                                costume: mm_edit::Costume::Generic { set, material: tag },
                            },
                        )),
                        ActorEventKind::Size(v) => Some((f, ActorOp::Size { arid, factor: v })),
                        ActorEventKind::Pull(p) => Some((
                            f,
                            ActorOp::Stretch {
                                arid,
                                x: p.x,
                                y: p.y,
                                z: p.z,
                            },
                        )),
                        _ => None,
                    };
                    if let Some((frame, op)) = op {
                        d.actor_op(&env, si, frame, &op).unwrap();
                    }
                }
                let s2 = d.scene(si).unwrap();
                let ours = &s2.actors[s2.actor_index(arid).unwrap()];
                // AEVCOST.cmid of a material is uninitialised in retail (the easel's
                // TrashVar'd GMS.cmid); written as 0.
                let enc = |x: &mm_edit::ActorDoc| {
                    let mut ev = x.actor.events.clone();
                    for e in &mut ev {
                        if let ActorEventKind::Costume {
                            cmid,
                            custom: false,
                            ..
                        } = &mut e.kind
                        {
                            *cmid = 0;
                        }
                    }
                    encode::actor_events(&ev, Format::RETAIL, &x.event_layout).unwrap()
                };
                let new_text = d.text_template_info(&env, &ours.actor.template).unwrap();
                if enc(ours) == enc(ad) && new_text == text {
                    same += 1;
                } else {
                    eprintln!("{name} scene {si} arid {}:", a.arid);
                    for e in &a.events {
                        eprintln!("   theirs {} {:?}", e.frame, e.kind);
                    }
                    for e in &ours.actor.events {
                        eprintln!("   ours   {} {:?}", e.frame, e.kind);
                    }
                }
            }
        }
    }
    eprintln!(
        "{candidates} sample 3-D text actors; {total} placed with first-frame edits only; \
         {same} rebuilt byte for byte"
    );
    assert!(same * 2 >= total, "{same} of {total}");
}

/// Changing the text takes a new arid as adding does: never one an actor of the scene
/// has, even when the roll call (corrupt: an entry missing) doesn't list it.
#[test]
fn edit_text_arid_not_taken_in_the_scene() {
    let Some(lib) = library() else { return };
    let env = ActorEnv::new(&lib).unwrap();
    let font = fonts(&lib)[0];
    let mut ed = new_movie(&lib);
    let mut arids = Vec::new();
    for word in ["one", "two"] {
        let mut cmd = ActorCommand::new(
            &env,
            0,
            1,
            ActorOp::AddText {
                text: TextTemplate {
                    text: word.into(),
                    shape: 0,
                    font,
                },
                material: None,
                place: Place::default(),
            },
        );
        ed.run(&mut cmd).unwrap();
        arids.push(cmd.arid.unwrap());
    }
    // The second actor's roll-call entry gone: the next arid is the second actor's.
    let mut d = mm_chunky::ChunkyDoc::from_bytes(bytes(ed.doc())).unwrap();
    let mvie = d.chunks_with_tag(tags::MVIE).next().unwrap().0;
    let gst = d
        .get(mvie)
        .unwrap()
        .kids
        .iter()
        .find(|k| k.chid == ChildId(0) && k.id.tag == tags::GST)
        .unwrap()
        .id;
    let mut rc = ed.doc().roll_call().to_vec();
    rc.retain(|e| e.arid != arids[1]);
    let data = encode::roll_call(&rc, Format::RETAIL).unwrap();
    d.replace_data(gst, mm_chunky::ChunkData::Raw(data))
        .unwrap();
    let mut doc = MovieDoc::open(d.to_bytes().unwrap()).unwrap();
    assert_eq!(doc.arid_lim(), arids[1]);
    let op = ActorOp::EditText {
        arid: arids[0],
        text: Some("three".into()),
        shape: None,
        font: None,
        material: None,
    };
    let e = doc.actor_op(&env, 0, 1, &op).unwrap_err();
    assert!(e.to_string().contains("no free actor id"), "{e}");
}

/// Typing amended into one step: the same file as one `EditText` from the first text to
/// the last, however many texts came between, with everything on the actor kept.
#[test]
fn amended_typing_equals_one_edit() {
    let Some(lib) = library() else { return };
    let env = ActorEnv::new(&lib).unwrap();
    let fonts = fonts(&lib);
    let material = lib.entries_of(EntryKind::Material).nth(3).unwrap().tag;
    let mut one = new_movie(&lib);
    let mut add = ActorCommand::new(
        &env,
        0,
        1,
        ActorOp::AddText {
            text: TextTemplate {
                text: "Hello".into(),
                shape: 2,
                font: fonts[0],
            },
            material: Some(material),
            place: Place::default(),
        },
    );
    one.run(&mut add).unwrap();
    let arid = add.arid.unwrap();
    for op in [
        ActorOp::Action {
            arid,
            anid: 3,
            cel: 0,
            freeze: false,
        },
        ActorOp::Rename {
            arid,
            name: "Sign".into(),
        },
        ActorOp::Size {
            arid,
            factor: 0x18000,
        },
    ] {
        one.run(&mut ActorCommand::new(&env, 0, 5, op)).unwrap();
    }
    // A saved movie reopened: the scene is stored until it is edited.
    let mut one = Editor::new(MovieDoc::open(bytes(one.doc())).unwrap());
    one.set_cursor(mm_edit::Cursor {
        scene: Some(0),
        frame: 5,
    });
    let start = bytes(one.doc());
    let events = |ed: &Editor, arid: i32| {
        let mut d = ed.doc().clone();
        let s = d.open_scene(0).unwrap();
        let a = &s.actors[s.actor_index(arid).unwrap()].actor;
        (a.events.clone(), a.route.clone())
    };
    let kept = events(&one, arid);
    let mut many = one.clone();
    let edit = |t: &str| ActorOp::EditText {
        arid,
        text: Some(t.into()),
        shape: None,
        font: None,
        material: None,
    };
    let mut new = None;
    for t in ["Hell", "Hel", "\u{3b1}", "Help", "Help!", &"x".repeat(51)] {
        let was = bytes(many.doc());
        let mut cmd = ActorCommand::new(&env, 0, 5, edit(t));
        match many.amend(&mut cmd) {
            Ok(_) => {
                assert_eq!(*new.get_or_insert(cmd.arid), cmd.arid, "one new arid");
                assert_eq!(many.doc().roll_call().len(), 2);
            }
            // The last good text stays, and the step with it.
            Err(_) => {
                assert!(bytes(many.doc()) == was && many.step_is_open(), "{t}");
            }
        }
    }
    let new = new.flatten().unwrap();
    one.run(&mut ActorCommand::new(&env, 0, 5, edit("Help!")))
        .unwrap();
    let end = bytes(one.doc());
    assert!(bytes(many.doc()) == end, "not what one edit makes");
    assert_eq!(many.undo_count(), 1);
    assert_eq!(many.doc().arid_lim(), one.doc().arid_lim());
    assert_eq!(events(&many, new), kept, "its events and path");
    assert_eq!(many.doc().roll_call_entry(new).unwrap().name, "Help!");
    plays_clean(&lib, &end);
    assert!(many.undo());
    assert!(bytes(many.doc()) == start);
    assert!(!many.is_modified());
    assert!(many.redo());
    assert!(bytes(many.doc()) == end);
    // Back to the first text: nothing happened.
    many.undo();
    for t in ["Hellos", "Hello"] {
        many.amend(&mut ActorCommand::new(&env, 0, 5, edit(t)))
            .unwrap();
    }
    assert!(bytes(many.doc()) == start);
    assert!(!many.is_modified() && !many.can_undo() && many.can_redo());
}
