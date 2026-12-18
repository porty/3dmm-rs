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
use mm_content::{Crf, Library, Revision, SID_USE_CRF, SourceOverlay, Tag};
use mm_core::{Error, Result};
use mm_model::{ActorTemplate, Model};

use crate::file::{ActorEventKind, MovieFile, SceneEventKind, tags};
use crate::sound::{Measured, SoundInfo};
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
    /// Shared between bodies that are the same: the 3-D text templates of a movie that
    /// have the same text, shape, font and header (copies of a text actor) build one.
    ///
    /// So for 3-D text, the template's own ids are those of the first copy loaded:
    /// [`ActorTemplate::cno`] and each [`Action::chunk`](mm_model::template::Action)
    /// (`TDT ` and that copy's `TMPL` number) can name another copy's chunk. Nothing
    /// reads them from a loaded movie's bodies (playback, rendering, export and the
    /// editor go by [`Body::tag`], or by the actor's template tag, and the editor builds
    /// its own text templates); use `tag` for which template a body is.
    pub template: Arc<ActorTemplate>,
    /// Set for 3-D text.
    pub text: Option<TextBody>,
    models: HashMap<ChunkId, (u32, Option<usize>)>,
}

impl Body {
    pub(crate) fn new(
        tag: Tag,
        file: Arc<ChunkyFile>,
        source: Source,
        template: impl Into<Arc<ActorTemplate>>,
        text: Option<TextBody>,
    ) -> Body {
        let template = template.into();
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
    /// The built 3-D text templates, for [`Movie::load_after`].
    texts: TextTemplates,
    /// The library all this was read from.
    library: Revision,
}

impl Movie {
    /// Decode `file` and resolve its content in `lib`.
    pub fn load(lib: &Library, file: Arc<ChunkyFile>) -> Result<Movie> {
        Movie::load_with(lib, file, None)
    }

    /// [`Movie::load_bytes`] for another state of movie `before`: what both use of the
    /// library's content is shared instead of read again (an editor loads the movie after
    /// every change). Nothing is shared when `before` was loaded with another library, or
    /// with this one before it changed ([`Library::revision`]), or binds its sources to
    /// other products. The movie is the same as [`Movie::load_bytes`] makes.
    pub fn load_after(lib: &Library, bytes: impl Into<Vec<u8>>, before: &Movie) -> Result<Movie> {
        Movie::load_with(lib, Arc::new(ChunkyFile::from_bytes(bytes)?), Some(before))
    }

    fn load_with(lib: &Library, file: Arc<ChunkyFile>, before: Option<&Movie>) -> Result<Movie> {
        let data = MovieFile::parse(&file)?;
        let mut m = Movie {
            file,
            data,
            scenes: Vec::new(),
            warnings: Vec::new(),
            sources: Arc::default(),
            sounds: BTreeMap::new(),
            materials: HashMap::new(),
            texts: TextTemplates::default(),
            library: lib.revision(),
        };
        m.resolve(lib, before);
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

    fn resolve(&mut self, lib: &Library, before: Option<&Movie>) {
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
        // Only with the same library, and the same sids bound to the same products of it,
        // is a tag the same content.
        let mut known = before
            .filter(|b| b.library == lib.revision() && b.sources == self.sources)
            .map(Known::of)
            .unwrap_or_default();
        let mut bodies: HashMap<Tag, Option<Arc<Body>>> = HashMap::new();
        let mut texts = std::mem::take(&mut self.texts);
        let mut bkgds: HashMap<Tag, Option<Arc<LoadedBackground>>> = HashMap::new();
        let mut scenes = Vec::with_capacity(self.data.scenes.len());
        let mut warnings = Vec::new();
        for (si, scene) in self.data.scenes.iter().enumerate() {
            let mut ls = LoadedScene::default();
            if let Some(t) = scene.background() {
                let b = bkgds
                    .entry(t)
                    .or_insert_with(|| match known.background(lib, &crf, &t) {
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
                            Some(b)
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
                    .or_insert_with(
                        || match known.body(lib, &crf, &actor.template, &mut texts) {
                            Ok(b) => Some(b),
                            Err(e) => {
                                warnings.push(format!(
                                    "scene {si}: actor {} template {}: {e}",
                                    actor.arid,
                                    show_tag(&actor.template)
                                ));
                                None
                            }
                        },
                    )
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
                            &mut known,
                            &mut warnings,
                        ),
                        ActorEventKind::Costume {
                            custom: false, tag, ..
                        } if !self.materials.contains_key(tag) => {
                            match known.material(lib, &crf, tag) {
                                Ok(m) => {
                                    self.materials.insert(*tag, m);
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
                            &mut known,
                            &mut warnings,
                        );
                    }
                }
            }
            scenes.push(ls);
        }
        self.scenes = scenes;
        self.texts = texts;
        warnings.dedup();
        self.warnings = warnings;
    }
}

/// Library content already loaded: by the movie's state before ([`Movie::load_after`]),
/// and the sounds of the scenes before. Content in the movie's own file (sid 0) is never
/// in here: a tag can name something else in each state of it.
#[derive(Default)]
struct Known<'a> {
    bodies: HashMap<Tag, &'a Arc<Body>>,
    backgrounds: HashMap<Tag, &'a Arc<LoadedBackground>>,
    sounds: HashMap<Tag, Arc<ResolvedSound>>,
    materials: Option<&'a HashMap<Tag, Arc<LoadedMaterial>>>,
    texts: Option<&'a TextTemplates>,
    /// The sound data in the movie's own file, which every scene using it resolves.
    measured: Measured,
}

impl<'a> Known<'a> {
    fn of(m: &'a Movie) -> Known<'a> {
        let library = |t: &Tag| t.sid != SID_USE_CRF;
        Known {
            bodies: (m.scenes.iter().flat_map(|s| &s.bodies).flatten())
                .filter(|b| library(&b.tag))
                .map(|b| (b.tag, b))
                .collect(),
            backgrounds: (m.scenes.iter().filter_map(|s| s.background.as_ref()))
                .filter(|b| library(&b.tag))
                .map(|b| (b.tag, b))
                .collect(),
            sounds: (m.sounds.values())
                .filter(|s| library(&s.tag))
                .map(|s| (s.tag, s.clone()))
                .collect(),
            materials: Some(&m.materials),
            texts: Some(&m.texts),
            measured: Measured::default(),
        }
    }

    fn background(&self, lib: &Library, crf: &Crf, tag: &Tag) -> Result<Arc<LoadedBackground>> {
        match self.backgrounds.get(tag) {
            Some(b) => Ok(Arc::clone(b)),
            None => load_background(lib, crf, tag).map(Arc::new),
        }
    }

    fn body(
        &self,
        lib: &Library,
        crf: &Crf,
        tag: &Tag,
        texts: &mut TextTemplates,
    ) -> Result<Arc<Body>> {
        match self.bodies.get(tag) {
            Some(b) => Ok(Arc::clone(b)),
            None => load_body_in(lib, crf, tag, texts, self.texts).map(Arc::new),
        }
    }

    fn material(&self, lib: &Library, crf: &Crf, tag: &Tag) -> Result<Arc<LoadedMaterial>> {
        match self.materials.and_then(|m| m.get(tag)) {
            Some(m) if tag.sid != SID_USE_CRF => Ok(m.clone()),
            _ => load_material(lib, crf, tag).map(Arc::new),
        }
    }
}

fn resolve_sound(
    lib: &Library,
    crf: &Crf,
    data: &MovieFile,
    sounds: &mut BTreeMap<SoundKey, Arc<ResolvedSound>>,
    (scene, chid, tag): (usize, u32, &Tag),
    known: &mut Known<'_>,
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
    if let Some(s) = known.sounds.get(&tag) {
        sounds.insert(key, s.clone());
        return;
    }
    let r = lib.resolve_in(&tag, crf).and_then(|r| {
        let r = r.ok_or_else(|| not_found(lib, crf, &tag))?;
        let c = r
            .chunk()
            .ok_or_else(|| Error::not_found("chunk vanished"))?
            .clone();
        Ok(ResolvedSound {
            tag,
            source: source_of(&r),
            info: if tag.sid == SID_USE_CRF {
                SoundInfo::from_chunk_with(&r.file, &c, &mut known.measured)?
            } else {
                SoundInfo::from_chunk(&r.file, &c)?
            },
            file: r.file,
        })
    });
    match r {
        Ok(s) => {
            let s = Arc::new(s);
            if tag.sid != SID_USE_CRF {
                known.sounds.insert(tag, s.clone());
            }
            sounds.insert(key, s);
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
    text_body_in(
        lib,
        crf,
        (tag, source),
        tmpl_data,
        name,
        info,
        &mut TextTemplates::default(),
        None,
    )
}

/// 3-D text templates already built while loading a movie, by what they are built from
/// (font, shape, text and `TMPLF`). A movie can hold thousands of 3-D text actors, most
/// of them copies, and each template's actions hold a matrix per character and cel, so
/// building every copy on its own can take gigabytes.
#[derive(Debug, Default)]
struct TextTemplates(HashMap<TextKey, (Arc<ActorTemplate>, Vec<u8>)>);

/// Font, shape, text and `TMPLF` bytes.
type TextKey = (Tag, i32, String, Vec<u8>);

/// [`text_body`] with the templates built so far (`cache`) and those of the movie's
/// state before (`before`), whose library fonts are the same.
#[allow(clippy::too_many_arguments)]
fn text_body_in(
    lib: &Library,
    crf: &Crf,
    (tag, source): (Tag, Source),
    tmpl_data: &[u8],
    name: &str,
    info: TdtInfo,
    cache: &mut TextTemplates,
    before: Option<&TextTemplates>,
) -> Result<Body> {
    let fr = lib
        .resolve_in(&info.font, crf)?
        .ok_or_else(|| Error::not_found(format!("3-D font {}", show_tag(&info.font))))?;
    let key = (info.font, info.shape, name.to_string(), tmpl_data.to_vec());
    let (template, missing) = match cache.0.get(&key) {
        Some((t, missing)) => (t.clone(), missing.clone()),
        None => {
            let built = before
                .filter(|_| info.font.sid != SID_USE_CRF)
                .and_then(|b| b.0.get(&key));
            let (t, missing) = match built {
                Some((t, missing)) => (t.clone(), missing.clone()),
                None => {
                    let (number, shape) = (tag.cno, info.shape);
                    let (t, missing) = tdt::build_template(
                        number,
                        tmpl_data,
                        name,
                        shape,
                        &fr.file,
                        fr.id.number,
                    )?;
                    (Arc::new(t), missing)
                }
            };
            cache.0.insert(key, (t.clone(), missing.clone()));
            (t, missing)
        }
    };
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
    load_body_in(lib, crf, tag, &mut TextTemplates::default(), None)
}

fn load_body_in(
    lib: &Library,
    crf: &Crf,
    tag: &Tag,
    texts: &mut TextTemplates,
    before: Option<&TextTemplates>,
) -> Result<Body> {
    let r = resolve_in(lib, crf, tag)?;
    let source = source_of(&r);
    if let Ok(info) = TdtInfo::load(&r.file, r.id) {
        let c = r
            .chunk()
            .ok_or_else(|| Error::not_found(format!("{}", r.id)))?;
        let name = c.name.clone().unwrap_or_default();
        return text_body_in(
            lib,
            crf,
            (*tag, source),
            &r.file.data(c)?,
            &name,
            info,
            texts,
            before,
        );
    }
    let template = ActorTemplate::load(&r.file, r.id.number)?;
    Ok(Body::new(*tag, r.file.clone(), source, template, None))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::encode::{Format, tdt_header, template_header};
    use mm_chunky::writer::{ChunkData, ChunkyWriter};
    use mm_core::{ByteOrder, ChunkTag};
    use mm_model::tmpl::{FTMPL_TDT, TemplateHeader};

    /// A file holding a 3-D font (TDF 60, no glyph models) and 3-D text templates
    /// (TMPL 1..=n with their TDT children) naming it, as copies of one text actor.
    fn texts(names: &[&str]) -> Arc<ChunkyFile> {
        let t = |s: &[u8; 4]| ChunkTag::new(s);
        let mut w = ChunkyWriter::new(t(b"CHMP"));
        let mut f = vec![1, 0, 3, 3];
        for v in [2, 0x10000, 0x10000, 0x10000, 0x10000, 0x10000] {
            f.extend(i32::to_le_bytes(v));
        }
        w.add(t(b"TDF "), 60u32, ChunkData::Raw(f)).unwrap();
        let font = Tag::new(SID_USE_CRF, t(b"TDF "), 60u32);
        for (i, name) in names.iter().enumerate() {
            let cno = i as u32 + 1;
            let h = TemplateHeader {
                order: ByteOrder::Little,
                rest: [0; 3],
                pad: 0,
                flags: FTMPL_TDT,
            };
            w.add(
                tags::TMPL,
                cno,
                ChunkData::Raw(template_header(&h, 0x0303).to_vec()),
            )
            .unwrap();
            w.set_name(tags::TMPL, cno, name).unwrap();
            let tdt = tdt_header(&TdtInfo { shape: 0, font }, Format::RETAIL);
            w.add(t(b"TDT "), cno, ChunkData::Raw(tdt.to_vec()))
                .unwrap();
            w.add_child((tags::TMPL, cno), (t(b"TDT "), cno), 0u32)
                .unwrap();
        }
        Arc::new(ChunkyFile::from_bytes(w.finish().unwrap()).unwrap())
    }

    #[test]
    fn copies_of_a_3d_text_share_one_template() {
        // Movies of the community corpus with thousands of 3-D text actors, most of them
        // copies, took gigabytes once loaded: each built its own actions (a matrix per
        // character per cel). Copies now share the template.
        let file = texts(&["Hello", "Hello", "World"]);
        let lib = Library::new();
        let crf = Crf::new("m", file);
        let mut cache = TextTemplates::default();
        let body = |cno: u32, cache: &mut TextTemplates| {
            load_body_in(
                &lib,
                &crf,
                &Tag::new(SID_USE_CRF, tags::TMPL, cno),
                cache,
                None,
            )
            .unwrap()
        };
        let (a, b, c) = (
            body(1, &mut cache),
            body(2, &mut cache),
            body(3, &mut cache),
        );
        assert!(a.is_text() && b.is_text() && c.is_text());
        assert!(Arc::ptr_eq(&a.template, &b.template));
        assert!(!Arc::ptr_eq(&a.template, &c.template));
        assert_eq!((a.tag.cno.0, b.tag.cno.0), (1, 2));
        assert_eq!(c.template.name, "World");
        // Without the cache (load_body), each is built on its own, the same.
        let d = load_body(&lib, &crf, &Tag::new(SID_USE_CRF, tags::TMPL, 2u32)).unwrap();
        assert_eq!(d.template.actions.len(), a.template.actions.len());
        assert_eq!(
            d.template.actions[3].matrices,
            a.template.actions[3].matrices
        );
    }
}
