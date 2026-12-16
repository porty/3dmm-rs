//! Every sample movie: decode, load, play to the end; frame counts and stored lifetimes
//! cross-checked. Needs `MM_CONTENT_DIR` and `MM_MOVIES_DIR` (searched recursively for
//! `*.3mm`); skipped when unset. With `MM_CI_DIR` set to an extracted McZee's Cut CI
//! render directory (`runs/<rev>/render`), actor poses and camera changes are compared
//! with the real engine's capture.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use mm_movie::{Movie, MovieFile, Player, PlayerOptions, ShotKind};

fn env_dir(name: &str) -> Option<PathBuf> {
    let p = PathBuf::from(std::env::var_os(name)?);
    p.is_absolute().then_some(p)
}

fn movies(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = rd.flatten().map(|e| e.path()).collect();
    entries.sort();
    for p in entries {
        if p.is_dir() {
            if p.file_name().is_some_and(|n| n == ".git") {
                continue;
            }
            movies(&p, out);
        } else if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("3mm")) {
            out.push(p);
        }
    }
}

fn setup() -> Option<(mm_content::Library, Vec<PathBuf>)> {
    let (Some(content), Some(mdir)) = (env_dir("MM_CONTENT_DIR"), env_dir("MM_MOVIES_DIR")) else {
        eprintln!("MM_CONTENT_DIR / MM_MOVIES_DIR not set (absolute); skipping");
        return None;
    };
    let lib = mm_content::Library::open_dir(content).ok()?;
    let mut list = Vec::new();
    movies(&mdir, &mut list);
    // The same movie is often present several times; test each content once.
    let mut seen = std::collections::HashSet::new();
    list.retain(|p| std::fs::read(p).is_ok_and(|b| seen.insert(b)));
    Some((lib, list))
}

#[test]
fn every_movie_plays_to_the_end() {
    let Some((lib, list)) = setup() else { return };
    assert!(!list.is_empty(), "no movies found");
    let (mut all_checked, mut all_mismatched) = (0, 0);
    for path in &list {
        let bytes = std::fs::read(path).unwrap();
        let movie = Arc::new(
            Movie::load_bytes(&lib, bytes).unwrap_or_else(|e| panic!("{}: {e}", path.display())),
        );
        let name = path.file_name().unwrap().to_string_lossy();
        assert!(
            movie.data.warnings.is_empty(),
            "{name}: decode warnings {:?}",
            movie.data.warnings
        );
        assert!(
            movie.warnings.is_empty(),
            "{name}: load warnings {:?}",
            movie.warnings
        );
        let mut p = Player::new(
            movie.clone(),
            PlayerOptions {
                pose: true,
                ..Default::default()
            },
        );
        let mut frames = vec![0i64; movie.data.scenes.len()];
        let mut last_t = -1.0f64;
        let mut ended = false;
        let mut total = 0.0;
        for f in p.by_ref() {
            assert!(f.time_ms >= last_t, "{name}: time went back at {}", f.index);
            assert!(f.hold_ms >= 0.0 && f.hold_ms.is_finite());
            last_t = f.time_ms;
            if f.kind == ShotKind::Frame {
                frames[f.scene] += 1;
            }
            for a in &f.actors {
                for part in &a.parts {
                    assert!(
                        part.world.m.iter().flatten().all(|v| v.is_finite()),
                        "{name}: NaN pose"
                    );
                }
            }
            total = f.time_ms + f.duration_ms();
            ended |= f.last;
        }
        assert!(
            p.warnings().is_empty(),
            "{name}: playback warnings {:?}",
            p.warnings()
        );
        assert!(
            ended || movie.data.scenes.is_empty(),
            "{name}: no last frame"
        );
        // Every scene frame is shown exactly once.
        for (i, s) in movie.data.scenes.iter().enumerate() {
            assert_eq!(frames[i], s.frame_count(), "{name}: scene {i} frames");
        }
        // Stored actor lifetimes agree with recomputing them from the events.
        let mut checked = 0;
        let mut mismatched = 0;
        for (si, s) in movie.data.scenes.iter().enumerate() {
            for (ai, a) in s.actors.iter().enumerate() {
                if let (Some(stored), Some(computed)) = (
                    a.last_frame,
                    mm_movie::play::computed_last_frame(&movie, si, ai),
                ) {
                    if stored != computed {
                        eprintln!(
                            "LIFETIME {name}: scene {si} actor {} ({}) stored {stored} computed {computed}",
                            a.arid,
                            movie.scenes[si].bodies[ai]
                                .as_ref()
                                .map_or("?", |b| b.name())
                        );
                        mismatched += 1;
                    }
                    checked += 1;
                }
            }
        }
        all_checked += checked;
        all_mismatched += mismatched;
        eprintln!(
            "{name}: {} scenes, frames {:?}, {:.1} s, {checked} actor lifetimes checked, {mismatched} differ",
            movie.data.scenes.len(),
            frames,
            total / 1000.0
        );
    }
    // A stored nfrmLast can be later than the recomputed one: editing raises it
    // (ACTR::_FAddDoAev) without recomputing. That is rare in the samples.
    assert!(
        all_mismatched * 20 <= all_checked,
        "{all_mismatched} of {all_checked} stored lifetimes differ"
    );
}

#[test]
fn decode_only_is_lossless_about_counts() {
    let Some((_, list)) = setup() else { return };
    for path in &list {
        let (file, m) = MovieFile::from_bytes(std::fs::read(path).unwrap()).unwrap();
        let actr = file.chunks_with_tag(mm_movie::file::tags::ACTR).count();
        let tbox = file.chunks_with_tag(mm_movie::file::tags::TBOX).count();
        let scen = file.chunks_with_tag(mm_movie::file::tags::SCEN).count();
        assert_eq!(m.scenes.len(), scen, "{}", path.display());
        assert_eq!(
            m.scenes.iter().map(|s| s.actors.len()).sum::<usize>(),
            actr,
            "{}",
            path.display()
        );
        assert_eq!(
            m.scenes.iter().map(|s| s.text_boxes.len()).sum::<usize>(),
            tbox,
            "{}",
            path.display()
        );
    }
}

/// A McZee's Cut `--poses` capture: per frame (ms, scene, camera, actors' part matrices).
struct Capture {
    frame: i64,
    ms: f64,
    scene: usize,
    camera: i32,
    actors: Vec<(i32, Vec<[f32; 12]>)>,
}

fn parse_poses(text: &str) -> Vec<Capture> {
    let mut out: Vec<Capture> = Vec::new();
    for l in text.lines() {
        let w: Vec<&str> = l.split_whitespace().collect();
        match w.first().copied() {
            Some("F") if w.len() >= 6 => {
                let frame = w[1].parse().unwrap_or(-1);
                // "A frame that never got screen time is written again with the same
                // number: the last block for a frame wins."
                if out.last().is_some_and(|c| c.frame == frame) {
                    out.pop();
                }
                out.push(Capture {
                    frame,
                    ms: w[2].parse().unwrap_or(0.0),
                    scene: w[3].parse().unwrap_or(0),
                    camera: w[5].parse().unwrap_or(0),
                    actors: Vec::new(),
                });
            }
            Some("A") if w.len() >= 2 => {
                if let Some(c) = out.last_mut() {
                    c.actors.push((w[1].parse().unwrap_or(0), Vec::new()));
                }
            }
            Some("P") if w.len() >= 16 => {
                if let Some(a) = out.last_mut().and_then(|c| c.actors.last_mut()) {
                    let mut m = [0f32; 12];
                    for (i, v) in m.iter_mut().enumerate() {
                        *v = w[4 + i].parse().unwrap_or(f32::NAN);
                    }
                    a.1.push(m);
                }
            }
            _ => {}
        }
    }
    out
}

#[test]
fn poses_match_the_real_engine() {
    let Some((lib, list)) = setup() else { return };
    let Some(ci) = env_dir("MM_CI_DIR") else {
        eprintln!("MM_CI_DIR not set; skipping");
        return;
    };
    let mut any = false;
    for (movie_name, dir) in [("City Tour.3mm", "City-Tour"), ("Venus31.3mm", "Venus31")] {
        let poses = ci.join(dir).join("mono/poses/poses.txt");
        let Ok(text) = std::fs::read_to_string(&poses) else {
            continue;
        };
        let norm = |s: &str| s.to_ascii_lowercase().replace(' ', "");
        let Some(path) = list.iter().find(|p| {
            p.file_name()
                .is_some_and(|n| norm(&n.to_string_lossy()) == norm(movie_name))
        }) else {
            continue;
        };
        any = true;
        let movie = Arc::new(Movie::load_bytes(&lib, std::fs::read(path).unwrap()).unwrap());
        let ours: Vec<_> = Player::new(movie, PlayerOptions::default())
            .filter(|f| f.kind == ShotKind::Frame)
            .collect();
        let caps = parse_poses(&text);
        let (mut compared, mut bad, mut cams) = (0, 0, 0);
        for c in &caps {
            // Our pictures of that scene up around the capture time (the capture runs a
            // few 5 ms ticks late; at a transition's end two frames can be up at once).
            let cands: Vec<_> = ours
                .iter()
                .filter(|f| {
                    f.scene == c.scene
                        && f.shown_ms() <= c.ms + 40.0
                        && f.shown_ms() + f.hold_ms >= c.ms - 40.0
                })
                .collect();
            if cands.is_empty() {
                continue;
            }
            if !cands.iter().any(|f| f.camera == c.camera) {
                cams += 1;
                eprintln!(
                    "camera at {} ms scene {}: real {}, ours {:?}",
                    c.ms,
                    c.scene,
                    c.camera,
                    cands
                        .iter()
                        .map(|f| (f.frame, f.camera, f.shown_ms()))
                        .collect::<Vec<_>>()
                );
            }
            for (arid, parts) in &c.actors {
                compared += 1;
                let ok = cands.iter().any(|f| {
                    f.actors.iter().any(|a| {
                        a.arid == *arid
                            && a.parts.iter().all(|p| {
                                parts.get(p.part).is_some_and(|m| {
                                    (0..12).all(|i| {
                                        let tol = if i >= 9 { 0.05 } else { 0.005 };
                                        (p.world.m[i / 3][i % 3] - m[i]).abs() <= tol
                                    })
                                })
                            })
                    })
                });
                if !ok {
                    bad += 1;
                }
            }
        }
        eprintln!(
            "{movie_name}: {} captures, {compared} actor poses, {bad} mismatched, {cams} camera mismatches",
            caps.len()
        );
        assert!(compared > 0);
        assert_eq!(bad, 0, "{movie_name}: poses differ from the real engine");
        assert_eq!(cams, 0, "{movie_name}: camera differs from the real engine");
    }
    if !any {
        eprintln!("no captures found under MM_CI_DIR");
    }
}

#[test]
fn transition_times_match_the_real_engine() {
    let Some((lib, list)) = setup() else { return };
    let Some(ci) = env_dir("MM_CI_DIR") else {
        eprintln!("MM_CI_DIR not set; skipping");
        return;
    };
    let norm = |s: &str| s.to_ascii_lowercase().replace([' ', '-'], "");
    for dir in [
        "City-Tour",
        "Hospital",
        "Jungle",
        "Space",
        "The-Book",
        "Venus31",
    ] {
        let Ok(events) = std::fs::read(ci.join(dir).join("mono/events.txt")) else {
            continue;
        };
        let events = String::from_utf8_lossy(&events);
        let Some(path) = list.iter().find(|p| {
            p.file_stem()
                .is_some_and(|n| norm(&n.to_string_lossy()) == norm(dir))
        }) else {
            continue;
        };
        let real: Vec<(f64, String)> = events
            .lines()
            .filter_map(|l| {
                let mut w = l.split_whitespace();
                let t: f64 = w.next()?.parse().ok()?;
                (w.next()? == "transition")
                    .then(|| (t * 1000.0, w.next().unwrap_or("").to_string()))
            })
            .skip(1) // the initial cut when playback starts
            .collect();
        let end: f64 = events
            .lines()
            .filter_map(|l| {
                let mut w = l.split_whitespace();
                let t: f64 = w.next()?.parse().ok()?;
                (w.next()? == "end").then_some(t * 1000.0)
            })
            .next()
            .unwrap_or(0.0);
        let movie = Arc::new(Movie::load_bytes(&lib, std::fs::read(path).unwrap()).unwrap());
        let mut ours = Vec::new();
        let mut our_end = 0.0;
        for f in Player::new(
            movie,
            PlayerOptions {
                pose: false,
                ..Default::default()
            },
        ) {
            if let Some(t) = f.transition {
                ours.push((f.time_ms, t.kind.name().to_string()));
            }
            our_end = f.time_ms + f.duration_ms();
        }
        assert_eq!(ours.len(), real.len(), "{dir}: transitions");
        let worst = ours
            .iter()
            .zip(&real)
            .map(|(a, b)| {
                assert_eq!(a.1, b.1, "{dir}: transition kind at {} ms", b.0);
                (a.0 - b.0).abs()
            })
            .fold(0.0, f64::max);
        eprintln!(
            "{dir}: {} transitions, worst {worst:.0} ms off; end {:.0} ms vs {:.0} ms",
            ours.len(),
            our_end,
            end
        );
        // The capture clock ticks in 5 ms steps and runs a little late.
        assert!(worst < 100.0, "{dir}: transition {worst} ms off");
        // Credits scrolling depends on Windows' font metrics (approximated).
        assert!(
            (our_end - end).abs() < 2500.0,
            "{dir}: end {our_end} vs {end}"
        );
    }
}

#[test]
fn seek_returns_posed_frames() {
    let Some((lib, list)) = setup() else { return };
    let Some(path) = list.iter().find(|p| {
        p.file_name()
            .is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case("venus31.3mm"))
    }) else {
        return;
    };
    let movie = Arc::new(Movie::load_bytes(&lib, std::fs::read(path).unwrap()).unwrap());
    let mut p = Player::new(movie, PlayerOptions::default());
    for (scene, frame) in [(4, 29), (1, 10), (4, 30), (0, 1)] {
        let f = p.seek(scene, frame).expect("frame");
        assert_eq!((f.scene, f.frame), (scene, frame));
        assert!(
            f.actors.iter().all(|a| !a.parts.is_empty()),
            "unposed actor at {scene}:{frame}"
        );
        if scene == 4 {
            assert!(!f.actors.is_empty());
        }
    }
}

/// A movie loaded after another (with what both use shared) is the movie loaded on its
/// own: here even after a different movie.
#[test]
fn loading_after_another_movie_changes_nothing() {
    let Some((lib, list)) = setup() else { return };
    let play = |m: &Arc<Movie>| {
        let options = PlayerOptions {
            pose: true,
            ..Default::default()
        };
        let mut p = Player::new(m.clone(), options);
        // Some pictures of each are enough: what is played is what was loaded.
        let mut out = Vec::new();
        for s in p.by_ref().take(60) {
            let (cues, scene) = (s.sounds_started.len(), (s.scene, s.frame, s.camera));
            out.push(format!("{scene:?} {} {} {cues}", s.time_ms, s.hold_ms));
            // (Not the bodies: their maps print in any order.)
            for a in &s.actors {
                out.push(format!("{} {} {} {:?}", a.arid, a.action, a.cel, a.root));
                for f in &a.parts {
                    let points = a.body.model(f.model).map(|m| m.vertices.len());
                    out.push(format!("{:?} {points:?} {:?}", f.model, f.world));
                }
            }
        }
        (out, p.warnings().to_vec())
    };
    let mut before: Option<Arc<Movie>> = None;
    let mut shared = 0;
    for path in &list {
        let bytes = std::fs::read(path).unwrap();
        if bytes.len() > 2_000_000 {
            continue;
        }
        let name = path.file_name().unwrap().to_string_lossy();
        let alone = Arc::new(Movie::load_bytes(&lib, bytes.clone()).unwrap());
        let first = before.as_ref().unwrap_or(&alone);
        // After another movie, and after itself.
        for b in [first, &alone] {
            let after = Arc::new(Movie::load_after(&lib, bytes.clone(), b).unwrap());
            assert_eq!(after.warnings, alone.warnings, "{name}");
            assert_eq!(after.sources, alone.sources, "{name}");
            assert_eq!(after.scenes.len(), alone.scenes.len(), "{name}");
            for (a, o) in after.scenes.iter().zip(&alone.scenes) {
                let bkgd = |s: &mm_movie::load::LoadedScene| {
                    (s.background.as_ref()).map(|b| (b.tag, format!("{:?}", b.background.name)))
                };
                assert_eq!(bkgd(a), bkgd(o), "{name}");
                let bodies = |s: &mm_movie::load::LoadedScene| {
                    (s.bodies.iter())
                        .map(|b| {
                            b.as_ref().map(|b| {
                                (
                                    b.tag,
                                    b.name().to_string(),
                                    b.template.actions.len(),
                                    b.template.models.len(),
                                    format!("{:?}", b.text),
                                )
                            })
                        })
                        .collect::<Vec<_>>()
                };
                assert_eq!(bodies(a), bodies(o), "{name}");
                shared += (a.bodies.iter().flatten())
                    .zip(o.bodies.iter().flatten())
                    .filter(|(a, o)| Arc::ptr_eq(a, o))
                    .count();
            }
            let sounds = |m: &Movie| {
                m.sounds()
                    .map(|(k, s)| (*k, s.tag, format!("{:?}", s.info), s.data()))
                    .collect::<Vec<_>>()
            };
            assert!(sounds(&after) == sounds(&alone), "{name}: sounds");
            assert!(play(&after) == play(&alone), "{name}: playback");
        }
        before = Some(alone);
    }
    assert!(shared > 0 || before.is_none());
}

/// With the real discs (`MM_TEST_ISOS`, a path list with the US and the UK one): a movie
/// loaded after the same one was loaded with the other disc's voices and fonts has this
/// one's, all of them.
#[test]
fn loading_after_the_other_edition_changes_nothing() {
    use mm_content::{Edition, EditionChoice, Library};
    let Some((_, list)) = setup() else { return };
    let Some(isos) = std::env::var_os("MM_TEST_ISOS") else {
        eprintln!("MM_TEST_ISOS not set; skipping");
        return;
    };
    let mut both = Library::new();
    for iso in std::env::split_paths(&isos) {
        both.merge(Library::open_path(iso).unwrap());
    }
    if both.editions().len() < 2 {
        return;
    }
    let [us, uk] = Edition::ALL.map(|e| both.with_edition(EditionChoice::all(e)).0);
    // Every sound's data and every 3-D text's letters: the discs' differ in the boxes
    // around them, which space the text, not in their vertices.
    let content = |m: &Movie| {
        let sounds: Vec<_> = m.sounds().map(|(k, s)| (*k, s.data())).collect();
        let texts: Vec<_> = (m.scenes.iter().flat_map(|s| &s.bodies).flatten())
            .filter(|b| b.is_text())
            .map(|b| {
                let mut v: Vec<_> = (b.template.models.iter())
                    .map(|(k, (_, m))| (*k, format!("{m:?}")))
                    .collect();
                v.sort();
                v
            })
            .collect();
        (sounds, texts)
    };
    let mut differ = (0, 0);
    for path in &list {
        let bytes = std::fs::read(path).unwrap();
        if bytes.len() > 2_000_000 {
            continue;
        }
        let load = |lib| Movie::load_bytes(lib, bytes.clone()).unwrap();
        let (a, b) = (load(&us), load(&uk));
        let after = |lib, m| content(&Movie::load_after(lib, bytes.clone(), m).unwrap());
        let (ca, cb) = (content(&a), content(&b));
        assert!(after(&uk, &a) == cb, "{}: UK after US", path.display());
        assert!(after(&us, &b) == ca, "{}: US after UK", path.display());
        differ.0 += usize::from(ca.0 != cb.0);
        differ.1 += usize::from(ca.1 != cb.1);
    }
    println!("movies with other sounds, other letters: {differ:?}");
    assert!(
        differ.0 > 0 && differ.1 > 0,
        "no movie tells the discs' sounds, or their letters, apart"
    );
}

/// The timeline's spans say of every frame what playing the movie shows there.
#[test]
fn tracks_agree_with_playback() {
    use mm_movie::{Doing, scene_tracks};
    use std::collections::HashMap;

    let Some((lib, list)) = setup() else { return };
    let (mut kinds, mut stops, mut sounds) = (HashMap::new(), 0, 0);
    for path in &list {
        let bytes = std::fs::read(path).unwrap();
        let movie = Arc::new(Movie::load_bytes(&lib, bytes).unwrap());
        let name = path.file_name().unwrap().to_string_lossy();
        let mut played: HashMap<(usize, i32), Vec<(i32, i32)>> = HashMap::new();
        let mut started = vec![0; movie.data.scenes.len()];
        let player = Player::new(
            movie.clone(),
            PlayerOptions {
                pose: false,
                ..PlayerOptions::default()
            },
        );
        for f in player {
            started[f.scene] += f.sounds_started.len();
            if f.kind == ShotKind::Frame {
                let mut on: Vec<_> = f.actors.iter().map(|a| (a.arid, a.action)).collect();
                on.sort();
                played.insert((f.scene, f.frame), on);
            }
        }
        for (i, sf) in movie.data.scenes.iter().enumerate() {
            let t = scene_tracks(&movie, i);
            for frame in sf.first_frame..=sf.last_frame {
                let mut on: Vec<_> = t
                    .actors
                    .iter()
                    .filter_map(|a| a.at(frame).map(|s| (a.arid, s.action)))
                    .collect();
                on.sort();
                assert_eq!(on, played[&(i, frame)], "{name}: scene {i} frame {frame}");
            }
            for a in &t.actors {
                for w in a.spans.windows(2) {
                    assert!(w[0].last < w[1].first, "{name}: {w:?}");
                }
                for s in &a.spans {
                    assert!(s.first <= s.last && s.first >= sf.first_frame);
                    assert!(s.last <= sf.last_frame);
                    *kinds.entry(s.doing).or_insert(0) += 1;
                }
                // It is on stage where it stops, and was moving just before.
                for &f in &a.stops {
                    assert!(a.at(f).is_some(), "{name}: stop {f}");
                    assert_eq!(a.at(f - 1).unwrap().doing, Doing::Moving, "{name}: {f}");
                }
                stops += a.stops.len();
            }
            assert!(
                t.sounds
                    .iter()
                    .all(|s| s.first >= sf.first_frame && s.last <= sf.last_frame)
            );
            // Nothing heard is missing, though music from before isn't in the spans and a
            // motion's sounds are put together.
            // (A scene can ask for the music that is playing already: it isn't started again.)
            assert!(!t.sounds.is_empty() || started[i] == 0, "{name}: scene {i}");
            sounds += t.sounds.len();
        }
    }
    println!("spans {kinds:?}, {stops} stops, {sounds} sounds");
    assert!(kinds.len() == 3 && stops > 0 && sounds > 0);
}
