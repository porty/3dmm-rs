//! A tiny orthographic software rasteriser for checking exports by eye:
//! z-buffered, textured, Lambert-shaded triangles with optional wireframe.

use mm_image::RgbaImage;
use mm_math::{Mat34, Vec3};

use crate::scene::Scene;

/// A named view: a rotation applied to the scene before projecting onto
/// the XY plane (camera looking down -Z, Y up).
pub struct View {
    pub rot: Mat34,
}

/// Front, right side, top and a three-quarter view.
pub fn standard_views() -> Vec<View> {
    use std::f32::consts::FRAC_PI_2;
    vec![
        View {
            rot: Mat34::IDENTITY,
        },
        View {
            rot: Mat34::rotate_y(-FRAC_PI_2),
        },
        View {
            rot: Mat34::rotate_x(FRAC_PI_2),
        },
        View {
            rot: Mat34::rotate_y(-0.7).then(&Mat34::rotate_x(0.35)),
        },
    ]
}

/// Render `scene` into one image with a `panel`×`panel` tile per view.
pub fn render(scene: &Scene, views: &[View], panel: u32, wire: bool) -> RgbaImage {
    let w = panel * views.len().max(1) as u32;
    let h = panel;
    let mut img = RgbaImage {
        width: w,
        height: h,
        rgba: vec![0; (w * h * 4) as usize],
    };
    for px in img.rgba.as_chunks_mut::<4>().0 {
        px.copy_from_slice(&[40, 44, 52, 255]);
    }
    let light = Vec3::new(0.4, 0.7, 0.6).normalized();
    for (vi, view) in views.iter().enumerate() {
        // Fit: bounds of the rotated scene.
        let pts: Vec<Vec3> = scene
            .meshes
            .iter()
            .flat_map(|m| m.positions.iter())
            .map(|p| view.rot.transform_point(Vec3::from(*p)))
            .collect();
        if pts.is_empty() {
            continue;
        }
        let (mut lo, mut hi) = (pts[0], pts[0]);
        for p in &pts {
            lo = Vec3::new(lo.x.min(p.x), lo.y.min(p.y), lo.z.min(p.z));
            hi = Vec3::new(hi.x.max(p.x), hi.y.max(p.y), hi.z.max(p.z));
        }
        let span = (hi.x - lo.x).max(hi.y - lo.y).max(1e-6);
        let margin = panel as f32 * 0.06;
        let scale = (panel as f32 - 2.0 * margin) / span;
        let cx = (lo.x + hi.x) / 2.0;
        let cy = (lo.y + hi.y) / 2.0;
        let x0 = vi as f32 * panel as f32;
        let to_screen = |p: Vec3| -> [f32; 3] {
            [
                x0 + panel as f32 / 2.0 + (p.x - cx) * scale,
                panel as f32 / 2.0 - (p.y - cy) * scale,
                p.z,
            ]
        };
        let mut zbuf = vec![f32::NEG_INFINITY; (panel * panel) as usize];
        for m in &scene.meshes {
            let mat = &scene.materials[m.material];
            for t in 0..m.positions.len() / 3 {
                let s: Vec<[f32; 3]> = (0..3)
                    .map(|k| {
                        to_screen(view.rot.transform_point(Vec3::from(m.positions[t * 3 + k])))
                    })
                    .collect();
                let uv = [m.uvs[t * 3], m.uvs[t * 3 + 1], m.uvs[t * 3 + 2]];
                let n = view.rot.transform_vector(Vec3::from(m.normals[t * 3]));
                let shade = 0.35 + 0.65 * n.dot(light).abs();
                fill(
                    &mut img,
                    &mut zbuf,
                    x0 as i32,
                    panel,
                    [s[0], s[1], s[2]],
                    uv,
                    |u, v| match &mat.texture {
                        Some(tex) => sample(tex, u, v),
                        None => mat.color,
                    },
                    shade,
                );
                if wire {
                    for k in 0..3 {
                        line(&mut img, x0 as i32, panel, s[k], s[(k + 1) % 3]);
                    }
                }
            }
        }
    }
    img
}

fn sample(t: &RgbaImage, u: f32, v: f32) -> [u8; 3] {
    if t.width == 0 || t.height == 0 {
        return [255, 0, 255];
    }
    let fu = u - u.floor();
    let fv = v - v.floor();
    let x = ((fu * t.width as f32) as u32).min(t.width - 1);
    let y = ((fv * t.height as f32) as u32).min(t.height - 1);
    let i = ((y * t.width + x) * 4) as usize;
    [t.rgba[i], t.rgba[i + 1], t.rgba[i + 2]]
}

#[allow(clippy::too_many_arguments)]
fn fill(
    img: &mut RgbaImage,
    zbuf: &mut [f32],
    x0: i32,
    panel: u32,
    s: [[f32; 3]; 3],
    uv: [[f32; 2]; 3],
    color: impl Fn(f32, f32) -> [u8; 3],
    shade: f32,
) {
    let area =
        (s[1][0] - s[0][0]) * (s[2][1] - s[0][1]) - (s[2][0] - s[0][0]) * (s[1][1] - s[0][1]);
    if area.abs() < 1e-9 || !area.is_finite() {
        return;
    }
    let minx = s
        .iter()
        .map(|p| p[0])
        .fold(f32::INFINITY, f32::min)
        .floor()
        .max(x0 as f32) as i32;
    let maxx = s
        .iter()
        .map(|p| p[0])
        .fold(f32::NEG_INFINITY, f32::max)
        .ceil()
        .min((x0 + panel as i32 - 1) as f32) as i32;
    let miny = s
        .iter()
        .map(|p| p[1])
        .fold(f32::INFINITY, f32::min)
        .floor()
        .max(0.0) as i32;
    let maxy = s
        .iter()
        .map(|p| p[1])
        .fold(f32::NEG_INFINITY, f32::max)
        .ceil()
        .min(panel as f32 - 1.0) as i32;
    for y in miny..=maxy {
        for x in minx..=maxx {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let w0 = ((s[1][0] - px) * (s[2][1] - py) - (s[2][0] - px) * (s[1][1] - py)) / area;
            let w1 = ((s[2][0] - px) * (s[0][1] - py) - (s[0][0] - px) * (s[2][1] - py)) / area;
            let w2 = 1.0 - w0 - w1;
            if w0 < 0.0 || w1 < 0.0 || w2 < 0.0 {
                continue;
            }
            let z = w0 * s[0][2] + w1 * s[1][2] + w2 * s[2][2];
            let zi = (y as u32 * panel + (x - x0) as u32) as usize;
            if z <= zbuf[zi] {
                continue;
            }
            zbuf[zi] = z;
            let u = w0 * uv[0][0] + w1 * uv[1][0] + w2 * uv[2][0];
            let v = w0 * uv[0][1] + w1 * uv[1][1] + w2 * uv[2][1];
            let c = color(u, v);
            let i = ((y as u32 * img.width + x as u32) * 4) as usize;
            for k in 0..3 {
                img.rgba[i + k] = (c[k] as f32 * shade).min(255.0) as u8;
            }
        }
    }
}

fn line(img: &mut RgbaImage, x0: i32, panel: u32, a: [f32; 3], b: [f32; 3]) {
    let steps = ((b[0] - a[0]).abs().max((b[1] - a[1]).abs()).ceil() as i32).clamp(1, 4096);
    for i in 0..=steps {
        let t = i as f32 / steps as f32;
        let x = (a[0] + (b[0] - a[0]) * t) as i32;
        let y = (a[1] + (b[1] - a[1]) * t) as i32;
        if x >= x0 && x < x0 + panel as i32 && y >= 0 && y < panel as i32 {
            let i = ((y as u32 * img.width + x as u32) * 4) as usize;
            for k in 0..3 {
                img.rgba[i + k] /= 2;
            }
        }
    }
}
