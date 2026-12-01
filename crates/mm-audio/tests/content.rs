//! Every sound of the content library and the sample movies: decoded, measured, mixed.
//! Needs `MM_CONTENT_DIR` (and `MM_MOVIES_DIR`, searched recursively for `*.3mm`, for the
//! movie tests); skipped when unset. With `MM_SOUNDFONT` set, MIDI is rendered too.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use mm_audio::timeline::Clip;
use mm_audio::{Mixer, Timeline, mids, wave};
use mm_movie::sound::{SoundInfo, SoundKind, midi_stream_duration};
use mm_movie::{Movie, Player, PlayerOptions};

fn env_dir(name: &str) -> Option<PathBuf> {
    let p = PathBuf::from(std::env::var_os(name)?);
    p.is_absolute().then_some(p)
}

fn find(dir: &Path, ext: &str, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = rd.flatten().map(|e| e.path()).collect();
    entries.sort();
    for p in entries {
        if p.is_dir() {
            if p.file_name().is_some_and(|n| n != ".git") {
                find(&p, ext, out);
            }
        } else if p.extension().is_some_and(|e| e.eq_ignore_ascii_case(ext)) {
            out.push(p);
        }
    }
}

/// Check one MSND's data; returns its kind name. MIDI streams are added to `songs`.
fn check_sound(
    file: &mm_chunky::ChunkyFile,
    c: &mm_chunky::Chunk,
    what: &str,
    songs: &mut Vec<(String, mids::MidiStream)>,
) -> &'static str {
    let info = SoundInfo::from_chunk(file, c).unwrap_or_else(|e| panic!("{what}: {e}"));
    if info.is_silent() {
        return "silent";
    }
    let id = info.data.unwrap();
    let data = file.data_of(id.tag, id.number).unwrap();
    match info.kind {
        Some(SoundKind::Wave { .. }) => {
            let p = wave::decode(&data).unwrap_or_else(|e| panic!("{what} {}: {e}", info.name));
            assert!(!p.samples.is_empty(), "{what} {}: empty", info.name);
            // The decoded length is the length the player's timing model uses.
            let ms = info.duration_ms.unwrap();
            let one = 1000.0 / f64::from(p.rate);
            assert!(
                (p.duration_ms() - ms).abs() <= 1.5 * one,
                "{what} {}: decoded {} ms, header says {ms} ms",
                info.name,
                p.duration_ms()
            );
            "wave"
        }
        Some(SoundKind::Midi) => {
            let m = mids::parse(&data);
            assert_eq!(
                Some(m.duration_ms as f64),
                midi_stream_duration(&data).ok(),
                "{what} {}",
                info.name
            );
            assert!(m.duration_ms > 0, "{what} {}: empty song", info.name);
            songs.push((info.name.clone(), m));
            "midi"
        }
        k => panic!("{what} {}: unexpected kind {k:?}", info.name),
    }
}

#[test]
fn every_library_sound_decodes() {
    let Some(content) = env_dir("MM_CONTENT_DIR") else {
        eprintln!("MM_CONTENT_DIR not set (absolute); skipping");
        return;
    };
    let mut files = Vec::new();
    find(&content, "3cn", &mut files);
    let mut counts = std::collections::BTreeMap::new();
    let mut songs = Vec::new();
    for p in &files {
        let f = mm_chunky::ChunkyFile::open(p).unwrap();
        for c in f.chunks_with_tag(mm_core::ChunkTag::new(b"MSND")) {
            let k = check_sound(&f, c, &p.display().to_string(), &mut songs);
            *counts.entry(k).or_insert(0) += 1;
        }
    }
    eprintln!("library sounds: {counts:?}");
    assert!(counts.values().sum::<usize>() >= 714, "{counts:?}");
    // A General MIDI SoundFont given plays every song at the usual device rates (none
    // would step its synthesizer past a sample).
    if let Some(p) = std::env::var_os("MM_SOUNDFONT") {
        let font = mm_audio::soundfont::load(Path::new(&p)).expect("MM_SOUNDFONT");
        for (name, song) in &songs {
            let reach = mm_audio::soundfont::MidiReach::of(&song.events);
            for rate in [44_100, 48_000] {
                mm_audio::soundfont::check_playable(&font, rate, &reach)
                    .unwrap_or_else(|e| panic!("{name} at {rate} Hz: {e}"));
            }
        }
    }
}

/// Every library song (`MIDS`) written as a standard MIDI file and imported back as the
/// Studio's MIDI import does is the same stream, byte for byte.
#[test]
fn every_library_song_survives_smf_and_back() {
    let Some(content) = env_dir("MM_CONTENT_DIR") else {
        eprintln!("MM_CONTENT_DIR not set (absolute); skipping");
        return;
    };
    let mut files = Vec::new();
    find(&content, "3cn", &mut files);
    let (mut n, mut same) = (0, 0);
    let mut differ = Vec::new();
    for p in &files {
        let f = mm_chunky::ChunkyFile::open(p).unwrap();
        for c in f.chunks_with_tag(mm_core::ChunkTag::new(b"MIDS")) {
            let d = f.data(c).unwrap();
            n += 1;
            let (smf, _) = mids::to_smf(&d);
            let back = mids::from_smf(&smf).unwrap_or_else(|e| panic!("{}: {e}", c.id.number.0));
            if back[..] == d[..] {
                same += 1;
            } else {
                // Not byte for byte: still the same events at the same times.
                assert_eq!(
                    mids::parse(&back),
                    mids::parse(&d),
                    "MIDS {}",
                    c.id.number.0
                );
                differ.push(c.id.number.0);
            }
        }
    }
    eprintln!("{n} songs, {same} byte for byte; differ: {differ:?}");
    assert!(n >= 299, "{n}");
    assert_eq!(same, n, "{differ:?}");
}

fn movies() -> Option<(mm_content::Library, Vec<PathBuf>)> {
    let (Some(content), Some(mdir)) = (env_dir("MM_CONTENT_DIR"), env_dir("MM_MOVIES_DIR")) else {
        eprintln!("MM_CONTENT_DIR / MM_MOVIES_DIR not set (absolute); skipping");
        return None;
    };
    let lib = mm_content::Library::open_dir(content).ok()?;
    let mut list = Vec::new();
    find(&mdir, "3mm", &mut list);
    let mut seen = std::collections::HashSet::new();
    list.retain(|p| std::fs::read(p).is_ok_and(|b| seen.insert(b)));
    Some((lib, list))
}

#[test]
fn every_movie_sound_decodes_and_mixes() {
    let Some((lib, list)) = movies() else { return };
    // A SoundFont given must load (and pass `soundfont::validate`).
    let font = std::env::var_os("MM_SOUNDFONT")
        .map(|p| mm_audio::soundfont::load(Path::new(&p)).expect("MM_SOUNDFONT"));
    for path in &list {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        // The movie's own sounds (user sounds).
        let f = mm_chunky::ChunkyFile::open(path).unwrap();
        for c in f.chunks_with_tag(mm_core::ChunkTag::new(b"MSND")) {
            check_sound(&f, c, &name, &mut Vec::new());
        }
        let movie = Arc::new(Movie::load_bytes(&lib, std::fs::read(path).unwrap()).unwrap());
        let states: Vec<_> = Player::new(
            movie,
            PlayerOptions {
                pose: false,
                ..Default::default()
            },
        )
        .collect();
        let tl = Timeline::from_states(&states);
        assert!(tl.notes.is_empty(), "{name}: {:?}", tl.notes);
        let Some(last) = states.last() else {
            eprintln!("{name}: no pictures");
            continue;
        };
        assert!((tl.end_ms - (last.time_ms + last.duration_ms())).abs() < 1e-9);
        let (w, m) = tl.cues.iter().fold((0, 0), |(w, m), c| match c.clip {
            Clip::Wave(_) => (w + 1, m),
            Clip::Midi(_) => (w, m + 1),
        });
        eprintln!(
            "{name}: {:.1} s, {w} wave cues, {m} midi cues, {} midi segments",
            tl.end_ms / 1000.0,
            tl.midi.len()
        );
        // Mix a few seconds after the first cue (unoptimised builds are slow).
        let tl = Arc::new(tl);
        let audible = |c: &&mm_audio::Cue| font.is_some() || matches!(c.clip, Clip::Wave(_));
        if let Some(first) = tl.cues.iter().find(audible) {
            let mut mx = Mixer::new(tl.clone(), 22050, font.as_ref());
            // A General MIDI font plays every movie's music.
            assert!(
                mx.midi_notice.is_none() || font.is_none(),
                "{name}: {:?}",
                mx.midi_notice
            );
            if font.is_some() && tl.has_midi() {
                for rate in [44_100, 48_000] {
                    let m = Mixer::new(tl.clone(), rate, font.as_ref());
                    assert!(m.midi_notice.is_none(), "{name}: {:?}", m.midi_notice);
                }
            }
            let s = mx.render_range(first.start_ms, first.start_ms + 2000.0);
            assert!(s.iter().all(|v| v.is_finite() && v.abs() <= 1.0));
            assert!(
                s.iter().any(|&v| v != 0.0),
                "{name}: silent after the first cue"
            );
        }
    }
}
