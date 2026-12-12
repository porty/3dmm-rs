//! Pictures of an actor doing any of its actions, without changing the movie (feature
//! `render`): what the Studio's action browser shows (`BRWA` in `SRC/STUDIO/BROWSER.CPP`,
//! through the actor preview entity, `APE` in `SRC/STUDIO/APE.CPP`).
//!
//! [`ActionPoser`] holds the body of an actor as it is at a frame of a scene: its template
//! and what it wears there. [`ActionPoser::pose`] puts a cel of an action on a copy of it,
//! as `TMPL::FSetActnCel` does when the action is applied at that frame, so the picture is
//! the actor the stage would show. The actor is walked to the frame on its own, and the
//! sounds that come up on the way go nowhere.
//!
//! [`ActionRenderer`] draws it as the Studio does: at the origin, in the template's rest
//! orientation turned −30° about y (3-D text isn't turned), with one light, on nothing
//! (transparent pixels). The Studio frames the action's first cel; here the camera frames
//! all of them ([`ActionPoser::bounds`]), so it stands still and nothing is cut off.

use std::collections::HashMap;
use std::sync::Arc;

use mm_chunky::ChunkyFile;
use mm_content::Tag;
use mm_core::{Error, Result};
use mm_image::{Palette, RgbaImage};
use mm_math::{Mat34, Vec3};
use mm_model::Model;
use mm_render::math::{rotate_x, rotate_y};
use mm_render::{
    Assets, Camera, Clear, Light, LightKind, Material, RenderOptions, Renderer, SceneDesc, Target,
    Texture,
};

use crate::load::{Body, LoadedMaterial, Movie};
use crate::play::actor::{ActorPlay, ActorSink, ActorSoundRequest, BodyState, SetMaterial};

/// How long a cel of an action shows (`kdtimFrame`, a sixth of a second), in seconds.
pub const CEL_S: f64 = 1.0 / 6.0;

/// The turn of `BRWA::FBuildGst`'s `SetCustomView`.
const TURN: f32 = -30.0;
/// The field of view (the Studio's is 60°, which bends an actor seen this close).
const FOV: f32 = 35.0;
/// Room around the actor.
const MARGIN: f32 = 1.06;
/// More vertices than this, over all cels, are bounded by their models' boxes.
const MAX_BOUND_VERTICES: usize = 2_000_000;
/// An action of more cels than this (a damaged one: the longest of the Studio's have a few
/// dozen) is bounded by that many of them, evenly spread.
const MAX_BOUND_CELS: usize = 1000;

/// Rows of the studio's shade tables.
const SHADE_ROWS: usize = 16;

/// Runs an actor's events for the state of its body alone.
struct Silent<'a>(&'a Movie);

impl ActorSink for Silent<'_> {
    fn sound(&mut self, _arid: i32, _req: ActorSoundRequest) {}
    fn material(&self, tag: &Tag) -> Option<Arc<LoadedMaterial>> {
        self.0.material(tag).cloned()
    }
    fn warn(&mut self, _msg: String) {}
}

/// An actor's body at a frame, ready to be put into any cel of any of its actions.
#[derive(Debug)]
pub struct ActionPoser {
    body: Arc<Body>,
    state: BodyState,
    bounds: HashMap<usize, Option<(Vec3, Vec3)>>,
}

impl ActionPoser {
    /// Actor `index` (in [`crate::SceneFile::actors`], as [`crate::ActorFrame::index`]) of
    /// scene `scene` at `frame`. `None` if there is no such actor, its template didn't
    /// load, or the template's body parts are no tree.
    pub fn new(movie: &Movie, scene: usize, index: usize, frame: i32) -> Option<ActionPoser> {
        let file = movie.data.scenes.get(scene)?.actors.get(index)?;
        let body = movie.scenes.get(scene)?.bodies.get(index)?.clone()?;
        let mut a = ActorPlay::new(body.clone(), index, file);
        a.goto_frame(frame, &mut Silent(movie));
        let mut state = a.state.take()?;
        let rest = body.template.header.rest_matrix();
        state.locate(if body.is_text() {
            rest
        } else {
            rest.then(&rotate_y(TURN.to_radians()))
        });
        Some(ActionPoser {
            body,
            state,
            bounds: HashMap::new(),
        })
    }

    /// The actor's template.
    pub fn body(&self) -> &Arc<Body> {
        &self.body
    }

    /// Take the place of `self`, made for another frame or after an edit, keeping the
    /// [bounds](Self::bounds) that are the same. Returns whether pictures of action `anid`
    /// are the same as before.
    pub fn update(&mut self, now: ActionPoser, anid: usize) -> bool {
        let t = now.body.template.clone();
        if !Arc::ptr_eq(&t, &self.body.template) || !Arc::ptr_eq(&now.body.file, &self.body.file) {
            *self = now;
            return false;
        }
        // Parts with another model matter to the actions with a cel that leaves them one.
        let other: Vec<usize> = (0..now.state.part_count())
            .filter(|&i| now.state.part_model(i) != self.state.part_model(i))
            .collect();
        let same_models = |anid: usize| {
            other.is_empty()
                || t.actions.get(anid).is_some_and(|a| {
                    a.cels.iter().all(|c| {
                        other.iter().all(|&i| {
                            c.parts
                                .get(i)
                                .is_some_and(|p| p.model != mm_model::tmpl::CHID_MODEL_NIL)
                        })
                    })
                })
        };
        let same_costume = (0..now.state.set_count()).all(|i| {
            use mm_model::PartSetMaterial as P;
            match (
                self.state.part_set_material(i),
                now.state.part_set_material(i),
            ) {
                (Some(P::None), Some(P::None)) => true,
                (Some(P::Cmtl(a)), Some(P::Cmtl(b))) => a == b,
                (Some(P::Mtrl(a)), Some(P::Mtrl(b))) => match (a, b) {
                    (SetMaterial::Generic(a), SetMaterial::Generic(b)) => Arc::ptr_eq(a, b),
                    (
                        SetMaterial::Solid { base, range },
                        SetMaterial::Solid { base: b, range: r },
                    ) => (base, range) == (b, r),
                    _ => false,
                },
                _ => false,
            }
        });
        let same = same_costume && same_models(anid);
        self.bounds.retain(|&a, _| same_models(a));
        self.body = now.body;
        self.state = now.state;
        same
    }

    /// The body in cel `cel` (wrapped) of action `anid`. Fails for an action without cels
    /// or a damaged one.
    pub fn pose(&self, anid: usize, cel: usize) -> Result<BodyState> {
        let mut b = self.state.clone();
        let cel = i64::try_from(cel).unwrap_or(0);
        b.set_action_cel(&self.body.template, anid, cel)?;
        Ok(b)
    }

    /// The box around everything drawn in any cel of action `anid`, along the view's axes.
    /// `None` if nothing is. Worked out once per action.
    pub fn bounds(&mut self, anid: usize) -> Option<(Vec3, Vec3)> {
        if let Some(b) = self.bounds.get(&anid) {
            return *b;
        }
        let b = self.find_bounds(anid);
        self.bounds.insert(anid, b);
        b
    }

    fn find_bounds(&self, anid: usize) -> Option<(Vec3, Vec3)> {
        let t = &self.body.template;
        let cels = t.actions.get(anid)?.cels.len();
        let mut min = Vec3::new(f32::MAX, f32::MAX, f32::MAX);
        let mut max = Vec3::new(f32::MIN, f32::MIN, f32::MIN);
        let mut add = |m: &Mat34, p: Vec3| {
            let p = m.transform_point(p);
            if p.x.is_finite() && p.y.is_finite() && p.z.is_finite() {
                min = Vec3::new(min.x.min(p.x), min.y.min(p.y), min.z.min(p.z));
                max = Vec3::new(max.x.max(p.x), max.y.max(p.y), max.z.max(p.z));
            }
        };
        // The box of each model, for the actions with too many vertices to go through.
        let mut boxes: HashMap<mm_chunky::ChunkId, Option<(Vec3, Vec3)>> = HashMap::new();
        let mut left = MAX_BOUND_VERTICES;
        for cel in (0..cels).step_by(cels.div_ceil(MAX_BOUND_CELS).max(1)) {
            // A damaged cel shows nothing: the others are framed.
            let Ok(mut b) = self.pose(anid, cel) else {
                continue;
            };
            let Ok(parts) = b.parts(t) else { continue };
            for p in parts {
                let n = p.model.vertices.len();
                if n <= left {
                    left -= n;
                    for v in points(p.model) {
                        add(&p.world, v);
                    }
                } else if let Some((lo, hi)) = *boxes
                    .entry(p.model_chunk)
                    .or_insert_with(|| model_box(p.model))
                {
                    for i in 0..8 {
                        let pick = |bit: usize, a, b| if i & bit == 0 { a } else { b };
                        let v = Vec3::new(
                            pick(1, lo.x, hi.x),
                            pick(2, lo.y, hi.y),
                            pick(4, lo.z, hi.z),
                        );
                        add(&p.world, v);
                    }
                }
            }
        }
        (min.x <= max.x).then_some((min, max))
    }

    /// The camera that shows all of action `anid` in a picture `aspect` times as wide as it
    /// is high: the same for every cel.
    pub fn camera(&mut self, anid: usize, aspect: f32) -> Option<Camera> {
        let (min, max) = self.bounds(anid)?;
        let mid = (min + max) * 0.5;
        let half = (max - min) * 0.5;
        let fov = FOV.to_radians();
        let tan = (fov / 2.0).tan();
        let aspect = aspect.max(0.01);
        // The side of the box nearest the camera fills the picture.
        let fit = (half.y / tan).max(half.x / (tan * aspect)) * MARGIN;
        let fit = fit.max(half.z * 0.1).max(0.01);
        let eye = Vec3::new(mid.x, mid.y, max.z + fit);
        (eye.x.is_finite() && eye.y.is_finite() && eye.z.is_finite()).then(|| Camera {
            to_world: Mat34::translation(eye),
            hither: fit * 0.5,
            yon: (fit + half.z * 2.0) * 2.0,
            fov,
            aspect,
        })
    }
}

fn points(m: &Model) -> impl Iterator<Item = Vec3> + '_ {
    m.vertices.iter().map(|v| Vec3::from(v.position_f32()))
}

fn model_box(m: &Model) -> Option<(Vec3, Vec3)> {
    points(m).fold(None, |b, p| {
        let (lo, hi) = b.unwrap_or((p, p));
        Some((
            Vec3::new(lo.x.min(p.x), lo.y.min(p.y), lo.z.min(p.z)),
            Vec3::new(hi.x.max(p.x), hi.y.max(p.y), hi.z.max(p.z)),
        ))
    })
}

/// Draws [`ActionPoser`]s, keeping the meshes, materials and textures it made.
#[derive(Debug)]
pub struct ActionRenderer {
    renderer: Renderer,
    light: Light,
    /// What was made from a template's file.
    assets: Option<(Arc<ChunkyFile>, Assets)>,
    /// Generic materials, by file and number, and 3-D text's solid ones.
    generic: Vec<(Arc<ChunkyFile>, u32, Material)>,
    solid: HashMap<(u8, u8), Material>,
    target: Option<Target>,
}

impl Default for ActionRenderer {
    fn default() -> Self {
        // `APE::_FInit`'s light.
        let to_world = rotate_x((-40f32).to_radians()).then(&rotate_y((-40f32).to_radians()));
        ActionRenderer {
            renderer: Renderer::new(Palette::studio(), RenderOptions::smooth()),
            light: Light {
                to_world,
                kind: LightKind::Direct,
                attenuation: [1.0, 0.0, 0.0],
                view_space: false,
            },
            assets: None,
            generic: Vec::new(),
            solid: HashMap::new(),
            target: None,
        }
    }
}

impl ActionRenderer {
    /// The colours to draw with: those of the actor's scene
    /// ([`mm_bkgd::Background::screen_palette`]).
    pub fn set_palette(&mut self, palette: Palette) {
        self.renderer.set_palette(palette);
    }

    /// The picture of cel `cel` of action `anid`, `size` pixels large, each the average of
    /// `samples`² ones; transparent where the actor isn't.
    pub fn render(
        &mut self,
        poser: &mut ActionPoser,
        anid: usize,
        cel: usize,
        size: (u32, u32),
        samples: u32,
    ) -> Result<RgbaImage> {
        let samples = samples.max(1);
        let (w, h) = (
            size.0.max(1).saturating_mul(samples),
            size.1.max(1).saturating_mul(samples),
        );
        let mode = self.renderer.options.mode;
        if self
            .target
            .as_ref()
            .is_none_or(|t| (t.width(), t.height()) != (w, h))
        {
            self.target = Target::new(w, h, mode);
        }
        let camera = poser.camera(anid, size.0.max(1) as f32 / size.1.max(1) as f32);
        let mut state = poser.pose(anid, cel)?;
        let body = &poser.body;
        let parts: Vec<_> = state.parts_in_draw_order(&body.template)?.collect();

        if self
            .assets
            .as_ref()
            .is_none_or(|(f, _)| !Arc::ptr_eq(f, &body.file))
        {
            self.assets = Some((body.file.clone(), Assets::new(SHADE_ROWS)));
        }
        let Some((_, assets)) = self.assets.as_mut() else {
            return Err(Error::invalid("no assets"));
        };
        assets.prepare_body(&body.file, &parts);
        for p in &parts {
            match p.material {
                mm_model::PartMaterial::Generic(SetMaterial::Generic(g)) => {
                    let cno = g.material.cno.0;
                    if find_generic(&self.generic, g).is_none() {
                        // A texture that can't be read leaves the material plain.
                        let tex = g
                            .material
                            .load_texture(&g.file)
                            .ok()
                            .flatten()
                            .and_then(|t| Texture::from_tmap(&t).ok())
                            .map(Arc::new);
                        let m = Material::from_mtrl(&g.material, tex, SHADE_ROWS);
                        self.generic.push((g.file.clone(), cno, m));
                    }
                }
                mm_model::PartMaterial::Generic(&SetMaterial::Solid { base, range }) => {
                    self.solid
                        .entry((base, range))
                        .or_insert_with(|| Material::solid(base, range));
                }
                _ => {}
            }
        }
        let (generic, solid) = (&self.generic, &self.solid);
        let objects = match camera {
            Some(_) => assets.body_objects(&parts, |m| match m {
                SetMaterial::Generic(g) => find_generic(generic, g),
                SetMaterial::Solid { base, range } => solid.get(&(*base, *range)),
            }),
            None => Vec::new(),
        };
        let scene = SceneDesc {
            camera: camera
                .unwrap_or_else(|| Camera::orbit(Vec3::ZERO, 0.0, 0.0, 1.0, FOV.to_radians(), 1.0)),
            background: None,
            clear: Clear::Transparent,
            lights: std::slice::from_ref(&self.light),
            objects: &objects,
        };
        let Some(target) = self.target.as_mut() else {
            return Err(Error::invalid(format!("a picture of {w} x {h} pixels")));
        };
        self.renderer.render(&scene, target)?;
        // Materials of other actors go, and of the movie as it was before an edit.
        self.generic.retain(|(f, cno, _)| {
            parts.iter().any(|p| match p.material {
                mm_model::PartMaterial::Generic(SetMaterial::Generic(g)) => {
                    g.material.cno.0 == *cno && Arc::ptr_eq(&g.file, f)
                }
                _ => false,
            })
        });
        Ok(target.resolve(samples, self.renderer.palette()))
    }
}

fn find_generic<'a>(
    made: &'a [(Arc<ChunkyFile>, u32, Material)],
    g: &LoadedMaterial,
) -> Option<&'a Material> {
    made.iter()
        .find(|(f, cno, _)| *cno == g.material.cno.0 && Arc::ptr_eq(f, &g.file))
        .map(|(_, _, m)| m)
}
