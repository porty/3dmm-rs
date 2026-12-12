//! BRender's perspective camera as `BWLD` sets it up.
//!
//! `BWLD::_FInit` (`BREN/BWLD.CPP`) makes a `BR_CAMERA_PERSPECTIVE` camera whose aspect is the
//! view rectangle's (`544 / 306`), and `BWLD::SetCamera` copies `hither`, `yon` and
//! `field_of_view` from the background's `CAM` chunk. BRender's projection
//! (`BrMatrix4Perspective`, called with `-hither`, `-yon` by `BrCameraToScreenMatrix4`) is
//!
//! ```text
//! scale = cos(fov/2) / sin(fov/2)       (fov is the full vertical angle)
//! sx = x * scale / aspect     sy = y * scale     sw = -z
//! sz = z * A + B,   A = (yon + hither) / (yon - hither),   B = 2 * yon * hither / (yon - hither)
//! ```
//!
//! and the Z-buffer renderer stores `PERSP_DIV_Z(sz, sw) = -sz / sw` as a 1.31 fraction whose
//! top 16 bits are the depth-buffer word: **`z16 = 32768 · (A − B/d)`** for a point `d` units in
//! front of the camera. That is −32768 at the hither plane, 0 at `d = 2·yon·hither/(yon+hither)`
//! (≈ 2 for 3DMM's 1 / 5000 planes) and +32768 at yon. The pre-rendered `ZBMP`s hold exactly
//! these words (all shipped values lie in 14775..=32660, 0xFFFF = empty), which is why
//! `BWLD::FSetBackground` can copy them straight into BRender's Z buffer.

use mm_bkgd::CameraRecord;
use mm_math::{Mat34, Vec3};

use crate::math::{rotate_x, rotate_y, sin_cos};

/// The stage aspect ratio 3DMM uses for every camera (`kdxpWorkspace / kdypWorkspace`).
pub const STAGE_ASPECT: f32 = 544.0 / 306.0;
/// The stage size in pixels.
pub const STAGE_SIZE: (u32, u32) = (544, 306);

/// A perspective camera (BRender `br_camera` + its actor transform).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera {
    /// Camera-to-world transform (row-vector `br_matrix34`). The camera looks down its local
    /// −Z axis with +Y up.
    pub to_world: Mat34,
    /// Near plane distance (`hither_z`), > 0.
    pub hither: f32,
    /// Far plane distance (`yon_z`), > `hither`.
    pub yon: f32,
    /// Full vertical field of view in radians (`field_of_view`).
    pub fov: f32,
    /// Width / height of the projection (`aspect`).
    pub aspect: f32,
}

impl Camera {
    /// The camera `BKGD::FSetCamera` + `BWLD::SetCamera` build from a `CAM` record.
    pub fn from_record(rec: &CameraRecord) -> Camera {
        Camera {
            to_world: rec.matrix.to_f32(),
            hither: rec.hither.to_f32(),
            yon: rec.yon.to_f32(),
            fov: rec.fov.to_radians(),
            aspect: STAGE_ASPECT,
        }
    }

    /// A camera at `eye` looking at `target`, with `up` as the approximate up direction.
    /// `None` if `eye == target` or `up` is parallel to the view direction.
    pub fn look_at(eye: Vec3, target: Vec3, up: Vec3, fov: f32, aspect: f32) -> Option<Camera> {
        let z = (eye - target).normalized();
        let x = up.cross(z).normalized();
        if z.length() == 0.0 || x.length() == 0.0 {
            return None;
        }
        let y = z.cross(x);
        let dist = (eye - target).length();
        Some(Camera {
            to_world: Mat34 {
                m: [x.to_array(), y.to_array(), z.to_array(), eye.to_array()],
            },
            hither: (dist * 0.01).max(1e-3),
            yon: (dist * 100.0).max(10.0),
            fov,
            aspect,
        })
    }

    /// An orbit camera around `target`: `yaw` turns about +Y (0 = looking down −Z from +Z),
    /// `pitch` raises the eye (positive = looking down), `distance` from the target.
    pub fn orbit(
        target: Vec3,
        yaw: f32,
        pitch: f32,
        distance: f32,
        fov: f32,
        aspect: f32,
    ) -> Camera {
        let rot = rotate_x(-pitch).then(&rotate_y(yaw));
        let mut to_world = rot.then(&Mat34::translation(target));
        let back = rot.row(2) * distance;
        to_world.m[3] = (target + back).to_array();
        let distance = distance.abs().max(1e-3);
        Camera {
            to_world,
            hither: (distance * 0.02).max(1e-3),
            yon: distance * 50.0 + 10.0,
            fov,
            aspect,
        }
    }

    /// An orbit camera that frames the box `min..max` (auto-framing for viewers): the whole
    /// bounding sphere fits the smaller of the two fields of view, then `zoom` (> 1 = closer)
    /// is applied.
    pub fn framing(
        min: Vec3,
        max: Vec3,
        yaw: f32,
        pitch: f32,
        zoom: f32,
        fov: f32,
        aspect: f32,
    ) -> Camera {
        let centre = (min + max) * 0.5;
        let radius = ((max - min).length() * 0.5).max(1e-3);
        // Horizontal fov from the vertical one: tan(h/2) = aspect * tan(v/2).
        let (s, c) = sin_cos(fov as f64 / 2.0);
        let tan_v = (s / c).abs().max(1e-6);
        let tan_h = tan_v * aspect.max(1e-3) as f64;
        let tan_min = tan_v.min(tan_h);
        let sin_min = tan_min / (1.0 + tan_min * tan_min).sqrt();
        let distance = (radius as f64 / sin_min * 1.08) as f32 / zoom.max(1e-3);
        Camera::orbit(centre, yaw, pitch, distance, fov, aspect)
    }

    /// The eye position in world space.
    pub fn position(&self) -> Vec3 {
        self.to_world.row(3)
    }

    /// World-to-view transform (identity if the camera matrix is singular).
    pub fn world_to_view(&self) -> Mat34 {
        self.to_world.inverse().unwrap_or_default()
    }

    /// `cos(fov/2) / sin(fov/2)`, BRender's projection scale.
    pub fn projection_scale(&self) -> f32 {
        let (s, c) = sin_cos(self.fov as f64 / 2.0);
        if s.abs() < 1e-9 { 1e9 } else { (c / s) as f32 }
    }

    /// `(A, B)` of the depth mapping `z' = A − B/d` (see the module docs).
    pub fn depth_constants(&self) -> (f32, f32) {
        mm_image::zbmp::depth_constants(self.hither, self.yon)
    }

    /// The normalised depth `A − B/d` (−1 at hither, +1 at yon) of a point `d` units in front
    /// of the camera. The 16-bit Z-buffer word is `32768 ×` this.
    pub fn depth_of_distance(&self, d: f32) -> f32 {
        let (a, b) = self.depth_constants();
        a - b / d
    }

    /// The distance in front of the camera of a `ZBMP` / Z-buffer word, or `None` for the
    /// empty value (≥ 0x8000; BRender clears to 0xFFFF). [`mm_image::Zbmp::distance_for`].
    pub fn distance_of_zbuffer(&self, z: u16) -> Option<f32> {
        mm_image::Zbmp::distance_for(z, self.hither, self.yon)
    }

    /// The Z-buffer word BRender stores for a point `d` units in front of the camera.
    /// [`mm_image::Zbmp::depth_for`].
    pub fn zbuffer_of_distance(&self, d: f32) -> Option<u16> {
        mm_image::Zbmp::depth_for(d, self.hither, self.yon)
    }

    /// Projects a world point to `(x, y, depth)` on a `width × height` target (pixel centres
    /// at `i + 0.5`), or `None` if it is behind the hither plane.
    pub fn project(&self, p: Vec3, width: u32, height: u32) -> Option<(f32, f32, f32)> {
        let v = self.world_to_view().transform_point(p);
        let d = -v.z;
        if d < self.hither {
            return None;
        }
        let (x, y) = self.project_view(v, width, height);
        Some((x, y, self.depth_of_distance(d)))
    }

    /// The `(x, y)` of [`Camera::project`] for a point already in view space (see
    /// [`Camera::world_to_view`]), which must be in front of the camera (`v.z < 0`).
    pub fn project_view(&self, v: Vec3, width: u32, height: u32) -> (f32, f32) {
        let d = -v.z;
        let s = self.projection_scale();
        let nx = v.x * s / self.aspect / d;
        let ny = v.y * s / d;
        (
            (nx * 0.5 + 0.5) * width as f32,
            (0.5 - ny * 0.5) * height as f32,
        )
    }

    /// The inverse of [`Camera::project`]: the ray from the eye through position `(x, y)` of
    /// a `width × height` target (pixel centres at `i + 0.5`), as `(origin, direction)` in
    /// world space. The direction is scaled so that `origin + t · direction` is `t` units in
    /// front of the camera (its view-space depth is `t`), which is what Z-buffer distances
    /// ([`Camera::distance_of_zbuffer`]) measure.
    pub fn ray(&self, x: f32, y: f32, width: u32, height: u32) -> (Vec3, Vec3) {
        let s = self.projection_scale();
        let nx = x / width.max(1) as f32 * 2.0 - 1.0;
        let ny = 1.0 - y / height.max(1) as f32 * 2.0;
        // View space: the camera looks down −Z; a point at depth 1 projects to (nx, ny).
        let view_dir = Vec3::new(nx * self.aspect / s, ny / s, -1.0);
        let origin = self.position();
        let m = &self.to_world;
        let dir = m.row(0) * view_dir.x + m.row(1) * view_dir.y + m.row(2) * view_dir.z;
        (origin, dir)
    }

    /// Where the ray through `(x, y)` (see [`Camera::ray`]) meets the horizontal plane at
    /// height `plane_y`, if it does in front of the camera.
    pub fn ray_plane_y(
        &self,
        x: f32,
        y: f32,
        width: u32,
        height: u32,
        plane_y: f32,
    ) -> Option<Vec3> {
        let (o, d) = self.ray(x, y, width, height);
        if d.y.abs() < 1e-9 {
            return None;
        }
        let t = (plane_y - o.y) / d.y;
        (t > self.hither).then(|| o + d * t)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn depth_mapping_endpoints() {
        let cam = Camera {
            to_world: Mat34::IDENTITY,
            hither: 1.0,
            yon: 5000.0,
            fov: 1.0,
            aspect: STAGE_ASPECT,
        };
        assert!((cam.depth_of_distance(1.0) + 1.0).abs() < 1e-5);
        assert!((cam.depth_of_distance(5000.0) - 1.0).abs() < 1e-5);
        let z = (cam.depth_of_distance(30.0) * 32768.0) as u16;
        let d = cam.distance_of_zbuffer(z).unwrap();
        assert!((d - 30.0).abs() < 0.1, "{d}");
        assert_eq!(cam.distance_of_zbuffer(0xFFFF), None);
    }

    #[test]
    fn orbit_looks_at_target() {
        let cam = Camera::orbit(Vec3::new(1.0, 2.0, 3.0), 0.7, 0.3, 10.0, 0.8, 1.0);
        let (x, y, _) = cam.project(Vec3::new(1.0, 2.0, 3.0), 100, 100).unwrap();
        assert!(
            (x - 50.0).abs() < 1e-3 && (y - 50.0).abs() < 1e-3,
            "{x} {y}"
        );
        assert!(((cam.position() - Vec3::new(1.0, 2.0, 3.0)).length() - 10.0).abs() < 1e-3);
    }

    #[test]
    fn ray_inverts_project() {
        let cam = Camera::orbit(Vec3::new(0.5, 1.0, -2.0), 0.9, 0.4, 12.0, 0.8, STAGE_ASPECT);
        for p in [
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::new(3.0, 0.0, -4.0),
            Vec3::new(-1.0, 2.0, 1.0),
        ] {
            let (x, y, _) = cam.project(p, 544, 306).unwrap();
            let (o, d) = cam.ray(x, y, 544, 306);
            let depth = -cam.world_to_view().transform_point(p).z;
            let q = o + d * depth;
            assert!((q - p).length() < 1e-3, "{p:?} -> {q:?}");
            if p.y == 0.0 {
                let f = cam.ray_plane_y(x, y, 544, 306, 0.0).unwrap();
                assert!((f - p).length() < 1e-3, "{p:?} -> {f:?}");
            }
        }
        // Looking down at the floor from above: a ray through the top edge misses it.
        assert!(cam.ray_plane_y(272.0, 0.0, 544, 306, 50.0).is_none());
    }

    #[test]
    fn look_at_rejects_degenerate() {
        let p = Vec3::new(1.0, 1.0, 1.0);
        assert!(Camera::look_at(p, p, Vec3::new(0.0, 1.0, 0.0), 1.0, 1.0).is_none());
        let c = Camera::look_at(
            Vec3::new(0.0, 0.0, 5.0),
            Vec3::ZERO,
            Vec3::new(0.0, 1.0, 0.0),
            1.0,
            1.0,
        )
        .unwrap();
        let (x, y, _) = c.project(Vec3::ZERO, 10, 10).unwrap();
        assert!((x - 5.0).abs() < 1e-4 && (y - 5.0).abs() < 1e-4);
    }
}
