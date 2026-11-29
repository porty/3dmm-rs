//! A deterministic CPU renderer reproducing BRender 1.1 as 3D Movie Maker uses it.
//!
//! * [`Camera`] — BWLD's perspective camera ([`Camera::from_record`] for a background `CAM`,
//!   [`Camera::framing`] / [`Camera::orbit`] for viewers) and BRender's depth mapping.
//! * [`Light`] — background `GLLT` lights ([`Light::from_background`]) or [`Light::default_rig`].
//! * [`Mesh`] — models prepared like `BrModelUpdate` (smoothing-group vertex normals).
//! * [`Material`] / [`Texture`] — `MTRL`s: palette ramps or `TMAP` textures + [`ShadeTable`].
//! * [`Renderer::render`] — draws a [`SceneDesc`] (camera, optional [`Backdrop`], lights,
//!   [`Object`]s) into a [`Target`], either as BRender's 8-bit indices
//!   ([`ColorMode::Indexed`], faithful) or truecolor RGBA with the same lighting
//!   ([`ColorMode::TrueColor`]). Any resolution; supersample by rendering larger and
//!   [`Target::resolve`].
//! * [`Assets`] — caches meshes/materials/textures for `mm_model::PosedPart`s.
//!
//! Pure Rust, no `unsafe`, no I/O, no threads, no platform maths: the same scene gives the
//! same bits on every target, including `wasm32`. See `docs/rendering.md`.
//!
//! ```no_run
//! # use mm_render::*;
//! # fn demo(view: &mm_bkgd::View, bkgd: &mm_bkgd::Background, objects: &[Object<'_>]) {
//! let backdrop = Backdrop::from_view(view);
//! let renderer = Renderer::new(bkgd.screen_palette(&mm_image::Palette::studio()), RenderOptions::faithful());
//! let lights = Light::from_background(bkgd);
//! let scene = SceneDesc {
//!     camera: Camera::from_record(&bkgd.cameras[0].record),
//!     background: Some(&backdrop),
//!     clear: Clear::Index(0),
//!     lights: &lights,
//!     objects,
//! };
//! let mut target = Target::new(544, 306, ColorMode::Indexed).unwrap();
//! renderer.render(&scene, &mut target).expect("target mode matches the options");
//! let image = target.to_rgba(renderer.palette());
//! # }
//! ```

#![forbid(unsafe_code)]

mod assets;
pub mod camera;
pub mod light;
pub mod material;
pub mod math;
pub mod mesh;
mod render;
pub mod shade;
mod target;

pub use assets::{Assets, world_bounds};
pub use camera::{Camera, STAGE_ASPECT, STAGE_SIZE};
pub use light::{Light, LightKind};
pub use material::{Material, Texture};
pub use mesh::{Mesh, MeshFace, MeshVertex, Triangle};
pub use render::{Backdrop, Clear, Object, RenderOptions, RenderStats, Renderer, SceneDesc};
pub use shade::ShadeTable;
pub use target::{ColorMode, MAX_PIXELS, Target};
