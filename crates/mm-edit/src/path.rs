//! Actor paths (editor milestone M4): recording a walk path, moving a path and tweaking
//! where the actor shows.
//!
//! Recording follows the Studio's record tool (`toolRecordSameAction` in
//! `SRC/ENGINE/MOVIE.CPP`): on the press `ACTR::FSetAction` with the current action and
//! cel (`SetTsInsert` starts the clock); on each drag `FIsRecordValid` decides whether a
//! recording starts (`FBeginRecord` in replace mode, then `DeleteFwdCore(fFalse)`), and
//! once it has, `FRecordMove` gets the mouse motion at most once a frame (`kdtsFrame`);
//! on the release `FEndRecord`. The motion is in world units: the Studio's
//! `MVU::MouseToWorld` (screen axes, 0.2 units a pixel while recording, the camera's
//! mouse matrix, a factor for the actor's distance) is the caller's business. The
//! cursor is reset after every node (`AdjustCursor`), so each motion is measured from
//! where the mouse was when the last node went in.
//!
//! Three ways to give the input ([`PathInput`]):
//! * [`PathInput::Drags`]: the motions exactly as `FRecordMove` receives them;
//! * [`PathInput::Mouse`]: timed mouse positions in the world, turned into motions as
//!   the Studio's relative cursor does;
//! * [`PathInput::Points`]: clicked points; a synthetic mouse moves each frame from the
//!   actor's last node towards the next point, so nodes are spaced by the step (the
//!   template's cel distance times the size) and smoothed as retail smooths them, and it
//!   can rest at a point (the actor then stands, as when the mouse rests in retail).

use mm_core::{Error, Result};
use mm_movie::file::Xyz;
use mm_movie::fixed::Brs;
use mm_movie::play::actor::{
    ActorPlay, ActorSink, EditLookup, MoveScope, RECORD_HOLD_MS, RecordStep,
};

use crate::actor::{ActorEnv, EditSink, no_actor, play_at, store};
use crate::doc::MovieDoc;
use crate::history::{Command, Cursor, Edit, Effect};

/// `kdtsFrame` (`MOVIE.CPP`): the record tool passes the mouse on at most once in this
/// many ms (`kdtsSecond / kfps`).
pub const FRAME_MS: u32 = 1000 / 6;

/// The most frames one recording may add (a guard against endless input).
pub const MAX_RECORD_FRAMES: i32 = 100_000;

/// How far from the origin (in world units, 16.16) a path may go: positions, clicked
/// points and mouse positions stay within ±4096 units on each axis, motions within
/// twice that. 3D Movie Maker's sets are a few tens of units across; the bound keeps
/// the 16.16 arithmetic of recording (differences, `BrVector3Length` of a motion,
/// positions plus motions) from wrapping, which a full ±32767 range would not.
pub const WORLD_MAX: i32 = 4096 << 16;

/// One mouse motion as `FRecordMove` receives it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Drag {
    /// ms since the press.
    pub time: u32,
    /// World motion since the cursor was last reset (the press, or the last node).
    pub delta: Xyz,
    /// Shift held (`fmafFreeze`): the cel stays.
    pub freeze: bool,
    /// Ctrl held: while it has been held since the press, the actor cycles through
    /// its cels instead of recording (`_fCyclingCels`, a cel every `kdtsCycleCels`).
    pub cycle: bool,
}

/// A mouse position in the world.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MouseSample {
    /// ms since the press.
    pub time: u32,
    pub point: Xyz,
    pub freeze: bool,
    /// Ctrl held (see [`Drag::cycle`]).
    pub cycle: bool,
}

/// `kdtsCycleCels`: how often (ms) a held Ctrl steps the cel (`kdtsFrame * 3`).
pub const CYCLE_MS: u32 = 3 * FRAME_MS;

/// A clicked point of [`PathInput::Points`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PathPoint {
    /// World position (16.16).
    pub at: Xyz,
    /// Frames the actor stands at the point before going on.
    pub hold: u32,
}

/// The input of a recording.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PathInput {
    /// The motions `FRecordMove` gets.
    Drags(Vec<Drag>),
    /// Mouse positions; the first is where the press happened (its time is the press).
    Mouse(Vec<MouseSample>),
    /// Clicked points, walked one step a frame.
    Points(Vec<PathPoint>),
}

/// What a path operation does. Actors are named by arid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PathOp {
    /// Record the path from this frame on, replacing the rest of the subroute.
    /// `freeze` is Shift at the press (the action's cel stays) and, for
    /// [`PathInput::Points`], during the drag; `ground` keeps the path from going
    /// below the floor (`fmafGround`, retail's "respect ground"). With `rejoin` (the
    /// Studio's Ctrl+Shift press, `FRecordDefault` false) it re-records: the rest of the
    /// subroute stays, and where the recording ends the path joins it again at the
    /// nearest later node (`FEndRecord` with `_fRejoin`). `cycle` is Ctrl at the press:
    /// while Ctrl stays held ([`Drag::cycle`]) the cels cycle instead of recording.
    /// An input that never starts a recording is a motion fill: the press's
    /// `FSetAction` (the action from here on, `_PrepActnFill`) and the end-of-path
    /// freeze put back.
    Record {
        arid: i32,
        input: PathInput,
        freeze: bool,
        ground: bool,
        rejoin: bool,
        cycle: bool,
    },
    /// `ACTR::FMoveRoute` (the Compose tool) by `delta` (world, 16.16). With `orient`
    /// (`fmafOrient`, the place tool after adding or pasting an actor, at the frame it
    /// entered) the actor turns towards the motion and moves less the more it turns.
    Move {
        arid: i32,
        delta: Xyz,
        scope: MoveScope,
        ground: bool,
        orient: bool,
    },
    /// `ACTR::FTweakRoute` (Compose with Ctrl): show the actor moved by `delta` at
    /// this route location only.
    Tweak { arid: i32, delta: Xyz, ground: bool },
    /// The place tool's drag (`MVU::_PositionActr` after adding or pasting an actor,
    /// at the frame it entered): each mouse motion is an `FMoveRoute` with
    /// `fmafOrient` (and `fmafEntireScene` or `fmafEntireSubrte` as `scope` says), so the
    /// actor turns towards where it is dragged as it goes.
    Place {
        arid: i32,
        moves: Vec<Xyz>,
        scope: MoveScope,
        ground: bool,
    },
}

impl PathOp {
    /// The menu label.
    pub fn label(&self) -> &'static str {
        match self {
            PathOp::Record { rejoin: true, .. } => "Re-record Path",
            PathOp::Record { .. } => "Record Path",
            PathOp::Move { .. } => "Move Path",
            PathOp::Tweak { .. } => "Tweak Path",
            PathOp::Place { .. } => "Place Actor",
        }
    }

    /// The actor it changes.
    pub fn arid(&self) -> i32 {
        match self {
            PathOp::Record { arid, .. }
            | PathOp::Move { arid, .. }
            | PathOp::Tweak { arid, .. }
            | PathOp::Place { arid, .. } => *arid,
        }
    }
}

fn sub(a: Xyz, b: Xyz) -> Xyz {
    Xyz::new(
        a.x.wrapping_sub(b.x),
        a.y.wrapping_sub(b.y),
        a.z.wrapping_sub(b.z),
    )
}

fn length(v: Xyz) -> Brs {
    mm_movie::fixed::length3(v.x, v.y, v.z)
}

/// `FRecordMove`'s smoothing of a raw motion `d` after the raw motion `prev` of the
/// last node.
fn smoothed(prev: Xyz, d: Xyz) -> Xyz {
    let s = |r: Brs, v: Brs| r.wrapping_add(v.wrapping_mul(2)) / 3;
    Xyz::new(s(prev.x, d.x), s(prev.y, d.y), s(prev.z, d.z))
}

/// A raw motion whose smoothing after `prev` is `s` (each component: `(prev + 2d) / 3`
/// truncated toward zero equals `s`).
pub fn raw_for_smoothed(prev: Brs, s: Brs) -> Brs {
    let d0 = (i64::from(s) * 3 - i64::from(prev)) / 2;
    for e in [0i64, 1, -1, 2, -2] {
        let d = (d0 + e).clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
        if prev.wrapping_add(d.wrapping_mul(2)) / 3 == s {
            return d;
        }
    }
    d0 as i32
}

/// Gives the drags one at a time, looking at the actor as it goes.
enum Driver<'a> {
    Drags(std::slice::Iter<'a, Drag>),
    Mouse {
        samples: std::slice::Iter<'a, MouseSample>,
        anchor: Xyz,
        /// The time of the press: sample times are measured from it.
        press: u32,
    },
    Points {
        points: &'a [PathPoint],
        next: usize,
        /// Frames still to stand at the point reached.
        hold: u32,
        time: u32,
        /// The raw motion of the last node (what `FRecordMove` smooths with).
        raw: Xyz,
        freeze: bool,
    },
}

impl Driver<'_> {
    fn next(&mut self, ap: &ActorPlay) -> Option<Drag> {
        match self {
            Driver::Drags(it) => it.next().copied(),
            Driver::Mouse {
                samples,
                anchor,
                press,
            } => samples.next().map(|m| Drag {
                time: m.time.saturating_sub(*press),
                delta: sub(m.point, *anchor),
                freeze: m.freeze,
                cycle: m.cycle,
            }),
            Driver::Points {
                points,
                next,
                hold,
                time,
                raw,
                freeze,
            } => {
                *time = time.wrapping_add(FRAME_MS);
                let step = ap.record_step().unwrap_or(0).max(1);
                loop {
                    if *hold > 0 {
                        // Rest: a motion whose smoothing is nothing.
                        let d = Xyz::new(
                            raw_for_smoothed(raw.x, 0),
                            raw_for_smoothed(raw.y, 0),
                            raw_for_smoothed(raw.z, 0),
                        );
                        return Some(Drag {
                            time: *time,
                            delta: d,
                            freeze: *freeze,
                            cycle: false,
                        });
                    }
                    let target = points.get(*next)?;
                    let v = sub(target.at, ap.node_position());
                    if length(v) < step {
                        // Reached (within a step): rest there, then the next point.
                        *next += 1;
                        *hold = target.hold;
                        continue;
                    }
                    // The mouse moved from the node to the target; if retail's smoothing
                    // would make that less than a step (a sharp turn), it moved so that
                    // the smoothed motion points at the target.
                    let mut d = v;
                    if length(smoothed(*raw, d)) < step {
                        d = Xyz::new(
                            raw_for_smoothed(raw.x, v.x),
                            raw_for_smoothed(raw.y, v.y),
                            raw_for_smoothed(raw.z, v.z),
                        );
                    }
                    return Some(Drag {
                        time: *time,
                        delta: d,
                        freeze: *freeze,
                        cycle: false,
                    });
                }
            }
        }
    }

    /// What `FRecordMove` did with the last drag.
    fn feedback(&mut self, drag: &Drag, step: RecordStep) {
        match self {
            Driver::Drags(_) => {}
            Driver::Mouse { anchor, .. } => {
                if step.route {
                    // AdjustCursor: the motion is measured from here on.
                    *anchor = anchor.plus(drag.delta);
                }
            }
            Driver::Points { hold, raw, .. } => {
                if step.route {
                    *raw = drag.delta;
                } else if step.frame && *hold > 0 {
                    *hold -= 1;
                }
            }
        }
    }
}

fn within(v: Xyz, max: i32) -> bool {
    [v.x, v.y, v.z].iter().all(|c| (-max..=max).contains(c))
}

fn off_world(what: &str) -> Error {
    Error::invalid(format!(
        "{what} is too far away: paths stay within ±{} world units",
        WORLD_MAX >> 16
    ))
}

/// Check a recording's input: positions within [`WORLD_MAX`], motions within twice
/// that, and the mouse's times never going back.
fn check_input(input: &PathInput) -> Result<()> {
    let times = |t: &mut dyn Iterator<Item = u32>| {
        let mut last = 0u32;
        for (i, t) in t.enumerate() {
            if i > 0 && t < last {
                return Err(Error::invalid(format!(
                    "mouse sample {i} goes back in time ({t} ms after {last} ms)"
                )));
            }
            last = t;
        }
        Ok(())
    };
    match input {
        PathInput::Drags(d) => {
            if d.iter().any(|d| !within(d.delta, 2 * WORLD_MAX)) {
                return Err(off_world("a motion"));
            }
            times(&mut d.iter().map(|d| d.time))
        }
        PathInput::Mouse(m) => {
            if m.iter().any(|m| !within(m.point, WORLD_MAX)) {
                return Err(off_world("a mouse position"));
            }
            times(&mut m.iter().map(|m| m.time))
        }
        PathInput::Points(p) => {
            if p.iter().any(|p| !within(p.at, WORLD_MAX)) {
                return Err(off_world("a point"));
            }
            Ok(())
        }
    }
}

/// `a + b` within [`WORLD_MAX`] (in i64, so it can't wrap on the way).
fn moved_within(a: Xyz, b: Xyz) -> bool {
    [(a.x, b.x), (a.y, b.y), (a.z, b.z)]
        .iter()
        .all(|&(p, d)| (i64::from(p) + i64::from(d)).abs() <= i64::from(WORLD_MAX))
}

/// How the record tool was pressed: Shift (`freeze`), Ctrl (`cycle`), both
/// (re-recording, `rejoin`), and "respect ground".
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RecordPress {
    pub freeze: bool,
    pub ground: bool,
    pub rejoin: bool,
    pub cycle: bool,
}

/// Record a path on `ap` (at its frame) as the record tool does. Returns the frame the
/// recording ended at. The input is checked first ([`WORLD_MAX`]; mouse and drag times
/// must not go back), and the recording is refused if the path leaves the world.
pub fn record(
    ap: &mut ActorPlay,
    sounds: &dyn EditLookup,
    input: &PathInput,
    freeze: bool,
    ground: bool,
    sink: &mut dyn ActorSink,
) -> Result<i32> {
    let press = RecordPress {
        freeze,
        ground,
        ..RecordPress::default()
    };
    record_with(ap, sounds, input, press, sink)
}

/// [`record`] with all of the press's modifiers (`MVU::_MouseDown`, `_MouseDrag`,
/// `_MouseUp` for `toolRecordSameAction`).
pub fn record_with(
    ap: &mut ActorPlay,
    sounds: &dyn EditLookup,
    input: &PathInput,
    press: RecordPress,
    sink: &mut dyn ActorSink,
) -> Result<i32> {
    let RecordPress {
        freeze,
        ground,
        rejoin,
        cycle,
    } = press;
    // Ctrl+Shift with the default (record) mode re-records, unfrozen, not cycling.
    let (freeze, mut cycling) = if rejoin {
        (false, false)
    } else {
        (freeze, cycle)
    };
    let replace = !rejoin;
    check_input(input)?;
    if !within(ap.node_position(), WORLD_MAX) {
        return Err(off_world("the actor"));
    }
    let start = ap.frame();
    // MouseDown: FSetAction with the current action and cel; the clock starts.
    let (anid, cel) = (ap.anid_cur, ap.celn_cur);
    ap.set_action(anid, cel, freeze, sounds, sink)?;
    ap.set_ts_insert(0);
    let mut ts_last = 0u32;
    let mut driver = match input {
        PathInput::Drags(d) => Driver::Drags(d.iter()),
        PathInput::Mouse(m) => {
            let first = m.first();
            Driver::Mouse {
                samples: m.get(1..).unwrap_or(&[]).iter(),
                anchor: first.map(|s| s.point).unwrap_or_default(),
                press: first.map(|s| s.time).unwrap_or_default(),
            }
        }
        PathInput::Points(p) => Driver::Points {
            points: p,
            next: 0,
            hold: 0,
            time: 0,
            raw: Xyz::default(),
            freeze,
        },
    };
    // The clicked points always get somewhere; this guards the driver that makes up
    // the motions (the other inputs end with their samples, however dense): how long,
    // in its own clock, it went without the actor reaching a new frame.
    let mut idle_since = 0u32;
    let mut recorded = false;
    let mut cycled = 0u32;
    while let Some(drag) = driver.next(ap) {
        // fFrozen: Shift without Ctrl.
        let frozen = drag.freeze && !drag.cycle;
        // Stopped cycling cels.
        if cycling && !drag.cycle {
            cycling = false;
            ts_last = drag.time;
        }
        if !cycling && !ap.is_recording() && ap.is_record_valid(drag.delta, drag.time) {
            ap.begin_record_mode(replace, sink)?;
            if replace {
                ap.delete_rest_of_subroute(sink);
            }
            recorded = true;
        }
        let mut step = RecordStep::default();
        if cycling {
            if drag.time.wrapping_sub(ts_last) >= CYCLE_MS {
                ts_last = drag.time;
                ap.cycle_cel(frozen, sounds, sink)?;
                cycled += 1;
                if cycled > MAX_RECORD_FRAMES as u32 {
                    return Err(Error::invalid("too many cels cycled"));
                }
            }
        } else if ap.is_recording() && drag.time.wrapping_sub(ts_last) >= FRAME_MS {
            ts_last = drag.time;
            step = ap.record_move(drag.delta, frozen, ground, drag.time, sink)?;
        }
        driver.feedback(&drag, step);
        if step.route && !within(ap.node_position(), WORLD_MAX) {
            return Err(off_world("the path"));
        }
        if ap.frame() - start > MAX_RECORD_FRAMES {
            return Err(Error::invalid("the recording is too long"));
        }
        if let Driver::Points { .. } = driver {
            if step.frame {
                idle_since = drag.time;
            } else if drag.time.wrapping_sub(idle_since) > 2 * RECORD_HOLD_MS + 16 * FRAME_MS {
                return Err(Error::invalid("the recording does not advance"));
            }
        }
    }
    if let (PathInput::Points(p), false) = (input, recorded) {
        // Every point is within a step of the actor: the press alone would only redo
        // the action (FSetAction), which nobody asked for.
        return Err(Error::invalid(if p.is_empty() {
            "no points to record".to_string()
        } else {
            format!(
                "nothing to record: the points are within one step ({}) of the actor",
                ap.record_step().unwrap_or(0) as f64 / 65536.0
            )
        }));
    }
    ap.end_record_mode(replace, sink);
    Ok(ap.frame())
}

/// The input of a motion fill with the record tool: a press held `cycles` ×
/// [`CYCLE_MS`] with Ctrl (each step the next cel), or a click (`cycles` 0).
pub fn fill_input(cycles: u32) -> PathInput {
    PathInput::Drags(
        (1..=cycles)
            .map(|k| Drag {
                time: k * CYCLE_MS,
                delta: Xyz::default(),
                freeze: false,
                cycle: true,
            })
            .collect(),
    )
}

impl MovieDoc {
    /// Where actor `arid` of scene `scene` is at `frame` (world, 16.16), and its
    /// recording step there (`_FGetDwrRecord`; `None` if its action doesn't move).
    pub fn actor_position(
        &self,
        env: &ActorEnv<'_>,
        scene: usize,
        frame: i32,
        arid: i32,
    ) -> Result<(Xyz, Option<Brs>)> {
        let Some(s) = self.scene(scene) else {
            // Decode the scene in a copy (opening it is not an edit).
            let mut d = self.clone();
            d.open_scene(scene)?;
            return d.actor_position(env, scene, frame, arid);
        };
        let i = s.actor_index(arid).ok_or_else(|| no_actor(scene, arid))?;
        let mut sink = EditSink::default();
        let ap = play_at(env, self, &s.actors[i], i, frame, &mut sink)?;
        Ok((ap.route_position(), ap.record_step().filter(|&d| d > 0)))
    }

    /// Run a path operation in scene `scene` at `frame`. Returns the frame the actor
    /// is at afterwards (the end of a recording; the scene grows to it).
    pub fn path_op(
        &mut self,
        env: &ActorEnv<'_>,
        scene: usize,
        frame: i32,
        op: &PathOp,
    ) -> Result<i32> {
        let s = self.open_scene(scene)?;
        if frame < s.first_frame || frame > s.last_frame {
            return Err(Error::invalid(format!(
                "frame {frame} is outside the scene ({}..={})",
                s.first_frame, s.last_frame
            )));
        }
        let arid = op.arid();
        let mut sink = EditSink::default();
        let snapshot = &*self;
        let s = snapshot.scene(scene).expect("opened above");
        let i = s.actor_index(arid).ok_or_else(|| no_actor(scene, arid))?;
        let mut ap = play_at(env, snapshot, &s.actors[i], i, frame, &mut sink)?;
        let sounds = env.sounds(snapshot);
        let end = match op {
            PathOp::Record {
                input,
                freeze,
                ground,
                rejoin,
                cycle,
                ..
            } => {
                let press = RecordPress {
                    freeze: *freeze,
                    ground: *ground,
                    rejoin: *rejoin,
                    cycle: *cycle,
                };
                record_with(&mut ap, &sounds, input, press, &mut sink)?
            }
            PathOp::Move {
                delta,
                scope,
                ground,
                orient,
                ..
            } => {
                if !within(*delta, 2 * WORLD_MAX) || !moved_within(ap.route_position(), *delta) {
                    return Err(off_world("the moved path"));
                }
                if !ap.move_route_orient(*delta, *scope, *ground, *orient, &mut sink)? {
                    return Ok(frame);
                }
                frame
            }
            PathOp::Place {
                moves,
                scope,
                ground,
                ..
            } => {
                let mut moved = false;
                for d in moves {
                    if !within(*d, 2 * WORLD_MAX) || !moved_within(ap.route_position(), *d) {
                        return Err(off_world("the placed actor"));
                    }
                    moved |= ap.move_route_orient(*d, *scope, *ground, true, &mut sink)?;
                }
                if !moved {
                    return Ok(frame);
                }
                frame
            }
            PathOp::Tweak { delta, ground, .. } => {
                if !within(*delta, 2 * WORLD_MAX) || !moved_within(ap.route_position(), *delta) {
                    return Err(off_world("the tweaked position"));
                }
                ap.tweak_route(*delta, *ground, &mut sink)?;
                frame
            }
        };
        let s = self.open_scene(scene)?;
        // SCEN::FGotoFrm past the end makes the scene longer.
        s.extend_to(end)?;
        store(&mut ap, &mut s.actors[i], &mut sink);
        s.dirty = true;
        self.ensure_sound_sources(env.library(), &sounds.used())?;
        Ok(end)
    }
}

/// A path operation as an undoable [`Command`], at a scene and frame. The cursor ends
/// where the actor is afterwards (the last recorded frame).
pub struct PathCommand<'e, 'l> {
    pub env: &'e ActorEnv<'l>,
    pub scene: usize,
    pub frame: i32,
    pub op: PathOp,
    /// The frame the last run ended at.
    pub end: Option<i32>,
}

impl<'e, 'l> PathCommand<'e, 'l> {
    pub fn new(env: &'e ActorEnv<'l>, scene: usize, frame: i32, op: PathOp) -> Self {
        PathCommand {
            env,
            scene,
            frame,
            op,
            end: None,
        }
    }
}

impl Command for PathCommand<'_, '_> {
    fn label(&self) -> String {
        self.op.label().to_string()
    }

    fn apply(&mut self, ed: &mut Edit<'_>) -> Result<Effect> {
        let doc = ed.touch_scene(self.scene)?;
        let end = doc.path_op(self.env, self.scene, self.frame, &self.op)?;
        self.end = Some(end);
        *ed.cursor = Cursor {
            scene: Some(self.scene),
            frame: end,
        };
        Ok(Effect::Actor {
            scene: self.scene,
            arid: self.op.arid(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_motion_smooths_to_the_wanted_one() {
        let values = [
            i32::MIN / 4,
            -1_000_000,
            -65536,
            -3,
            -2,
            -1,
            0,
            1,
            2,
            3,
            65535,
            1_234_567,
            i32::MAX / 4,
        ];
        for prev in values {
            for s in values {
                let d = raw_for_smoothed(prev, s);
                assert_eq!(prev.wrapping_add(d.wrapping_mul(2)) / 3, s, "{prev} {s}");
            }
        }
    }
}
