//! 3D Movie Maker models, materials, templates and actions.
//!
//! * [`bmdl::Model`] — `BMDL` BRender models (vertices, faces, UVs, bounds).
//! * [`mtrl::Material`], [`mtrl::CustomMaterial`] — `MTRL` / `CMTL`
//!   materials and costume pieces; textures are referenced by `TMAP` chunk id.
//! * [`tmpl`] — the raw chunks below a `TMPL`: `TMPLF`, `ACTN`, `GGCL`
//!   cels, `GLXF` matrices, `GLPI` parents, `GLBS` part sets, `GGCM` costumes.
//! * [`ActorTemplate`] — a whole template decoded, with
//!   [`ActorTemplate::pose`] composing the body part hierarchy of a fresh body.
//! * [`Body`] — the persistent per-actor body state (`BODY`): cels, costumes (CMTL or
//!   generic MTRL per set, [`Outfit`]) and placement applied incrementally, models kept
//!   across `chidNil` cels, materials and models inherited down the tree as BRender does.
//! * [`mesh::Mesh`] / [`Model::prepare`] — BRender's model preparation: face planes and
//!   smoothing-group vertex normals (`BrModelUpdate`), for renderers and exporters.
//! * [`tdf::Font`] — `TDF ` 3-D fonts.
//! * [`write`] — encoders for all of the above; [`NewTemplate`] writes a whole template
//!   built from scratch (the glTF importer in `mm-gltf` uses it).
//!
//! Every decoder is bounds checked and never panics on malformed input.
//! See `docs/formats/models.md`.

#![forbid(unsafe_code)]

pub mod bmdl;
pub mod body;
pub mod build;
pub mod math;
pub mod mesh;
pub mod mtrl;
pub mod tdf;
pub mod template;
pub mod tmpl;
pub mod util;
pub mod write;

pub use bmdl::{Face, Model, PreparedVertex, Vertex};
pub use body::{Body, BodyPart, Outfit, PartMaterial, PartModel, PartSetMaterial};
pub use build::{NewAction, NewCostume, NewCostumePart, NewMaterial, NewTemplate, WriteOptions};
pub use math::{Mat34, Vec3};
pub use mesh::{Mesh, MeshFace, MeshVertex, Triangle};
pub use mtrl::{CostumePart, CustomMaterial, Material, MaterialRecord, TextureTransform};
pub use template::{Action, ActorTemplate, Costume, PosedPart};
pub use tmpl::{Cel, CelPart, Tag, TemplateHeader};
