//! Turning posed templates (`mm_model::PosedPart`) into [`Object`]s, with caching.

use std::collections::HashMap;
use std::sync::Arc;

use mm_chunky::{ChunkId, ChunkyFile};
use mm_math::Vec3;
use mm_model::{ActorTemplate, PosedPart};

use crate::material::{Material, Texture};
use crate::mesh::{Mesh, bounds_of};
use crate::render::Object;

/// Prepared meshes, materials and textures of one chunky file (chunk ids are only unique
/// within a file, so keep one `Assets` per file).
#[derive(Debug, Default)]
pub struct Assets {
    meshes: HashMap<ChunkId, Mesh>,
    materials: HashMap<u32, Material>,
    textures: HashMap<ChunkId, Option<Arc<Texture>>>,
    default_material: Material,
    shade_rows: usize,
    /// Problems met while loading (missing or undecodable textures); rendering continues with
    /// the material untextured.
    pub errors: Vec<String>,
}

impl Assets {
    /// An empty cache for textured materials with a `shade_rows`-row shade table (16 in 3DMM).
    pub fn new(shade_rows: usize) -> Assets {
        Assets {
            shade_rows,
            default_material: Material::brender_default(),
            ..Assets::default()
        }
    }

    /// Prepares (once) every mesh and material `parts` use. `file` is the file the template
    /// was loaded from.
    pub fn prepare(&mut self, file: &ChunkyFile, parts: &[PosedPart<'_>]) {
        for p in parts {
            self.meshes
                .entry(p.model_chunk)
                .or_insert_with(|| Mesh::from_model(p.model));
            if let Some(m) = p.material
                && !self.materials.contains_key(&m.cno.0)
            {
                let tex = m.texture.and_then(|id| {
                    self.textures
                        .entry(id)
                        .or_insert_with(|| {
                            match m.load_texture(file).and_then(|t| match t {
                                Some(t) => Texture::from_tmap(&t).map(Some),
                                None => Ok(None),
                            }) {
                                Ok(t) => t.map(Arc::new),
                                Err(e) => {
                                    self.errors.push(format!("{id}: {e}"));
                                    None
                                }
                            }
                        })
                        .clone()
                });
                self.materials
                    .insert(m.cno.0, Material::from_mtrl(m, tex, self.shade_rows));
            }
        }
    }

    /// The prepared mesh of a model chunk.
    pub fn mesh(&self, id: ChunkId) -> Option<&Mesh> {
        self.meshes.get(&id)
    }

    /// Objects for `parts` (call [`Assets::prepare`] first; unprepared parts are skipped).
    /// A part without a material inherits its nearest ancestor's among `parts` (BRender
    /// passes materials down the actor tree), else BRender's default material.
    pub fn objects<'a>(
        &'a self,
        template: &ActorTemplate,
        parts: &[PosedPart<'_>],
    ) -> Vec<Object<'a>> {
        let by_part: HashMap<usize, Option<u32>> = parts
            .iter()
            .map(|p| (p.part, p.material.map(|m| m.cno.0)))
            .collect();
        parts
            .iter()
            .filter_map(|p| {
                let mesh = self.meshes.get(&p.model_chunk)?;
                let mut cno = p.material.map(|m| m.cno.0);
                let mut cur = p.part;
                let mut guard = 0;
                while cno.is_none() && guard < template.parents.len() {
                    let parent = *template.parents.get(cur)?;
                    if parent < 0 {
                        break;
                    }
                    cur = parent as usize;
                    cno = by_part.get(&cur).copied().flatten();
                    guard += 1;
                }
                let material = cno
                    .and_then(|c| self.materials.get(&c))
                    .unwrap_or(&self.default_material);
                Some(Object {
                    mesh,
                    to_world: p.world,
                    material,
                })
            })
            .collect()
    }
}

/// World-space bounds of objects' vertices.
pub fn world_bounds(objects: &[Object<'_>]) -> Option<(Vec3, Vec3)> {
    bounds_of(objects.iter().flat_map(|o| {
        o.mesh
            .vertices
            .iter()
            .map(move |v| o.to_world.transform_point(v.position))
    }))
}
