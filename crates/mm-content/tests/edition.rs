//! The US and UK editions: recognising them, and taking the files they differ in from
//! either. The "discs" here are made up: the same layout and chunk numbers on both, the
//! sounds, their names and a 3-D font differing, and `SOUND.3TH` written by `CHMP` on
//! one and `CHED` on the other, as on the real discs. With `MM_TEST_ISOS` (the real
//! images, a `PATH`-style list) one more test checks the real thing.

use std::path::PathBuf;

use mm_chunky::{ChunkData, ChunkyWriter};
use mm_content::edition::{EDITION_FILES, FONT_FILES, SOUND_FILES};
use mm_content::locate::{Located, Origin, Settings, add_editions};
use mm_content::{Edition, EditionChoice, EntryKind, Library, SID_3DMM, Tag};
use mm_core::{ByteOrder, ByteWriter, ChunkTag};

fn t(s: &[u8; 4]) -> ChunkTag {
    ChunkTag::new(s)
}

fn tmp(name: &str) -> PathBuf {
    let d = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("edition-{name}"));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// The speech sound both discs have, by number.
const VOICE: u32 = 0x4004;
/// A sound effect, the same on both.
const EFFECT: u32 = 0x3000;

/// One made-up disc's files, `3DMOVIE/…`. `creator` is `SOUND.3TH`'s and `TDFS.3CN`'s.
fn disc(edition: Edition, creator: &[u8; 4]) -> Vec<(String, Vec<u8>)> {
    disc_with(edition, creator, creator, 0)
}

/// [`disc`] with `TDFS.3CN` written by `font_creator` and holding `models` more chunks
/// (character models no font uses).
fn disc_with(
    edition: Edition,
    creator: &[u8; 4],
    font_creator: &[u8; 4],
    models: u32,
) -> Vec<(String, Vec<u8>)> {
    let tag = edition.key().as_bytes().to_vec();
    // Templates: the same on both.
    let mut tm = ChunkyWriter::new(t(b"CHMP"));
    let mut d = ByteWriter::new(ByteOrder::Little);
    d.bytes(&[1, 0]).u16(0x0303).bytes(&[0; 8]).u32(4);
    tm.add(t(b"TMPL"), 0x1010u32, ChunkData::Raw(d.into_vec()))
        .unwrap();
    tm.set_name(t(b"TMPL"), 0x1010u32, "Rubber Duck").unwrap();
    tm.set_loner(t(b"TMPL"), 0x1010u32, true).unwrap();
    // Sounds: the same MSND numbers; the speech's WAVE differs.
    let mut sn = ChunkyWriter::new(t(b"CHMP"));
    for (n, name, wave) in [
        (
            VOICE,
            "Hello there",
            [b"voice-".to_vec(), tag.clone()].concat(),
        ),
        (EFFECT, "door shut", b"effect".to_vec()),
    ] {
        sn.add(t(b"MSND"), n, ChunkData::Raw(vec![1, 0, 3, 3]))
            .unwrap();
        sn.set_name(t(b"MSND"), n, name).unwrap();
        sn.set_loner(t(b"MSND"), n, true).unwrap();
        sn.add(t(b"WAVE"), n, ChunkData::Raw(wave)).unwrap();
        sn.add_child((t(b"MSND"), n), (t(b"WAVE"), n), 0).unwrap();
    }
    // Their browser items: one named differently on each.
    let mut th = ChunkyWriter::new(t(creator));
    let mut tfc = ByteWriter::new(ByteOrder::Little);
    tfc.bytes(&[1, 0]).u16(0x0303).u32(t(b"MSND").0).u32(VOICE);
    th.add(t(b"SVTH"), VOICE, ChunkData::Raw(tfc.into_vec()))
        .unwrap();
    let name = match edition {
        Edition::Us => "Hello color",
        Edition::Uk => "Hello colour",
    };
    th.set_name(t(b"SVTH"), VOICE, name).unwrap();
    th.set_loner(t(b"SVTH"), VOICE, true).unwrap();
    // A 3-D font: the same number, different data.
    let mut tdf = ChunkyWriter::new(t(font_creator));
    for n in 0..models {
        tdf.add(t(b"BMDL"), n, ChunkData::Raw(vec![0])).unwrap();
    }
    tdf.add(
        t(b"TDF "),
        0u32,
        ChunkData::Raw([b"font-".to_vec(), tag].concat()),
    )
    .unwrap();
    tdf.set_name(t(b"TDF "), 0u32, "Arial MT").unwrap();
    tdf.set_loner(t(b"TDF "), 0u32, true).unwrap();
    vec![
        ("3DMOVIE/TMPLS.3CN".into(), tm.finish().unwrap()),
        ("3DMOVIE/SNDS.3CN".into(), sn.finish().unwrap()),
        ("3DMOVIE/SOUND.3TH".into(), th.finish().unwrap()),
        ("3DMOVIE/TDFS.3CN".into(), tdf.finish().unwrap()),
    ]
}

fn us() -> Library {
    Library::from_files(disc(Edition::Us, b"CHMP")).unwrap()
}

fn uk() -> Library {
    Library::from_files(disc(Edition::Uk, b"CHED")).unwrap()
}

/// The data of the speech sound's WAVE and of the font, as `lib` resolves them.
fn voice_and_font(lib: &Library) -> (String, String) {
    let msnd = Tag::new(SID_3DMM, t(b"MSND"), VOICE);
    let wave = lib
        .resolve_child_with(&msnd, 0, t(b"WAVE"), None)
        .unwrap()
        .unwrap();
    let font = lib
        .resolve(&Tag::new(SID_3DMM, t(b"TDF "), 0u32))
        .unwrap()
        .unwrap();
    let s = |v: Vec<u8>| String::from_utf8(v).unwrap();
    (s(wave.data().unwrap()), s(font.data().unwrap()))
}

fn voice_name(lib: &Library) -> String {
    lib.thumbnails()
        .iter()
        .find(|th| th.id.tag == t(b"SVTH"))
        .map(|th| th.name.clone())
        .unwrap()
}

#[test]
fn editions_are_recognised_by_their_sound_items() {
    assert_eq!(us().edition(), Some(Edition::Us));
    assert_eq!(uk().edition(), Some(Edition::Uk));
    assert_eq!(us().editions(), [Edition::Us]);
    // Sound items saved by something else: not an edition we know.
    let other = Library::from_files(disc(Edition::Us, b"XXXX")).unwrap();
    assert_eq!(other.edition(), None);
    // A product without the sounds and fonts (a content pack) is no copy of the content.
    let pack: Vec<_> = disc(Edition::Us, b"CHMP")
        .into_iter()
        .filter(|(n, _)| n.ends_with("TMPLS.3CN") || n.ends_with("SOUND.3TH"))
        .collect();
    assert_eq!(Library::from_files(pack).unwrap().edition(), None);
    assert_eq!(EDITION_FILES.len(), SOUND_FILES.len() + FONT_FILES.len());
}

#[test]
fn an_edition_needs_its_signals_to_agree() {
    let edition = |f: Vec<(String, Vec<u8>)>| Library::from_files(f).unwrap().edition();
    // The sound items by one, the fonts by the other: unknown, not a guess.
    assert_eq!(edition(disc_with(Edition::Uk, b"CHED", b"CHMP", 0)), None);
    assert_eq!(edition(disc_with(Edition::Us, b"CHMP", b"CHED", 0)), None);
    // The fonts file's chunk count: the US disc's 1,120, the UK disc's 1,125 (with the
    // one font here, 1,119 and 1,124 models). Another count says nothing.
    assert_eq!(
        edition(disc_with(Edition::Us, b"CHMP", b"CHMP", 1119)),
        Some(Edition::Us)
    );
    assert_eq!(
        edition(disc_with(Edition::Uk, b"CHED", b"CHED", 1124)),
        Some(Edition::Uk)
    );
    assert_eq!(
        edition(disc_with(Edition::Uk, b"CHED", b"CHED", 1119)),
        None
    );
    assert_eq!(
        edition(disc_with(Edition::Us, b"CHMP", b"CHMP", 1124)),
        None
    );
    assert_eq!(
        edition(disc_with(Edition::Uk, b"CHED", b"CHED", 7)),
        Some(Edition::Uk)
    );
}

#[test]
fn either_editions_files_stand_in_for_the_others() {
    let mut both = us();
    both.merge(uk().edition_part(false).unwrap());
    assert_eq!(both.editions(), [Edition::Us, Edition::Uk]);
    assert_eq!(both.products().len(), 2);

    // Nothing asked: the content as found, and the second copy left out.
    let (lib, used) = both.with_edition(EditionChoice::default());
    assert_eq!(lib.products().len(), 1);
    assert_eq!(voice_and_font(&lib), ("voice-us".into(), "font-us".into()));
    assert_eq!(voice_name(&lib), "Hello color");
    assert_eq!(
        (used.sounds, used.fonts),
        (Some(Edition::Us), Some(Edition::Us))
    );
    assert!(used.can_choose() && used.notes.is_empty());
    assert_eq!(used.describe(), "US edition");

    // The UK edition: its sounds, their names and its fonts; the rest is sid 2's own.
    let (lib, used) = both.with_edition(EditionChoice::all(Edition::Uk));
    assert_eq!(voice_and_font(&lib), ("voice-uk".into(), "font-uk".into()));
    assert_eq!(voice_name(&lib), "Hello colour");
    assert_eq!(used.describe(), "UK edition");
    assert_eq!(lib.products().len(), 1);
    assert_eq!(lib.find_template("rubber duck").unwrap().tag.sid, SID_3DMM);
    // Listed once, not once per copy.
    assert_eq!(lib.entries_of(EntryKind::Sound).count(), 2);
    assert_eq!(lib.thumbnails().len(), 1);
    // The effect that is the same on both still resolves.
    let effect = Tag::new(SID_3DMM, t(b"MSND"), EFFECT);
    assert!(lib.resolve(&effect).unwrap().is_some());

    // UK voices over the US content (and the reverse).
    let c = EditionChoice {
        edition: Some(Edition::Us),
        voices: Some(Edition::Uk),
    };
    let (lib, used) = both.with_edition(c);
    assert_eq!(voice_and_font(&lib), ("voice-uk".into(), "font-us".into()));
    assert_eq!(used.describe(), "US edition, UK voices");
    let c = EditionChoice {
        edition: Some(Edition::Uk),
        voices: Some(Edition::Us),
    };
    assert_eq!(
        voice_and_font(&both.with_edition(c).0),
        ("voice-us".into(), "font-uk".into())
    );

    // The UK disc first, the US one second: the same, the other way round.
    let mut both = uk();
    both.merge(us().edition_part(false).unwrap());
    let (lib, _) = both.with_edition(EditionChoice::all(Edition::Us));
    assert_eq!(voice_and_font(&lib), ("voice-us".into(), "font-us".into()));
    let (lib, _) = both.with_edition(EditionChoice::default());
    assert_eq!(voice_and_font(&lib), ("voice-uk".into(), "font-uk".into()));
}

#[test]
fn an_edition_that_isnt_there_is_noted_and_the_content_used() {
    let (lib, used) = us().with_edition(EditionChoice::all(Edition::Uk));
    assert_eq!(voice_and_font(&lib), ("voice-us".into(), "font-us".into()));
    assert_eq!(used.sounds, Some(Edition::Us));
    assert!(!used.can_choose());
    assert_eq!(used.notes.len(), 2, "{:?}", used.notes);
    assert!(used.notes[0].contains("UK"), "{:?}", used.notes);
}

#[test]
fn a_whole_second_copy_works_too_and_is_listed_once() {
    // `--content US --content UK`: the second disc merged whole (it gets a local sid).
    let dir = tmp("whole");
    for (name, files) in [
        ("us", disc(Edition::Us, b"CHMP")),
        ("uk", disc(Edition::Uk, b"CHED")),
    ] {
        for (path, bytes) in files {
            let p = dir.join(name).join(path);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, bytes).unwrap();
        }
    }
    let mut both = Library::open_path(dir.join("us")).unwrap();
    both.add_path(dir.join("uk")).unwrap();
    assert_eq!(both.editions(), [Edition::Us, Edition::Uk]);
    let (lib, _) = both.with_edition(EditionChoice::all(Edition::Uk));
    assert_eq!(lib.products().len(), 1);
    assert_eq!(voice_and_font(&lib), ("voice-uk".into(), "font-uk".into()));
    assert_eq!(lib.templates().count(), 1);
}

#[test]
fn a_preloaded_edition_part_outlives_its_disc() {
    // The browser keeps only the three files of a disc it held in memory.
    let part = uk().edition_part(true).unwrap();
    let names: Vec<String> = part.products()[0]
        .files()
        .map(|(n, _)| n.to_ascii_uppercase())
        .collect();
    assert_eq!(names, EDITION_FILES);
    let mut both = us();
    both.merge(part);
    let (lib, _) = both.with_edition(EditionChoice::all(Edition::Uk));
    assert_eq!(voice_and_font(&lib), ("voice-uk".into(), "font-uk".into()));
    // Not an edition: no part.
    assert!(
        Library::from_files(disc(Edition::Us, b"XXXX"))
            .unwrap()
            .edition_part(true)
            .is_none()
    );
}

#[test]
fn two_iso_images_on_disk() {
    let dir = tmp("isos");
    let image = |files: Vec<(String, Vec<u8>)>, name: &str| {
        let refs: Vec<(&str, Vec<u8>)> =
            files.iter().map(|(n, b)| (n.as_str(), b.clone())).collect();
        let p = dir.join(name);
        std::fs::write(&p, mm_iso::write::build("DISC", &refs, false)).unwrap();
        p
    };
    let us_iso = image(disc(Edition::Us, b"CHMP"), "us.iso");
    let uk_iso = image(disc(Edition::Uk, b"CHED"), "uk.iso");

    // The located content with the other disc as an alternate (as the settings file's
    // `content.uk` gives it).
    let loc = Located {
        path: us_iso.clone(),
        extra: Vec::new(),
        origin: Origin::Argument,
        alternates: vec![dir.join("missing.iso"), us_iso.clone(), uk_iso.clone()],
    };
    // Nothing asked for: the alternates aren't opened.
    let lib = loc.open_for(EditionChoice::default()).unwrap();
    assert_eq!(lib.editions(), [Edition::Us]);
    let (_, used) = loc.open_exact(EditionChoice::all(Edition::Us)).unwrap();
    assert_eq!(used.available, [Edition::Us]);
    // An edition that isn't in the content: they are.
    let (lib, used) = loc.open_exact(EditionChoice::all(Edition::Uk)).unwrap();
    assert_eq!(used.available, [Edition::Us, Edition::Uk]);
    assert_eq!(voice_and_font(&lib), ("voice-uk".into(), "font-uk".into()));
    let all = loc.open_all().unwrap();
    assert_eq!(all.editions(), [Edition::Us, Edition::Uk]);
    // Only the three files of the other disc were added.
    assert_eq!(all.products()[1].files().count(), 3);
    let (lib, _) = all.with_edition(EditionChoice::all(Edition::Uk));
    assert_eq!(voice_and_font(&lib), ("voice-uk".into(), "font-uk".into()));

    // Alternates of an edition already there add nothing.
    let mut lib = Library::open_path(&us_iso).unwrap();
    add_editions(&mut lib, std::slice::from_ref(&us_iso));
    assert_eq!(lib.products().len(), 1);
}

#[test]
fn settings_keys() {
    let dir = tmp("settings");
    let file = dir.join("settings.txt");
    let s = Settings::parse(
        "content = us.iso\nedition = UK\nvoices = american\ncontent.uk = discs/uk.iso\n\
         content.us = \n",
    )
    .resolved(&file);
    assert_eq!(
        s.edition_choice(),
        EditionChoice {
            edition: Some(Edition::Uk),
            voices: Some(Edition::Us)
        }
    );
    assert_eq!(
        s.edition_content(Edition::Uk),
        Some(std::path::absolute(&dir).unwrap().join("discs/uk.iso"))
    );
    assert_eq!(s.edition_content(Edition::Us), None);
    // Anything else is no choice.
    let s = Settings::parse("edition = auto\nvoices = welsh\n");
    assert_eq!(s.edition_choice(), EditionChoice::default());
    assert_eq!(Settings::edition_content_key(Edition::Us), "content.us");
}

#[test]
fn choices_parse_and_combine() {
    for (s, e) in [
        ("us", Edition::Us),
        ("EN-US", Edition::Us),
        ("en_gb", Edition::Uk),
        ("British", Edition::Uk),
        (" uk ", Edition::Uk),
    ] {
        assert_eq!(Edition::parse(s), Some(e), "{s}");
    }
    assert!("fr".parse::<Edition>().is_err());
    assert_eq!(Edition::Us.other(), Edition::Uk);
    let file = EditionChoice::all(Edition::Uk);
    let flag = EditionChoice {
        edition: None,
        voices: Some(Edition::Us),
    };
    let c = file.overridden_by(flag);
    assert_eq!(
        (c.fonts(), c.sounds()),
        (Some(Edition::Uk), Some(Edition::Us))
    );
    assert!(EditionChoice::default().is_empty());
    // A layer naming the edition decides the voices: `edition = us, voices = uk` in the
    // settings file, then `--edition us`, is the US voices.
    let file = EditionChoice {
        edition: Some(Edition::Us),
        voices: Some(Edition::Uk),
    };
    let c = file.overridden_by(EditionChoice::all(Edition::Us));
    assert_eq!(
        (c.fonts(), c.sounds()),
        (Some(Edition::Us), Some(Edition::Us))
    );
    let c = file.overridden_by(EditionChoice::all(Edition::Uk));
    assert_eq!(
        (c.fonts(), c.sounds()),
        (Some(Edition::Uk), Some(Edition::Uk))
    );
    // Both named: both taken; nothing named: the lower layer's.
    let both = EditionChoice {
        edition: Some(Edition::Uk),
        voices: Some(Edition::Us),
    };
    assert_eq!(file.overridden_by(both), both);
    assert_eq!(file.overridden_by(EditionChoice::default()), file);
    // Values that aren't editions are said, with where they are.
    let (c, problems) = EditionChoice::from_values_checked(
        |k| Some(if k == "edition" { "fr" } else { "AUTO" }.to_string()),
        |k| format!("MM_{}", k.to_uppercase()),
        "",
    );
    assert!(c.is_empty());
    assert_eq!(problems.len(), 1);
    assert!(
        problems[0].starts_with("MM_EDITION = \"fr\""),
        "{problems:?}"
    );
}

/// The real discs, when `MM_TEST_ISOS` lists them: each is recognised, both together
/// can be chosen between, and nothing but the sounds, their names and the fonts changes.
#[test]
fn retail_discs() {
    let Some(list) = std::env::var_os("MM_TEST_ISOS") else {
        eprintln!("MM_TEST_ISOS not set; skipping");
        return;
    };
    let paths: Vec<PathBuf> = std::env::split_paths(&list).collect();
    let mut found = Vec::new();
    for p in &paths {
        let lib = Library::open_path(p).unwrap();
        let e = lib.edition();
        eprintln!("{}: {e:?}", p.display());
        found.extend(e.map(|e| (e, p.clone())));
    }
    found.sort();
    found.dedup_by_key(|f| f.0);
    if found.len() < 2 {
        eprintln!("only one edition among MM_TEST_ISOS; the rest is skipped");
        return;
    }
    let mut both = Library::open_path(&found[0].1).unwrap();
    add_editions(&mut both, &[found[1].1.clone()]);
    assert_eq!(both.editions(), [Edition::Us, Edition::Uk]);
    let (us, _) = both.with_edition(EditionChoice::all(Edition::Us));
    let (uk, used) = both.with_edition(EditionChoice::all(Edition::Uk));
    assert_eq!(used.describe(), "UK edition");
    // The same items, by tag, either way.
    let tags = |l: &Library| -> Vec<Tag> { l.entries().iter().map(|e| e.tag).collect() };
    assert_eq!(tags(&us), tags(&uk));
    assert_eq!(us.thumbnails().len(), uk.thumbnails().len());
    // Every sound's WAVE or MIDI resolves in both; some speech differs.
    let mut differ = 0;
    for e in us.entries_of(EntryKind::Sound) {
        let child = |l: &Library| {
            let f = l.resolve(&e.tag).unwrap().unwrap();
            let kids = &f.chunk().unwrap().kids;
            kids.iter()
                .map(|c| f.file.data_of(c.id.tag, c.id.number).unwrap().into_owned())
                .collect::<Vec<_>>()
        };
        differ += usize::from(child(&us) != child(&uk));
    }
    eprintln!("{differ} sounds differ");
    assert!(differ > 0);
}
