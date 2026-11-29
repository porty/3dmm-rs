//! [`Movie`]: a decoded movie with its content resolved against a [`Library`].
//!
//! Tags are resolved the way the movie engine does (`TAGM`, `SRC/ENGINE/TAGMAN.CPP`):
//! a tag with a product sid is looked up in that product's content files; a tag with
//! sid 0 (`ksidUseCrf`) means "in the movie file itself": 3-D text templates are the
//! `TMPL` child of the actor, and user sounds are the MSND child of the *scene* with the
//! sound event's chid (`MVIE::FResolveSndTag`). sid-0 tags are never looked up in the
//! library.
//!
//! Missing content is not fatal: the affected actor, background or sound is left out
//! and a warning recorded (3DMM would refuse the scene).

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use mm_bkgd::Background;
use mm_chunky::{ChunkId, ChunkyFile};
use mm_content::{Library, SID_USE_CRF, Tag};
use mm_core::{Error, Result};
use mm_model::{ActorTemplate, Model};

use crate::file::{ActorEventKind, MovieFile, SceneEventKind, tags};
use crate::sound::SoundInfo;
use crate::tdt::{self, TdtInfo};

/// Where a resolved chunk lives.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Source {
    /// A content file of product `sid`.
    Library { sid: i32, file: String },
    /// The movie file.
    Movie,
}

impl std::fmt::Display for Source {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Source::Library { sid, file } => write!(f, "{file} (sid {sid})"),
            Source::Movie => f.write_str("movie"),
        }
    }
}

/// 3-D text details of a [`Body`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextBody {
    /// The text.
    pub text: String,
    /// `tdts` shape.
    pub shape: i32,
    /// The 3-D font tag.
    pub font: Tag,
    /// Characters that have no model in the font (drawn as nothing).
    pub missing_chars: Vec<u8>,
}

/// An actor's template, loaded.
#[derive(Debug)]
pub struct Body {
    /// The template tag as the actor refers to it.
    pub tag: Tag,
    /// The file the models, materials and textures are in (the content file, or for
    /// 3-D text the font's file).
    pub file: Arc<ChunkyFile>,
    pub source: Source,
    pub template: ActorTemplate,
    /// Set for 3-D text.
    pub text: Option<TextBody>,
    models: HashMap<ChunkId, (u32, Option<usize>)>,
}

impl Body {
    fn new(
        tag: Tag,
        file: Arc<ChunkyFile>,
        source: Source,
        template: ActorTemplate,
        text: Option<TextBody>,
    ) -> Body {
        let mut models = HashMap::new();
        for (chid, (id, _)) in &template.models {
            models.entry(*id).or_insert((*chid, None));
        }
        for (cmid, cm) in &template.custom_materials {
            for (k, p) in cm.parts.iter().enumerate() {
                if let Some((id, _)) = &p.model {
                    models.entry(*id).or_insert((*cmid, Some(k)));
                }
            }
        }
        Body {
            tag,
            file,
            source,
            template,
            text,
            models,
        }
    }

    /// The template's display name.
    pub fn name(&self) -> &str {
        &self.template.name
    }

    /// The model of a posed part (`PosedPart::model_chunk` / `FramePart::model`).
    pub fn model(&self, id: ChunkId) -> Option<&Model> {
        let &(key, part) = self.models.get(&id)?;
        match part {
            None => self.template.models.get(&key).map(|(_, m)| m),
            Some(k) => self
                .template
                .custom_materials
                .get(&key)?
                .parts
                .get(k)?
                .model
                .as_ref()
                .map(|(_, m)| m),
        }
    }

    /// Whether this is 3-D text.
    pub fn is_text(&self) -> bool {
        self.text.is_some()
    }
}

/// A resolved sound.
#[derive(Debug)]
pub struct ResolvedSound {
    /// The MSND tag (sid 0 tags have their cno replaced by the scene child's).
    pub tag: Tag,
    pub source: Source,
    /// The file the MSND (and its data) is in.
    pub file: Arc<ChunkyFile>,
    pub info: SoundInfo,
}

impl ResolvedSound {
    /// The raw data chunk (WAVE or MIDS), if any.
    pub fn data(&self) -> Option<Vec<u8>> {
        let id = self.info.data?;
        self.file
            .data_of(id.tag, id.number)
            .ok()
            .map(|d| d.into_owned())
    }
}

/// A resolved generic material (costume change with `fCmtl = false`).
#[derive(Debug)]
pub struct LoadedMaterial {
    pub tag: Tag,
    pub file: Arc<ChunkyFile>,
    pub material: mm_model::Material,
}

/// A resolved background.
#[derive(Debug)]
pub struct LoadedBackground {
    pub tag: Tag,
    pub file: Arc<ChunkyFile>,
    pub background: Background,
}

/// Content of one scene.
#[derive(Debug, Default)]
pub struct LoadedScene {
    pub background: Option<Arc<LoadedBackground>>,
    /// Per [`crate::SceneFile::actors`] entry.
    pub bodies: Vec<Option<Arc<Body>>>,
}

/// A key identifying a sound event's target.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SoundKey {
    /// Scene index (needed for sid-0 user sounds).
    pub scene: usize,
    pub chid: u32,
    pub tag: Tag,
}

/// A movie and everything it uses.
#[derive(Debug)]
pub struct Movie {
    /// The movie file.
    pub file: Arc<ChunkyFile>,
    /// Its decoded contents.
    pub data: MovieFile,
    /// Per scene.
    pub scenes: Vec<LoadedScene>,
    /// Content that could not be resolved or loaded.
    pub warnings: Vec<String>,
    sounds: BTreeMap<SoundKey, Arc<ResolvedSound>>,
    materials: HashMap<Tag, Arc<LoadedMaterial>>,
}

impl Movie {
    /// Decode `file` and resolve its content in `lib`.
    pub fn load(lib: &Library, file: Arc<ChunkyFile>) -> Result<Movie> {
        let data = MovieFile::parse(&file)?;
        let mut m = Movie {
            file,
            data,
            scenes: Vec::new(),
            warnings: Vec::new(),
            sounds: BTreeMap::new(),
            materials: HashMap::new(),
        };
        m.resolve(lib);
        Ok(m)
    }

    /// [`Movie::load`] from bytes.
    pub fn load_bytes(lib: &Library, bytes: impl Into<Vec<u8>>) -> Result<Movie> {
        Movie::load(lib, Arc::new(ChunkyFile::from_bytes(bytes)?))
    }

    /// The title.
    pub fn title(&self) -> &str {
        &self.data.title
    }

    /// The sound a sound event plays (`None` if unresolved).
    pub fn sound(&self, scene: usize, chid: u32, tag: &Tag) -> Option<&Arc<ResolvedSound>> {
        self.sounds.get(&SoundKey {
            scene,
            chid: if tag.sid == SID_USE_CRF { chid } else { 0 },
            tag: *tag,
        })
    }

    /// Every resolved sound.
    pub fn sounds(&self) -> impl Iterator<Item = (&SoundKey, &Arc<ResolvedSound>)> {
        self.sounds.iter()
    }

    /// A generic material used by a costume event.
    pub fn material(&self, tag: &Tag) -> Option<&Arc<LoadedMaterial>> {
        self.materials.get(tag)
    }

    fn resolve(&mut self, lib: &Library) {
        let mut bodies: HashMap<Tag, Option<Arc<Body>>> = HashMap::new();
        let mut bkgds: HashMap<Tag, Option<Arc<LoadedBackground>>> = HashMap::new();
        let mut scenes = Vec::with_capacity(self.data.scenes.len());
        let mut warnings = Vec::new();
        for (si, scene) in self.data.scenes.iter().enumerate() {
            let mut ls = LoadedScene::default();
            if let Some(t) = scene.background() {
                let b = bkgds
                    .entry(t)
                    .or_insert_with(|| match load_background(lib, &t) {
                        Ok(b) => Some(Arc::new(b)),
                        Err(e) => {
                            warnings.push(format!("scene {si}: background {}: {e}", show_tag(&t)));
                            None
                        }
                    })
                    .clone();
                ls.background = b;
            } else {
                warnings.push(format!("scene {si}: no background"));
            }
            for actor in &scene.actors {
                // Movie-local (sid 0) templates are distinct per cno, so the tag is a key.
                let key = actor.template;
                let file = &self.file;
                let body = bodies
                    .entry(key)
                    .or_insert_with(|| match load_body(lib, file, &actor.template) {
                        Ok(b) => Some(Arc::new(b)),
                        Err(e) => {
                            warnings.push(format!(
                                "scene {si}: actor {} template {}: {e}",
                                actor.arid,
                                show_tag(&actor.template)
                            ));
                            None
                        }
                    })
                    .clone();
                ls.bodies.push(body);
                // Sounds and materials used by the actor's events.
                for ev in &actor.events {
                    match &ev.kind {
                        ActorEventKind::Sound(s) => resolve_sound(
                            lib,
                            &self.file,
                            &self.data,
                            &mut self.sounds,
                            (si, s.chid, &s.tag),
                            &mut warnings,
                        ),
                        ActorEventKind::Costume {
                            custom: false, tag, ..
                        } if !self.materials.contains_key(tag) => {
                            match load_material(lib, &self.file, tag) {
                                Ok(m) => {
                                    self.materials.insert(*tag, Arc::new(m));
                                }
                                Err(e) => warnings
                                    .push(format!("scene {si}: material {}: {e}", show_tag(tag))),
                            }
                        }
                        _ => {}
                    }
                }
            }
            for ev in &scene.frame_events {
                if let SceneEventKind::Sound(s) = &ev.kind {
                    for (chid, tag) in &s.sounds {
                        resolve_sound(
                            lib,
                            &self.file,
                            &self.data,
                            &mut self.sounds,
                            (si, *chid, tag),
                            &mut warnings,
                        );
                    }
                }
            }
            scenes.push(ls);
        }
        self.scenes = scenes;
        warnings.dedup();
        self.warnings = warnings;
    }
}

fn resolve_sound(
    lib: &Library,
    file: &Arc<ChunkyFile>,
    data: &MovieFile,
    sounds: &mut BTreeMap<SoundKey, Arc<ResolvedSound>>,
    (scene, chid, tag): (usize, u32, &Tag),
    warnings: &mut Vec<String>,
) {
    let key = SoundKey {
        scene,
        chid: if tag.sid == SID_USE_CRF { chid } else { 0 },
        tag: *tag,
    };
    if sounds.contains_key(&key) {
        return;
    }
    let r = if tag.sid == SID_USE_CRF {
        // MVIE::FResolveSndTag: the scene's MSND child with this chid.
        data.scenes
            .get(scene)
            .and_then(|s| s.sounds.get(&chid))
            .copied()
            .or_else(|| {
                // Fall back to the tag's own cno if it is in the movie.
                file.get(tags::MSND, tag.cno).map(|c| c.id.number)
            })
            .ok_or_else(|| Error::not_found(format!("scene MSND chid {chid}")))
            .and_then(|cno| {
                let c = file
                    .get(tags::MSND, cno)
                    .ok_or_else(|| Error::not_found(format!("MSND {cno}")))?;
                Ok(ResolvedSound {
                    tag: Tag::new(SID_USE_CRF, tags::MSND, cno),
                    source: Source::Movie,
                    file: file.clone(),
                    info: SoundInfo::from_chunk(file, c)?,
                })
            })
    } else {
        lib.resolve(tag).and_then(|r| {
            let r = r.ok_or_else(|| Error::not_found("not in the library"))?;
            let c = r
                .chunk()
                .ok_or_else(|| Error::not_found("chunk vanished"))?
                .clone();
            Ok(ResolvedSound {
                tag: *tag,
                source: Source::Library {
                    sid: r.sid,
                    file: r.file_name.clone(),
                },
                info: SoundInfo::from_chunk(&r.file, &c)?,
                file: r.file,
            })
        })
    };
    match r {
        Ok(s) => {
            sounds.insert(key, Arc::new(s));
        }
        Err(e) => warnings.push(format!("scene {scene}: sound {}: {e}", show_tag(tag))),
    }
}

/// `sid:CTG:cno` for messages.
pub fn show_tag(t: &Tag) -> String {
    format!("{}:{}:{:#x}", t.sid, t.ctg, t.cno.0)
}

fn load_background(lib: &Library, tag: &Tag) -> Result<LoadedBackground> {
    if tag.sid == SID_USE_CRF {
        return Err(Error::unsupported(
            "backgrounds stored in the movie are not loadable (3DMM neither)",
        ));
    }
    let r = lib
        .resolve(tag)?
        .ok_or_else(|| Error::not_found("not in the library"))?;
    let background = Background::load(&r.file, r.id.number)?;
    Ok(LoadedBackground {
        tag: *tag,
        file: r.file,
        background,
    })
}

fn load_material(lib: &Library, movie: &Arc<ChunkyFile>, tag: &Tag) -> Result<LoadedMaterial> {
    let (file, cno) = if tag.sid == SID_USE_CRF {
        (movie.clone(), tag.cno)
    } else {
        let r = lib
            .resolve(tag)?
            .ok_or_else(|| Error::not_found("not in the library"))?;
        (r.file, r.id.number)
    };
    let material = mm_model::Material::load(&file, cno)?;
    Ok(LoadedMaterial {
        tag: *tag,
        file,
        material,
    })
}

/// Load the template an actor refers to.
pub fn load_body(lib: &Library, movie: &Arc<ChunkyFile>, tag: &Tag) -> Result<Body> {
    if tag.sid != SID_USE_CRF {
        let r = lib
            .resolve(tag)?
            .ok_or_else(|| Error::not_found("not in the library"))?;
        let template = ActorTemplate::load(&r.file, r.id.number)?;
        return Ok(Body::new(
            *tag,
            r.file.clone(),
            Source::Library {
                sid: r.sid,
                file: r.file_name,
            },
            template,
            None,
        ));
    }
    // In the movie: 3-D text (or, unusually, a whole embedded template).
    let id = ChunkId::new(tags::TMPL, tag.cno);
    let c = movie
        .get_id(id)
        .ok_or_else(|| Error::not_found(format!("{id} in the movie")))?;
    match TdtInfo::load(movie, id) {
        Ok(info) => {
            let fr = lib
                .resolve(&info.font)?
                .ok_or_else(|| Error::not_found(format!("3-D font {}", show_tag(&info.font))))?;
            let name = c.name.clone().unwrap_or_default();
            let (template, missing) = tdt::build_template(
                tag.cno,
                &movie.data(c)?,
                &name,
                info.shape,
                &fr.file,
                fr.id.number,
            )?;
            Ok(Body::new(
                *tag,
                fr.file.clone(),
                Source::Movie,
                template,
                Some(TextBody {
                    text: name,
                    shape: info.shape,
                    font: info.font,
                    missing_chars: missing,
                }),
            ))
        }
        Err(_) => {
            let template = ActorTemplate::load(movie, tag.cno)?;
            Ok(Body::new(
                *tag,
                movie.clone(),
                Source::Movie,
                template,
                None,
            ))
        }
    }
}
