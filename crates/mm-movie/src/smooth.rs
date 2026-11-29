//! Smooth motion: in-between pictures for 3DMM's 6 frames a second, and the mapping of the
//! played pictures (whose durations vary) onto a constant output frame rate.
//!
//! 3DMM moves everything in steps of 1/6 s. [`StepBlend`] blends two consecutive
//! [`FrameState`]s at any fraction of the step; [`Sampler`] turns a sequence of pictures
//! into output frames at a fixed rate, each an exact picture, a blend, a transition picture
//! or black. See `docs/export.md`.
//!
//! # What is blended
//!
//! Per actor, the body's root matrix and every part's **local** matrix (relative to its
//! parent part, the root for top-level parts) are decomposed into translation, rotation
//! (a unit quaternion), per-axis scale and the residual the three leave (shear, as in
//! squash-and-stretch cels); translation and residual are interpolated linearly, rotation
//! by spherical interpolation on the shorter arc, scale geometrically (linearly when the
//! sign flips or a scale is 0). The blended locals are then composed down the body's
//! hierarchy (`world = local · parent world`), the way `BODY` does. Blending the world
//! matrices independently instead would move each part's origin on a straight line while
//! its parent turns, so a forearm would slide off the elbow in the middle of a swing;
//! composing blended locals keeps every joint where its parent puts it.
//!
//! # What is not blended
//!
//! A step is held (the earlier picture stays up until the later one, as 3DMM shows it)
//! when anything other than the actors' poses changes between the two pictures: a camera
//! change, a scene change or transition, a text box change (including credits scrolling), a
//! pause (time, click or sound), a picture held longer or shorter than one frame period,
//! an actor entering or leaving, or a body whose parts differ. Within a blended step:
//!
//! * an actor whose root jumps further than its route step allows (a teleport: a new
//!   subroute, a large `Move`) is held;
//! * a part whose rotation turns more than [`SmoothOptions::max_turn_deg`] in the step
//!   keeps its earlier matrix (a flip is not a motion);
//! * a part that changes model or material (a new hand shape, a costume change) keeps
//!   its earlier model and material until the later picture; its matrix is still blended
//!   so it stays attached.
//!
//! The exact pictures are never recomputed: an output frame at a picture's own time is
//! that [`FrameState`], unchanged, so at 24 fps (4 × 6) every fourth frame of a step is
//! bit-identical to the unsmoothed render.

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use mm_image::RgbaImage;
use mm_math::{Mat34, Vec3};

use crate::file::Transition;
use crate::play::{ActorFrame, FRAME_MS, FramePart, FrameState, PartMaterial, ShotKind};

/// Tuning of [`Blender`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SmoothOptions {
    /// A part (or root) turning more than this in one step is not blended (degrees).
    pub max_turn_deg: f64,
    /// A root moving more than this many route steps in one step is a teleport...
    pub teleport_steps: f32,
    /// ...unless it moves less than this fraction of the actor's size...
    pub teleport_size: f32,
    /// ...or less than this many times its previous step's movement (actors moved by
    /// per-frame `Move` events have no route step).
    pub teleport_repeat: f32,
}

impl Default for SmoothOptions {
    fn default() -> Self {
        SmoothOptions {
            max_turn_deg: 115.0,
            teleport_steps: 1.5,
            teleport_size: 0.5,
            teleport_repeat: 3.0,
        }
    }
}

/// Why a step is not blended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Hold {
    /// The next picture is not a movie frame (text change, credits scrolling).
    NotFrame,
    /// The next picture comes in with a transition (a new scene).
    Transition,
    /// The picture has a pause.
    Pause,
    /// The picture is not up for exactly one frame period.
    Duration,
    /// Scene, background or camera change.
    Camera,
    /// Text boxes change.
    Text,
    /// Actors enter, leave, or their bodies differ.
    Cast,
    /// Poses were not computed.
    Unposed,
}

impl Hold {
    /// Short description.
    pub fn name(self) -> &'static str {
        match self {
            Hold::NotFrame => "text or scroll picture",
            Hold::Transition => "transition",
            Hold::Pause => "pause",
            Hold::Duration => "not one frame period",
            Hold::Camera => "camera or scene change",
            Hold::Text => "text box change",
            Hold::Cast => "actor enters or leaves",
            Hold::Unposed => "not posed",
        }
    }
}

// ---- decomposition --------------------------------------------------------------------

/// A transform as translation, rotation, scale and the residual of the linear part.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Xf {
    t: [f64; 3],
    /// Unit quaternion (x, y, z, w).
    q: [f64; 4],
    s: [f64; 3],
    /// Linear part minus `R·S` (row-major, BRender rows).
    res: [f64; 9],
}

/// BRender rows from a rotation and per-row scale: row `j` is column `j` of `R` times
/// `s[j]` (`v · M` row-vector convention).
fn linear_from(q: [f64; 4], s: [f64; 3]) -> [f64; 9] {
    let [x, y, z, w] = q;
    let r = [
        [
            1.0 - 2.0 * (y * y + z * z),
            2.0 * (x * y - w * z),
            2.0 * (x * z + w * y),
        ],
        [
            2.0 * (x * y + w * z),
            1.0 - 2.0 * (x * x + z * z),
            2.0 * (y * z - w * x),
        ],
        [
            2.0 * (x * z - w * y),
            2.0 * (y * z + w * x),
            1.0 - 2.0 * (x * x + y * y),
        ],
    ];
    let mut m = [0.0; 9];
    for j in 0..3 {
        for i in 0..3 {
            m[j * 3 + i] = r[i][j] * s[j];
        }
    }
    m
}

fn decompose(m: &Mat34) -> Xf {
    let mut l = [0.0f64; 9];
    for j in 0..3 {
        for i in 0..3 {
            l[j * 3 + i] = f64::from(m.m[j][i]);
        }
    }
    let mut s = [0.0f64; 3];
    for j in 0..3 {
        s[j] = (l[j * 3] * l[j * 3] + l[j * 3 + 1] * l[j * 3 + 1] + l[j * 3 + 2] * l[j * 3 + 2])
            .sqrt();
    }
    let det = l[0] * (l[4] * l[8] - l[5] * l[7]) - l[1] * (l[3] * l[8] - l[5] * l[6])
        + l[2] * (l[3] * l[7] - l[4] * l[6]);
    if det < 0.0 {
        s[0] = -s[0];
    }
    // r[i][j] = column-vector rotation matrix.
    let mut r = [[0.0f64; 3]; 3];
    for j in 0..3 {
        for (i, ri) in r.iter_mut().enumerate() {
            ri[j] = if s[j] != 0.0 {
                l[j * 3 + i] / s[j]
            } else if i == j {
                1.0
            } else {
                0.0
            };
        }
    }
    let tr = r[0][0] + r[1][1] + r[2][2];
    let mut q = if tr > 0.0 {
        let k = 0.5 / (tr + 1.0).sqrt();
        [
            (r[2][1] - r[1][2]) * k,
            (r[0][2] - r[2][0]) * k,
            (r[1][0] - r[0][1]) * k,
            0.25 / k,
        ]
    } else if r[0][0] > r[1][1] && r[0][0] > r[2][2] {
        let k = 2.0 * (1.0 + r[0][0] - r[1][1] - r[2][2]).max(0.0).sqrt();
        [
            0.25 * k,
            (r[0][1] + r[1][0]) / k,
            (r[0][2] + r[2][0]) / k,
            (r[2][1] - r[1][2]) / k,
        ]
    } else if r[1][1] > r[2][2] {
        let k = 2.0 * (1.0 + r[1][1] - r[0][0] - r[2][2]).max(0.0).sqrt();
        [
            (r[0][1] + r[1][0]) / k,
            0.25 * k,
            (r[1][2] + r[2][1]) / k,
            (r[0][2] - r[2][0]) / k,
        ]
    } else {
        let k = 2.0 * (1.0 + r[2][2] - r[0][0] - r[1][1]).max(0.0).sqrt();
        [
            (r[0][2] + r[2][0]) / k,
            (r[1][2] + r[2][1]) / k,
            0.25 * k,
            (r[1][0] - r[0][1]) / k,
        ]
    };
    let n = q.iter().map(|v| v * v).sum::<f64>().sqrt();
    if n > 0.0 && n.is_finite() {
        q.iter_mut().for_each(|v| *v /= n);
    } else {
        q = [0.0, 0.0, 0.0, 1.0];
    }
    let rs = linear_from(q, s);
    let mut res = [0.0; 9];
    for i in 0..9 {
        res[i] = l[i] - rs[i];
    }
    Xf {
        t: [
            f64::from(m.m[3][0]),
            f64::from(m.m[3][1]),
            f64::from(m.m[3][2]),
        ],
        q,
        s,
        res,
    }
}

fn compose(x: &Xf) -> Mat34 {
    let rs = linear_from(x.q, x.s);
    let mut m = Mat34::IDENTITY;
    for j in 0..3 {
        for i in 0..3 {
            m.m[j][i] = (rs[j * 3 + i] + x.res[j * 3 + i]) as f32;
        }
        m.m[3][j] = x.t[j] as f32;
    }
    m
}

/// A pair of decomposed transforms ready to blend.
#[derive(Debug, Clone, Copy)]
struct XfPair {
    a: Xf,
    /// `b` with its quaternion on `a`'s hemisphere (shortest arc).
    b: Xf,
    /// Half the turn between them (radians).
    half_angle: f64,
}

impl XfPair {
    fn new(a: &Mat34, b: &Mat34) -> XfPair {
        let a = decompose(a);
        let mut b = decompose(b);
        let mut dot: f64 = (0..4).map(|i| a.q[i] * b.q[i]).sum();
        if dot < 0.0 {
            dot = -dot;
            b.q.iter_mut().for_each(|v| *v = -*v);
        }
        XfPair {
            a,
            b,
            half_angle: dot.min(1.0).acos(),
        }
    }

    /// The turn between the two, in degrees.
    fn turn_deg(&self) -> f64 {
        (2.0 * self.half_angle).to_degrees()
    }

    fn at(&self, u: f64) -> Mat34 {
        let (a, b) = (&self.a, &self.b);
        let lerp = |x: f64, y: f64| x + (y - x) * u;
        let ang = self.half_angle;
        let (wa, wb) = if ang < 1e-6 {
            (1.0 - u, u)
        } else {
            let sn = ang.sin();
            (((1.0 - u) * ang).sin() / sn, (u * ang).sin() / sn)
        };
        let mut q = [0.0; 4];
        for i in 0..4 {
            q[i] = wa * a.q[i] + wb * b.q[i];
        }
        let n = q.iter().map(|v| v * v).sum::<f64>().sqrt();
        if n > 0.0 {
            q.iter_mut().for_each(|v| *v /= n);
        }
        let mut s = [0.0; 3];
        for i in 0..3 {
            let (x, y) = (a.s[i], b.s[i]);
            s[i] = if x != 0.0 && y != 0.0 && (x > 0.0) == (y > 0.0) {
                x.signum() * (lerp(x.abs().ln(), y.abs().ln())).exp()
            } else {
                lerp(x, y)
            };
        }
        let mut res = [0.0; 9];
        for i in 0..9 {
            res[i] = lerp(a.res[i], b.res[i]);
        }
        compose(&Xf {
            t: [
                lerp(a.t[0], b.t[0]),
                lerp(a.t[1], b.t[1]),
                lerp(a.t[2], b.t[2]),
            ],
            q,
            s,
            res,
        })
    }
}

// ---- planning a step ------------------------------------------------------------------

fn same_material(a: &PartMaterial, b: &PartMaterial) -> bool {
    match (a, b) {
        (PartMaterial::None, PartMaterial::None) => true,
        (
            PartMaterial::Custom { cmid, index },
            PartMaterial::Custom {
                cmid: c2,
                index: i2,
            },
        ) => cmid == c2 && index == i2,
        (PartMaterial::Generic(x), PartMaterial::Generic(y)) => Arc::ptr_eq(x, y),
        (
            PartMaterial::Solid { base, range },
            PartMaterial::Solid {
                base: b2,
                range: r2,
            },
        ) => base == b2 && range == r2,
        _ => false,
    }
}

#[derive(Debug, Clone)]
enum PartPlan {
    /// Blend the local matrix (`parent` posed: compose under it).
    Local(XfPair),
    /// Blend the world matrix (the parent part is not drawn, so there is nothing to
    /// compose under).
    World(XfPair),
    /// Keep the earlier picture's local matrix (composed under the blended parent).
    HoldLocal,
}

#[derive(Debug, Clone)]
enum ActorPlan {
    Hold,
    Blend {
        root: Box<XfPair>,
        parts: Vec<PartPlan>,
        /// The posed index of each part's parent (by part number), if posed.
        parent_slot: Vec<Option<usize>>,
    },
}

/// What happened to a step's actors (for reports).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StepStats {
    pub actors_blended: u32,
    pub actors_teleported: u32,
    pub parts_snapped: u32,
    pub parts_swapped: u32,
}

/// Two consecutive pictures and how to blend them.
#[derive(Debug, Clone)]
pub struct StepBlend {
    pub a: Arc<FrameState>,
    pub b: Arc<FrameState>,
    actors: Vec<ActorPlan>,
    pub stats: StepStats,
}

/// The world-space size of an actor (diagonal of its parts' bounds), 0 if unknown.
fn actor_size(a: &ActorFrame) -> f32 {
    let mut lo = Vec3::new(f32::MAX, f32::MAX, f32::MAX);
    let mut hi = Vec3::new(f32::MIN, f32::MIN, f32::MIN);
    let mut any = false;
    for p in &a.parts {
        let Some(m) = a.body.model(p.model) else {
            continue;
        };
        let mut mlo = [i32::MAX; 3];
        let mut mhi = [i32::MIN; 3];
        for v in &m.vertices {
            for k in 0..3 {
                mlo[k] = mlo[k].min(v.position[k]);
                mhi[k] = mhi[k].max(v.position[k]);
            }
        }
        if m.vertices.is_empty() {
            continue;
        }
        let f = |v: i32| v as f32 / 65536.0;
        for c in 0..8 {
            let pick = |k: usize| {
                if c & (1 << k) != 0 {
                    f(mhi[k])
                } else {
                    f(mlo[k])
                }
            };
            let w = p
                .world
                .transform_point(Vec3::new(pick(0), pick(1), pick(2)));
            lo = Vec3::new(lo.x.min(w.x), lo.y.min(w.y), lo.z.min(w.z));
            hi = Vec3::new(hi.x.max(w.x), hi.y.max(w.y), hi.z.max(w.z));
            any = true;
        }
    }
    if any { (hi - lo).length() } else { 0.0 }
}

/// Plans steps, remembering how far each actor moved in the previous one.
#[derive(Debug, Clone, Default)]
pub struct Blender {
    pub opts: SmoothOptions,
    /// Root movement of each actor (by arid) in the previous blended step.
    moved: HashMap<i32, f32>,
}

impl Blender {
    pub fn new(opts: SmoothOptions) -> Blender {
        Blender {
            opts,
            moved: HashMap::new(),
        }
    }

    /// Forget the previous step (after a seek).
    pub fn reset(&mut self) {
        self.moved.clear();
    }

    /// Whether `a` may be blended into `b` at all (the picture-level rules).
    pub fn check(a: &FrameState, b: &FrameState) -> Result<(), Hold> {
        if b.kind != ShotKind::Frame {
            return Err(Hold::NotFrame);
        }
        if b.transition.is_some() {
            return Err(Hold::Transition);
        }
        if a.pause.is_some() {
            return Err(Hold::Pause);
        }
        let tr = a.transition.map_or(0.0, |t| t.duration_ms);
        if tr > 0.0 || (a.hold_ms - FRAME_MS).abs() > 0.5 {
            return Err(Hold::Duration);
        }
        if a.scene != b.scene || a.background != b.background || a.camera != b.camera {
            return Err(Hold::Camera);
        }
        if a.text_boxes != b.text_boxes {
            return Err(Hold::Text);
        }
        if !a.posed || !b.posed {
            return Err(Hold::Unposed);
        }
        if a.actors.len() != b.actors.len() {
            return Err(Hold::Cast);
        }
        for (x, y) in a.actors.iter().zip(&b.actors) {
            if x.arid != y.arid
                || !Arc::ptr_eq(&x.body, &y.body)
                || x.parts.len() != y.parts.len()
                || x.parts.iter().zip(&y.parts).any(|(p, q)| p.part != q.part)
            {
                return Err(Hold::Cast);
            }
        }
        Ok(())
    }

    /// Plan the step from `a` to `b` (consecutive pictures), or say why it is held.
    pub fn plan(&mut self, a: Arc<FrameState>, b: Arc<FrameState>) -> Result<StepBlend, Hold> {
        if let Err(h) = Self::check(&a, &b) {
            if h != Hold::Duration && h != Hold::Pause {
                self.moved.clear();
            }
            return Err(h);
        }
        let max_turn = self.opts.max_turn_deg;
        let mut stats = StepStats::default();
        let mut actors = Vec::with_capacity(a.actors.len());
        let mut moved = HashMap::new();
        for (x, y) in a.actors.iter().zip(&b.actors) {
            let d = (y.root.translation_part() - x.root.translation_part()).length();
            moved.insert(x.arid, d);
            let prev = self.moved.get(&x.arid).copied().unwrap_or(0.0);
            let step = x.step.max(y.step);
            let limit = (self.opts.teleport_steps * step)
                .max(self.opts.teleport_size * actor_size(x))
                .max(self.opts.teleport_repeat * prev);
            let root = XfPair::new(&x.root, &y.root);
            if !d.is_finite() || d > limit + 1e-4 || root.turn_deg() > max_turn {
                stats.actors_teleported += 1;
                actors.push(ActorPlan::Hold);
                continue;
            }
            let parents = &x.body.template.parents;
            let mut slot_of: HashMap<usize, usize> = HashMap::new();
            for (i, p) in x.parts.iter().enumerate() {
                slot_of.insert(p.part, i);
            }
            let parent_slot: Vec<Option<usize>> = x
                .parts
                .iter()
                .map(|p| {
                    let par = usize::try_from(*parents.get(p.part)?).ok()?;
                    slot_of.get(&par).copied()
                })
                .collect();
            let parts = x
                .parts
                .iter()
                .zip(&y.parts)
                .enumerate()
                .map(|(i, (p, q))| {
                    if p.model != q.model || !same_material(&p.material, &q.material) {
                        stats.parts_swapped += 1;
                    }
                    let top = parents.get(p.part).is_none_or(|&v| v < 0);
                    let pair = if top || parent_slot[i].is_some() {
                        XfPair::new(&p.local, &q.local)
                    } else {
                        XfPair::new(&p.world, &q.world)
                    };
                    if pair.turn_deg() > max_turn {
                        stats.parts_snapped += 1;
                        return PartPlan::HoldLocal;
                    }
                    if top || parent_slot[i].is_some() {
                        PartPlan::Local(pair)
                    } else {
                        PartPlan::World(pair)
                    }
                })
                .collect();
            stats.actors_blended += 1;
            actors.push(ActorPlan::Blend {
                root: Box::new(root),
                parts,
                parent_slot,
            });
        }
        self.moved = moved;
        Ok(StepBlend {
            a,
            b,
            actors,
            stats,
        })
    }
}

impl StepBlend {
    /// The picture at fraction `u` (0..1) of the step: `a` with the actors' poses
    /// blended. At `u = 0` this is `a` itself; callers that need `a` bit for bit use
    /// `a` (see [`Sampler`]). The result carries no sound events.
    pub fn at(&self, u: f64) -> FrameState {
        let u = u.clamp(0.0, 1.0);
        let a = &*self.a;
        let actors = a
            .actors
            .iter()
            .zip(&self.actors)
            .map(|(x, plan)| match plan {
                ActorPlan::Hold => x.clone(),
                ActorPlan::Blend {
                    root,
                    parts,
                    parent_slot,
                } => {
                    let root_m = root.at(u);
                    let mut world: Vec<Mat34> = Vec::with_capacity(x.parts.len());
                    let mut out: Vec<FramePart> = Vec::with_capacity(x.parts.len());
                    // Parts come in BRender's drawing order, a pre-order walk: parents
                    // before their children.
                    for (i, (p, plan)) in x.parts.iter().zip(parts).enumerate() {
                        let parent = parent_slot[i]
                            .and_then(|s| world.get(s).copied())
                            .unwrap_or(root_m);
                        let (local, w) = match plan {
                            PartPlan::Local(pair) => {
                                let l = pair.at(u);
                                (l, l.then(&parent))
                            }
                            PartPlan::World(pair) => (p.local, pair.at(u)),
                            PartPlan::HoldLocal => (p.local, p.local.then(&parent)),
                        };
                        world.push(w);
                        out.push(FramePart {
                            local,
                            world: w,
                            ..p.clone()
                        });
                    }
                    // A parent drawn after its child (not a pre-order list) would have
                    // been read before it was computed: recompute those in a second pass.
                    for i in 0..out.len() {
                        if let Some(s) = parent_slot[i]
                            && s > i
                            && !matches!(parts[i], PartPlan::World(_))
                        {
                            out[i].world = out[i].local.then(&out[s].world);
                        }
                    }
                    ActorFrame {
                        root: root_m,
                        parts: out,
                        ..x.clone()
                    }
                }
            })
            .collect();
        FrameState {
            actors,
            sounds_started: Vec::new(),
            sounds_stopped: Vec::new(),
            ..a.clone()
        }
    }
}

// ---- output clock ---------------------------------------------------------------------

/// A picture and, once rendered, its image (shared by the output frames that need it:
/// held frames and the two ends of a transition).
#[derive(Debug)]
pub struct Picture {
    pub state: Arc<FrameState>,
    pub image: OnceLock<RgbaImage>,
}

impl Picture {
    pub fn new(state: Arc<FrameState>) -> Arc<Picture> {
        Arc::new(Picture {
            state,
            image: OnceLock::new(),
        })
    }
}

/// What one output frame shows.
#[derive(Debug, Clone)]
pub enum Shot {
    /// A picture as played (bit-identical to the unsmoothed render).
    Still(Arc<Picture>),
    /// A step blended at `u` (0 < u < 1).
    Blend { step: Arc<StepBlend>, u: f64 },
    /// A dissolve or fade from `from` (black when `None`) to `to`.
    Transition {
        from: Option<Arc<Picture>>,
        to: Arc<Picture>,
        kind: Transition,
        progress: f32,
    },
    /// The screen is black (the `black` transition).
    Black,
}

/// `count` output frames from `first` that all show `shot`.
#[derive(Debug, Clone)]
pub struct OutFrames {
    pub first: u64,
    pub count: u64,
    pub shot: Shot,
}

/// What a [`Sampler`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SampleStats {
    pub pictures: u64,
    pub frames: u64,
    /// Output frames that are exact pictures, blends, transition pictures, black.
    pub still_frames: u64,
    pub blend_frames: u64,
    pub transition_frames: u64,
    pub black_frames: u64,
    /// Steps blended, and steps held by reason.
    pub steps_blended: u64,
    pub held: HashMap<Hold, u64>,
    pub actors_teleported: u64,
    pub parts_snapped: u64,
}

/// The output frame that starts at or covers movie time `ms` (relative to the output's
/// start) at `fps`: `round(ms · fps / 1000)`.
pub fn frame_at(ms: f64, fps: f64) -> i64 {
    (ms * fps / 1000.0).round() as i64
}

/// Maps a sequence of pictures (posed, in play order) to output frames at a constant
/// rate, with smooth motion when a [`Blender`] is given.
///
/// A picture that comes in at `s` ms and lasts until `e` ms (relative to the first
/// picture's time) covers output frames `round(s·fps/1000) .. round(e·fps/1000)`, so
/// rounding never accumulates: the output has `round(total·fps/1000)` frames whatever the
/// pictures' durations, and every picture starts within half an output frame of its
/// exact time. Output frame `k` samples the movie at `k·1000/fps` ms: during a
/// transition that gives its progress (at the frame's end, so the last transition frame
/// is the complete new picture), during a blended step its fraction `u`; `u ≤ 10⁻⁶`
/// (the picture's own time) gives the picture itself.
pub struct Sampler<I: Iterator<Item = FrameState>> {
    src: std::iter::Peekable<I>,
    fps: f64,
    w0: Option<f64>,
    blender: Option<Blender>,
    prev: Option<Arc<Picture>>,
    /// The next picture, already wrapped (lookahead).
    next: Option<Arc<Picture>>,
    out: std::collections::VecDeque<OutFrames>,
    next_frame: i64,
    pub stats: SampleStats,
}

impl<I: Iterator<Item = FrameState>> Sampler<I> {
    /// Output at `fps` from `pictures`; smooth motion if `blender` is `Some`. Times are
    /// relative to the first picture's.
    pub fn new(pictures: I, fps: f64, blender: Option<Blender>) -> Self {
        Sampler {
            src: pictures.peekable(),
            fps: if fps.is_finite() && fps > 0.0 {
                fps
            } else {
                30.0
            },
            w0: None,
            blender,
            prev: None,
            next: None,
            out: std::collections::VecDeque::new(),
            next_frame: 0,
            stats: SampleStats::default(),
        }
    }

    fn take_picture(&mut self) -> Option<Arc<Picture>> {
        if let Some(p) = self.next.take() {
            return Some(p);
        }
        self.src.next().map(|f| Picture::new(Arc::new(f)))
    }

    fn push(&mut self, k: i64, shot: Shot) {
        let k = k.max(0) as u64;
        match &shot {
            Shot::Still(_) => self.stats.still_frames += 1,
            Shot::Blend { .. } => self.stats.blend_frames += 1,
            Shot::Transition { .. } => self.stats.transition_frames += 1,
            Shot::Black => self.stats.black_frames += 1,
        }
        self.stats.frames += 1;
        if let Some(last) = self.out.back_mut()
            && last.first + last.count == k
        {
            let same = match (&last.shot, &shot) {
                (Shot::Still(x), Shot::Still(y)) => Arc::ptr_eq(x, y),
                (Shot::Black, Shot::Black) => true,
                _ => false,
            };
            if same {
                last.count += 1;
                return;
            }
        }
        self.out.push_back(OutFrames {
            first: k,
            count: 1,
            shot,
        });
    }

    /// Lay out the output frames of the next picture.
    fn advance(&mut self) -> bool {
        let Some(p) = self.take_picture() else {
            return false;
        };
        self.stats.pictures += 1;
        let f = p.state.clone();
        let w0 = *self.w0.get_or_insert(f.time_ms);
        let ms = 1000.0 / self.fps;
        let s = f.time_ms - w0;
        let tr = f.transition.map_or(0.0, |t| t.duration_ms.max(0.0));
        let shown = s + tr;
        let e = s + f.duration_ms().max(0.0);
        let k0 = frame_at(s, self.fps).max(self.next_frame);
        let k1 = frame_at(e, self.fps).max(k0);
        // The step to the next picture.
        let step = match self.blender.as_mut() {
            Some(b) if k1 > k0 => {
                if self.next.is_none() {
                    self.next = self.src.next().map(|f| Picture::new(Arc::new(f)));
                }
                match &self.next {
                    Some(n) => match b.plan(f.clone(), n.state.clone()) {
                        Ok(st) => {
                            self.stats.steps_blended += 1;
                            self.stats.actors_teleported += u64::from(st.stats.actors_teleported);
                            self.stats.parts_snapped += u64::from(st.stats.parts_snapped);
                            Some(Arc::new(st))
                        }
                        Err(h) => {
                            *self.stats.held.entry(h).or_default() += 1;
                            None
                        }
                    },
                    None => None,
                }
            }
            _ => None,
        };
        for k in k0..k1 {
            let t = k as f64 * ms;
            if tr > 0.0 && t < shown {
                let kind = f.transition.map_or(Transition::Cut, |t| t.kind);
                match kind {
                    Transition::Dissolve | Transition::FadeToBlack | Transition::FadeToWhite => {
                        let progress = ((t + ms - s) / tr).clamp(0.0, 1.0) as f32;
                        self.push(
                            k,
                            Shot::Transition {
                                from: self.prev.clone(),
                                to: p.clone(),
                                kind,
                                progress,
                            },
                        );
                    }
                    Transition::Black => self.push(k, Shot::Black),
                    _ => self.push(k, Shot::Still(p.clone())),
                }
                continue;
            }
            let span = e - shown;
            match &step {
                Some(st) if span > 0.0 => {
                    let u = (t - shown) / span;
                    if u <= 1e-6 {
                        self.push(k, Shot::Still(p.clone()));
                    } else {
                        self.push(
                            k,
                            Shot::Blend {
                                step: st.clone(),
                                u: u.min(1.0),
                            },
                        );
                    }
                }
                _ => self.push(k, Shot::Still(p.clone())),
            }
        }
        self.next_frame = k1;
        self.prev = Some(p);
        true
    }
}

impl<I: Iterator<Item = FrameState>> Iterator for Sampler<I> {
    type Item = OutFrames;
    fn next(&mut self) -> Option<OutFrames> {
        loop {
            // Keep a run open until the next picture could extend it.
            if self.out.len() > 1 {
                return self.out.pop_front();
            }
            if !self.advance() {
                return self.out.pop_front();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: &Mat34, b: &Mat34, eps: f32) -> bool {
        a.m.iter()
            .flatten()
            .zip(b.m.iter().flatten())
            .all(|(x, y)| (x - y).abs() <= eps * (1.0 + x.abs()))
    }

    #[test]
    fn decompose_round_trips() {
        let ms = [
            Mat34::IDENTITY,
            Mat34::rotate_y(1.0).then(&Mat34::translation(Vec3::new(1.0, 2.0, 3.0))),
            Mat34::scale(Vec3::new(0.25, 4.0, 0.25))
                .then(&Mat34::rotate_x(2.5))
                .then(&Mat34::rotate_z(-0.7)),
            // Shear: a scale between two rotations.
            Mat34::rotate_z(0.4)
                .then(&Mat34::scale(Vec3::new(2.0, 0.5, 1.0)))
                .then(&Mat34::rotate_y(1.1)),
            // Mirror.
            Mat34::scale(Vec3::new(-1.0, 1.0, 1.0)).then(&Mat34::rotate_y(3.0)),
        ];
        for m in &ms {
            let x = compose(&decompose(m));
            assert!(close(m, &x, 1e-5), "{m:?} vs {x:?}");
            let p = XfPair::new(m, m);
            assert!(close(m, &p.at(0.5), 1e-5));
        }
    }

    #[test]
    fn endpoints_and_midpoint() {
        let a = Mat34::rotate_y(0.2).then(&Mat34::translation(Vec3::new(0.0, 0.0, 0.0)));
        let b = Mat34::rotate_y(1.2).then(&Mat34::translation(Vec3::new(2.0, 0.0, 4.0)));
        let p = XfPair::new(&a, &b);
        assert!(close(&p.at(0.0), &a, 1e-5));
        assert!(close(&p.at(1.0), &b, 1e-5));
        let mid = Mat34::rotate_y(0.7).then(&Mat34::translation(Vec3::new(1.0, 0.0, 2.0)));
        assert!(close(&p.at(0.5), &mid, 1e-5));
        assert!((p.turn_deg() - 1.0f64.to_degrees()).abs() < 1e-3);
    }

    #[test]
    fn shortest_arc() {
        // 350° one way is 10° the other.
        let a = Mat34::rotate_y(0.0);
        let b = Mat34::rotate_y(350f32.to_radians());
        let p = XfPair::new(&a, &b);
        assert!((p.turn_deg() - 10.0).abs() < 1e-2);
        assert!(close(
            &p.at(0.5),
            &Mat34::rotate_y(-5f32.to_radians()),
            1e-5
        ));
    }

    #[test]
    fn geometric_scale() {
        let a = Mat34::scale(Vec3::new(1.0, 1.0, 1.0));
        let b = Mat34::scale(Vec3::new(4.0, 4.0, 4.0));
        let m = XfPair::new(&a, &b).at(0.5);
        assert!((m.m[0][0] - 2.0).abs() < 1e-5);
    }

    #[test]
    fn composed_locals_keep_joints() {
        // A two-part arm: the upper arm turns about the shoulder, the forearm hangs at
        // the elbow (1 unit along the upper arm). Blending the locals keeps the elbow on
        // the upper arm's end at every u; blending the world matrices would not.
        let up_a = Mat34::rotate_z(0.0);
        let up_b = Mat34::rotate_z(1.5);
        let fore = Mat34::translation(Vec3::new(1.0, 0.0, 0.0));
        let pu = XfPair::new(&up_a, &up_b);
        let pf = XfPair::new(&fore, &fore);
        for i in 0..=8 {
            let u = f64::from(i) / 8.0;
            let up = pu.at(u);
            let fw = pf.at(u).then(&up);
            let elbow = up.transform_point(Vec3::new(1.0, 0.0, 0.0));
            assert!((fw.translation_part() - elbow).length() < 1e-5);
        }
        // The world-space blend would cut the corner.
        let wa = fore.then(&up_a);
        let wb = fore.then(&up_b);
        let w = XfPair::new(&wa, &wb).at(0.5);
        let elbow = pu.at(0.5).transform_point(Vec3::new(1.0, 0.0, 0.0));
        assert!((w.translation_part() - elbow).length() > 0.1);
    }

    #[test]
    fn frame_mapping_does_not_drift() {
        // 1000 frames of 1/6 s at 24 fps: exactly 4 output frames each.
        let mut k = 0;
        for n in 0..1000 {
            let s = f64::from(n) * FRAME_MS;
            let e = s + FRAME_MS;
            assert_eq!(frame_at(e, 24.0) - frame_at(s, 24.0), 4);
            k += frame_at(e, 24.0) - frame_at(s, 24.0);
        }
        assert_eq!(k, 4000);
    }
}
