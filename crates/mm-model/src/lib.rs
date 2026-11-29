//! 3D Movie Maker models, materials, templates and actions.
//!
//! * [`bmdl::Model`] — `BMDL` BRender models (vertices, faces, UVs, bounds).
//! * [`mtrl::Material`], [`mtrl::CustomMaterial`] — `MTRL` / `CMTL`
//!   materials and costume pieces; textures are referenced by `TMAP` chunk id.
//! * [`tmpl`] — the raw chunks below a `TMPL`: `TMPLF`, `ACTN`, `GGCL`
//!   cels, `GLXF` matrices, `GLPI` parents, `GLBS` part sets, `GGCM` costumes.
//! * [`ActorTemplate`] — a whole template decoded, with
//!   [`ActorTemplate::pose`] composing the body part hierarchy exactly as
//!   `BODY`/`TMPL` do.
//! * [`mesh::Mesh`] / [`Model::prepare`] — BRender's model preparation: face planes and
//!   smoothing-group vertex normals (`BrModelUpdate`), for renderers and exporters.
//! * [`tdf::Font`] — `TDF ` 3-D fonts.
//!
//! Every decoder is bounds checked and never panics on malformed input.
//! See `docs/formats/models.md`.

#![forbid(unsafe_code)]

pub mod bmdl;
pub mod math;
pub mod mesh;
pub mod mtrl;
pub mod tdf;
pub mod template;
pub mod tmpl;
pub mod util;

pub use bmdl::{Face, Model, Vertex};
pub use math::{Mat34, Vec3};
pub use mesh::{Mesh, MeshFace, MeshVertex, Triangle};
pub use mtrl::{CostumePart, CustomMaterial, Material, MaterialRecord, TextureTransform};
pub use template::{Action, ActorTemplate, Costume, PosedPart};
pub use tmpl::{Cel, CelPart, Tag, TemplateHeader};
