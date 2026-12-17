//! Turning, sizing and stretching the selected actor with the mouse on the stage (retail's
//! `toolRotateX`/`Y`/`Z`, `toolResize` and `toolSquashStretch`: `MVU::_MouseDrag` in
//! `SRC/ENGINE/MOVIE.CPP`), with handles over it that show what a drag will do ([`gizmo`]).
//!
//! * Spin, Tip and Roll: dragging the ring round the axis turns the actor with the pointer's
//!   angle; where the ring is seen nearly edge on, with the pointer's way along it, so that
//!   the point taken hold of stays under the pointer. A drag
//!   that begins on the actor turns it as retail does, right and up one way, left and down
//!   the other. Shift goes by steps of 15°. Ctrl holds the turn until the actor next moves (`aetRotH`),
//!   as in retail, rather than from this frame on (`aetRotF`).
//! * Size: a corner of the frame pulled out or in, or a drag on the actor (right and up is
//!   larger). Shift goes by steps of 10%.
//! * Stretch: the knob over the actor pulled out (tall and thin) or in (squashed), or a drag
//!   on the actor; `FPull(b, 1 / b, b)` as retail's.
//!
//! The actor on the stage follows every move: the operation the drag amounts to so far is
//! run on the actor as it was at the press ([`ActorTrial`]), and the picture's actor is
//! given the root matrix that makes. Nothing is written to the movie until the release,
//! which runs that one operation as one undoable command. A drag belongs to the state of
//! the movie, the frame and the actor it was pressed on: it ends, changing nothing, when
//! one of them is another.

use mm_edit::ActorTrial;
use mm_edit::actor::{FACTOR_RANGE, SIZE_RANGE, STRETCH_RANGE};
use mm_gui::ViewInput;
use mm_gui::rune::canvas_with;
use mm_math::{Mat34, Vec3};
use mm_movie::ActorFrame;
use mm_render::Camera;

pub use crate::gizmo::{Gizmo, Grab, Kind, Pixel, Reach, Ring};
use crate::look;
use crate::tools::Gesture;

use super::*;

/// What a drag belongs to: the movie's generation, the scene, the frame and the actor.
type At = (u64, usize, i32, i32);

/// The selected actor at the cursor, to try operations on.
pub struct Rig {
    at: At,
    trial: ActorTrial,
}

/// How the pointer is followed.
#[derive(Debug, Clone)]
enum Follow {
    /// Its angle round the ring: the last one, and where the ring was taken hold of.
    Round { last: f32, from: f32 },
    /// The point of a ring seen nearly edge on that it took hold of, `x0` pixels along.
    Flat { flat: Flat, x0: f32, from: f32 },
    /// Its way along `way`, `rate` for each stage pixel: radians, or part of the size.
    Along { way: Pixel, rate: f32, from: f32 },
}

/// A drag with a transform tool.
#[derive(Debug, Clone)]
pub struct Drag {
    kind: Kind,
    at: At,
    trial: ActorTrial,
    /// The camera and the actor at the press.
    cam: Camera,
    actor: ActorFrame,
    /// The handles of what it does (`hold`), and the actor's reach along their axes.
    gizmo: Option<Gizmo>,
    reach: Reach,
    grab: Option<Grab>,
    /// Where it was pressed.
    start: Pixel,
    /// Where `follow` measures from, and how much there was by then: the press and 0,
    /// until Ctrl is pressed or let go.
    from: Pixel,
    base: f32,
    follow: Follow,
    /// It went farther than a click's jitter.
    moved: bool,
    /// How much so far: radians turned, or part of the size added.
    raw: f32,
    /// Until it next moves (Ctrl).
    hold: bool,
    amount: Amount,
    /// The picture's state at the press, with the actor as the drag has it.
    pub pose: Option<FrameState>,
    /// Where the pointer is.
    pub pointer: Pixel,
}

/// What a drag comes to.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Amount {
    Nothing,
    /// Whole degrees round an axis.
    Turn(i32),
    /// The size it gets, in percent of the size it came with, and whether it can't go on.
    Size(i32, bool),
    /// The height it gets, likewise.
    Stretch(i32, bool),
}

/// Motion up to this many stage pixels is still a click.
const JITTER: f32 = 2.0;
/// A ring facing the camera less than this (seen from less than about 14° off its plane)
/// is dragged along, not round.
const EDGE_ON: f32 = 0.25;
/// A drag on the actor of this many stage pixels makes it twice as large.
const DOUBLE_PX: f32 = 100.0;

/// `FPull(b, 1 / b, b)`: more than 1 squashes (`MVIE::FSquashStretchActr`).
pub fn squash_op(arid: i32, b: f64) -> ActorOp {
    let x = fixed(b);
    let y = mm_movie::fixed::div(mm_movie::fixed::ONE, x);
    ActorOp::Stretch { arid, x, y, z: x }
}

fn one(v: i32) -> f32 {
    mm_movie::fixed::to_f32(v)
}

/// `state` with actor `arid`'s root matrix `root`: its parts go along.
fn with_root(state: &mut FrameState, arid: i32, root: &Mat34) {
    let Some(a) = state.actors.iter_mut().find(|a| a.arid == arid) else {
        return;
    };
    // (About the actor's own position: far from the world's origin nothing is lost.)
    let about = |m: &Mat34, c: Vec3| m.then(&Mat34::translation(-c));
    let (old, new) = (a.root.translation_part(), root.translation_part());
    let Some(back) = about(&a.root, old).inverse() else {
        return;
    };
    let change = back.then(&about(root, new));
    for p in &mut a.parts {
        p.world = about(&p.world, old).then(&change);
        p.world = p.world.then(&Mat34::translation(new));
    }
    a.root = *root;
}

impl Drag {
    /// The operation the drag comes to now; none if that is nothing.
    fn op(&self) -> Option<ActorOp> {
        let arid = self.at.3;
        match self.amount {
            Amount::Nothing => None,
            Amount::Turn(d) if d % 360 == 0 => None,
            Amount::Turn(d) => {
                let mut by = [0; 3];
                by[self.kind.axis()?] = degrees(d.into());
                Some(self.trial.rotation(arid, by, !self.hold))
            }
            Amount::Size(to, _) => {
                let factor = fixed(f64::from(to) / 100.0 / f64::from(one(self.trial.size())));
                Some(ActorOp::Size { arid, factor })
            }
            Amount::Stretch(to, _) => {
                let now = f64::from(one(self.trial.stretch()[1]));
                Some(squash_op(arid, now / (f64::from(to) / 100.0)))
            }
        }
    }

    /// What `raw` comes to: by whole degrees and percents (15° and 10% with `steps`), kept
    /// to what an actor can be.
    fn measure(&self, steps: bool) -> Amount {
        let step = |v: f32, by: f32| ((v / by).round() * by).round() as i32;
        let percent = if steps { 10.0 } else { 1.0 };
        // From `now` (1 is 100%) by the drag's factor, in what `lo..=hi` allows.
        let scaled = |now: f32, lo: f32, hi: f32| {
            let want = now * (1.0 + self.raw).max(0.01);
            // (Whole percents inside the range, and what it is now is always one of them.)
            let (lo, hi) = ((lo * 100.0).ceil() as i32, (hi * 100.0).floor() as i32);
            let here = (now * 100.0).round() as i32;
            let (lo, hi) = (lo.min(here), hi.max(here));
            let to = step(want * 100.0, percent);
            let kept = to.clamp(lo, hi);
            (kept != here).then_some((kept, to < lo || to > hi))
        };
        if !self.moved {
            return Amount::Nothing;
        }
        match self.kind {
            Kind::Spin | Kind::Tip | Kind::Roll => {
                Amount::Turn(step(self.raw.to_degrees(), if steps { 15.0 } else { 1.0 }))
            }
            Kind::Size => {
                let now = one(self.trial.size());
                let lo = SIZE_RANGE.0.max(now * FACTOR_RANGE.0);
                let hi = SIZE_RANGE.1.min(now * FACTOR_RANGE.1);
                scaled(now, lo, hi).map_or(Amount::Nothing, |(p, end)| Amount::Size(p, end))
            }
            Kind::Stretch => {
                let [x, y, z] = self.trial.stretch().map(one);
                // Until the first of the three directions is as far as it goes.
                let (least, most) = STRETCH_RANGE;
                let lo = (least.max(y * FACTOR_RANGE.0)).max(y * (x.max(z) / most));
                let hi = (most.min(y * FACTOR_RANGE.1)).min(y * (x.min(z) / least));
                scaled(y, lo, hi).map_or(Amount::Nothing, |(p, end)| Amount::Stretch(p, end))
            }
        }
    }

    /// What it does is until the actor next moves (`hold`), or from here on: the handles
    /// of the axes that one turns about, and the pointer followed on from where it is.
    fn set_hold(&mut self, hold: bool) {
        self.hold = hold;
        let turn = self.trial.rotation_axes(!hold);
        let body = self.trial.rotation_axes(false);
        self.reach = Reach::of(&self.actor, &turn);
        let (a, reach) = (&self.actor, Some(&self.reach));
        self.gizmo = Gizmo::new(self.kind, a, &turn, &body, reach, &self.cam);
        self.from = self.pointer;
        self.base = self.raw;
        self.follow = follow_from(self.gizmo.as_ref(), self.grab, self.from, &self.cam);
        // What was turned so far ends at the pointer.
        let (Follow::Round { from, .. } | Follow::Flat { from, .. } | Follow::Along { from, .. }) =
            &mut self.follow;
        if self.grab.is_some() {
            *from -= self.base;
        }
    }

    /// The pointer went to `at`.
    fn follow(&mut self, at: Pixel, mods: mm_gui::Modifiers) {
        let hold = mods.command && self.kind.axis().is_some();
        if hold != self.hold {
            self.set_hold(hold);
        }
        self.pointer = at;
        self.moved |= (at.0 - self.start.0).hypot(at.1 - self.start.1) > JITTER;
        let (dx, dy) = (at.0 - self.from.0, at.1 - self.from.1);
        match &mut self.follow {
            Follow::Round { last, .. } => {
                let ring = self.gizmo.as_ref().and_then(|g| g.ring());
                if let Some(a) = ring.and_then(|r| r.angle_at(&self.cam, at)) {
                    // The short way from the last angle, so that it can go round more
                    // than once. (The steps add up to the angle between the first and the
                    // last; nothing is rounded on the way.)
                    let turn = std::f32::consts::TAU;
                    self.raw += (a - *last + turn * 1.5).rem_euclid(turn) - turn / 2.0;
                    *last = a;
                }
            }
            Follow::Flat { flat, x0, .. } => {
                let x = *x0 + dx * flat.way.0 + dy * flat.way.1;
                self.raw = self.base + flat.angle(x) - flat.angle(*x0);
            }
            Follow::Along { way, rate, .. } => {
                self.raw = self.base + (dx * way.0 + dy * way.1) * *rate;
            }
        }
        self.amount = self.measure(mods.shift);
    }

    /// What has been turned of the ring, for its drawing: from where, and how far.
    fn sweep(&self) -> Option<(f32, f32)> {
        let (Follow::Round { from, .. } | Follow::Flat { from, .. } | Follow::Along { from, .. }) =
            self.follow;
        self.kind.axis()?;
        Some(match self.amount {
            Amount::Turn(d) => (from, (d as f32).to_radians()),
            _ => (from, 0.0),
        })
    }

    /// The amount in words.
    pub fn readout(&self) -> String {
        let name = self.kind.name();
        let only = if self.hold {
            " · until it next moves"
        } else {
            ""
        };
        match self.amount {
            Amount::Nothing => match self.kind {
                Kind::Size => format!("{name} {:.0}%", one(self.trial.size()) * 100.0),
                Kind::Stretch => format!("{name} {:.0}%", one(self.trial.stretch()[1]) * 100.0),
                _ => format!("{name} 0°{only}"),
            },
            Amount::Turn(d) => format!("{name} {d}°{only}"),
            Amount::Size(p, end) => {
                let end = match end {
                    true if p < 100 => " · as small as it goes",
                    true => " · as big as it goes",
                    false => "",
                };
                format!("{name} {p}%{end}")
            }
            Amount::Stretch(p, end) => {
                let end = match end {
                    true if p < 100 => " · as flat as it goes",
                    true => " · as tall as it goes",
                    false => "",
                };
                format!("{name} {p}%{end}")
            }
        }
    }
}

impl Studio {
    /// The transform tool that is out.
    pub(crate) fn transform_kind(&self) -> Option<Kind> {
        match self.tool {
            Tool::Transform(k) => Some(k),
            _ => None,
        }
    }

    /// The transform drag in progress.
    pub(crate) fn transform_drag(&self) -> Option<&Drag> {
        match &self.gesture {
            Gesture::Transform(d) => Some(d),
            _ => None,
        }
    }

    /// The picture's state with the actor as the drag has it.
    pub(crate) fn transform_pose(&self) -> Option<&FrameState> {
        self.transform_drag()?.pose.as_ref()
    }

    /// What a drag begun now would belong to.
    fn transform_at(&self) -> Option<At> {
        let c = self.cursor();
        Some((self.project.generation, c.scene?, c.frame, self.selected?))
    }

    /// Give up a drag whose movie, scene, frame or actor is another one now.
    pub(crate) fn drop_stale_transform(&mut self) {
        let stale = (self.transform_drag())
            .is_some_and(|d| self.playing || self.transform_at() != Some(d.at));
        if stale {
            self.cancel_gesture();
            self.status = "Cancelled: the movie or the frame changed".into();
        }
    }

    /// The selected actor at the cursor, made again when that changed.
    fn refresh_rig(&mut self) {
        let Some(at) = self.transform_at() else {
            self.rig = None;
            return;
        };
        if self.rig.as_ref().is_some_and(|r| r.at == at) {
            return;
        }
        let made = self.env.as_ref().and_then(|env| {
            let (_, scene, frame, arid) = at;
            let trial = (self.project.doc()).actor_trial(env, scene, frame, arid);
            trial.ok().filter(ActorTrial::on_stage)
        });
        self.rig = made.map(|trial| Rig { at, trial });
    }

    /// The turn of the selected actor by `by` about its x, y and z from this frame on,
    /// beginning at what the stage shows ([`ActorTrial::rotation`]).
    pub(crate) fn rotation(&mut self, by: [u16; 3]) -> Option<ActorOp> {
        let arid = self.selected?;
        self.refresh_rig();
        let [x, y, z] = by;
        Some(match &self.rig {
            Some(r) => r.trial.rotation(arid, by, true),
            // (Not on the stage: the operation says so.)
            None => ActorOp::Rotate {
                arid,
                x,
                y,
                z,
                forward: true,
            },
        })
    }

    /// The handles over the selected actor as `state` shows it.
    pub(crate) fn refresh_gizmo(&mut self, cam: &Camera) {
        self.gizmo = None;
        // (While it plays they would only be in the way, and each frame's actor is worked
        // out anew.)
        let Some(kind) = self.transform_kind().filter(|_| !self.playing) else {
            return;
        };
        self.refresh_rig();
        let Some(rig) = &self.rig else { return };
        let drag = self.transform_drag();
        let hold = drag.is_some_and(|d| d.hold);
        let state = match drag.and_then(|d| d.pose.as_ref()) {
            Some(p) => p,
            None => match &self.shown {
                Some(s) => &s.state,
                None => return,
            },
        };
        let Some(a) = state.actors.iter().find(|a| a.arid == rig.at.3) else {
            return;
        };
        self.gizmo = Gizmo::new(
            kind,
            a,
            &rig.trial.rotation_axes(!hold),
            &rig.trial.rotation_axes(false),
            drag.map(|d| &d.reach),
            cam,
        );
    }

    /// How near a handle counts as on it, in stage pixels: 10 points of the window.
    fn slack(&self) -> f32 {
        (10.0 / self.picture.get().2.max(0.1)).clamp(4.0, 20.0)
    }

    /// The pointer moved over the stage (none held), at points `(x, y)` of its box: the
    /// handle under it lights up. Returns whether that is another one.
    pub(crate) fn hover_stage(&mut self, x: f32, y: f32) -> bool {
        let (ox, oy, k) = self.picture.get();
        let hot = match (&self.gizmo, &self.gesture) {
            (Some(g), Gesture::None) if k > 0.0 => {
                g.hit(((x - ox) / k, (y - oy) / k), self.slack())
            }
            _ => None,
        };
        let changed = self.hot != hot;
        self.hot = hot;
        changed
    }

    /// A press with a transform tool.
    pub(crate) fn press_transform(
        &mut self,
        kind: Kind,
        at: Pixel,
        cam: Camera,
        depth: Option<&mm_image::Zbmp>,
        inp: ViewInput,
    ) {
        // (Typing in a text box ends before the drag's state of the movie is noted.)
        self.end_text_edit();
        self.refresh_shown();
        self.refresh_gizmo(&cam);
        let grab = self.gizmo.as_ref().and_then(|g| g.hit(at, self.slack()));
        let kind = match grab {
            // Another axis's ring: that tool then.
            Some(Grab::Ring(axis)) => Kind::of_axis(axis),
            _ => kind,
        };
        if grab.is_none() {
            let picked =
                (self.shown.as_ref()).and_then(|s| stage::pick(&s.state, &cam, depth, at.0, at.1));
            match picked {
                Some(a) if self.selected != Some(a) => {
                    // Only that: the hand may shake.
                    self.select_actor(a);
                    self.hot = None;
                    self.status = format!("Selected {}. {}", self.actor_name(a), self.tool_help());
                    return;
                }
                Some(_) => {}
                None => {
                    self.status = self.transform_hint().0;
                    return;
                }
            }
        }
        self.selected_text = None;
        self.hot = None;
        self.tool = Tool::Transform(kind);
        self.refresh_gizmo(&cam);
        let (Some(rig), Some(sh), Some(at_now)) = (&self.rig, &self.shown, self.transform_at())
        else {
            self.status = self.transform_hint().0;
            return;
        };
        let Some(a) = sh.state.actors.iter().find(|a| a.arid == at_now.3) else {
            return;
        };
        let hold = inp.mods.command && kind.axis().is_some();
        let mut d = Drag {
            kind,
            at: at_now,
            follow: follow_from(None, None, at, &cam),
            trial: rig.trial.clone(),
            cam,
            gizmo: None,
            reach: Reach::of(a, &rig.trial.rotation_axes(!hold)),
            actor: a.clone(),
            grab: grab.filter(|_| self.gizmo.is_some()),
            start: at,
            from: at,
            base: 0.0,
            moved: false,
            raw: 0.0,
            hold,
            amount: Amount::Nothing,
            pose: None,
            pointer: at,
        };
        d.set_hold(hold);
        self.gesture = Gesture::Transform(Box::new(d));
    }

    /// The pointer of a transform drag moved: the actor follows.
    pub(crate) fn drag_transform(&mut self, at: Pixel, inp: ViewInput) {
        self.drop_stale_transform();
        let Gesture::Transform(d) = &mut self.gesture else {
            return;
        };
        let was = (d.amount, d.hold);
        d.follow(at, inp.mods);
        if (d.amount, d.hold) != was {
            // (Else the picture is as it was, and only the amount goes with the pointer.)
            self.overlay += 1;
            let root = d.op().map(|op| d.trial.root_after(&op));
            d.pose = match (root, &self.shown) {
                (Some(Ok(root)), Some(sh)) => {
                    let mut p = sh.state.clone();
                    with_root(&mut p, d.at.3, &root);
                    Some(p)
                }
                (Some(Err(e)), _) => {
                    self.status = format!("{}: {e}", d.kind.name());
                    d.amount = Amount::Nothing;
                    d.pose = None;
                    return;
                }
                _ => None,
            };
        }
        self.status = self.transform_hint().0;
    }

    /// The button of a transform drag was let go: one command, or none.
    pub(crate) fn finish_transform(&mut self, d: &Drag) {
        if self.playing || self.transform_at() != Some(d.at) {
            self.status = "Cancelled: the movie or the frame changed".into();
            return;
        }
        let Some(op) = d.op() else {
            if d.moved {
                self.status = format!("{}: nothing changed", d.kind.name());
            }
            return;
        };
        if self.actor_op_at(op, d.at.2).is_some() {
            self.status = format!("{}{}", d.readout(), scope_words(d));
        }
    }

    /// What to do with the transform tool that is out, or what a drag is doing; and whether
    /// it can't be used here.
    pub(crate) fn transform_hint(&self) -> (String, bool) {
        if let Some(d) = self.transform_drag() {
            return (format!("{}{}", d.readout(), scope_words(d)), false);
        }
        match (self.selected, self.transform_kind()) {
            (None, Some(k)) => {
                let what = k.name().to_lowercase();
                (format!("Click an actor on the stage to {what} it"), true)
            }
            (Some(a), Some(_)) if self.shown.is_some() && self.selected_frame().is_none() => {
                let name = self.actor_name(a);
                (
                    format!("{name} is not on the stage at this frame: go to one where it is"),
                    true,
                )
            }
            (_, Some(_)) => (self.tool_help().to_string(), false),
            (_, None) => ("Turn and size actors with the mouse".into(), false),
        }
    }

    /// Back to the actor as it came: upright, or its usual size and shape.
    pub(crate) fn reset_transform(&mut self, size: bool, rotate: bool) {
        self.selected_op(|arid| ActorOp::Normalize { arid, size, rotate });
    }

    /// The transform tools as one control, for the bar over the stage.
    pub(crate) fn transform_tools(&self, theme: &Theme, icons: bool, labels: bool) -> El {
        let segs: Vec<_> = Kind::ALL
            .iter()
            .map(|k| mm_gui::widgets::Segment {
                key: format!("tool-{}", k.name().to_lowercase()),
                icon: icons.then(|| k.icon()),
                label: k.name().to_string(),
                tip: k.tip().to_string(),
                keys: vec![k.key().to_string()],
                icon_only: !labels,
            })
            .collect();
        let on = (self.transform_kind()).and_then(|k| Kind::ALL.iter().position(|a| *a == k));
        mm_gui::widgets::segmented(theme, "transform-group", &segs, on, |s: &mut Studio, i| {
            s.set_tool(Tool::Transform(Kind::ALL[i]));
        })
    }

    /// The reset that goes with the tool that is out.
    pub(crate) fn transform_reset(&self, theme: &Theme) -> Option<El> {
        let turns = self.transform_kind()?.axis().is_some();
        self.selected_frame()?;
        let what = if turns {
            "Undo the turns, from this frame on"
        } else {
            "Back to the usual size and shape, from this frame on"
        };
        Some(
            button(theme, "transform-reset", "Reset", move |s: &mut Studio| {
                s.reset_transform(!turns, turns)
            })
            .help(what),
        )
    }

    /// The row of the transform tools, under the others where there is height for it.
    pub(crate) fn transform_bar(&self, theme: &Theme) -> El {
        let (hint, off) = self.transform_hint();
        row()
            .key("transforms")
            .w_full()
            .h(look::TRANSFORM_BAR)
            .px(12.0)
            .pb(6.0)
            .gap(8.0)
            .center_y()
            .child(self.transform_tools(theme, true, true))
            .children(self.transform_reset(theme))
            .child(
                caption(theme, hint)
                    .key("transform-hint")
                    .color(if off { look::focus() } else { theme.text_dim })
                    .max_lines(1)
                    .truncate()
                    .w(0.0)
                    .min_w(0.0)
                    .grow(1.0),
            )
    }

    /// The handles over the picture at `(ox, oy)`, `k` points a stage pixel, and how much a
    /// drag has done, by the pointer.
    pub(crate) fn transform_marks(&self, (ox, oy, k): (f32, f32, f32)) -> Vec<El> {
        const W: f32 = 340.0;
        const H: f32 = 28.0;
        let Some(g) = self.gizmo.clone() else {
            return Vec::new();
        };
        let (w, h) = stage::stage_size();
        let (pw, ph) = (w as f32 * k, h as f32 * k);
        let drag = self.transform_drag();
        let hot = drag.map_or(self.hot, |d| {
            d.grab.or(g.ring().map(|r| Grab::Ring(r.axis)))
        });
        let sweep = drag.and_then(Drag::sweep);
        let note = match (drag, self.hot) {
            (Some(d), _) => Some((d.readout(), d.pointer, d.kind)),
            // Another axis under the pointer says which.
            (None, Some(Grab::Ring(a))) if g.ring().is_some_and(|r| r.axis != a) => {
                let k = Kind::of_axis(a);
                g.rings
                    .iter()
                    .find(|r| r.axis == a)
                    .and_then(|r| r.label_at())
                    .map(|at| (k.name().to_string(), at, k))
            }
            _ => None,
        };
        let mut v = vec![
            el().key("gizmo-clip")
                .absolute(ox, oy)
                .size(pw, ph)
                .clip_rounded(0.0)
                .child(
                    canvas_with(move |_, _| g.shape(k, hot, sweep))
                        .key("gizmo")
                        .instant_changes()
                        .absolute(0.0, 0.0)
                        .size(pw, ph),
                ),
        ];
        if let Some((text, at, kind)) = note {
            let (x, y) = (at.0 * k, at.1 * k);
            // (About half as wide as its text.)
            let half = 20.0 + text.chars().count() as f32 * 4.5;
            let (x, y) = if drag.is_some_and(|d| d.grab.is_none()) {
                // Held by the actor itself: beside it, where there is room.
                let side = half + 40.0;
                let side = if x + side + half < pw { side } else { -side };
                (x + side, y - H / 2.0)
            } else if y - H - 26.0 >= 4.0 {
                // Over the pointer, clear of a finger; under it at the top of the picture.
                (x, y - H - 26.0)
            } else {
                (x, y + 26.0)
            };
            let x = x.clamp(half, (pw - half).max(half));
            let y = y.clamp(4.0, (ph - H - 4.0).max(4.0));
            v.push(
                row()
                    .key("transform-readout-row")
                    .instant_changes()
                    .absolute(ox + x - W / 2.0, oy + y)
                    .size(W, H)
                    .center()
                    .child(
                        el().key("transform-readout")
                            .role("status")
                            .label(text.as_str())
                            .h(H)
                            .px(11.0)
                            .radius(H / 2.0)
                            .center()
                            .fill(look::rgb(0x12141a))
                            .border(1.5, kind.color())
                            .child(
                                mm_gui::text(text)
                                    .font(look::H2)
                                    .color(mm_gui::Color::WHITE)
                                    .max_lines(1),
                            ),
                    ),
            );
        }
        v
    }
}

/// The near or the far half of a ring seen nearly edge on: where its points are along it.
#[derive(Debug, Clone)]
struct Flat {
    /// The way its middle goes on the stage as the actor turns.
    way: Pixel,
    /// The angles of some of its points, and how far each is that way from the middle.
    points: Vec<(f32, f32)>,
    /// The ring's radius on the stage.
    r: f32,
}

impl Flat {
    /// The half of `ring` that its point at `angle` is on.
    fn new(ring: &Ring, cam: &Camera, angle: f32) -> Option<Flat> {
        // 60° either way. Nearer its ends a pixel would be many degrees: there, and beyond
        // them, it goes on evenly, so a drag can turn as far as it likes.
        const STEPS: i32 = 12;
        let near = (angle - ring.front).cos() >= 0.0;
        let middle = ring.front + if near { 0.0 } else { std::f32::consts::PI };
        let (way, _) = ring.moves(cam, middle)?;
        let from = ring.at(cam, middle)?;
        let mut points = Vec::new();
        for i in -STEPS..=STEPS {
            let a = (i * 60 / STEPS) as f32;
            let p = ring.at(cam, middle + a.to_radians())?;
            let x = (p.0 - from.0) * way.0 + (p.1 - from.1) * way.1;
            if points.last().is_some_and(|l: &(f32, f32)| x <= l.1) {
                return None;
            }
            points.push((middle + a.to_radians(), x));
        }
        Some(Flat {
            way,
            points,
            r: ring.r_px,
        })
    }

    /// How far along its point at `angle` is.
    fn x(&self, angle: f32) -> f32 {
        let turn = std::f32::consts::TAU;
        let (first, last) = (self.points[0], self.points[self.points.len() - 1]);
        let middle = (first.0 + last.0) / 2.0;
        let a = middle + (angle - middle + turn * 1.5).rem_euclid(turn) - turn / 2.0;
        if a <= first.0 {
            return first.1 + (a - first.0) * self.r;
        }
        (self.points.windows(2))
            .find(|w| a <= w[1].0)
            .map_or(last.1 + (a - last.0) * self.r, |w| {
                w[0].1 + (w[1].1 - w[0].1) * (a - w[0].0) / (w[1].0 - w[0].0)
            })
    }

    /// The angle `x` pixels along.
    fn angle(&self, x: f32) -> f32 {
        let (first, last) = (self.points[0], self.points[self.points.len() - 1]);
        if x <= first.1 {
            return first.0 + (x - first.1) / self.r;
        }
        (self.points.windows(2))
            .find(|w| x <= w[1].1)
            .map_or(last.0 + (x - last.1) / self.r, |w| {
                w[0].0 + (w[1].0 - w[0].0) * (x - w[0].1) / (w[1].1 - w[0].1)
            })
    }
}

/// From when on a drag's change is.
fn scope_words(d: &Drag) -> &'static str {
    match (d.kind.axis().is_some(), d.hold) {
        (_, true) => "",
        (true, false) => " from this frame on (Ctrl: only until it next moves)",
        (false, false) => " from this frame on",
    }
}

/// How a drag of `grab` (or, with none, of the actor itself), pressed at `at`, follows the
/// pointer.
fn follow_from(g: Option<&Gizmo>, grab: Option<Grab>, at: Pixel, cam: &Camera) -> Follow {
    let along = |way: Pixel, rate: f32, from: f32| Follow::Along { way, rate, from };
    // Right and up together, as retail's `dxrMouse + dyrMouse`.
    let both = (1.0, -1.0);
    let Some(g) = g else {
        return along(both, 1.0 / DOUBLE_PX, 0.0);
    };
    if let Some(h) = g.handles.iter().find(|h| Some(h.grab) == grab) {
        return along(h.out, 1.0 / h.len, 0.0);
    }
    let Some(r) = g.ring() else {
        return along(both, 1.0 / DOUBLE_PX, 0.0);
    };
    let rate = 1.0 / r.r_px;
    let front = || r.moves(cam, r.front).map_or((1.0, 0.0), |m| m.0);
    if matches!(grab, Some(Grab::Ring(_))) {
        let here = r.nearest(at);
        if r.facing >= EDGE_ON
            && let Some(a) = r.angle_at(cam, at)
        {
            return Follow::Round { last: a, from: a };
        }
        if let Some(flat) = Flat::new(r, cam, here) {
            let x0 = flat.x(here);
            return Follow::Flat {
                flat,
                x0,
                from: here,
            };
        }
        return along(front(), rate, here);
    }
    // On the actor: what its front does, with the other direction counting too, so that
    // right and up go one way, left and down the other.
    let way = front();
    let sign = if way.0 - way.1 >= 0.0 { 1.0 } else { -1.0 };
    let (x, y) = (way.0 * sign, way.1 * sign);
    let across = if y + x >= 0.0 { (y, -x) } else { (-y, x) };
    along(
        ((x + across.0) * sign, (y + across.1) * sign),
        rate,
        r.front,
    )
}

#[cfg(test)]
mod tests;
