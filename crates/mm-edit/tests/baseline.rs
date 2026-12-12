//! Movies of retail content only save to the same bytes as they did before the live 3-D
//! text work: every sample movie and a new one, edited by a fixed script of every kind of
//! command, against the hashes in `baseline.txt`, made by this same test at commit
//! 109b509 (`MM_BASELINE=write`, which prints them). Needs `MM_CONTENT_DIR` and
//! `MM_MOVIES_DIR`; skipped when unset. Samples not in the list are left out, but one that
//! is in it must open, and be there unless it is marked `(setup)`.

mod common;

use std::sync::Arc;

use mm_content::{EntryKind, Library};
use mm_core::Tag;
use mm_edit::{
    ActorCommand, ActorEnv, ActorOp, BackgroundInfo, Command, Costume, Editor, MovieDoc,
    PasteCommand, PathCommand, PathInput, PathOp, PathPoint, Place, SaveOptions, SceneCommand,
    SoundCommand, SoundOp, SoundTarget, TextCommand, TextOp, TextTemplate,
};
use mm_movie::file::{SoundType, Transition, Wait, Xyz};

/// FNV-1a.
fn hash(h: u64, b: &[u8]) -> u64 {
    (b.iter()).fold(h, |h, x| (h ^ u64::from(*x)).wrapping_mul(0x100_0000_01b3))
}
const FNV: u64 = 0xcbf2_9ce4_8422_2325;

/// A fixed sequence of numbers.
struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        (self.0) = (self.0.wrapping_mul(6_364_136_223_846_793_005))
            .wrapping_add(1_442_695_040_888_963_407);
        ((self.0 >> 33) as usize) % n.max(1)
    }
    fn of<T: Clone>(&mut self, v: &[T]) -> T {
        v[self.below(v.len())].clone()
    }
}

struct Content {
    actors: Vec<Tag>,
    backgrounds: Vec<Tag>,
    materials: Vec<Tag>,
    fonts: Vec<Tag>,
    sounds: Vec<Tag>,
}

fn content(lib: &Library) -> Content {
    let of = |k| {
        let mut v: Vec<Tag> = lib.entries_of(k).map(|e| e.tag).collect();
        v.sort_by_key(|t| (t.sid, t.cno));
        v
    };
    Content {
        actors: [of(EntryKind::Actor), of(EntryKind::Prop)].concat(),
        backgrounds: of(EntryKind::Background),
        materials: of(EntryKind::Material),
        fonts: of(EntryKind::Font),
        sounds: of(EntryKind::Sound),
    }
}

fn wave() -> Arc<[u8]> {
    let data: Vec<u8> = (0..4000u32).map(|i| ((i * 13) % 200 + 28) as u8).collect();
    let mut w = b"RIFF".to_vec();
    w.extend((36 + data.len() as u32).to_le_bytes());
    w.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    w.extend(11025u32.to_le_bytes());
    w.extend(11025u32.to_le_bytes());
    w.extend(b"\x01\0\x08\0data");
    w.extend((data.len() as u32).to_le_bytes());
    w.extend(data);
    w.into()
}

/// One step of the script, at a scene and frame of the movie.
fn step<'e, 'l>(
    r: &mut Rng,
    env: &'e ActorEnv<'l>,
    c: &Content,
    ed: &Editor,
) -> Option<Box<dyn Command + 'e>>
where
    'l: 'e,
{
    let doc = ed.doc();
    let n = doc.scene_count();
    let background = |t| BackgroundInfo::from_library(env.library(), t).unwrap();
    if n == 0 {
        return Some(Box::new(SceneCommand::Add {
            at: 0,
            background: background(r.of(&c.backgrounds)),
            camera: 0,
        }));
    }
    let scene = r.below(n);
    let info = doc.scene_info(scene).unwrap();
    let frame =
        info.first_frame + r.below((info.last_frame - info.first_frame + 1) as usize) as i32;
    let arids = doc.scene_arids(scene).unwrap();
    let place = Place::Point(r.below(3));
    let actor = |op| Box::new(ActorCommand::new(env, scene, frame, op)) as Box<dyn Command + 'e>;
    let text = |r: &mut Rng| TextTemplate {
        text: r.of(&["Hello", "A b?", "3-D"]).into(),
        shape: r.below(5) as i32,
        font: r.of(&c.fonts),
    };
    let k = r.below(36);
    if (8..24).contains(&k) && arids.is_empty() {
        return None;
    }
    let arid = if arids.is_empty() { 0 } else { r.of(&arids) };
    let one = 1 << 16;
    Some(match k {
        0..=2 => actor(ActorOp::Add {
            template: r.of(&c.actors),
            place,
        }),
        3 | 4 => actor(ActorOp::AddText {
            text: text(r),
            material: [None, Some(r.of(&c.materials))][r.below(2)],
            place,
        }),
        5 | 6 => Box::new(SoundCommand::new(
            Some(env),
            scene,
            frame,
            SoundOp::Add {
                target: if arids.is_empty() || r.below(2) == 0 {
                    SoundTarget::Scene
                } else {
                    SoundTarget::Actor {
                        arid,
                        motion_match: r.below(2) == 0,
                    }
                },
                sound: r.of(&c.sounds),
                looping: r.below(2) == 0,
                queue: r.below(2) == 0,
                volume: None,
                sty: None,
            },
        )),
        7 => Box::new(SoundCommand::new(
            Some(env),
            scene,
            frame,
            SoundOp::Import {
                name: "noise".into(),
                sty: SoundType::Effect,
                file: wave(),
                pcm: r.below(2) == 0,
            },
        )),
        8..=10 => actor(ActorOp::Action {
            arid,
            anid: r.below(8) as i32,
            cel: r.below(3) as i32,
            freeze: r.below(4) == 0,
        }),
        11 => actor(ActorOp::Costume {
            arid,
            costume: Costume::Custom(r.below(4) as i32),
        }),
        12 => actor(ActorOp::Costume {
            arid,
            costume: Costume::Generic {
                set: 0,
                material: r.of(&c.materials),
            },
        }),
        13 => {
            let t = text(r);
            actor(ActorOp::EditText {
                arid,
                text: [None, Some(t.text)][r.below(2)].clone(),
                shape: Some(t.shape),
                font: [None, Some(t.font)][r.below(2)],
                material: [None, Some(r.of(&c.materials))][r.below(2)],
            })
        }
        14 => actor(ActorOp::Rotate {
            arid,
            x: 0,
            y: r.below(65536) as u16,
            z: 0,
            forward: r.below(2) == 0,
        }),
        15 => actor(ActorOp::Size {
            arid,
            factor: one / 2 + r.below(one as usize) as i32,
        }),
        16 => actor(ActorOp::RemoveFromStage { arid }),
        17 => actor(ActorOp::AddOnStage { arid, place }),
        18 => actor(ActorOp::Freeze {
            arid,
            frozen: r.below(2) == 0,
        }),
        19 => actor(ActorOp::AddFromRollCall { arid, place }),
        20 | 21 => {
            let mut at = || {
                Xyz::new(
                    (r.below(400) as i32 - 200) * one,
                    0,
                    -(r.below(400) as i32) * one,
                )
            };
            let points = [at(), at(), at()].map(|at| PathPoint { at, hold: 2 });
            Box::new(PathCommand::new(
                env,
                scene,
                frame,
                PathOp::Record {
                    arid,
                    input: PathInput::Points(points.to_vec()),
                    freeze: false,
                    ground: true,
                    rejoin: false,
                    cycle: false,
                },
            ))
        }
        22 | 23 => {
            let clip = doc.copy_actor(env, scene, frame, arid, r.below(2) == 0, r.below(3) == 0);
            let mut paste = PasteCommand::new(Some(env), scene, frame, clip.ok()?);
            paste.onto = Some(arid);
            Box::new(paste)
        }
        24 => {
            let clip = doc.copy_scene(Some(env), scene).ok()?;
            Box::new(PasteCommand::new(Some(env), r.below(n + 1), 0, clip))
        }
        25 => Box::new(SceneCommand::Add {
            at: r.below(n + 1),
            background: background(r.of(&c.backgrounds)),
            camera: 0,
        }),
        26 => Box::new(SceneCommand::SetBackground {
            scene,
            background: background(r.of(&c.backgrounds)),
            frame,
        }),
        27 => Box::new(SceneCommand::Duplicate {
            scene,
            at: r.below(n + 1),
        }),
        28 => Box::new(SceneCommand::Move {
            from: scene,
            to: r.below(n),
        }),
        29 => Box::new(SceneCommand::Extend {
            scene,
            frame: info.last_frame + 5,
        }),
        30 => Box::new(SceneCommand::Transition {
            scene,
            transition: r.of(&[Transition::Black, Transition::FadeToWhite, Transition::Cut]),
        }),
        31 => Box::new(SceneCommand::Pause {
            scene,
            frame,
            wait: Wait::UntilClick { dts: 0 },
        }),
        32 if n > 2 => Box::new(SceneCommand::Remove { scene }),
        33 => actor(ActorOp::ChopBack),
        _ => Box::new(TextCommand::new(
            scene,
            frame,
            TextOp::Add {
                rect: [40, 40, 300, 120],
                story: r.below(2) == 0,
            },
        )),
    })
}

/// The movie after the script: its hash at every tenth step and the end, with which steps
/// were done.
fn edited(env: &ActorEnv<'_>, c: &Content, doc: MovieDoc, seed: u64) -> (u64, usize) {
    let mut ed = Editor::new(doc);
    let mut r = Rng(seed);
    let (mut h, mut done) = (FNV, 0);
    let save = |ed: &Editor| ed.doc().to_bytes(&SaveOptions::default()).unwrap();
    for i in 0..60 {
        let ok = match step(&mut r, env, c, &ed) {
            Some(mut cmd) => ed.run(&mut *cmd).is_ok(),
            None => false,
        };
        done += usize::from(ok);
        h = hash(h, &[u8::from(ok)]);
        if i % 10 == 9 {
            h = hash(h, &save(&ed));
        }
        if i % 20 == 19 {
            ed.undo();
            ed.undo();
            h = hash(h, &save(&ed));
            ed.redo();
        }
    }
    (hash(h, &save(&ed)), done)
}

#[test]
fn retail_content_saves_as_before() {
    let (Some(dir), Some(samples)) = (common::env_dir("MM_CONTENT_DIR"), common::samples()) else {
        return;
    };
    let lib = Library::open_dir(dir).unwrap();
    let env = ActorEnv::new(&lib).unwrap();
    let c = content(&lib);
    let write = std::env::var_os("MM_BASELINE").is_some();
    let table: Vec<(u64, u64, &str)> = (include_str!("baseline.txt").lines())
        .filter(|l| !l.starts_with('#'))
        .map(|l| {
            let mut w = l.splitn(3, ' ');
            let mut n = || u64::from_str_radix(w.next().unwrap(), 16).unwrap();
            let (movie, saved) = (n(), n());
            (movie, saved, w.next().unwrap())
        })
        .collect();
    let new = ("new movie".to_string(), Vec::new());
    let (mut same, mut steps) = (std::collections::HashSet::new(), 0);
    for (name, bytes) in std::iter::once(&new).chain(&samples) {
        let key = hash(FNV, bytes);
        let was = table.iter().find(|(k, ..)| *k == key);
        if was.is_none() && !write {
            continue;
        }
        let doc = if bytes.is_empty() {
            MovieDoc::new("baseline")
        } else {
            MovieDoc::open(bytes.clone())
        };
        let doc = doc.unwrap_or_else(|e| panic!("{name} no longer opens: {e}"));
        let (now, done) = edited(&env, &c, doc, key);
        if write {
            println!("{key:016x} {now:016x} {}", name.rsplit('/').next().unwrap());
        } else {
            assert_eq!(now, was.unwrap().1, "{name}: other bytes than at 109b509");
        }
        same.insert(key);
        steps += done;
    }
    let untested: Vec<_> = (table.iter())
        .filter(|(k, ..)| !same.contains(k))
        .map(|(.., name)| *name)
        .collect();
    let (optional, needed): (Vec<_>, Vec<_>) =
        untested.into_iter().partition(|n| n.ends_with(" (setup)"));
    assert!(
        write || needed.is_empty(),
        "MM_MOVIES_DIR doesn't have these retail movies: {}",
        needed.join(", ")
    );
    if !optional.is_empty() {
        println!("not there, so not tested: {}", optional.join(", "));
    }
    println!("{} movies the same after {steps} edits", same.len());
}
