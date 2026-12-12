//! Path recording (editor milestone M4) against the sample movies: recorded sample
//! actors are rebuilt by recording, with the mouse input worked out from their stored
//! route nodes, and compared byte for byte (`PATH` and `GGAE`). Actors whose path was
//! cut back (`DeleteBackCore`, M10) are rebuilt from a made-up beginning and chopped
//! back. Needs `MM_MOVIES_DIR`
//! and `MM_CONTENT_DIR`; skipped when unset.

mod common;

use std::sync::Arc;

use mm_edit::path::{self, Drag, FRAME_MS, PathInput, raw_for_smoothed};
use mm_edit::{ActorEnv, MovieDoc};
use mm_movie::encode::{self, Format, Layout};
use mm_movie::file::{ActorEventKind, ActorFile, DWR_NIL, Rtel, Xyz};
use mm_movie::fixed::{self, length3};
use mm_movie::load::Body;
use mm_movie::play::actor::{
    ActorPlay, ActorSink, ActorSoundRequest, EditLookup, MoveScope, NoSounds, Placement,
    RECORD_HOLD_MS, RECORD_START_DISTANCE,
};

struct Quiet;
impl ActorSink for Quiet {
    fn sound(&mut self, _: i32, _: ActorSoundRequest) {}
    fn material(&self, _: &mm_core::Tag) -> Option<Arc<mm_movie::load::LoadedMaterial>> {
        None
    }
    fn warn(&mut self, _: String) {}
}

fn library() -> Option<mm_content::Library> {
    let Some(dir) = common::env_dir("MM_CONTENT_DIR") else {
        eprintln!("MM_CONTENT_DIR not set (absolute); skipping");
        return None;
    };
    Some(mm_content::Library::open_dir(dir).unwrap())
}

fn sub(a: Xyz, b: Xyz) -> Xyz {
    Xyz::new(
        a.x.wrapping_sub(b.x),
        a.y.wrapping_sub(b.y),
        a.z.wrapping_sub(b.z),
    )
}

/// A smoothed motion `s` from `cur` that makes `FRecordMove` put the next node exactly
/// at `next` with step `step`: `cur + s * BrsDiv(step, |s|) == next` in 16.16. The
/// mouse usually moved several steps' worth in a frame, so the fraction `f` is searched
/// from the largest that the rounding allows downwards; for each, the motions that `f`
/// takes to `next` form a box, and one in it must give `f` back.
fn smoothed_motion(cur: Xyz, next: Xyz, step: i32) -> Option<Xyz> {
    let v = sub(next, cur);
    let l0 = i64::from(length3(v.x, v.y, v.z));
    let step64 = i64::from(step);
    let f_hi = if l0 == step64 {
        65536
    } else {
        (l0 / (step64 - l0).abs().max(1) + 4).min(65536)
    };
    let ceil_div = |a: i64, b: i64| (a + b - 1).div_euclid(b);
    let comps = [v.x, v.y, v.z];
    for f in (1..=f_hi).rev().take(40_000) {
        let mut boxes = [(0i64, 0i64); 3];
        let mut ok = true;
        for (b, &c) in boxes.iter_mut().zip(&comps) {
            let c = i64::from(c);
            let lo = ceil_div(c * 65536, f);
            let hi = ceil_div((c + 1) * 65536, f) - 1;
            if lo > hi {
                ok = false;
                break;
            }
            *b = (lo, hi);
        }
        if !ok {
            continue;
        }
        let picks = |(lo, hi): (i64, i64)| [(lo + hi) / 2, lo, hi];
        for x in picks(boxes[0]) {
            for y in picks(boxes[1]) {
                for z in picks(boxes[2]) {
                    let fits = |w: i64| i32::try_from(w).ok();
                    let (Some(x), Some(y), Some(z)) = (fits(x), fits(y), fits(z)) else {
                        continue;
                    };
                    let s = Xyz::new(x, y, z);
                    let len = length3(x, y, z);
                    if len < step || len == 0 || i64::from(fixed::div(step, len)) != f {
                        continue;
                    }
                    let fr = fixed::div(step, len);
                    let at = |p: i32, d: i32| fixed::mul(fr, d).wrapping_add(p);
                    if Xyz::new(at(cur.x, s.x), at(cur.y, s.y), at(cur.z, s.z)) == next {
                        return Some(s);
                    }
                }
            }
        }
    }
    None
}

/// The record tool's input that would have recorded `a`'s route from `from` (a node
/// and the frames since the actor reached it) to `to` (a node, and where the next
/// press is, or `None` to the end) in one press: a motion per node, and resting
/// motions for the frames it stood at a node (the `dnfrm` of the event that ends the
/// stand). `None` if no motion reproduces a node.
fn drags_for(
    a: &ActorFile,
    (from, dnfrm): (usize, i32),
    (to, to_dnfrm): (usize, Option<i32>),
) -> Option<(Vec<Drag>, bool)> {
    let n = a.route.len();
    let rtel = |i: usize, dnfrm: i32| Rtel {
        irpt: i as i32,
        offset: 0,
        dnfrm,
    };
    let freeze_at = |r: Rtel| {
        a.events.iter().find_map(|e| match e.kind {
            ActorEventKind::Freeze(f) if e.rtel == r => Some(f),
            _ => None,
        })
    };
    // Frames stood at node i: the dnfrm of the Step that ends the stand (StepNil when
    // the walk goes on; the final Step 0 or Freeze at the last node).
    let stand = |i: usize| {
        a.events
            .iter()
            .filter(|e| e.rtel.irpt == i as i32 && e.rtel.offset == 0)
            .filter(|e| match e.kind {
                ActorEventKind::Step(d) => d == DWR_NIL || i + 1 == n,
                ActorEventKind::Freeze(_) => i + 1 == n,
                _ => false,
            })
            .map(|e| e.rtel.dnfrm)
            .max()
            .unwrap_or(0)
    };
    let mut drags = Vec::new();
    let mut raw = Xyz::default();
    let (mut t, mut t_ins) = (0u32, 0u32);
    let mut frz = freeze_at(rtel(from, dnfrm)).unwrap_or(false);
    let press_freeze = frz;
    for i in from..=to {
        let first = if i == from { dnfrm } else { 0 };
        let stood = match to_dnfrm {
            Some(d) if i == to => d,
            _ => stand(i),
        };
        {
            let rest = Xyz::new(
                raw_for_smoothed(raw.x, 0),
                raw_for_smoothed(raw.y, 0),
                raw_for_smoothed(raw.z, 0),
            );
            for k in first..stood {
                t = if k == first {
                    (t + FRAME_MS).max(t_ins + RECORD_HOLD_MS)
                } else {
                    t + FRAME_MS
                };
                frz = freeze_at(rtel(i, k)).unwrap_or(frz);
                drags.push(Drag {
                    time: t,
                    delta: rest,
                    freeze: frz,
                    cycle: false,
                });
            }
        }
        if i == to {
            break;
        }
        let step = a.route[i].dwr;
        let Some(s) = smoothed_motion(a.route[i].xyz, a.route[i + 1].xyz, step) else {
            if std::env::var_os("MM_VERBOSE").is_some() {
                let v = sub(a.route[i + 1].xyz, a.route[i].xyz);
                eprintln!(
                    "   node {i}/{n}: {:?} -> {:?} dwr {step} len {}",
                    a.route[i].xyz,
                    a.route[i + 1].xyz,
                    length3(v.x, v.y, v.z)
                );
            }
            return None;
        };
        let d = Xyz::new(
            raw_for_smoothed(raw.x, s.x),
            raw_for_smoothed(raw.y, s.y),
            raw_for_smoothed(raw.z, s.z),
        );
        t += FRAME_MS;
        if drags.is_empty() && length3(d.x, d.y, d.z) < RECORD_START_DISTANCE {
            t = t.max(RECORD_HOLD_MS);
        }
        frz = freeze_at(rtel(i, stand(i).max(first))).unwrap_or(frz);
        drags.push(Drag {
            time: t,
            delta: d,
            freeze: frz,
            cycle: false,
        });
        raw = d;
        t_ins = t;
    }
    Some((drags, press_freeze))
}

/// A press of the record tool.
#[derive(Debug, Clone, Copy)]
struct Press {
    node: usize,
    dnfrm: i32,
    frame: i32,
    /// The index of the press's `Actn` (`usize::MAX` if none).
    actn: usize,
    /// It re-recorded over an existing path.
    rerecord: bool,
}

/// Where the user pressed the record tool: the first frame, and every node where an
/// `Actn` of the press's `FSetAction` is (the path goes on from there, or the press
/// at the end recorded nothing). The press
/// re-recorded over an existing path when its `Actn` comes before the location's
/// `Freeze` (`_PrepActnFill` removed the `Freeze` of a location in the middle of a
/// path and `FSetActionCore` added a new one); otherwise it went on from the end.
fn presses(a: &ActorFile) -> Vec<Press> {
    let mut out = Vec::new();
    let mut at_rtel = |r: Rtel, first: bool| {
        let at: Vec<(usize, &mm_movie::file::ActorEvent)> = a
            .events
            .iter()
            .enumerate()
            .filter(|(_, e)| e.rtel == r)
            .collect();
        let actn = at
            .iter()
            .find(|(_, e)| matches!(e.kind, ActorEventKind::Action { .. }));
        let frz = at
            .iter()
            .find(|(_, e)| matches!(e.kind, ActorEventKind::Freeze(_)));
        if !first && actn.is_none() {
            return;
        }
        out.push(Press {
            node: r.irpt as usize,
            dnfrm: r.dnfrm,
            frame: at.first().map(|(_, e)| e.frame).unwrap_or(a.first_frame),
            actn: actn.map(|(i, _)| *i).unwrap_or(usize::MAX),
            rerecord: matches!((actn, frz), (Some((ia, _)), Some((iz, _))) if ia < iz),
        });
    };
    at_rtel(Rtel::default(), true);
    let mut seen = vec![Rtel::default()];
    for e in &a.events {
        if matches!(e.kind, ActorEventKind::Action { .. })
            && e.rtel.offset == 0
            && !seen.contains(&e.rtel)
        {
            seen.push(e.rtel);
            at_rtel(e.rtel, false);
        }
    }
    out
}

/// Nodes from the origin to `target` (not included), on the floor, `n` segments whose
/// lengths are `len(k)`: the last three straight along `yaw` into the target (so the
/// path's orientation there is `yaw`), the others zigzag there from the origin, the
/// last two of them as the sides of a triangle.
fn prefix_nodes(target: Xyz, n: usize, len: &dyn Fn(usize) -> i32, yaw: f64) -> Option<Vec<Xyz>> {
    if target.y != 0 || n < 5 {
        return None;
    }
    let f = |v: i32| f64::from(v);
    let a = yaw / 65536.0 * std::f64::consts::TAU;
    let dir = (a.sin(), a.cos());
    let t = (f(target.x), f(target.z));
    let mut tail = Vec::new();
    let mut q = t;
    for k in (n - 3..n).rev() {
        q = (q.0 - dir.0 * f(len(k)), q.1 - dir.1 * f(len(k)));
        tail.push(q);
    }
    tail.reverse();
    let goal = tail[0];
    let m = n - 3;
    let dist = |p: (f64, f64), q: (f64, f64)| ((p.0 - q.0).powi(2) + (p.1 - q.1).powi(2)).sqrt();
    // The point `r1` from `p` and `r2` from `c` (on the `side` of p→c).
    let meet = |p: (f64, f64), c: (f64, f64), r1: f64, r2: f64, side: f64| {
        let d = dist(p, c);
        if d < 1e-6 {
            return Some((p.0 + r1, p.1));
        }
        if d > r1 + r2 + 1.0 || d < (r1 - r2).abs() - 1.0 {
            return None;
        }
        let a = (r1 * r1 - r2 * r2 + d * d) / (2.0 * d);
        let h = (r1 * r1 - a * a).max(0.0).sqrt();
        let u = ((c.0 - p.0) / d, (c.1 - p.1) / d);
        Some((
            p.0 + u.0 * a - u.1 * h * side,
            p.1 + u.1 * a + u.0 * h * side,
        ))
    };
    let mut out = Vec::new();
    let mut p = (0.0, 0.0);
    for k in 0..m.saturating_sub(2) {
        let rest: f64 = (k + 1..m).map(|j| f(len(j))).sum();
        let lk = f(len(k));
        let d = dist(p, goal);
        let last2 = (f(len(m - 2)) - f(len(m - 1))).abs();
        let want = d.min(0.8 * rest).max(last2 + 0.2 * lk);
        let want = want.clamp((d - lk).abs(), d + lk);
        let side = if k % 2 == 0 { 1.0 } else { -1.0 };
        p = meet(p, goal, lk, want, side)?;
        out.push(p);
    }
    let apex = meet(p, goal, f(len(m - 2)), f(len(m - 1)), 1.0)?;
    out.push(apex);
    out.extend(tail);
    let round = |(x, z): (f64, f64)| Xyz::new(x.round() as i32, 0, z.round() as i32);
    Some(out.into_iter().map(round).collect())
}

/// An actor whose path was cut back (`DeleteBackCore`: its first node is not at the
/// origin) as it may have been before: walked from the origin to that node, a node a
/// frame with the steps of the cels on the way (at size 1), from the frame the action
/// started at cel 0 (the cel `DeleteBackCore` stored counts the frames since); the
/// events merged at the cut back at the start, the others on the same nodes.
fn uncut(a: &ActorFile, body: &Body, adj: f64) -> Option<ActorFile> {
    let (anid, cel) = a.events.iter().find_map(|e| match e.kind {
        ActorEventKind::Action { anid, cel } if e.rtel == Rtel::default() => Some((anid, cel)),
        _ => None,
    })?;
    let yaw = match a.events.first()?.kind {
        ActorEventKind::Add { rotation, .. } => rotation[1],
        _ => return None,
    };
    let cels = &body.template.actions.get(usize::try_from(anid).ok()?)?.cels;
    let ccel = cels.len() as i32;
    if ccel == 0 {
        return None;
    }
    let dist = |c: i32| cels[c.rem_euclid(ccel) as usize].distance;
    // Recorded at size 1: the cut node's step is its cel's.
    if dist(cel) != a.route[0].dwr {
        return None;
    }
    let n = usize::try_from(cel).ok()?;
    // A little shorter than the steps: BrsDiv(step, step) is just under one, so the
    // recorded nodes fall short of a whole step.
    let pre = prefix_nodes(
        a.route[0].xyz,
        n,
        &|k| dist(k as i32) - 2,
        f64::from(yaw) + adj,
    )?;
    let mut b = a.clone();
    let n = n as i32;
    b.first_frame = a.first_frame - n;
    b.route = std::iter::once(Xyz::default())
        .chain(pre)
        .enumerate()
        .map(|(k, xyz)| mm_movie::file::RoutePoint {
            xyz,
            dwr: dist(k as i32),
        })
        .chain(a.route.iter().copied())
        .collect();
    for e in &mut b.events {
        if e.frame == a.first_frame && e.rtel == Rtel::default() {
            e.frame = b.first_frame;
            if let ActorEventKind::Action { cel, .. } = &mut e.kind {
                *cel = 0;
            }
        } else {
            e.rtel.irpt += n;
        }
    }
    Some(b)
}

fn ggae(a: &ActorFile, layout: &Layout) -> Vec<u8> {
    encode::actor_events(&a.events, Format::RETAIL, layout).unwrap()
}

fn route(a: &ActorFile) -> Vec<u8> {
    encode::route(&a.route, Format::RETAIL).unwrap()
}

/// Run the operation an event records (one the recording doesn't make). Returns
/// false for the kinds not ported yet (rotations made with the mouse, sounds, tweaks).
fn replay_op(
    ap: &mut ActorPlay,
    kind: &ActorEventKind,
    sink: &mut dyn ActorSink,
) -> Result<bool, String> {
    match kind {
        ActorEventKind::Action { anid, cel } => ap.set_action(*anid, *cel, false, &NoSounds, sink),
        ActorEventKind::Costume {
            set,
            cmid,
            custom,
            tag,
        } => ap.set_costume(*set, *tag, *cmid, *custom, sink),
        ActorEventKind::Size(v) => ap.scale(*v, sink),
        ActorEventKind::Pull(p) => ap.pull(p.x, p.y, p.z, sink),
        ActorEventKind::Move(d) => ap
            .move_route(*d, MoveScope::FromHere, false, sink)
            .map(|_| ()),
        ActorEventKind::Remove => ap.remove_from_stage(sink),
        _ => return Ok(false),
    }
    .map(|_| true)
    .map_err(|e| e.to_string())
}

/// Place a new actor where `a` was placed, record its path (pressing where
/// [`presses`] says) and run the operations its other events record, in the order of
/// their frames and event indices. Without `late`, every operation of the first frame
/// goes before the first recording; with `browser`, a later press was preceded by
/// choosing its action in the browser (`FSetAction` twice).
#[allow(clippy::too_many_arguments)]
fn rebuild(
    sounds: &dyn EditLookup,
    body: &Arc<Body>,
    a: &ActorFile,
    offset: Xyz,
    rotation: [u16; 3],
    late: bool,
    browser: bool,
    chop_at: Option<i32>,
) -> Result<(Vec<u8>, ActorFile, bool), String> {
    let mut sink = Quiet;
    let mut ap = ActorPlay::new_actor(body.clone(), 0, a.arid);
    ap.goto_frame(a.first_frame, &mut sink);
    let mut point = offset;
    if body.is_text() {
        point.y -= 10 << 16;
    }
    let place = Placement {
        point,
        yaw: rotation[1],
        camera: [0; 12],
        hither: 0,
        yon: 0,
        exact: true,
    };
    ap.add_on_stage(&place, &NoSounds, &mut sink)
        .map_err(|e| e.to_string())?;
    let presses = presses(a);
    // The operations: what the recordings don't make.
    let mut complete = true;
    let mut ops: Vec<usize> = Vec::new();
    for (i, e) in a.events.iter().enumerate().skip(1) {
        match e.kind {
            ActorEventKind::Freeze(_) | ActorEventKind::Step(_) => continue,
            // FAddAevFromLater's Actn 0/0.
            ActorEventKind::Action { anid: 0, cel: 0 } if i == 1 => continue,
            ActorEventKind::Action { .. } if e.frame != a.first_frame => continue,
            ActorEventKind::Action { .. }
                if presses.iter().any(|p| p.actn == i) && i != presses[0].actn =>
            {
                continue;
            }
            ActorEventKind::Sound(_)
            | ActorEventKind::RotateForward(_)
            | ActorEventKind::RotateHold(_)
            | ActorEventKind::Tweak(_) => {
                complete = false;
                continue;
            }
            _ => ops.push(i),
        }
    }
    let mut ops = ops.into_iter().peekable();
    let last = a.route.len() - 1;
    for (j, p) in presses.iter().enumerate() {
        // The operations before this press.
        while let Some(&i) = ops.peek() {
            let e = &a.events[i];
            let before = if j == 0 && !late {
                e.frame == a.first_frame
            } else {
                (e.frame, i) < (p.frame, p.actn)
            };
            if !before {
                break;
            }
            ops.next();
            ap.goto_frame(e.frame, &mut sink);
            replay_op(&mut ap, &e.kind, &mut sink)?;
        }
        let to = match presses.get(j + 1) {
            Some(q) if !q.rerecord => (q.node, Some(q.dnfrm)),
            _ => (last, None),
        };
        if p.rerecord && j == 0 {
            // A path was recorded before: record one (it is replaced).
            let (drags, frz) = drags_for(a, (0, 0), (last, None)).ok_or("no input")?;
            path::record(
                &mut ap,
                sounds,
                &PathInput::Drags(drags),
                frz,
                false,
                &mut sink,
            )
            .map_err(|e| e.to_string())?;
        }
        if !p.rerecord && ap.frame() > p.frame {
            return Err(format!(
                "press at frame {}, the actor is at {}",
                p.frame,
                ap.frame()
            ));
        }
        ap.goto_frame(p.frame, &mut sink);
        if browser
            && j > 0
            && let Some(ActorEventKind::Action { anid, cel }) =
                a.events.get(p.actn).map(|e| e.kind.clone())
        {
            ap.set_action(anid, cel, false, &NoSounds, &mut sink)
                .map_err(|e| e.to_string())?;
        }
        let (drags, frz) = drags_for(a, (p.node, p.dnfrm), to).ok_or("no input")?;
        path::record(
            &mut ap,
            sounds,
            &PathInput::Drags(drags),
            frz,
            false,
            &mut sink,
        )
        .map_err(|e| e.to_string())?;
    }
    for i in ops {
        let e = &a.events[i];
        ap.goto_frame(e.frame, &mut sink);
        replay_op(&mut ap, &e.kind, &mut sink)?;
    }
    if let Some(f) = chop_at {
        // The scene was chopped back there (SCEN::FChopBackCore → DeleteBackCore).
        ap.goto_frame(f, &mut sink);
        ap.chop_back(&mut sink).map_err(|e| e.to_string())?;
    }
    let (ours, order) = ap.to_file(&mut sink);
    let layout = if order.windows(2).all(|w| w[0] < w[1]) {
        Layout::Index
    } else {
        Layout::Order(order)
    };
    Ok((ggae(&ours, &layout), ours, complete))
}

/// Rebuild the samples' recorded actors (one subroute of several nodes, placed facing
/// a camera) by recording: the route and event list must come out byte for byte.
#[test]
fn recorded_actors_rebuild_byte_for_byte() {
    let (Some(samples), Some(lib)) = (common::samples(), library()) else {
        return;
    };
    let env = ActorEnv::new(&lib).unwrap();
    let (mut same_path, mut same, mut total, mut derived, mut expressible) = (0, 0, 0, 0, 0);
    let (mut single, mut single_same) = (0, 0);
    let (mut cut_back, mut cut_same, mut cut_path) = (0, 0, 0);
    for (name, bytes) in &samples {
        let mut doc = MovieDoc::open(bytes.clone()).unwrap();
        for si in 0..doc.scene_count() {
            let Ok(s) = doc.open_scene(si) else { continue };
            let s = s.clone();
            for ad in &s.actors {
                let a = &ad.actor;
                let adds = a
                    .events
                    .iter()
                    .filter(|e| matches!(e.kind, ActorEventKind::Add { .. }))
                    .count();
                // A single point that was recorded: the recording unfroze it (Freeze 0
                // in the first frame) and stood there (the end is frames later).
                let stood = a.route.len() == 1
                    && a.events.iter().any(|e| {
                        e.frame == a.first_frame && matches!(e.kind, ActorEventKind::Freeze(false))
                    })
                    && a.events.iter().any(|e| {
                        e.rtel.dnfrm > 0 && matches!(e.kind, ActorEventKind::Freeze(true))
                    });
                if adds != 1 || (a.route.len() < 2 && !stood) {
                    continue;
                }
                single += usize::from(stood);
                let Some(ActorEventKind::Add { offset, rotation }) =
                    a.events.first().map(|e| e.kind.clone())
                else {
                    continue;
                };
                let Ok(body) = env.body(&doc, &a.template) else {
                    continue;
                };
                total += 1;
                // Cut back (its first node away from the origin): rebuilt from how it
                // may have been, then chopped back where it starts.
                let cut = a.route[0].xyz != Xyz::default();
                cut_back += usize::from(cut);
                // The orientation the cut left is the path's there, from the nodes cut
                // away: their direction is tried a little either way of it.
                let sources: Vec<ActorFile> = if cut {
                    [0.0, 0.5, -0.5, 1.0, -1.0, 1.5, -1.5, 2.0, -2.0]
                        .iter()
                        .filter_map(|&adj| uncut(a, &body, adj))
                        .collect()
                } else {
                    vec![a.clone()]
                };
                if sources.is_empty() {
                    eprintln!("{name} scene {si} arid {}: no uncut path", a.arid);
                    continue;
                }
                let chop_at = cut.then_some(a.first_frame);
                let a_orig = a;
                let sources: Vec<&ActorFile> = sources
                    .iter()
                    .filter(|s| drags_for(s, (0, 0), (s.route.len() - 1, None)).is_some())
                    .collect();
                if sources.is_empty() {
                    eprintln!(
                        "{name} scene {si} arid {}: no input reproduces the nodes",
                        a.arid
                    );
                    continue;
                }
                derived += 1;
                let want = ggae(a, &ad.event_layout);
                let mut result = Err(String::new());
                let mut best = 0;
                'tries: for src in &sources {
                    for (late, browser) in
                        [(false, false), (true, false), (false, true), (true, true)]
                    {
                        let r = rebuild(
                            &env.sounds(&doc),
                            &body,
                            src,
                            offset,
                            rotation,
                            late,
                            browser,
                            chop_at,
                        );
                        let score = match &r {
                            Ok(r) if r.0 == want => 3,
                            Ok(r) if route(&r.1) == route(a) => 2,
                            Ok(r)
                                if r.1.events.first().map(|e| &e.kind)
                                    == a.events.first().map(|e| &e.kind) =>
                            {
                                1
                            }
                            _ => 0,
                        };
                        if score > best || result.is_err() {
                            best = score.max(best);
                            result = r;
                        }
                        if score == 3 {
                            break 'tries;
                        }
                    }
                }
                let (got, ours, complete) = match result {
                    Ok(r) => r,
                    Err(e) => {
                        eprintln!("{name} scene {si} arid {}: not rebuilt: {e}", a.arid);
                        continue;
                    }
                };
                let a = a_orig;
                let path_ok = route(&ours) == route(a);
                same_path += usize::from(path_ok);
                cut_path += usize::from(path_ok && cut);
                expressible += usize::from(complete);
                if path_ok && got == want {
                    same += 1;
                    single_same += usize::from(stood);
                    cut_same += usize::from(cut);
                } else {
                    eprintln!(
                        "{name} scene {si} arid {}: path {}{} ({} vs {} nodes)",
                        a.arid,
                        if path_ok { "same" } else { "differs" },
                        if complete {
                            ""
                        } else {
                            ", events not all expressible"
                        },
                        ours.route.len(),
                        a.route.len()
                    );
                    if let Some(k) =
                        (0..a.route.len()).find(|&k| ours.route.get(k) != a.route.get(k))
                    {
                        eprintln!(
                            "   first different node {k}: ours {:?} theirs {:?} (before: {:?})",
                            ours.route.get(k),
                            a.route.get(k),
                            k.checked_sub(1).and_then(|j| a.route.get(j))
                        );
                    }
                    if std::env::var_os("MM_VERBOSE").is_some() {
                        for e in &a.events {
                            eprintln!("   theirs {} {:?} {:?}", e.frame, e.rtel, e.kind);
                        }
                        for e in &ours.events {
                            eprintln!("   ours   {} {:?} {:?}", e.frame, e.rtel, e.kind);
                        }
                    }
                }
            }
        }
    }
    eprintln!(
        "{total} recorded actors: input found for {derived}, path rebuilt for {same_path}, \
         {expressible} with only ported operations, path and events byte for byte for {same} \
         (of them standing on one point: {single_same} of {single}); cut back: {cut_back}, \
         path rebuilt for {cut_path}, byte for byte {cut_same}"
    );
    // Recording reproduces what retail recorded: the paths of most recorded actors, and
    // every event of a good part of those made only with ported tools. The bounds are
    // relative so they hold for any MM_MOVIES_DIR (the 16 CD samples give 21 of 39 and
    // 11 single-point actors; McZee's Cut's test-movies give 5 of 6 and 2).
    assert!(same_path * 2 > derived, "{same_path} of {derived} paths");
    assert!(
        same * 2 >= expressible && (single == 0 || single_same > 0),
        "{same} of {expressible}; {single_same} of {single}"
    );
    assert!(cut_back == 0 || cut_path > 0, "no cut-back path rebuilt");
}

fn doc_bytes(doc: &MovieDoc) -> Vec<u8> {
    doc.to_bytes(&mm_edit::SaveOptions::default()).unwrap()
}

/// Path edits on the samples (re-recording from a frame through two points, moving
/// from a frame, moving a subroute, tweaking): each undoes and redoes to the same
/// bytes, adds no invariant problems, and the movie decodes, reopens unchanged, plays
/// with no new warnings, and undoes back to the original file.
#[test]
fn sample_path_edits_undo_save_and_play() {
    use mm_edit::{Editor, PathCommand, PathOp, PathPoint};
    let (Some(samples), Some(lib)) = (common::samples(), library()) else {
        return;
    };
    let env = ActorEnv::new(&lib).unwrap();
    let mut edited = 0;
    for (name, orig) in &samples {
        let mut ed = Editor::new(MovieDoc::open(orig.clone()).unwrap());
        let mut changed = false;
        for si in 0..ed.doc().scene_count() {
            let Ok(s) = ed.doc_mut().open_scene(si) else {
                continue;
            };
            let s = s.clone();
            let known = ed.doc().validate();
            for ad in s.actors.iter().filter(|a| a.actor.route.len() > 2).take(2) {
                let a = &ad.actor;
                if env.body(ed.doc(), &a.template).is_err() {
                    continue;
                }
                let (f, arid) = (a.first_frame, a.arid);
                let Ok((here, Some(step))) = ed.doc().actor_position(&env, si, f + 2, arid) else {
                    continue;
                };
                let d = |x: i32, z: i32| Xyz::new(x * step, 0, z * step);
                let ops = [
                    (
                        f + 2,
                        PathOp::Record {
                            arid,
                            input: PathInput::Points(vec![
                                PathPoint {
                                    at: here.plus(d(4, 0)),
                                    hold: 1,
                                },
                                PathPoint {
                                    at: here.plus(d(4, 3)),
                                    hold: 0,
                                },
                            ]),
                            freeze: false,
                            ground: true,
                            cycle: false,
                            rejoin: false,
                        },
                    ),
                    (
                        f + 1,
                        PathOp::Move {
                            arid,
                            delta: d(1, 1),
                            scope: MoveScope::FromHere,
                            ground: true,
                            orient: false,
                        },
                    ),
                    (
                        f,
                        PathOp::Move {
                            arid,
                            delta: d(-1, 0),
                            scope: MoveScope::Subroute,
                            ground: true,
                            orient: false,
                        },
                    ),
                    (
                        f + 3,
                        PathOp::Tweak {
                            arid,
                            delta: d(0, 1),
                            ground: true,
                        },
                    ),
                    (
                        f + 1,
                        PathOp::Record {
                            arid,
                            input: PathInput::Points(vec![PathPoint {
                                at: here.plus(d(2, 2)),
                                hold: 0,
                            }]),
                            freeze: false,
                            ground: true,
                            cycle: false,
                            rejoin: true,
                        },
                    ),
                    (
                        f,
                        PathOp::Move {
                            arid,
                            delta: d(1, 0),
                            scope: MoveScope::Subroute,
                            ground: true,
                            orient: true,
                        },
                    ),
                ];
                for (frame, op) in ops {
                    let before = doc_bytes(ed.doc());
                    let what = format!("{name} scene {si} {op:?} at {frame}");
                    match ed.run(&mut PathCommand::new(&env, si, frame, op)) {
                        Ok(_) => {}
                        Err(e) if e.to_string().contains("not on stage") => continue,
                        Err(e) => panic!("{what}: {e}"),
                    }
                    let after = doc_bytes(ed.doc());
                    let problems: Vec<_> = ed
                        .doc()
                        .validate()
                        .into_iter()
                        .filter(|p| !known.contains(p))
                        .collect();
                    assert!(problems.is_empty(), "{what}: {problems:?}");
                    assert!(ed.undo());
                    assert!(doc_bytes(ed.doc()) == before, "{what}: undo");
                    assert!(ed.redo());
                    assert!(doc_bytes(ed.doc()) == after, "{what}: redo");
                    changed = true;
                    edited += 1;
                }
            }
            if changed {
                // Chop the scene back across its actors (DeleteBackCore).
                let s = ed.doc().scene(si).unwrap().clone();
                if s.last_frame > s.first_frame + 2 {
                    let frame = s.first_frame + 2;
                    let before = doc_bytes(ed.doc());
                    let mut cmd =
                        mm_edit::ActorCommand::new(&env, si, frame, mm_edit::ActorOp::ChopBack);
                    match ed.run(&mut cmd) {
                        Ok(_) => {
                            let after = doc_bytes(ed.doc());
                            let problems: Vec<_> = ed
                                .doc()
                                .validate()
                                .into_iter()
                                .filter(|p| !known.contains(p))
                                .collect();
                            assert!(problems.is_empty(), "{name} chop back: {problems:?}");
                            assert!(ed.undo());
                            assert!(doc_bytes(ed.doc()) == before, "{name} chop back: undo");
                            assert!(ed.redo());
                            assert!(doc_bytes(ed.doc()) == after, "{name} chop back: redo");
                            edited += 1;
                        }
                        Err(e) => eprintln!("{name} scene {si}: chop back: {e}"),
                    }
                }
                break; // one scene a movie keeps the test quick
            }
        }
        if !changed {
            continue;
        }
        let saved = doc_bytes(ed.doc());
        let (_, m) = mm_movie::MovieFile::from_bytes(saved.clone()).unwrap();
        assert!(m.warnings.is_empty(), "{name}: {:?}", m.warnings);
        let reopened = MovieDoc::open(saved.clone()).unwrap();
        assert!(doc_bytes(&reopened) == saved, "{name}: reopened");
        let load = |b: &[u8]| Arc::new(mm_movie::Movie::load_bytes(&lib, b.to_vec()).unwrap());
        let (_, w0) = mm_edit::diff::playback_digests(load(orig));
        let (_, w) = mm_edit::diff::playback_digests(load(&saved));
        assert!(w <= w0, "{name}: {w} playback warnings (was {w0})");
        while ed.undo() {}
        assert!(doc_bytes(ed.doc()) == *orig, "{name}: undoing everything");
    }
    eprintln!("{edited} path edits on the samples");
    assert!(edited > 0);
}
