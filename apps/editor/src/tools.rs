//! The stage's mouse tools (`docs/editor-design.md` §9, "Tools"; retail's `MVU::_MouseDown`,
//! `_MouseDrag` and `_MouseUp` in `SRC/ENGINE/MOVIE.CPP`):
//!
//! * Select (`toolCompose`): a press picks an actor or a text box; dragging an actor moves
//!   its path (`ACTR::FMoveRoute`: from this frame, Shift the whole subroute; Ctrl tweaks
//!   this frame only, `FTweakRoute`; Alt moves up and down), dragging a text box moves it,
//!   and its corners resize it (`TBOX::SetRc`).
//! * Record (`toolRecordSameAction`): dragging records the selected actor's walk. The
//!   mouse positions, mapped to the floor plane at the actor's height, go to
//!   `PathInput::Mouse` with their times on the window clock; while the mouse rests a
//!   sample is added each frame (`kdtsFrame`), as retail's mouse keeps sending them. The
//!   stage shows the recording as it goes (the operation run on a copy of the document).
//! * Points: each click adds a point of a walk (`PathInput::Points`); Enter or Finish
//!   records it.
//! * Text: dragging a rectangle makes a text box there (`MVIE::FInsTbox`), then typing
//!   goes into it.
//! * Spin, Tip, Roll, Size and Stretch are in [`crate::transform`].
//!
//! Every gesture changes nothing until the mouse is released; then it is one undoable
//! command, as retail's `AUND` records a whole drag.

use mm_edit::{MouseSample, PathCommand, PathInput, PathOp, PathPoint, TextCommand, TextOp};
use mm_gui::{MouseButton, ViewEvent, ViewInput};
use mm_math::Vec3;
use mm_movie::FrameState;
use mm_movie::file::Xyz;
use mm_movie::play::actor::MoveScope;
use mm_render::Camera;

use crate::gizmo::Kind;
use crate::stage::{self, Preview};
use crate::{Menu, Panel, Studio, Tool, fixed};

/// `kdtsFrame` in seconds: how often the record tool hands on the mouse.
pub const FRAME_S: f64 = mm_edit::path::FRAME_MS as f64 / 1000.0;

/// Corners within this many pixels resize a text box.
const GRIP: f32 = 6.0;

/// What a text box drag changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Grip {
    Move,
    /// Left or right edge moves (`true` = right), top or bottom (`true` = bottom).
    Corner(bool, bool),
}

/// A mouse gesture in progress.
#[derive(Debug, Clone, Default)]
pub enum Gesture {
    #[default]
    None,
    /// Moving (or tweaking) an actor's path.
    Move {
        arid: i32,
        scene: usize,
        frame: i32,
        cam: Camera,
        plane_y: f32,
        from: (f32, f32),
        /// The plane point under the press.
        at: Vec3,
        /// World units per pixel upwards at the actor (Alt).
        up: f32,
        /// The last mouse position, and how far from the camera the floor under the
        /// mouse may be before motion is mapped relatively (near the horizon).
        last: (f32, f32),
        limit: f32,
        /// Motion went relative (near the horizon): it stays so for the rest of the
        /// drag, so coming back down does not snap to the floor under the mouse.
        relative: bool,
        delta: Xyz,
        scope: MoveScope,
        tweak: bool,
        vertical: bool,
        /// Placing a pasted actor (retail's place tool, `fmafOrient`): the motions so
        /// far, one per mouse event.
        place: Option<Vec<Xyz>>,
    },
    /// Recording a walk.
    Record {
        arid: i32,
        scene: usize,
        frame: i32,
        /// The frame it has come to, as of the last live picture.
        end: i32,
        cam: Camera,
        plane_y: f32,
        /// Window clock at the press.
        t0: f64,
        samples: Vec<MouseSample>,
        freeze: bool,
        /// Where the press was, the last mouse position, and the far limit (as for
        /// `Move`).
        press: (f32, f32),
        last: (f32, f32),
        limit: f32,
        /// As for `Move`.
        relative: bool,
        /// Whether the mouse went anywhere (a click or a jitter records nothing).
        moved: bool,
        /// Ctrl+Shift at the press: re-record and rejoin the old path.
        rejoin: bool,
        /// Ctrl at the press: the cels cycle while it is held (`_fCyclingCels`).
        cycle: bool,
        /// The action (and cel) chosen in the inspector that the actor starts with.
        action: Option<(i32, i32)>,
        /// How far Up and Down (the mouse's third axis, `kdwrMousePerSecond`) raised
        /// the walk, and when an arrow was last seen.
        lift: f32,
        arrow_at: f64,
    },
    /// A new text box's rectangle.
    TextRect {
        story: bool,
        from: (f32, f32),
        to: (f32, f32),
    },
    /// Moving or resizing a text box.
    TextMove {
        tbox: usize,
        from: (f32, f32),
        rect0: [i32; 4],
        rect: [i32; 4],
        grip: Grip,
    },
    /// Turning, sizing or stretching an actor.
    Transform(Box<crate::transform::Drag>),
}

/// The live picture of a gesture: the document with the gesture's command run on a copy.
pub struct Scratch {
    pub preview: Preview,
    pub state: FrameState,
}

/// A movie with a walk in it that isn't recorded yet.
#[derive(Clone)]
pub struct Live {
    pub generation: u64,
    pub movie: std::sync::Arc<mm_movie::Movie>,
}

impl std::fmt::Debug for Live {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Live({})", self.generation)
    }
}

/// Clicked points waiting for Finish.
#[derive(Debug, Clone, Default)]
pub struct Points {
    pub arid: i32,
    pub scene: usize,
    pub frame: i32,
    pub plane_y: f32,
    pub points: Vec<PathPoint>,
    /// The frame the walk through them ends at.
    pub end: Option<i32>,
    /// The movie with that walk in it.
    pub live: Option<Live>,
    /// What `end` was worked out for: the document's generation, and "Respect ground".
    pub end_for: (u64, bool),
}

pub fn xyz(p: Vec3) -> Xyz {
    Xyz::new(
        fixed(f64::from(p.x)),
        fixed(f64::from(p.y)),
        fixed(f64::from(p.z)),
    )
}

pub fn vec3(p: Xyz) -> Vec3 {
    let f = |v: i32| (f64::from(v) / 65536.0) as f32;
    Vec3::new(f(p.x), f(p.y), f(p.z))
}

fn ms(since: f64) -> u32 {
    (since.max(0.0) * 1000.0).round().min(f64::from(u32::MAX)) as u32
}

fn clamp_stage(x: f32, y: f32) -> (f32, f32) {
    let (w, h) = mm_edit::text::STAGE;
    (x.clamp(0.0, w as f32), y.clamp(0.0, h as f32))
}

/// A text box rectangle as one that fits: the right way round, at least the smallest
/// size, no larger than the stage, and on it (a box from another program may be none of
/// these).
pub fn fit_rect(r: [i32; 4]) -> [i32; 4] {
    let (sw, sh) = mm_edit::text::STAGE;
    let (mw, mh) = mm_edit::text::MIN_SIZE;
    let r = r.map(i64::from);
    let fit = |a: i64, b: i64, min: i32, max: i32| {
        let (lo, hi) = (a.min(b), a.max(b));
        let len = (hi - lo).clamp(i64::from(min), i64::from(max));
        let lo = lo.clamp(0, i64::from(max) - len);
        (lo as i32, (lo + len) as i32)
    };
    let (l, rt) = fit(r[0], r[2], mw, sw);
    let (t, b) = fit(r[1], r[3], mh, sh);
    [l, t, rt, b]
}

/// A text box rectangle moved or resized by `(dx, dy)`, kept on the stage and at least
/// the smallest size (`TBXB::FCmdTrackMouse`).
pub fn drag_rect(r: [i32; 4], grip: Grip, dx: i32, dy: i32) -> [i32; 4] {
    let (sw, sh) = mm_edit::text::STAGE;
    let (mw, mh) = mm_edit::text::MIN_SIZE;
    let r = fit_rect(r);
    match grip {
        Grip::Move => {
            let dx = dx.clamp(-r[0], sw - r[2]);
            let dy = dy.clamp(-r[1], sh - r[3]);
            [r[0] + dx, r[1] + dy, r[2] + dx, r[3] + dy]
        }
        Grip::Corner(right, bottom) => {
            let mut n = r;
            if right {
                n[2] = (r[2] + dx).clamp(r[0] + mw, sw);
            } else {
                n[0] = (r[0] + dx).clamp(0, r[2] - mw);
            }
            if bottom {
                n[3] = (r[3] + dy).clamp(r[1] + mh, sh);
            } else {
                n[1] = (r[1] + dy).clamp(0, r[3] - mh);
            }
            n
        }
    }
}

/// The rectangle a text tool drag from `a` to `b` makes: a click (or a drag too small for
/// a box) makes one of the Studio's size there (`kdxpDefaultTbox` × `kdypDefaultTbox`).
pub fn new_box_rect(a: (f32, f32), b: (f32, f32)) -> [i32; 4] {
    let (sw, sh) = mm_edit::text::STAGE;
    let (mw, mh) = mm_edit::text::MIN_SIZE;
    let d = mm_edit::text::DEFAULT_RECT;
    let (l, r) = (a.0.min(b.0).round() as i32, a.0.max(b.0).round() as i32);
    let (t, bt) = (a.1.min(b.1).round() as i32, a.1.max(b.1).round() as i32);
    if r - l >= mw && bt - t >= mh {
        return [l.max(0), t.max(0), r.min(sw), bt.min(sh)];
    }
    let (w, h) = (d[2] - d[0], d[3] - d[1]);
    let l = (a.0.round() as i32).clamp(0, sw - w);
    let t = (a.1.round() as i32).clamp(0, sh - h);
    [l, t, l + w, t + h]
}

impl Studio {
    /// Input over the stage.
    pub(crate) fn on_stage(&mut self, e: ViewEvent, inp: ViewInput) {
        self.clock = self.clock.max(inp.time);
        match e {
            ViewEvent::DragStart {
                button: MouseButton::Left,
                x,
                y,
            } => self.press(x, y, inp),
            ViewEvent::DragMove {
                button: MouseButton::Left,
                x,
                y,
                ..
            } => self.drag_to(x, y, inp),
            ViewEvent::DragEnd {
                button: MouseButton::Left,
                cancelled,
            } => self.release(cancelled),
            ViewEvent::DragStart {
                button: MouseButton::Right,
                x,
                y,
            } if matches!(self.gesture, Gesture::None) => self.context_at(x, y),
            _ => {}
        }
    }

    /// A click (a press and a release where it was) at stage pixel `(x, y)`.
    #[cfg(test)]
    pub(crate) fn click_stage(&mut self, x: f32, y: f32) {
        let inp = ViewInput {
            time: self.clock,
            ..ViewInput::default()
        };
        self.press(x, y, inp);
        self.release(false);
    }

    /// A right-click at stage pixel `(x, y)`: what is under it (a text box, else an
    /// actor) is selected, and its menu opens there; over neither, the stage's own menu.
    pub(crate) fn context_at(&mut self, x: f32, y: f32) {
        self.playing = false;
        self.refresh_shown();
        if self.cursor().scene.is_none() {
            return;
        }
        if let Some((tbox, _)) = self.text_hit(x, y) {
            if self.selected_text != Some(tbox) {
                self.select_text(tbox);
            }
        } else {
            let picked = self.shown_camera().and_then(|(cam, depth)| {
                let s = self.shown.as_ref()?;
                stage::pick(&s.state, &cam, depth.as_deref(), x, y)
            });
            match picked {
                Some(a) => self.select_actor(a),
                None => {
                    self.end_text_edit();
                    self.selected = None;
                    self.selected_text = None;
                    self.points = None;
                    self.overlay += 1;
                }
            }
        }
        self.menu = Some(Menu::Stage(x, y));
    }

    /// The text box (index) shown under `(x, y)`, and what dragging it there does.
    fn text_hit(&self, x: f32, y: f32) -> Option<(usize, Grip)> {
        let sh = self.shown.as_ref()?;
        sh.state.text_boxes.iter().rev().find_map(|b| {
            let [l, t, r, bt] = b.rect.map(|v| v as f32);
            if x < l - 3.0 || x > r + 3.0 || y < t - 3.0 || y > bt + 3.0 {
                return None;
            }
            let near = |a: f32, b: f32| (a - b).abs() <= GRIP;
            let grip = if self.selected_text == Some(b.index)
                && (near(x, l) || near(x, r))
                && (near(y, t) || near(y, bt))
            {
                Grip::Corner(near(x, r), near(y, bt))
            } else {
                Grip::Move
            };
            Some((b.index, grip))
        })
    }

    /// The selected actor's position at the shown frame.
    fn selected_root(&self) -> Option<Vec3> {
        Some(self.selected_frame()?.root.translation_part())
    }

    fn press(&mut self, x: f32, y: f32, inp: ViewInput) {
        self.playing = false;
        self.lib_over = false;
        self.gesture = Gesture::None;
        self.scratch = None;
        self.refresh_shown();
        if self.tool == Tool::Record && !self.may_record() {
            return;
        }
        let Some((cam, depth)) = self.shown_camera() else {
            return;
        };
        let (scene, frame) = match self.cursor().scene {
            Some(s) => (s, self.cursor().frame),
            None => return,
        };
        // A press outside the box being typed in ends the typing (its border moves it).
        let hit = self.text_hit(x, y);
        if self.editing.is_some() && hit.map(|h| h.0) != self.editing {
            self.end_text_edit();
        } else {
            self.commit_text();
        }
        self.overlay += 1;
        match self.tool {
            Tool::Place(what) => match stage::floor_point(&cam, depth.as_deref(), x, y) {
                Some((fx, fz)) => {
                    self.place(
                        what,
                        mm_edit::Place::At {
                            x: fixed(f64::from(fx)),
                            z: fixed(f64::from(fz)),
                        },
                    );
                }
                None => self.status = "No floor there: click lower on the stage".into(),
            },
            Tool::Text { story } => {
                let p = clamp_stage(x, y);
                self.gesture = Gesture::TextRect {
                    story,
                    from: p,
                    to: p,
                };
            }
            Tool::Transform(kind) => {
                self.press_transform(kind, (x, y), cam, depth.as_deref(), inp);
            }
            Tool::Select | Tool::Record | Tool::Points => {
                if self.tool == Tool::Select
                    && let Some((tbox, grip)) = hit
                {
                    self.select_text(tbox);
                    if let Some(rect) = self.text_rect(tbox) {
                        let fitted = fit_rect(rect);
                        if fitted != rect {
                            self.status =
                                "This box is not on the stage as 3D Movie Maker keeps it: \
                                 dragging it puts it there"
                                    .into();
                        }
                        self.gesture = Gesture::TextMove {
                            tbox,
                            from: (x, y),
                            rect0: rect,
                            rect,
                            grip,
                        };
                    }
                    return;
                }
                let picked = self
                    .shown
                    .as_ref()
                    .and_then(|s| stage::pick(&s.state, &cam, depth.as_deref(), x, y))
                    // "Record with it" is about the selected actor, whoever is in front.
                    .filter(|_| self.armed_action().is_none());
                if let Some(a) = picked {
                    if self.selected != Some(a) {
                        self.points = None;
                    }
                    self.selected = Some(a);
                    self.selected_text = None;
                    self.panel = Panel::Inspector;
                } else if self.tool == Tool::Select {
                    self.selected = None;
                    self.selected_text = None;
                    return;
                }
                let Some(arid) = self.selected else {
                    self.status = "Select an actor first (click it with the Select tool)".into();
                    return;
                };
                let Some(root) = self.selected_root() else {
                    self.status =
                        format!("{} is not on stage at this frame", self.actor_name(arid));
                    return;
                };
                let plane_y = root.y;
                let Some(at) = stage::plane_point(&cam, plane_y, x, y) else {
                    self.status = "Not on the floor: press lower on the stage".into();
                    return;
                };
                match self.tool {
                    Tool::Select => {
                        if picked.is_some() {
                            self.status = format!("Selected {}", self.actor_name(arid));
                        }
                        let placing = self.placing == Some((arid, scene, frame));
                        self.gesture = Gesture::Move {
                            arid,
                            scene,
                            frame,
                            cam,
                            plane_y,
                            from: (x, y),
                            at,
                            up: stage::units_per_pixel_up(&cam, root).unwrap_or(0.0),
                            last: (x, y),
                            limit: stage::far_limit(&cam, at),
                            relative: false,
                            delta: Xyz::default(),
                            scope: if placing {
                                // StartPlaceActor(fTrue): the whole path.
                                MoveScope::Scene
                            } else if inp.mods.shift {
                                MoveScope::Subroute
                            } else {
                                self.move_scope
                            },
                            tweak: inp.mods.command && !placing,
                            vertical: inp.mods.alt && !placing,
                            place: placing.then(Vec::new),
                        };
                    }
                    Tool::Record => {
                        // Shift keeps the pose (retail: Shift without Ctrl); Ctrl cycles
                        // the cels; Ctrl+Shift re-records, joining the old path again.
                        let freeze = inp.mods.shift && !inp.mods.command;
                        let rejoin = inp.mods.shift && inp.mods.command;
                        let cycle = inp.mods.command && !rejoin;
                        self.gesture = Gesture::Record {
                            arid,
                            scene,
                            frame,
                            end: frame,
                            cam,
                            plane_y,
                            t0: inp.time,
                            samples: vec![MouseSample {
                                time: 0,
                                point: xyz(stage::in_world(at)),
                                freeze,
                                cycle,
                            }],
                            freeze,
                            press: (x, y),
                            last: (x, y),
                            limit: stage::far_limit(&cam, at),
                            relative: false,
                            moved: false,
                            rejoin,
                            cycle,
                            action: self.armed_action(),
                            lift: 0.0,
                            arrow_at: f64::NEG_INFINITY,
                        };
                        self.scratch_due = true;
                        self.status = format!(
                            "{} {}: drag the walk (Up/Down: higher, lower), release to stop",
                            if rejoin {
                                "Re-recording"
                            } else if cycle {
                                "Cycling the cels of"
                            } else {
                                "Recording"
                            },
                            self.actor_name(arid)
                        );
                    }
                    _ => self.add_point(arid, scene, frame, plane_y, at),
                }
            }
        }
    }

    fn drag_to(&mut self, x: f32, y: f32, inp: ViewInput) {
        match &mut self.gesture {
            Gesture::None => {}
            Gesture::Transform(_) => self.drag_transform((x, y), inp),
            Gesture::Move {
                cam,
                plane_y,
                from,
                at,
                up,
                last,
                limit,
                relative,
                delta,
                vertical,
                place,
                ..
            } => {
                let d = if *vertical {
                    Vec3::new(0.0, (from.1 - y) * *up, 0.0)
                } else {
                    let near = match *relative {
                        false => stage::near_plane_point(cam, *plane_y, x, y, *limit),
                        true => None,
                    };
                    *relative = near.is_none();
                    match near {
                        Some(p) => Vec3::new(p.x - at.x, 0.0, p.z - at.z),
                        // Near the horizon (and for the rest of the drag): on from where
                        // it got to, as retail moves.
                        None => {
                            let cur = vec3(*delta);
                            let m = stage::relative_motion(
                                cam,
                                *at + cur,
                                x - last.0,
                                y - last.1,
                                false,
                            );
                            cur + m
                        }
                    }
                };
                *last = (x, y);
                let new = xyz(stage::in_world(*at + d) - *at);
                if let Some(moves) = place {
                    let step = Xyz::new(
                        new.x.wrapping_sub(delta.x),
                        new.y.wrapping_sub(delta.y),
                        new.z.wrapping_sub(delta.z),
                    );
                    if step != Xyz::default() {
                        moves.push(step);
                    }
                }
                *delta = new;
                self.scratch_due = true;
            }
            Gesture::Record {
                cam,
                plane_y,
                t0,
                samples,
                press,
                last,
                limit,
                relative,
                moved,
                lift,
                ..
            } => {
                let prev = samples.last().map(|s| vec3(s.point));
                let near = match *relative {
                    false => stage::near_plane_point(cam, *plane_y, x, y, *limit),
                    true => None,
                };
                // Once relative, the rest of the recording is too (no jump back to the
                // floor under the mouse).
                *relative = near.is_none() && prev.is_some();
                let p = match (near, prev) {
                    (Some(p), _) => p,
                    // Near the horizon a pixel is a huge distance: on from the last
                    // sample by the mouse's motion, as retail records all of it.
                    (None, Some(prev)) => {
                        prev + stage::relative_motion(cam, prev, x - last.0, y - last.1, true)
                    }
                    (None, None) => return,
                };
                *last = (x, y);
                if (x - press.0).abs() > 2.0 || (y - press.1).abs() > 2.0 {
                    *moved = true;
                }
                let p = stage::in_world(p + Vec3::new(0.0, *lift, 0.0));
                let s = MouseSample {
                    time: ms(inp.time - *t0),
                    point: xyz(p),
                    freeze: inp.mods.shift && !inp.mods.command,
                    cycle: inp.mods.command,
                };
                let n = samples.len();
                match samples.last_mut() {
                    Some(l) if l.time >= s.time && n > 1 => *l = s,
                    _ => samples.push(s),
                }
                self.scratch_due = true;
            }
            Gesture::TextRect { to, .. } => {
                *to = clamp_stage(x, y);
                self.overlay += 1;
            }
            Gesture::TextMove {
                from,
                rect0,
                rect,
                grip,
                ..
            } => {
                let (dx, dy) = ((x - from.0).round() as i32, (y - from.1).round() as i32);
                *rect = drag_rect(*rect0, *grip, dx, dy);
                self.overlay += 1;
            }
        }
    }

    /// The window clock moved on: while recording, the resting mouse still reports each
    /// frame; the live picture of a gesture is remade at most once a frame.
    pub(crate) fn gesture_tick(&mut self, now: f64) {
        self.clock = self.clock.max(now);
        self.drop_stale_transform();
        if let Gesture::Record { t0, samples, .. } = &mut self.gesture
            && let Some(&last) = samples.last()
        {
            let t = ms(now - *t0);
            if f64::from(t.saturating_sub(last.time)) >= mm_edit::path::FRAME_MS as f64 {
                samples.push(MouseSample { time: t, ..last });
                self.scratch_due = true;
            }
        }
        if self.scratch_due && now - self.scratch_at >= FRAME_S {
            self.rebuild_scratch();
        }
    }

    /// Whether a gesture wants ticks (the resting mouse, the live picture).
    pub(crate) fn gesture_live(&self) -> bool {
        matches!(
            self.gesture,
            Gesture::Record { .. } | Gesture::Move { .. } | Gesture::Transform(_)
        )
    }

    /// The path operation a gesture would commit now, at `(scene, frame)`.
    pub(crate) fn gesture_op(&self) -> Option<(usize, i32, PathOp)> {
        match &self.gesture {
            Gesture::Move {
                arid,
                scene,
                frame,
                delta,
                scope,
                tweak,
                place,
                ..
            } if *delta != Xyz::default() => Some((
                *scene,
                *frame,
                if let Some(moves) = place {
                    PathOp::Place {
                        arid: *arid,
                        moves: moves.clone(),
                        scope: *scope,
                        ground: self.ground,
                    }
                } else if *tweak {
                    PathOp::Tweak {
                        arid: *arid,
                        delta: *delta,
                        ground: self.ground,
                    }
                } else {
                    PathOp::Move {
                        arid: *arid,
                        delta: *delta,
                        scope: *scope,
                        ground: self.ground,
                        orient: false,
                    }
                },
            )),
            Gesture::Record {
                arid,
                scene,
                frame,
                samples,
                freeze,
                rejoin,
                cycle,
                ..
            } => Some((
                *scene,
                *frame,
                PathOp::Record {
                    arid: *arid,
                    input: PathInput::Mouse(samples.clone()),
                    freeze: *freeze,
                    ground: self.ground,
                    cycle: *cycle,
                    rejoin: *rejoin,
                },
            )),
            _ => None,
        }
    }

    /// Run the gesture's operation on a copy of the document and pose the result.
    pub(crate) fn rebuild_scratch(&mut self) {
        self.scratch_due = false;
        self.scratch_at = self.clock;
        let Some((scene, frame, op)) = self.gesture_op() else {
            self.scratch = None;
            return;
        };
        let (Some(env), Some(lib)) = (self.env.as_ref(), self.lib.as_deref()) else {
            return;
        };
        let mut doc = self.project.doc().clone();
        if let Gesture::Record {
            action: Some(a), ..
        } = self.gesture
            && let Err(e) = Self::put_action_in(env, &mut doc, (scene, frame), op.arid(), a)
        {
            self.status = e;
            self.scratch = None;
            return;
        }
        let end = match doc.path_op(env, scene, frame, &op) {
            Ok(end) => end,
            Err(e) => {
                self.status = format!("{}: {e}", op.label());
                self.scratch = None;
                return;
            }
        };
        if matches!(op, PathOp::Record { .. })
            && self.finish.stop_there
            && self.finish_target().is_some_and(|t| end >= t.frame)
        {
            // "Stop there": the same as if the mouse had been let go at that frame.
            self.let_go(false, true);
            return;
        }
        let shown_at = if let PathOp::Record { arid, .. } = op {
            if let Gesture::Record { end: to, .. } = &mut self.gesture {
                *to = end;
            }
            self.status = format!(
                "Recording {}: {}; release to stop",
                self.actor_name(arid),
                self.walk_text(frame, end)
            );
            end
        } else {
            frame
        };
        self.scratch = Preview::build(
            lib,
            &doc,
            crate::project::next_generation(),
            self.preview.as_ref(),
        )
        .ok()
        .and_then(|mut preview| {
            let state = preview.frame(scene, shown_at)?;
            Some(Scratch { preview, state })
        });
        self.overlay += 1;
    }

    fn release(&mut self, cancelled: bool) {
        self.let_go(cancelled, false);
    }

    /// The gesture ends: by the mouse, or (`by_itself`) at the frame to finish with.
    fn let_go(&mut self, cancelled: bool, by_itself: bool) {
        let stopped = (!cancelled && (self.stop_at_finish() || by_itself))
            .then(|| self.finish_target())
            .flatten()
            .map(|t| self.finish_text(t));
        let g = std::mem::take(&mut self.gesture);
        self.scratch = None;
        self.scratch_due = false;
        self.overlay += 1;
        if cancelled {
            self.status = "Cancelled".into();
            return;
        }
        match g {
            Gesture::None => {}
            Gesture::Transform(d) => self.finish_transform(&d),
            Gesture::Record {
                moved: false,
                cycle,
                ref samples,
                ..
            } if !(cycle
                && samples
                    .last()
                    .is_some_and(|s| s.time >= mm_edit::path::CYCLE_MS)) =>
            {
                // A click (or a jitter) is no walk: nothing changes.
                self.status = "Nothing recorded: drag to walk the actor".into();
            }
            Gesture::Move { .. } | Gesture::Record { .. } => {
                if matches!(g, Gesture::Move { place: Some(_), .. }) {
                    // The place tool goes back to Compose after its drag.
                    self.placing = None;
                }
                let action = match g {
                    Gesture::Record { action, .. } => action,
                    _ => None,
                };
                self.gesture = g;
                let op = self.gesture_op();
                self.gesture = Gesture::None;
                if let Some((scene, frame, op)) = op {
                    let was = self.project.editor.save_point();
                    match action {
                        Some(a) => self.record_command(scene, frame, a, op),
                        None => drop(self.path_command(scene, frame, op)),
                    }
                    if let Some(s) = stopped
                        && self.project.editor.save_point() != was
                    {
                        self.status = format!("{}. {s}", self.status);
                    }
                }
            }
            Gesture::TextRect { story, from, to } => {
                let rect = new_box_rect(from, to);
                self.add_text_box(rect, story);
            }
            Gesture::TextMove {
                tbox, rect0, rect, ..
            } => {
                if rect != rect0
                    && let Some(scene) = self.cursor().scene
                {
                    let frame = self.cursor().frame;
                    self.text_command(TextCommand::new(
                        scene,
                        frame,
                        TextOp::SetRect { tbox, rect },
                    ));
                }
            }
        }
    }

    /// Run a path operation as a command.
    pub(crate) fn path_command(&mut self, scene: usize, frame: i32, op: PathOp) -> bool {
        self.commit_text();
        let Some(env) = self.env.as_ref() else {
            self.status = "Paths need the content library".into();
            return false;
        };
        let label = op.label();
        let mut cmd = PathCommand::new(env, scene, frame, op);
        let was = self.project.editor.save_point();
        match self.project.editor.run(&mut cmd) {
            Ok(e) => {
                let (end, arid) = (cmd.end, cmd.op.arid());
                let recorded = matches!(cmd.op, PathOp::Record { .. })
                    && self.project.editor.save_point() != was;
                self.changed(e);
                if recorded {
                    self.recorded_from(scene, arid, frame);
                }
                self.status = match end {
                    Some(f) if f != frame => {
                        format!(
                            "{label}: frames {}–{}",
                            self.frame_no(frame),
                            self.frame_no(f)
                        )
                    }
                    _ => label.to_string(),
                };
                true
            }
            Err(e) => {
                self.status = format!("{label}: {e}");
                false
            }
        }
    }

    /// Up or Down while recording (`MVU::_MouseDrag`'s arrow keys, the mouse's third
    /// axis, which the Studio's default XZ mode maps to height): the walk goes up or
    /// down by `kdwrMousePerSecond` (100) pixels a second the key is held, at the
    /// recording's 0.2 units a pixel (times 1.1 and the actor's depth over 100).
    /// Returns whether a recording took it.
    pub(crate) fn lift_record(&mut self, up: bool) -> bool {
        let now = self.clock;
        let Gesture::Record {
            t0,
            samples,
            cam,
            moved,
            lift,
            arrow_at,
            ..
        } = &mut self.gesture
        else {
            return false;
        };
        // The time since the keyboard was last sampled (a key's first press counts a
        // frame; held, the key repeats).
        let dt = (now - *arrow_at).clamp(0.0, FRAME_S);
        let dt = if dt > 0.0 { dt } else { FRAME_S };
        *arrow_at = now;
        let Some(&last) = samples.last() else {
            return true;
        };
        let p = vec3(last.point);
        let depth = ((p.z - cam.position().z).abs() / 100.0).max(1.0);
        let d = (dt * 100.0) as f32 * 0.2 * 1.1 * depth * if up { 1.0 } else { -1.0 };
        *lift += d;
        let s = MouseSample {
            time: ms(now - *t0).max(last.time),
            point: xyz(stage::in_world(p + Vec3::new(0.0, d, 0.0))),
            ..last
        };
        let n = samples.len();
        match samples.last_mut() {
            Some(l) if l.time >= s.time && n > 1 => *l = s,
            _ => samples.push(s),
        }
        *moved = true;
        self.scratch_due = true;
        true
    }

    // ---- clicked points ----

    fn add_point(&mut self, arid: i32, scene: usize, frame: i32, plane_y: f32, at: Vec3) {
        let same = self
            .points
            .as_ref()
            .is_some_and(|p| (p.arid, p.scene, p.frame) == (arid, scene, frame));
        if !same {
            self.points = Some(Points {
                arid,
                scene,
                frame,
                plane_y,
                points: Vec::new(),
                end: None,
                live: None,
                end_for: (0, false),
            });
        }
        if let Some(p) = self.points.as_mut() {
            let mut at = xyz(at);
            at.y = fixed(f64::from(p.plane_y));
            p.points.push(PathPoint { at, hold: 0 });
            let n = p.points.len();
            self.points_changed();
            let walk = self
                .points
                .as_ref()
                .and_then(|p| p.end)
                .map_or_else(String::new, |end| {
                    format!(", {}", self.walk_text(frame, end))
                });
            self.status = format!("{n} points{walk}: click more, then Finish (Enter); Esc cancels");
        }
    }

    /// Works out where the walk through the clicked points ends (recorded on a copy of the
    /// document), for the timeline.
    fn points_changed(&mut self) {
        let Some(p) = &self.points else { return };
        let done = self.env.as_ref().and_then(|env| {
            let mut doc = self.project.doc().clone();
            let op = self.points_op(p);
            let end = doc.path_op(env, p.scene, p.frame, &op).ok()?;
            let generation = crate::project::next_generation();
            let lib = self.lib.as_deref()?;
            let live = Preview::build(lib, &doc, generation, self.preview.as_ref());
            let live = live.ok().map(|p| Live {
                generation,
                movie: p.movie,
            });
            Some((end, live))
        });
        let key = (self.project.generation, self.ground);
        if let Some(p) = self.points.as_mut() {
            p.end = done.as_ref().map(|d| d.0);
            p.live = done.and_then(|d| d.1);
            p.end_for = key;
        }
    }

    /// Where the clicked points' walk ends, once the document (or "Respect ground") is
    /// another one than it was worked out for; returns whether it was worked out again.
    pub(crate) fn points_tick(&mut self) -> bool {
        let key = (self.project.generation, self.ground);
        let stale =
            (self.points.as_ref()).is_some_and(|p| !p.points.is_empty() && p.end_for != key);
        if stale {
            self.points_changed();
        }
        stale
    }

    fn points_op(&self, p: &Points) -> PathOp {
        PathOp::Record {
            arid: p.arid,
            input: PathInput::Points(p.points.clone()),
            freeze: false,
            ground: self.ground,
            cycle: false,
            rejoin: false,
        }
    }

    /// The actor stands a second (6 frames) at the last point.
    pub(crate) fn hold_point(&mut self) {
        if let Some(p) = self.points.as_mut().and_then(|p| p.points.last_mut()) {
            p.hold += 6;
            self.overlay += 1;
            self.points_changed();
        }
    }

    /// Record the clicked points.
    pub(crate) fn finish_points(&mut self) -> bool {
        let Some(p) = self.points.take() else {
            return false;
        };
        self.overlay += 1;
        let op = self.points_op(&p);
        self.path_command(p.scene, p.frame, op)
    }

    /// Choose a stage tool.
    pub(crate) fn set_tool(&mut self, tool: Tool) {
        self.end_text_edit();
        if !matches!(tool, Tool::Points) {
            self.points = None;
        }
        self.gesture = Gesture::None;
        self.scratch = None;
        if tool != Tool::Select {
            // The stage is wanted now.
            self.lib_over = false;
        }
        self.tool = tool;
        self.hot = None;
        self.action.disarm();
        self.overlay += 1;
        self.status = match tool {
            Tool::Transform(_) => self.transform_hint().0,
            _ => self.tool_help().to_string(),
        };
    }

    /// One line on what the current tool does.
    pub(crate) fn tool_help(&self) -> &'static str {
        match self.tool {
            Tool::Select => {
                "Select: click an actor or text box; drag an actor to move its path (Shift: \
                 whole subroute, Ctrl: this frame only, Alt: up/down); drag a box or its corners"
            }
            Tool::Place(_) => "Place: click the floor where the actor goes (Esc cancels)",
            Tool::Record => {
                "Record: drag to walk the selected actor from this frame (Shift: keep the pose; \
                 Ctrl: cycle cels; Ctrl+Shift: re-record and rejoin; Up/Down: higher, lower); \
                 rest to stand"
            }
            Tool::Points => "Points: click the walk's points, then Finish (Enter); Esc cancels",
            Tool::Text { story: true } => "Text: drag a rectangle for a story text box",
            Tool::Text { story: false } => "Text: drag a rectangle for a scrolling credits box",
            Tool::Transform(Kind::Spin | Kind::Tip | Kind::Roll) => {
                "Drag the ring or the actor (Shift: by 15° · Ctrl: only until it next moves)"
            }
            Tool::Transform(Kind::Size) => "Pull a corner out or in (Shift: by 10%)",
            Tool::Transform(Kind::Stretch) => "Pull the knob out or in (Shift: by 10%)",
        }
    }

    // ---- what the tools draw over the stage ----

    /// Draw the tools' marks: the selected actor's track, clicked points, the recording's
    /// mouse trail, text box frames and rubber bands.
    pub(crate) fn draw_overlays(
        &self,
        img: &mut mm_image::RgbaImage,
        cam: &Camera,
        state: &FrameState,
        track: Option<&[(i32, Vec3)]>,
    ) {
        const PATH: [u8; 3] = [80, 220, 255];
        const NOW: [u8; 3] = [255, 214, 10];
        const BOX: [u8; 3] = [255, 255, 255];
        // The selected actor's walk: where it is each frame.
        if let Some(t) = track
            && self.gesture_op().is_none()
        {
            let pts: Vec<(i32, Option<(f32, f32)>)> = t
                .iter()
                .map(|(f, p)| (*f, stage::to_stage(cam, *p)))
                .collect();
            for w in pts.windows(2) {
                if let (Some(a), Some(b)) = (w[0].1, w[1].1) {
                    stage::draw_line(img, a, b, PATH);
                }
            }
            for (f, p) in &pts {
                if let Some(p) = p {
                    let now = *f == state.frame;
                    stage::draw_dot(
                        img,
                        *p,
                        if now { 2 } else { 1 },
                        if now { NOW } else { PATH },
                    );
                }
            }
        }
        // The recording's mouse trail.
        if let Gesture::Record { samples, .. } = &self.gesture {
            let pts: Vec<_> = samples
                .iter()
                .filter_map(|s| stage::to_stage(cam, vec3(s.point)))
                .collect();
            for w in pts.windows(2) {
                stage::draw_line(img, w[0], w[1], NOW);
            }
        }
        // Clicked points.
        if let Some(p) = &self.points {
            let start = self.selected_root().and_then(|r| stage::to_stage(cam, r));
            let mut prev = start;
            for pt in &p.points {
                let Some(s) = stage::to_stage(cam, vec3(pt.at)) else {
                    continue;
                };
                if let Some(a) = prev {
                    stage::draw_line(img, a, s, NOW);
                }
                stage::draw_dot(img, s, if pt.hold > 0 { 3 } else { 2 }, NOW);
                prev = Some(s);
            }
        }
        // Text boxes: every shown one while the text tool is out, the selected one with
        // its corners.
        let text_tool = matches!(self.tool, Tool::Text { .. });
        for b in &state.text_boxes {
            let sel = self.selected_text == Some(b.index);
            let rect = match &self.gesture {
                Gesture::TextMove { tbox, rect, .. } if *tbox == b.index => *rect,
                _ => b.rect,
            };
            if sel {
                stage::draw_rect(img, rect, NOW, false);
                for (x, y) in [
                    (rect[0], rect[1]),
                    (rect[2], rect[1]),
                    (rect[0], rect[3]),
                    (rect[2], rect[3]),
                ] {
                    stage::draw_dot(img, (x as f32, y as f32), 3, NOW);
                }
            } else if text_tool || self.tool == Tool::Select {
                stage::draw_rect(img, rect, BOX, true);
            }
        }
        if let Gesture::TextRect { from, to, .. } = &self.gesture {
            stage::draw_rect(img, new_box_rect(*from, *to), NOW, true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn box_rectangles() {
        assert_eq!(new_box_rect((10.0, 20.0), (110.0, 90.0)), [10, 20, 110, 90]);
        assert_eq!(new_box_rect((110.0, 90.0), (10.0, 20.0)), [10, 20, 110, 90]);
        // A click: the Studio's size, kept on the stage.
        assert_eq!(
            new_box_rect((500.0, 300.0), (500.0, 300.0)),
            [404, 206, 544, 306]
        );
        let r = [100, 100, 200, 150];
        assert_eq!(drag_rect(r, Grip::Move, -500, 5), [0, 105, 100, 155]);
        assert_eq!(
            drag_rect(r, Grip::Corner(true, true), 20, -100),
            [100, 100, 220, 122]
        );
        assert_eq!(
            drag_rect(r, Grip::Corner(false, false), 300, 0),
            [156, 100, 200, 150]
        );
        // Boxes from elsewhere: oversize, off the stage, inside out.
        for bad in [
            [-50, -20, 900, 400],
            [600, 400, 700, 450],
            [200, 100, 100, 50],
            [i32::MIN, i32::MIN, i32::MAX, i32::MAX],
            [10, 10, 12, 12],
        ] {
            for grip in [
                Grip::Move,
                Grip::Corner(true, true),
                Grip::Corner(false, false),
            ] {
                for (dx, dy) in [(0, 0), (30, -40), (-1000, 1000)] {
                    let n = drag_rect(bad, grip, dx, dy);
                    let (sw, sh) = mm_edit::text::STAGE;
                    let (mw, mh) = mm_edit::text::MIN_SIZE;
                    assert!(
                        n[0] >= 0 && n[1] >= 0 && n[2] <= sw && n[3] <= sh,
                        "{bad:?} {n:?}"
                    );
                    assert!(n[2] - n[0] >= mw && n[3] - n[1] >= mh, "{bad:?} {n:?}");
                }
            }
        }
        assert_eq!(fit_rect([-50, -20, 900, 400]), [0, 0, 544, 306]);
        assert_eq!(fit_rect([200, 100, 100, 50]), [100, 50, 200, 100]);
    }
}
