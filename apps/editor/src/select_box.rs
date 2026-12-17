//! The box around the selected actor: a 3-D box in the actor's own axes, so it turns,
//! tilts and grows with the actor, fitted to the pose of the picture on the stage, so it
//! follows the arms and legs of an action from cel to cel.
//!
//! `ActorFrame::root` is `ACTR::_MatrixRotUpdate`'s matrix and the position: the
//! template's rest orientation (a quarter turn about y for most templates), then squash
//! and size, then the turns and the direction of the path. The box's axes are the root's
//! without the rest orientation: squash and size come first there, so whatever the
//! template's rest angles, only the turns decide the angles between the axes. Those are
//! right angles as far as the turns' matrices are rotations (the movie's rounded numbers
//! are off by a little; a damaged movie's can be anything, and then the box is slanted).

use mm_image::RgbaImage;
use mm_math::{Mat34, Vec3};
use mm_movie::render::STAGE;
use mm_movie::{ActorFrame, FrameState};
use mm_render::Camera;

/// The near edges.
const NEAR: [u8; 3] = [255, 214, 10];
/// Half mixed with the picture a pixel each side of the near edges, so the yellow reads
/// over a light picture too.
const SHADE: [u8; 3] = [24, 16, 0];
/// The hidden edges' dashes, and the gaps between them.
const FAR: [[u8; 3]; 2] = [[232, 188, 10], SHADE];

/// A box in a frame of its own.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SelectBox {
    /// Box space to the world: axes of length 1, so `min..max` are distances in the world
    /// along them, from the actor's position; or the world's own axes and origin, where
    /// the actor's are no use ([`SelectBox::fit`]).
    frame: Mat34,
    from_world: Mat34,
    min: Vec3,
    max: Vec3,
}

impl SelectBox {
    /// The box around actor `arid` as posed in `f`; `None` if it isn't there or has
    /// nothing to draw.
    pub fn of(f: &FrameState, arid: i32) -> Option<SelectBox> {
        let a = f.actors.iter().find(|a| a.arid == arid)?;
        let rest = a.body.template.header.rest_matrix();
        let axes = rest.inverse().unwrap_or_default().then(&a.root);
        SelectBox::fit(&axes, points(a))
    }

    /// The smallest box along the axes of `axes` around some parts' points: each part's
    /// matrix to the world and its points. Where the axes are no use (an actor squashed
    /// flat, or numbers out of range), along the world's axes.
    fn fit<P, I>(axes: &Mat34, parts: P) -> Option<SelectBox>
    where
        P: Iterator<Item = (Mat34, I)>,
        I: Iterator<Item = Vec3>,
    {
        let (frame, from_world) = unit_axes(axes).unwrap_or_default();
        let mut min = Vec3::new(f32::MAX, f32::MAX, f32::MAX);
        let mut max = Vec3::new(f32::MIN, f32::MIN, f32::MIN);
        for (world, pts) in parts {
            let m = world.then(&from_world);
            for p in pts.map(|p| m.transform_point(p)).filter(|p| finite(*p)) {
                min = Vec3::new(min.x.min(p.x), min.y.min(p.y), min.z.min(p.z));
                max = Vec3::new(max.x.max(p.x), max.y.max(p.y), max.z.max(p.z));
            }
        }
        (min.x <= max.x).then_some(SelectBox {
            frame,
            from_world,
            min,
            max,
        })
    }

    /// Corner `i` in box space: bits 0, 1 and 2 choose the far end along x, y and z.
    fn corner(&self, i: usize) -> Vec3 {
        let pick = |bit: usize, lo, hi| if i & bit == 0 { lo } else { hi };
        Vec3::new(
            pick(1, self.min.x, self.max.x),
            pick(2, self.min.y, self.max.y),
            pick(4, self.min.z, self.max.z),
        )
    }

    /// The middle of the box's top as it shows on the stage, in stage pixels: where a label
    /// goes. None if a corner is behind the camera.
    pub fn crown(&self, cam: &Camera) -> Option<Pixel> {
        let to_view = self.frame.then(&cam.world_to_view());
        let hither = cam.hither.max(MIN_HITHER);
        let (mut left, mut right, mut top) = (f32::INFINITY, f32::NEG_INFINITY, f32::INFINITY);
        for i in 0..8 {
            let p = to_view.transform_point(self.corner(i));
            if !finite(p) || -p.z <= hither {
                return None;
            }
            let (x, y) = cam.project_view(p, STAGE.0, STAGE.1);
            (left, right, top) = (left.min(x), right.max(x), top.min(y));
        }
        Some(((left + right) / 2.0, top))
    }

    /// The edges in front of the camera on the stage, in stage pixels, and whether each
    /// is drawn solid: on a side of the box that faces the camera, or all of them where
    /// the camera is inside the box.
    fn edges(&self, cam: &Camera) -> Vec<(Pixel, Pixel, bool)> {
        // A side faces the camera if the eye is beyond it.
        let eye = self.from_world.transform_point(cam.position()).to_array();
        let (min, max) = (self.min.to_array(), self.max.to_array());
        let faces = |axis: usize, far: bool| match far {
            true => eye[axis] > max[axis],
            false => eye[axis] < min[axis],
        };
        let inside = (0..3).all(|axis| !faces(axis, false) && !faces(axis, true));
        // `max` also replaces a hither that is not a number.
        let hither = cam.hither.max(MIN_HITHER);
        let to_view = self.frame.then(&cam.world_to_view());
        let view: [Vec3; 8] = std::array::from_fn(|i| to_view.transform_point(self.corner(i)));
        let (w, h) = STAGE;
        let mut out = Vec::with_capacity(12);
        for axis in 0..3 {
            let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
            for i in (0..8).filter(|i| i >> axis & 1 == 0) {
                let Some((a, b)) = clip_near(view[i], view[i | 1 << axis], hither) else {
                    continue;
                };
                let near = inside || faces(u, i >> u & 1 == 1) || faces(v, i >> v & 1 == 1);
                out.push((cam.project_view(a, w, h), cam.project_view(b, w, h), near));
            }
        }
        out
    }

    /// Draw the box over a stage picture: the edges of the sides facing the camera solid,
    /// the hidden ones thin and dashed (none are from inside the box).
    pub fn draw(&self, img: &mut RgbaImage, cam: &Camera) {
        let edges = self.edges(cam);
        let near = || edges.iter().filter(|e| e.2);
        for (a, b, _) in edges.iter().filter(|e| !e.2) {
            line(img, *a, *b, 0..1, |i, _| FAR[(i / 4 % 2) as usize]);
        }
        for (a, b, _) in near() {
            line(img, *a, *b, -2..2, |_, under| {
                std::array::from_fn(|c| ((under[c] as u16 + SHADE[c] as u16) / 2) as u8)
            });
        }
        for (a, b, _) in near() {
            line(img, *a, *b, -1..1, |_, _| NEAR);
        }
    }
}

/// The nearest the box is cut to the eye, where the hither plane is no use.
const MIN_HITHER: f32 = 1e-3;

type Pixel = (f32, f32);

fn finite(p: Vec3) -> bool {
    p.x.is_finite() && p.y.is_finite() && p.z.is_finite()
}

/// `m` with axes of length 1, and its inverse, if it has three directions.
fn unit_axes(m: &Mat34) -> Option<(Mat34, Mat34)> {
    let unit = Mat34 {
        m: [
            m.row(0).normalized().to_array(),
            m.row(1).normalized().to_array(),
            m.row(2).normalized().to_array(),
            m.m[3],
        ],
    };
    let det = unit.determinant().abs();
    (det > 1e-3 && det.is_finite() && finite(unit.row(3)))
        .then(|| unit.inverse())
        .flatten()
        .map(|inv| (unit, inv))
}

/// The points of an actor's posed triangles (vertices no face uses aren't drawn): each
/// part's matrix to the world and its points.
pub(crate) fn points(a: &ActorFrame) -> impl Iterator<Item = (Mat34, impl Iterator<Item = Vec3>)> {
    a.parts.iter().filter_map(|p| {
        let m = a.body.model(p.model)?;
        let pts = m
            .faces
            .iter()
            .flat_map(|f| f.vertices)
            .filter_map(|i| m.vertices.get(i as usize))
            .map(|v| Vec3::from(v.position_f32()));
        Some((p.world, pts))
    })
}

/// The part of a view-space segment at least `hither` in front of the camera.
fn clip_near(a: Vec3, b: Vec3, hither: f32) -> Option<(Vec3, Vec3)> {
    let before = |p: Vec3| -f64::from(p.z) - f64::from(hither);
    let (da, db) = (before(a), before(b));
    // Where the segment crosses the plane, exactly on it. Worked out from the end nearer
    // the plane, the other can be anywhere; so it is the same point either way round.
    let cross = || {
        let ((p, dp), (q, dq)) = if da.abs() <= db.abs() {
            ((a, da), (b, db))
        } else {
            ((b, db), (a, da))
        };
        let t = dp / (dp - dq);
        let at = |p: f32, q: f32| {
            let (p, q) = (f64::from(p), f64::from(q));
            (p + (q - p) * t) as f32
        };
        Vec3::new(at(p.x, q.x), at(p.y, q.y), -hither)
    };
    match (da >= 0.0, db >= 0.0) {
        (true, true) => Some((a, b)),
        (true, false) => Some((a, cross())),
        (false, true) => Some((cross(), b)),
        (false, false) => None,
    }
}

/// Draw a line a pixel at a time along its longer direction, with the pixels `across` it
/// there, coloured by the position along it and what is there. Only what is on the
/// picture is walked, so a long line costs no more than one across the stage.
fn line(
    img: &mut RgbaImage,
    a: Pixel,
    b: Pixel,
    across: std::ops::Range<i32>,
    colour: impl Fn(i32, [u8; 3]) -> [u8; 3],
) {
    if ![a.0, a.1, b.0, b.1].iter().all(|v| v.is_finite()) {
        return;
    }
    // Near the camera's plane the ends can be anywhere an `f32` reaches. In `f64` their
    // differences don't overflow and their products are exact.
    let (a, b) = ((a.0 as f64, a.1 as f64), (b.0 as f64, b.1 as f64));
    let flat = (b.0 - a.0).abs() >= (b.1 - a.1).abs();
    // `(along, across)` the line, in the order it is walked.
    let turn = |p: (f64, f64)| if flat { p } else { (p.1, p.0) };
    let (mut p, mut q) = (turn(a), turn(b));
    if p.0 > q.0 {
        (p, q) = (q, p);
    }
    let (long, wide) = turn((img.width as f64, img.height as f64));
    let (from, to) = (p.0.max(0.0), q.0.min(long));
    if from > to {
        return;
    }
    // The line is `across · run = along · rise + at_zero`. Worked out from its crossing of
    // `along = 0` rather than from an end, a far end costs no precision on the picture.
    let (run, rise) = (q.0 - p.0, q.1 - p.1);
    let at_zero = p.1 * q.0 - p.0 * q.1;
    for i in from as i32..=to as i32 {
        let along = (i as f64 + 0.5).clamp(from, to);
        let c = if run > 0.0 {
            (along * rise + at_zero) / run
        } else {
            p.1
        };
        // An even width is centred on the line, an odd one on the pixel it is in. Where
        // the line is off the picture, so is its width.
        let width = across.len() as f64;
        let c = c.clamp(-width - 1.0, wide + width + 1.0);
        let c = if across.len().is_multiple_of(2) {
            (c + 0.5).floor()
        } else {
            c.floor()
        } as i32;
        for k in across.clone() {
            let (x, y) = if flat { (i, c + k) } else { (c + k, i) };
            if (0..img.width as i32).contains(&x) && (0..img.height as i32).contains(&y) {
                let at = (y as usize * img.width as usize + x as usize) * 4;
                let px = &mut img.rgba[at..at + 4];
                let [r, g, b] = colour(i, [px[0], px[1], px[2]]);
                px.copy_from_slice(&[r, g, b, 255]);
            }
        }
    }
}

#[cfg(test)]
impl SelectBox {
    /// The box's size along the actor's axes, in world units.
    pub fn size(&self) -> Vec3 {
        self.max - self.min
    }

    /// The corners in the world.
    pub fn corners(&self) -> [Vec3; 8] {
        std::array::from_fn(|i| self.frame.transform_point(self.corner(i)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A body 2 × 4 × 1 and an arm of length 1 held out `reach` along x, posed by `root`.
    fn figure(root: &Mat34, reach: f32) -> Option<SelectBox> {
        let body = [Vec3::new(-1.0, 0.0, -0.5), Vec3::new(1.0, 4.0, 0.5)];
        let arm = [Vec3::ZERO, Vec3::new(1.0, 0.0, 0.0)];
        let shoulder = Mat34::translation(Vec3::new(reach, 3.0, 0.0));
        SelectBox::fit(
            root,
            [
                (*root, body.into_iter()),
                (shoulder.then(root), arm.into_iter()),
            ]
            .into_iter(),
        )
    }

    /// Where an edge meets the near plane doesn't depend on which end is far away, nor on
    /// which comes first.
    #[test]
    fn far_ends_cost_no_precision() {
        let far = Vec3::new(1e9, 0.0, 1e9);
        let eye = Vec3::new(0.0, 0.0, -2.0);
        let (a, b) = clip_near(far, eye, 1.0).unwrap();
        assert_eq!((b, a.z), (eye, -1.0));
        assert!((a.x - 1.0).abs() < 1e-6, "{a:?}");
        assert_eq!(clip_near(eye, far, 1.0), Some((b, a)));
        // The far end in front, the near one just behind the plane.
        let far = Vec3::new(1e9, -1e9, -1e9);
        let eye = Vec3::new(3.0, 4.0, -0.5);
        let (a, b) = clip_near(eye, far, 1.0).unwrap();
        assert_eq!((b, a.z), (far, -1.0));
        assert!(
            (a.x - 3.5).abs() < 1e-5 && (a.y - 3.5).abs() < 1e-5,
            "{a:?}"
        );
        assert_eq!(clip_near(far, eye, 1.0), Some((b, a)));
        assert_eq!(clip_near(Vec3::ZERO, eye, 1.0), None);
    }

    fn near(a: Vec3, b: Vec3) -> bool {
        (a - b).length() < 1e-3
    }

    fn camera() -> Camera {
        Camera::orbit(Vec3::new(0.0, 2.0, 0.0), 0.0, 0.0, 12.0, 0.8, 544.0 / 306.0)
    }

    fn black() -> RgbaImage {
        RgbaImage {
            width: 544,
            height: 306,
            rgba: vec![0; 544 * 306 * 4],
        }
    }

    fn turned(y: f32) -> Mat34 {
        Mat34::rotate_y(y).then(&Mat34::translation(Vec3::new(5.0, 0.0, -7.0)))
    }

    #[test]
    fn turns_with_the_actor() {
        let size = Vec3::new(2.0, 4.0, 1.0);
        for k in 0..12 {
            let y = k as f32 * 0.5;
            for root in [turned(y), Mat34::rotate_x(0.6).then(&turned(y))] {
                let b = figure(&root, 0.0).unwrap();
                assert!(near(b.size(), size), "{y}: {:?}", b.size());
                // The far corner of the body is the same corner of the box.
                let at = root.transform_point(Vec3::new(1.0, 4.0, 0.5));
                assert!(near(b.corners()[7], at), "{y}: {:?}", b.corners()[7]);
            }
        }
        // Twice the size, and squashed: the sizes are in world units.
        let root = Mat34::scale(Vec3::new(2.0, 1.0, 2.0)).then(&turned(1.0));
        assert!(near(
            figure(&root, 0.0).unwrap().size(),
            Vec3::new(4.0, 4.0, 2.0)
        ));
    }

    #[test]
    fn grows_with_the_pose() {
        let root = turned(0.7);
        let in_ = figure(&root, 0.0).unwrap();
        let out = figure(&root, 2.0).unwrap();
        assert!(near(in_.size(), Vec3::new(2.0, 4.0, 1.0)));
        assert!(near(out.size(), Vec3::new(4.0, 4.0, 1.0)));
        // Only the side the arm reached through moved.
        assert!(near(in_.corners()[0], out.corners()[0]));
    }

    #[test]
    fn odd_matrices() {
        // Squashed flat along one axis: a world-aligned box, flat on the floor.
        let flat = Mat34::scale(Vec3::new(1.0, 0.0, 1.0)).then(&Mat34::rotate_y(0.5));
        let b = figure(&flat, 0.0).unwrap();
        assert_eq!(b.frame, Mat34::IDENTITY);
        assert!(b.size().y.abs() < 1e-6 && b.size().x > 2.0);
        // Flat boxes draw, also edge on.
        let mut img = black();
        b.draw(&mut img, &camera());
        assert!(img.rgba.chunks(4).any(|p| p[..3] == NEAR));
        // Tiny, but with its directions: still the actor's axes.
        let k = 1e-3;
        let b = figure(&Mat34::scale(Vec3::new(k, k, k)).then(&turned(0.5)), 0.0).unwrap();
        assert!((b.size().y - 4.0 * k).abs() < 1e-5 && b.frame != Mat34::IDENTITY);
        // Not a number anywhere: nothing to draw.
        let nan = Mat34 {
            m: [[f32::NAN; 3]; 4],
        };
        assert!(figure(&nan, 0.0).is_none());
        // No parts.
        let none: [(Mat34, std::iter::Empty<Vec3>); 0] = [];
        assert!(SelectBox::fit(&Mat34::IDENTITY, none.into_iter()).is_none());
    }

    /// Corner `i` of a box on the stage.
    fn on_stage(b: &SelectBox, cam: &Camera) -> [Pixel; 8] {
        b.corners().map(|c| {
            let (x, y, _) = cam.project(c, 544, 306).unwrap();
            (x, y)
        })
    }

    fn close(a: Pixel, b: Pixel) -> bool {
        (a.0 - b.0).abs() < 0.05 && (a.1 - b.1).abs() < 0.05
    }

    /// The hidden edges are those that meet the `n` corners farthest from the eye.
    fn check_hidden(b: &SelectBox, cam: &Camera, n: usize) {
        let dist = |i: &usize| (b.corners()[*i] - cam.position()).length();
        let mut order: Vec<usize> = (0..8).collect();
        order.sort_by(|i, j| dist(j).total_cmp(&dist(i)));
        let at = on_stage(b, cam);
        let far = |p: Pixel| order[..n].iter().any(|&i| close(p, at[i]));
        let edges = b.edges(cam);
        assert_eq!(edges.len(), 12);
        for (p, q, solid) in edges {
            assert!(at.iter().any(|c| close(p, *c)) && at.iter().any(|c| close(q, *c)));
            assert_eq!(solid, !(far(p) || far(q)), "{n} far: {p:?} to {q:?}");
        }
    }

    #[test]
    fn near_and_hidden_edges() {
        let cam = camera();
        let at = |m: Mat34| figure(&m, 0.0).unwrap();
        // Facing the camera only the front shows: the back's 4 corners are hidden. Turned,
        // two sides: the 2 corners of the far upright. From above too: the far corner.
        check_hidden(&at(Mat34::IDENTITY), &cam, 4);
        check_hidden(&at(Mat34::rotate_y(0.6)), &cam, 2);
        let above = Camera::orbit(Vec3::ZERO, 0.6, 0.8, 15.0, 0.8, 544.0 / 306.0);
        check_hidden(&at(Mat34::IDENTITY), &above, 1);
        // Mirrored actors too.
        let mirror = Mat34::scale(Vec3::new(-1.0, 1.0, 1.0));
        check_hidden(&at(mirror), &above, 1);
    }

    /// A box between two points, along the world's axes.
    fn between(lo: Vec3, hi: Vec3) -> SelectBox {
        let part = (Mat34::IDENTITY, [lo, hi].into_iter());
        SelectBox::fit(&Mat34::IDENTITY, [part].into_iter()).unwrap()
    }

    #[test]
    fn solid_from_inside() {
        // The camera at the middle of a room-sized box: the far side's 4 edges and the 4
        // running past the camera, none of them hidden by a side.
        let b = between(Vec3::new(-5.0, -5.0, -5.0), Vec3::new(5.0, 5.0, 5.0));
        let cam = Camera::orbit(Vec3::new(0.0, 0.0, -1.0), 0.0, 0.0, 1.0, 1.6, 544.0 / 306.0);
        let edges = b.edges(&cam);
        assert_eq!(edges.len(), 8);
        assert!(edges.iter().all(|e| e.2), "{edges:?}");
    }

    #[test]
    fn clipped_at_the_camera() {
        let (a, b) = (Vec3::new(0.0, 0.0, -5.0), Vec3::new(4.0, 2.0, 3.0));
        let (p, q) = clip_near(a, b, 1.0).unwrap();
        assert!(near(p, a) && near(q, Vec3::new(2.0, 1.0, -1.0)), "{q:?}");
        let (p, q) = clip_near(b, a, 1.0).unwrap();
        assert!(near(p, Vec3::new(2.0, 1.0, -1.0)) && near(q, a), "{p:?}");
        assert!(clip_near(b, b, 1.0).is_none());

        // A long box reaching past the camera (at z = 10) keeps the edges that run by it,
        // up to the hither plane; only the 4 edges of the end behind it go.
        let b = between(Vec3::new(-2.0, -1.0, -20.0), Vec3::new(2.0, 1.0, 30.0));
        let mut cam = Camera::orbit(Vec3::ZERO, 0.0, 0.0, 10.0, 0.8, 544.0 / 306.0);
        // Where x = 2 sx, y = sy is on the stage at distance d.
        let at = |sx: f32, sy: f32, d: f32| {
            let pixels = 153.0 / 0.4f32.tan() / d;
            (272.0 + 2.0 * sx * pixels, 153.0 - sy * pixels)
        };
        let check = |cam: &Camera, hither: f32| {
            let mut edges: Vec<(Pixel, Pixel)> = b.edges(cam).iter().map(|e| (e.0, e.1)).collect();
            assert_eq!(edges.len(), 8, "hither {hither}");
            // Positions at a small hither are large: compare them relatively.
            let same = |p: Pixel, q: Pixel| {
                let d = (p.0 - q.0).abs().max((p.1 - q.1).abs());
                d <= 0.05 + q.0.abs() * 1e-4
            };
            let mut take = |p: Pixel, q: Pixel| {
                let i = edges
                    .iter()
                    .position(|e| same(e.0, p) && same(e.1, q) || same(e.0, q) && same(e.1, p));
                edges.remove(i.unwrap_or_else(|| panic!("no {p:?} to {q:?}: {edges:?}")));
            };
            for (sx, sy) in [(-1.0, -1.0), (-1.0, 1.0), (1.0, -1.0), (1.0, 1.0)] {
                take(at(sx, sy, 30.0), at(sx, sy, hither));
            }
            for s in [-1.0, 1.0] {
                take(at(-1.0, s, 30.0), at(1.0, s, 30.0));
                take(at(s, -1.0, 30.0), at(s, 1.0, 30.0));
            }
        };
        for hither in [0.2, 1.0] {
            cam.hither = hither;
            check(&cam, hither);
        }
        // A damaged hither plane, at or behind the eye: still only what is in front of it.
        for hither in [0.0, -5.0, f32::NEG_INFINITY, f32::NAN] {
            cam.hither = hither;
            check(&cam, MIN_HITHER);
        }
        // All behind it: nothing.
        let behind = Camera::orbit(Vec3::new(0.0, 0.0, -60.0), 0.0, 0.0, 10.0, 0.8, 1.0);
        assert!(b.edges(&behind).is_empty());
    }

    /// Draw a line and check its pixels: `expected` gives, for each column (or row, if
    /// `upright`), the first of the two yellow ones.
    fn check_line(a: Pixel, b: Pixel, upright: bool, expected: impl Fn(i32) -> i32) {
        for (a, b) in [(a, b), (b, a)] {
            let mut img = black();
            line(&mut img, a, b, -1..1, |_, _| NEAR);
            for y in 0..306i32 {
                for x in 0..544i32 {
                    let (along, across) = if upright { (y, x) } else { (x, y) };
                    let first = expected(along);
                    let want = across == first || across == first + 1;
                    let got = img.rgba[((y * 544 + x) * 4) as usize] == NEAR[0];
                    assert_eq!(got, want, "{a:?} to {b:?}: pixel {x}, {y}");
                }
            }
        }
    }

    #[test]
    fn huge_lines() {
        for m in [1.0e4, 3.0e6, 1.0e9, 1.0e20, f32::MAX] {
            check_line((-m, 100.0), (m, 100.0), false, |_| 99);
            check_line((-m, 100.0), (m * 0.3, 100.0), false, |_| 99);
            check_line((200.0, -m), (200.0, m), true, |_| 199);
            // At 45 degrees through (0, 0), and the other way.
            check_line((-m, -m), (m, m), false, |x| x);
            check_line((-m, -m), (m * 0.5, m * 0.5), false, |x| x);
            check_line((-m, m), (m, -m), false, |x| -x - 1);
            // From a point on the picture.
            check_line((100.0, 50.0), (100.0, m), true, |y| match y {
                50.. => 99,
                _ => -9,
            });
            // A steep one and a shallow one.
            check_line((-m, -m / 4.0), (m, m / 4.0), false, |x| {
                ((x as f32 + 0.5) / 4.0).round() as i32 - 1
            });
            check_line((-m / 4.0, -m), (m / 4.0, m), true, |y| {
                ((y as f32 + 0.5) / 4.0).round() as i32 - 1
            });
            // Beside the picture.
            check_line((-m, -m), (-9.0, -9.0), false, |_| -9);
            check_line((-m, 400.0), (m, 400.0), false, |_| -9);
        }
        check_line(
            (-1.0e4, 1.0e4 + 306.0),
            (1.0e4, 306.0 - 1.0e4),
            false,
            |x| 305 - x,
        );
        // A short one, and one point.
        check_line((10.0, 20.0), (20.0, 20.0), false, |x| match x {
            10..=20 => 19,
            _ => -9,
        });
    }

    #[test]
    fn long_lines_have_no_gaps() {
        let mut img = black();
        line(&mut img, (-3.0e6, 100.0), (2.0e6, 101.0), -1..1, |_, _| {
            NEAR
        });
        for x in 0..544usize {
            let n = (0..306usize)
                .filter(|y| img.rgba[(y * 544 + x) * 4] == NEAR[0])
                .count();
            assert_eq!(n, 2, "column {x}");
        }
        // Off the picture, and not a number.
        let before = img.rgba.clone();
        line(&mut img, (-50.0, -9.0), (900.0, -8.0), -1..1, |_, _| NEAR);
        line(&mut img, (f32::NAN, 0.0), (9.0, 9.0), -1..1, |_, _| NEAR);
        line(&mut img, (0.0, 0.0), (f32::INFINITY, 9.0), -1..1, |_, _| {
            NEAR
        });
        assert_eq!(img.rgba, before);
    }
}
