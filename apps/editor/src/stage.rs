//! The stage: the document played from its saved form (`docs/editor-design.md` §6, level
//! 2: `MovieDoc::to_bytes` → `Movie::load_bytes` → `Player::seek`), drawn by the movie
//! player's frame renderer, and the geometry of the mouse tools: picking an actor under a
//! pixel and finding the floor point under a pixel (§9, "3-D placement").

use std::collections::HashMap;
use std::sync::Arc;

use mm_content::Library;
use mm_edit::{MovieDoc, SaveOptions};
use mm_image::{RgbaImage, Zbmp};
use mm_math::Vec3;
use mm_movie::file::SceneEventKind;
use mm_movie::play::TextBoxFrame;
use mm_movie::render::{FrameRenderer, RenderSettings, STAGE};
use mm_movie::{ActorFrame, FrameState, Movie, Player, PlayerOptions, ShotKind};
use mm_render::Camera;

/// The playable form of one state of the document.
pub struct Preview {
    /// The document generation it was made from.
    pub generation: u64,
    pub movie: Arc<Movie>,
    player: Player,
    renderer: FrameRenderer,
    /// Depth buffers of camera views, by (scene, camera).
    depth: HashMap<(usize, i32), Option<Arc<Zbmp>>>,
}

impl Preview {
    /// Serialise the document and load it for playback.
    pub fn build(lib: &Library, doc: &MovieDoc, generation: u64) -> Result<Preview, String> {
        let bytes = doc
            .to_bytes(&SaveOptions::default())
            .map_err(|e| format!("preview: {e}"))?;
        let movie = Arc::new(Movie::load_bytes(lib, bytes).map_err(|e| format!("preview: {e}"))?);
        let renderer = FrameRenderer::new(movie.clone(), RenderSettings::default())
            .map_err(|e| format!("preview: {e}"))?;
        Ok(Preview {
            generation,
            player: Player::new(movie.clone(), PlayerOptions::default()),
            movie,
            renderer,
            depth: HashMap::new(),
        })
    }

    /// The picture of frame `frame` of scene `scene` (posed), leaving the player after it,
    /// with the text boxes of that frame ([`edit_time_boxes`]).
    pub fn frame(&mut self, scene: usize, frame: i32) -> Option<FrameState> {
        let mut f = self.player.seek(scene, frame)?;
        if f.scene != scene {
            return None;
        }
        edit_time_boxes(&self.movie, &mut f);
        Some(f)
    }

    /// The next movie frame the player makes (text and scroll pictures are skipped), with
    /// the text boxes of its frame ([`edit_time_boxes`]), so a box shows from its first
    /// frame, even the last of a scene, whose text picture playback skips.
    pub fn next_frame(&mut self) -> Option<FrameState> {
        loop {
            let mut f = self.player.next_frame()?;
            if f.kind == ShotKind::Frame {
                edit_time_boxes(&self.movie, &mut f);
                return Some(f);
            }
        }
    }

    /// Where actor `arid` is (its root's position) at each frame of scene `scene` it is
    /// on stage in: a pass of the scene without posing.
    pub fn track(&self, scene: usize, first: i32, arid: i32) -> Vec<(i32, Vec3)> {
        let mut p = Player::new(
            self.movie.clone(),
            PlayerOptions {
                pose: false,
                ..PlayerOptions::default()
            },
        );
        let mut out = Vec::new();
        let mut f = p.seek(scene, first);
        while let Some(st) = f {
            if st.scene != scene || out.len() > 100_000 {
                break;
            }
            if st.kind == ShotKind::Frame
                && let Some(a) = st.actors.iter().find(|a| a.arid == arid)
            {
                out.push((st.frame, a.root.translation_part()));
            }
            f = p.next_frame();
        }
        out
    }

    /// Draw a picture (544 × 306).
    pub fn render(&mut self, f: &FrameState) -> RgbaImage {
        self.renderer.render(f)
    }

    /// Render problems met so far (taken).
    pub fn take_errors(&mut self) -> Vec<String> {
        std::mem::take(&mut self.renderer.errors)
    }

    /// The camera of view `camera` of scene `scene`'s background.
    pub fn camera(&self, scene: usize, camera: i32) -> Option<Camera> {
        let b = self.movie.scenes.get(scene)?.background.as_ref()?;
        let c = b.background.cameras.get(usize::try_from(camera).ok()?)?;
        Some(Camera::from_record(&c.record))
    }

    /// The pre-rendered depth of view `camera` of scene `scene` (`ZBMP`).
    pub fn depth(&mut self, scene: usize, camera: i32) -> Option<Arc<Zbmp>> {
        let movie = self.movie.clone();
        self.depth
            .entry((scene, camera))
            .or_insert_with(|| {
                let b = movie.scenes.get(scene)?.background.as_ref()?;
                let v = b
                    .background
                    .view(&b.file, usize::try_from(camera).ok()?)
                    .ok()?;
                Some(Arc::new(v.depth))
            })
            .clone()
    }
}

/// Give `f` the text boxes visible at its frame, as the editor shows them
/// (`SCEN::FGotoFrm` forces every box to the frame it goes to). The player's frame picture
/// still has the boxes of the frame before: playback changes them one frame command later
/// (a text picture), which the stage does not show. Boxes keep their scroll where the
/// picture has one.
pub fn edit_time_boxes(movie: &Movie, f: &mut FrameState) {
    let Some(sf) = movie.data.scenes.get(f.scene) else {
        return;
    };
    let old = std::mem::take(&mut f.text_boxes);
    f.text_boxes = sf
        .start_events
        .iter()
        .filter_map(|ev| match ev.kind {
            SceneEventKind::AddTextBox {
                text_box: Some(t), ..
            } => Some(t),
            _ => None,
        })
        .filter_map(|t| {
            let b = sf.text_boxes.get(t)?;
            b.visible_at(f.frame).then(|| TextBoxFrame {
                index: t,
                rect: b.rect,
                story: b.story,
                scroll: old.iter().find(|o| o.index == t).map_or(0, |o| o.scroll),
            })
        })
        .collect();
}

/// The stage size in pixels.
pub fn stage_size() -> (u32, u32) {
    STAGE
}

/// The floor point under stage pixel `(x, y)`, as world `(x, z)`: where the ray through
/// the pixel meets the floor (y = 0, where `_GetNewOrigin` and every placement point of
/// the shipped backgrounds put actors). Where the background's depth buffer says scenery
/// hides the floor there (or the ray never reaches the floor), the point is the one
/// below the visible surface, so a click on a table puts the actor at the table.
pub fn floor_point(cam: &Camera, depth: Option<&Zbmp>, x: f32, y: f32) -> Option<(f32, f32)> {
    let (w, h) = STAGE;
    let floor = cam.ray_plane_y(x, y, w, h, 0.0);
    let surface = depth
        .and_then(|z| z.get(x.max(0.0) as u32, y.max(0.0) as u32))
        .and_then(|word| cam.distance_of_zbuffer(word))
        .map(|d| {
            let (o, dir) = cam.ray(x, y, w, h);
            (d, o + dir * d)
        });
    let floor_depth = |p: Vec3| -cam.world_to_view().transform_point(p).z;
    let p = match (floor, surface) {
        // Something stands in front of the floor (a little slack for rounding).
        (Some(f), Some((d, s))) if floor_depth(f) > d * 1.02 + 0.05 => s,
        (Some(f), _) => f,
        (None, Some((_, s))) => s,
        (None, None) => return None,
    };
    (p.x.is_finite() && p.z.is_finite()).then_some((p.x, p.z))
}

/// The point at height `plane_y` under stage pixel `(x, y)`.
pub fn plane_point(cam: &Camera, plane_y: f32, x: f32, y: f32) -> Option<Vec3> {
    let (w, h) = STAGE;
    cam.ray_plane_y(x, y, w, h, plane_y)
        .filter(|p| p.x.is_finite() && p.z.is_finite())
}

/// How far (horizontally, from the camera) a floor point under the mouse may be, as a
/// multiple of the distance of the point pressed: beyond it the mouse is near the horizon,
/// where a pixel is a huge distance, and motion is mapped as retail maps all of it
/// ([`relative_motion`]).
pub const FAR_FACTOR: f32 = 6.0;

/// Positions are kept within this many world units of the origin (half of
/// `mm_edit::path::WORLD_MAX`, so a path made of them stays in the world).
pub const WORLD_LIMIT: f32 = (mm_edit::path::WORLD_MAX >> 17) as f32;

/// Horizontal distance from the camera to `p`.
pub fn ground_distance(cam: &Camera, p: Vec3) -> f32 {
    let c = cam.position();
    ((p.x - c.x).powi(2) + (p.z - c.z).powi(2)).sqrt()
}

/// The point at height `plane_y` under stage pixel `(x, y)`, if it is a usable distance
/// away: no further from the camera than `limit` (horizontally) and inside the world.
pub fn near_plane_point(cam: &Camera, plane_y: f32, x: f32, y: f32, limit: f32) -> Option<Vec3> {
    plane_point(cam, plane_y, x, y).filter(|&p| {
        ground_distance(cam, p) <= limit && p.x.abs() <= WORLD_LIMIT && p.z.abs() <= WORLD_LIMIT
    })
}

/// The farthest a dragged point may go from the camera, for a drag pressed at `at`.
pub fn far_limit(cam: &Camera, at: Vec3) -> f32 {
    (ground_distance(cam, at) * FAR_FACTOR).max(50.0)
}

/// `p` kept inside the world ([`WORLD_LIMIT`]).
pub fn in_world(p: Vec3) -> Vec3 {
    let c = |v: f32| v.clamp(-WORLD_LIMIT, WORLD_LIMIT);
    Vec3::new(c(p.x), c(p.y), c(p.z))
}

/// Retail's mouse motion on the floor (`MVU::MouseToWorld` and `_MouseDrag`): a mouse
/// motion of `(dx, dy)` stage pixels (down positive) is `dx` along the camera's right
/// and `dy` towards the camera (both flattened onto the floor: `BKGD::_bmat34Mouse` is
/// the camera's turn about Y), scaled by 0.2 world units a pixel while recording
/// (`krScaleMouseRecord`; else 0.02, `krScaleMouseNonRecord`) times 1.1 × the actor's
/// depth from the camera / 100 (at least 1; `kzrMouseScalingFactor`).
pub fn relative_motion(cam: &Camera, at: Vec3, dx: f32, dy: f32, record: bool) -> Vec3 {
    let flat = |v: Vec3| {
        let l = (v.x * v.x + v.z * v.z).sqrt();
        if l > 1e-6 {
            Vec3::new(v.x / l, 0.0, v.z / l)
        } else {
            Vec3::new(0.0, 0.0, 0.0)
        }
    };
    let (right, back) = (flat(cam.to_world.row(0)), flat(cam.to_world.row(2)));
    let scale = if record { 0.2 } else { 0.02 };
    let depth = ((at.z - cam.position().z).abs() / 100.0).max(1.0);
    let k = scale * depth * 1.1;
    (right * dx + back * dy) * k
}

/// World units per stage pixel upwards at world point `p` (for moving up and down).
pub fn units_per_pixel_up(cam: &Camera, p: Vec3) -> Option<f32> {
    let (w, h) = STAGE;
    let a = cam.project(p, w, h)?;
    let b = cam.project(p + Vec3::new(0.0, 1.0, 0.0), w, h)?;
    let d = (a.1 - b.1).abs();
    (d > 1e-3).then(|| 1.0 / d)
}

/// Project a world point onto the stage.
pub fn to_stage(cam: &Camera, p: Vec3) -> Option<(f32, f32)> {
    let (w, h) = STAGE;
    cam.project(p, w, h).map(|(x, y, _)| (x, y))
}

/// Set one stage pixel.
fn put(img: &mut RgbaImage, x: i32, y: i32, rgb: [u8; 3]) {
    let (w, h) = (img.width as i32, img.height as i32);
    if (0..w).contains(&x) && (0..h).contains(&y) {
        let i = ((y * w + x) * 4) as usize;
        img.rgba[i..i + 4].copy_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
    }
}

/// A 1-pixel line.
pub fn draw_line(img: &mut RgbaImage, a: (f32, f32), b: (f32, f32), rgb: [u8; 3]) {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let n = dx.abs().max(dy.abs()).ceil().min(4096.0) as i32;
    for i in 0..=n.max(1) {
        let t = i as f32 / n.max(1) as f32;
        put(
            img,
            (a.0 + dx * t).round() as i32,
            (a.1 + dy * t).round() as i32,
            rgb,
        );
    }
}

/// A filled square of side `2r + 1` around `p`.
pub fn draw_dot(img: &mut RgbaImage, p: (f32, f32), r: i32, rgb: [u8; 3]) {
    let (cx, cy) = (p.0.round() as i32, p.1.round() as i32);
    for y in cy - r..=cy + r {
        for x in cx - r..=cx + r {
            put(img, x, y, rgb);
        }
    }
}

/// A rectangle's frame (`[left, top, right, bottom]`), solid or dotted.
pub fn draw_rect(img: &mut RgbaImage, r: [i32; 4], rgb: [u8; 3], dotted: bool) {
    let [l, t, rr, b] = r;
    for x in l..=rr {
        if !dotted || (x / 3) % 2 == 0 {
            put(img, x, t, rgb);
            put(img, x, b, rgb);
        }
    }
    for y in t..=b {
        if !dotted || (y / 3) % 2 == 0 {
            put(img, l, y, rgb);
            put(img, rr, y, rgb);
        }
    }
}

/// The posed triangles of an actor projected on the stage: `[(x, y, depth); 3]` each.
fn triangles(a: &ActorFrame, cam: &Camera) -> Vec<[(f32, f32, f32); 3]> {
    let (w, h) = STAGE;
    let mut out = Vec::new();
    for p in &a.parts {
        let Some(m) = a.body.model(p.model) else {
            continue;
        };
        let pts: Vec<Option<(f32, f32, f32)>> = m
            .vertices
            .iter()
            .map(|v| {
                let [x, y, z] = v.position_f32();
                cam.project(p.world.transform_point(Vec3::new(x, y, z)), w, h)
            })
            .collect();
        for f in &m.faces {
            let [a, b, c] = f.vertices.map(|i| pts.get(i as usize).copied().flatten());
            if let (Some(a), Some(b), Some(c)) = (a, b, c) {
                out.push([a, b, c]);
            }
        }
    }
    out
}

/// The depth at `(x, y)` inside a projected triangle, if the point is in it.
fn hit(t: &[(f32, f32, f32); 3], x: f32, y: f32) -> Option<f32> {
    let [(x0, y0, z0), (x1, y1, z1), (x2, y2, z2)] = *t;
    let area = (x1 - x0) * (y2 - y0) - (x2 - x0) * (y1 - y0);
    if area.abs() < 1e-6 {
        return None;
    }
    let u = ((x1 - x) * (y2 - y) - (x2 - x) * (y1 - y)) / area;
    let v = ((x2 - x) * (y0 - y) - (x0 - x) * (y2 - y)) / area;
    let w = 1.0 - u - v;
    (u >= 0.0 && v >= 0.0 && w >= 0.0).then_some(u * z0 + v * z1 + w * z2)
}

/// The actor drawn at stage pixel `(x, y)` (the nearest one there), by arid: the pick
/// `MVU` makes through BRender (`PactrFromPt`), here by testing the posed, projected
/// triangles. Actors behind scenery (the depth buffer) are not picked there.
pub fn pick(f: &FrameState, cam: &Camera, depth: Option<&Zbmp>, x: f32, y: f32) -> Option<i32> {
    // The pixel itself, then a ring 3 pixels around it (thin limbs are hard to hit).
    let ring = [(0.0, 0.0), (3.0, 0.0), (-3.0, 0.0), (0.0, 3.0), (0.0, -3.0)];
    ring.iter()
        .find_map(|(dx, dy)| pick_at(f, cam, depth, x + dx, y + dy))
}

fn pick_at(f: &FrameState, cam: &Camera, depth: Option<&Zbmp>, x: f32, y: f32) -> Option<i32> {
    let scenery = depth
        .and_then(|z| z.get(x.max(0.0) as u32, y.max(0.0) as u32))
        .and_then(|w| cam.distance_of_zbuffer(w))
        .map(|d| cam.depth_of_distance(d));
    let mut best: Option<(f32, i32)> = None;
    for a in &f.actors {
        for t in triangles(a, cam) {
            if let Some(z) = hit(&t, x, y)
                && scenery.is_none_or(|s| z <= s + 1e-4)
                && best.is_none_or(|(bz, _)| z < bz)
            {
                best = Some((z, a.arid));
            }
        }
    }
    best.map(|(_, arid)| arid)
}

/// The screen rectangle `[left, top, right, bottom]` an actor covers.
pub fn bounds(f: &FrameState, arid: i32, cam: &Camera) -> Option<[f32; 4]> {
    let a = f.actors.iter().find(|a| a.arid == arid)?;
    let mut r = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
    for t in triangles(a, cam) {
        for (x, y, _) in t {
            r = [r[0].min(x), r[1].min(y), r[2].max(x), r[3].max(y)];
        }
    }
    (r[0] <= r[2]).then_some(r)
}

/// Outline `r` (2 px) on a stage picture.
pub fn draw_outline(img: &mut RgbaImage, r: [f32; 4], rgb: [u8; 3]) {
    let [l, t, rr, b] = [r[0] - 3.0, r[1] - 3.0, r[2] + 3.0, r[3] + 3.0].map(|v| v.round() as i32);
    for k in 0..2 {
        for x in l..=rr {
            // Dashed, so the outline reads over any colour.
            if (x / 4) % 2 == 0 {
                put(img, x, t + k, rgb);
                put(img, x, b - k, rgb);
            }
        }
        for y in t..=b {
            if (y / 4) % 2 == 0 {
                put(img, l + k, y, rgb);
                put(img, rr - k, y, rgb);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn triangle_hits() {
        let t = [(0.0, 0.0, 0.5), (10.0, 0.0, 0.5), (0.0, 10.0, 0.5)];
        assert!((hit(&t, 2.0, 2.0).unwrap() - 0.5).abs() < 1e-6);
        assert!(hit(&t, 8.0, 8.0).is_none());
        // Either winding.
        let t2 = [t[0], t[2], t[1]];
        assert!(hit(&t2, 2.0, 2.0).is_some());
    }

    #[test]
    fn floor_under_the_stage_centre() {
        let cam = Camera::orbit(Vec3::ZERO, 0.3, 0.4, 10.0, 0.8, 544.0 / 306.0);
        let (x, z) = floor_point(&cam, None, 272.0, 153.0).unwrap();
        assert!(x.abs() < 1e-3 && z.abs() < 1e-3, "{x} {z}");
    }
}
