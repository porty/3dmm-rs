//! Encode → decode round trips on synthetic structures, and a whole synthetic movie
//! written with the encoders and read back with [`MovieFile::parse`].

use super::*;
use crate::file::{
    MovieFile, Rtel, SceneSound, parse_actor_event, parse_route, parse_scene_event, tags,
};
use crate::text::{Acr, RichText};
use mm_chunky::ChunkyDoc;
use mm_chunky::writer::ChunkData;
use mm_core::stn::Stn;
use mm_core::{ChunkNumber, ChunkTag};
use proptest::prelude::*;

fn order_s() -> impl Strategy<Value = ByteOrder> {
    prop_oneof![Just(ByteOrder::Little), Just(ByteOrder::Big)]
}

fn tag_s() -> impl Strategy<Value = Tag> {
    (any::<i32>(), any::<u32>(), any::<u32>()).prop_map(|(sid, ctg, cno)| Tag {
        sid,
        ctg: ChunkTag(ctg),
        cno: ChunkNumber(cno),
    })
}

/// A tag the decoder keeps as it is (sid 0 actor templates are replaced by the TMPL child).
fn library_tag_s() -> impl Strategy<Value = Tag> {
    tag_s().prop_filter("sid 0", |t| t.sid != 0)
}

fn xyz_s() -> impl Strategy<Value = Xyz> {
    (any::<i32>(), any::<i32>(), any::<i32>()).prop_map(|(x, y, z)| Xyz::new(x, y, z))
}

fn matrix_s() -> impl Strategy<Value = FixedMatrix> {
    proptest::array::uniform12(any::<i32>()).prop_map(FixedMatrix)
}

fn sty_s() -> impl Strategy<Value = crate::file::SoundType> {
    any::<i32>().prop_map(crate::file::SoundType::from_raw)
}

fn wait_s() -> impl Strategy<Value = Wait> {
    prop_oneof![
        Just(Wait::None),
        any::<i32>().prop_map(|dts| Wait::UntilClick { dts }),
        any::<i32>().prop_map(|dts| Wait::UntilSound { dts }),
        any::<i32>().prop_map(Wait::ForTime),
        (any::<i32>(), any::<i32>())
            .prop_filter("known", |(w, _)| !(0..=3).contains(w))
            .prop_map(|(wit, dts)| Wait::Other { wit, dts }),
    ]
}

fn scene_event_s() -> impl Strategy<Value = SceneEvent> {
    let kind = prop_oneof![
        any::<u32>().prop_map(|chid| SceneEventKind::AddActor { chid, actor: None }),
        (
            any::<i32>(),
            sty_s(),
            any::<bool>(),
            proptest::collection::vec((any::<u32>(), tag_s()), 0..4)
        )
            .prop_map(
                |(volume, sty, looping, sounds)| SceneEventKind::Sound(SceneSound {
                    volume,
                    sty,
                    looping,
                    sounds
                })
            ),
        any::<u32>().prop_map(|chid| SceneEventKind::AddTextBox {
            chid,
            text_box: None
        }),
        any::<i32>().prop_map(SceneEventKind::Camera),
        tag_s().prop_map(SceneEventKind::Background),
        wait_s().prop_map(SceneEventKind::Pause),
        (
            any::<i32>().prop_filter("known", |s| !(0..=5).contains(s)),
            proptest::collection::vec(any::<u8>(), 0..24)
        )
            .prop_map(|(sevt, data)| SceneEventKind::Unknown { sevt, data }),
    ];
    (any::<i32>(), kind).prop_map(|(frame, kind)| SceneEvent { frame, kind })
}

fn actor_sound_s() -> impl Strategy<Value = ActorSound> {
    (
        (any::<bool>(), any::<bool>(), any::<i32>(), any::<i32>()),
        (sty_s(), any::<bool>(), any::<u32>(), tag_s()),
    )
        .prop_map(
            |((looping, queue, volume, cel), (sty, no_sound, chid, tag))| ActorSound {
                looping,
                queue,
                volume,
                cel,
                sty,
                no_sound,
                chid,
                tag,
            },
        )
}

fn actor_event_kind_s() -> impl Strategy<Value = ActorEventKind> {
    prop_oneof![
        (xyz_s(), proptest::array::uniform3(any::<u16>()))
            .prop_map(|(offset, rotation)| ActorEventKind::Add { offset, rotation }),
        (any::<i32>(), any::<i32>()).prop_map(|(anid, cel)| ActorEventKind::Action { anid, cel }),
        (any::<i32>(), any::<i32>(), any::<bool>(), tag_s()).prop_map(
            |(set, cmid, custom, tag)| ActorEventKind::Costume {
                set,
                cmid,
                custom,
                tag
            }
        ),
        matrix_s().prop_map(ActorEventKind::RotateForward),
        xyz_s().prop_map(ActorEventKind::Pull),
        any::<i32>().prop_map(ActorEventKind::Size),
        actor_sound_s().prop_map(ActorEventKind::Sound),
        xyz_s().prop_map(ActorEventKind::Move),
        any::<bool>().prop_map(ActorEventKind::Freeze),
        xyz_s().prop_map(ActorEventKind::Tweak),
        any::<i32>().prop_map(ActorEventKind::Step),
        Just(ActorEventKind::Remove),
        matrix_s().prop_map(ActorEventKind::RotateHold),
        (
            any::<i32>().prop_filter("known", |a| !(0..=12).contains(a)),
            proptest::collection::vec(any::<u8>(), 0..24)
        )
            .prop_map(|(aet, data)| ActorEventKind::Unknown { aet, data }),
    ]
}

fn actor_event_s() -> impl Strategy<Value = ActorEvent> {
    (
        any::<i32>(),
        (any::<i32>(), any::<i32>(), any::<i32>()),
        actor_event_kind_s(),
    )
        .prop_map(|(frame, (irpt, offset, dnfrm), kind)| ActorEvent {
            frame,
            rtel: Rtel {
                irpt,
                offset,
                dnfrm,
            },
            kind,
        })
}

fn route_s() -> impl Strategy<Value = Vec<RoutePoint>> {
    proptest::collection::vec(
        (xyz_s(), any::<i32>()).prop_map(|(xyz, dwr)| RoutePoint { xyz, dwr }),
        0..6,
    )
}

/// A permutation of `0..n` for a group layout.
fn layout_s(n: usize) -> impl Strategy<Value = Layout> {
    Just((0..n).collect::<Vec<usize>>())
        .prop_shuffle()
        .prop_map(Layout::Order)
}

fn name_s() -> impl Strategy<Value = String> {
    "[A-Za-z0-9 ]{0,20}"
}

/// Text in the characters 3DMM text boxes hold (Windows-1252, CR LF paragraphs).
fn text_s() -> impl Strategy<Value = String> {
    proptest::collection::vec(
        prop_oneof![
            Just('\r'),
            Just('\n'),
            Just('\t'),
            Just('é'),
            Just('€'),
            proptest::char::range('a', 'e'),
            Just(' '),
        ],
        0..40,
    )
    .prop_map(|v| v.into_iter().collect())
}

fn stn_s() -> impl Strategy<Value = Stn> {
    name_s().prop_map(|text| Stn {
        osk: Osk::SbWin,
        text,
    })
}

fn font_arg_s() -> impl Strategy<Value = FontArg> {
    (1u32..100, any::<i32>(), stn_s()).prop_map(|(refs, onn, name)| FontArg {
        cact: u32::from(rtxt::SPRM_FONT) << 24 | refs,
        onn,
        osk: OSK_WIN,
        name,
    })
}

const SPRMS: [u8; 8] = [1, 2, 3, 4, 128, 129, 130, 7];

/// A stored rich text: any MPEs (sorted, unique spcp, as Kauai keeps them), font
/// arguments with free slots, in any data order.
fn record_s() -> impl Strategy<Value = RichTextRecord> {
    (
        (any::<i32>(), 4i32..=256, any::<u32>(), stn_s(), text_s()),
        proptest::collection::vec(
            (
                proptest::sample::select(&SPRMS[..]),
                0u32..48,
                prop_oneof![any::<i32>(), 0i32..4],
            ),
            0..12,
        ),
        proptest::collection::vec(proptest::option::weighted(0.8, font_arg_s()), 0..4),
    )
        .prop_flat_map(|((width, size, back, font, text), mpes, args)| {
            let mut props: Vec<Mpe> = mpes
                .into_iter()
                .map(|(sprm, cp, lw)| Mpe { sprm, cp, lw })
                .collect();
            props.sort_by_key(Mpe::spcp);
            props.dedup_by_key(|m| m.spcp());
            let live: Vec<usize> = (0..args.len()).filter(|&i| args[i].is_some()).collect();
            let rec = RichTextRecord {
                order: ByteOrder::Little,
                font_osk: OSK_WIN,
                default_width: width,
                default_size: size,
                background: back,
                default_font: font,
                text_osk: OSK_WIN,
                text,
                props_osk: OSK_WIN,
                props,
                args: None,
            };
            let args = args
                .into_iter()
                .map(|a| a.map(PropArg::Font))
                .collect::<Vec<_>>();
            (Just(rec), Just(args), Just(live.clone()).prop_shuffle())
        })
        .prop_map(|(mut rec, entries, order)| {
            if !order.is_empty() {
                let sorted = order.windows(2).all(|w| w[0] < w[1]);
                rec.args = Some(rtxt::PropArgs {
                    osk: OSK_WIN,
                    entries,
                    layout: if sorted {
                        Layout::Index
                    } else {
                        Layout::Order(order)
                    },
                });
            }
            rec
        })
}

fn no_unknown(mut rt: RichText) -> RichText {
    rt.unknown_sprms.clear();
    rt
}

proptest! {
    #[test]
    fn scene_events_round_trip(ev in scene_event_s(), order in order_s()) {
        let (f, v) = scene_event(&ev, order).unwrap();
        prop_assert_eq!(f.len(), SEV_SIZE);
        prop_assert_eq!(parse_scene_event(&f, &v, order).unwrap(), ev);
    }

    #[test]
    fn actor_events_round_trip(ev in actor_event_s(), order in order_s()) {
        let (f, v) = actor_event(&ev, order);
        prop_assert_eq!(f.len(), AEV_SIZE);
        let var_len = match ev.kind {
            ActorEventKind::Add { .. } => Some(20),
            ActorEventKind::Sound(_) => Some(44),
            ActorEventKind::Costume { .. } => Some(28),
            ActorEventKind::RotateForward(_) | ActorEventKind::RotateHold(_) => Some(48),
            ActorEventKind::Remove => Some(0),
            _ => None,
        };
        if let Some(n) = var_len {
            prop_assert_eq!(v.len(), n);
        }
        prop_assert_eq!(parse_actor_event(&f, &v, order).unwrap(), ev);
    }

    #[test]
    fn event_groups_round_trip_in_any_layout(
        (evs, layout) in proptest::collection::vec(actor_event_s(), 0..8)
            .prop_flat_map(|e| { let n = e.len(); (Just(e), layout_s(n)) }),
        sevs in proptest::collection::vec(scene_event_s(), 0..8),
        order in order_s(),
    ) {
        let fmt = Format { order, osk: OSK_WIN };
        let b = actor_events(&evs, fmt, &layout).unwrap();
        let g = Group::parse_gg(&b).unwrap();
        prop_assert_eq!(g.order, order);
        let back: Vec<ActorEvent> = g.iter().flatten()
            .map(|e| parse_actor_event(e.fixed, e.var, order).unwrap()).collect();
        prop_assert_eq!(&back, &evs);
        let relaid = stored_layout(&b).unwrap();
        prop_assert_eq!(actor_events(&evs, fmt, &relaid).unwrap(), b);

        let b = scene_events(&sevs, fmt, &Layout::Index).unwrap();
        let g = Group::parse_gg(&b).unwrap();
        let back: Vec<SceneEvent> = g.iter().flatten()
            .map(|e| parse_scene_event(e.fixed, e.var, order).unwrap()).collect();
        prop_assert_eq!(back, sevs);
        prop_assert_eq!(stored_layout(&b), Some(Layout::Index));
    }

    #[test]
    fn routes_round_trip(r in route_s(), order in order_s()) {
        let b = route(&r, Format { order, osk: OSK_WIN }).unwrap();
        prop_assert_eq!(b.len(), 12 + RPT_SIZE * r.len());
        prop_assert_eq!(parse_route(&b).unwrap(), r);
    }

    #[test]
    fn template_headers_round_trip(rest in proptest::array::uniform3(any::<u16>()),
                                   pad: i16, flags: u32, order in order_s()) {
        let h = TemplateHeader { order, rest, pad, flags };
        prop_assert_eq!(TemplateHeader::parse(&template_header(&h, OSK_WIN)).unwrap(), h);
    }

    #[test]
    fn stored_rich_text_round_trips_exactly(rec in record_s()) {
        let c = rec.encode().unwrap();
        let back = RichTextRecord::parse(&c.rtxt, &c.text, &c.glmp, c.agpa.as_deref()).unwrap();
        prop_assert_eq!(&back, &rec);
        // The display view of the stored form survives the canonical form.
        let rt = no_unknown(rec.to_rich_text().unwrap());
        let canon = RichTextRecord::from_rich_text(&rt, Format::RETAIL).unwrap();
        prop_assert_eq!(no_unknown(canon.to_rich_text().unwrap()), rt.clone());
        // And the canonical form is a fixed point.
        let again = RichTextRecord::from_rich_text(&canon.to_rich_text().unwrap(), Format::RETAIL)
            .unwrap();
        prop_assert_eq!(again, canon);
    }

    #[test]
    fn synthetic_movies_round_trip(m in movie_s()) {
        let bytes = write_movie(&m).unwrap();
        let (_, back) = MovieFile::from_bytes(bytes).unwrap();
        prop_assert!(back.warnings.is_empty(), "{:?}", back.warnings);
        prop_assert_eq!(normalise(back), normalise(m));
    }
}

// ---------------------------------------------------------------------------
// A whole movie
// ---------------------------------------------------------------------------

fn actor_s() -> impl Strategy<Value = ActorFile> {
    (
        (
            xyz_s(),
            any::<i32>(),
            -1000i32..1000,
            proptest::option::of(any::<i32>().prop_filter("nil", |&l| l != NFRM_INVALID)),
        ),
        library_tag_s(),
        route_s(),
        proptest::collection::vec(actor_event_s(), 0..6),
    )
        .prop_map(
            |((origin, arid, first_frame, last_frame), template, route, events)| ActorFile {
                chid: 0,
                cno: ChunkNumber(0),
                arid,
                origin,
                first_frame,
                last_frame,
                template,
                route,
                events,
            },
        )
}

fn text_box_s() -> impl Strategy<Value = TextBoxFile> {
    (
        any::<i32>(),
        any::<i32>(),
        proptest::array::uniform4(any::<i32>()),
        any::<bool>(),
        record_s(),
    )
        .prop_map(|(first_frame, end_frame, rect, story, rec)| TextBoxFile {
            chid: 0,
            cno: ChunkNumber(0),
            first_frame,
            end_frame,
            rect,
            story,
            text: no_unknown(rec.to_rich_text().unwrap()),
        })
}

fn scene_s() -> impl Strategy<Value = SceneFile> {
    (
        (name_s(), -1000i32..1000, 0i32..500, any::<i32>()),
        tag_s(),
        proptest::collection::vec(actor_s(), 0..3),
        proptest::collection::vec(text_box_s(), 0..3),
        proptest::collection::vec(
            // Frame events never add actors or text boxes.
            scene_event_s().prop_map(|mut e| {
                if let SceneEventKind::AddActor { chid, .. }
                | SceneEventKind::AddTextBox { chid, .. } = e.kind
                {
                    e.kind = SceneEventKind::Camera(chid as i32);
                }
                e
            }),
            0..5,
        ),
    )
        .prop_map(
            |((name, first, len, trans), bkgd, actors, text_boxes, frame_events)| {
                // Start events as retail orders them: actors (newest first), the background,
                // then the text boxes.
                let mut start_events: Vec<SceneEvent> = (0..actors.len())
                    .map(|i| SceneEvent {
                        frame: 0,
                        kind: SceneEventKind::AddActor {
                            chid: i as u32,
                            actor: Some(i),
                        },
                    })
                    .collect();
                start_events.push(SceneEvent {
                    frame: 0,
                    kind: SceneEventKind::Background(bkgd),
                });
                start_events.extend((0..text_boxes.len()).map(|i| SceneEvent {
                    frame: 0,
                    kind: SceneEventKind::AddTextBox {
                        chid: i as u32,
                        text_box: Some(i),
                    },
                }));
                let actors = actors
                    .into_iter()
                    .enumerate()
                    .map(|(i, a)| ActorFile {
                        chid: i as u32,
                        ..a
                    })
                    .collect();
                let text_boxes = text_boxes
                    .into_iter()
                    .enumerate()
                    .map(|(i, t)| TextBoxFile {
                        chid: i as u32,
                        ..t
                    })
                    .collect();
                SceneFile {
                    chid: 0,
                    cno: ChunkNumber(0),
                    name,
                    first_frame: first,
                    last_frame: first + len,
                    transition: Transition::from_raw(trans),
                    thumbnail: None,
                    start_events,
                    frame_events,
                    actors,
                    text_boxes,
                    sounds: Default::default(),
                }
            },
        )
}

fn movie_s() -> impl Strategy<Value = MovieFile> {
    (
        name_s(),
        proptest::collection::vec(
            (name_s(), any::<i32>(), any::<i32>(), any::<u32>(), tag_s()).prop_map(
                |(name, arid, ref_count, browser_flags, template)| RollCallEntry {
                    name,
                    arid,
                    ref_count,
                    browser_flags,
                    template,
                },
            ),
            0..4,
        ),
        proptest::collection::vec((any::<i32>(), name_s()), 0..4),
        proptest::collection::vec(scene_s(), 0..3),
    )
        .prop_map(|(title, roll_call, sources, scenes)| MovieFile {
            cno: ChunkNumber(0),
            title,
            header: MovieHeader::RETAIL,
            roll_call,
            sources,
            scenes,
            sounds: Vec::new(),
            warnings: Vec::new(),
        })
}

/// Chunk numbers are assigned by the writer; compare everything else.
fn normalise(mut m: MovieFile) -> MovieFile {
    m.cno = ChunkNumber(0);
    for (i, s) in m.scenes.iter_mut().enumerate() {
        s.cno = ChunkNumber(0);
        s.chid = i as u32;
        for a in &mut s.actors {
            a.cno = ChunkNumber(0);
        }
        for t in &mut s.text_boxes {
            t.cno = ChunkNumber(0);
        }
    }
    m
}

/// Write a movie with the encoders, in `SCEN::FWrite`'s child layout.
fn write_movie(m: &MovieFile) -> Result<Vec<u8>> {
    let fmt = Format::RETAIL;
    let mut doc = ChunkyDoc::new(ChunkTag::new(b"SOC "));
    let raw = ChunkData::Raw;
    let mvie = doc.add(tags::MVIE, raw(movie_header(&m.header).to_vec()))?;
    doc.set_name(mvie, &m.title)?;
    let rc = doc.add(tags::GST, raw(roll_call(&m.roll_call, fmt)?))?;
    doc.adopt_child(mvie, rc, 0)?;
    let src = doc.add(tags::GST, raw(sources(&m.sources, fmt)?))?;
    doc.adopt_child(mvie, src, 1)?;
    for (i, s) in m.scenes.iter().enumerate() {
        let sc = scene(s, fmt)?;
        let sid = doc.add(tags::SCEN, raw(sc.scenh))?;
        doc.set_name(sid, &s.name)?;
        doc.adopt_child(mvie, sid, i as u32)?;
        let fr = doc.add(tags::GGFR, raw(sc.ggfr))?;
        doc.adopt_child(sid, fr, 0)?;
        let st = doc.add(tags::GGST, raw(sc.ggst))?;
        doc.adopt_child(sid, st, 1)?;
        for a in &s.actors {
            let ac = actor(a, fmt)?;
            let aid = doc.add(tags::ACTR, raw(ac.actf))?;
            doc.adopt_child(sid, aid, a.chid)?;
            let p = doc.add(tags::PATH, raw(ac.path))?;
            doc.adopt_child(aid, p, 0)?;
            let g = doc.add(tags::GGAE, raw(ac.ggae))?;
            doc.adopt_child(aid, g, 0)?;
        }
        for t in &s.text_boxes {
            let tc = text_box(t, fmt)?;
            let tid = doc.add(tags::TBOX, raw(tc.tboxh))?;
            doc.adopt_child(sid, tid, t.chid)?;
            let rid = doc.add(tags::RTXT, raw(tc.rtxt.rtxt))?;
            doc.adopt_child(tid, rid, 0)?;
            let k = doc.add(crate::text::TEXT, raw(tc.rtxt.text))?;
            doc.adopt_child(rid, k, 0)?;
            let k = doc.add(crate::text::GLMP, raw(tc.rtxt.glmp))?;
            doc.adopt_child(rid, k, 0)?;
            if let Some(b) = tc.rtxt.agpa {
                let k = doc.add(crate::text::AGPA, raw(b))?;
                doc.adopt_child(rid, k, 0)?;
            }
        }
    }
    doc.to_bytes()
}

/// Font arguments are stored in the `AG`'s byte order (a Mac file's are big-endian) and
/// read back in it.
#[test]
fn font_arguments_follow_the_byte_order() {
    for order in [ByteOrder::Little, ByteOrder::Big] {
        let rec = RichTextRecord {
            order,
            font_osk: OSK_WIN,
            default_width: 100,
            default_size: 12,
            background: 0,
            default_font: Stn {
                osk: Osk::SbWin,
                text: "Comic Sans MS".into(),
            },
            text_osk: OSK_WIN,
            text: "hi".into(),
            props_osk: OSK_WIN,
            props: Vec::new(),
            args: Some(rtxt::PropArgs {
                osk: OSK_WIN,
                entries: vec![Some(PropArg::Font(FontArg {
                    cact: u32::from(rtxt::SPRM_FONT) << 24 | 1,
                    onn: 0x0102_0304,
                    osk: 0x0506,
                    name: Stn {
                        osk: Osk::SbWin,
                        text: "Arial".into(),
                    },
                }))],
                layout: Layout::Index,
            }),
        };
        let c = rec.encode().unwrap();
        let agpa = c.agpa.as_deref().unwrap();
        let want: &[u8] = match order {
            ByteOrder::Little => &[4, 3, 2, 1, 6, 5],
            ByteOrder::Big => &[1, 2, 3, 4, 5, 6],
        };
        assert!(agpa.windows(6).any(|w| w == want), "{order:?}: {agpa:02x?}");
        let back = RichTextRecord::parse(&c.rtxt, &c.text, &c.glmp, Some(agpa)).unwrap();
        assert_eq!(back, rec, "{order:?}");
        assert!(matches!(
            &back.args.as_ref().unwrap().entries[0],
            Some(PropArg::Font(f)) if f.onn == 0x0102_0304 && f.osk == 0x0506
        ));
    }
}

#[test]
fn small_structures_match_their_layouts() {
    let fmt = Format::RETAIL;
    assert_eq!(movie_header(&MovieHeader::RETAIL), [1, 0, 3, 3, 2, 0, 2, 0]);
    assert_eq!(
        scene_header(1, 30, Transition::Dissolve, fmt),
        [1, 0, 3, 3, 30, 0, 0, 0, 1, 0, 0, 0, 3, 0, 0, 0]
    );
    let t = Tag::new(2, ChunkTag::new(b"BKGD"), 0x10u32);
    let b = tag(&t, ByteOrder::Little);
    assert_eq!(&b[..8], &[2, 0, 0, 0, 0, 0, 0, 0]);
    let info = SoundInfo {
        name: "x".into(),
        sty: crate::file::SoundType::Effect,
        default_volume: 0x10000,
        invalid: false,
        data: None,
        kind: None,
        duration_ms: None,
    };
    assert_eq!(
        sound_header(&info, fmt),
        [1, 0, 3, 3, 2, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0]
    );
    for t in [-1, 0, 1, 2, 3, 4, 99] {
        assert_eq!(Transition::from_raw(t).raw(), t);
    }
    for a in [
        Acr::BLACK,
        Acr::Index(35),
        Acr::Clear,
        Acr::Invert,
        Acr::Other(0x1234),
    ] {
        assert_eq!(Acr::from_lw(a.to_lw()), a);
    }
    // ACTF without nfrmLast is written in the 44-byte form with knfrmInvalid.
    let a = ActorFile {
        chid: 0,
        cno: ChunkNumber(0),
        arid: 7,
        origin: Xyz::default(),
        first_frame: 1,
        last_frame: None,
        template: t,
        route: Vec::new(),
        events: Vec::new(),
    };
    let h = actor_header(&a, fmt);
    assert_eq!(&h[24..28], &i32::MAX.to_le_bytes());
}

#[test]
fn fixed_point_matches_the_playback_arithmetic() {
    // mm-movie's playback helpers and mm-math's bit-exact ports agree.
    use mm_math::brfixed;
    let vals = [
        0,
        1,
        -1,
        3,
        0x8000,
        0x10000,
        -0x10000,
        0x7fff_ffff,
        i32::MIN + 1,
        123_456_789,
        -98_765,
    ];
    for &a in &vals {
        for &b in &vals {
            assert_eq!(crate::fixed::mul(a, b), brfixed::mul(a, b));
            if a != i32::MIN {
                assert_eq!(crate::fixed::div(a, b), brfixed::brs_div(a, b), "{a} {b}");
            }
        }
    }
}

#[test]
fn pause_durations_are_kept_for_every_wait() {
    // Retail stores dts = 0 except for witForTime; other writers may not, and their
    // bytes must survive a rewrite.
    for (wait, raw) in [
        (Wait::UntilClick { dts: 7 }, (1, 7)),
        (Wait::UntilSound { dts: -3 }, (2, -3)),
        (Wait::ForTime(120), (3, 120)),
        (Wait::Other { wit: 9, dts: 5 }, (9, 5)),
        (Wait::CLICK, (1, 0)),
    ] {
        assert_eq!(wait.raw(), raw);
        let ev = SceneEvent {
            frame: 4,
            kind: crate::file::SceneEventKind::Pause(wait),
        };
        let (fixed, var) = scene_event(&ev, ByteOrder::Little).unwrap();
        assert_eq!(var[4..8], raw.1.to_le_bytes());
        let back = crate::file::parse_scene_event(&fixed, &var, ByteOrder::Little).unwrap();
        assert_eq!(back, ev);
    }
}
