//! Check images: the posed body drawn by `mm-render` (BRender's lighting, textures and
//! back-face culling, in truecolor) from several directions, one tile per view, optionally
//! with triangle edges on top.

use mm_chunky::ChunkyFile;
use mm_image::{Palette, RgbaImage};
use mm_model::BodyPart;
use mm_render::{Assets, Camera, Clear, ColorMode, Light, RenderOptions, Renderer, SceneDesc};

/// How the views project.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum Projection {
    /// (Nearly) orthographic: a telephoto camera far away (0.5° field of view), so
    /// front/side/top views are true elevations.
    Ortho,
    /// Perspective with 3DMM's typical field of view.
    Perspective,
}

impl Projection {
    fn fov(self) -> f32 {
        match self {
            Projection::Ortho => 0.5f32.to_radians(),
            Projection::Perspective => 0.7,
        }
    }
}

/// A named view direction for an orbit camera ([`Camera::framing`]).
pub struct View {
    pub yaw: f32,
    pub pitch: f32,
}

/// Front, right side, top and a three-quarter view.
pub fn standard_views() -> Vec<View> {
    use std::f32::consts::FRAC_PI_2;
    vec![
        View {
            yaw: 0.0,
            pitch: 0.0,
        },
        View {
            yaw: FRAC_PI_2,
            pitch: 0.0,
        },
        View {
            yaw: 0.0,
            pitch: FRAC_PI_2 - 1e-3,
        },
        View {
            yaw: 0.7,
            pitch: 0.35,
        },
    ]
}

/// Render `parts` (from a body of a template in `file`) into one image with a
/// `panel`×`panel` tile per view.
pub fn render<M>(
    parts: &[BodyPart<'_, M>],
    file: &ChunkyFile,
    views: &[View],
    panel: u32,
    wire: bool,
    projection: Projection,
) -> Result<RgbaImage, String> {
    let palette = Palette::studio();
    let renderer = Renderer::new(palette.clone(), RenderOptions::smooth());
    let mut assets = Assets::new(renderer.shade_table().rows());
    assets.prepare_body(file, parts);
    let objects = assets.body_objects(parts, |_| None);
    let lights = Light::default_rig();
    let w = panel
        .checked_mul(views.len().max(1) as u32)
        .ok_or("image too wide")?;
    let mut img = RgbaImage {
        width: w,
        height: panel,
        rgba: vec![0; w as usize * panel as usize * 4],
    };
    let Some((lo, hi)) = mm_render::world_bounds(&objects) else {
        return Ok(img);
    };
    for (vi, view) in views.iter().enumerate() {
        let camera = Camera::framing(lo, hi, view.yaw, view.pitch, 1.0, projection.fov(), 1.0);
        let scene = SceneDesc {
            camera,
            background: None,
            clear: Clear::Rgba([40, 44, 52, 255]),
            lights: &lights,
            objects: &objects,
        };
        let mut target =
            mm_render::Target::new(panel, panel, ColorMode::TrueColor).ok_or("tile too large")?;
        renderer
            .render(&scene, &mut target)
            .map_err(|e| format!("render: {e}"))?;
        let mut tile = target.to_rgba(&palette);
        if wire {
            for o in &objects {
                for f in &o.mesh.faces {
                    let s = f.vertices.map(|i| {
                        let p = o
                            .to_world
                            .transform_point(o.mesh.vertices[i as usize].position);
                        camera.project(p, panel, panel)
                    });
                    for k in 0..3 {
                        if let (Some(a), Some(b)) = (s[k], s[(k + 1) % 3]) {
                            line(&mut tile, a, b);
                        }
                    }
                }
            }
        }
        for y in 0..panel as usize {
            let row = &tile.rgba[y * panel as usize * 4..(y + 1) * panel as usize * 4];
            let at = (y * w as usize + vi * panel as usize) * 4;
            img.rgba[at..at + row.len()].copy_from_slice(row);
        }
    }
    Ok(img)
}

fn line(img: &mut RgbaImage, a: (f32, f32, f32), b: (f32, f32, f32)) {
    let steps = ((b.0 - a.0).abs().max((b.1 - a.1).abs()).ceil() as i32).clamp(1, 4096);
    for i in 0..=steps {
        let t = i as f32 / steps as f32;
        let x = (a.0 + (b.0 - a.0) * t).floor();
        let y = (a.1 + (b.1 - a.1) * t).floor();
        if x >= 0.0 && y >= 0.0 && (x as u32) < img.width && (y as u32) < img.height {
            let i = ((y as u32 * img.width + x as u32) * 4) as usize;
            for k in 0..3 {
                img.rgba[i + k] = img.rgba[i + k] / 2 + 100;
            }
        }
    }
}
