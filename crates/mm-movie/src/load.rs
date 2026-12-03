//! [`Movie`]: a decoded movie with its content resolved against a [`Library`].
//!
//! Tags are resolved the way the movie engine does (`TAGM`, `SRC/ENGINE/TAGMAN.CPP`):
//! a tag with a product sid is looked up in that product's content files (the movie's
//! source list, `kchidGstSource`, binds add-on sids, which differ between installs, in a
//! per-movie [`SourceOverlay`], [`Movie::sources`]; the library is never changed); a tag
//! with sid 0 (`ksidUseCrf`) means "in the movie file itself" and is resolved in it
//! (`Library::resolve_in` with the movie as the `Crf`): 3-D text templates are the `TMPL`
//! child of the actor, and user sounds are the MSND child of the *scene* with the sound
//! event's chid (`MVIE::FResolveSndTag`).
//!
//! Missing content is not fatal: the affected actor, background or sound is left out
//! and a warning recorded (3DMM would refuse the scene).

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use mm_bkgd::Background;
use mm_chunky::{ChunkId, ChunkyFile};
use mm_content::{Crf, Library, SID_USE_CRF, SourceOverlay, Tag};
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
    pub(crate) fn new(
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
    /// The sids the movie's source list binds to library products (the library itself
    /// is not changed).
    pub sources: Arc<SourceOverlay>,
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
            sources: Arc::default(),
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

    /// Products the movie's backgrounds and actors come from that the library does not
    /// have: `(sid, "Long/Short")`, the title from the movie's source list when it names
    /// the sid (`TAGM::FMergeGstSource`).
    pub fn missing_products(&self, lib: &Library) -> Vec<(i32, Option<String>)> {
        let mut out: Vec<(i32, Option<String>)> = Vec::new();
        let used = self.data.scenes.iter().flat_map(|s| {
            s.background()
                .into_iter()
                .chain(s.actors.iter().map(|a| a.template))
        });
        for tag in used {
            if tag.sid == SID_USE_CRF
                || lib.product_in(tag.sid, Some(&self.sources)).is_some()
                || out.iter().any(|(s, _)| *s == tag.sid)
            {
                continue;
            }
            let title = self
                .sources
                .missing()
                .iter()
                .find(|(s, _)| *s == tag.sid)
                .map(|(_, t)| t.clone());
            out.push((tag.sid, title));
        }
        out
    }

    /// Fail, naming them, if products the movie uses are not in the library (3D Movie
    /// Maker will not open such a movie either).
    pub fn require_products(&self, lib: &Library) -> Result<()> {
        let missing = self.missing_products(lib);
        if missing.is_empty() {
            return Ok(());
        }
        let names: Vec<String> = missing
            .iter()
            .map(|(sid, t)| match t {
                Some(t) => format!("\"{t}\" (sid {sid})"),
                None => format!("sid {sid} (not named by the movie)"),
            })
            .collect();
        Err(Error::not_found(format!(
            "the movie needs content from {} not in the library: add the content pack (--content DIR or MM_EXTRA_CONTENT)",
            names.join(", ")
        )))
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
        // Add-on products have install-specific sids: map the movie's to the library's.
        // The bindings are the movie's own: a shared library is left untouched.
        self.sources = Arc::new(SourceOverlay::from_sources(
            lib,
            self.data.sources.iter().map(|(sid, t)| (*sid, t.as_str())),
        ));
        let crf = Crf::new(
            if self.data.title.is_empty() {
                "movie".to_string()
            } else {
                self.data.title.clone()
            },
            self.file.clone(),
        )
        .with_sources(self.sources.clone());
        let mut bodies: HashMap<Tag, Option<Arc<Body>>> = HashMap::new();
        let mut bkgds: HashMap<Tag, Option<Arc<LoadedBackground>>> = HashMap::new();
        let mut scenes = Vec::with_capacity(self.data.scenes.len());
        let mut warnings = Vec::new();
        for (si, scene) in self.data.scenes.iter().enumerate() {
            let mut ls = LoadedScene::default();
            if let Some(t) = scene.background() {
                let b = bkgds
                    .entry(t)
                    .or_insert_with(|| match load_background(lib, &crf, &t) {
                        Ok(b) => {
                            let missing = b.background.retail_missing();
                            if !missing.is_empty() {
                                warnings.push(format!(
                                    "scene {si}: background {} ({}) has no {}: retail \
                                     will not open this movie (import the room again)",
                                    show_tag(&t),
                                    b.background.name,
                                    missing.join(", ")
                                ));
                            }
                            Some(Arc::new(b))
                        }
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
                let body = bodies
                    .entry(key)
                    .or_insert_with(|| match load_body(lib, &crf, &actor.template) {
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
                            &crf,
                            &self.data,
                            &mut self.sounds,
                            (si, s.chid, &s.tag),
                            &mut warnings,
                        ),
                        ActorEventKind::Costume {
                            custom: false, tag, ..
                        } if !self.materials.contains_key(tag) => {
                            match load_material(lib, &crf, tag) {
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
                            &crf,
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
    crf: &Crf,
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
    // MVIE::FResolveSndTag: a user sound is the scene's MSND child with this chid (the
    // tag's own cno does not matter; without that child the sound is skipped).
    let tag = if tag.sid == SID_USE_CRF {
        match data.scenes.get(scene).and_then(|s| s.sounds.get(&chid)) {
            Some(&cno) => Tag::new(SID_USE_CRF, tags::MSND, cno),
            None => {
                warnings.push(format!(
                    "scene {scene}: sound {}: no scene MSND with chid {chid}",
                    show_tag(tag)
                ));
                return;
            }
        }
    } else {
        *tag
    };
    let r = lib.resolve_in(&tag, crf).and_then(|r| {
        let r = r.ok_or_else(|| not_found(lib, crf, &tag))?;
        let c = r
            .chunk()
            .ok_or_else(|| Error::not_found("chunk vanished"))?
            .clone();
        Ok(ResolvedSound {
            tag,
            source: source_of(&r),
            info: SoundInfo::from_chunk(&r.file, &c)?,
            file: r.file,
        })
    });
    match r {
        Ok(s) => {
            sounds.insert(key, Arc::new(s));
        }
        Err(e) => warnings.push(format!("scene {scene}: sound {}: {e}", show_tag(&tag))),
    }
}

fn source_of(r: &mm_content::ChunkRef) -> Source {
    if r.sid == SID_USE_CRF {
        Source::Movie
    } else {
        Source::Library {
            sid: r.sid,
            file: r.file_name.clone(),
        }
    }
}

fn resolve_in(lib: &Library, crf: &Crf, tag: &Tag) -> Result<mm_content::ChunkRef> {
    lib.resolve_in(tag, crf)?
        .ok_or_else(|| not_found(lib, crf, tag))
}

/// Why `tag` did not resolve: missing from the movie, from its product, or the product
/// (named from the movie's source list, `TAGM::FMergeGstSource`) is not in the library.
fn not_found(lib: &Library, crf: &Crf, tag: &Tag) -> Error {
    Error::not_found(if tag.sid == SID_USE_CRF {
        "not in the movie".to_string()
    } else if lib.product_in(tag.sid, Some(&crf.sources)).is_none() {
        crf.sources.missing_message(tag.sid)
    } else {
        "not in the library".to_string()
    })
}

/// `sid:CTG:cno` for messages.
pub fn show_tag(t: &Tag) -> String {
    format!("{}:{}:{:#x}", t.sid, t.ctg, t.cno.0)
}

fn load_background(lib: &Library, crf: &Crf, tag: &Tag) -> Result<LoadedBackground> {
    let r = resolve_in(lib, crf, tag)?;
    let background = Background::load(&r.file, r.id.number)?;
    Ok(LoadedBackground {
        tag: *tag,
        file: r.file,
        background,
    })
}

fn load_material(lib: &Library, crf: &Crf, tag: &Tag) -> Result<LoadedMaterial> {
    let r = resolve_in(lib, crf, tag)?;
    let material = mm_model::Material::load(&r.file, r.id.number)?;
    Ok(LoadedMaterial {
        tag: *tag,
        file: r.file,
        material,
    })
}

/// The template of a 3-D text actor from its parts: the `TMPL` data (`TMPLF`) and name
/// (the text), and its `TDT ` child (`TDT::_FInit` → `_FInitLists`). `tag` is the tag
/// actors use for it; the font is resolved in `crf`'s sources.
pub fn text_body(
    lib: &Library,
    crf: &Crf,
    tag: Tag,
    source: Source,
    tmpl_data: &[u8],
    name: &str,
    info: TdtInfo,
) -> Result<Body> {
    let fr = lib
        .resolve_in(&info.font, crf)?
        .ok_or_else(|| Error::not_found(format!("3-D font {}", show_tag(&info.font))))?;
    let (template, missing) =
        tdt::build_template(tag.cno, tmpl_data, name, info.shape, &fr.file, fr.id.number)?;
    Ok(Body::new(
        tag,
        fr.file.clone(),
        source,
        template,
        Some(TextBody {
            text: name.to_string(),
            shape: info.shape,
            font: info.font,
            missing_chars: missing,
        }),
    ))
}

/// Load the template an actor refers to: a template of the library, or one in the
/// movie (3-D text, built from its `TDT` and 3-D font; unusually, a whole template).
pub fn load_body(lib: &Library, crf: &Crf, tag: &Tag) -> Result<Body> {
    let r = resolve_in(lib, crf, tag)?;
    let source = source_of(&r);
    if let Ok(info) = TdtInfo::load(&r.file, r.id) {
        let c = r
            .chunk()
            .ok_or_else(|| Error::not_found(format!("{}", r.id)))?;
        let name = c.name.clone().unwrap_or_default();
        return text_body(lib, crf, *tag, source, &r.file.data(c)?, &name, info);
    }
    let template = ActorTemplate::load(&r.file, r.id.number)?;
    Ok(Body::new(*tag, r.file.clone(), source, template, None))
}
