//! Turning posed templates (`mm_model::PosedPart`, or `mm_model::BodyPart` from a
//! persistent `mm_model::Body`) into [`Object`]s, with caching.

use std::collections::HashMap;
use std::sync::Arc;

use mm_chunky::{ChunkId, ChunkyFile};
use mm_math::Vec3;
use mm_model::{ActorTemplate, BodyPart, Model, PartMaterial, PosedPart};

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
            self.prepare_one(file, p.model_chunk, p.model, p.material);
        }
    }

    /// [`prepare`](Self::prepare) for the parts of a `mm_model::Body`. Generic materials
    /// (`PartMaterial::Generic`) live in other files; prepare those with an `Assets` of
    /// their own (or [`Material::from_mtrl`]) and hand them to
    /// [`body_objects`](Self::body_objects).
    pub fn prepare_body<M>(&mut self, file: &ChunkyFile, parts: &[BodyPart<'_, M>]) {
        for p in parts {
            self.prepare_one(file, p.model_chunk, p.model, p.material.custom());
        }
    }

    fn prepare_one(
        &mut self,
        file: &ChunkyFile,
        model_chunk: ChunkId,
        model: &Model,
        material: Option<&mm_model::Material>,
    ) {
        self.meshes
            .entry(model_chunk)
            .or_insert_with(|| model.prepare());
        if let Some(m) = material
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

    /// The prepared material of an `MTRL` chunk number (after a `prepare*`).
    pub fn material(&self, cno: u32) -> Option<&Material> {
        self.materials.get(&cno)
    }

    /// Objects for the parts of a `mm_model::Body` (call
    /// [`prepare_body`](Self::prepare_body) first; unprepared parts are skipped). The parts
    /// already carry BRender's inherited material; `generic` maps a generic material handle
    /// to its prepared material, and anything unresolved uses BRender's default material.
    pub fn body_objects<'a, M>(
        &'a self,
        parts: &[BodyPart<'_, M>],
        generic: impl Fn(&M) -> Option<&'a Material>,
    ) -> Vec<Object<'a>> {
        parts
            .iter()
            .filter_map(|p| {
                let mesh = self.meshes.get(&p.model_chunk)?;
                let material = match p.material {
                    PartMaterial::Custom { material, .. } => self.materials.get(&material.cno.0),
                    PartMaterial::Generic(g) => generic(g),
                    PartMaterial::None => None,
                }
                .unwrap_or(&self.default_material);
                Some(Object {
                    mesh,
                    to_world: p.world,
                    material,
                })
            })
            .collect()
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
