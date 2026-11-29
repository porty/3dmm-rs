//! Render-ready meshes: BRender's model preparation (`BrModelUpdate`, `fw/prepmesh.c`).
//!
//! The preparation lives in [`mm_model::mesh`] (shared with exporters); this module
//! re-exports it. See there for the details.

pub use mm_model::mesh::{Mesh, MeshFace, MeshVertex, Triangle, bounds_of};
