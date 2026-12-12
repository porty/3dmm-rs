//! Cut, copy and paste (editor milestone M10): actors (`ACLP`: `ACTR::FCopy`, `FDup`,
//! `FPaste`, `MVIE::FPasteActr`, `FNameActr` with "Copy of"), actor paths
//! (`ACTR::FCopyRte`, `FPasteRte`, `MVIE::FPasteActrPath`), text boxes (`TCLP`:
//! `TBOX::FDup`, `TCLP::FPaste`) and scenes (the scene sorter's import of another
//! movie's scenes, `MVIE::FAddToCmvi` + `FSetCmvi`).
//!
//! A [`Clip`] is self-contained: what it needs from the movie it came from is carried
//! along ([`Carry`]): the user sounds its events play (`MSND` and its `WAVE`/`MIDS`,
//! as `ACTR::FPaste` saves them in the new movie with `MVIE::FSaveTagSnd`), the 3-D
//! text templates (`TDT`s, `BUG1888`'s `TAGM::FSaveTag` into the movie), and the
//! source-list titles of the products its content comes from (retail merges every
//! opened movie's list into the session's, `TAGM::FMergeGstSource`). Pasted into the
//! movie it was copied from, a clip uses that movie's sounds and templates.
//!
//! The Studio's cut (`MVU::_ClearSel`) deletes the actor's path from the frame (the
//! subroute, or with Shift everything after, `ACTR::FDelete`) and takes it off stage
//! (`FRemFromStageCore`), or out of the scene when nothing is left; a text box is
//! hidden from the frame (`MVIE::FHideTbox`); a scene is removed.

use std::collections::HashMap;
use std::sync::Arc;

use mm_chunky::ChunkId;
use mm_core::{ChunkNumber, ChunkTag, Error, Result, SID_USE_CRF, Tag};
use mm_movie::file::{
    ActorEventKind, ActorFile, NFRM_INVALID, RollCallEntry, RoutePoint, SceneEventKind,
    TextBoxFile, tags,
};
use mm_movie::play::actor::ActorPlay;
use mm_movie::sound::SoundInfo;

use crate::actor::{ActorEnv, BRWS_PROP, BRWS_TDT, EditSink, Place, no_actor, play_at, store};
use crate::doc::{ActorDoc, MovieDoc, SceneDoc, SceneSlot, StartEvent, StartKind, TboxDoc, Thumb};
use crate::history::{Command, Cursor, Edit, Effect};
use crate::text::{BORDER, DEFAULT_RECT, STAGE};

/// `idsEngineCopyOf`: what a pasted actor's name starts with.
pub const COPY_OF: &str = "Copy of";

/// A user sound carried by a clip.
#[derive(Debug, Clone, PartialEq)]
pub struct CarriedSound {
    /// Its `MSND` number in the movie it came from.
    pub cno: ChunkNumber,
    pub info: SoundInfo,
    /// The data chunk's tag (`WAVE` or `MIDS`) and data; `None` for a deleted sound
    /// (an `MSND` without data).
    pub data: Option<(ChunkTag, Arc<[u8]>)>,
}

/// What a clip needs from the movie it came from.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Carry {
    /// [`MovieDoc`] identity of that movie.
    movie: u64,
    /// `(sid, title)` of the products its content comes from.
    pub sources: Vec<(i32, String)>,
    /// Products its content comes from that the movie's source list doesn't name.
    unnamed: Vec<i32>,
    pub sounds: Vec<CarriedSound>,
    /// 3-D text templates, by their `TMPL` number in that movie.
    pub text: Vec<(ChunkNumber, crate::TextTemplate)>,
}

/// An actor on the clipboard (`ACLP` without `_fRteOnly`).
#[derive(Debug, Clone, PartialEq)]
pub struct ActorClip {
    /// `ACTR::FCopy`'s actor: from the frame it was copied at, its first node there.
    pub actor: ActorFile,
    /// The name it gets (`ACLP::PaclpNew`: "Copy of" and the actor's name, unless that
    /// starts with "Copy of").
    pub name: String,
    pub carry: Carry,
}

/// A scene on the clipboard.
#[derive(Debug, Clone, PartialEq)]
pub struct SceneClip {
    /// The scene, its thumbnail data with it, without the chunks only its file had.
    pub scene: SceneDoc,
    /// The roll-call entries of its actors.
    pub cast: Vec<RollCallEntry>,
    /// `_aridLim` of the movie it came from (`MVIED::aridLim`).
    pub arid_lim: i32,
    pub carry: Carry,
}

/// What a cut or copy put on the clipboard.
#[derive(Debug, Clone, PartialEq)]
pub enum Clip {
    Actor(ActorClip),
    /// `ACLP` with `_fRteOnly`: a path (`FCopyRte`), first node where it was copied.
    Path(Vec<RoutePoint>),
    /// `TCLP`: a text box.
    TextBox(Box<TboxDoc>),
    Scene(Box<SceneClip>),
}

impl Clip {
    /// What it holds, for menus.
    pub fn kind(&self) -> &'static str {
        match self {
            Clip::Actor(_) => "actor",
            Clip::Path(_) => "path",
            Clip::TextBox(_) => "text box",
            Clip::Scene(_) => "scene",
        }
    }
}

/// What a paste made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pasted {
    /// A new actor (its arid).
    Actor(i32),
    /// The path onto this actor.
    Path(i32),
    /// A new text box (its index).
    TextBox(usize),
    /// A new scene (its position).
    Scene(usize),
}

/// The name a pasted actor gets: "Copy of" and the name, unless it starts with "Copy
/// of" already (`FEqualRgb` over the length of "Copy of").
pub fn copy_name(name: &str) -> String {
    if name.as_bytes().starts_with(COPY_OF.as_bytes()) {
        name.to_string()
    } else {
        format!("{COPY_OF} {name}")
    }
}

impl Carry {
    fn new(doc: &MovieDoc) -> Carry {
        Carry {
            movie: doc.identity,
            ..Carry::default()
        }
    }

    /// Carry what `tag` needs: its product's title, or the movie's sound or 3-D text
    /// template. Other content stored in a movie is refused (retail writes none).
    fn tag(&mut self, doc: &MovieDoc, env: Option<&ActorEnv<'_>>, tag: &Tag) -> Result<()> {
        if tag.sid != SID_USE_CRF {
            match doc.listed_source(tag.sid) {
                Some(title) => {
                    if !self.sources.iter().any(|(s, _)| *s == tag.sid) {
                        self.sources.push((tag.sid, title.to_string()));
                    }
                }
                None if self.unnamed.contains(&tag.sid) => {}
                None => self.unnamed.push(tag.sid),
            }
            return Ok(());
        }
        if tag.ctg == tags::MSND {
            if self.sounds.iter().any(|s| s.cno == tag.cno) {
                return Ok(());
            }
            let s = doc.user_sound(tag.cno).ok_or_else(|| {
                Error::not_found(format!("the movie has no sound MSND {}", tag.cno.0))
            })?;
            // A deleted sound comes along without data, and is pasted as it is.
            self.sounds.push(CarriedSound {
                cno: tag.cno,
                info: s.info.clone(),
                data: doc.user_sound_data(tag.cno)?,
            });
            return Ok(());
        }
        if tag.ctg == tags::TMPL {
            if self.text.iter().any(|(c, _)| *c == tag.cno) {
                return Ok(());
            }
            let env = env.ok_or_else(|| {
                Error::invalid("copying 3-D text needs the content (--content DIR)")
            })?;
            let t = doc.text_template_info(env, tag).map_err(|e| {
                Error::unsupported(format!(
                    "only 3-D text templates stored in a movie can be pasted: {e}"
                ))
            })?;
            let font = t.font;
            self.text.push((tag.cno, t));
            return self.tag(doc, Some(env), &font);
        }
        Err(Error::unsupported(format!(
            "{} stored in the movie can't be pasted (only sounds and 3-D text are)",
            mm_movie::load::show_tag(tag)
        )))
    }

    /// Carry every tag an actor's events and template use.
    fn actor(&mut self, doc: &MovieDoc, env: Option<&ActorEnv<'_>>, a: &ActorFile) -> Result<()> {
        actor_tags(a).try_for_each(|t| self.tag(doc, env, t))
    }
}

/// The tags an actor's template and events use.
fn actor_tags(a: &ActorFile) -> impl Iterator<Item = &Tag> {
    let events = a.events.iter().filter_map(|e| match &e.kind {
        ActorEventKind::Costume {
            custom: false, tag, ..
        } => Some(tag),
        ActorEventKind::Sound(s) => Some(&s.tag),
        _ => None,
    });
    std::iter::once(&a.template).chain(events)
}

/// Where a pasted clip's sounds and templates are in the movie it was pasted into.
#[derive(Debug, Default)]
struct Remap {
    sounds: HashMap<ChunkNumber, Tag>,
    text: HashMap<ChunkNumber, Tag>,
}

impl Remap {
    fn tag(&self, t: &Tag) -> Tag {
        if t.sid != SID_USE_CRF {
            return *t;
        }
        let m = if t.ctg == tags::MSND {
            &self.sounds
        } else if t.ctg == tags::TMPL {
            &self.text
        } else {
            return *t;
        };
        m.get(&t.cno).copied().unwrap_or(*t)
    }

    fn actor(&self, a: &mut ActorFile) {
        a.template = self.tag(&a.template);
        for e in &mut a.events {
            match &mut e.kind {
                ActorEventKind::Costume {
                    custom: false, tag, ..
                } => *tag = self.tag(tag),
                ActorEventKind::Sound(s) => s.tag = self.tag(&s.tag),
                _ => {}
            }
        }
    }
}

impl MovieDoc {
    /// Whether the movie has content of product `sid`, in its roll call or its scenes,
    /// without naming the product in its source list.
    pub(crate) fn uses_unlisted(&self, sid: i32) -> Result<bool> {
        if self.listed_source(sid).is_some() {
            return Ok(false);
        }
        // (A 3-D text's font is in its template, which the roll call names.)
        let in_cast = self.roll_call.iter().any(|e| {
            let t = &e.template;
            t.sid == sid || self.text_font(t).is_some_and(|f| f.sid == sid)
        });
        if in_cast {
            return Ok(true);
        }
        let used = |s: &SceneDoc| {
            let backgrounds = s.start.iter().filter_map(|e| match &e.kind {
                StartKind::Background(t) => Some(t),
                _ => None,
            });
            let sounds = (s.frame.iter()).filter_map(|e| match &e.kind {
                SceneEventKind::Sound(s) => Some(s.sounds.iter().map(|(_, t)| t)),
                _ => None,
            });
            let font = |t: &Tag| self.text_font(t).is_some_and(|f| f.sid == sid);
            (backgrounds.chain(sounds.flatten()))
                .chain(s.actors.iter().flat_map(|a| actor_tags(&a.actor)))
                .any(|t| t.sid == sid || font(t))
        };
        for (i, s) in self.scenes.iter().enumerate() {
            let found = match s {
                SceneSlot::Open(d) => used(d),
                SceneSlot::Stored(id) => used(&SceneDoc::decode(&self.snapshot, i as u32, *id)?),
            };
            if found {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// The scene `i` decoded, without opening it in this document.
    fn scene_copy(&self, i: usize) -> Result<SceneDoc> {
        if let Some(s) = self.scene(i) {
            return Ok(s.clone());
        }
        let mut d = self.clone();
        Ok(d.open_scene(i)?.clone())
    }

    /// The data chunk's tag and data of user sound `cno` (`None`: a deleted sound).
    pub fn user_sound_data(&self, cno: ChunkNumber) -> Result<Option<(ChunkTag, Arc<[u8]>)>> {
        if let Some(i) = self.imported_sound(cno) {
            return Ok(i.wave.map(|w| (w.tag, i.data.clone())));
        }
        let s = self
            .user_sound(cno)
            .ok_or_else(|| Error::not_found(format!("the movie has no sound MSND {}", cno.0)))?;
        Ok(match s.info.data {
            Some(id) => Some((id.tag, self.chunks.data(id)?.into_owned().into())),
            None => None,
        })
    }

    /// Whether this movie (the one `carry` came from) still has the carried sound at
    /// its chunk number: the same name, type, volume and data (an undo and another
    /// import may have put a different sound there).
    fn has_carried_sound(&self, carry: &Carry, s: &CarriedSound) -> bool {
        carry.movie == self.identity
            && self.user_sound(s.cno).is_some_and(|u| {
                u.info.name == s.info.name
                    && u.info.sty == s.info.sty
                    && u.info.default_volume == s.info.default_volume
                    && u.info.invalid == s.info.invalid
            })
            && self.user_sound_data(s.cno).ok().flatten() == s.data
    }

    /// Whether this movie (the one `carry` came from) still has the carried 3-D text
    /// template `cno`: the same text, shape and font (reading it needs the content).
    fn has_carried_text(
        &self,
        env: Option<&ActorEnv<'_>>,
        carry: &Carry,
        cno: ChunkNumber,
        t: &crate::TextTemplate,
    ) -> bool {
        carry.movie == self.identity
            && self.has_template(ChunkId::new(tags::TMPL, cno))
            && env.is_some_and(|env| {
                self.text_template_info(env, &Tag::new(SID_USE_CRF, tags::TMPL, cno))
                    .is_ok_and(|have| have == *t)
            })
    }

    /// Where the template `tag` of a clip's actor will be once its carry is brought in:
    /// `None` for a 3-D text template brought as a new one.
    fn carried_template(
        &self,
        env: Option<&ActorEnv<'_>>,
        carry: &Carry,
        tag: &Tag,
    ) -> Option<Tag> {
        if tag.sid != SID_USE_CRF || tag.ctg != tags::TMPL {
            return Some(*tag);
        }
        match carry.text.iter().find(|(c, _)| *c == tag.cno) {
            Some((c, t)) if !self.has_carried_text(env, carry, *c, t) => None,
            _ => Some(*tag),
        }
    }

    /// Bring what a clip carries into this movie: the source titles, and (unless the
    /// clip came from this movie and they are still in it, unchanged) its sounds and
    /// 3-D text templates as new ones (deleted sounds too, without data). Fails, changing
    /// nothing, when the movie uses a product's number for another one.
    fn bring(&mut self, env: Option<&ActorEnv<'_>>, carry: &Carry) -> Result<Remap> {
        let lib = env.map(|e| e.library());
        self.check_pasted_sources(lib, &carry.sources, &carry.unnamed)?;
        let mut remap = Remap::default();
        for (sid, title) in &carry.sources {
            self.ensure_source_titled(*sid, title)?;
        }
        for s in &carry.sounds {
            if self.has_carried_sound(carry, s) {
                continue;
            }
            let t = self.add_user_sound(s.info.clone(), s.data.clone())?;
            remap.sounds.insert(s.cno, t);
        }
        for (cno, t) in &carry.text {
            if self.has_carried_text(env, carry, *cno, t) {
                continue;
            }
            let tag = self.add_text_template(t)?;
            remap.text.insert(*cno, tag);
        }
        Ok(remap)
    }

    /// Copy actor `arid` of scene `scene` from `frame` (`ACLP::PaclpNew`): to the end of
    /// its subroute, or of the scene with `entire_scene` (Shift), or only its path with
    /// `path` (the Copy Path tool, `FCopyRte`).
    pub fn copy_actor(
        &self,
        env: &ActorEnv<'_>,
        scene: usize,
        frame: i32,
        arid: i32,
        entire_scene: bool,
        path: bool,
    ) -> Result<Clip> {
        let s = self.scene_copy(scene)?;
        let i = s.actor_index(arid).ok_or_else(|| no_actor(scene, arid))?;
        let mut sink = EditSink::default();
        let ap = play_at(env, self, &s.actors[i], i, frame, &mut sink)?;
        if path {
            return Ok(Clip::Path(ap.copy_route(entire_scene)?));
        }
        let actor = ap.copy_actor(entire_scene)?;
        let name = self
            .roll_call_entry(arid)
            .map(|e| e.name.clone())
            .unwrap_or_else(|| ap.body.name().to_string());
        let name = copy_name(&name);
        mm_core::stn::encode_stn(&name)
            .map_err(|_| Error::invalid(format!("the name \"{name}\" is too long")))?;
        let mut carry = Carry::new(self);
        carry.actor(self, Some(env), &actor)?;
        Ok(Clip::Actor(ActorClip { actor, name, carry }))
    }

    /// Copy text box `tbox` of scene `scene` (`TBOX::FDup`: its text, rectangle,
    /// background and type; not its lifetime).
    pub fn copy_text_box(&self, scene: usize, tbox: usize) -> Result<Clip> {
        let s = self.scene_copy(scene)?;
        let b = s
            .tboxes
            .get(tbox)
            .ok_or_else(|| Error::not_found(format!("scene {scene} has no text box {tbox}")))?;
        Ok(Clip::TextBox(Box::new(TboxDoc {
            text_box: b.text_box.clone(),
            record: None,
            extra_kids: Vec::new(),
            rtxt_extra_kids: Vec::new(),
            insert_props: None,
        })))
    }

    /// Copy scene `scene`: everything in it, the roll-call entries of its actors, and
    /// what it needs from this movie. 3-D text needs the content (`env`).
    pub fn copy_scene(&self, env: Option<&ActorEnv<'_>>, scene: usize) -> Result<Clip> {
        let mut s = self.scene_copy(scene)?;
        s.origin = None;
        s.extra_kids.clear();
        if let Thumb::Kept(id) = s.thumbnail {
            s.thumbnail = Thumb::Fresh(self.chunks.data(id)?.into_owned());
        }
        let mut carry = Carry::new(self);
        if let Some(b) = s.background() {
            carry.tag(self, env, &b)?;
        }
        for e in &s.frame {
            if let SceneEventKind::Sound(snd) = &e.kind {
                for (_, t) in &snd.sounds {
                    carry.tag(self, env, t)?;
                }
            }
        }
        let mut cast = Vec::new();
        for a in &mut s.actors {
            a.extra_kids.clear();
            if a.actor.template.sid == SID_USE_CRF && a.template_chunk.is_none() {
                return Err(Error::unsupported(format!(
                    "actor {}: its template is not in the movie",
                    a.actor.arid
                )));
            }
            carry.actor(self, env, &a.actor)?;
            if let Some(e) = self.roll_call_entry(a.actor.arid)
                && !cast.iter().any(|c: &RollCallEntry| c.arid == e.arid)
            {
                cast.push(e.clone());
            }
        }
        for t in &mut s.tboxes {
            t.extra_kids.clear();
            t.rtxt_extra_kids.clear();
        }
        Ok(Clip::Scene(Box::new(SceneClip {
            scene: s,
            cast,
            arid_lim: self.arid_lim,
            carry,
        })))
    }

    /// Paste `clip` into scene `scene` at `frame`: an actor enters there at `place`
    /// (the place tool then moves it), a path goes onto actor `onto` from the frame,
    /// a text box is shown from the frame at the Studio's place for new boxes; a scene
    /// is inserted at position `scene` (`frame` is not used).
    #[allow(clippy::too_many_arguments)]
    pub fn paste(
        &mut self,
        env: Option<&ActorEnv<'_>>,
        scene: usize,
        frame: i32,
        clip: &Clip,
        onto: Option<i32>,
        place: Place,
    ) -> Result<Pasted> {
        let need_env = || Error::invalid("pasting actors needs the content (--content DIR)");
        match clip {
            Clip::Actor(c) => self.paste_actor(env.ok_or_else(need_env)?, scene, frame, c, place),
            Clip::Path(route) => {
                let arid =
                    onto.ok_or_else(|| Error::invalid("select an actor to paste a path onto"))?;
                self.paste_path(env.ok_or_else(need_env)?, scene, frame, arid, route)
            }
            Clip::TextBox(b) => self.paste_text_box(scene, frame, b),
            Clip::Scene(c) => self.paste_scene(env, scene, c),
        }
    }

    fn check_scene_frame(&mut self, scene: usize, frame: i32) -> Result<()> {
        let s = self.open_scene(scene)?;
        if frame < s.first_frame || frame > s.last_frame {
            return Err(Error::invalid(format!(
                "frame {frame} is outside the scene ({}..={})",
                s.first_frame, s.last_frame
            )));
        }
        Ok(())
    }

    /// `ACLP::FPaste`: `FDup` the clipboard actor, `MVIE::FPasteActr` it (a new arid,
    /// `ACTR::FPaste` at the placement point, `SCEN::FAddActrCore`) and name it.
    fn paste_actor(
        &mut self,
        env: &ActorEnv<'_>,
        scene: usize,
        frame: i32,
        clip: &ActorClip,
        place: Place,
    ) -> Result<Pasted> {
        self.check_scene_frame(scene, frame)?;
        let arid = self.arid_lim;
        if self.roll_call_entry(arid).is_some()
            || self.open_scene(scene)?.actor_index(arid).is_some()
        {
            return Err(Error::invalid(format!(
                "no free actor id (actor {arid} exists already)"
            )));
        }
        let s = self.open_scene(scene)?;
        let bkgd = s
            .background()
            .ok_or_else(|| Error::invalid("the scene has no background"))?;
        let camera = s.camera_at(frame);
        let placement = env.placement(self, &bkgd, camera, place)?;
        let mut af = clip.actor.clone();
        // A deleted sound (an `MSND` without data) comes along as it is: `ACTR::FPaste`
        // drops a sound event only when its `MSND` chunk is gone, which a copy can't
        // leave (`ercSocNoSndOnPaste`); the retail check (docs/retail-testing.md) saw a
        // pasted actor keep it, in the same movie and in another.
        if clip.carry.unnamed.contains(&af.template.sid) {
            self.check_listed(env.library(), af.template.sid)?;
        }
        let remap = self.bring(Some(env), &clip.carry)?;
        remap.actor(&mut af);
        let template = af.template;
        let body = env.body(self, &template)?;
        let mut sink = EditSink::default();
        let index = self.open_scene(scene)?.actors.len();
        let mut ap =
            ActorPlay::paste_actor(body.clone(), index, &af, arid, frame, &placement, &mut sink)?;
        let mut doc = ActorDoc {
            actor: af,
            event_layout: mm_movie::encode::Layout::Index,
            template_chunk: (template.sid == SID_USE_CRF)
                .then(|| ChunkId::new(template.ctg, template.cno)),
            extra_kids: Vec::new(),
        };
        store(&mut ap, &mut doc, &mut sink);
        let s = self.open_scene(scene)?;
        // MVIE::FChidFromUserSndCno: this scene's chid for each user sound, the one its
        // events use already or the lowest neither they nor this actor's other sounds
        // use.
        let used = s.user_sounds();
        let mut chids: HashMap<ChunkNumber, u32> = HashMap::new();
        for e in &mut doc.actor.events {
            if let ActorEventKind::Sound(snd) = &mut e.kind
                && snd.tag.sid == SID_USE_CRF
            {
                let cno = snd.tag.cno;
                let chid = match chids.get(&cno) {
                    Some(c) => *c,
                    None => {
                        let other = |c: u32| {
                            used.iter().any(|&(u, n)| u == c && n != cno)
                                || chids.values().any(|&v| v == c)
                        };
                        let c = used
                            .iter()
                            .find(|&&(_, n)| n == cno)
                            .map(|&(c, _)| c)
                            .filter(|&c| !other(c))
                            .or_else(|| {
                                (0..=u32::MAX).find(|&c| {
                                    !used.iter().any(|&(u, _)| u == c)
                                        && !chids.values().any(|&v| v == c)
                                })
                            })
                            .ok_or_else(|| Error::too_large("no free sound chid"))?;
                        chids.insert(cno, c);
                        c
                    }
                };
                snd.chid = chid;
            }
        }
        s.actors.push(doc);
        s.start.insert(
            0,
            StartEvent {
                frame: 0,
                kind: StartKind::Actor(index),
            },
        );
        s.dirty = true;
        let mut flags = 0;
        if body.template.header.is_prop() || body.is_text() {
            flags |= BRWS_PROP;
            if body.is_text() {
                flags |= BRWS_TDT;
            }
        }
        self.roll_call.push(RollCallEntry {
            name: clip.name.clone(),
            arid,
            ref_count: 1,
            browser_flags: flags,
            template,
        });
        self.arid_lim = self.arid_lim.max(arid.saturating_add(1));
        self.ensure_source_in(Some(env.library()), template.sid)?;
        self.dirty = true;
        Ok(Pasted::Actor(arid))
    }

    /// `MVIE::FPasteActrPath` → `ACTR::FPasteRte` on actor `arid`.
    fn paste_path(
        &mut self,
        env: &ActorEnv<'_>,
        scene: usize,
        frame: i32,
        arid: i32,
        route: &[RoutePoint],
    ) -> Result<Pasted> {
        self.check_scene_frame(scene, frame)?;
        let snapshot = &*self;
        let s = snapshot.scene(scene).expect("opened above");
        let i = s.actor_index(arid).ok_or_else(|| no_actor(scene, arid))?;
        let mut sink = EditSink::default();
        let mut ap = play_at(env, snapshot, &s.actors[i], i, frame, &mut sink)?;
        // Within the world, as recording keeps paths.
        let here = ap.route_position();
        let Some(r0) = route.first().map(|r| r.xyz).filter(|_| route.len() >= 2) else {
            return Err(Error::invalid(
                "nothing to paste: the copied path has fewer than two points",
            ));
        };
        let max = i64::from(crate::path::WORLD_MAX);
        let off = route.iter().any(|r| {
            [
                (here.x, r.xyz.x, r0.x),
                (here.y, r.xyz.y, r0.y),
                (here.z, r.xyz.z, r0.z),
            ]
            .iter()
            .any(|&(h, p, o)| (i64::from(h) + i64::from(p) - i64::from(o)).abs() > max)
        });
        if off {
            return Err(Error::invalid(format!(
                "the pasted path would go more than {} units from the origin",
                crate::path::WORLD_MAX >> 16
            )));
        }
        ap.paste_route(route, &mut sink)?;
        let s = self.open_scene(scene)?;
        store(&mut ap, &mut s.actors[i], &mut sink);
        s.dirty = true;
        Ok(Pasted::Path(arid))
    }

    /// `TCLP::FPaste`: a copy of the box, moved to the Studio's place for new boxes
    /// (`kxpDefaultTbox`, `kypDefaultTbox`) and cut to the stage, shown from `frame`
    /// to the end of the scene (`SCEN::FAddTbox`).
    fn paste_text_box(&mut self, scene: usize, frame: i32, b: &TboxDoc) -> Result<Pasted> {
        self.check_scene_frame(scene, frame)?;
        let [l, t, r, bo] = b.text_box.rect;
        let (x, y) = (DEFAULT_RECT[0], DEFAULT_RECT[1]);
        let rect = [
            x,
            y,
            (x + (r - l)).min(STAGE.0),
            (y + (bo - t)).min(STAGE.1),
        ];
        if rect[2] - rect[0] < 2 * BORDER + 1 || rect[3] - rect[1] < 2 * BORDER + 1 {
            return Err(Error::invalid("the text box is too small to paste"));
        }
        let s = self.open_scene(scene)?;
        let i = s.tboxes.len();
        s.tboxes.push(TboxDoc {
            text_box: TextBoxFile {
                chid: 0,
                cno: ChunkNumber(0),
                first_frame: frame,
                end_frame: NFRM_INVALID,
                rect,
                story: b.text_box.story,
                text: b.text_box.text.clone(),
            },
            record: None,
            extra_kids: Vec::new(),
            rtxt_extra_kids: Vec::new(),
            insert_props: None,
        });
        s.start.push(StartEvent {
            frame: 0,
            kind: StartKind::TextBox(i),
        });
        s.dirty = true;
        Ok(Pasted::TextBox(i))
    }

    /// A scene inserted at `at`. From this movie, it keeps its actors (counted again in
    /// the roll call, as a duplicate). From another (`MVIE::FSetCmvi`), its actors'
    /// arids move up by this movie's `_aridLim` and the roll call gets their entries
    /// (`_FAddMvieToRollCall`), and the sounds and 3-D text come along.
    fn paste_scene(
        &mut self,
        env: Option<&ActorEnv<'_>>,
        at: usize,
        clip: &SceneClip,
    ) -> Result<Pasted> {
        if at > self.scenes.len() {
            return Err(Error::invalid(format!(
                "scene position {at} is past the end ({} scenes)",
                self.scenes.len()
            )));
        }
        let s = self.scene_for_paste(env, clip)?;
        self.insert_scene(at, s)?;
        Ok(Pasted::Scene(at))
    }

    /// The movie-level half of pasting a scene: what it carries, its cast in the roll
    /// call (not counted yet: inserting the scene counts them), and the scene with its
    /// arids and tags as they are in this movie. Into the movie it came from, its actors
    /// keep their arids while the roll call still has them as they were (the same
    /// template), or has no such actor; otherwise they get new ones as from another.
    pub(crate) fn scene_for_paste(
        &mut self,
        env: Option<&ActorEnv<'_>>,
        clip: &SceneClip,
    ) -> Result<SceneDoc> {
        let mut s = clip.scene.clone();
        let same = clip.carry.movie == self.identity
            && clip.cast.iter().all(|c| {
                self.roll_call_entry(c.arid).is_none_or(|e| {
                    self.carried_template(env, &clip.carry, &c.template) == Some(e.template)
                })
            });
        let offset = if same { 0 } else { self.arid_lim };
        if !same
            && s.actors
                .iter()
                .any(|a| a.actor.arid.checked_add(offset).is_none())
        {
            return Err(Error::too_large("no free actor ids for the scene's actors"));
        }
        let remap = self.bring(env, &clip.carry)?;
        for a in &mut s.actors {
            remap.actor(&mut a.actor);
            a.actor.arid += offset;
            if a.actor.template.sid == SID_USE_CRF {
                a.template_chunk = Some(ChunkId::new(a.actor.template.ctg, a.actor.template.cno));
            }
        }
        for e in &mut s.frame {
            if let SceneEventKind::Sound(snd) = &mut e.kind {
                for (_, t) in &mut snd.sounds {
                    *t = remap.tag(t);
                }
            }
        }
        for c in &clip.cast {
            let arid = c.arid + offset;
            if self.roll_call_entry(arid).is_none() {
                self.roll_call.push(RollCallEntry {
                    arid,
                    ref_count: 0,
                    template: remap.tag(&c.template),
                    ..c.clone()
                });
            }
        }
        if !same {
            self.arid_lim = self.arid_lim.saturating_add(clip.arid_lim.max(0));
        }
        for a in &s.actors {
            self.arid_lim = self.arid_lim.max(a.actor.arid.saturating_add(1));
        }
        self.dirty = true;
        Ok(s)
    }

    /// The Studio's cut of actor `arid` at `frame` (`MVU::_ClearSel`): `ACTR::FDelete`
    /// (this subroute from the frame, or everything after with `all`), then off stage
    /// there (`FRemFromStageCore`), or out of the scene if nothing is left.
    pub fn cut_actor(
        &mut self,
        env: &ActorEnv<'_>,
        scene: usize,
        frame: i32,
        arid: i32,
        all: bool,
    ) -> Result<()> {
        use crate::ActorOp;
        self.actor_op(env, scene, frame, &ActorOp::DeleteForward { arid, all })?;
        if self.open_scene(scene)?.actor_index(arid).is_some() {
            // "According to design, if this fails, it is ok to leave the actor on the
            // stage."
            let _ = self.actor_op(env, scene, frame, &ActorOp::RemoveFromStage { arid });
        }
        Ok(())
    }
}

/// A paste as an undoable [`Command`].
pub struct PasteCommand<'e, 'l> {
    pub env: Option<&'e ActorEnv<'l>>,
    /// The scene (for a scene clip, the position it goes to).
    pub scene: usize,
    pub frame: i32,
    pub clip: Clip,
    /// The actor a path goes onto.
    pub onto: Option<i32>,
    pub place: Place,
    /// What the last run made.
    pub pasted: Option<Pasted>,
}

impl<'e, 'l> PasteCommand<'e, 'l> {
    pub fn new(env: Option<&'e ActorEnv<'l>>, scene: usize, frame: i32, clip: Clip) -> Self {
        PasteCommand {
            env,
            scene,
            frame,
            clip,
            onto: None,
            place: Place::default(),
            pasted: None,
        }
    }
}

impl Command for PasteCommand<'_, '_> {
    fn label(&self) -> String {
        match self.clip {
            Clip::Path(_) => "Paste Path".into(),
            _ => "Paste".into(),
        }
    }

    fn apply(&mut self, ed: &mut Edit<'_>) -> Result<Effect> {
        if let Clip::Scene(c) = &self.clip {
            let at = self.scene;
            if at > ed.doc().scene_count() {
                return Err(Error::invalid(format!(
                    "scene position {at} is past the end ({} scenes)",
                    ed.doc().scene_count()
                )));
            }
            let scene = ed.touch_movie().scene_for_paste(self.env, c)?;
            ed.insert_scene(at, scene)?;
            self.pasted = Some(Pasted::Scene(at));
            *ed.cursor = Cursor {
                scene: Some(at),
                frame: ed.doc().scene_info(at)?.first_frame,
            };
            return Ok(Effect::SceneList);
        }
        ed.touch_movie();
        let doc = ed.touch_scene(self.scene)?;
        let p = doc.paste(
            self.env, self.scene, self.frame, &self.clip, self.onto, self.place,
        )?;
        self.pasted = Some(p);
        *ed.cursor = Cursor {
            scene: Some(self.scene),
            frame: self.frame,
        };
        Ok(match p {
            Pasted::Actor(arid) | Pasted::Path(arid) => Effect::Actor {
                scene: self.scene,
                arid,
            },
            _ => Effect::Scene(self.scene),
        })
    }
}

/// What a [`CutCommand`] cuts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CutWhat {
    /// An actor from the frame (`all`: Shift, everything after).
    Actor { arid: i32, all: bool },
    /// A text box, hidden from the frame.
    TextBox(usize),
    /// The scene.
    Scene,
}

/// A cut as an undoable [`Command`]: the clip is taken when it runs ([`CutCommand::clip`]).
pub struct CutCommand<'e, 'l> {
    pub env: Option<&'e ActorEnv<'l>>,
    pub scene: usize,
    pub frame: i32,
    pub what: CutWhat,
    /// What was cut (the clipboard's new contents).
    pub clip: Option<Clip>,
}

impl<'e, 'l> CutCommand<'e, 'l> {
    pub fn new(env: Option<&'e ActorEnv<'l>>, scene: usize, frame: i32, what: CutWhat) -> Self {
        CutCommand {
            env,
            scene,
            frame,
            what,
            clip: None,
        }
    }
}

impl Command for CutCommand<'_, '_> {
    fn label(&self) -> String {
        "Cut".into()
    }

    fn apply(&mut self, ed: &mut Edit<'_>) -> Result<Effect> {
        let need_env = || Error::invalid("cutting actors needs the content (--content DIR)");
        match self.what {
            CutWhat::Actor { arid, all } => {
                let env = self.env.ok_or_else(need_env)?;
                let clip = ed
                    .doc()
                    .copy_actor(env, self.scene, self.frame, arid, all, false)?;
                ed.touch_movie();
                let doc = ed.touch_scene(self.scene)?;
                doc.cut_actor(env, self.scene, self.frame, arid, all)?;
                self.clip = Some(clip);
                *ed.cursor = Cursor {
                    scene: Some(self.scene),
                    frame: self.frame,
                };
                Ok(Effect::Actor {
                    scene: self.scene,
                    arid,
                })
            }
            CutWhat::TextBox(i) => {
                let clip = ed.doc().copy_text_box(self.scene, i)?;
                let doc = ed.touch_scene(self.scene)?;
                doc.open_scene(self.scene)?
                    .text_op(self.frame, &crate::TextOp::Hide { tbox: i })?;
                self.clip = Some(clip);
                *ed.cursor = Cursor {
                    scene: Some(self.scene),
                    frame: self.frame,
                };
                Ok(Effect::Scene(self.scene))
            }
            CutWhat::Scene => {
                let clip = ed.doc().copy_scene(self.env, self.scene)?;
                ed.remove_scene(self.scene)?;
                self.clip = Some(clip);
                let n = ed.doc().scene_count();
                *ed.cursor = Cursor {
                    scene: (n > 0).then(|| self.scene.min(n - 1)),
                    frame: 0,
                };
                Ok(Effect::SceneList)
            }
        }
    }
}
