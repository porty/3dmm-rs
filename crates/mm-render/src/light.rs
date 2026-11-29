//! Lights as BRender's indexed lighting model sees them.
//!
//! `BKGD::_SetupLights` (`SRC/ENGINE/BKGD.CPP`) turns each `GLLT` entry into a white
//! `br_light` with `type = lt` and `attenuation_c = rIntensity`, attached to the world with the
//! entry's matrix. BRender (`fw/surface.c`, `SurfacePerScene`) then derives
//! `intensity = 1 / attenuation_c` — so a larger `rIntensity` makes the light *dimmer*; all
//! shipped lights use 1.0. A light shines down its local −Z axis; the lighting functions use
//! the +Z axis ("towards the light").

use mm_math::{Mat34, Vec3};

/// BRender light kinds (`BR_LIGHT_POINT`, `BR_LIGHT_DIRECT`, `BR_LIGHT_SPOT`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LightKind {
    /// Parallel light along the light's −Z axis.
    Direct,
    /// Omni light at the light's origin.
    Point,
    /// Spot light at the origin shining down −Z, with `cone_inner`/`cone_outer` half-angles
    /// in radians. 3DMM never sets the cones (both 0), so a 3DMM spot lights almost nothing.
    Spot { inner: f32, outer: f32 },
}

/// One light (`br_light` plus its actor transform).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Light {
    /// Light-to-world transform.
    pub to_world: Mat34,
    pub kind: LightKind,
    /// `attenuation_c`, `attenuation_l`, `attenuation_q`. Point and spot lights with
    /// non-zero `l` or `q` use the attenuating formulas.
    pub attenuation: [f32; 3],
    /// `BR_LIGHT_VIEW`: lit in view space instead of each model's space.
    pub view_space: bool,
}

impl Light {
    /// A background light (`LITE` → `BKGD::_SetupLights`); `None` for the reserved type 3.
    pub fn from_bkgd(l: &mm_bkgd::Light) -> Option<Light> {
        let kind = match l.kind()? {
            mm_bkgd::LightKind::Direct => LightKind::Direct,
            mm_bkgd::LightKind::Point => LightKind::Point,
            mm_bkgd::LightKind::Spot => LightKind::Spot {
                inner: 0.0,
                outer: 0.0,
            },
        };
        Some(Light {
            to_world: l.matrix.to_f32(),
            kind,
            attenuation: [l.intensity.to_f32(), 0.0, 0.0],
            view_space: l.view_space(),
        })
    }

    /// All lights of a background.
    pub fn from_background(b: &mm_bkgd::Background) -> Vec<Light> {
        b.lights.iter().filter_map(Light::from_bkgd).collect()
    }

    /// A white directional light shining *along* `direction` with BRender intensity
    /// `intensity` (stored as `attenuation_c = 1 / intensity`).
    pub fn directional(direction: Vec3, intensity: f32) -> Light {
        let back = (-direction).normalized();
        let back = if back.length() == 0.0 {
            Vec3::new(0.0, 0.0, 1.0)
        } else {
            back
        };
        // Any orthonormal frame with +Z = back.
        let helper = if back.y.abs() < 0.9 {
            Vec3::new(0.0, 1.0, 0.0)
        } else {
            Vec3::new(1.0, 0.0, 0.0)
        };
        let x = helper.cross(back).normalized();
        let y = back.cross(x);
        Light {
            to_world: Mat34 {
                m: [x.to_array(), y.to_array(), back.to_array(), [0.0; 3]],
            },
            kind: LightKind::Direct,
            attenuation: [1.0 / intensity.max(1e-6), 0.0, 0.0],
            view_space: false,
        }
    }

    /// The default rig for isolated rendering: one key light from the upper front left,
    /// similar to the shipped backgrounds' main lights.
    pub fn default_rig() -> Vec<Light> {
        vec![Light::directional(Vec3::new(0.45, -0.6, -0.65), 1.0)]
    }

    /// BRender's `intensity = 1 / attenuation_c` (0 if `attenuation_c` is 0, where BRender's
    /// fixed-point reciprocal would overflow).
    pub fn intensity(&self) -> f32 {
        let c = self.attenuation[0];
        if c == 0.0 || !c.is_finite() {
            0.0
        } else {
            1.0 / c
        }
    }

    /// The world-space direction the light shines in (its −Z axis).
    pub fn direction(&self) -> Vec3 {
        (-self.to_world.row(2)).normalized()
    }
}
