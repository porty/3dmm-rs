//! What the transform tools ([`crate::transform`]) draw over the selected actor and how a
//! press finds it: rings round the axes a rotation turns about, the corners that size and
//! the knob that stretches. Worked out in stage pixels from the picture's camera, and drawn
//! by the window (not in the stage's 544 × 306 pixels), so the lines are sharp.

use mm_gui::Color;
use mm_gui::rune::{Icon, LineCap, Shape};
use mm_math::{Mat34, Vec3};
use mm_movie::ActorFrame;
use mm_movie::render::STAGE;
use mm_render::Camera;

use crate::look::rgb;
use crate::select_box::points;

/// A point on the stage, in its pixels.
pub type Pixel = (f32, f32);

/// What a transform tool does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Round the actor's upright axis (its y).
    Spin,
    /// Forward and back (its x).
    Tip,
    /// Over to a side (its z).
    Roll,
    Size,
    Stretch,
}

impl Kind {
    pub const ALL: [Kind; 5] = [Kind::Spin, Kind::Tip, Kind::Roll, Kind::Size, Kind::Stretch];

    pub fn name(self) -> &'static str {
        match self {
            Kind::Spin => "Spin",
            Kind::Tip => "Tip",
            Kind::Roll => "Roll",
            Kind::Size => "Size",
            Kind::Stretch => "Stretch",
        }
    }

    /// The key that chooses it.
    pub fn key(self) -> &'static str {
        match self {
            Kind::Spin => "1",
            Kind::Tip => "2",
            Kind::Roll => "3",
            Kind::Size => "4",
            Kind::Stretch => "5",
        }
    }

    pub fn icon(self) -> &'static Icon {
        match self {
            Kind::Spin => &mm_gui::icons::SPIN,
            Kind::Tip => &mm_gui::icons::TIP,
            Kind::Roll => &mm_gui::icons::ROLL,
            Kind::Size => &mm_gui::icons::SIZE,
            Kind::Stretch => &mm_gui::icons::STRETCH,
        }
    }

    /// Its tooltip.
    pub fn tip(self) -> &'static str {
        match self {
            Kind::Spin => "Spin the actor round, like a dancer",
            Kind::Tip => "Tip the actor forward or back, like a bow",
            Kind::Roll => "Roll the actor over to one side, like a cartwheel",
            Kind::Size => "Make the actor bigger or smaller",
            Kind::Stretch => "Stretch the actor tall and thin, or squash it",
        }
    }

    /// The axis of `ActorOp::Rotate` it turns about.
    pub fn axis(self) -> Option<usize> {
        match self {
            Kind::Tip => Some(0),
            Kind::Spin => Some(1),
            Kind::Roll => Some(2),
            Kind::Size | Kind::Stretch => None,
        }
    }

    pub fn of_axis(axis: usize) -> Kind {
        match axis {
            0 => Kind::Tip,
            1 => Kind::Spin,
            _ => Kind::Roll,
        }
    }

    /// Its colour on the stage.
    pub fn color(self) -> Color {
        rgb(match self {
            Kind::Spin => 0x62e88a,
            Kind::Tip => 0xff7b72,
            Kind::Roll => 0x6cb2ff,
            Kind::Size => 0xffc94d,
            Kind::Stretch => 0xd9a0ff,
        })
    }
}

/// What a press takes hold of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Grab {
    /// The ring round this axis.
    Ring(usize),
    /// A corner of the size frame.
    Corner(usize),
    /// The stretch knob.
    Knob,
}

/// Rings are at least and at most this large (their radius, in stage pixels).
const RING_PX: (f32, f32) = (40.0, 105.0);
/// The axis goes at most this far from the centre.
const AXIS_PX: f32 = 140.0;
/// The size frame is at least this wide and high.
const FRAME_PX: f32 = 44.0;
/// The knob is at least this far from the centre, and this far beyond the actor.
const KNOB_PX: (f32, f32) = (40.0, 14.0);
/// Handles stay this far inside the picture.
const INSET: f32 = 10.0;
/// A ring's points.
const ARC: usize = 72;

/// A camera ready to project many points.
struct Lens<'a> {
    cam: &'a Camera,
    to_view: Mat34,
    hither: f32,
}

impl Lens<'_> {
    fn new(cam: &Camera) -> Lens<'_> {
        Lens {
            cam,
            to_view: cam.world_to_view(),
            // `max` also replaces a hither that is not a number.
            hither: cam.hither.max(1e-3),
        }
    }

    /// Where `p` is on the stage and how far in front of the camera; none behind it.
    fn at(&self, p: Vec3) -> Option<(Pixel, f32)> {
        let v = self.to_view.transform_point(p);
        if v.z.is_nan() || -v.z <= self.hither {
            return None;
        }
        let (x, y) = self.cam.project_view(v, STAGE.0, STAGE.1);
        (x.is_finite() && y.is_finite()).then_some(((x, y), -v.z))
    }

    fn pixel(&self, p: Vec3) -> Option<Pixel> {
        self.at(p).map(|a| a.0)
    }
}

/// How far a posed actor reaches from its centre along its axes: what the handles are
/// sized by. A rotation keeps the one of its press, so its ring doesn't change.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Reach {
    lo: [f32; 3],
    hi: [f32; 3],
    /// The farthest from each axis.
    out: [f32; 3],
}

impl Reach {
    /// Of `a`, along the directions of `axes` from its centre.
    pub fn of(a: &ActorFrame, axes: &Mat34) -> Reach {
        let mut r = Reach {
            lo: [0.0; 3],
            hi: [0.0; 3],
            out: [0.0; 3],
        };
        let c = axes.translation_part();
        let dirs = [axes.row(0), axes.row(1), axes.row(2)];
        for p in points(a).flat_map(|(m, pts)| pts.map(move |p| m.transform_point(p))) {
            let d = dirs.map(|n| (p - c).dot(n));
            if d.iter().any(|v| !v.is_finite()) {
                continue;
            }
            for i in 0..3 {
                r.lo[i] = r.lo[i].min(d[i]);
                r.hi[i] = r.hi[i].max(d[i]);
                r.out[i] = r.out[i].max(d[(i + 1) % 3].hypot(d[(i + 2) % 3]));
            }
        }
        r
    }
}

/// The circle a rotation moves the points round its axis along.
#[derive(Debug, Clone, PartialEq)]
pub struct Ring {
    pub axis: usize,
    centre: Vec3,
    /// The centre on the stage.
    centre_px: Pixel,
    /// The circle's plane: a positive rotation takes `u` to `v`.
    u: Vec3,
    v: Vec3,
    pub r: f32,
    /// Its radius on the stage, seen face on.
    pub r_px: f32,
    /// How much it faces the camera: 1 face on, 0 edge on.
    pub facing: f32,
    /// The angle where its arrows are and a drag on the actor is measured: the nearest
    /// point to the camera, or the top of one that faces it.
    pub front: f32,
    /// Its points, and whether each is on the near half.
    arc: Vec<Option<(Pixel, bool)>>,
    /// The axis: from the centre to its two ends, and whether each is the near one.
    line: [Option<(Pixel, bool)>; 2],
}

impl Ring {
    fn new(lens: &Lens, axes: &Mat34, reach: &Reach, axis: usize) -> Option<Ring> {
        let (_, depth) = lens.at(axes.translation_part())?;
        let per_unit = lens.cam.projection_scale() * STAGE.1 as f32 / 2.0 / depth;
        let (u, v) = (axes.row((axis + 1) % 3), axes.row((axis + 2) % 3));
        let n = axes.row(axis);
        // Any point of the axis is a centre: the actor's own, or where that is off the
        // picture (its feet, say) the first one up or down the axis that isn't.
        let (lo, hi) = (reach.lo[axis], reach.hi[axis]);
        let origin = axes.translation_part();
        let shows = |p: &Vec3| {
            lens.pixel(*p).is_some_and(|(x, y)| {
                let (w, h) = (STAGE.0 as f32, STAGE.1 as f32);
                (0.0..=w).contains(&x) && (0.0..=h).contains(&y)
            })
        };
        let centre = (0..=8)
            .flat_map(|i| [hi, lo].map(|end| origin + n * (end * i as f32 / 8.0)))
            .find(shows)
            .unwrap_or(origin);
        let r_px = (reach.out[axis] * 1.12 * per_unit).clamp(RING_PX.0, RING_PX.1);
        let r = r_px / per_unit;
        if !(r > 0.0 && r.is_finite()) {
            return None;
        }
        let (centre_px, depth) = lens.at(centre)?;
        let to_eye = (lens.cam.position() - centre).normalized();
        let facing = u.cross(v).normalized().dot(to_eye).abs();
        let mut ring = Ring {
            axis,
            centre,
            centre_px,
            u,
            v,
            r,
            r_px,
            facing,
            front: 0.0,
            arc: Vec::new(),
            line: [None; 2],
        };
        let angle = |i: usize| i as f32 / ARC as f32 * std::f32::consts::TAU;
        let mut best = f32::INFINITY;
        for i in 0..=ARC {
            let p = lens.at(ring.point(angle(i)));
            if let Some((px, d)) = p {
                let what = if facing > FACING { px.1 } else { d };
                if what < best {
                    (best, ring.front) = (what, angle(i));
                }
            }
            (ring.arc).push(p.map(|(px, d)| (px, d <= depth + 0.12 * r)));
        }
        let end = |far: f32, sign: f32| {
            let l = (far.abs() * 1.15).max(r * 0.45).min(AXIS_PX / per_unit);
            let (px, d) = lens.at(centre + n * (l * sign))?;
            Some((px, d <= depth + 0.12 * l))
        };
        let from = (centre - origin).dot(n);
        ring.line = [
            end((lo - from).min(0.0), -1.0),
            end((hi - from).max(0.0), 1.0),
        ];
        Some(ring)
    }

    pub fn point(&self, angle: f32) -> Vec3 {
        let (s, c) = angle.sin_cos();
        self.centre + self.u * (self.r * c) + self.v * (self.r * s)
    }

    /// The angle round the axis the ray through stage pixel `at` meets the ring's plane
    /// at; none near the centre, where it says nothing, nor past the horizon.
    pub fn angle_at(&self, cam: &Camera, at: Pixel) -> Option<f32> {
        let (eye, dir) = cam.ray(at.0, at.1, STAGE.0, STAGE.1);
        let n = self.u.cross(self.v);
        let t = (self.centre - eye).dot(n) / dir.dot(n);
        let p = eye + dir * t - self.centre;
        (t > 0.0 && t.is_finite() && p.length() > self.r * 0.15)
            .then(|| p.dot(self.v).atan2(p.dot(self.u)))
    }

    /// Which way the ring's point at `angle` moves on the stage as the actor turns
    /// (a unit vector, and how much of the turning shows there, 0 to 1).
    pub fn moves(&self, cam: &Camera, angle: f32) -> Option<(Pixel, f32)> {
        let lens = Lens::new(cam);
        let a = lens.pixel(self.point(angle - 0.05))?;
        let b = lens.pixel(self.point(angle + 0.05))?;
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let l = dx.hypot(dy);
        (l > 1e-3).then(|| ((dx / l, dy / l), l / 0.1 / self.r_px))
    }

    /// The angle of the ring's point nearest to stage pixel `at`.
    pub fn nearest(&self, at: Pixel) -> f32 {
        let d = |p: &Option<(Pixel, bool)>| match p {
            // (Of two as near, the one on the near half.)
            Some((p, near)) => dist(*p, at) + if *near { 0.0 } else { 2.0 },
            None => f32::INFINITY,
        };
        let i = (0..self.arc.len())
            .min_by(|&a, &b| d(&self.arc[a]).total_cmp(&d(&self.arc[b])))
            .unwrap_or(0);
        i as f32 / ARC as f32 * std::f32::consts::TAU
    }

    /// Where its point at `angle` is on the stage.
    pub fn at(&self, cam: &Camera, angle: f32) -> Option<Pixel> {
        Lens::new(cam).pixel(self.point(angle))
    }

    /// Where its name goes: its front.
    pub fn label_at(&self) -> Option<Pixel> {
        self.ellipse_at(self.front)
    }

    /// How far stage pixel `at` is from its near half, and from its far one.
    fn distance(&self, at: Pixel) -> (f32, f32) {
        let mut d = (f32::INFINITY, f32::INFINITY);
        for w in self.arc.windows(2) {
            if let (Some((a, n)), Some((b, m))) = (w[0], w[1]) {
                let to = to_segment(at, a, b);
                if n && m {
                    d.0 = d.0.min(to);
                } else {
                    d.1 = d.1.min(to);
                }
            }
        }
        d
    }
}

/// A ring facing the camera more than this has its arrows at its top.
const FACING: f32 = 0.6;

fn dist(a: Pixel, b: Pixel) -> f32 {
    (a.0 - b.0).hypot(a.1 - b.1)
}

fn to_segment(p: Pixel, a: Pixel, b: Pixel) -> f32 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let l = dx * dx + dy * dy;
    let t = match l > 0.0 {
        true => (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / l).clamp(0.0, 1.0),
        false => 0.0,
    };
    dist(p, (a.0 + dx * t, a.1 + dy * t))
}

/// A handle that is pulled away from the centre to grow.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Handle {
    pub grab: Grab,
    pub at: Pixel,
    /// The way it is pulled, a unit vector.
    pub out: Pixel,
    /// How far from the centre it is: pulled as far again, the actor is twice as large.
    pub len: f32,
}

/// The handles of a transform tool over an actor.
#[derive(Debug, Clone, PartialEq)]
pub struct Gizmo {
    pub kind: Kind,
    /// The point that stays where it is, on the stage.
    pub pivot: Pixel,
    /// All three for a rotation (the tool's own last), so each can be taken hold of.
    pub rings: Vec<Ring>,
    /// The size frame: left, top, right, bottom.
    frame: [f32; 4],
    pub handles: Vec<Handle>,
}

impl Gizmo {
    /// The handles of `kind` over an actor posed as `a`. `turn` is what rotations turn
    /// about, `body` the actor's own axes (which a stretch goes along); `reach`, if
    /// given, is as at the press of a rotation. None where the actor's centre is behind the
    /// camera, or its axes are no use.
    pub fn new(
        kind: Kind,
        a: &ActorFrame,
        turn: &Mat34,
        body: &Mat34,
        reach: Option<&Reach>,
        cam: &Camera,
    ) -> Option<Gizmo> {
        let sound = |m: &Mat34| {
            let d = m.determinant().abs();
            m.m.iter().flatten().all(|v| v.is_finite()) && (0.5..2.0).contains(&d)
        };
        if !sound(turn) || !sound(body) {
            return None;
        }
        let lens = Lens::new(cam);
        let (pivot, _) = lens.at(a.root.translation_part())?;
        let mut g = Gizmo {
            kind,
            pivot,
            rings: Vec::new(),
            frame: [0.0; 4],
            handles: Vec::new(),
        };
        match kind.axis() {
            Some(own) => {
                let made;
                let reach = match reach {
                    Some(r) => r,
                    None => {
                        made = Reach::of(a, turn);
                        &made
                    }
                };
                for axis in [(own + 1) % 3, (own + 2) % 3, own] {
                    g.rings.extend(Ring::new(&lens, turn, reach, axis));
                }
                if g.rings.last().is_none_or(|r| r.axis != own) {
                    return None;
                }
            }
            None if kind == Kind::Size => g.size_frame(&lens, a),
            None => g.stretch_knob(&lens, body, &Reach::of(a, body)),
        }
        Some(g)
    }

    /// A frame round what shows of the actor, on the picture and large enough to take
    /// hold of.
    fn size_frame(&mut self, lens: &Lens, a: &ActorFrame) {
        let mut f = [
            f32::INFINITY,
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::NEG_INFINITY,
        ];
        for p in points(a).flat_map(|(m, pts)| pts.map(move |p| m.transform_point(p))) {
            if let Some((x, y)) = lens.pixel(p) {
                f = [f[0].min(x), f[1].min(y), f[2].max(x), f[3].max(y)];
            }
        }
        if f[0] > f[2] {
            f = [self.pivot.0, self.pivot.1, self.pivot.0, self.pivot.1];
        }
        let fit = |lo: f32, hi: f32, max: f32| {
            let (lo, hi) = (lo - 6.0, hi + 6.0);
            let grow = ((FRAME_PX - (hi - lo)) / 2.0).max(0.0);
            let (first, last) = (INSET, max - INSET);
            let lo = (lo - grow).clamp(first, last - FRAME_PX);
            let hi = (hi + grow).clamp(lo + FRAME_PX, last);
            (lo, hi)
        };
        let (l, r) = fit(f[0], f[2], STAGE.0 as f32);
        let (t, b) = fit(f[1], f[3], STAGE.1 as f32);
        self.frame = [l, t, r, b];
        let middle = ((l + r) / 2.0, (t + b) / 2.0);
        for (i, at) in [(l, t), (r, t), (r, b), (l, b)].into_iter().enumerate() {
            let out = (at.0 - middle.0, at.1 - middle.1);
            // Away from the point that stays, so the corner goes with the pointer; unless
            // that isn't outward (the point is off the picture).
            let away = (at.0 - self.pivot.0, at.1 - self.pivot.1);
            let way = if away.0 * out.0 + away.1 * out.1 > 0.0 && away.0 * out.0 > 0.0 {
                away
            } else {
                out
            };
            let len = way.0.hypot(way.1).max(1.0);
            self.handles.push(Handle {
                grab: Grab::Corner(i),
                at,
                out: (way.0 / len, way.1 / len),
                len: len.max(30.0),
            });
        }
    }

    /// A knob beyond the end of the actor's own upright axis.
    fn stretch_knob(&mut self, lens: &Lens, body: &Mat34, reach: &Reach) {
        let c = body.translation_part();
        // (An actor built around its centre, or below it, has its knob at the far end.)
        let far = if reach.hi[1] >= -reach.lo[1] {
            reach.hi[1]
        } else {
            reach.lo[1]
        };
        let end = lens.pixel(c + body.row(1) * far);
        let d = end.map_or((0.0, 0.0), |e| (e.0 - self.pivot.0, e.1 - self.pivot.1));
        let l = d.0.hypot(d.1);
        // Seen along the axis, up is up.
        let out = if l > 8.0 {
            (d.0 / l, d.1 / l)
        } else {
            (0.0, -1.0)
        };
        let to = (l + KNOB_PX.1).max(KNOB_PX.0);
        let (w, h) = (STAGE.0 as f32, STAGE.1 as f32);
        self.handles.push(Handle {
            grab: Grab::Knob,
            at: (
                (self.pivot.0 + out.0 * to).clamp(INSET + 8.0, w - INSET - 8.0),
                (self.pivot.1 + out.1 * to).clamp(INSET + 8.0, h - INSET - 8.0),
            ),
            out,
            len: l.max(30.0),
        });
    }

    /// The tool's own ring.
    pub fn ring(&self) -> Option<&Ring> {
        self.rings.last()
    }

    /// What a press at stage pixel `at` takes hold of: the tool's own handle within
    /// `slack` pixels, else another ring a little nearer.
    pub fn hit(&self, at: Pixel, slack: f32) -> Option<Grab> {
        if let Some(h) = (self.handles.iter())
            .filter(|h| dist(h.at, at) <= slack * 1.3)
            .min_by(|a, b| dist(a.at, at).total_cmp(&dist(b.at, at)))
        {
            return Some(h.grab);
        }
        let (own, others) = self.rings.split_last()?;
        let (near, far) = own.distance(at);
        if near.min(far) <= slack {
            return Some(Grab::Ring(own.axis));
        }
        others
            .iter()
            .filter(|r| r.distance(at).0 <= slack * 0.6)
            .min_by(|a, b| a.distance(at).0.total_cmp(&b.distance(at).0))
            .map(|r| Grab::Ring(r.axis))
    }

    /// The drawing, `k` points a stage pixel. `hot` is under the pointer or held;
    /// `sweep` is how far a drag has turned the ring, from which angle.
    pub fn shape(&self, k: f32, hot: Option<Grab>, sweep: Option<(f32, f32)>) -> Shape {
        let mut s = Shape::new();
        let pt = |p: Pixel| [p.0 * k, p.1 * k];
        match self.rings.split_last() {
            Some((own, others)) => {
                // Held, only the one that turns.
                for r in others.iter().filter(|_| sweep.is_none()) {
                    let hot = hot == Some(Grab::Ring(r.axis));
                    s = r.draw(s, k, if hot { Look::Hot } else { Look::Faint });
                }
                if let Some(turned) = sweep {
                    s = own.draw_sweep(s, k, turned);
                }
                let hot = hot == Some(Grab::Ring(own.axis));
                s = own.draw_axis(s, k);
                s = own.draw(s, k, if hot { Look::Held } else { Look::Own });
                s = own.draw_arrows(s, k);
                let c = pt(own.centre_px);
                s = dot(s, c, 5.0, DARK);
                dot(s, c, 3.2, Color::WHITE)
            }
            None if self.kind == Kind::Size => {
                let [l, t, r, b] = self.frame;
                let pts = [(l, t), (r, t), (r, b), (l, b)].map(pt).to_vec();
                let color = self.kind.color();
                s = s.stroke_with(pts.clone(), true, 3.5, LineCap::Butt, DARK);
                s = s.stroke_with(pts, true, 1.5, LineCap::Butt, color);
                for h in &self.handles {
                    let [x, y] = pt(h.at);
                    let half = if hot == Some(h.grab) { 8.0 } else { 6.0 };
                    let sq = |g: f32| {
                        [
                            x - half - g,
                            y - half - g,
                            2.0 * (half + g),
                            2.0 * (half + g),
                        ]
                    };
                    s = s.rounded_rect(sq(2.0), 3.0, DARK);
                    s = s.rounded_rect(sq(0.0), 2.0, ink(color, hot == Some(h.grab)));
                }
                s
            }
            None => {
                let color = self.kind.color();
                for h in &self.handles {
                    let hot = hot == Some(h.grab);
                    let (a, b) = (pt(self.pivot), pt(h.at));
                    s = s.line(a, b, 5.0, LineCap::Round, DARK);
                    s = s.line(a, b, 2.5, LineCap::Round, color);
                    s = dot(s, a, 5.0, DARK);
                    s = dot(s, a, 3.2, Color::WHITE);
                    // An arrow either way: out is taller, in is flatter.
                    for way in [1.0, -1.0] {
                        let d = [h.out.0 * way, h.out.1 * way];
                        let at = [b[0] + d[0] * 12.0, b[1] + d[1] * 12.0];
                        s = arrow(s, at, d, 8.0, color);
                    }
                    s = dot(s, b, if hot { 10.5 } else { 9.0 }, DARK);
                    s = dot(s, b, if hot { 8.5 } else { 7.0 }, ink(color, hot));
                }
                s
            }
        }
    }
}

/// The dark edge of every line, so it shows on a light set too.
const DARK: Color = Color {
    r: 0.004,
    g: 0.005,
    b: 0.008,
    a: 1.0,
};

/// How a ring is drawn: another axis's, that under the pointer, the tool's own, and that
/// held or under the pointer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Look {
    Faint,
    Hot,
    Own,
    Held,
}

fn ink(c: Color, hot: bool) -> Color {
    if hot { c.mix(Color::WHITE, 0.45) } else { c }
}

fn dot(s: Shape, [x, y]: [f32; 2], r: f32, c: Color) -> Shape {
    s.rounded_rect([x - r, y - r, 2.0 * r, 2.0 * r], r, c)
}

/// An arrow head at `at`, pointing along the unit vector `d`.
fn arrow(s: Shape, at: [f32; 2], d: [f32; 2], size: f32, c: Color) -> Shape {
    let tip = |g: f32| {
        let (l, w) = (size + g * 1.6, size * 0.72 + g);
        vec![
            [at[0] + d[0] * l, at[1] + d[1] * l],
            [at[0] - d[0] * g - d[1] * w, at[1] - d[1] * g + d[0] * w],
            [at[0] - d[0] * g + d[1] * w, at[1] - d[1] * g - d[0] * w],
        ]
    };
    s.fill(tip(1.8), DARK).fill(tip(0.0), c)
}

impl Ring {
    /// The half that is near (or far) in runs of points.
    fn runs(&self, near: bool, k: f32) -> Vec<Vec<[f32; 2]>> {
        let mut out = vec![Vec::new()];
        for w in self.arc.windows(2) {
            if let (Some((a, n)), Some((b, m))) = (w[0], w[1])
                && (n && m) == near
            {
                let run = out.last_mut().expect("one always");
                if run.is_empty() {
                    run.push([a.0 * k, a.1 * k]);
                }
                run.push([b.0 * k, b.1 * k]);
            } else if out.last().is_some_and(|r| !r.is_empty()) {
                out.push(Vec::new());
            }
        }
        out
    }

    fn draw(&self, mut s: Shape, k: f32, look: Look) -> Shape {
        let color = Kind::of_axis(self.axis).color();
        let dim = color.mix(Color::BLACK, 0.55);
        let faint = color.mix(Color::BLACK, 0.25);
        let (near, far) = match look {
            Look::Faint => ((1.75, faint), (1.0, dim)),
            Look::Hot => ((3.0, ink(color, true)), (1.5, dim)),
            Look::Own => ((3.5, color), (2.0, dim)),
            Look::Held => ((4.5, ink(color, true)), (2.5, dim)),
        };
        let edge = if look == Look::Faint { 0.0 } else { 2.5 };
        for (half, (w, c)) in [(false, far), (true, near)] {
            for run in self.runs(half, k) {
                if edge > 0.0 {
                    s = s.stroke(run.clone(), w + edge, DARK);
                }
                s = s.stroke(run, w, c);
            }
        }
        s
    }

    /// The line the actor turns about, its far end dimmer.
    fn draw_axis(&self, mut s: Shape, k: f32) -> Shape {
        let c = self.centre_px;
        let color = Kind::of_axis(self.axis).color();
        let mut ends = self.line;
        ends.sort_by_key(|e| e.is_some_and(|e| e.1));
        for (end, near) in ends.into_iter().flatten() {
            let (a, b) = ([c.0 * k, c.1 * k], [end.0 * k, end.1 * k]);
            let c = if near {
                Color::WHITE
            } else {
                color.mix(Color::BLACK, 0.25)
            };
            s = s.line(a, b, 4.5, LineCap::Round, DARK);
            s = s.line(a, b, 2.0, LineCap::Round, c);
            s = dot(s, b, 4.5, DARK);
            s = dot(s, b, 3.0, c);
        }
        s
    }

    /// An arrow each way round, beside the front.
    fn draw_arrows(&self, mut s: Shape, k: f32) -> Shape {
        let color = Kind::of_axis(self.axis).color();
        for way in [1.0f32, -1.0] {
            // (Farther round where it is seen more edge on, so both are on the stage.)
            let i = |a: f32| {
                let n = (self.front + a * way) / std::f32::consts::TAU * ARC as f32;
                n.round().rem_euclid(ARC as f32) as usize
            };
            let (Some((a, _)), Some((b, _))) = (self.arc[i(0.55)], self.arc[i(0.8)]) else {
                continue;
            };
            let l = dist(a, b);
            if l > 1e-3 {
                let d = [(b.0 - a.0) / l, (b.1 - a.1) / l];
                s = arrow(s, [a.0 * k, a.1 * k], d, 11.0, color);
            }
        }
        s
    }

    /// What a drag has turned: the slice of the ring from where it began.
    fn draw_sweep(&self, mut s: Shape, k: f32, (from, by): (f32, f32)) -> Shape {
        let color = Kind::of_axis(self.axis).color();
        let by = by.clamp(-std::f32::consts::TAU, std::f32::consts::TAU);
        let c = [self.centre_px.0 * k, self.centre_px.1 * k];
        let at = |a: f32| {
            let p = self.ellipse_at(a)?;
            Some([p.0 * k, p.1 * k])
        };
        if self.facing > 0.12 && by.abs() > 0.02 {
            let n = (by.abs() / 0.1).ceil() as usize;
            let mut fan = vec![c];
            fan.extend((0..=n).filter_map(|i| at(from + by * i as f32 / n as f32)));
            s = s.fill(fan, color.alpha(0.3));
        }
        for (a, w) in [(from, 1.5), (from + by, 3.0)] {
            if let Some(p) = at(a) {
                s = s.line(c, p, w + 2.0, LineCap::Round, DARK);
                s = s.line(c, p, w, LineCap::Round, color);
            }
        }
        s
    }

    /// The ring's point at `angle` on the stage, between those worked out.
    fn ellipse_at(&self, angle: f32) -> Option<Pixel> {
        let i = (angle / std::f32::consts::TAU).rem_euclid(1.0) * ARC as f32;
        let (a, t) = (i.floor(), i.fract());
        let (p, _) = (*self.arc.get(a as usize)?)?;
        let (q, _) = (*self.arc.get((a as usize + 1).min(ARC))?)?;
        Some((p.0 + (q.0 - p.0) * t, p.1 + (q.1 - p.1) * t))
    }
}
