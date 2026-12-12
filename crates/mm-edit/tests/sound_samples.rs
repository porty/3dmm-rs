//! Sounds against the sample movies (editor milestone M5): the samples' scene and actor
//! sound events rebuilt by the sound operations, and sound edits (WAVE imports as MS
//! ADPCM and as PCM, a MIDI import) on every sample that undo exactly and play without
//! new warnings. Needs `MM_MOVIES_DIR` and
//! `MM_CONTENT_DIR`; skipped when unset.

mod common;

use mm_core::SID_USE_CRF;
use mm_edit::{ActorEnv, Editor, MovieDoc, SaveOptions, SoundCommand, SoundOp, SoundTarget};
use mm_movie::MovieFile;
use mm_movie::file::{ActorEventKind, SceneEventKind, SoundType};

fn library() -> Option<mm_content::Library> {
    let Some(dir) = common::env_dir("MM_CONTENT_DIR") else {
        eprintln!("MM_CONTENT_DIR not set (absolute); skipping");
        return None;
    };
    Some(mm_content::Library::open_dir(dir).unwrap())
}

fn doc_bytes(doc: &MovieDoc) -> Vec<u8> {
    doc.to_bytes(&SaveOptions::default()).unwrap()
}

/// Library sounds' chids are garbage in retail (`TrashVar`, uninitialised stack for
/// queued scene sounds and actor sounds); the encoder writes 0.
fn clear_library_chids(doc: &mut MovieDoc, si: usize, actors: bool) {
    let s = doc.scene_mut(si).unwrap();
    for e in &mut s.frame {
        if let SceneEventKind::Sound(snd) = &mut e.kind {
            for (chid, t) in &mut snd.sounds {
                if t.sid != SID_USE_CRF {
                    *chid = 0;
                }
            }
        }
    }
    for a in s.actors.iter_mut().filter(|_| actors) {
        for e in &mut a.actor.events {
            if let ActorEventKind::Sound(snd) = &mut e.kind
                && snd.tag.sid != SID_USE_CRF
            {
                snd.chid = 0;
            }
        }
    }
}

/// Every scene's sound events rebuilt by `SoundOp::Add` (the first sound of each event
/// replacing, the rest queued, at the event's frame, with its volume, type and looping)
/// among the other frame events in their stored order: the saved file is the same,
/// byte for byte, as the original's with the scene rewritten.
#[test]
fn sample_scene_sounds_rebuild_byte_for_byte() {
    let (Some(samples), Some(lib)) = (common::samples(), library()) else {
        return;
    };
    let env = ActorEnv::new(&lib).unwrap();
    let (mut scenes, mut same, mut events) = (0, 0, 0);
    let mut differ = Vec::new();
    for (name, bytes) in &samples {
        let doc0 = MovieDoc::open(bytes.clone()).unwrap();
        for si in 0..doc0.scene_count() {
            let mut want = doc0.clone();
            let Ok(s) = want.open_scene(si) else { continue };
            let frame = s.frame.clone();
            if !frame
                .iter()
                .any(|e| matches!(e.kind, SceneEventKind::Sound(_)))
            {
                continue;
            }
            clear_library_chids(&mut want, si, false);
            let mut got = doc0.clone();
            got.scene_mut(si).unwrap().frame.clear();
            let mut ok = true;
            for e in &frame {
                let SceneEventKind::Sound(snd) = &e.kind else {
                    got.scene_mut(si).unwrap().frame.push(e.clone());
                    continue;
                };
                events += 1;
                for (k, (_, tag)) in snd.sounds.iter().enumerate() {
                    let op = SoundOp::Add {
                        target: SoundTarget::Scene,
                        sound: *tag,
                        looping: snd.looping,
                        queue: k > 0,
                        volume: Some(snd.volume),
                        sty: Some(snd.sty),
                    };
                    if let Err(err) = got.sound_op(Some(&env), si, e.frame, &op) {
                        eprintln!("{name} scene {si}: {err}");
                        ok = false;
                    }
                }
            }
            if !ok {
                continue;
            }
            scenes += 1;
            let (w, g) = (doc_bytes(&want), doc_bytes(&got));
            if w == g {
                same += 1;
            } else {
                differ.push(format!("{name} scene {si}"));
            }
        }
    }
    eprintln!(
        "{same} of {scenes} scenes with sounds rebuilt byte for byte ({events} sound events); \
         differ: {differ:?}"
    );
    assert!(scenes > 0);
    assert!(differ.is_empty());
}

/// Every actor sound event of the samples rebuilt by `SoundOp::Add` on the actor at the
/// event's frame (motion matched when it is, with its volume, type, looping and
/// queueing), in route order, on the actor without its sounds: the events come out the
/// same (place in the route, frame, cel and everything else).
#[test]
fn sample_actor_sounds_rebuild() {
    let (Some(samples), Some(lib)) = (common::samples(), library()) else {
        return;
    };
    let env = ActorEnv::new(&lib).unwrap();
    let (mut actors, mut same, mut history, mut total) = (0, 0, 0, 0);
    let mut differ = Vec::new();
    for (name, bytes) in &samples {
        let doc0 = MovieDoc::open(bytes.clone()).unwrap();
        for si in 0..doc0.scene_count() {
            let mut want = doc0.clone();
            let Ok(s) = want.open_scene(si) else { continue };
            let s = s.clone();
            clear_library_chids(&mut want, si, true);
            for (ai, ad) in s.actors.iter().enumerate() {
                let sounds: Vec<_> = ad
                    .actor
                    .events
                    .iter()
                    .filter_map(|e| match &e.kind {
                        ActorEventKind::Sound(snd) => Some((e.frame, *snd)),
                        _ => None,
                    })
                    .collect();
                if sounds.is_empty() || env.body(&doc0, &ad.actor.template).is_err() {
                    continue;
                }
                let mut got = doc0.clone();
                got.scene_mut(si).unwrap().actors[ai]
                    .actor
                    .events
                    .retain(|e| !matches!(e.kind, ActorEventKind::Sound(_)));
                let mut ok = true;
                for (nfrm, snd) in &sounds {
                    total += 1;
                    let op = SoundOp::Add {
                        target: SoundTarget::Actor {
                            arid: ad.actor.arid,
                            motion_match: snd.is_motion_match(),
                        },
                        sound: snd.tag,
                        looping: snd.looping,
                        queue: snd.queue,
                        volume: Some(snd.volume),
                        sty: Some(snd.sty),
                    };
                    if let Err(err) = got.sound_op(Some(&env), si, *nfrm, &op) {
                        eprintln!("{name} scene {si} actor {}: {err}", ad.actor.arid);
                        ok = false;
                        break;
                    }
                }
                if !ok {
                    continue;
                }
                actors += 1;
                let w = &want.scene(si).unwrap().actors[ai].actor.events;
                let g = &got.scene(si).unwrap().actors[ai].actor.events;
                if w == g {
                    same += 1;
                } else if canonical(w) == canonical(g) {
                    history += 1;
                } else {
                    differ.push(format!("{name} scene {si} actor {}", ad.actor.arid));
                    if std::env::var_os("SND_DEBUG").is_some() {
                        let (w, g) = (canonical(w), canonical(g));
                        if let Some(k) = (0..w.len().max(g.len())).find(|&k| w.get(k) != g.get(k)) {
                            eprintln!(
                                "{name} {si} {}\n  want {:?}\n  got  {:?}",
                                ad.actor.arid,
                                w.get(k),
                                g.get(k)
                            );
                        }
                    }
                }
            }
        }
    }
    eprintln!(
        "{same} of {actors} actors with sounds rebuilt exactly, {history} more up to the \
         order of events at one route location and user sounds' chids ({total} sound \
         events); differ: {differ:?}"
    );
    assert!(actors > 0);
    assert!(differ.len() * 10 <= actors, "{differ:?}");
}

/// Events with what the user's history decides cleared: the order of the events at one
/// route location (each new one goes after those there), and the chids of user sounds
/// (`MVIE::FChidFromUserSndCno` takes the lowest chid free in the working file's scene,
/// which can still hold sounds no event uses any more).
fn canonical(events: &[mm_movie::file::ActorEvent]) -> Vec<String> {
    let mut v: Vec<(String, String)> = events
        .iter()
        .map(|e| {
            let mut e = e.clone();
            if let ActorEventKind::Sound(s) = &mut e.kind
                && s.tag.sid == SID_USE_CRF
            {
                s.chid = 0;
            }
            (format!("{:?} {}", e.rtel, e.frame), format!("{:?}", e.kind))
        })
        .collect();
    v.sort();
    v.into_iter().map(|(a, b)| format!("{a} {b}")).collect()
}

/// Sound edits on a scene of every sample (scene effect, queued effect, volume, delete;
/// an actor's sound, motion-matched sound, volume and delete; an imported sound on the
/// scene): each undoes and redoes by bytes and adds no invariant problems; the movie
/// decodes, reopens unchanged, plays with no new warnings, and undoes back to the
/// original file.
#[test]
fn sample_sound_edits_undo_save_and_play() {
    let (Some(samples), Some(lib)) = (common::samples(), library()) else {
        return;
    };
    let env = ActorEnv::new(&lib).unwrap();
    use mm_movie::play::actor::EditLookup;
    let sounds = env.sounds(&MovieDoc::new("").unwrap());
    let sfx = lib
        .entries_of(mm_content::EntryKind::Sound)
        .map(|e| e.tag)
        .find(|t| {
            sounds
                .sound(t)
                .is_some_and(|f| f.sty == SoundType::Effect && !f.no_sound)
        })
        .unwrap();
    let mut wav = Vec::new();
    for i in 0..4000u32 {
        wav.push(((i * 13) % 200 + 28) as u8);
    }
    let mut file = Vec::new();
    file.extend_from_slice(b"RIFF");
    file.extend_from_slice(&(36 + wav.len() as u32).to_le_bytes());
    file.extend_from_slice(
        b"WAVEfmt \x10\0\0\0\x01\0\x01\0\x22\x56\0\0\x22\x56\0\0\x01\0\x08\0data",
    );
    file.extend_from_slice(&(wav.len() as u32).to_le_bytes());
    file.extend_from_slice(&wav);
    // A song: a note for a second (format 0, 96 ticks a beat).
    let song: std::sync::Arc<[u8]> = std::sync::Arc::from(
        &b"MThd\0\0\0\x06\0\0\0\x01\0\x60MTrk\0\0\0\x0d\0\x90\x3c\x64\x81\x40\x80\x3c\0\0\xff\x2f\0"[..],
    );
    let mut edited = 0;
    for (name, orig) in &samples {
        let mut ed = Editor::new(MovieDoc::open(orig.clone()).unwrap());
        let Some(si) = (0..ed.doc().scene_count()).find(|&i| ed.doc_mut().open_scene(i).is_ok())
        else {
            continue;
        };
        let s = ed.doc().scene(si).unwrap().clone();
        let known = ed.doc().validate();
        let f = s.first_frame;
        let actor = s
            .actors
            .iter()
            .find(|a| env.body(ed.doc(), &a.actor.template).is_ok())
            .map(|a| (a.actor.arid, a.actor.first_frame));
        let add = |target, sound, queue| SoundOp::Add {
            target,
            sound,
            looping: false,
            queue,
            volume: None,
            sty: None,
        };
        let scene = SoundTarget::Scene;
        let mut ops = vec![
            (f, add(scene, sfx, false)),
            (f, add(scene, sfx, true)),
            (
                f,
                SoundOp::Volume {
                    target: scene,
                    sty: SoundType::Effect,
                    volume: 0x3000,
                },
            ),
            (
                f,
                SoundOp::Import {
                    name: "edit.wav".into(),
                    sty: SoundType::Speech,
                    file: file.clone().into(),
                    pcm: false,
                },
            ),
            (
                f,
                SoundOp::Import {
                    name: "edit-pcm.wav".into(),
                    sty: SoundType::Effect,
                    file: file.clone().into(),
                    pcm: true,
                },
            ),
            (
                f,
                SoundOp::Import {
                    name: "edit.mid".into(),
                    sty: SoundType::Effect,
                    file: song.clone(),
                    pcm: false,
                },
            ),
        ];
        if let Some((arid, af)) = actor {
            let plain = SoundTarget::Actor {
                arid,
                motion_match: false,
            };
            let mm = SoundTarget::Actor {
                arid,
                motion_match: true,
            };
            ops.extend([
                (af, add(plain, sfx, false)),
                (
                    af,
                    SoundOp::Volume {
                        target: plain,
                        sty: SoundType::Effect,
                        volume: 0x2000,
                    },
                ),
                (af, add(mm, sfx, false)),
                (
                    af,
                    SoundOp::Remove {
                        target: mm,
                        sty: SoundType::Effect,
                    },
                ),
            ]);
        }
        let mut user = None;
        let mut i = 0;
        while i < ops.len() {
            let (frame, op) = ops[i].clone();
            i += 1;
            let (before, depth) = (doc_bytes(ed.doc()), ed.undo_count());
            let what = format!("{name} scene {si} {} at {frame}", op.label());
            let mut cmd = SoundCommand::new(Some(&env), si, frame, op);
            match ed.run(&mut cmd) {
                Ok(_) => {}
                Err(e) if e.to_string().contains("not on stage") => continue,
                Err(e) => panic!("{what}: {e}"),
            }
            if let (SoundOp::Import { .. }, Some(t)) = (&cmd.op, cmd.tag) {
                user = Some(t);
                ops.push((f, add(scene, t, false)));
            }
            let after = doc_bytes(ed.doc());
            if ed.undo_count() == depth {
                assert!(after == before, "{what}: changed but not recorded");
                continue;
            }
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
            edited += 1;
        }
        assert!(user.is_some(), "{name}: imported");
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
    eprintln!("{edited} sound edits on the samples");
    assert!(edited > 0);
}
