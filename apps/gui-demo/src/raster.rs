//! A tiny CPU rasterizer for the demo: a flat-shaded, z-buffered cube with its edges drawn on
//! top, over a gradient backdrop and floor grid. Plain Rust, no dependencies.

use mm_gui::Framebuffer;

#[derive(Clone, Copy, Debug)]
pub struct Camera {
    /// Radians around the vertical axis.
    pub yaw: f32,
    /// Radians above the horizon.
    pub pitch: f32,
    /// Distance from the cube's centre.
    pub distance: f32,
}

type V3 = [f32; 3];

fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn cross(a: V3, b: V3) -> V3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn dot(a: V3, b: V3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn norm(a: V3) -> V3 {
    let l = dot(a, a).sqrt().max(1e-6);
    [a[0] / l, a[1] / l, a[2] / l]
}

/// Scratch the renderer keeps between frames.
#[derive(Default)]
pub struct Rasterizer {
    depth: Vec<f32>,
}

const CUBE: [V3; 8] = [
    [-1.0, -1.0, -1.0],
    [1.0, -1.0, -1.0],
    [1.0, 1.0, -1.0],
    [-1.0, 1.0, -1.0],
    [-1.0, -1.0, 1.0],
    [1.0, -1.0, 1.0],
    [1.0, 1.0, 1.0],
    [-1.0, 1.0, 1.0],
];
/// Faces as quads, counter-clockwise seen from outside.
const FACES: [[usize; 4]; 6] = [
    [0, 3, 2, 1],
    [4, 5, 6, 7],
    [0, 1, 5, 4],
    [2, 3, 7, 6],
    [1, 2, 6, 5],
    [0, 4, 7, 3],
];
const EDGES: [[usize; 2]; 12] = [
    [0, 1],
    [1, 2],
    [2, 3],
    [3, 0],
    [4, 5],
    [5, 6],
    [6, 7],
    [7, 4],
    [0, 4],
    [1, 5],
    [2, 6],
    [3, 7],
];

impl Rasterizer {
    /// Draws the scene into `fb`, overwriting every pixel. `spin` rotates the cube itself;
    /// `tint` is its base colour.
    pub fn draw(&mut self, fb: &mut Framebuffer, cam: Camera, spin: f32, tint: [f32; 3]) {
        let (w, h) = (fb.width as usize, fb.height as usize);
        self.depth.clear();
        self.depth.resize(w * h, f32::INFINITY);

        // Backdrop: vertical gradient.
        for y in 0..h {
            let t = y as f32 / h as f32;
            let c = [
                lerp(28.0, 70.0, t) as u8,
                lerp(30.0, 52.0, t) as u8,
                lerp(60.0, 48.0, t) as u8,
                255,
            ];
            for px in fb.rgba[y * w * 4..(y + 1) * w * 4].as_chunks_mut::<4>().0 {
                *px = c;
            }
        }

        // View: camera orbiting the origin, looking at it.
        let (sy, cy) = cam.yaw.sin_cos();
        let (sp, cp) = cam.pitch.sin_cos();
        let eye = [
            cam.distance * cp * sy,
            cam.distance * sp,
            cam.distance * cp * cy,
        ];
        let fwd = norm(sub([0.0, 0.0, 0.0], eye));
        let right = norm(cross(fwd, [0.0, 1.0, 0.0]));
        let up = cross(right, fwd);
        let focal = h as f32 * 1.1;
        let project = |p: V3| -> Option<[f32; 3]> {
            let d = sub(p, eye);
            let z = dot(d, fwd);
            if z < 0.1 {
                return None;
            }
            Some([
                w as f32 / 2.0 + dot(d, right) * focal / z,
                h as f32 / 2.0 - dot(d, up) * focal / z,
                z,
            ])
        };

        // Floor grid at y = -1.6.
        for i in -6..=6 {
            let f = i as f32 * 0.8;
            for (a, b) in [
                ([f, -1.6, -4.8], [f, -1.6, 4.8]),
                ([-4.8, -1.6, f], [4.8, -1.6, f]),
            ] {
                if let (Some(pa), Some(pb)) = (project(a), project(b)) {
                    self.line(fb, pa, pb, [90, 96, 120, 255], false);
                }
            }
        }

        // Cube, spun about a tilted axis.
        let (ss, cs) = spin.sin_cos();
        let (st, ct) = (spin * 0.6).sin_cos();
        let model = |p: V3| -> V3 {
            let p = [p[0] * cs + p[2] * ss, p[1], -p[0] * ss + p[2] * cs];
            [p[0], p[1] * ct - p[2] * st, p[1] * st + p[2] * ct]
        };
        let world: Vec<V3> = CUBE.iter().map(|&p| model(p)).collect();
        let screen: Vec<Option<[f32; 3]>> = world.iter().map(|&p| project(p)).collect();
        let light = norm([0.5, 0.9, 0.4]);
        for face in FACES {
            let n = norm(cross(
                sub(world[face[1]], world[face[0]]),
                sub(world[face[2]], world[face[0]]),
            ));
            let lambert = dot(n, light).max(0.0) * 0.75 + 0.25;
            let c = [
                (tint[0] * lambert * 255.0) as u8,
                (tint[1] * lambert * 255.0) as u8,
                (tint[2] * lambert * 255.0) as u8,
                255,
            ];
            let q: Option<Vec<[f32; 3]>> = face.iter().map(|&i| screen[i]).collect();
            if let Some(q) = q {
                self.triangle(fb, q[0], q[1], q[2], c);
                self.triangle(fb, q[0], q[2], q[3], c);
            }
        }
        for [a, b] in EDGES {
            if let (Some(pa), Some(pb)) = (screen[a], screen[b]) {
                self.line(fb, pa, pb, [250, 240, 200, 255], true);
            }
        }
    }

    /// Fills a triangle (either winding draws; back faces lose the depth test to front ones).
    fn triangle(
        &mut self,
        fb: &mut Framebuffer,
        a: [f32; 3],
        b: [f32; 3],
        c: [f32; 3],
        rgba: [u8; 4],
    ) {
        let (w, h) = (fb.width as i32, fb.height as i32);
        let area = edge(a, b, c);
        if area.abs() < 1e-6 {
            return;
        }
        let x0 = a[0].min(b[0]).min(c[0]).floor().max(0.0) as i32;
        let x1 = a[0].max(b[0]).max(c[0]).ceil().min(w as f32 - 1.0) as i32;
        let y0 = a[1].min(b[1]).min(c[1]).floor().max(0.0) as i32;
        let y1 = a[1].max(b[1]).max(c[1]).ceil().min(h as f32 - 1.0) as i32;
        for y in y0..=y1 {
            for x in x0..=x1 {
                let p = [x as f32 + 0.5, y as f32 + 0.5, 0.0];
                let (w0, w1, w2) = (
                    edge(b, c, p) / area,
                    edge(c, a, p) / area,
                    edge(a, b, p) / area,
                );
                if w0 < 0.0 || w1 < 0.0 || w2 < 0.0 {
                    continue;
                }
                let z = w0 * a[2] + w1 * b[2] + w2 * c[2];
                let i = (y * w + x) as usize;
                if z < self.depth[i] {
                    self.depth[i] = z;
                    fb.rgba[i * 4..i * 4 + 4].copy_from_slice(&rgba);
                }
            }
        }
    }

    /// DDA line; `on_top` lines pass the depth test slightly in front of faces they border.
    fn line(
        &mut self,
        fb: &mut Framebuffer,
        a: [f32; 3],
        b: [f32; 3],
        rgba: [u8; 4],
        on_top: bool,
    ) {
        let steps = (b[0] - a[0]).abs().max((b[1] - a[1]).abs()).ceil().max(1.0) as i32;
        let (w, h) = (fb.width as i32, fb.height as i32);
        for s in 0..=steps {
            let t = s as f32 / steps as f32;
            let x = lerp(a[0], b[0], t) as i32;
            let y = lerp(a[1], b[1], t) as i32;
            if x < 0 || y < 0 || x >= w || y >= h {
                continue;
            }
            let z = lerp(a[2], b[2], t) - if on_top { 0.05 } else { 0.0 };
            let i = (y * w + x) as usize;
            if z <= self.depth[i] {
                fb.rgba[i * 4..i * 4 + 4].copy_from_slice(&rgba);
            }
        }
    }
}

fn edge(a: [f32; 3], b: [f32; 3], p: [f32; 3]) -> f32 {
    (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0])
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draws_cube_in_the_middle() {
        let mut fb = Framebuffer::new(64, 48);
        let mut r = Rasterizer::default();
        r.draw(
            &mut fb,
            Camera {
                yaw: 0.3,
                pitch: 0.3,
                distance: 6.0,
            },
            0.0,
            [1.0, 0.2, 0.2],
        );
        let [red, green, _, _] = fb.get(32, 24).unwrap();
        assert!(
            red > green,
            "centre pixel should be the red cube, got {red} {green}"
        );
    }
}
