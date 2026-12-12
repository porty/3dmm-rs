//! Actor editing against the sample movies (editor milestone M3). Needs `MM_MOVIES_DIR`
//! and `MM_CONTENT_DIR`; skipped when unset.

mod common;

use mm_edit::ActorEnv;
use mm_movie::MovieFile;
use mm_movie::file::ActorEventKind;
use mm_movie::play::actor::Placement;

fn library() -> Option<mm_content::Library> {
    let Some(dir) = common::env_dir("MM_CONTENT_DIR") else {
        eprintln!("MM_CONTENT_DIR not set (absolute); skipping");
        return None;
    };
    Some(mm_content::Library::open_dir(dir).unwrap())
}

/// New actors face the camera: `aevadd.ya = BKGD::BraRotYCamera()`, the yaw of the
/// camera's matrix from `BrMatrix34ToEuler`. Actors placed and never turned keep it.
#[test]
fn placement_yaw_is_the_cameras() {
    let (Some(samples), Some(lib)) = (common::samples(), library()) else {
        return;
    };
    let env = ActorEnv::new(&lib).unwrap();
    let (mut hits, mut total, mut near) = (0, 0, 0);
    for (name, bytes) in &samples {
        let (_, m) = MovieFile::from_bytes(bytes.clone()).unwrap();
        let doc = MovieDoc::open(bytes.clone()).unwrap();
        for s in &m.scenes {
            let Some(bkgd) = s.background() else { continue };
            let Ok(cams) = env.cameras(&doc, &bkgd) else {
                continue;
            };
            let yaws: Vec<u16> = cams
                .iter()
                .map(|c| {
                    let mut m = [0; 12];
                    for (i, v) in m.iter_mut().enumerate() {
                        *v = c.matrix.m[i / 3][i % 3].0;
                    }
                    Placement::camera_yaw(&m)
                })
                .collect();
            for a in &s.actors {
                for e in &a.events {
                    if let ActorEventKind::Add { rotation, .. } = e.kind
                        && rotation[0] == 0
                        && rotation[2] == 0
                        && a.route.len() == 1
                    {
                        total += 1;
                        if yaws.contains(&rotation[1]) {
                            hits += 1;
                        } else if yaws.iter().any(|&y| {
                            let d = y.wrapping_sub(rotation[1]);
                            !(4..=0xFFFC).contains(&d)
                        }) {
                            // An approximation of the camera's yaw would be off by a few
                            // units of the 16-bit angle.
                            near += 1;
                            eprintln!(
                                "{name} scene {} arid {}: ya {:#x} near {yaws:x?}",
                                s.chid, a.arid, rotation[1]
                            );
                        }
                    }
                }
            }
        }
    }
    eprintln!("{hits} of {total} single-point Add events face a camera exactly, {near} nearly");
    // The others were turned after placement.
    assert!(hits * 3 > total, "{hits} of {total}");
    assert_eq!(near, 0);
}

use mm_edit::MovieDoc;
use mm_movie::encode::{self, Format, Layout};
use mm_movie::file::{ActorFile, Xyz};
use mm_movie::play::actor::{ActorPlay, ActorSink, ActorSoundRequest, NoSounds};

struct Quiet;
impl ActorSink for Quiet {
    fn sound(&mut self, _: i32, _: ActorSoundRequest) {}
    fn material(&self, _: &mm_core::Tag) -> Option<std::sync::Arc<mm_movie::load::LoadedMaterial>> {
        None
    }
    fn warn(&mut self, _: String) {}
}

fn ggae(a: &ActorFile, layout: &Layout) -> Vec<u8> {
    encode::actor_events(&a.events, Format::RETAIL, layout).unwrap()
}

/// Rebuild single-frame actors of the samples (placed, then given an action, costumes,
/// a size or a squash) by running the same operations through the port, and compare
/// the event lists byte for byte, data order included.
#[test]
fn placed_actors_rebuild_byte_for_byte() {
    let (Some(samples), Some(lib)) = (common::samples(), library()) else {
        return;
    };
    let env = ActorEnv::new(&lib).unwrap();
    let (mut same, mut total) = (0, 0);
    for (name, bytes) in &samples {
        let mut doc = MovieDoc::open(bytes.clone()).unwrap();
        for si in 0..doc.scene_count() {
            let Ok(s) = doc.open_scene(si) else { continue };
            let s = s.clone();
            for ad in &s.actors {
                let a = &ad.actor;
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
                let Some(ActorEventKind::Add { offset, rotation }) =
                    a.events.first().map(|e| e.kind.clone())
                else {
                    continue;
                };
                if !simple || rotation[0] != 0 || rotation[2] != 0 || offset == Xyz::default() {
                    continue;
                }
                let Ok(body) = env.body(&doc, &a.template) else {
                    continue;
                };
                total += 1;
                let want = ggae(a, &ad.event_layout);
                // The user may have edited the first frame before or after the later
                // ones: try both.
                let results: Vec<_> = [false, true]
                    .into_iter()
                    .map(|later_first| replay(&body, a, offset, rotation, later_first))
                    .collect();
                if results.iter().any(|(b, _)| *b == want) {
                    same += 1;
                } else {
                    eprintln!("{name} scene {si} arid {}:", a.arid);
                    for e in &a.events {
                        eprintln!("   theirs {} {:?} {:?}", e.frame, e.rtel, e.kind);
                    }
                    for e in &results[1].1.events {
                        eprintln!("   ours   {} {:?} {:?}", e.frame, e.rtel, e.kind);
                    }
                }
            }
        }
    }
    // The others' histories include edits these operations can't express (recording
    // a path that turned out to be one point, for example).
    eprintln!("{same} of {total} placed actors rebuilt byte for byte");
    assert!(same * 2 > total, "{same} of {total}");
}

/// Place a new actor where `a` was placed and run the operations its events record.
fn replay(
    body: &std::sync::Arc<mm_movie::load::Body>,
    a: &ActorFile,
    offset: Xyz,
    rotation: [u16; 3],
    later_first: bool,
) -> (Vec<u8>, ActorFile) {
    let mut sink = Quiet;
    let mut ap = ActorPlay::new_actor(body.clone(), 0, a.arid);
    ap.goto_frame(a.first_frame, &mut sink);
    let mut point = offset;
    if body.is_text() {
        point.y -= 10 << 16;
    }
    let place = Placement {
        point,
        yaw: rotation[1],
        camera: [0; 12],
        hither: 0,
        yon: 0,
        exact: true,
    };
    ap.add_on_stage(&place, &NoSounds, &mut sink).unwrap();
    let mut evs: Vec<(usize, &mm_movie::file::ActorEvent)> =
        a.events.iter().enumerate().skip(1).collect();
    if later_first {
        evs.sort_by_key(|(_, e)| e.frame == a.first_frame);
    }
    for (i, e) in evs {
        if e.frame != a.first_frame {
            match e.kind {
                // Terminating events of a later frame: what deleting the path from the
                // next frame leaves (ACTR::FDelete).
                ActorEventKind::Freeze(_) => {
                    ap.goto_frame(e.frame + 1, &mut sink);
                    ap.delete_forward(false, &mut sink).unwrap();
                    continue;
                }
                ActorEventKind::Step(_) => continue,
                _ => {}
            }
        }
        ap.goto_frame(e.frame, &mut sink);
        let r = match &e.kind {
            ActorEventKind::Action { anid, cel } if i != 1 || (*anid, *cel) != (0, 0) => {
                ap.set_action(*anid, *cel, false, &NoSounds, &mut sink)
            }
            ActorEventKind::Remove => ap.remove_from_stage(&mut sink),
            ActorEventKind::Costume {
                set,
                cmid,
                custom,
                tag,
            } => ap.set_costume(*set, *tag, *cmid, *custom, &mut sink),
            ActorEventKind::Size(v) => ap.scale(*v, &mut sink),
            ActorEventKind::Pull(p) => ap.pull(p.x, p.y, p.z, &mut sink),
            _ => Ok(()),
        };
        r.unwrap();
    }
    let (ours, order) = ap.to_file(&mut sink);
    let layout = if order.windows(2).all(|w| w[0] < w[1]) {
        Layout::Index
    } else {
        Layout::Order(order)
    };
    (ggae(&ours, &layout), ours)
}

fn doc_bytes(doc: &MovieDoc) -> Vec<u8> {
    doc.to_bytes(&mm_edit::SaveOptions::default()).unwrap()
}

/// Edit actors of every sample (a size, a costume, a rotation, an action, leaving the
/// stage, deleting the rest of a path): each edit undoes and redoes to the same bytes,
/// and the result decodes, reopens unchanged and plays with no new warnings.
#[test]
fn sample_actor_edits_undo_save_and_play() {
    use mm_edit::{ActorCommand, ActorOp, Costume, Editor};
    let (Some(samples), Some(lib)) = (common::samples(), library()) else {
        return;
    };
    let env = ActorEnv::new(&lib).unwrap();
    let material = lib
        .entries_of(mm_content::EntryKind::Material)
        .next()
        .unwrap()
        .tag;
    let mut edited = 0;
    for (name, orig) in &samples {
        let mut ed = Editor::new(MovieDoc::open(orig.clone()).unwrap());
        let mut changed = false;
        for si in 0..ed.doc().scene_count() {
            let Ok(s) = ed.doc_mut().open_scene(si) else {
                continue;
            };
            let s = s.clone();
            let known = ed.doc().validate();
            for ad in s.actors.iter().take(2) {
                let a = &ad.actor;
                if env.body(ed.doc(), &a.template).is_err() {
                    continue;
                }
                let f = a.first_frame;
                let arid = a.arid;
                let ops = [
                    (
                        f,
                        ActorOp::Size {
                            arid,
                            factor: 0x14000,
                        },
                    ),
                    (
                        f,
                        ActorOp::Costume {
                            arid,
                            costume: Costume::Generic { set: 0, material },
                        },
                    ),
                    (
                        f,
                        ActorOp::Rotate {
                            arid,
                            x: 0,
                            y: 0x1000,
                            z: 0,
                            forward: true,
                        },
                    ),
                    (
                        f,
                        ActorOp::Action {
                            arid,
                            anid: 0,
                            cel: 1,
                            freeze: false,
                        },
                    ),
                    (f + 2, ActorOp::RemoveFromStage { arid }),
                    (f + 1, ActorOp::DeleteForward { arid, all: false }),
                ];
                for (frame, op) in ops {
                    if frame > s.last_frame {
                        continue;
                    }
                    let (before, depth) = (doc_bytes(ed.doc()), ed.undo_count());
                    let what = format!("{name} scene {si} {op:?} at {frame}");
                    match ed.run(&mut ActorCommand::new(&env, si, frame, op)) {
                        Ok(_) => {}
                        Err(e) if e.to_string().contains("not on stage") => continue,
                        Err(e) => panic!("{what}: {e}"),
                    }
                    let after = doc_bytes(ed.doc());
                    if ed.undo_count() == depth {
                        // a command that changes nothing records no step
                        assert!(after == before, "{what}: changed but not recorded");
                        continue;
                    }
                    // Retail's own files break some invariants (BONGO.3MM has an
                    // event out of route order): an edit may not add problems.
                    let problems: Vec<_> = ed
                        .doc()
                        .validate()
                        .into_iter()
                        .filter(|p| !known.contains(p))
                        .collect();
                    assert!(problems.is_empty(), "{what}: {problems:?}");
                    assert!(ed.undo());
                    assert!(doc_bytes(ed.doc()) == before, "{what}: undo");
                    assert!(ed.redo());
                    assert!(doc_bytes(ed.doc()) == after, "{what}: redo");
                    changed = true;
                    edited += 1;
                }
            }
            if changed {
                break; // one scene a movie keeps the test quick
            }
        }
        if !changed {
            continue;
        }
        let saved = doc_bytes(ed.doc());
        let (_, m) = MovieFile::from_bytes(saved.clone()).unwrap();
        assert!(m.warnings.is_empty(), "{name}: {:?}", m.warnings);
        let reopened = MovieDoc::open(saved.clone()).unwrap();
        assert!(doc_bytes(&reopened) == saved, "{name}: reopened");
        let load =
            |b: &[u8]| std::sync::Arc::new(mm_movie::Movie::load_bytes(&lib, b.to_vec()).unwrap());
        let (_, w0) = mm_edit::diff::playback_digests(load(orig));
        let (_, w) = mm_edit::diff::playback_digests(load(&saved));
        assert!(w <= w0, "{name}: {w} playback warnings (was {w0})");
        while ed.undo() {}
        assert!(doc_bytes(ed.doc()) == *orig, "{name}: undoing everything");
    }
    eprintln!("{edited} actor edits on the samples");
    assert!(edited > 0);
}
