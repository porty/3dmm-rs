//! Shared test helpers: the sample movies and a synthetic movie built with the encoders.
#![allow(dead_code)]

use std::path::{Path, PathBuf};

use mm_chunky::{ChunkData, ChunkId, ChunkyDoc, ChunkyFile};
use mm_core::stn::{Osk, Stn};
use mm_core::{ChunkTag, Tag};
use mm_movie::encode::{self, Format, Layout, RichTextRecord};
use mm_movie::file::{
    ActorEvent, ActorEventKind, ActorFile, MovieHeader, RollCallEntry, RoutePoint, Rtel,
    SceneEvent, SceneEventKind, SceneSound, SoundType, TextBoxFile, Transition, Xyz, tags,
};
use mm_movie::sound::SoundInfo;
use mm_movie::text::{AGPA, GLMP, TEXT};

pub fn env_dir(name: &str) -> Option<PathBuf> {
    let p = PathBuf::from(std::env::var_os(name)?);
    p.is_absolute().then_some(p)
}

/// The file `name` in `dir`, matched without regard to case (copies of the sample
/// discs differ: `SPACE.3MM`, `space.3mm`); `None` if there is none.
pub fn file_ci(dir: &Path, name: &str) -> Option<PathBuf> {
    let mut hits: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.eq_ignore_ascii_case(name))
        })
        .collect();
    hits.sort();
    hits.into_iter().next()
}

fn find(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = rd.flatten().map(|e| e.path()).collect();
    entries.sort();
    for p in entries {
        if p.is_dir() {
            if p.file_name().is_some_and(|n| n == ".git" || n == "target") {
                continue;
            }
            find(&p, out);
        } else if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("3mm")) {
            out.push(p);
        }
    }
}

/// Every distinct `*.3mm` under `MM_MOVIES_DIR` (recursively), with its bytes; `None`
/// when the variable is unset.
pub fn samples() -> Option<Vec<(String, Vec<u8>)>> {
    let Some(dir) = env_dir("MM_MOVIES_DIR") else {
        eprintln!("MM_MOVIES_DIR not set (absolute); skipping");
        return None;
    };
    let mut paths = Vec::new();
    find(&dir, &mut paths);
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for p in paths {
        let Ok(b) = std::fs::read(&p) else { continue };
        if seen.insert(b.clone()) {
            let name = p.strip_prefix(&dir).unwrap_or(&p).display().to_string();
            out.push((name, b));
        }
    }
    Some(out)
}

/// Whether a file has retail's layout (`CFL::FSave` to a new file): no free map, the
/// data heap contiguous in index order.
pub fn canonical_layout(f: &ChunkyFile) -> bool {
    let mut at = 128u32; // the CFP header
    f.free_map().is_empty()
        && f.chunks().iter().all(|c| {
            if c.size == 0 {
                return true;
            }
            let ok = c.offset == at;
            at = c.offset + c.size;
            ok
        })
}

/// The chunks in the order of their index entries' data (creation order).
pub fn index_data_order(f: &ChunkyFile) -> Vec<ChunkId> {
    let mut v: Vec<(usize, ChunkId)> = (0..f.chunks().len())
        .map(|i| {
            (
                f.index_entry_offset(i).unwrap_or(usize::MAX),
                f.chunks()[i].id,
            )
        })
        .collect();
    v.sort();
    v.into_iter().map(|(_, id)| id).collect()
}

const ZZZZ: ChunkTag = ChunkTag::new(b"ZZZZ");

/// A small movie with what a rewrite has to handle: two scenes (frame and start events,
/// an actor with a user sound, a text box, a thumbnail, an unknown child), user sounds,
/// a roll-call entry nobody uses, and an orphan embedded material.
pub fn synthetic() -> Vec<u8> {
    let fmt = Format::RETAIL;
    let mut d = ChunkyDoc::new(ChunkTag::new(b"SOC "));
    let raw = |v: Vec<u8>| ChunkData::Raw(v);
    let mvie = d
        .add(
            tags::MVIE,
            raw(encode::movie_header(&MovieHeader::RETAIL).to_vec()),
        )
        .unwrap();
    d.set_loner(mvie, true).unwrap();
    d.set_name(mvie, "Synthetic").unwrap();
    let tmpl = Tag::new(2, tags::TMPL, 0x10u32);
    let roll = vec![
        RollCallEntry {
            name: "Billy".into(),
            arid: 0,
            ref_count: 1,
            browser_flags: 0,
            template: tmpl,
        },
        RollCallEntry {
            name: "Gone".into(),
            arid: 1,
            ref_count: 0,
            browser_flags: 0,
            template: tmpl,
        },
    ];
    let g = d
        .add(tags::GST, raw(encode::roll_call(&roll, fmt).unwrap()))
        .unwrap();
    d.adopt_child(mvie, g, 0).unwrap();
    let src = vec![(2, "3D Movie Maker/3DMovie".to_string())];
    let g = d
        .add(tags::GST, raw(encode::sources(&src, fmt).unwrap()))
        .unwrap();
    d.adopt_child(mvie, g, 1).unwrap();
    // a user sound
    let info = SoundInfo {
        name: "beep.wav".into(),
        sty: SoundType::Effect,
        default_volume: 0x10000,
        invalid: false,
        data: None,
        kind: None,
        duration_ms: None,
    };
    let msnd = d
        .add(tags::MSND, raw(encode::sound_header(&info, fmt).to_vec()))
        .unwrap();
    d.set_name(msnd, "beep.wav").unwrap();
    let wave = d
        .add(tags::WAVE, raw(b"RIFF\x04\0\0\0WAVE".to_vec()))
        .unwrap();
    d.adopt_child(msnd, wave, 0).unwrap();
    d.adopt_child(mvie, msnd, 0).unwrap();
    // an embedded material nothing uses
    let mtrl = d.add(tags::MTRL, raw(vec![1, 0, 3, 3])).unwrap();
    d.set_loner(mtrl, true).unwrap();
    let bkgd = Tag::new(2, tags::BKGD, 0x20u32);
    let user = Tag::new(0, tags::MSND, msnd.number);

    for sc in 0..2u32 {
        let scen = d
            .add(
                tags::SCEN,
                raw(encode::scene_header(1, 10, Transition::Dissolve, fmt).to_vec()),
            )
            .unwrap();
        d.set_name(scen, &format!("Scene {sc}")).unwrap();
        d.adopt_child(mvie, scen, sc).unwrap();
        let frame = vec![
            SceneEvent {
                frame: 1,
                kind: SceneEventKind::Sound(SceneSound {
                    volume: 0x10000,
                    sty: SoundType::Effect,
                    looping: false,
                    sounds: vec![(0, user)],
                }),
            },
            SceneEvent {
                frame: 5,
                kind: SceneEventKind::Camera(2),
            },
        ];
        let mut start = vec![SceneEvent {
            frame: 0,
            kind: SceneEventKind::Background(bkgd),
        }];
        if sc == 0 {
            start.insert(
                0,
                SceneEvent {
                    frame: 7,
                    kind: SceneEventKind::AddActor {
                        chid: 0,
                        actor: None,
                    },
                },
            );
            start.push(SceneEvent {
                frame: 0,
                kind: SceneEventKind::AddTextBox {
                    chid: 0,
                    text_box: None,
                },
            });
            let a = ActorFile {
                chid: 0,
                cno: 0u32.into(),
                arid: 0,
                origin: Xyz {
                    x: 0x10000,
                    y: 0,
                    z: -0x20000,
                },
                first_frame: 1,
                last_frame: Some(3),
                template: tmpl,
                route: vec![
                    RoutePoint {
                        xyz: Xyz { x: 0, y: 0, z: 0 },
                        dwr: 0x10000,
                    },
                    RoutePoint {
                        xyz: Xyz {
                            x: 0x10000,
                            y: 0,
                            z: 0,
                        },
                        dwr: 0,
                    },
                ],
                events: vec![
                    ActorEvent {
                        frame: 1,
                        rtel: Rtel::default(),
                        kind: ActorEventKind::Add {
                            offset: Xyz { x: 0, y: 0, z: 0 },
                            rotation: [0, 0x4000, 0],
                        },
                    },
                    ActorEvent {
                        frame: 1,
                        rtel: Rtel::default(),
                        kind: ActorEventKind::Sound(mm_movie::ActorSound {
                            looping: false,
                            queue: false,
                            volume: 0x10000,
                            cel: -1,
                            sty: SoundType::Speech,
                            no_sound: false,
                            chid: 1,
                            tag: user,
                        }),
                    },
                    ActorEvent {
                        frame: 3,
                        rtel: Rtel {
                            irpt: 1,
                            offset: 0,
                            dnfrm: 0,
                        },
                        kind: ActorEventKind::Step(0),
                    },
                    ActorEvent {
                        frame: 3,
                        rtel: Rtel {
                            irpt: 1,
                            offset: 0,
                            dnfrm: 0,
                        },
                        kind: ActorEventKind::Freeze(true),
                    },
                ],
            };
            let ac = encode::actor(&a, fmt).unwrap();
            let actr = d.add(tags::ACTR, raw(ac.actf)).unwrap();
            d.adopt_child(scen, actr, 0).unwrap();
            let p = d.add(tags::PATH, raw(ac.path)).unwrap();
            d.adopt_child(actr, p, 0).unwrap();
            // events stored in a shuffled data order, as a live GGAE is
            let ggae =
                encode::actor_events(&a.events, fmt, &Layout::Order(vec![2, 0, 3, 1])).unwrap();
            let gg = d.add(tags::GGAE, raw(ggae)).unwrap();
            d.adopt_child(actr, gg, 0).unwrap();
            d.adopt_child(scen, msnd, 1).unwrap();
            // a text box
            let rec = RichTextRecord {
                order: mm_core::ByteOrder::Little,
                font_osk: 0x0303,
                default_width: 0,
                default_size: 12,
                background: 0xFFFF_FFFF,
                default_font: Stn {
                    osk: Osk::SbWin,
                    text: "Comic Sans MS".into(),
                },
                text_osk: 0x0303,
                text: "Hello\r\n".into(),
                props_osk: 0x0303,
                props: vec![],
                args: None,
            };
            let rt = rec.encode().unwrap();
            let t = TextBoxFile {
                chid: 0,
                cno: 0u32.into(),
                first_frame: 1,
                end_frame: i32::MAX,
                rect: [10, 10, 200, 100],
                story: true,
                text: rec.to_rich_text().unwrap(),
            };
            let tbox = d
                .add(tags::TBOX, raw(encode::text_box_header(&t, fmt).to_vec()))
                .unwrap();
            d.adopt_child(scen, tbox, 0).unwrap();
            let r = d.add(tags::RTXT, raw(rt.rtxt)).unwrap();
            d.adopt_child(tbox, r, 0).unwrap();
            for (tag, data) in [(TEXT, rt.text), (GLMP, rt.glmp)] {
                let c = d.add(tag, raw(data)).unwrap();
                d.adopt_child(r, c, 0).unwrap();
            }
            assert!(rt.agpa.is_none());
            let _ = AGPA;
            // an unknown child, kept by a rewrite
            let z = d.add(ZZZZ, raw(b"keep me".to_vec())).unwrap();
            d.adopt_child(scen, z, 7).unwrap();
        }
        d.adopt_child(scen, msnd, 0).unwrap();
        let ggfr = d
            .add(
                tags::GGFR,
                raw(encode::scene_events(&frame, fmt, &Layout::Index).unwrap()),
            )
            .unwrap();
        d.adopt_child(scen, ggfr, 0).unwrap();
        let ggst = d
            .add(
                tags::GGST,
                raw(encode::scene_events(&start, fmt, &Layout::Index).unwrap()),
            )
            .unwrap();
        d.adopt_child(scen, ggst, 1).unwrap();
        let thum = d
            .add(tags::THUM, raw(format!("thumbnail {sc}").into_bytes()))
            .unwrap();
        d.adopt_child(scen, thum, 0).unwrap();
    }
    let f = ChunkyFile::from_bytes(d.to_bytes().unwrap()).unwrap();
    // in retail's layout already
    let mut d = ChunkyDoc::from_file(&f);
    d.set_compact_layout(&[]);
    d.to_bytes().unwrap()
}
