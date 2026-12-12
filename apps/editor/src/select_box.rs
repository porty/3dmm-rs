//! The box around the selected actor: a 3-D box in the actor's own axes, so it turns,
//! tilts and grows with the actor, fitted to the pose of the picture on the stage, so it
//! follows the arms and legs of an action from cel to cel.
//!
//! `ActorFrame::root` is `ACTR::_MatrixRotUpdate`'s matrix and the position: the
//! template's rest orientation (a quarter turn about y for most templates), then squash
//! and size, then the turns and the direction of the path. The box's axes are the root's
//! without the rest orientation: squash and size come first there, so the axes stay at
//! right angles whatever the template's rest angles are.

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
    /// Box space to the world: axes of length 1 (so `min..max` is in world units) at the
    /// actor's position.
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

    /// The edges in front of the camera on the stage, in stage pixels, and whether each
    /// is on a side of the box that faces the camera.
    fn edges(&self, cam: &Camera) -> Vec<(Pixel, Pixel, bool)> {
        // A side faces the camera if the eye is beyond it; inside the box no side does.
        let eye = self.from_world.transform_point(cam.position()).to_array();
        let (min, max) = (self.min.to_array(), self.max.to_array());
        let faces = |axis: usize, far: bool| match far {
            true => eye[axis] > max[axis],
            false => eye[axis] < min[axis],
        };
        let to_view = self.frame.then(&cam.world_to_view());
        let view: [Vec3; 8] = std::array::from_fn(|i| to_view.transform_point(self.corner(i)));
        let (w, h) = STAGE;
        let mut out = Vec::with_capacity(12);
        for axis in 0..3 {
            let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
            for i in (0..8).filter(|i| i >> axis & 1 == 0) {
                let Some((a, b)) = clip_near(view[i], view[i | 1 << axis], cam.hither) else {
                    continue;
                };
                let near = faces(u, i >> u & 1 == 1) || faces(v, i >> v & 1 == 1);
                out.push((cam.project_view(a, w, h), cam.project_view(b, w, h), near));
            }
        }
        out
    }

    /// Draw the box over a stage picture: the edges of the sides facing the camera solid,
    /// the hidden ones thin and dashed.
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
fn points(a: &ActorFrame) -> impl Iterator<Item = (Mat34, impl Iterator<Item = Vec3>)> {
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
    let (da, db) = (-a.z - hither, -b.z - hither);
    // Where the segment crosses the plane, exactly on it.
    let cross = || {
        let p = a + (b - a) * (da / (da - db));
        Vec3::new(p.x, p.y, -hither)
    };
    match (da >= 0.0, db >= 0.0) {
        (true, true) => Some((a, b)),
        (true, false) => Some((a, cross())),
        (false, true) => Some((cross(), b)),
        (false, false) => None,
    }
}

/// The part of a segment inside `0..=w` × `0..=h` (Liang and Barsky).
fn clip_rect(a: Pixel, b: Pixel, w: f32, h: f32) -> Option<(Pixel, Pixel)> {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    if !(dx.is_finite() && dy.is_finite()) {
        return None;
    }
    let (mut t0, mut t1) = (0.0f32, 1.0f32);
    for (d, room) in [(-dx, a.0), (dx, w - a.0), (-dy, a.1), (dy, h - a.1)] {
        if d == 0.0 {
            if room < 0.0 {
                return None;
            }
        } else if d < 0.0 {
            t0 = t0.max(room / d);
        } else {
            t1 = t1.min(room / d);
        }
    }
    let at = |t: f32| (a.0 + dx * t, a.1 + dy * t);
    (t0 <= t1).then(|| (at(t0), at(t1)))
}

/// Draw a line a pixel at a time along its longer direction, with the pixels `across`
/// it there, coloured by the position along it and what is there. Only what is on the picture is walked,
/// so a long line costs no more than one across the stage.
fn line(
    img: &mut RgbaImage,
    a: Pixel,
    b: Pixel,
    across: std::ops::Range<i32>,
    colour: impl Fn(i32, [u8; 3]) -> [u8; 3],
) {
    // A little more than the picture, for the width of a line along its border.
    const EDGE: f32 = 2.0;
    let (w, h) = (img.width as f32, img.height as f32);
    let (a, b) = ((a.0 + EDGE, a.1 + EDGE), (b.0 + EDGE, b.1 + EDGE));
    let Some((a, b)) = clip_rect(a, b, w + 2.0 * EDGE, h + 2.0 * EDGE) else {
        return;
    };
    let (a, b) = ((a.0 - EDGE, a.1 - EDGE), (b.0 - EDGE, b.1 - EDGE));
    let flat = (b.0 - a.0).abs() >= (b.1 - a.1).abs();
    let along = |p: Pixel| if flat { p } else { (p.1, p.0) };
    let (mut p, mut q) = (along(a), along(b));
    if p.0 > q.0 {
        (p, q) = (q, p);
    }
    let slope = if q.0 > p.0 {
        (q.1 - p.1) / (q.0 - p.0)
    } else {
        0.0
    };
    for i in p.0.floor() as i32..=q.0.floor() as i32 {
        let at = (i as f32 + 0.5).clamp(p.0, q.0);
        let c = p.1 + (at - p.0) * slope;
        // An even width is centred on the line, an odd one on the pixel it is in.
        let c = if across.len().is_multiple_of(2) {
            c.round()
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

    /// How far the points of an actor's drawn triangles stop short of each side of the
    /// box (negative: they stick out).
    pub fn gaps(&self, a: &ActorFrame) -> [f32; 6] {
        let mut gaps = [f32::MAX; 6];
        for (world, pts) in points(a) {
            for p in pts {
                let p = self.from_world.transform_point(world.transform_point(p));
                let (lo, hi) = ((p - self.min).to_array(), (self.max - p).to_array());
                for k in 0..3 {
                    gaps[k] = gaps[k].min(lo[k]);
                    gaps[k + 3] = gaps[k + 3].min(hi[k]);
                }
            }
        }
        gaps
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

    #[test]
    fn near_and_hidden_edges() {
        let count = |b: &SelectBox, cam: &Camera| {
            let e = b.edges(cam);
            (e.len(), e.iter().filter(|e| e.2).count())
        };
        let cam = camera();
        // Facing the camera: one side shows, its 4 edges; turned: two sides, 7 edges;
        // and tilted towards it: three sides, 9 edges.
        let at = |m: Mat34| figure(&m, 0.0).unwrap();
        assert_eq!(count(&at(Mat34::IDENTITY), &cam), (12, 4));
        assert_eq!(count(&at(Mat34::rotate_y(0.6)), &cam), (12, 7));
        let above = Camera::orbit(Vec3::ZERO, 0.6, 0.8, 15.0, 0.8, 544.0 / 306.0);
        assert_eq!(count(&at(Mat34::IDENTITY), &above), (12, 9));
        // Mirrored actors too.
        let mirror = Mat34::scale(Vec3::new(-1.0, 1.0, 1.0));
        assert_eq!(count(&at(mirror), &above), (12, 9));
    }

    #[test]
    fn clipped_at_the_camera() {
        let (a, b) = (Vec3::new(0.0, 0.0, -5.0), Vec3::new(4.0, 2.0, 3.0));
        let (p, q) = clip_near(a, b, 1.0).unwrap();
        assert!(near(p, a) && near(q, Vec3::new(2.0, 1.0, -1.0)), "{q:?}");
        let (p, q) = clip_near(b, a, 1.0).unwrap();
        assert!(near(p, Vec3::new(2.0, 1.0, -1.0)) && near(q, a), "{p:?}");
        assert!(clip_near(b, b, 1.0).is_none());

        // A long box reaching past the camera keeps the edges that run by it, up to the
        // hither plane; only the 4 edges of the end behind it go.
        let ends = [Vec3::new(-2.0, -1.0, -20.0), Vec3::new(2.0, 1.0, 30.0)];
        let b = SelectBox::fit(
            &Mat34::IDENTITY,
            [(Mat34::IDENTITY, ends.into_iter())].into_iter(),
        )
        .unwrap();
        let cam = Camera::orbit(Vec3::ZERO, 0.0, 0.0, 10.0, 0.8, 544.0 / 306.0);
        let edges = b.edges(&cam);
        assert_eq!(edges.len(), 8);
        for (p, q, _) in &edges {
            assert!(p.0.is_finite() && p.1.is_finite() && q.0.is_finite() && q.1.is_finite());
        }
        // All behind it: nothing.
        let behind = Camera::orbit(Vec3::new(0.0, 0.0, -60.0), 0.0, 0.0, 10.0, 0.8, 1.0);
        assert!(b.edges(&behind).is_empty());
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
