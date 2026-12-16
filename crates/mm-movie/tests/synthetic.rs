//! Playback rules checked on small movies built here: no content library or sample
//! movies needed, so these always run. Each movie is written as a real chunky file
//! (MVIE, SCEN with GGFR/GGST, TBOX/RTXT, MSND/WAVE) and decoded back.

use std::sync::Arc;

use mm_chunky::group::{write_gg, write_gl, write_gst};
use mm_chunky::writer::{ChunkData, ChunkyWriter};
use mm_core::ByteOrder;
use mm_core::ChunkTag;
use mm_core::stn::{Osk, encode_stn};
use mm_movie::file::tags;
use mm_movie::play::{FRAME_MS, TICK_MS};
use mm_movie::{FrameState, Movie, Player, PlayerOptions, ShotKind, WindowsMeasure};

const LE: ByteOrder = ByteOrder::Little;
const OSK: u16 = 0x0303;

fn head() -> Vec<u8> {
    let mut v = LE.bo_bytes().to_vec();
    v.extend_from_slice(&OSK.to_le_bytes());
    v
}

fn le(vals: &[i32]) -> Vec<u8> {
    vals.iter().flat_map(|v| v.to_le_bytes()).collect()
}

/// A scene event.
enum Ev {
    /// (frame, wit, dts)
    Pause(i32, i32, i32),
    /// (frame, [(chid, sid, cno)]): a sound effect event.
    Sound(i32, Vec<(u32, i32, u32)>),
    /// Start event adding text box `chid`.
    TextBox(u32),
}

struct TextBox {
    chid: u32,
    first: i32,
    rect: [i32; 4],
    story: bool,
    text: String,
    size: i32,
}

#[derive(Default)]
struct SceneDef {
    first: i32,
    last: i32,
    trans: i32,
    events: Vec<Ev>,
    boxes: Vec<TextBox>,
    /// MSND children: (chid, MSND cno).
    sounds: Vec<(u32, u32)>,
}

/// A RIFF WAVE of `ms` milliseconds (8-bit mono, 11025 Hz).
fn wave(ms: u32) -> Vec<u8> {
    let n = 11025 * ms / 1000;
    let mut w = b"RIFF\0\0\0\0WAVEfmt ".to_vec();
    w.extend(16u32.to_le_bytes());
    w.extend(1u16.to_le_bytes());
    w.extend(1u16.to_le_bytes());
    w.extend(11025u32.to_le_bytes());
    w.extend(11025u32.to_le_bytes());
    w.extend(1u16.to_le_bytes());
    w.extend(8u16.to_le_bytes());
    w.extend(b"data");
    w.extend(n.to_le_bytes());
    w.extend(std::iter::repeat_n(0x80u8, n as usize));
    w
}

/// Build a movie: scenes, and user sounds (MSND cno, length in ms).
fn build(scenes: &[SceneDef], sounds: &[(u32, u32)]) -> Vec<u8> {
    let mut w = ChunkyWriter::new(ChunkTag::new(b"CHMP"));
    let raw = ChunkData::Raw;
    let mut mfp = head();
    mfp.extend(2i16.to_le_bytes());
    mfp.extend(2i16.to_le_bytes());
    w.add(tags::MVIE, 1u32, raw(mfp)).unwrap();
    w.set_name(tags::MVIE, 1u32, "Synthetic").unwrap();
    w.add(
        tags::GST,
        1u32,
        raw(write_gst(LE, Osk::SbWin, 28, &[]).unwrap()),
    )
    .unwrap();
    w.add_child((tags::MVIE, 1u32), (tags::GST, 1u32), 0u32)
        .unwrap();
    for &(cno, ms) in sounds {
        let mut f = head();
        f.extend(le(&[2, 0x10000, 0]));
        w.add(tags::MSND, cno, raw(f)).unwrap();
        w.add(ChunkTag::new(b"WAVE"), cno, raw(wave(ms))).unwrap();
        w.add_child((tags::MSND, cno), (ChunkTag::new(b"WAVE"), cno), 0u32)
            .unwrap();
        w.add_child((tags::MVIE, 1u32), (tags::MSND, cno), cno)
            .unwrap();
    }
    let mut cno = 100u32;
    for (i, s) in scenes.iter().enumerate() {
        let scn = 10 + i as u32;
        let mut h = head();
        h.extend(le(&[s.last, s.first, s.trans]));
        w.add(tags::SCEN, scn, raw(h)).unwrap();
        w.add_child((tags::MVIE, 1u32), (tags::SCEN, scn), i as u32)
            .unwrap();
        let mut frame: Vec<(Vec<u8>, Vec<u8>)> = Vec::new();
        let mut start: Vec<(Vec<u8>, Vec<u8>)> = Vec::new();
        for e in &s.events {
            match e {
                Ev::Pause(f, wit, dts) => frame.push((le(&[*f, 5]), le(&[*wit, *dts]))),
                Ev::Sound(f, tagcs) => {
                    let mut v = le(&[0x10000, 2, 0, tagcs.len() as i32]);
                    for &(chid, sid, cno) in tagcs {
                        v.extend(chid.to_le_bytes());
                        v.extend(sid.to_le_bytes());
                        v.extend(0u32.to_le_bytes());
                        v.extend(tags::MSND.0.to_le_bytes());
                        v.extend(cno.to_le_bytes());
                    }
                    frame.push((le(&[*f, 1]), v));
                }
                Ev::TextBox(chid) => start.push((le(&[0, 2]), chid.to_le_bytes().to_vec())),
            }
        }
        for (k, list) in [(0u32, &frame), (1, &start)] {
            let ents: Vec<(&[u8], &[u8])> = list.iter().map(|(a, b)| (&a[..], &b[..])).collect();
            let tag = if k == 0 { tags::GGFR } else { tags::GGST };
            cno += 1;
            w.add(tag, cno, raw(write_gg(LE, OSK, 8, &ents).unwrap()))
                .unwrap();
            w.add_child((tags::SCEN, scn), (tag, cno), k).unwrap();
        }
        for tb in &s.boxes {
            cno += 1;
            let tbox = cno;
            let mut h = head();
            let [l, t, r, b] = tb.rect;
            h.extend(le(&[
                tb.first,
                i32::MAX,
                l,
                r,
                t,
                b,
                0,
                i32::from(tb.story),
            ]));
            w.add(tags::TBOX, tbox, raw(h)).unwrap();
            w.add_child((tags::SCEN, scn), (tags::TBOX, tbox), tb.chid)
                .unwrap();
            cno += 1;
            let rtxt = cno;
            let mut rdop = head();
            rdop.extend(le(&[tb.rect[2] - tb.rect[0], tb.size, -1]));
            rdop.extend(encode_stn("Comic Sans MS").unwrap());
            w.add(tags::RTXT, rtxt, raw(rdop)).unwrap();
            w.add_child((tags::TBOX, tbox), (tags::RTXT, rtxt), 0u32)
                .unwrap();
            let mut text = OSK.to_le_bytes().to_vec();
            text.extend(tb.text.bytes());
            for (tag, data) in [
                (ChunkTag::new(b"TEXT"), text),
                (ChunkTag::new(b"GLMP"), write_gl(LE, OSK, 8, &[]).unwrap()),
            ] {
                cno += 1;
                w.add(tag, cno, raw(data)).unwrap();
                w.add_child((tags::RTXT, rtxt), (tag, cno), 0u32).unwrap();
            }
        }
        for &(chid, msnd) in &s.sounds {
            w.add_child((tags::SCEN, scn), (tags::MSND, msnd), chid)
                .unwrap();
        }
    }
    w.finish().unwrap()
}

fn movie(scenes: &[SceneDef], sounds: &[(u32, u32)]) -> Arc<Movie> {
    let lib = mm_content::Library::new();
    Arc::new(Movie::load_bytes(&lib, build(scenes, sounds)).expect("synthetic movie loads"))
}

fn play(m: &Arc<Movie>) -> Vec<FrameState> {
    Player::new(m.clone(), PlayerOptions::default()).collect()
}

fn end(states: &[FrameState]) -> f64 {
    states.last().map_or(0.0, |f| f.time_ms + f.duration_ms())
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-6
}

fn scene(first: i32, last: i32) -> SceneDef {
    SceneDef {
        first,
        last,
        ..SceneDef::default()
    }
}

#[test]
fn frames_are_a_sixth_of_a_second_and_start_a_tick_in() {
    let m = movie(&[scene(1, 3), scene(5, 6)], &[]);
    assert!(m.data.warnings.is_empty(), "{:?}", m.data.warnings);
    let s = play(&m);
    let frames: Vec<_> = s.iter().map(|f| (f.scene, f.frame)).collect();
    assert_eq!(frames, [(0, 1), (0, 2), (0, 3), (1, 5), (1, 6)]);
    // The first frame command is one tick after the first picture.
    assert!(close(s[1].time_ms, TICK_MS));
    assert!(close(s[2].time_ms, TICK_MS + FRAME_MS));
    // The cut to scene 1 happens at the frame command of its last frame.
    assert!(close(s[3].time_ms, TICK_MS + 2.0 * FRAME_MS));
    // The last frame's command runs a frame period after it is shown, then the
    // picture stays one more frame period.
    assert!(close(s[4].time_ms, TICK_MS + 3.0 * FRAME_MS));
    assert!(close(end(&s), TICK_MS + 5.0 * FRAME_MS));
    assert!(s.last().unwrap().last);
}

#[test]
fn timed_pauses_last_at_least_a_tick() {
    for (dts, want) in [(0, 1.0), (-3, 1.0), (1, 1.0), (30, 30.0)] {
        let mut sd = scene(1, 2);
        sd.events.push(Ev::Pause(1, 3, dts));
        let s = play(&movie(&[sd], &[]));
        // Frame 1's pause holds it; frame 2 comes a frame period after the pause.
        let p = s[0].pause.expect("pause recorded");
        assert!(close(p.duration_ms, want * TICK_MS), "dts {dts}: {p:?}");
        assert!(close(s[1].time_ms, TICK_MS + want * TICK_MS));
    }
}

#[test]
fn sound_pauses_end_on_a_tick_and_missing_user_sounds_are_skipped() {
    // Frame 1 plays two sounds: chid 7 has no MSND in the scene (skipped, not the end of
    // the list), chid 3 is a 1000 ms wave (queued after the first sound slot).
    let mut sd = scene(1, 2);
    sd.events.push(Ev::Sound(1, vec![(7, 0, 999), (3, 0, 0)]));
    sd.events.push(Ev::Pause(1, 2, 0));
    sd.sounds.push((3, 50));
    let m = movie(&[sd], &[(50, 1000)]);
    let s = play(&m);
    let cues: Vec<_> = s.iter().flat_map(|f| &f.sounds_started).collect();
    assert_eq!(cues.len(), 1, "the resolvable sound plays");
    let c = cues[0];
    assert!(close(c.start_ms, TICK_MS));
    assert!(close(c.end_ms.unwrap(), TICK_MS + 1000.0));
    // The pause polls every tick: 1000 ms is 60 ticks exactly.
    let p = s[0].pause.unwrap();
    assert!(close(p.duration_ms, 1000.0), "{p:?}");
}

#[test]
fn end_fade_is_decided_when_the_last_frame_advances() {
    // The last frame pauses 200 ms, then the movie checks whether anything plays: a
    // 100 ms sound is over, a 300 ms one is not (though it is over by the end of the
    // last frame period, 367 ms) and fades out.
    for (ms, fades) in [(100, false), (300, true)] {
        let mut sd = scene(1, 1);
        sd.events.push(Ev::Sound(1, vec![(3, 0, 0)]));
        sd.sounds.push((3, 50));
        sd.events.push(Ev::Pause(1, 3, 12));
        let s = play(&movie(&[sd], &[(50, ms)]));
        let last = s.last().unwrap();
        assert_eq!(last.fade_out.is_some(), fades, "{ms} ms sound");
    }
}

#[test]
fn credits_scroll_by_their_natural_height_and_seek_picture_poses_them() {
    let text = "Credits\r".repeat(30);
    let mut sd = scene(1, 2);
    sd.boxes.push(TextBox {
        chid: 4,
        first: 1,
        rect: [10, 10, 300, 110],
        story: false,
        text: text.clone(),
        size: 14,
    });
    sd.events.push(Ev::TextBox(4));
    let m = movie(&[sd], &[]);
    let tb = &m.data.scenes[0].text_boxes[0];
    let [l, t, r, b] = mm_movie::play::text_area(tb.rect);
    let natural = mm_movie::TextMeasure::natural_height(&WindowsMeasure, &tb.text, r - l);
    // 30 lines + the final paragraph mark, 19 px each (Comic Sans MS 14 px).
    assert_eq!(natural, 31 * 19);
    let s = play(&m);
    let scrolls = s
        .iter()
        .filter(|f| matches!(f.kind, ShotKind::Scroll { .. }))
        .count() as i32;
    assert_eq!(scrolls, natural - (b - t));
    let last_scroll = s
        .iter()
        .rev()
        .find(|f| matches!(f.kind, ShotKind::Scroll { .. }))
        .unwrap();
    assert_eq!(last_scroll.text_boxes[0].scroll, scrolls);

    // Every picture can be reached directly, posed, in any order.
    let mut p = Player::new(m.clone(), PlayerOptions::default());
    for k in [5u64, 2, 40, 40, 0, s.len() as u64 - 1, 7] {
        let f = p.seek_picture(k).unwrap();
        assert_eq!(f.index, k);
        assert!(f.posed);
        let want = &s[k as usize];
        assert_eq!(
            (f.kind, f.scene, f.frame),
            (want.kind, want.scene, want.frame)
        );
        assert!(close(f.time_ms, want.time_ms));
        // The player goes on from there.
        assert_eq!(
            p.next_frame().map(|f| f.index),
            s.get(k as usize + 1).map(|f| f.index)
        );
    }
    assert!(p.seek_picture(s.len() as u64).is_none());
    // seek() to the frame being shown rewinds; to a later one plays on.
    let f = p.seek(0, 2).unwrap();
    assert_eq!((f.frame, f.kind), (2, ShotKind::Frame));
    let f = p.seek(0, 1).unwrap();
    assert_eq!((f.frame, f.kind, f.index), (1, ShotKind::Frame, 0));
}

#[test]
fn damaged_frame_ranges_are_repaired() {
    let m = movie(&[scene(1, i32::MAX), scene(9, 2)], &[]);
    assert_eq!(m.data.warnings.len(), 2, "{:?}", m.data.warnings);
    assert_eq!(m.data.scenes[0].frame_count(), 1_000_000);
    assert_eq!(m.data.scenes[1].frame_count(), 1);
    // Playing is bounded (a million frames is long, but it is not checked here).
    let p = Player::new(
        m,
        PlayerOptions {
            pose: false,
            ..PlayerOptions::default()
        },
    );
    assert_eq!(p.take(100).count(), 100);
}

#[test]
fn oversized_render_settings_are_refused() {
    use mm_movie::render::{FrameRenderer, RenderSettings};
    let m = movie(&[scene(0, 3)], &[]);
    let ok = RenderSettings {
        scale: 5,
        supersample: 3,
        ..Default::default()
    };
    assert!(ok.validate().is_ok());
    let mut r = FrameRenderer::new(m.clone(), ok).unwrap();
    for bad in [(8, 4), (16, 8), (0, 1), (1, 0), (17, 1)] {
        let s = RenderSettings {
            scale: bad.0,
            supersample: bad.1,
            ..Default::default()
        };
        assert!(s.validate().is_err(), "{bad:?}");
        assert!(FrameRenderer::new(m.clone(), s).is_err(), "{bad:?}");
        assert!(r.set_settings(s).is_err(), "{bad:?}");
        assert_eq!(r.settings(), ok);
    }
}

#[test]
fn output_layouts() {
    use mm_movie::render::{Fit, RenderSettings};
    let at = |w, h, fit| {
        let l = RenderSettings {
            size: Some((w, h)),
            fit,
            ..Default::default()
        }
        .layout();
        (l.x, l.y, l.stage_width, l.stage_height)
    };
    // 544x306 is exactly 16:9.
    assert_eq!(at(1920, 1080, Fit::Letterbox), (0, 0, 1920, 1080));
    assert_eq!(at(3840, 2160, Fit::Crop), (0, 0, 3840, 2160));
    // 4:3: bars above and below, or the sides cut off.
    assert_eq!(at(1440, 1080, Fit::Letterbox), (0, 135, 1440, 810));
    assert_eq!(at(1440, 1080, Fit::Crop), (-240, 0, 1920, 1080));
    assert_eq!(at(1440, 1080, Fit::Stretch), (0, 0, 1440, 1080));
    // Taller than wide: pillarbox... of a 16:9 stage, bars above and below.
    assert_eq!(at(1080, 1920, Fit::Letterbox), (0, 656, 1080, 608));
    // Ultra-wide: bars on the sides.
    assert_eq!(at(2560, 1080, Fit::Letterbox), (320, 0, 1920, 1080));
    // Without a size: 544x306 times the scale.
    let l = RenderSettings {
        scale: 2,
        ..Default::default()
    }
    .layout();
    assert_eq!(
        (l.width, l.height, l.stage_width, l.stage_height),
        (1088, 612, 1088, 612)
    );
    assert!(
        RenderSettings {
            size: Some((8, 8)),
            ..Default::default()
        }
        .validate()
        .is_err()
    );
}

#[test]
fn letterboxed_render_has_bars() {
    use mm_movie::render::{FrameRenderer, RenderSettings};
    let m = movie(&[scene(0, 3)], &[]);
    let f = Player::new(m.clone(), PlayerOptions::default())
        .next_frame()
        .unwrap();
    let mut r = FrameRenderer::new(
        m,
        RenderSettings {
            size: Some((320, 240)),
            ..Default::default()
        },
    )
    .unwrap();
    let img = r.render(&f);
    assert_eq!((img.width, img.height), (320, 240));
    assert!(img.rgba.chunks(4).all(|p| p[3] == 255));
}

/// Retail fills a text box's background inside its 5 px border (seen in retail 1.0, see
/// docs/retail-testing.md).
#[test]
fn text_box_background_stays_inside_the_border() {
    use mm_movie::render::{FrameRenderer, RenderSettings};
    use mm_movie::text::{Acr, RichText};
    let r = FrameRenderer::new(movie(&[scene(0, 3)], &[]), RenderSettings::default()).unwrap();
    let text = RichText {
        text: String::new(),
        default_font: "Arial".into(),
        default_size: 12,
        default_width: 100,
        background: Acr::Rgb([1, 2, 3]),
        runs: Vec::new(),
        paragraphs: Vec::new(),
        unknown_sprms: Vec::new(),
    };
    let mut img = mm_image::RgbaImage {
        width: 544,
        height: 306,
        rgba: vec![0; 544 * 306 * 4],
    };
    r.draw_text_box(&mut img, &text, [20, 30, 120, 90], 0, &Default::default());
    let filled = |x: usize, y: usize| img.rgba[(y * 544 + x) * 4 + 3] != 0;
    let area = (0..306 * 544).filter(|&i| filled(i % 544, i / 544)).count();
    assert_eq!(area, 90 * 50);
    assert!(filled(25, 35) && filled(114, 84));
    assert!(!filled(24, 35) && !filled(25, 34) && !filled(115, 84) && !filled(114, 85));
}

/// Made-up content: one sound (`MSND` 7) of `ms` milliseconds, with the other files an
/// edition is recognised by, written by `creator`.
fn content(dir: &str, creator: &[u8; 4], ms: u32) -> mm_content::Library {
    let raw = ChunkData::Raw;
    let msnd = || {
        let mut f = head();
        f.extend(le(&[2, 0x10000, 0]));
        f
    };
    let wav = ChunkTag::new(b"WAVE");
    let mut snds = ChunkyWriter::new(ChunkTag::new(b"CHMP"));
    snds.add(tags::MSND, 7u32, raw(msnd())).unwrap();
    snds.set_loner(tags::MSND, 7u32, true).unwrap();
    snds.add(wav, 7u32, raw(wave(ms))).unwrap();
    snds.add_child((tags::MSND, 7u32), (wav, 7u32), 0).unwrap();
    let small = |tag: &[u8; 4]| {
        let mut w = ChunkyWriter::new(ChunkTag::new(creator));
        w.add(ChunkTag::new(tag), 0u32, raw(head())).unwrap();
        w.finish().unwrap()
    };
    mm_content::Library::from_files([
        (format!("{dir}/SNDS.3CN"), snds.finish().unwrap()),
        (format!("{dir}/SOUND.3TH"), small(b"SVTH")),
        (format!("{dir}/TDFS.3CN"), small(b"TDF ")),
    ])
    .unwrap()
}

/// What was read from another library, or from this one before it changed, is never
/// taken for this one's: the sources a movie binds look the same in all of them.
#[test]
fn a_changed_library_shares_nothing() {
    use mm_content::{Edition, EditionChoice, Library, SID_3DMM};
    let mut s = scene(1, 3);
    s.events.push(Ev::Sound(1, vec![(0, SID_3DMM, 7)]));
    let bytes = build(&[s], &[]);
    let ms = |m: &Movie| {
        let (_, s) = m.sounds().next().expect("the sound");
        s.info.duration_ms.expect("its length").round() as u32
    };
    let after = |lib: &Library, before: &Movie| {
        let m = Movie::load_after(lib, bytes.clone(), before).unwrap();
        assert_eq!(m.sources, before.sources, "the bindings don't tell");
        m
    };
    // The US disc's, then the UK disc's voices.
    let mut both = content("3DMOVIE", b"CHMP", 100);
    both.merge(content("3DMOVIEMAKER", b"CHED", 200));
    let (us, _) = both.with_edition(EditionChoice::all(Edition::Us));
    let (uk, used) = both.with_edition(EditionChoice::all(Edition::Uk));
    assert_eq!(used.sounds, Some(Edition::Uk));
    let m = Movie::load_bytes(&us, bytes.clone()).unwrap();
    assert_eq!(ms(&m), 100);
    assert_eq!(ms(&after(&uk, &m)), 200);
    assert_eq!(ms(&after(&us, &after(&uk, &m))), 100);

    // A pack's files put in front of a product's, in the same library.
    let mut lib = us.clone();
    let m = after(&lib, &m);
    let front = content("3DMOVIE", b"CHMP", 300);
    lib.layer_product(SID_3DMM, &front.products()[0]).unwrap();
    assert_eq!(ms(&after(&lib, &m)), 300);

    // The same library, and a clone of it, do share.
    let shared = |lib: &Library, m: &Movie| {
        let sound = |m: &Movie| m.sounds().next().unwrap().1.clone();
        Arc::ptr_eq(&sound(&after(lib, m)), &sound(m))
    };
    let m = after(&lib, &m);
    assert!(shared(&lib, &m) && shared(&lib.clone(), &m));
}

/// How long sounds are heard, in frames.
#[test]
fn sound_spans() {
    let mut a = scene(1, 20);
    // 1 s = 6 frames; replaced by another sound effect after 3.
    a.events = vec![
        Ev::Sound(4, vec![(1, 0, 1)]),
        Ev::Sound(7, vec![(2, 0, 2)]),
        Ev::Sound(18, vec![(1, 0, 1)]),
    ];
    a.sounds = vec![(1, 1), (2, 2)];
    let m = movie(&[scene(1, 3), a, scene(1, 3)], &[(1, 1000), (2, 500)]);
    let t = mm_movie::scene_tracks(&m, 1);
    let spans: Vec<_> = t
        .sounds
        .iter()
        .map(|s| (s.first, s.last, s.arid, s.looping, s.timed, s.motion))
        .collect();
    assert_eq!(
        spans,
        [
            (4, 6, None, false, true, false),
            (7, 9, None, false, true, false),
            // Goes on past the scene's end.
            (18, 20, None, false, true, false),
        ]
    );
    assert!(t.actors.is_empty() && t.scene == 1);
    assert!(mm_movie::scene_tracks(&m, 0).sounds.is_empty());
    assert!(mm_movie::scene_tracks(&m, 9).sounds.is_empty(), "no scene");
}
