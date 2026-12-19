//! Sound operations (editor milestone M5) on a movie made from the content: scene and
//! actor sounds from the library and from imported WAVE and MIDI files. Every operation undoes
//! and redoes to the same saved bytes and keeps the invariants; the movie saves,
//! reopens and plays without warnings, and an imported sound plays through `mm-audio`
//! exactly as it was converted. The conversion tests need no files; the rest need
//! `MM_CONTENT_DIR` and are skipped when it is unset.

mod common;

use std::sync::Arc;

use mm_content::{EntryKind, Library};
use mm_core::{SID_USE_CRF, Tag};
use mm_edit::sound::{IMPORT_RATE, VOLUME_FULL};
use mm_edit::sound::{MAX_MIDI_IMPORT_SECONDS, convert_midi, convert_wave_pcm};
use mm_edit::{
    ActorCommand, ActorEnv, ActorOp, BackgroundInfo, Editor, MovieDoc, Place, SaveOptions,
    SceneCommand, SoundCommand, SoundOp, SoundTarget, convert_wave,
};
use mm_movie::file::{ActorEventKind, SceneEventKind, SoundType, tags};
use mm_movie::play::actor::EditLookup;
use mm_movie::{Movie, MovieFile, Player, PlayerOptions};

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

/// A RIFF WAVE of interleaved PCM samples.
fn wave(tag: u16, channels: u16, rate: u32, bits: u16, data: &[u8]) -> Vec<u8> {
    let block = channels * bits / 8;
    let mut w = Vec::new();
    w.extend_from_slice(b"RIFF");
    w.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
    w.extend_from_slice(b"WAVEfmt ");
    w.extend_from_slice(&16u32.to_le_bytes());
    w.extend_from_slice(&tag.to_le_bytes());
    w.extend_from_slice(&channels.to_le_bytes());
    w.extend_from_slice(&rate.to_le_bytes());
    w.extend_from_slice(&(rate * u32::from(block)).to_le_bytes());
    w.extend_from_slice(&block.to_le_bytes());
    w.extend_from_slice(&bits.to_le_bytes());
    w.extend_from_slice(b"data");
    w.extend_from_slice(&(data.len() as u32).to_le_bytes());
    w.extend_from_slice(data);
    w
}

/// Half a second of a 440 Hz tone, 16-bit stereo at 22 050 Hz.
fn tone_22k_stereo() -> Vec<u8> {
    let mut d = Vec::new();
    for i in 0..11_025 {
        let v = (f64::sin(i as f64 * 440.0 * std::f64::consts::TAU / 22_050.0) * 12_000.0) as i16;
        d.extend_from_slice(&v.to_le_bytes());
        d.extend_from_slice(&(v / 2).to_le_bytes());
    }
    wave(1, 2, 22_050, 16, &d)
}

/// A standard MIDI file of the given format, division and tracks.
fn smf(fmt: u16, div: u16, tracks: &[&[u8]]) -> Vec<u8> {
    let mut f = b"MThd\0\0\0\x06".to_vec();
    f.extend(fmt.to_be_bytes());
    f.extend((tracks.len() as u16).to_be_bytes());
    f.extend(div.to_be_bytes());
    for t in tracks {
        f.extend(b"MTrk");
        f.extend((t.len() as u32).to_be_bytes());
        f.extend(*t);
    }
    f
}

/// Two tracks of a two-second song (96 ticks a beat at 120 bpm).
fn song() -> Vec<u8> {
    smf(
        1,
        96,
        &[
            &[
                0x00, 0xC0, 0x00, 0x00, 0x90, 60, 100, 0x83, 0x00, 0x80, 60, 0, 0x00, 0xFF, 0x2F,
                0x00,
            ],
            &[
                0x00, 0xFF, 0x03, 0x01, b'b', 0x60, 0x91, 64, 90, 0x82, 0x20, 64, 0,
            ],
        ],
    )
}

#[test]
fn import_compresses_to_ms_adpcm_like_retail() {
    let out = convert_wave(&tone_22k_stereo()).unwrap();
    let w = mm_audio::wave::parse(&out).unwrap();
    // The fmt chunk of every retail import in the sample movies.
    assert_eq!(
        (
            w.format.tag,
            w.format.channels,
            w.format.rate,
            w.format.avg_bytes,
            w.format.block_align,
            w.format.bits
        ),
        (2, 1, IMPORT_RATE, 5644, 256, 4)
    );
    assert_eq!(
        &w.format.extra[..],
        &[
            32, 0, 0xF4, 1, 7, 0, 0, 1, 0, 0, 0, 2, 0, 0xFF, 0, 0, 0, 0, 0xC0, 0, 0x40, 0, 0xF0, 0,
            0, 0, 0xCC, 1, 0x30, 0xFF, 0x88, 1, 0x18, 0xFF
        ][..]
    );
    assert_eq!(w.fact, Some(5512));
    assert_eq!(w.data.len(), 11 * 256 + 7 + 5);
    // The same sound as the 8-bit conversion, less ADPCM's noise.
    let a = mm_audio::wave::decode(&out).unwrap();
    let b = mm_audio::wave::decode(&convert_wave_pcm(&tone_22k_stereo()).unwrap()).unwrap();
    assert_eq!(a.samples.len(), b.samples.len());
    let (sig, noise) = a
        .samples
        .iter()
        .zip(&b.samples)
        .fold((0f64, 0f64), |(s, n), (x, y)| {
            (s + f64::from(*y).powi(2), n + f64::from(x - y).powi(2))
        });
    let snr = 10.0 * (sig / noise).log10();
    assert!(snr > 25.0, "{snr}");
    // A small file in a format 3DMM plays is kept when the ADPCM would be larger.
    let small = wave(1, 1, 11_025, 8, &[128; 60]);
    assert_eq!(convert_wave(&small).unwrap(), small);
    let big = wave(1, 1, 11_025, 8, &[128; 1000]);
    assert_eq!(
        mm_audio::wave::parse(&convert_wave(&big).unwrap())
            .unwrap()
            .format
            .tag,
        2
    );
}

#[test]
fn midi_import_converts_as_retail() {
    let m = convert_midi(&song()).unwrap();
    // Program change and note on at 0, the second track's note at 500 ms, both off at
    // 2000 ms (the first track first).
    assert_eq!(
        m,
        [
            0x00, 0xC0, 0x00, 0x00, 0x90, 60, 100, 0x83, 0x74, 0x91, 64, 90, 0x8B, 0x5C, 0x80, 60,
            0, 0x00, 0x91, 64, 0
        ]
    );
    // Refused: not MIDI, malformed, too long.
    assert!(convert_midi(b"RIFF").is_err());
    assert!(convert_midi(&song()[..30]).is_err());
    let minutes = u64::from(MAX_MIDI_IMPORT_SECONDS) * 1000 + 1;
    let mut t = vec![0x00, 0x90, 60, 100];
    // One tick is 5 ms at division 100: a delta of minutes / 5 + 1 ticks.
    let ticks = (minutes / 5 + 1) as u32;
    t.extend([
        0x80 | (ticks >> 21) as u8 & 0x7F,
        0x80 | (ticks >> 14) as u8 & 0x7F,
        0x80 | (ticks >> 7) as u8 & 0x7F,
        ticks as u8 & 0x7F,
        0x80,
        60,
        0,
    ]);
    let e = convert_midi(&smf(0, 100, &[&t])).unwrap_err().to_string();
    assert!(e.contains("longer"), "{e}");
    // Imported as music whatever type is asked; the data chunk is a MIDS.
    let mut doc = MovieDoc::new("t").unwrap();
    let tag = doc
        .import_wave("song.mid", SoundType::Speech, &song())
        .unwrap();
    let s = doc.user_sound(tag.cno).unwrap();
    assert_eq!(s.info.sty, SoundType::Music);
    assert_eq!(s.info.kind, Some(mm_movie::sound::SoundKind::Midi));
    assert_eq!(s.info.duration_ms, Some(2000.0));
    assert_eq!(doc.imported_sound(tag.cno).unwrap().data(), &m[..]);
}

#[test]
fn import_converts_to_11k_8bit_mono() {
    let convert_wave = convert_wave_pcm;
    let out = convert_wave(&tone_22k_stereo()).unwrap();
    let w = mm_audio::wave::parse(&out).unwrap();
    assert_eq!(
        (
            w.format.tag,
            w.format.channels,
            w.format.rate,
            w.format.bits
        ),
        (1, 1, IMPORT_RATE, 8)
    );
    assert_eq!(w.data.len(), 5512);
    // The tone is still there: a 440 Hz cycle is 25 samples at 11 025 Hz.
    let p = mm_audio::wave::decode(&out).unwrap();
    let peak = p.samples.iter().fold(0f32, |m, v| m.max(v.abs()));
    assert!((0.25..0.35).contains(&peak), "peak {peak}");

    // 8-bit mono at 11 025 Hz converts to itself.
    let mut d: Vec<u8> = (0..1001).map(|i| (i * 7 % 256) as u8).collect();
    let src = wave(1, 1, IMPORT_RATE, 8, &d);
    let out = convert_wave(&src).unwrap();
    d.push(0); // the pad byte of an odd data chunk
    assert_eq!(&out[44..], &d[..]);
    assert_eq!(out.len(), src.len() + 1);

    // A smaller file in a format 3DMM plays is kept as it is (MSND::FCopyWave keeps the
    // original when the conversion would be larger).
    let small = wave(1, 1, 8000, 8, &[128; 800]);
    assert_eq!(convert_wave(&small).unwrap(), small);
    // ...but not in a format it doesn't.
    let float: Vec<u8> = (0..800).flat_map(|_| 0.25f32.to_le_bytes()).collect();
    let f = wave(3, 1, 4000, 32, &float);
    let out = convert_wave(&f).unwrap();
    assert_eq!(mm_audio::wave::parse(&out).unwrap().format.tag, 1);

    // Refused, with a reason.
    let msn = wave(0x32, 1, 8000, 0, &[0; 65]);
    let e = convert_wave(&msn).unwrap_err().to_string();
    assert!(e.contains("0x0032"), "{e}");
    assert!(convert_wave(b"not a wave").is_err());
    assert!(convert_wave(&wave(1, 1, 8000, 8, &[])).is_err());
    let mut doc = MovieDoc::new("t").unwrap();
    let e = doc
        .import_wave(
            "x.mid",
            SoundType::Effect,
            b"MThd\0\0\0\x06\0\0\0\x01\0\x60",
        )
        .unwrap_err()
        .to_string();
    assert!(e.contains("MIDI"), "{e}");
    assert!(
        doc.import_wave("x.mid", SoundType::Effect, &smf(0, 96, &[]))
            .is_err()
    );
    assert!(
        doc.import_wave("m", SoundType::Music, &tone_22k_stereo())
            .is_err()
    );
    assert!(doc.sounds().is_empty());
}

#[test]
fn import_refuses_implausible_rates_and_lengths_before_allocating() {
    // 1 Hz: 64 KB of samples would convert to 18 hours at 11 025 Hz (an abort in the
    // allocator before the fix).
    let e = convert_wave(&wave(1, 1, 1, 8, &[128; 65_536]))
        .unwrap_err()
        .to_string();
    assert!(e.contains("sample rate"), "{e}");
    assert!(convert_wave(&wave(1, 1, 999, 8, &[128; 100])).is_err());
    assert!(convert_wave(&wave(1, 1, 192_001, 8, &[128; 100])).is_err());
    assert!(convert_wave(&wave(1, 1, 1_000, 8, &[128; 100])).is_ok());
    assert!(convert_wave(&wave(1, 1, 192_000, 8, &[128; 100])).is_ok());
    // Longer than 10 minutes: refused (here 601 s at 1 kHz).
    let e = convert_wave(&wave(1, 1, 1_000, 8, &vec![128; 601_000]))
        .unwrap_err()
        .to_string();
    assert!(e.contains("longer"), "{e}");
    // A header claiming more data than the file holds is clamped, not believed.
    let mut w = wave(1, 1, 1_000, 8, &[128; 100]);
    w[40..44].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(convert_wave(&w).is_ok());
}

#[test]
fn imported_sounds_are_saved_as_retail_writes_them() {
    let mut ed = Editor::new(MovieDoc::new("Sounds").unwrap());
    let file = tone_22k_stereo();
    let mut cmd = SoundCommand::new(
        None,
        0,
        1,
        SoundOp::Import {
            name: "tone.wav".into(),
            sty: SoundType::Speech,
            file: file.clone().into(),
            pcm: false,
        },
    );
    let before = bytes(ed.doc());
    ed.run(&mut cmd).unwrap();
    let tag = cmd.tag.unwrap();
    assert_eq!((tag.sid, tag.ctg, tag.cno.0), (SID_USE_CRF, tags::MSND, 0));
    // A second import takes the next numbers and chid.
    let mut cmd2 = SoundCommand::new(
        None,
        0,
        1,
        SoundOp::Import {
            name: "two".into(),
            sty: SoundType::Effect,
            file: file.clone().into(),
            pcm: false,
        },
    );
    ed.run(&mut cmd2).unwrap();
    assert_eq!(cmd2.tag.unwrap().cno.0, 1);
    let saved = bytes(ed.doc());
    let f = mm_chunky::ChunkyFile::from_bytes(saved.clone()).unwrap();
    let mvie = f.chunks_with_tag(tags::MVIE).next().unwrap().id;
    let kids: Vec<_> = f
        .children(mvie)
        .filter(|(c, _)| c.id.tag == tags::MSND)
        .map(|(c, chid)| (c.id.number.0, chid.0, c.name.clone().unwrap_or_default()))
        .collect();
    assert_eq!(kids, [(0, 0, "tone.wav".into()), (1, 1, "two".into())]);
    let m = MovieFile::parse(&f).unwrap();
    assert_eq!(m.sounds.len(), 2);
    assert_eq!(m.sounds[0].info.sty, SoundType::Speech);
    assert_eq!(m.sounds[0].info.default_volume, VOLUME_FULL);
    let wave = f.data_of(tags::WAVE, mm_core::ChunkNumber(0)).unwrap();
    assert_eq!(&wave[..], &convert_wave(&file).unwrap()[..]);
    // Saved, the sounds are ordinary user sounds of the movie.
    let mut doc = MovieDoc::open(saved.clone()).unwrap();
    assert_eq!(doc.sounds().len(), 2);
    assert_eq!(doc.save(&SaveOptions::default()).unwrap(), saved);
    // Unused, they go with the close-time purge.
    let purged = doc
        .to_bytes(&SaveOptions {
            purge_unused_sounds: true,
        })
        .unwrap();
    assert!(MovieFile::from_bytes(purged).unwrap().1.sounds.is_empty());
    // Undo takes them out again.
    assert!(ed.undo() && ed.undo());
    assert_eq!(bytes(ed.doc()), before);
    assert!(ed.doc().sounds().is_empty());
}

fn sound_of(lib: &Library, env: &ActorEnv<'_>, sty: SoundType) -> Tag {
    let sounds = env.sounds(&MovieDoc::new("").unwrap());
    lib.entries_of(EntryKind::Sound)
        .map(|e| e.tag)
        .find(|t| sounds.sound(t).is_some_and(|f| f.sty == sty && !f.no_sound))
        .unwrap_or_else(|| panic!("a library {sty:?} sound"))
}

#[test]
fn sound_operations_undo_save_and_play() {
    let Some(lib) = library() else { return };
    let env = ActorEnv::new(&lib).unwrap();
    let bkgd = lib.entries_of(EntryKind::Background).next().unwrap().tag;
    let bkgd = BackgroundInfo::from_library(&lib, bkgd).unwrap();
    let mut ed = Editor::new(MovieDoc::new("Sounds").unwrap());
    ed.run(&mut SceneCommand::Add {
        at: 0,
        background: bkgd,
        camera: 0,
    })
    .unwrap();
    ed.run(&mut SceneCommand::Extend {
        scene: 0,
        frame: 40,
    })
    .unwrap();
    let template = lib
        .entries_of(EntryKind::Actor)
        .find(|e| {
            env.body(ed.doc(), &e.tag)
                .is_ok_and(|b| b.template.actions.len() > 2)
        })
        .unwrap()
        .tag;
    let mut add = ActorCommand::new(
        &env,
        0,
        1,
        ActorOp::Add {
            template,
            place: Place::default(),
        },
    );
    ed.run(&mut add).unwrap();
    let arid = add.arid.unwrap();
    // Walk, so that cels change.
    ed.run(&mut ActorCommand::new(
        &env,
        0,
        1,
        ActorOp::Action {
            arid,
            anid: 1,
            cel: 0,
            freeze: false,
        },
    ))
    .unwrap();

    let sfx = sound_of(&lib, &env, SoundType::Effect);
    let speech = sound_of(&lib, &env, SoundType::Speech);
    let music = sound_of(&lib, &env, SoundType::Music);
    let sounds = env.sounds(ed.doc());
    let sfx_facts = sounds.sound(&sfx).unwrap();
    let scene = SoundTarget::Scene;
    let add_snd = |target, sound, looping, queue| SoundOp::Add {
        target,
        sound,
        looping,
        queue,
        volume: None,
        sty: None,
    };

    // Scene sounds: music replacing the background's, an effect, one queued after it.
    let mut c = SoundCommand::new(Some(&env), 0, 1, add_snd(scene, music, true, false));
    run(&mut ed, &mut c, "scene music");
    let mut c = SoundCommand::new(Some(&env), 0, 5, add_snd(scene, sfx, false, false));
    run(&mut ed, &mut c, "scene effect");
    let mut c = SoundCommand::new(Some(&env), 0, 5, add_snd(scene, speech, false, false));
    run(&mut ed, &mut c, "scene speech");
    let mut c = SoundCommand::new(Some(&env), 0, 5, add_snd(scene, sfx, false, true));
    run(&mut ed, &mut c, "scene effect queued");
    {
        let s = ed.doc().scene(0).unwrap();
        let at5: Vec<_> = s
            .frame
            .iter()
            .filter(|e| e.frame == 5)
            .filter_map(|e| match &e.kind {
                SceneEventKind::Sound(s) => Some((s.sty, s.sounds.len(), s.volume)),
                _ => None,
            })
            .collect();
        assert_eq!(
            at5,
            [
                (SoundType::Effect, 2, sfx_facts.volume),
                (SoundType::Speech, 1, sounds.sound(&speech).unwrap().volume)
            ]
        );
        let musics = s
            .frame
            .iter()
            .filter(|e| matches!(&e.kind, SceneEventKind::Sound(s) if s.sty == SoundType::Music))
            .count();
        assert_eq!(musics, 1, "the new music replaced the background's");
    }
    // Replacing (not queueing) the effect moves it after the speech (_FAddSev at the
    // frame's end, then the old event goes).
    let mut c = SoundCommand::new(Some(&env), 0, 5, add_snd(scene, sfx, false, false));
    run(&mut ed, &mut c, "scene effect again");
    let order: Vec<_> = ed
        .doc()
        .scene(0)
        .unwrap()
        .frame
        .iter()
        .filter(|e| e.frame == 5)
        .filter_map(|e| match &e.kind {
            SceneEventKind::Sound(s) => Some(s.sty),
            _ => None,
        })
        .collect();
    assert_eq!(order, [SoundType::Speech, SoundType::Effect]);
    let mut c = SoundCommand::new(
        Some(&env),
        0,
        5,
        SoundOp::Volume {
            target: scene,
            sty: SoundType::Speech,
            volume: 0x8000,
        },
    );
    run(&mut ed, &mut c, "scene volume");
    let mut c = SoundCommand::new(
        Some(&env),
        0,
        5,
        SoundOp::Remove {
            target: scene,
            sty: SoundType::Speech,
        },
    );
    run(&mut ed, &mut c, "scene remove");
    // Nothing to remove: refused, nothing recorded.
    let n = ed.undo_count();
    assert!(ed.run(&mut c).is_err());
    assert_eq!(ed.undo_count(), n);
    // MIDI can't be an actor's, nor can a wave be made music (or MIDI a wave): retail
    // plays a sound by its MSND's type.
    let actor = SoundTarget::Actor {
        arid,
        motion_match: false,
    };
    let typed = |target, sound, sty| SoundOp::Add {
        target,
        sound,
        looping: false,
        queue: false,
        volume: None,
        sty: Some(sty),
    };
    for op in [
        add_snd(actor, music, false, false),
        typed(actor, sfx, SoundType::Music),
        typed(actor, speech, SoundType::None),
        typed(scene, sfx, SoundType::Music),
        typed(scene, music, SoundType::Effect),
    ] {
        assert!(
            ed.run(&mut SoundCommand::new(Some(&env), 0, 3, op.clone()))
                .is_err(),
            "{op:?}"
        );
    }
    assert_eq!(ed.undo_count(), n);
    // Speech and effects can swap.
    let mut c = SoundCommand::new(Some(&env), 0, 3, typed(scene, sfx, SoundType::Speech));
    run(&mut ed, &mut c, "scene effect as speech");
    assert!(ed.undo());

    // Loop and queue together, as the ship build does: queued after an existing sound,
    // which keeps its looping; with none, a new looping sound.
    let mut c = SoundCommand::new(Some(&env), 0, 3, add_snd(scene, sfx, true, true));
    run(&mut ed, &mut c, "scene loop+queue alone");
    let mut c = SoundCommand::new(Some(&env), 0, 4, add_snd(scene, sfx, false, false));
    run(&mut ed, &mut c, "scene effect at 4");
    let mut c = SoundCommand::new(Some(&env), 0, 4, add_snd(scene, speech, true, true));
    run(&mut ed, &mut c, "scene speech loop+queue alone");
    let mut c = SoundCommand::new(Some(&env), 0, 4, add_snd(scene, sfx, true, true));
    run(&mut ed, &mut c, "scene loop+queue after");
    {
        let s = ed.doc().scene(0).unwrap();
        let fx3 = s.sound_at(3, SoundType::Effect).unwrap();
        assert!(fx3.looping);
        assert_eq!(fx3.sounds.len(), 1);
        let fx4 = s.sound_at(4, SoundType::Effect).unwrap();
        assert!(
            !fx4.looping,
            "the queued sound keeps the existing event's looping"
        );
        assert_eq!(fx4.sounds.len(), 2);
    }
    for _ in 0..4 {
        assert!(ed.undo());
    }
    assert_eq!(ed.undo_count(), n);

    // Actor sounds: plain, queued, motion-matched; volume; delete.
    let mut c = SoundCommand::new(Some(&env), 0, 3, add_snd(actor, sfx, false, false));
    run(&mut ed, &mut c, "actor effect");
    let mut c = SoundCommand::new(Some(&env), 0, 3, add_snd(actor, sfx, false, true));
    run(&mut ed, &mut c, "actor effect queued");
    let mm = SoundTarget::Actor {
        arid,
        motion_match: true,
    };
    let mut c = SoundCommand::new(Some(&env), 0, 6, add_snd(mm, sfx, false, false));
    run(&mut ed, &mut c, "actor motion match");
    let here = ed.doc().clone().sounds_at(Some(&env), 0, 6).unwrap();
    assert!(here.iter().any(|h| h.target == mm), "{here:?}");
    let mut c = SoundCommand::new(
        Some(&env),
        0,
        3,
        SoundOp::Volume {
            target: actor,
            sty: SoundType::Effect,
            volume: 0x4000,
        },
    );
    run(&mut ed, &mut c, "actor volume");
    let mut c = SoundCommand::new(
        Some(&env),
        0,
        6,
        SoundOp::Remove {
            target: mm,
            sty: SoundType::Effect,
        },
    );
    run(&mut ed, &mut c, "actor remove motion match");
    let mut c = SoundCommand::new(Some(&env), 0, 6, add_snd(mm, sfx, false, false));
    run(&mut ed, &mut c, "actor motion match again");
    {
        let s = ed.doc().scene(0).unwrap();
        let a = &s.actors[s.actor_index(arid).unwrap()].actor;
        let snds: Vec<_> = a
            .events
            .iter()
            .filter_map(|e| match &e.kind {
                ActorEventKind::Sound(s) => Some((s.queue, s.volume, s.is_motion_match())),
                _ => None,
            })
            .collect();
        assert_eq!(
            snds,
            [
                (false, 0x4000, false),
                (true, 0x4000, false),
                (false, sfx_facts.volume, true)
            ]
        );
    }

    // Imported sounds on the scene and on the actor.
    let file = tone_22k_stereo();
    let mut c = SoundCommand::new(
        None,
        0,
        1,
        SoundOp::Import {
            name: "tone.wav".into(),
            sty: SoundType::Speech,
            file: file.clone().into(),
            pcm: false,
        },
    );
    run(&mut ed, &mut c, "import");
    let user = c.tag.unwrap();
    let mut c = SoundCommand::new(None, 0, 10, add_snd(scene, user, false, false));
    run(&mut ed, &mut c, "scene user sound");
    let mut c = SoundCommand::new(Some(&env), 0, 12, add_snd(actor, user, false, false));
    run(&mut ed, &mut c, "actor user sound");
    {
        let s = ed.doc().scene(0).unwrap();
        assert_eq!(s.user_sounds(), [(0, user.cno), (0, user.cno)]);
    }
    // An imported song as the scene's music.
    let mut c = SoundCommand::new(
        None,
        0,
        1,
        SoundOp::Import {
            name: "song.mid".into(),
            sty: SoundType::Effect,
            file: song().into(),
            pcm: false,
        },
    );
    run(&mut ed, &mut c, "import midi");
    let song_tag = c.tag.unwrap();
    let mut c = SoundCommand::new(None, 0, 14, add_snd(scene, song_tag, false, false));
    run(&mut ed, &mut c, "scene user song");

    // Saved: decodes, reopens to the same bytes, plays without warnings, and the
    // imported sound plays as converted.
    let saved = bytes(ed.doc());
    let (_, m) = MovieFile::from_bytes(saved.clone()).unwrap();
    assert!(m.warnings.is_empty(), "{:?}", m.warnings);
    assert_eq!(m.scenes[0].sounds.get(&0), Some(&user.cno));
    let mut again = MovieDoc::open(saved.clone()).unwrap();
    assert_eq!(again.save(&SaveOptions::default()).unwrap(), saved);
    let movie = Arc::new(Movie::load_bytes(&lib, saved).unwrap());
    assert!(movie.warnings.is_empty(), "{:?}", movie.warnings);
    let mut p = Player::new(movie, PlayerOptions::default());
    let states: Vec<_> = p.by_ref().collect();
    assert!(p.warnings().is_empty(), "{:?}", p.warnings());
    let timeline = mm_audio::Timeline::from_states(&states);
    assert!(timeline.notes.is_empty(), "{:?}", timeline.notes);
    let want = mm_audio::wave::decode(&convert_wave(&file).unwrap()).unwrap();
    let tones: Vec<_> = timeline
        .cues
        .iter()
        .filter(|c| c.name == "tone.wav")
        .collect();
    assert_eq!(tones.len(), 2, "the scene's and the actor's");
    let songs: Vec<_> = timeline
        .cues
        .iter()
        .filter(|c| c.name == "song.mid")
        .collect();
    assert_eq!(songs.len(), 1);
    match &songs[0].clip {
        mm_audio::timeline::Clip::Midi(m) => {
            assert_eq!(**m, mm_audio::mids::parse(&convert_midi(&song()).unwrap()));
        }
        _ => panic!("not a song"),
    }
    for c in tones {
        match &c.clip {
            mm_audio::timeline::Clip::Wave(p) => assert!(**p == want),
            _ => panic!("not a wave"),
        }
    }
    // Every operation undone gives back the empty movie with its scene and actor.
    while ed.undo_count() > 4 {
        assert!(ed.undo());
    }
    assert!(ed.doc().sounds().is_empty());
}

#[test]
fn gsm_and_mp3_sounds_are_converted() {
    let body = |w: &[u8]| mm_audio::wave::parse(w).unwrap().data.to_vec();
    let gsm = include_bytes!("../../mm-audio/tests/fixtures/tone-gsm.wav");
    let mp3 = include_bytes!("../../mm-audio/tests/fixtures/tone-left.mp3");
    // The MP3 is at 44100 Hz, whatever its header says.
    let mp3 = wave(0x55, 1, 8000, 0, mp3);
    for file in [&gsm[..], &mp3] {
        let want = mm_audio::wave::decode(file).unwrap();
        let out = convert_wave(file).unwrap();
        let w = mm_audio::wave::parse(&out).unwrap();
        assert_eq!((w.format.tag, w.format.rate), (2, IMPORT_RATE));
        let got = mm_audio::wave::decode(&out).unwrap();
        assert!((got.duration_ms() - want.duration_ms()).abs() < 1.0);
        let peak = |p: &mm_audio::wave::Pcm| p.samples.iter().fold(0f32, |m, s| m.max(s.abs()));
        assert!((peak(&got) - peak(&want)).abs() < 0.05);
    }
    // Too long is refused by the length in the data: 601 s in 600 KB.
    let long = wave(
        0x55,
        1,
        8000,
        0,
        &[&[0xFF, 0xE3, 0x18, 0xC0][..], &[0; 68]]
            .concat()
            .repeat(8348),
    );
    let e = convert_wave(&long).unwrap_err().to_string();
    assert!(e.contains("longer than"), "{e}");
    let gsm = wave(0x31, 1, 8000, 0, &body(gsm).repeat(1700));
    let e = convert_wave(&gsm).unwrap_err().to_string();
    assert!(e.contains("longer than"), "{e}");
}

/// Damaged through and through, it is refused like an `.mp3` file.
#[test]
fn mp3_waves_without_a_good_frame_are_refused() {
    let mut bad = [0xFF; 104];
    bad[..4].copy_from_slice(&[0xFF, 0xF3, 0x40, 0xC0]);
    let e = mm_edit::convert_wave(&wave(0x55, 1, 22050, 0, &bad.repeat(20))).unwrap_err();
    assert!(e.to_string().contains("damaged"), "{e}");
}

/// An `.mp3` is stored in the format of retail's own imports, which it plays, and comes back
/// from the saved movie as the sound that was encoded: 9000 samples at 22050 Hz, a tone from
/// sample 2000 to 7000.
#[test]
fn mp3_files_are_stored_as_retail_plays_them() {
    let file = include_bytes!("../../mm-audio/tests/fixtures/id3-gapless.mp3");
    for pcm in [false, true] {
        let mut doc = MovieDoc::new("t").unwrap();
        let tag = doc
            .import_sound("song.mp3", SoundType::Speech, file, pcm)
            .unwrap();
        let info = &doc.user_sound(tag.cno).unwrap().info;
        assert_eq!(
            (info.sty, info.name.as_str()),
            (SoundType::Speech, "song.mp3")
        );
        let saved = mm_chunky::ChunkyFile::from_bytes(bytes(&doc)).unwrap();
        let wave = saved.data_of(tags::WAVE, mm_core::ChunkNumber(0)).unwrap();
        let w = mm_audio::wave::parse(&wave).unwrap();
        let f = &w.format;
        let want = if pcm { (1, 1, 1, 8) } else { (2, 1, 256, 4) };
        assert_eq!((f.tag, f.channels, f.block_align, f.bits), want);
        assert_eq!(f.rate, IMPORT_RATE);
        let p = mm_audio::wave::decode(&wave).unwrap().samples;
        assert_eq!(p.len(), 4500);
        let loud = |r: std::ops::Range<usize>| p[r].iter().fold(0f32, |m, v| m.max(v.abs()));
        assert!(loud(0..900) < 0.05 && loud(3600..4500) < 0.05);
        assert!(loud(1010..1100) > 0.4 && loud(3390..3490) > 0.4);
    }
}

#[test]
fn mp3_files_are_limited_and_refused_with_a_reason() {
    let error = |f: &[u8]| convert_wave(f).unwrap_err().to_string();
    // A silent frame of 8000 Hz: 576 samples in 72 bytes. 600 s is 8333.3 of them.
    let mut frame = vec![0xFF, 0xE3, 0x18, 0xC0];
    frame.resize(72, 0);
    let e = error(&frame.repeat(8334));
    assert!(e.contains("longer than 10 minutes"), "{e}");
    assert!(convert_wave(&frame.repeat(8333)).is_ok());
    let e = error(include_bytes!("../../mm-audio/tests/fixtures/free.mp3"));
    assert!(e.contains("free-format"), "{e}");
    let e = error(b"ID3\x03\0\0\0\0\x10\0 cut off");
    assert!(e.contains("MP3") && e.contains("damaged"), "{e}");
    assert!(error(b"words").contains("not a WAVE, MP3 or MIDI file"));
}
