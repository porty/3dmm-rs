//! Sounds played on their own from the sound lists, on a virtual device: no test opens a
//! real one. Those with "content" in their name need `MM_CONTENT_DIR` (skipped without).

use super::*;
use crate::audio::{EditorAudio, Feed};
use crate::sound_panel::{PreviewFrom, SoundTab};
use crate::tool_tests::wave;
use mm_audio::output::CaptureOut;
use mm_audio::timeline::Timeline;
use mm_core::{ChunkNumber, ChunkTag};
use mm_edit::SoundTarget;
use mm_movie::file::SoundType;

const SONG: &[u8] =
    b"MThd\0\0\0\x06\0\0\0\x01\0\x60MTrk\0\0\0\x0d\0\x90\x3c\x64\x81\x40\x80\x3c\0\0\xff\x2f\0";

/// The scene's sounds at this frame, in the library and in the inspector.
const HERE: PreviewFrom = PreviewFrom::Here {
    inspector: false,
    target: SoundTarget::Scene,
    sty: SoundType::Effect,
    scene: 0,
    frame: 1,
};
const INSPECTOR: PreviewFrom = PreviewFrom::Here {
    inspector: true,
    target: SoundTarget::Scene,
    sty: SoundType::Effect,
    scene: 0,
    frame: 1,
};

/// A studio without content: a scene (its background missing) and the Sounds tab open,
/// with sound whose device opens when the test says so.
fn bare() -> (Studio, Feed) {
    let mut s = Studio::new(None, String::new());
    let (audio, feed) = EditorAudio::opening();
    s.audio = audio;
    s.run(&mut SceneCommand::Add {
        at: 0,
        background: BackgroundInfo {
            tag: Tag {
                sid: 2,
                ctg: ChunkTag::new(b"BKGD"),
                cno: ChunkNumber(1),
            },
            name: "Nowhere".into(),
            cameras: 1,
            sound: None,
            products: Vec::new(),
        },
        camera: 0,
    })
    .expect("a scene");
    s.open_library(LibTab::Sounds);
    (s, feed)
}

/// `bare` with its output open and running, two effects ("a", "b") and a song imported.
fn ready() -> (Studio, Feed, CaptureOut, [Tag; 3]) {
    let (mut s, feed) = bare();
    let tags = [
        s.import_sound("a.wav", wave()).unwrap(),
        s.import_sound("b.wav", wave_of(0.25)).unwrap(),
        s.import_sound("tune.mid", SONG.to_vec()).unwrap(),
    ];
    let mut cap = feed.open();
    cap.pump(0.1);
    s.sound_tick(0.1);
    (s, feed, cap, tags)
}

/// The test's wave cut to `seconds`.
fn wave_of(seconds: f64) -> Vec<u8> {
    let mut w = wave();
    let n = ((22_050.0 * seconds) as usize) * 2;
    w.truncate(44 + n);
    w[4..8].copy_from_slice(&(36 + n as u32).to_le_bytes());
    w[40..44].copy_from_slice(&(n as u32).to_le_bytes());
    w
}

/// Play on from clock `from` to `to` as the app ticks; returns what was heard (mono).
fn run(s: &mut Studio, cap: &mut CaptureOut, from: f64, to: f64) -> Vec<f32> {
    cap.take();
    let mut t = from;
    while t < to {
        t += 0.02;
        cap.pump(t);
        s.sound_tick(t);
    }
    cap.take().chunks(2).map(|f| f[0]).collect()
}

fn loud(v: &[f32]) -> usize {
    v.iter().filter(|x| x.abs() > 1e-4).count()
}

fn font() -> std::sync::Arc<mm_audio::soundfont::SoundFont> {
    mm_audio::soundfont::parse(&mm_audio::soundfont::test_font()).unwrap()
}

#[test]
fn choosing_a_sound_plays_it_once_and_the_button_comes_back() {
    let (mut s, _feed, mut cap, [a, b, _]) = ready();
    assert!(!s.audio.previewing(), "importing plays nothing");
    let before = (s.project.generation, s.cursor(), s.modified());
    let bytes = s.project.save_bytes(None).unwrap().0;
    let undo = s.project.editor.undo_label().map(str::to_string);

    s.choose_sound(a);
    assert_eq!(s.sound.pick, Some(a));
    assert!(s.audio.is_preview(&[a]) && !s.audio.is_preview(&[b]));
    let heard = run(&mut s, &mut cap, 0.1, 2.0);
    // All of its second, from the start, and then silence.
    let n = loud(&heard);
    assert!((46_000..49_000).contains(&n), "{n} samples of 48000");
    assert!(!s.audio.previewing() && s.sound.preview.is_none());
    assert!(s.audio.preview_wake(2.0).is_none(), "idle again");
    assert_eq!(s.audio.heard.len(), 1);

    // The same row again: again from the start.
    s.choose_sound(a);
    assert!(loud(&run(&mut s, &mut cap, 2.0, 4.0)) > 46_000);
    assert_eq!(s.audio.heard.len(), 2);

    // Nothing of the movie changed.
    assert_eq!(before, (s.project.generation, s.cursor(), s.modified()));
    assert_eq!(undo.as_deref(), s.project.editor.undo_label());
    assert_eq!(bytes, s.project.save_bytes(None).unwrap().0);
}

#[test]
fn another_sound_replaces_it_and_the_button_stops_it() {
    let (mut s, _feed, mut cap, [a, b, _]) = ready();
    s.choose_sound(a);
    run(&mut s, &mut cap, 0.1, 0.4);
    // Many at once: only the last is ever given to the output.
    for _ in 0..50 {
        s.choose_sound(a);
        s.choose_sound(b);
    }
    assert!(s.audio.is_preview(&[b]));
    let n = loud(&run(&mut s, &mut cap, 0.4, 2.0));
    assert!((11_000..13_500).contains(&n), "a quarter second of b: {n}");
    assert_eq!(s.audio.heard.len(), 2);

    // The button: plays (and chooses the row), stops, plays.
    s.press_play(vec![a], PreviewFrom::List);
    assert!(s.audio.is_preview(&[a]) && s.sound.pick == Some(a));
    assert!(loud(&run(&mut s, &mut cap, 2.0, 2.5)) > 10_000);
    s.press_play(vec![a], PreviewFrom::List);
    assert!(!s.audio.previewing() && s.sound.pick == Some(a));
    assert_eq!(loud(&run(&mut s, &mut cap, 2.5, 3.5)), 0);
}

#[test]
fn waits_for_the_device() {
    let (mut s, feed) = bare();
    let a = s.import_sound("a.wav", wave()).unwrap();
    let b = s.import_sound("b.wav", wave_of(0.25)).unwrap();
    s.choose_sound(a);
    for i in 0..50 {
        s.sound_tick(f64::from(i) * 0.05);
    }
    assert!(s.audio.previewing() && s.audio.heard.is_empty(), "kept");
    // The user moved on: the first is never heard.
    s.choose_sound(b);
    let mut cap = feed.open();
    s.sound_tick(3.0);
    assert!(s.audio.heard.is_empty(), "not before its first callback");
    let n = loud(&run(&mut s, &mut cap, 3.0, 5.0));
    assert!((11_000..13_500).contains(&n), "b from its start: {n}");
    assert_eq!(s.audio.heard.len(), 1);

    // Stopped while it waits: nothing is played late.
    let (mut s, feed) = bare();
    let a = s.import_sound("a.wav", wave()).unwrap();
    s.choose_sound(a);
    s.sound_tick(0.1);
    s.sound.tab = SoundTab::Class(SoundType::Effect);
    assert!(s.sound_tick(0.2));
    let mut cap = feed.open();
    assert_eq!(loud(&run(&mut s, &mut cap, 0.2, 2.0)), 0);
    assert!(s.audio.heard.is_empty());
}

#[test]
fn a_device_that_fails_is_said() {
    let (mut s, feed) = bare();
    let a = s.import_sound("a.wav", wave()).unwrap();
    s.choose_sound(a);
    feed.out.send(Err("no card".into())).ok().unwrap();
    assert!(s.sound_tick(0.1));
    assert!(!s.audio.previewing());
    assert!(
        s.status.contains("“a”") && s.status.contains("no card"),
        "{}",
        s.status
    );
    // And at once from then on: the button never sticks.
    s.status.clear();
    s.press_play(vec![a], PreviewFrom::List);
    assert!(!s.audio.previewing() && s.status.contains("no card"));
}

#[test]
fn sound_off() {
    let (mut s, _feed) = bare();
    let a = s.import_sound("a.wav", wave()).unwrap();
    s.audio = EditorAudio::new(false);
    s.playing = true;
    s.choose_sound(a);
    assert_eq!(s.sound.pick, Some(a), "still chosen");
    assert!(!s.audio.previewing() && !s.sound_tick(0.1));
    assert_eq!(s.status, "“a” is not played: sound is off");
    assert!(s.playing, "nothing plays, so nothing pauses");
    assert_eq!(s.audio.preview_wake(0.1), None);
}

#[test]
fn music_waits_for_the_soundfont() {
    let (mut s, feed, mut cap, [a, _, song]) = ready();
    s.choose_sound(song);
    assert_eq!(loud(&run(&mut s, &mut cap, 0.1, 1.0)), 0);
    assert!(s.audio.previewing() && s.audio.heard.is_empty());
    assert!(s.audio.wants_font());
    feed.font.send(Ok(font())).unwrap();
    assert!(loud(&run(&mut s, &mut cap, 1.0, 4.0)) > 1000);
    assert!(!s.audio.previewing());
    assert_eq!(s.audio.heard.len(), 1);

    // Moved on to an effect while the SoundFont loads: the effect plays, the song never.
    let (mut s, feed, mut cap, [_, _, song]) = {
        let r = ready();
        assert_eq!(r.3[0], a);
        r
    };
    s.choose_sound(song);
    run(&mut s, &mut cap, 0.1, 0.5);
    s.choose_sound(a);
    assert!(!s.audio.wants_font(), "a wave needs none");
    run(&mut s, &mut cap, 0.5, 2.0);
    feed.font.send(Ok(font())).unwrap();
    assert_eq!(loud(&run(&mut s, &mut cap, 2.0, 4.0)), 0);
    assert_eq!(s.audio.heard.len(), 1);
    assert!(!s.audio.heard[0].has_midi());
}

#[test]
fn music_without_a_soundfont_is_said() {
    let (mut s, feed, mut cap, [a, _, song]) = ready();
    s.choose_sound(song);
    feed.font.send(Err("none found".into())).unwrap();
    run(&mut s, &mut cap, 0.1, 0.2);
    assert!(!s.audio.previewing());
    assert!(
        s.status.contains("“tune”") && s.status.contains("SoundFont"),
        "{}",
        s.status
    );
    // The note goes with the next sound that plays.
    s.choose_sound(a);
    assert_eq!(s.status, "");
}

/// The movie's mixer is loaded again after a preview, and each stops the other.
#[test]
fn the_movie_and_previews_take_turns() {
    let (mut s, _feed, mut cap, [a, ..]) = ready();
    // A movie of no scenes does: its timeline is what is looked for.
    let bytes = Studio::new(None, String::new())
        .project
        .save_bytes(None)
        .unwrap()
        .0;
    let movie = Arc::new(mm_movie::Movie::load_bytes(&Library::new(), bytes).unwrap());
    let g = s.project.generation;
    let is_movie = |t: &Arc<Timeline>| t.cues.is_empty();
    let play = |s: &mut Studio| {
        s.audio.start(&movie, g);
        s.playing = true;
    };
    play(&mut s);
    run(&mut s, &mut cap, 0.1, 0.3);
    assert_eq!(s.audio.heard.len(), 1);
    assert!(is_movie(&s.audio.heard[0]));

    // A preview pauses the movie.
    s.choose_sound(a);
    assert!(!s.playing);
    run(&mut s, &mut cap, 0.3, 0.6);
    assert_eq!(s.audio.heard.len(), 2);
    assert!(!is_movie(&s.audio.heard[1]));

    // Play stops it, and the movie's own timeline is heard (the same generation).
    play(&mut s);
    assert!(!s.audio.previewing());
    assert_eq!(loud(&run(&mut s, &mut cap, 0.6, 1.0)), 0);
    assert_eq!(s.audio.heard.len(), 3);
    assert!(is_movie(&s.audio.heard[2]));
    assert_eq!(s.audio.generation(), Some(g));

    // Also after one that ended by itself with the movie paused.
    s.playing = false;
    run(&mut s, &mut cap, 1.0, 1.2);
    s.choose_sound(a);
    run(&mut s, &mut cap, 1.2, 3.0);
    assert!(!s.audio.previewing());
    assert_eq!(s.audio.heard.len(), 4, "nothing is made while paused");
    play(&mut s);
    run(&mut s, &mut cap, 3.0, 3.2);
    assert!(s.audio.heard.len() == 5 && is_movie(&s.audio.heard[4]));
}

/// It stops when its row goes: tab, filter, panel, delete and undo, another movie.
#[test]
fn it_stops_with_its_row() {
    let stops = |what: &str, f: &dyn Fn(&mut Studio)| {
        let (mut s, _feed, mut cap, [a, ..]) = ready();
        s.choose_sound(a);
        run(&mut s, &mut cap, 0.1, 0.3);
        assert!(s.audio.previewing(), "{what}");
        f(&mut s);
        run(&mut s, &mut cap, 0.3, 0.32);
        assert!(!s.audio.previewing() && s.sound.preview.is_none(), "{what}");
        assert_eq!(loud(&run(&mut s, &mut cap, 0.32, 0.6)), 0, "{what}");
    };
    stops("sub-tab", &|s| {
        s.sound.tab = SoundTab::Class(SoundType::Speech)
    });
    stops("filter", &|s| {
        s.sound.filter = mm_gui::rune::TextEdit::new("tun")
    });
    stops("library tab", &|s| s.open_library(LibTab::Text));
    stops("library hidden", &|s| s.toggle_library());
    stops("new movie", &|s| s.new_movie());
    stops("undo of its import", &|s| {
        for _ in 0..3 {
            s.undo();
        }
        assert_eq!(s.sound_list().len(), 0);
    });

    // What leaves the row there doesn't stop it.
    let (mut s, _feed, mut cap, [a, ..]) = ready();
    s.choose_sound(a);
    run(&mut s, &mut cap, 0.1, 0.2);
    s.sound.filter = mm_gui::rune::TextEdit::new("A");
    s.add_sound();
    s.undo();
    s.undo(); // the song's import
    run(&mut s, &mut cap, 0.2, 0.3);
    assert!(s.audio.is_preview(&[a]));
}

/// An undo and another import put another sound at the same number: neither the preview
/// nor the length shown is taken for the old one's.
#[test]
fn numbers_used_again() {
    let (mut s, feed) = bare();
    let a = s.import_sound("a.wav", wave()).unwrap();
    let long = s.sound_ms(&a).unwrap();
    assert!((950.0..1060.0).contains(&long), "{long}");
    let mut cap = feed.open();
    cap.pump(0.1);
    s.sound_tick(0.1);
    s.choose_sound(a);
    run(&mut s, &mut cap, 0.1, 0.2);
    s.undo();
    assert_eq!(s.sound_ms(&a), None);
    let b = s.import_sound("a.wav", wave_of(0.25)).unwrap();
    assert_eq!(a, b, "the number is used again");
    let short = s.sound_ms(&b).unwrap();
    assert!((200.0..300.0).contains(&short), "{short}");
    run(&mut s, &mut cap, 0.2, 0.22);
    assert!(!s.audio.previewing(), "it was the other sound");
    s.undo();
    assert_eq!(s.sound_ms(&b), None);
    s.redo();
    assert_eq!(s.sound_ms(&b), Some(short));
    // Another movie has none at that number.
    s.new_movie();
    assert_eq!(s.sound_ms(&b), None);
}

/// The sounds at this frame have the button and length too, and stop with the frame.
#[test]
fn sounds_at_this_frame() {
    let (mut s, _feed, mut cap, [a, b, _]) = ready();
    s.extend_scene();
    s.set_frame(1);
    s.sound.pick = Some(a);
    s.add_sound();
    s.sound.pick = Some(b);
    s.sound.queue = true;
    s.add_sound();
    s.sound.pick = None;
    s.sound_tick(0.2);
    let here = s.sound.here.as_ref().unwrap().1.clone();
    assert_eq!(here.len(), 1);
    assert_eq!(here[0].sounds, [a, b], "queued: one entry");
    // Played one after another; nothing is chosen in the list.
    s.press_play(here[0].sounds.clone(), HERE);
    assert!(s.audio.is_preview(&[a, b]) && !s.audio.is_preview(&[a]));
    assert_eq!(s.sound.pick, None);
    let n = loud(&run(&mut s, &mut cap, 0.2, 2.5));
    assert!((58_000..62_000).contains(&n), "a and b, 1.25 s: {n}");
    assert!(!s.audio.previewing());
    // Another frame, without it.
    s.press_play(here[0].sounds.clone(), INSPECTOR);
    run(&mut s, &mut cap, 2.5, 2.7);
    assert!(s.audio.previewing());
    s.set_frame(2);
    run(&mut s, &mut cap, 2.7, 2.72);
    assert!(!s.audio.previewing());
}

// ---- content that changes ----

/// Made-up content in directory `dir`, registered as `registered` (a `products.tsv`
/// line), with one sound, "sound `name`", and the files an edition is recognised by,
/// written by `creator`.
fn content(
    dir: &str,
    creator: &[u8; 4],
    (name, seconds): (&str, f64),
    registered: Option<&str>,
) -> Library {
    use mm_chunky::{ChunkData::Raw, ChunkyWriter};
    let (msnd, wav) = (ChunkTag::new(b"MSND"), ChunkTag::new(b"WAVE"));
    let head = [1u8, 0, 3, 3];
    let mut f = head.to_vec();
    for v in [2i32, 0x10000, 0] {
        f.extend(v.to_le_bytes());
    }
    let mut w = ChunkyWriter::new(ChunkTag::new(b"CHMP"));
    w.add(msnd, 7u32, Raw(f)).unwrap();
    w.set_name(msnd, 7u32, &format!("sound {name}")).unwrap();
    w.set_loner(msnd, 7u32, true).unwrap();
    w.add(wav, 7u32, Raw(wave_of(seconds))).unwrap();
    w.add_child((msnd, 7u32), (wav, 7u32), 0).unwrap();
    let small = |tag: &[u8; 4]| {
        let mut w = ChunkyWriter::new(ChunkTag::new(creator));
        w.add(ChunkTag::new(tag), 0u32, Raw(head.to_vec())).unwrap();
        w.finish().unwrap()
    };
    let mut files = vec![
        (format!("{dir}/SNDS.3CN"), w.finish().unwrap()),
        (format!("{dir}/SOUND.3TH"), small(b"GOKD")),
        (format!("{dir}/TDFS.3CN"), small(b"TDF ")),
    ];
    if let Some(r) = registered {
        files.push((format!("{dir}/products.tsv"), r.as_bytes().to_vec()));
    }
    Library::from_files(files).unwrap()
}

const fn sound_7(sid: i32) -> Tag {
    Tag {
        sid,
        ctg: ChunkTag::new(b"MSND"),
        cno: ChunkNumber(7),
    }
}

/// How long the sounds are the movie plays (seconds, to a tenth).
fn cues(t: &Timeline) -> Vec<f64> {
    (t.cues.iter())
        .map(|c| (c.clip.duration_ms() / 100.0).round() / 10.0)
        .collect()
}

/// The content changes under an open movie (the other edition's voices, a pack's files in
/// front of a product's): what is heard, the sounds' names and lengths are the new one's,
/// also while the movie plays.
#[test]
fn another_content_is_heard_at_once() {
    use mm_content::{Edition, EditionChoice};
    let mut both = content("3DMOVIE", b"CHMP", ("us", 1.0), None);
    both.merge(content("3DMOVIEMAKER", b"CHED", ("uk", 0.5), None));
    let us = both.with_edition(EditionChoice::all(Edition::Us)).0;
    let (uk, used) = both.with_edition(EditionChoice::all(Edition::Uk));
    assert_eq!(used.sounds, Some(Edition::Uk));

    let (mut s, feed) = bare();
    s.set_library(Arc::new(us.clone()));
    let mut cap = feed.open();
    cap.pump(0.1);
    s.sound_tick(0.1);
    for _ in 0..12 {
        s.extend_scene();
    }
    s.set_frame(1);
    s.sound.pick = Some(sound_7(2));
    s.add_sound();
    let play = |s: &mut Studio| {
        s.playing = false;
        s.toggle_play();
        assert!(s.playing, "{}", s.status);
        cues(s.audio.heard.last().expect("the movie's sound"))
    };
    assert_eq!(play(&mut s), [1.0]);

    // While it plays.
    s.set_library(Arc::new(uk.clone()));
    s.refresh_shown();
    s.follow_sound();
    assert_eq!(cues(s.audio.heard.last().unwrap()), [0.5], "while playing");
    s.playing = false;

    // Between two plays; a pack in front of sid 2's files.
    s.set_library(Arc::new(us.clone()));
    assert_eq!(play(&mut s), [1.0]);
    s.playing = false;
    let mut layered = us.clone();
    let front = content("3DMOVIE", b"CHMP", ("new", 0.2), None);
    layered.layer_product(2, &front.products()[0]).unwrap();
    s.set_library(Arc::new(layered));
    assert_eq!(play(&mut s), [0.2]);
    s.playing = false;

    // The list, and the sounds at this frame.
    for (lib, name, ms) in [(&uk, "sound uk", 500.0), (&us, "sound us", 1000.0)] {
        s.set_library(Arc::new(lib.clone()));
        s.set_frame(1);
        s.sound_tick(0.1);
        assert_eq!(s.sound_name(&sound_7(2)), name);
        assert!((s.sound_ms(&sound_7(2)).unwrap() - ms).abs() < 60.0);
    }
}

/// Two packs with the same sid: the movie's source list says which one its sounds are of,
/// and the sounds at this frame are played, named and measured from that one. The list is
/// the library's own.
#[test]
fn sounds_at_this_frame_are_the_movies_packs() {
    let pack = |dir: &str, name, seconds| {
        let tsv = format!("5000\tPack {dir}/{dir}\n");
        content(dir, b"CHMP", (name, seconds), Some(&tsv))
    };
    let (a, b) = (pack("PACKA", "of A", 1.0), pack("PACKB", "of B", 0.3));
    let (mut s, feed) = bare();
    s.set_library(Arc::new(b.clone()));
    let mut cap = feed.open();
    cap.pump(0.1);
    s.sound_tick(0.1);
    s.sound.pick = Some(sound_7(5000));
    s.add_sound();
    assert!(
        (s.project.doc().sources().iter()).any(|(sid, t)| *sid == 5000 && t.contains("PACKB")),
        "{}: {:?}",
        s.status,
        s.project.doc().sources()
    );

    // The same movie where pack A has that sid, and pack B another one.
    let mut lib = a;
    lib.merge(b);
    let own = lib.products()[1].sid;
    assert_ne!(own, 5000);
    s.set_library(Arc::new(lib));
    s.sound_tick(0.1);
    let here = s.sound.here.as_ref().unwrap().1.clone();
    assert_eq!(here.len(), 1);
    let of = |s: &Studio, t: &Tag| (s.sound_name(t), s.sound_ms(t).unwrap().round());
    let b = ("sound of B".to_string(), 300.0);
    assert_eq!(of(&s, &here[0].sounds[0]), b);
    s.press_play(here[0].sounds.clone(), HERE);
    assert!(s.audio.previewing(), "{}", s.status);
    let n = loud(&run(&mut s, &mut cap, 0.1, 2.5));
    assert!((13_000..16_000).contains(&n), "0.3 s: {n}");
    // As the movie plays it.
    s.toggle_play();
    assert_eq!(cues(s.audio.heard.last().unwrap()), [0.3]);
    s.playing = false;

    // The library's lists name each its own, and were not mixed up by that.
    assert_eq!(of(&s, &sound_7(5000)), ("sound of A".into(), 1000.0));
    assert_eq!(of(&s, &sound_7(own)), b);
}

/// A preview is of one row: it stops at another frame or scene, also when the same sound
/// starts there too, and the same sound as another type is another row.
#[test]
fn the_same_sound_at_the_next_frame_is_another_one() {
    let (mut s, _feed, mut cap, [a, ..]) = ready();
    s.extend_scene();
    s.sound.pick = Some(a);
    for f in [1, 2] {
        s.set_frame(f);
        s.add_sound();
    }
    let sounds_at = |s: &mut Studio, f| {
        s.set_frame(f);
        s.sound_tick(0.1);
        s.sound.here.as_ref().unwrap().1[0].sounds.clone()
    };
    assert_eq!(sounds_at(&mut s, 2), [a]);
    assert_eq!(sounds_at(&mut s, 1), [a]);
    s.press_play(vec![a], HERE);
    run(&mut s, &mut cap, 0.1, 0.2);
    assert!(s.audio.previewing());
    // A change elsewhere in the movie doesn't stop it.
    s.run(&mut SceneCommand::Rename {
        scene: 0,
        name: "Here".into(),
    });
    run(&mut s, &mut cap, 0.2, 0.3);
    assert!(s.plays_here(&[a], HERE));
    let PreviewFrom::Here {
        inspector,
        target,
        scene,
        frame,
        ..
    } = HERE
    else {
        unreachable!()
    };
    let speech = PreviewFrom::Here {
        inspector,
        target,
        sty: SoundType::Speech,
        scene,
        frame,
    };
    assert!(!s.plays_here(&[a], speech));
    s.set_frame(2);
    run(&mut s, &mut cap, 0.3, 0.32);
    assert!(!s.audio.previewing(), "the next frame's");

    s.set_frame(1);
    s.sound_tick(0.32);
    s.press_play(vec![a], HERE);
    s.duplicate_scene();
    assert_eq!((s.cursor().scene, s.cursor().frame), (Some(1), 1));
    run(&mut s, &mut cap, 0.4, 0.42);
    assert!(!s.audio.previewing(), "the next scene's");
}

#[test]
fn a_null_output_runs_on_the_clock() {
    let (mut s, _feed) = bare();
    let a = s.import_sound("a.wav", wave()).unwrap();
    s.audio = EditorAudio::null();
    s.choose_sound(a);
    s.sound_tick(1.0);
    assert!(s.audio.is_preview(&[a]) && s.audio.heard.len() == 1);
    s.sound_tick(1.02);
    s.sound_tick(1.9);
    assert!(s.audio.previewing());
    assert!(s.sound_tick(2.2) && !s.audio.previewing());
}

// ---- the window ----

pub(crate) type Rt = mm_gui::rune::Runtime<Studio>;

pub(crate) fn window(s: Studio) -> Rt {
    window_of(s, (1400.0, 860.0))
}

pub(crate) fn window_of(s: Studio, size: (f32, f32)) -> Rt {
    fn view(s: &Studio, cx: &mut Cx<Studio>) -> El {
        s.view(cx, &s.theme())
    }
    let env = mm_gui::rune::Env::new(true, 1.0);
    let mut rt = mm_gui::rune::Runtime::new(s, view, size, env);
    // The window's own keys, as in the app.
    rt.on_key = mm_gui::spec::<Studio>().on_key;
    rt.frame(0.0);
    rt.frame(0.02);
    rt
}

pub(crate) fn rect(rt: &Rt, key: &str) -> [f32; 4] {
    rt.presented(key).unwrap_or_else(|| panic!("no {key}")).0
}

pub(crate) fn tap(rt: &mut Rt, [x, y, w, h]: [f32; 4]) {
    let (x, y) = (x + w / 2.0, y + h / 2.0);
    rt.pointer_move(x, y);
    rt.frame(0.02);
    rt.pointer_down(x, y);
    rt.frame(0.02);
    rt.pointer_up(x, y);
    rt.frame(0.02);
    rt.frame(0.02);
}

pub(crate) fn name_of(rt: &Rt, key: &str) -> String {
    let e = rt.elements();
    let e = e.iter().find(|e| e.key.as_deref() == Some(key)).unwrap();
    e.label.clone().unwrap_or_default()
}

/// Pressing the button in a row is not also a press of the row (which would start it
/// again, or at once after a stop); Up and Down choose, and so play.
#[test]
fn presses_in_the_window() {
    let (s, _feed, _cap, [a, b, _]) = ready();
    let mut rt = window(s);
    assert_eq!(name_of(&rt, "snd-play-0"), "Play “a”");
    assert_eq!(name_of(&rt, "sounds-row-0"), "a, 1.0 s");
    let r = rect(&rt, "snd-play-0");
    tap(&mut rt, r);
    assert!(rt.state.audio.is_preview(&[a]) && rt.state.sound.pick == Some(a));
    assert_eq!(name_of(&rt, "snd-play-0"), "Stop “a”");
    let r = rect(&rt, "snd-play-0");
    tap(&mut rt, r);
    assert!(!rt.state.audio.previewing(), "stopped, not started again");
    assert_eq!(name_of(&rt, "snd-play-0"), "Play “a”");
    // The row itself, chosen already: plays.
    let r = rect(&rt, "sounds-row-0");
    tap(&mut rt, r);
    assert!(rt.state.audio.is_preview(&[a]));
    rt.key(KeyEvent {
        key: Key::Down,
        mods: Default::default(),
    });
    rt.frame(0.02);
    assert!(rt.state.audio.is_preview(&[b]) && rt.state.sound.pick == Some(b));
}

/// A long name is cut; the button and the length keep their places, also in the
/// narrowest panel.
#[test]
fn long_names_keep_the_button_and_the_length() {
    for w in [prefs::PANEL_MIN_W, prefs::LIBRARY_W] {
        let (mut s, _feed, _cap, _) = ready();
        let name = format!("{}.wav", "A very long name of a sound ".repeat(6).trim());
        s.import_sound(&name, wave()).unwrap();
        s.add_sound();
        s.sound_tick(0.2);
        s.set_library_w(w);
        s.set_inspector_w(w);
        let rt = window(s);
        let list = rect(&rt, "sounds-scroll");
        let keys = [
            "snd-tab-0",
            "snd-tab-1",
            "snd-tab-2",
            "snd-tab-3",
            "snd-add",
        ];
        for key in keys {
            let b = rect(&rt, key);
            assert!(
                b[2] > 30.0 && b[0] >= list[0] && b[0] + b[2] <= list[0] + list[2] + 0.5,
                "{key} at {w}: {b:?} in {list:?}"
            );
        }
        let all = rt.elements();
        let add = all
            .iter()
            .find(|e| e.text.as_deref().is_some_and(|t| t.starts_with("Add “")) && e.rect[2] > 0.0);
        let (add, of) = (add.unwrap().rect, rect(&rt, "snd-add"));
        assert!(
            add[0] >= of[0] && add[0] + add[2] <= of[0] + of[2],
            "{add:?} in {of:?}"
        );
        for (play, row, of) in [
            ("snd-play-3", "sounds-row-3", list),
            ("here-0-play", "here-0", rect(&rt, "here-0")),
            ("insp-here-0-play", "insp-here-0", rect(&rt, "insp-here-0")),
        ] {
            let b = rect(&rt, play);
            assert!(b[0] >= of[0] && b[2] >= 22.0, "{play} at {w}: {b:?}");
            let all = rt.elements();
            let path = &all
                .iter()
                .find(|e| e.key.as_deref() == Some(row))
                .unwrap()
                .path;
            let length = all
                .iter()
                .find(|e| e.path.starts_with(path.as_str()) && e.text.as_deref() == Some("1.0 s"))
                .unwrap_or_else(|| panic!("{row}: no length"));
            let (l, r) = (length.rect[0], length.rect[0] + length.rect[2]);
            assert!(
                r <= of[0] + of[2] - 4.0 && length.rect[2] > 15.0 && l > b[0] + b[2],
                "{row} at {w}: {:?} in {of:?}",
                length.rect
            );
        }
    }
}

pub(crate) fn press(rt: &mut Rt, key: Key) {
    rt.key(KeyEvent {
        key,
        mods: Default::default(),
    });
    rt.frame(0.02);
    rt.frame(0.02);
}

fn focused(rt: &Rt) -> String {
    let e = rt.elements();
    let e = e.iter().find(|e| e.focused).and_then(|e| e.key.clone());
    e.unwrap_or_default()
}

fn tab_to(rt: &mut Rt, key: &str) {
    for _ in 0..80 {
        if focused(rt) == key {
            return;
        }
        press(rt, Key::Tab);
    }
    panic!("Tab never reaches {key}");
}

/// How often sounds were asked for since the last call: each stops what played, so a
/// `heard` timeline is made per start once ticked.
fn starts(rt: &mut Rt, cap: &mut CaptureOut, now: &mut f64) -> usize {
    let before = rt.state.audio.heard.len();
    for _ in 0..3 {
        *now += 0.02;
        cap.pump(*now);
        rt.state.sound_tick(*now);
    }
    rt.frame(0.02);
    rt.state.audio.heard.len() - before
}

/// The keyboard in the list: one Tab stop (no button of a row), Enter plays and stops the
/// chosen sound, Space stays the movie's, Home and End move only.
#[test]
fn keys_in_the_list() {
    let (s, _feed, mut cap, [a, b, song]) = ready();
    let mut rt = window(s);
    let mut now = 0.1;
    // Tab goes round the window without stopping at a row's button.
    let mut seen = Vec::new();
    for _ in 0..80 {
        press(&mut rt, Key::Tab);
        seen.push(focused(&rt));
    }
    assert!(seen.iter().any(|k| k == "sounds-scroll"), "{seen:?}");
    assert!(seen.iter().any(|k| k == "snd-add"), "{seen:?}");
    assert!(!seen.iter().any(|k| k.starts_with("snd-play-")), "{seen:?}");

    tab_to(&mut rt, "sounds-scroll");
    press(&mut rt, Key::Home);
    assert!(rt.state.audio.is_preview(&[a]));
    assert_eq!(starts(&mut rt, &mut cap, &mut now), 1);
    // Already there: not again.
    press(&mut rt, Key::Home);
    assert_eq!(starts(&mut rt, &mut cap, &mut now), 0);
    press(&mut rt, Key::Enter);
    assert!(!rt.state.audio.previewing() && rt.state.sound.pick == Some(a));
    press(&mut rt, Key::Enter);
    assert!(rt.state.audio.is_preview(&[a]));
    // Held: nothing more.
    rt.repeat_key(KeyEvent {
        key: Key::Enter,
        mods: Default::default(),
    });
    rt.frame(0.02);
    assert_eq!(starts(&mut rt, &mut cap, &mut now), 1);
    // Space is not the list's: the sound goes on (this movie can't play: no content).
    press(&mut rt, Key::Text(" ".into()));
    assert_eq!(starts(&mut rt, &mut cap, &mut now), 0);
    assert_eq!(rt.state.sound.pick, Some(a));
    press(&mut rt, Key::End);
    assert_eq!(rt.state.sound.pick, Some(song));
    press(&mut rt, Key::Up);
    assert!(rt.state.audio.is_preview(&[b]));
}

/// Space and Enter on a focused button of "Sounds at this frame" press it once, and are not
/// also the window's (Space plays the movie) or the list's.
#[test]
fn keys_on_a_focused_button() {
    let (mut s, _feed, mut cap, [a, ..]) = ready();
    s.sound.pick = Some(a);
    s.add_sound();
    s.sound_tick(0.12);
    let mut rt = window(s);
    let mut now = 0.2;
    for key in [Key::Text(" ".into()), Key::Enter] {
        tab_to(&mut rt, "here-0-play");
        press(&mut rt, key.clone());
        assert!(rt.state.plays_here(&[a], HERE), "{key:?}");
        assert_eq!(starts(&mut rt, &mut cap, &mut now), 1, "{key:?}");
        rt.repeat_key(KeyEvent {
            key: key.clone(),
            mods: Default::default(),
        });
        rt.frame(0.02);
        assert!(rt.state.audio.previewing(), "{key:?} held");
        press(&mut rt, key.clone());
        assert!(!rt.state.audio.previewing(), "{key:?} stops");
        assert_eq!(starts(&mut rt, &mut cap, &mut now), 0);
        assert!(!rt.state.playing);
    }
}

/// Only the button that started it is its stop button.
#[test]
fn the_stop_button_is_where_it_was_started() {
    let (mut s, _feed, _cap, [a, ..]) = ready();
    s.sound.pick = Some(a);
    s.add_sound();
    s.sound_tick(0.12);
    let mut rt = window(s);
    let names = |rt: &Rt| {
        ["snd-play-0", "here-0-play", "insp-here-0-play"]
            .map(|k| name_of(rt, k).starts_with("Stop"))
    };
    let r = rect(&rt, "snd-play-0");
    tap(&mut rt, r);
    assert_eq!(names(&rt), [true, false, false]);
    // Another one takes over rather than stops.
    let r = rect(&rt, "insp-here-0-play");
    tap(&mut rt, r);
    assert_eq!(names(&rt), [false, false, true]);
    tap(&mut rt, r);
    assert_eq!(names(&rt), [false; 3]);
}

/// A held arrow key goes past sounds without playing (or decoding) them; the one it stops
/// at plays. A single press plays at once.
#[test]
fn a_held_arrow_key_plays_where_it_stops() {
    let (mut s, _feed, mut cap, _) = ready();
    for i in 0..20 {
        s.import_sound(&format!("x{i}.wav"), wave_of(0.25)).unwrap();
    }
    let tags: Vec<Tag> = s.sound_list().iter().map(|t| t.0).collect();
    let mut rt = window(s);
    let r = rect(&rt, "sounds-row-0");
    tap(&mut rt, r);
    let mut now = 0.1;
    assert_eq!(starts(&mut rt, &mut cap, &mut now), 1);
    let down = || KeyEvent {
        key: Key::Down,
        mods: Default::default(),
    };
    press(&mut rt, Key::Down);
    assert!(rt.state.audio.is_preview(&tags[1..2]), "at once");
    assert_eq!(starts(&mut rt, &mut cap, &mut now), 1);
    for tag in &tags[2..12] {
        rt.repeat_key(down());
        rt.frame(0.02);
        assert_eq!(rt.state.sound.pick, Some(*tag));
        assert_eq!(starts(&mut rt, &mut cap, &mut now), 0);
        assert!(!rt.state.audio.previewing() && rt.state.preview_wake(now).is_some());
    }
    for _ in 0..6 {
        assert!(rt.state.audio.heard.len() <= 3);
        starts(&mut rt, &mut cap, &mut now);
    }
    assert!(rt.state.audio.is_preview(&tags[11..12]));
    assert_eq!(rt.state.audio.heard.len(), 3);

    // Let go and gone elsewhere at once: nothing.
    rt.repeat_key(down());
    rt.frame(0.02);
    rt.state.open_library(LibTab::Text);
    for _ in 0..10 {
        starts(&mut rt, &mut cap, &mut now);
    }
    assert_eq!(rt.state.audio.heard.len(), 3);
    assert_eq!(rt.state.preview_wake(now), None);
}

/// The mixer of a song can take long to make (its synthesizer, a large SoundFont): the
/// clock starts after, and the song is heard from its start.
#[test]
fn a_slow_load_cuts_nothing_off() {
    let heard = |slow: f64| {
        let (mut s, feed, mut cap, [.., song]) = ready();
        feed.font.send(Ok(font())).unwrap();
        s.choose_sound(song);
        cap.pump(0.2);
        s.sound_tick(0.2);
        assert_eq!(s.audio.heard.len(), 1, "loaded");
        assert_eq!(s.audio.preview_wake(0.2), Some(0.2), "on at once");
        // That tick took `slow` seconds.
        let t = 0.2 + slow;
        cap.pump(t);
        s.sound_tick(t);
        let v = run(&mut s, &mut cap, t, t + 3.0);
        assert!(!s.audio.previewing());
        let at = v.iter().position(|x| x.abs() > 1e-4).unwrap();
        (at as f64 / 48_000.0, loud(&v))
    };
    let (fast, slow) = (heard(0.02), heard(1.5));
    assert!((fast.0 - slow.0).abs() < 0.03, "{fast:?} {slow:?}");
    assert!(fast.1.abs_diff(slow.1) < fast.1 / 50, "{fast:?} {slow:?}");
}

/// Why nothing is heard is said once while selecting, and each time a button is pressed.
#[test]
fn the_reason_is_not_repeated_at_every_row() {
    let (mut s, _feed, _cap, [a, b, _]) = ready();
    s.audio = EditorAudio::new(false);
    s.choose_sound(a);
    assert_eq!(s.status, "“a” is not played: sound is off");
    s.status = "Saved".into();
    s.choose_sound(b);
    assert_eq!((s.sound.pick, s.status.as_str()), (Some(b), "Saved"));
    s.press_play(vec![b], PreviewFrom::List);
    assert_eq!(s.status, "“b” is not played: sound is off");

    // Also a reason that comes later: no SoundFont.
    let (mut s, feed, mut cap, [.., song]) = ready();
    feed.font.send(Err("none found".into())).unwrap();
    s.choose_sound(song);
    run(&mut s, &mut cap, 0.1, 0.2);
    assert!(s.status.contains("SoundFont"), "{}", s.status);
    s.status = "Saved".into();
    s.choose_sound(song);
    run(&mut s, &mut cap, 0.2, 0.3);
    assert!(!s.audio.previewing() && s.status == "Saved", "{}", s.status);
    s.press_play(vec![song], PreviewFrom::List);
    run(&mut s, &mut cap, 0.3, 0.4);
    assert!(s.status.contains("SoundFont"), "{}", s.status);
}

// ---- with the content ----

/// A sound of each class plays and has the length its data decodes to, and the lengths
/// of the whole library agree with the decoder.
#[test]
fn every_class_of_the_content() {
    let Some(lib) = crate::tests::library().cloned() else {
        return;
    };
    let mut s = Studio::new(Some(lib), String::new());
    let (audio, feed) = EditorAudio::opening();
    s.audio = audio;
    s.open_library(LibTab::Sounds);
    let mut cap = feed.open();
    feed.font.send(Ok(font())).unwrap();
    cap.pump(0.1);
    s.sound_tick(0.1);
    let mut now = 0.1;
    let (mut plain, mut bad) = (0, Vec::new());
    for class in [SoundType::Effect, SoundType::Music, SoundType::Speech] {
        s.sound.tab = SoundTab::Class(class);
        let list = s.sound_list();
        assert!(!list.is_empty());
        for (tag, name) in &list {
            let clip = s.sound_clip(tag).ok().map(|c| c.0.duration_ms());
            match (s.sound_ms(tag), clip) {
                (None, None) => {}
                (Some(a), Some(b)) if (a - b).abs() < 60.0 => plain += 1,
                (a, b) => bad.push(format!("{name}: {a:?} {b:?}")),
            }
        }
        let (tag, name) = list
            .iter()
            .filter(|(t, _)| s.sound_ms(t).is_some_and(|ms| ms > 200.0))
            .min_by(|a, b| {
                s.sound_ms(&a.0)
                    .unwrap()
                    .total_cmp(&s.sound_ms(&b.0).unwrap())
            })
            .unwrap();
        s.choose_sound(*tag);
        let ms = s.sound_ms(tag).unwrap();
        let end = now + ms / 1000.0 + 1.0;
        assert!(loud(&run(&mut s, &mut cap, now, end)) > 500, "{name}");
        assert!(!s.audio.previewing(), "{name}");
        now = end;
    }
    assert!(bad.is_empty(), "{bad:#?}");
    assert!(plain > 100);
    assert!(!s.modified() && s.scene_count() == 0);

    // Another library: nothing of the old one's is kept.
    let (tag, _) = s.sound_list().remove(0);
    assert!(s.sound_ms(&tag).is_some());
    s.choose_sound(tag);
    s.set_library(Arc::new(Library::new()));
    assert!(!s.audio.previewing());
    assert_eq!(s.sound_ms(&tag), None);
}
