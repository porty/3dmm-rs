//! End-to-end CLI checks against sample movies (`MM_MOVIES_DIR`, e.g.
//! `3DMM-McZees-Cut/test-movies` or the CD's `SAMPLES`) and the original content
//! (`MM_CONTENT_DIR`); skipped when unset.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

fn bin() -> Command {
    Command::new(env!("CARGO_BIN_EXE_mmmovie"))
}

/// A sample movie by case-insensitive file name.
fn movie(name: &str) -> Option<PathBuf> {
    let dir = std::env::var_os("MM_MOVIES_DIR")?;
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .find(|p| {
            p.file_name()
                .is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(name))
        })
}

fn hospital() -> Option<PathBuf> {
    let m = movie("Hospital.3mm");
    if m.is_none() {
        eprintln!("MM_MOVIES_DIR not set or without Hospital.3mm; skipping");
    }
    m
}

fn has_content() -> bool {
    let ok = std::env::var_os("MM_CONTENT_DIR").is_some();
    if !ok {
        eprintln!("MM_CONTENT_DIR not set; skipping");
    }
    ok
}

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("mmmovie-test-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Sum of the played durations (ms) of the pictures `keep` selects.
fn played_ms(path: &Path, keep: impl Fn(&mm_movie::FrameState) -> bool) -> (f64, usize) {
    let lib = mm_content::Library::from_env().unwrap();
    let m = Arc::new(mm_movie::Movie::load_bytes(&lib, std::fs::read(path).unwrap()).unwrap());
    let opts = mm_movie::PlayerOptions {
        measure: Arc::new(mm_movie::WindowsMeasure),
        pose: false,
        ..Default::default()
    };
    let mut sum = 0.0;
    let mut n = 0;
    for f in mm_movie::Player::new(m, opts) {
        if keep(&f) {
            sum += f.duration_ms();
            n += 1;
        }
    }
    (sum, n)
}

/// (number of PNG entries, total duration in seconds) of a timeline.ffconcat.
fn ffconcat(dir: &Path) -> (Vec<String>, f64) {
    let s = std::fs::read_to_string(dir.join("timeline.ffconcat")).unwrap();
    let mut lines = s.lines();
    assert_eq!(lines.next(), Some("ffconcat version 1.0"));
    let mut files = Vec::new();
    let mut total = 0.0;
    for l in lines {
        if let Some(f) = l.strip_prefix("file '") {
            files.push(f.trim_end_matches('\'').to_string());
        } else if let Some(d) = l.strip_prefix("duration ") {
            total += d.parse::<f64>().unwrap();
        } else {
            panic!("unexpected line {l:?}");
        }
    }
    (files, total)
}

#[test]
fn info_and_dump() {
    let Some(h) = hospital() else { return };
    // Decode-only info.
    let out = bin()
        .arg("info")
        .arg(&h)
        .env_remove("MM_CONTENT_DIR")
        .output()
        .unwrap();
    assert!(out.status.success());
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(s.contains("Title:    Hospital"), "{s}");
    assert!(s.contains("decode-only"));
    assert!(s.contains("Scene 7 \"GE-Black Background\""));
    assert!(s.contains("\"Or is it?\""));

    let out = bin().args(["dump", "--json"]).arg(&h).output().unwrap();
    assert!(out.status.success());
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["title"], "Hospital");
    let scenes = v["scenes"].as_array().unwrap();
    assert_eq!(scenes.len(), 8);
    let frames: i64 = scenes
        .iter()
        .map(|s| s["frame_count"].as_i64().unwrap())
        .sum();
    assert_eq!(frames, v["frame_count"].as_i64().unwrap());
    assert_eq!(scenes[7]["text_boxes"].as_array().unwrap().len(), 2);
    assert_eq!(
        scenes[7]["text_boxes"][0]["text"]["plain"]
            .as_str()
            .unwrap()
            .trim(),
        "The End"
    );
    assert_eq!(v["roll_call"].as_array().unwrap().len(), 15);
    assert_eq!(v["sounds"].as_array().unwrap().len(), 14);
    let events: usize = scenes
        .iter()
        .flat_map(|s| s["actors"].as_array().unwrap())
        .map(|a| a["events"].as_array().unwrap().len())
        .sum();
    assert!(events > 500, "{events}");

    let out = bin().arg("dump").arg(&h).output().unwrap();
    assert!(out.status.success());
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(s.contains("title: Hospital"));
    assert!(s.contains("scenes: (8)"));

    if has_content() {
        let out = bin().arg("info").arg(&h).output().unwrap();
        assert!(out.status.success());
        let s = String::from_utf8_lossy(&out.stdout);
        assert!(s.contains("Content:  resolved"));
        assert!(s.contains("Timeline: 136.517 s total"), "{s}");
        assert!(s.contains("\"Alexander\" [2:TMPL:0x2010]"));
    }
}

/// A v3DMM movie: Hospital wrapped with one carried expansion and a library it names.
/// The same movie to `dump` and `diff`; `info` lists the container.
#[test]
fn vmm_movies() {
    use mm_movie::vmm;
    let Some(h) = hospital() else { return };
    let d = tmp("vmm");
    let movie = std::fs::read(&h).unwrap();
    let empty = mm_chunky::writer::ChunkyWriter::new(mm_core::ChunkTag::new(b"CHMP"))
        .finish()
        .unwrap();
    let x = vmm::stored_zip(&[
        ("x.cfg", b"Name=X\nType=Portable\nContent=Props\n"),
        ("x.3cn", &empty),
        ("x.3th", &empty),
        ("readme.txt", b"hi"),
    ])
    .unwrap();
    let wrapped = vmm::Container::write(
        &[
            (b"3dmm", None),
            (b"X", Some(&x)),
            (b"3DMM Expansion Pack", None),
        ],
        &movie,
    )
    .unwrap();
    let v = d.join("Hospital.vmm");
    std::fs::write(&v, &wrapped).unwrap();

    let out = bin()
        .arg("info")
        .arg(&v)
        .env_remove("MM_CONTENT_DIR")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(s.contains("1 expansion carried (1 read)"), "{s}");
    assert!(s.contains("\"X\" [Props]: x.3cn, x.3th"), "{s}");
    assert!(s.contains("left out: readme.txt"), "{s}");
    assert!(s.contains("not carried (installed separately): 3DMM Expansion Pack"));
    assert!(s.contains("Title:    Hospital"), "{s}");

    let dump = |f: &Path| {
        bin()
            .args(["dump", "--json"])
            .arg(f)
            .output()
            .unwrap()
            .stdout
    };
    assert_eq!(dump(&v), dump(&h));
    let out = bin().arg("diff").arg(&h).arg(&v).output().unwrap();
    assert!(String::from_utf8_lossy(&out.stdout).contains("same movie"));

    if has_content() {
        let out = bin().arg("info").arg(&v).output().unwrap();
        assert!(out.status.success());
        let s = String::from_utf8_lossy(&out.stdout);
        assert!(s.contains("Timeline: 136.517 s total"), "{s}");
    }
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn bad_input() {
    let d = tmp("bad");
    let junk = d.join("junk.3mm");
    std::fs::write(&junk, b"CHN2 this is not a movie at all").unwrap();
    for args in [vec!["info"], vec!["dump"], vec!["dump", "--json"]] {
        for f in [junk.clone(), d.join("missing.3mm")] {
            let out = bin().args(&args).arg(&f).output().unwrap();
            assert_eq!(out.status.code(), Some(1), "{args:?} {}", f.display());
            assert!(!out.stderr.is_empty());
        }
    }
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn edition_flags() {
    // Not an edition: refused before anything is read.
    let out = bin()
        .args(["--edition", "fr", "info", "x.3mm"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("unknown edition"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    // An edition that isn't there is said, and the content found used.
    if !has_content() {
        return;
    }
    let Some(m) = hospital() else { return };
    let d = tmp("edition");
    let out = bin()
        .env("MM_SETTINGS", d.join("settings.txt"))
        .args(["--edition", "us", "--voices", "uk", "info"])
        .arg(&m)
        .output()
        .unwrap();
    assert!(out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    // The content is one edition (or none recognised): what the other would give is
    // noted as missing.
    assert!(
        err.contains("asked for, but its content isn't here"),
        "{err}"
    );
    // `--edition` decides the voices too: the settings file's `voices = uk` is not asked
    // for under `--edition us`. A value that isn't an edition is said.
    std::fs::write(d.join("settings.txt"), "edition = us\nvoices = uk\n").unwrap();
    let out = bin()
        .env("MM_SETTINGS", d.join("settings.txt"))
        .env("MM_VOICES", "welsh")
        .args(["--edition", "us", "info"])
        .arg(&m)
        .output()
        .unwrap();
    assert!(out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!err.contains("the UK edition's sounds"), "{err}");
    assert!(
        err.contains("MM_VOICES = \"welsh\" is not an edition"),
        "{err}"
    );
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn diff_movies() {
    let (Some(a), Some(b)) = (hospital(), movie("Jungle.3mm")) else {
        return;
    };
    let out = bin().arg("diff").arg(&a).arg(&a).output().unwrap();
    assert!(out.status.success());
    assert_eq!(String::from_utf8_lossy(&out.stdout), "same movie\n");

    // The same movie with every scene rewritten (new chunk numbers) is still the same.
    let d = tmp("diff");
    let mut doc = mm_edit::MovieDoc::open(std::fs::read(&a).unwrap()).unwrap();
    for i in 0..doc.scene_count() {
        doc.mark_scene_dirty(i).unwrap();
    }
    let rewritten = d.join("rewritten.3mm");
    std::fs::write(&rewritten, doc.to_bytes(&Default::default()).unwrap()).unwrap();
    assert_ne!(
        std::fs::read(&rewritten).unwrap(),
        std::fs::read(&a).unwrap()
    );
    let mut cmd = bin();
    cmd.arg("diff").arg(&a).arg(&rewritten);
    if has_content() {
        cmd.arg("--play");
    }
    let out = cmd.output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );

    let out = bin().arg("diff").arg(&a).arg(&b).output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("movie / title"), "{text}");
    assert!(String::from_utf8_lossy(&out.stderr).contains("differences"));
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn render_scene_and_range() {
    let Some(h) = hospital() else { return };
    if !has_content() {
        return;
    }
    // The last scene: a dissolve in, two text boxes, a sound, the end fade.
    let d = tmp("render7");
    let out = bin()
        .args(["render", "--scene", "7", "-o"])
        .arg(&d)
        .arg(&h)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let (files, total) = ffconcat(&d);
    let pngs = std::fs::read_dir(d.join("frames")).unwrap().count();
    // Every PNG once, the last one repeated.
    assert_eq!(files.len(), pngs + 1);
    assert_eq!(files[files.len() - 1], files[files.len() - 2]);
    // 60 dissolve steps (4 s at 15 fps) plus the distinct pictures.
    assert!(pngs > 60, "{pngs}");
    let (ms, _) = played_ms(&h, |f| f.scene == 7);
    assert!((total - ms / 1000.0).abs() < 1e-6, "{total} vs {ms}");
    assert!((total - 12.0).abs() < 1e-6);
    let ev = std::fs::read_to_string(d.join("events.txt")).unwrap();
    assert!(ev.contains("transition dissolve 4.000 s"));
    assert!(ev.contains("appears: \"The End\""));
    assert!(ev.contains("\"laugh maniac\""));
    assert!(ev.contains("fades out over 3.000 s"));
    let tsv = std::fs::read_to_string(d.join("sounds.tsv")).unwrap();
    assert_eq!(tsv.lines().count(), 3, "{tsv}");
    let sounds: Vec<String> = std::fs::read_dir(d.join("sounds"))
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert!(sounds.iter().any(|s| s.ends_with(".wav")));
    let mid = sounds.iter().find(|s| s.ends_with(".mid")).unwrap();
    assert_eq!(
        &std::fs::read(d.join("sounds").join(mid)).unwrap()[..4],
        b"MThd"
    );
    let wav = sounds.iter().find(|s| s.ends_with(".wav")).unwrap();
    assert_eq!(
        &std::fs::read(d.join("sounds").join(wav)).unwrap()[..4],
        b"RIFF"
    );
    let png = std::fs::read(d.join("frames/f000000.png")).unwrap();
    assert_eq!(&png[1..4], b"PNG");
    let _ = std::fs::remove_dir_all(&d);

    // A frame range: frames 100..=110 of scene 3, at scale 2.
    let d = tmp("render3");
    let out = bin()
        .args([
            "render", "--scene", "3", "--from", "100", "--to", "110", "--scale", "2", "-o",
        ])
        .arg(&d)
        .arg(&h)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let (files, total) = ffconcat(&d);
    let (ms, n) = played_ms(&h, |f| f.scene == 3 && (100..=110).contains(&f.frame));
    assert_eq!(n, 11);
    assert!((total - ms / 1000.0).abs() < 1e-6, "{total} vs {ms}");
    assert!(files.len() >= 2 && files.len() <= n + 1);
    let png = std::fs::read(d.join("frames/f000000.png")).unwrap();
    // IHDR width and height.
    assert_eq!(u32::from_be_bytes(png[16..20].try_into().unwrap()), 1088);
    assert_eq!(u32::from_be_bytes(png[20..24].try_into().unwrap()), 612);

    // Bad selections fail cleanly.
    for args in [
        vec!["--scene", "99"],
        vec!["--scene", "3", "--from", "5000"],
        vec!["--from", "10", "--to", "5"],
    ] {
        let out = bin()
            .arg("render")
            .args(&args)
            .arg("-o")
            .arg(&d)
            .arg(&h)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1), "{args:?}");
    }
    let _ = std::fs::remove_dir_all(&d);
}

fn have(tool: &str) -> bool {
    Command::new(tool)
        .arg("-version")
        .output()
        .is_ok_and(|o| o.status.success())
}

#[test]
fn video_with_audio() {
    let Some(h) = hospital() else { return };
    if !has_content() {
        return;
    }
    if !have("ffmpeg") || !have("ffprobe") {
        eprintln!("ffmpeg/ffprobe not found; skipping");
        return;
    }
    let d = tmp("video");
    let mp4 = d.join("s7.mp4");
    let out = bin()
        .args(["video", "--scene", "7", "--fps", "10", "--work"])
        .arg(d.join("work"))
        .arg("-o")
        .arg(&mp4)
        .arg(&h)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let probe = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-show_entries",
            "stream=codec_type,duration",
            "-of",
            "csv=p=0",
        ])
        .arg(&mp4)
        .output()
        .unwrap();
    let s = String::from_utf8_lossy(&probe.stdout);
    let mut kinds = Vec::new();
    for l in s.lines() {
        let (kind, dur) = l.split_once(',').unwrap();
        let dur: f64 = dur.parse().unwrap();
        assert!((dur - 12.0).abs() <= 0.1, "{kind} lasts {dur}");
        kinds.push(kind.to_string());
    }
    kinds.sort();
    assert_eq!(kinds, ["audio", "video"], "{s}");
    assert!(d.join("work/audio.wav").is_file());
    assert!(d.join("work/events.txt").is_file());
    // MIDI is synthesized (a SoundFont installed) or left out with a note.
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("MIDI music is not in the video")
            || String::from_utf8_lossy(&out.stdout).contains("built-in synthesizer")
    );
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn video_midi_music() {
    let Some(h) = hospital() else { return };
    if !has_content() || !have("ffmpeg") {
        return;
    }
    let d = tmp("midi");
    let run = |font: &Path| {
        bin()
            .args(["video", "--scene", "7", "--fps", "5", "--soundfont"])
            .arg(font)
            .arg("-o")
            .arg(d.join("m.mp4"))
            .arg(&h)
            .output()
            .unwrap()
    };
    // A missing SoundFont: the video is still made, the reason is given.
    let out = run(Path::new("/nonexistent/font.sf2"));
    assert!(out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("no such file") || err.contains("fluidsynth not found"),
        "{err}"
    );
    // The ffmpeg engine needs FluidSynth as well.
    let out = bin()
        .args([
            "video",
            "--scene",
            "7",
            "--fps",
            "5",
            "--audio-engine",
            "ffmpeg",
        ])
        .args(["--soundfont", "/nonexistent/font.sf2", "-o"])
        .arg(d.join("f.mp4"))
        .arg(&h)
        .output()
        .unwrap();
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("MIDI music is not in the video"));
    // With MM_TEST_SOUNDFONT (a General MIDI .sf2) the music is mixed, by both engines
    // (the ffmpeg one with fluidsynth).
    if let Some(sf) = std::env::var_os("MM_TEST_SOUNDFONT") {
        let out = run(Path::new(&sf));
        assert!(out.status.success());
        let o = String::from_utf8_lossy(&out.stdout);
        assert!(o.contains("built-in synthesizer"), "{o}");
        if Command::new("fluidsynth")
            .arg("--version")
            .output()
            .is_ok_and(|o| o.status.success())
        {
            let out = bin()
                .args([
                    "video",
                    "--scene",
                    "7",
                    "--fps",
                    "5",
                    "--audio-engine",
                    "ffmpeg",
                ])
                .arg("--soundfont")
                .arg(&sf)
                .arg("-o")
                .arg(d.join("f.mp4"))
                .arg(&h)
                .output()
                .unwrap();
            assert!(out.status.success());
            let o = String::from_utf8_lossy(&out.stdout);
            assert!(o.contains("synthesized with FluidSynth"), "{o}");
        }
    }
    let _ = std::fs::remove_dir_all(&d);
}

/// RIFF WAVE `(channels, rate, frames)`.
fn wav_shape(path: &Path) -> (u16, u32, usize) {
    let d = std::fs::read(path).unwrap();
    assert_eq!(&d[..4], b"RIFF");
    let ch = u16::from_le_bytes([d[22], d[23]]);
    let rate = u32::from_le_bytes([d[24], d[25], d[26], d[27]]);
    let len = u32::from_le_bytes([d[40], d[41], d[42], d[43]]) as usize;
    (ch, rate, len / 2 / usize::from(ch))
}

#[test]
fn audio_export() {
    let Some(h) = hospital() else { return };
    if !has_content() {
        return;
    }
    let d = tmp("audio");
    let wav = d.join("s7.wav");
    let out = bin()
        .args([
            "audio",
            "--scene",
            "7",
            "--soundfont",
            "/nonexistent/font.sf2",
            "-o",
        ])
        .arg(&wav)
        .arg(&h)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    // Exactly as long as the scene plays, at 44.1 kHz stereo.
    let (ms, _) = played_ms(&h, |f| f.scene == 7);
    let (ch, rate, frames) = wav_shape(&wav);
    assert_eq!((ch, rate), (2, 44100));
    assert_eq!(frames, (ms * 44.1).round() as usize);
    assert!(String::from_utf8_lossy(&out.stderr).contains("MIDI music is not in the audio"));
    // The whole movie, with sounds in it.
    let all = d.join("all.wav");
    let out = bin()
        .arg("audio")
        .arg("-o")
        .arg(&all)
        .arg(&h)
        .output()
        .unwrap();
    assert!(out.status.success());
    let (total, _) = played_ms(&h, |_| true);
    assert_eq!(wav_shape(&all).2, (total * 44.1).round() as usize);
    let data = std::fs::read(&all).unwrap();
    assert!(data[44..].iter().any(|&b| b != 0));
    let _ = std::fs::remove_dir_all(&d);
}

/// Smooth motion at 24 fps at another size: every picture's first frame is exactly the
/// frame without smooth motion, and the in-between frames differ.
#[test]
fn smooth_png_sequence_keeps_exact_frames() {
    let Some(h) = hospital() else { return };
    if !has_content() {
        return;
    }
    let d = tmp("smooth");
    let run = |dir: &str, smooth: &str| {
        let out = bin()
            .args([
                "video",
                "--scene",
                "2",
                "--from",
                "12",
                "--to",
                "14",
                "--fps",
                "24",
                "--size",
                "320x240",
                "--mode",
                "smooth",
                "--png-sequence",
                "--no-audio",
                "--threads",
                "3",
                smooth,
                "-o",
            ])
            .arg(d.join(dir))
            .arg(&h)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let mut v: Vec<Vec<u8>> = Vec::new();
        for k in 0.. {
            match std::fs::read(d.join(dir).join(format!("frame_{k:06}.png"))) {
                Ok(b) => v.push(b),
                Err(_) => break,
            }
        }
        v
    };
    let held = run("held", "--no-smooth");
    let smooth = run("smooth", "--smooth");
    // Three pictures of 1/6 s: 12 frames.
    assert_eq!(held.len(), 12);
    assert_eq!(smooth.len(), 12);
    for k in 0..12 {
        if k % 4 == 0 {
            assert_eq!(held[k], smooth[k], "frame {k}");
        } else {
            assert_eq!(held[k], held[k - k % 4], "held frame {k}");
        }
    }
    assert!((0..12).any(|k| k % 4 != 0 && held[k] != smooth[k]));
    let _ = std::fs::remove_dir_all(&d);
}

/// Videos are converted with BT.709 and tagged; odd sizes for 4:2:0 are refused before any
/// work; a failed export leaves an existing file as it was and no `.part` behind.
#[test]
fn video_colour_tags_sizes_and_failures() {
    let Some(h) = hospital() else { return };
    if !has_content() {
        return;
    }
    if !have("ffmpeg") || !have("ffprobe") {
        eprintln!("ffmpeg/ffprobe not found; skipping");
        return;
    }
    let d = tmp("tags");
    let run = |out: &Path, extra: &[&str]| {
        bin()
            .args([
                "video",
                "--scene",
                "7",
                "--to",
                "6",
                "--fps",
                "12",
                "--no-audio",
            ])
            .args(extra)
            .arg("-o")
            .arg(out)
            .arg(&h)
            .output()
            .unwrap()
    };
    let mp4 = d.join("tagged.mp4");
    let o = run(&mp4, &["--size", "320x180"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert!(!d.join("tagged.mp4.part").exists());
    let probe = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-select_streams",
            "v",
            "-show_entries",
            "stream=pix_fmt,color_space,color_primaries,color_transfer,color_range",
            "-of",
            "csv=p=0",
        ])
        .arg(&mp4)
        .output()
        .unwrap();
    let s = String::from_utf8_lossy(&probe.stdout);
    assert_eq!(s.trim(), "yuv420p,tv,bt709,bt709,bt709", "{s}");

    // Odd size: refused at once, with the nearest size that works.
    let odd = d.join("odd.mp4");
    let o = run(&odd, &["--size", "321x181"]);
    assert!(!o.status.success());
    let e = String::from_utf8_lossy(&o.stderr);
    assert!(e.contains("--size 322x182"), "{e}");
    assert!(!odd.exists() && !d.join("odd.mp4.part").exists());

    // The encoder fails: the existing file is untouched.
    let keep = d.join("keep.mp4");
    std::fs::write(&keep, b"old").unwrap();
    let o = run(&keep, &["--size", "320x180", "--pix-fmt", "no_such_format"]);
    assert!(!o.status.success());
    assert_eq!(std::fs::read(&keep).unwrap(), b"old");
    assert!(!d.join("keep.mp4.part").exists());
    let _ = std::fs::remove_dir_all(&d);
}
