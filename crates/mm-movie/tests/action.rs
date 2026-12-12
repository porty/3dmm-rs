//! The action preview's poses ([`mm_movie::action`]) against playback, and damaged
//! templates. Needs `MM_CONTENT_DIR` and `MM_MOVIES_DIR`; skipped when unset.
#![cfg(feature = "render")]

use std::path::{Path, PathBuf};
use std::sync::Arc;

use mm_movie::action::{ActionPoser, ActionRenderer};
use mm_movie::{Movie, Player, PlayerOptions};

fn movies(dir: &Path, out: &mut Vec<PathBuf>) {
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .map(|rd| rd.flatten().map(|e| e.path()).collect())
        .unwrap_or_default();
    entries.sort();
    for p in entries {
        if p.is_dir() {
            if p.file_name().is_none_or(|n| n != ".git") {
                movies(&p, out);
            }
        } else if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("3mm")) {
            out.push(p);
        }
    }
}

fn setup() -> Option<(mm_content::Library, Vec<Vec<u8>>)> {
    let dir = |name| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    };
    let (Some(content), Some(mdir)) = (dir("MM_CONTENT_DIR"), dir("MM_MOVIES_DIR")) else {
        eprintln!("MM_CONTENT_DIR / MM_MOVIES_DIR not set (absolute); skipping");
        return None;
    };
    let lib = mm_content::Library::open_dir(content).ok()?;
    let mut list = Vec::new();
    movies(&mdir, &mut list);
    let mut seen = std::collections::HashSet::new();
    let list = list
        .iter()
        .filter_map(|p| std::fs::read(p).ok())
        .filter(|b| seen.insert(b.clone()))
        .collect();
    Some((lib, list))
}

fn same_material(
    a: &mm_model::PartMaterial<'_, mm_movie::play::actor::SetMaterial>,
    b: &mm_movie::PartMaterial,
) -> bool {
    use mm_model::PartMaterial as A;
    use mm_movie::PartMaterial as B;
    use mm_movie::play::actor::SetMaterial as S;
    match (a, b) {
        (A::None, B::None) => true,
        (A::Custom { cmid, index, .. }, B::Custom { cmid: c, index: i }) => (cmid, index) == (c, i),
        (A::Generic(S::Generic(a)), B::Generic(b)) => Arc::ptr_eq(a, b),
        (A::Generic(S::Solid { base, range }), B::Solid { base: b, range: r }) => {
            (base, range) == (b, r)
        }
        _ => false,
    }
}

/// Posed at the action and cel playback has it in, an actor has the same parts, wears the
/// same, and is bent the same way, at every tenth frame of the sample movies.
#[test]
fn poses_are_playbacks() {
    let Some((lib, list)) = setup() else { return };
    let mut checked = 0;
    for bytes in list {
        let movie = Arc::new(Movie::load_bytes(&lib, bytes).unwrap());
        let mut player = Player::new(movie.clone(), PlayerOptions::default());
        let mut n = 0;
        for f in player.by_ref() {
            n += 1;
            if n % 10 != 1 {
                continue;
            }
            for a in &f.actors {
                if a.parts.is_empty() {
                    continue;
                }
                let p = ActionPoser::new(&movie, f.scene, a.index, f.frame).unwrap();
                let anid = usize::try_from(a.action).unwrap();
                let cels = p.body().template.actions[anid].cels.len() as i64;
                let cel = i64::from(a.cel).rem_euclid(cels) as usize;
                let mut b = p.pose(anid, cel).unwrap();
                let t = p.body().template.clone();
                let posed: Vec<_> = b.parts_in_draw_order(&t).unwrap().collect();
                assert_eq!(posed.len(), a.parts.len());
                // Both seen from their first part.
                let mine = posed[0].world.inverse();
                let theirs = a.parts[0].world.inverse();
                for (m, t) in posed.iter().zip(&a.parts) {
                    assert_eq!(m.model_chunk, t.model);
                    assert!(same_material(&m.material, &t.material), "{:?}", t.material);
                    let (Some(mine), Some(theirs)) = (&mine, &theirs) else {
                        continue;
                    };
                    let (m, t) = (m.world.then(mine), t.world.then(theirs));
                    let (m, t) = (m.translation_part(), t.translation_part());
                    assert!(
                        (m - t).length() < 0.01 * (1.0 + t.length()),
                        "{}: {m:?} {t:?}",
                        a.arid
                    );
                    checked += 1;
                }
            }
        }
    }
    eprintln!("{checked} parts");
    assert!(checked > 1000);
}

/// Templates with an action without cels, a cel of missing models, or matrices that are
/// no numbers: an error or an empty picture, not a panic.
#[test]
fn damaged_templates() {
    let Some((lib, list)) = setup() else { return };
    let mut movie = list
        .into_iter()
        .filter_map(|b| Movie::load_bytes(&lib, b).ok())
        .find(|m| {
            m.scenes
                .first()
                .is_some_and(|s| s.bodies.iter().flatten().any(|b| !b.is_text()))
        })
        .unwrap();
    let index = movie.scenes[0]
        .bodies
        .iter()
        .position(|b| b.as_ref().is_some_and(|b| !b.is_text()))
        .unwrap();
    let frame = (0..500)
        .find(|&f| ActionPoser::new(&movie, 0, index, f).is_some_and(|p| p.pose(0, 0).is_ok()))
        .unwrap();
    let mut body = movie.scenes[0].bodies[index].take().unwrap();
    // The other actors with this template go.
    movie.scenes[0].bodies.fill(None);
    for s in &mut movie.scenes[1..] {
        s.bodies.clear();
    }
    {
        let body = Arc::get_mut(&mut body).unwrap();
        let mut t = (*body.template).clone();
        t.actions.truncate(3);
        while t.actions.len() < 4 {
            t.actions.push(t.actions[0].clone());
        }
        t.actions[1].cels.clear();
        for c in &mut t.actions[2].cels {
            c.parts.clear();
        }
        let bad = mm_math::Mat34::translation(mm_math::Vec3::new(f32::NAN, f32::MAX, 0.0));
        t.actions[3].matrices.fill(bad);
        // An action far longer than any.
        let mut long = t.actions[0].clone();
        long.cels = long.cels.iter().cycle().take(300_000).cloned().collect();
        t.actions.push(long);
        body.template = Arc::new(t);
    }
    movie.scenes[0].bodies[index] = Some(body);
    let mut p = ActionPoser::new(&movie, 0, index, frame).unwrap();
    let mut r = ActionRenderer::default();
    let seen = |i: mm_image::RgbaImage| {
        i.rgba
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[3] > 0)
            .count()
    };
    assert!(seen(r.render(&mut p, 0, 0, (90, 60), 1).unwrap()) > 50);
    assert!(p.bounds(1).is_none() && p.camera(1, 1.0).is_none());
    assert!(r.render(&mut p, 1, 0, (90, 60), 1).is_err());
    assert!(p.bounds(3).is_none(), "no point is a number");
    assert_eq!(seen(r.render(&mut p, 3, 0, (90, 60), 1).unwrap()), 0);
    // Bounded by a part of its cels, so within a moment.
    let (lo, hi) = p.bounds(0).unwrap();
    let (a, b) = p.bounds(4).unwrap();
    assert!(a.x >= lo.x && a.y >= lo.y && a.z >= lo.z);
    assert!(b.x <= hi.x && b.y <= hi.y && b.z <= hi.z && b.y > a.y);
    assert!(seen(r.render(&mut p, 4, 299_999, (90, 60), 1).unwrap()) > 50);
    for anid in [2, 3, 5, usize::MAX] {
        for cel in [0, 1, usize::MAX] {
            let _ = p.bounds(anid);
            let _ = r.render(&mut p, anid, cel, (90, 60), 2);
        }
    }
    assert!(r.render(&mut p, 5, 0, (90, 60), 1).is_err());
    assert!(ActionPoser::new(&movie, 0, usize::MAX, 1).is_none());
    assert!(ActionPoser::new(&movie, 99, 0, 1).is_none());
    // And the sound one still draws after them.
    assert!(seen(r.render(&mut p, 0, 0, (90, 60), 1).unwrap()) > 50);
}

/// Moved to another frame a poser keeps its bounds, and says whether pictures are the
/// same: exactly when they are, over the frames of the sample movies.
#[test]
fn moved_posers_say_whether_they_look_the_same() {
    let Some((lib, list)) = setup() else { return };
    let mut r = ActionRenderer::default();
    let (mut same, mut other) = (0, 0);
    for bytes in list.into_iter().take(4) {
        let movie = Movie::load_bytes(&lib, bytes).unwrap();
        for (si, scene) in movie.scenes.iter().enumerate().take(3) {
            for index in 0..scene.bodies.len().min(6) {
                let at = |f| ActionPoser::new(&movie, si, index, f);
                let frames: Vec<i32> = (1..200).step_by(7).filter(|&f| at(f).is_some()).collect();
                let Some(mut p) = frames.first().and_then(|&f| at(f)) else {
                    continue;
                };
                let picture = |r: &mut ActionRenderer, p: &mut ActionPoser| {
                    r.render(p, 0, 0, (60, 40), 1).ok().map(|i| i.rgba)
                };
                let mut was = picture(&mut r, &mut p);
                for &f in &frames[1..] {
                    let says = p.update(at(f).unwrap(), 0);
                    let now = picture(&mut r, &mut p);
                    // The moved one draws as one made there does.
                    let mut fresh = at(f).unwrap();
                    assert_eq!(p.bounds(0), fresh.bounds(0));
                    assert!(now == picture(&mut r, &mut fresh));
                    if says {
                        assert!(now == was, "actor {index} at {f}");
                        same += 1;
                    } else {
                        other += 1;
                    }
                    was = now;
                }
            }
        }
    }
    eprintln!("{same} the same, {other} not");
    assert!(same > 20);
}
