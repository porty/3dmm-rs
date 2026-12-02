//! Drawing a template with `mm-render`: pack thumbnails and the round-trip comparisons.

use mm_chunky::ChunkyFile;
use mm_core::{Error, Result};
use mm_image::Palette;
use mm_model::{ActorTemplate, Body, Outfit, Vec3};
use mm_render::{
    Assets, Camera, Clear, ColorMode, Light, RenderOptions, Renderer, SceneDesc, Target,
};

/// What to draw.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shot {
    pub action: usize,
    pub cel: i64,
    /// Costume choice ([`ActorTemplate::costume_variant`]).
    pub costume: usize,
    /// Orbit angles for [`Camera::framing`] (radians).
    pub yaw: f32,
    pub pitch: f32,
}

impl Default for Shot {
    fn default() -> Self {
        // The three-quarter view the shipped thumbnails show.
        Shot {
            action: 0,
            cel: 0,
            costume: 0,
            yaw: 0.5,
            pitch: 0.25,
        }
    }
}

/// The world bounds of a pose (rest orientation applied), if anything is drawn.
pub fn pose_bounds(
    file: &ChunkyFile,
    t: &ActorTemplate,
    shot: &Shot,
) -> Result<Option<(Vec3, Vec3)>> {
    let renderer = Renderer::new(Palette::studio(), RenderOptions::faithful());
    let mut assets = Assets::new(renderer.shade_table().rows());
    let mut body = posed(t, shot)?;
    let parts: Vec<_> = body.parts(t)?.collect();
    assets.prepare_body(file, &parts);
    let objects = assets.body_objects(&parts, |_| None);
    Ok(mm_render::world_bounds(&objects))
}

fn posed(t: &ActorTemplate, shot: &Shot) -> Result<Body> {
    let mut body = Body::new(t).or_else(|_| Body::bare(t))?;
    body.wear(t, &Outfit::from(&t.costume_variant(shot.costume)))?;
    body.set_action_cel(t, shot.action, shot.cel)?;
    body.locate(t.header.rest_matrix());
    Ok(body)
}

/// A camera framing `bounds` from the shot's angles.
pub fn camera_for(bounds: (Vec3, Vec3), shot: &Shot, aspect: f32) -> Camera {
    Camera::framing(bounds.0, bounds.1, shot.yaw, shot.pitch, 1.0, 0.7, aspect)
}

/// Draw a pose (BRender-faithful, indexed; the background is index 0) with `camera`, or
/// framed by its own bounds.
pub fn render_pose(
    file: &ChunkyFile,
    t: &ActorTemplate,
    shot: &Shot,
    width: u32,
    height: u32,
    camera: Option<Camera>,
) -> Result<Target> {
    let renderer = Renderer::new(Palette::studio(), RenderOptions::faithful());
    let mut assets = Assets::new(renderer.shade_table().rows());
    let mut body = posed(t, shot)?;
    let parts: Vec<_> = body.parts(t)?.collect();
    assets.prepare_body(file, &parts);
    let objects = assets.body_objects(&parts, |_| None);
    let mut target = Target::new(width, height, ColorMode::Indexed)
        .ok_or_else(|| Error::too_large("image too large"))?;
    let camera = match camera {
        Some(c) => c,
        None => match mm_render::world_bounds(&objects) {
            Some(b) => camera_for(b, shot, width as f32 / height.max(1) as f32),
            None => return Ok(target),
        },
    };
    let lights = Light::default_rig();
    let scene = SceneDesc {
        camera,
        background: None,
        clear: Clear::Index(0),
        lights: &lights,
        objects: &objects,
    };
    renderer.render(&scene, &mut target)?;
    Ok(target)
}
