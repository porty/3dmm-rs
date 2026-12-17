//! Actor operations (editor milestone M3): adding actors and props from the library,
//! actions, costumes, rotation, size, squash and stretch, freezing, leaving the stage,
//! deleting, and the roll call.
//!
//! Each operation runs the port of the retail `ACTR` method
//! (`mm_movie::play::actor::ActorPlay`, `SRC/ENGINE/ACTOR.CPP`) on the actor as it is at
//! the frame the user is at: the actor is played to that frame (`ACTR::FGotoFrame`),
//! edited, and written back with its lifetime recomputed when the edit made it dirty
//! (`ACTR::FWrite` → `FGetLifetime` → `_FComputeLifetime`). The movie-level parts
//! follow `MVIE::FAddToRollCall`, `RemFromRollCall`, `FNameActr` and
//! `SCEN::FAddActrCore`/`RemActrCore`.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

use mm_chunky::ChunkId;
use mm_chunky::{ChunkyDoc, ChunkyFile};
use mm_content::{Crf, Library, SourceOverlay};
use mm_core::{ByteReader, ChildId, ChunkNumber, ChunkTag, Error, Result, SID_USE_CRF, Tag};
use mm_movie::encode::Layout;
use mm_movie::file::{RollCallEntry, Xyz, tags};
use mm_movie::fixed::Brs;
use mm_movie::load::{Body, LoadedMaterial};
use mm_movie::play::actor::{ActorPlay, ActorSink, ActorSoundRequest, Normalize, Placement};

use crate::doc::{ActorDoc, MovieDoc, SceneDoc, SceneSlot, StartEvent, StartKind};
use crate::history::{Command, Cursor, Edit, Effect};
use crate::sources::LibrarySounds;

/// `grfbrws` flags of a roll-call entry (`INC/MOVIE.H`).
pub const BRWS_PROP: u32 = 1;
/// The entry is 3-D text.
pub const BRWS_TDT: u32 = 2;

/// The content actor operations read: templates and backgrounds' cameras (cached), and
/// sounds' facts. Every tag is read as the movie it is of means it: its source list says
/// which product a number is, so one env serves any movie.
pub struct ActorEnv<'l> {
    lib: LibRef<'l>,
    bodies: Cache<Body>,
    cameras: Cache<Vec<mm_bkgd::CameraRecord>>,
    empty: Arc<ChunkyFile>,
}

/// The product a tag's number is for a movie, by its own sid in the library (`None`: not
/// there).
type Product = Option<i32>;

type Cache<T> = RefCell<HashMap<(Tag, Product), Arc<T>>>;

/// The library an [`ActorEnv`] reads: borrowed, or shared and kept alive by the env.
enum LibRef<'l> {
    Borrowed(&'l Library),
    Shared(Arc<Library>),
}

impl std::ops::Deref for LibRef<'_> {
    type Target = Library;
    fn deref(&self) -> &Library {
        match self {
            LibRef::Borrowed(l) => l,
            LibRef::Shared(l) => l,
        }
    }
}

impl<'l> ActorEnv<'l> {
    pub fn new(lib: &'l Library) -> Result<ActorEnv<'l>> {
        Self::with(LibRef::Borrowed(lib))
    }

    fn with(lib: LibRef<'l>) -> Result<ActorEnv<'l>> {
        let empty = ChunkyFile::from_bytes(ChunkyDoc::new(ChunkTag::new(b"SOC ")).to_bytes()?)?;
        Ok(ActorEnv {
            lib,
            bodies: RefCell::default(),
            cameras: RefCell::default(),
            empty: Arc::new(empty),
        })
    }

    /// The library.
    pub fn library(&self) -> &Library {
        &self.lib
    }
}

impl ActorEnv<'static> {
    /// An env that holds its library: it lives as long as the env does (an app that
    /// changes library drops the env with the old one).
    pub fn shared(lib: Arc<Library>) -> Result<ActorEnv<'static>> {
        Self::with(LibRef::Shared(lib))
    }
}

impl<'l> ActorEnv<'l> {
    fn overlay(&self, doc: &MovieDoc) -> SourceOverlay {
        SourceOverlay::from_sources(
            &self.lib,
            doc.sources().iter().map(|(sid, t)| (*sid, t.as_str())),
        )
    }

    fn product(&self, doc: &MovieDoc, tag: &Tag) -> Product {
        (self.lib.product_in(tag.sid, Some(&self.overlay(doc)))).map(|p| p.sid)
    }

    pub(crate) fn crf(&self, doc: &MovieDoc, tag: &Tag) -> Crf {
        let file = if tag.sid == SID_USE_CRF {
            Arc::new(doc.snapshot.clone())
        } else {
            self.empty.clone()
        };
        Crf::new("movie", file).with_sources(Arc::new(self.overlay(doc)))
    }

    /// The template an actor uses (`TMPL::FReadTmpl`), loaded once.
    pub fn body(&self, doc: &MovieDoc, tag: &Tag) -> Result<Arc<Body>> {
        let key = (*tag, self.product(doc, tag));
        if tag.sid != SID_USE_CRF
            && let Some(b) = self.bodies.borrow().get(&key)
        {
            return Ok(b.clone());
        }
        if let Some(t) = doc.new_text_template(tag) {
            return Ok(Arc::new(t.body(self, doc)?));
        }
        let b = Arc::new(mm_movie::load::load_body(
            &self.lib,
            &self.crf(doc, tag),
            tag,
        )?);
        if tag.sid != SID_USE_CRF {
            self.bodies.borrow_mut().insert(key, b.clone());
        }
        Ok(b)
    }

    /// The camera views of a background of `doc` (`CAM` records).
    pub fn cameras(&self, doc: &MovieDoc, bkgd: &Tag) -> Result<Arc<Vec<mm_bkgd::CameraRecord>>> {
        // (Another movie's own chunks have the same tags.)
        let key = (*bkgd, self.product(doc, bkgd));
        if bkgd.sid != SID_USE_CRF
            && let Some(c) = self.cameras.borrow().get(&key)
        {
            return Ok(c.clone());
        }
        let r = self
            .lib
            .resolve_in(bkgd, &self.crf(doc, bkgd))?
            .ok_or_else(|| Error::not_found(format!("background {bkgd:?}")))?;
        let b = mm_bkgd::Background::load(&r.file, r.id.number)?;
        let c = Arc::new(b.cameras.into_iter().map(|c| c.record).collect::<Vec<_>>());
        if bkgd.sid != SID_USE_CRF {
            self.cameras.borrow_mut().insert(key, c.clone());
        }
        Ok(c)
    }

    /// Where `place` puts a new actor in camera view `camera` of `doc`'s background
    /// `bkgd`.
    pub fn placement(
        &self,
        doc: &MovieDoc,
        bkgd: &Tag,
        camera: i32,
        place: Place,
    ) -> Result<Placement> {
        let cams = self.cameras(doc, bkgd)?;
        let cam = usize::try_from(camera)
            .ok()
            .and_then(|c| cams.get(c))
            .ok_or_else(|| Error::invalid(format!("the background has no camera {camera}")))?;
        let mut m = [0; 12];
        for (i, v) in m.iter_mut().enumerate() {
            *v = cam.matrix.m[i / 3][i % 3].0;
        }
        let (point, exact) = match place {
            Place::Point(i) => {
                let p = cam.placement_points().nth(i).ok_or_else(|| {
                    Error::invalid(format!(
                        "camera {camera} has {} placement points; no point {i}",
                        cam.placement_points().count()
                    ))
                })?;
                (Xyz::new(p.x.0, p.y.0, p.z.0), false)
            }
            Place::At { x, z } => (Xyz::new(x, 0, z), true),
        };
        Ok(Placement {
            point,
            yaw: Placement::camera_yaw(&m),
            camera: m,
            hither: cam.hither.0,
            yon: cam.yon.0,
            exact,
        })
    }

    /// The library's sounds, as `doc`'s tags name them.
    pub fn sounds(&self, doc: &MovieDoc) -> LibrarySounds<'_> {
        // (Any product's tag: the movie's own chunks aren't read.)
        let tag = Tag::new(mm_content::SID_3DMM, tags::MSND, ChunkNumber(0));
        LibrarySounds::new(&self.lib, self.crf(doc, &tag), doc)
    }
}

/// The sink of an edit: nothing is played; the warnings are kept.
#[derive(Default)]
pub(crate) struct EditSink {
    warnings: Vec<String>,
}

impl ActorSink for EditSink {
    fn sound(&mut self, _arid: i32, _req: ActorSoundRequest) {}
    fn material(&self, _tag: &Tag) -> Option<Arc<LoadedMaterial>> {
        None
    }
    fn warn(&mut self, msg: String) {
        self.warnings.push(msg);
    }
}

/// Where a new actor goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// The camera's placement point `i` (0 is `apos`; `BKGD::GetActorPlacePoint`
    /// hands them out in turn).
    Point(usize),
    /// On the floor at world `x`, `z` (16.16).
    At { x: Brs, z: Brs },
}

impl Default for Place {
    fn default() -> Self {
        Place::Point(0)
    }
}

/// A costume (`FSetCostumeCore`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Costume {
    /// A custom material of the template (`CMTL` by cmid); it names its body part set.
    Custom(i32),
    /// A generic material (`MTRL`, e.g. from `mtrl.3th`) on body part set `set`.
    Generic { set: i32, material: Tag },
}

/// What an actor operation does. Actors are named by arid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActorOp {
    /// `MVIE::FInsActr`: a new actor or prop from the library, on stage at the frame.
    Add { template: Tag, place: Place },
    /// Bring an actor of the roll call into this scene (`SCEN::FAddActr` with its arid).
    AddFromRollCall { arid: i32, place: Place },
    /// `ACTR::FAddOnStage`: an actor of this scene enters again (a new subroute).
    AddOnStage { arid: i32, place: Place },
    /// `ACTR::FSetAction`.
    Action {
        arid: i32,
        anid: i32,
        cel: i32,
        freeze: bool,
    },
    /// `ACTR::FSetCostume`.
    Costume { arid: i32, costume: Costume },
    /// `ACTR::FRotate` by `br_angle`s about x, then y, then z; `forward` from here on,
    /// otherwise held until the actor next moves.
    Rotate {
        arid: i32,
        x: u16,
        y: u16,
        z: u16,
        forward: bool,
    },
    /// `ACTR::FScale` by a factor (16.16).
    Size { arid: i32, factor: Brs },
    /// `ACTR::FPull` (squash and stretch) by factors (16.16).
    Stretch { arid: i32, x: Brs, y: Brs, z: Brs },
    /// `ACTR::FNormalize`.
    Normalize { arid: i32, size: bool, rotate: bool },
    /// `_FFreeze` / `_FUnfreeze`.
    Freeze { arid: i32, frozen: bool },
    /// `ACTR::FRemFromStage`.
    RemoveFromStage { arid: i32 },
    /// `ACTR::FDelete`: the path and events from this frame on (this subroute, or
    /// everything with `all`). An actor with nothing left is removed from the scene.
    DeleteForward { arid: i32, all: bool },
    /// `SCEN::FRemActr`: the actor leaves the scene.
    Delete { arid: i32 },
    /// `MVIE::FInsTdt` (the 3-D text easel's OK on a new actor): a new 3-D text template
    /// in the movie and an actor of it, on stage at the frame as [`ActorOp::Add`]; then
    /// the easel's material, if one was chosen (`FSetCostumeCore` on body part set 0).
    AddText {
        text: crate::TextTemplate,
        material: Option<Tag>,
        place: Place,
    },
    /// The 3-D text easel's OK on an actor: when the text, shape or font changed,
    /// `MVIE::FChangeActrTdt` (a new template; the actor becomes a new roll-call entry
    /// with a new arid named by the text, and the old entry loses a reference; text of
    /// only spaces deletes the actor instead); then the material, if one was chosen.
    /// `None` keeps the actor's.
    EditText {
        arid: i32,
        text: Option<String>,
        shape: Option<i32>,
        font: Option<Tag>,
        material: Option<Tag>,
    },
    /// `MVIE::FNameActr`: rename the actor in the roll call.
    Rename { arid: i32, name: String },
    /// `SCEN::FChopCore`: the scene ends at the frame; every actor loses what comes
    /// after it (`ACTR::DeleteFwdCore(fTrue)`, actors left with nothing are removed),
    /// then the text boxes and scene events are chopped ([`SceneDoc::chop`]).
    Chop,
    /// `SCEN::FChopBackCore`: the scene starts at the frame; every actor loses what
    /// comes before it (`ACTR::DeleteBackCore`, actors left with nothing are removed),
    /// then the text boxes and scene events are chopped ([`SceneDoc::chop_back`]).
    ChopBack,
}

impl ActorOp {
    /// The menu label.
    pub fn label(&self) -> &'static str {
        match self {
            ActorOp::Add { .. } | ActorOp::AddFromRollCall { .. } => "Add Actor",
            ActorOp::AddText { .. } => "Add 3-D Text",
            ActorOp::EditText { .. } => "Change 3-D Text",
            ActorOp::AddOnStage { .. } => "Bring On Stage",
            ActorOp::Action { .. } => "Action",
            ActorOp::Costume { .. } => "Costume",
            ActorOp::Rotate { .. } => "Rotate",
            ActorOp::Size { .. } => "Size",
            ActorOp::Stretch { .. } => "Squash and Stretch",
            ActorOp::Normalize { .. } => "Normalize",
            ActorOp::Freeze { frozen: true, .. } => "Freeze",
            ActorOp::Freeze { frozen: false, .. } => "Unfreeze",
            ActorOp::RemoveFromStage { .. } => "Remove From Stage",
            ActorOp::DeleteForward { .. } => "Delete Path",
            ActorOp::Delete { .. } => "Delete Actor",
            ActorOp::Rename { .. } => "Rename Actor",
            ActorOp::Chop => "Trim Scene End",
            ActorOp::ChopBack => "Trim Scene Start",
        }
    }

    /// The actor it changes (the new one's arid is only known afterwards).
    pub fn arid(&self) -> Option<i32> {
        match self {
            ActorOp::Add { .. } | ActorOp::AddText { .. } | ActorOp::Chop | ActorOp::ChopBack => {
                None
            }
            ActorOp::AddFromRollCall { arid, .. }
            | ActorOp::AddOnStage { arid, .. }
            | ActorOp::Action { arid, .. }
            | ActorOp::Costume { arid, .. }
            | ActorOp::Rotate { arid, .. }
            | ActorOp::Size { arid, .. }
            | ActorOp::Stretch { arid, .. }
            | ActorOp::Normalize { arid, .. }
            | ActorOp::Freeze { arid, .. }
            | ActorOp::RemoveFromStage { arid }
            | ActorOp::DeleteForward { arid, .. }
            | ActorOp::Delete { arid }
            | ActorOp::Rename { arid, .. }
            | ActorOp::EditText { arid, .. } => Some(*arid),
        }
    }
}

impl SceneDoc {
    /// The index of the actor with this arid (`SCEN::PactrFromArid`).
    pub fn actor_index(&self, arid: i32) -> Option<usize> {
        self.actors.iter().position(|a| a.actor.arid == arid)
    }

    /// `SCEN::RemActrCore`: take actor `i` out of the scene (its start event and
    /// itself; later actors move up).
    pub(crate) fn remove_actor(&mut self, i: usize) {
        self.actors.remove(i);
        self.start.retain(|e| e.kind != StartKind::Actor(i));
        for e in &mut self.start {
            if let StartKind::Actor(j) = &mut e.kind
                && *j > i
            {
                *j -= 1;
            }
        }
        self.dirty = true;
    }
}

/// An actor, ready to edit at a frame.
pub(crate) fn play_at(
    env: &ActorEnv<'_>,
    doc: &MovieDoc,
    a: &ActorDoc,
    index: usize,
    frame: i32,
    sink: &mut EditSink,
) -> Result<ActorPlay> {
    let body = env.body(doc, &a.actor.template)?;
    let mut ap = ActorPlay::new(body, index, &a.actor);
    ap.check_route()?;
    if let Layout::Order(o) = &a.event_layout {
        ap.set_data_order(o);
    }
    ap.goto_frame(frame, sink);
    Ok(ap)
}

/// Write an edited actor back into its `ActorDoc`.
pub(crate) fn store(ap: &mut ActorPlay, a: &mut ActorDoc, sink: &mut EditSink) {
    let (af, order) = ap.to_file(sink);
    let (chid, cno) = (a.actor.chid, a.actor.cno);
    a.actor = af;
    a.actor.chid = chid;
    a.actor.cno = cno;
    a.event_layout = if order.windows(2).all(|w| w[0] < w[1]) {
        Layout::Index
    } else {
        Layout::Order(order)
    };
}

/// Run one of the operations that turn, size and stretch an actor.
fn transform(ap: &mut ActorPlay, op: &ActorOp, sink: &mut EditSink) -> Result<()> {
    match op {
        ActorOp::Rotate {
            x, y, z, forward, ..
        } => ap.rotate(*x, *y, *z, *forward, sink),
        ActorOp::Size { factor, .. } => ap.scale(*factor, sink),
        ActorOp::Stretch { x, y, z, .. } => ap.pull(*x, *y, *z, sink),
        ActorOp::Normalize { size, rotate, .. } => ap.normalize(
            Normalize {
                size: *size,
                rotate: *rotate,
            },
            sink,
        ),
        _ => Err(Error::invalid(format!("{} is no transform", op.label()))),
    }
}

/// An actor as it is at a frame, to see what turning, sizing or stretching it there would
/// make of it, as often as a drag needs: nothing is written to the movie. Made by
/// [`MovieDoc::actor_trial`].
#[derive(Debug, Clone)]
pub struct ActorTrial(ActorPlay);

impl ActorTrial {
    /// Whether it is on stage at the frame (if not, every operation fails).
    pub fn on_stage(&self) -> bool {
        self.0.on_stage
    }

    /// The rotation of `arid` by `x`, `y` or `z` (`br_angle`s, in that order) about the
    /// axes of [`ActorTrial::rotation_axes`], beginning at what the frame shows: where a
    /// plain [`ActorOp::Rotate`] would jump ([`ActorPlay::pitch_again`]) its x makes up
    /// for that.
    pub fn rotation(&self, arid: i32, [x, y, z]: [u16; 3], forward: bool) -> ActorOp {
        let again = if forward { self.0.pitch_again() } else { 0 };
        ActorOp::Rotate {
            arid,
            x: x.wrapping_sub(again),
            y,
            z,
            forward,
        }
    }

    /// The axes and the centre of [`ActorTrial::rotation`] ([`ActorPlay::rotation_axes`]).
    pub fn rotation_axes(&self, forward: bool) -> mm_math::Mat34 {
        self.0.rotation_axes(forward)
    }

    /// Its size now (16.16, 1 as it came; see [`SIZE_RANGE`]).
    pub fn size(&self) -> Brs {
        self.0.size()
    }

    /// Its squash and stretch now along its x, y and z (16.16; see [`STRETCH_RANGE`]).
    pub fn stretch(&self) -> [Brs; 3] {
        self.0.stretch()
    }

    /// The root matrix ([`mm_movie::ActorFrame::root`]) `op` gives it at the frame: a
    /// [`ActorOp::Rotate`], [`ActorOp::Size`], [`ActorOp::Stretch`] or
    /// [`ActorOp::Normalize`] (whichever actor it names).
    pub fn root_after(&self, op: &ActorOp) -> Result<mm_math::Mat34> {
        let mut ap = self.0.clone();
        transform(&mut ap, op, &mut EditSink::default())?;
        Ok(ap.root)
    }

    /// The root matrix now.
    pub fn root(&self) -> mm_math::Mat34 {
        self.0.root
    }
}

/// The least and the greatest size an actor can have (`krScaleMin`, `krScaleMax`).
pub const SIZE_RANGE: (f32, f32) = (0.25, 10.0);
/// The same for the squash and stretch along each axis (`krPullMin`, `krPullMax`).
pub const STRETCH_RANGE: (f32, f32) = (0.25, 4.0);
/// The least and the greatest factor of one [`ActorOp::Size`] or [`ActorOp::Stretch`].
pub const FACTOR_RANGE: (f32, f32) = (0.1, 10.0);

impl MovieDoc {
    /// Actor `arid` of scene `scene` as it is at `frame`, to try operations on.
    pub fn actor_trial(
        &self,
        env: &ActorEnv<'_>,
        scene: usize,
        frame: i32,
        arid: i32,
    ) -> Result<ActorTrial> {
        let mut opened;
        let s = match self.scene(scene) {
            Some(s) => s,
            None => {
                opened = self.clone();
                &*opened.open_scene(scene)?
            }
        };
        let i = s.actor_index(arid).ok_or_else(|| no_actor(scene, arid))?;
        let mut sink = EditSink::default();
        play_at(env, self, &s.actors[i], i, frame, &mut sink).map(ActorTrial)
    }

    /// The roll-call entry of `arid`.
    pub fn roll_call_entry(&self, arid: i32) -> Option<&RollCallEntry> {
        self.roll_call.iter().find(|e| e.arid == arid)
    }

    /// Run an actor operation in scene `scene` at `frame`. Returns the arid of the
    /// actor it changed (for [`ActorOp::Add`], the new one).
    pub fn actor_op(
        &mut self,
        env: &ActorEnv<'_>,
        scene: usize,
        frame: i32,
        op: &ActorOp,
    ) -> Result<i32> {
        {
            let s = self.open_scene(scene)?;
            if frame < s.first_frame || frame > s.last_frame {
                return Err(Error::invalid(format!(
                    "frame {frame} is outside the scene ({}..={})",
                    s.first_frame, s.last_frame
                )));
            }
        }
        let mut sink = EditSink::default();
        match op {
            ActorOp::Add { template, place } => {
                let arid = self.new_arid(scene)?;
                let chunk = if template.sid == SID_USE_CRF {
                    let id = ChunkId::new(template.ctg, template.cno);
                    if !self.chunks.contains(id) {
                        return Err(Error::not_found(format!("the movie has no {id}")));
                    }
                    Some(id)
                } else {
                    None
                };
                self.check_source(env.library(), template.sid)?;
                self.add_actor(env, scene, frame, *template, chunk, arid, *place, &mut sink)?;
                Ok(arid)
            }
            ActorOp::AddText {
                text,
                material,
                place,
            } => {
                let arid = self.new_arid(scene)?;
                self.check_source(env.library(), text.font.sid)?;
                self.check_text_template(env, text)?;
                if let Some(m) = material {
                    self.check_material(env, m)?;
                }
                let template = self.add_text_template(text)?;
                let chunk = ChunkId::new(template.ctg, template.cno);
                let added = self.add_actor(
                    env,
                    scene,
                    frame,
                    template,
                    Some(chunk),
                    arid,
                    *place,
                    &mut sink,
                );
                if let Err(e) = added {
                    self.text_templates.pop();
                    return Err(e);
                }
                self.ensure_source_in(Some(env.library()), text.font.sid)?;
                if let Some(m) = material {
                    self.text_material(env, scene, frame, arid, *m)?;
                }
                Ok(arid)
            }
            ActorOp::EditText {
                arid,
                text,
                shape,
                font,
                material,
            } => self.edit_text(env, scene, frame, *arid, text, *shape, *font, *material),
            ActorOp::AddFromRollCall { arid, place } => {
                let entry = self
                    .roll_call_entry(*arid)
                    .ok_or_else(|| Error::not_found(format!("no actor {arid} in the roll call")))?;
                let mut template = entry.template;
                if self.open_scene(scene)?.actor_index(*arid).is_some() {
                    return Err(Error::invalid(format!(
                        "actor {arid} is in scene {scene} already"
                    )));
                }
                // 3-D text: the template is the TMPL embedded in an ACTR of the actor (the
                // roll call's tag can be stale), as ActorDoc::decode finds it.
                let chunk = if template.sid == SID_USE_CRF {
                    let made = self.new_text_template(&template).map(|t| t.tmpl);
                    let id = self.text_template(*arid).or(made).ok_or_else(|| {
                        Error::not_found(format!(
                            "3-D text actor {arid}: no embedded template in the movie"
                        ))
                    })?;
                    template = Tag::new(SID_USE_CRF, id.tag, id.number);
                    Some(id)
                } else {
                    None
                };
                self.add_actor(env, scene, frame, template, chunk, *arid, *place, &mut sink)?;
                Ok(*arid)
            }
            ActorOp::Delete { arid } => {
                let s = self.open_scene(scene)?;
                let i = s.actor_index(*arid).ok_or_else(|| no_actor(scene, *arid))?;
                s.remove_actor(i);
                self.count_refs(&[*arid], -1);
                self.dirty = true;
                Ok(*arid)
            }
            ActorOp::Chop | ActorOp::ChopBack => {
                let back = matches!(op, ActorOp::ChopBack);
                let s = self.scene(scene).expect("opened above").clone();
                let mut removed = Vec::new();
                let mut kept = s.clone();
                for (i, a) in s.actors.iter().enumerate() {
                    let mut ap = play_at(env, self, a, i, frame, &mut sink)?;
                    let alive = if back {
                        ap.chop_back(&mut sink)?
                    } else {
                        ap.chop(&mut sink)?
                    };
                    if alive && !ap.is_empty() {
                        store(&mut ap, &mut kept.actors[i], &mut sink);
                    } else {
                        removed.push(i);
                    }
                }
                for &i in removed.iter().rev() {
                    kept.remove_actor(i);
                }
                let arids: Vec<i32> = removed.iter().map(|&i| s.actors[i].actor.arid).collect();
                if back {
                    kept.chop_back(frame)?;
                } else {
                    kept.chop(frame)?;
                }
                *self.open_scene(scene)? = kept;
                self.count_refs(&arids, -1);
                if !arids.is_empty() {
                    self.dirty = true;
                }
                Ok(-1)
            }
            ActorOp::Rename { arid, name } => {
                let e = self
                    .roll_call
                    .iter_mut()
                    .find(|e| e.arid == *arid)
                    .ok_or_else(|| Error::not_found(format!("no actor {arid} in the roll call")))?;
                if e.name != *name {
                    mm_core::stn::encode_stn(name)?;
                    e.name = name.clone();
                    self.dirty = true;
                }
                Ok(*arid)
            }
            _ => {
                let arid = op.arid().expect("ops on an actor name it");
                let bkgd = self.open_scene(scene)?.background();
                let camera = self.open_scene(scene)?.camera_at(frame);
                if let ActorOp::Costume {
                    costume: Costume::Generic { material, .. },
                    ..
                } = op
                {
                    self.check_source(env.library(), material.sid)?;
                }
                let snapshot = &*self;
                let placement = |place: &Place| -> Result<Placement> {
                    let b = bkgd.ok_or_else(|| Error::invalid("the scene has no background"))?;
                    env.placement(snapshot, &b, camera, *place)
                };
                let place = match op {
                    ActorOp::AddOnStage { place, .. } => Some(placement(place)?),
                    _ => None,
                };
                let sounds = env.sounds(snapshot);
                let s = snapshot.scene(scene).expect("opened above");
                let i = s.actor_index(arid).ok_or_else(|| no_actor(scene, arid))?;
                let mut ap = play_at(env, snapshot, &s.actors[i], i, frame, &mut sink)?;
                let mut alive = true;
                match op {
                    ActorOp::AddOnStage { .. } => ap.add_on_stage(
                        place.as_ref().expect("computed above"),
                        &sounds,
                        &mut sink,
                    )?,
                    ActorOp::Action {
                        anid, cel, freeze, ..
                    } => ap.set_action(*anid, *cel, *freeze, &sounds, &mut sink)?,
                    ActorOp::Costume { costume, .. } => match *costume {
                        Costume::Custom(cmid) => {
                            ap.set_costume(0, Tag::default(), cmid, true, &mut sink)?
                        }
                        Costume::Generic { set, material } => {
                            ap.set_costume(set, material, 0, false, &mut sink)?
                        }
                    },
                    ActorOp::Rotate { .. }
                    | ActorOp::Size { .. }
                    | ActorOp::Stretch { .. }
                    | ActorOp::Normalize { .. } => transform(&mut ap, op, &mut sink)?,
                    ActorOp::Freeze { frozen, .. } => ap.set_frozen(*frozen, &mut sink)?,
                    ActorOp::RemoveFromStage { .. } => ap.remove_from_stage(&mut sink)?,
                    ActorOp::DeleteForward { all, .. } => {
                        alive = ap.delete_forward(*all, &mut sink)?;
                    }
                    _ => unreachable!("handled above"),
                }
                // Nothing is changed before the edit succeeded (the op may be run outside
                // the history, which would otherwise roll it back).
                if let ActorOp::Costume {
                    costume: Costume::Generic { material, .. },
                    ..
                } = op
                {
                    self.ensure_source_in(Some(env.library()), material.sid)?;
                }
                self.ensure_sound_sources(env.library(), &sounds.used())?;
                let s = self.open_scene(scene)?;
                if alive && !ap.is_empty() {
                    store(&mut ap, &mut s.actors[i], &mut sink);
                    s.dirty = true;
                } else {
                    // Nothing left of the actor (SCEN::FRemActr after FDelete).
                    s.remove_actor(i);
                    self.count_refs(&[arid], -1);
                    self.dirty = true;
                }
                Ok(arid)
            }
        }
    }

    /// `SCEN::FAddActr`: a new `ACTR` with arid `arid` (new or from the roll call) at
    /// `frame`, its start event first (`FAddActrCore` inserts at 0), counted in the
    /// roll call, then `FAddOnStageCore`.
    #[allow(clippy::too_many_arguments)]
    fn add_actor(
        &mut self,
        env: &ActorEnv<'_>,
        scene: usize,
        frame: i32,
        template: Tag,
        template_chunk: Option<ChunkId>,
        arid: i32,
        place: Place,
        sink: &mut EditSink,
    ) -> Result<()> {
        self.check_listed(env.library(), template.sid)?;
        let body = env.body(self, &template)?;
        let sounds = env.sounds(self);
        let s = self.open_scene(scene)?;
        let bkgd = s
            .background()
            .ok_or_else(|| Error::invalid("the scene has no background"))?;
        let camera = s.camera_at(frame);
        let placement = env.placement(self, &bkgd, camera, place)?;
        let s = self.open_scene(scene)?;
        let index = s.actors.len();
        let mut ap = ActorPlay::new_actor(body.clone(), index, arid);
        ap.goto_frame(frame, sink);
        ap.add_on_stage(&placement, &sounds, sink)?;
        let mut doc = ActorDoc {
            actor: mm_movie::file::ActorFile {
                chid: 0,
                cno: mm_core::ChunkNumber(0),
                arid,
                origin: Xyz::default(),
                first_frame: frame,
                last_frame: None,
                template,
                route: Vec::new(),
                events: Vec::new(),
            },
            event_layout: Layout::Index,
            // A 3-D text actor keeps the movie's TMPL (pinned and adopted on save).
            template_chunk,
            extra_kids: Vec::new(),
        };
        store(&mut ap, &mut doc, sink);
        s.actors.push(doc);
        s.start.insert(
            0,
            StartEvent {
                frame: 0,
                kind: StartKind::Actor(index),
            },
        );
        s.dirty = true;
        // MVIE::FAddToRollCall
        match self.roll_call.iter_mut().find(|e| e.arid == arid) {
            Some(e) => {
                e.ref_count = e.ref_count.saturating_add(1);
                e.template = template;
            }
            None => {
                let mut flags = 0;
                if body.template.header.is_prop() || body.is_text() {
                    flags |= BRWS_PROP;
                    if body.is_text() {
                        flags |= BRWS_TDT;
                    }
                }
                self.roll_call.push(RollCallEntry {
                    name: body.name().to_string(),
                    arid,
                    ref_count: 1,
                    browser_flags: flags,
                    template,
                });
                self.arid_lim = self.arid_lim.max(arid.saturating_add(1));
            }
        }
        self.ensure_source_in(Some(env.library()), template.sid)?;
        self.ensure_sound_sources(env.library(), &sounds.used())?;
        self.dirty = true;
        Ok(())
    }

    /// `_aridLim++` for a new actor: a corrupt roll call can leave no free arid (it
    /// saturates at `i32::MAX`), and the new actor must not take one that is in use.
    fn new_arid(&mut self, scene: usize) -> Result<i32> {
        let arid = self.arid_lim;
        if self.roll_call_entry(arid).is_some()
            || self.open_scene(scene)?.actor_index(arid).is_some()
        {
            return Err(Error::invalid(format!(
                "no free actor id (actor {arid} exists already)"
            )));
        }
        Ok(arid)
    }

    /// The easel's material on a 3-D text actor: `ACTR::FSetCostumeCore(0, tagMtrl, ...)`.
    fn text_material(
        &mut self,
        env: &ActorEnv<'_>,
        scene: usize,
        frame: i32,
        arid: i32,
        material: Tag,
    ) -> Result<()> {
        let op = ActorOp::Costume {
            arid,
            costume: Costume::Generic { set: 0, material },
        };
        self.actor_op(env, scene, frame, &op).map(|_| ())
    }

    /// [`ActorOp::EditText`]: `ESLT::_FAcceptChanges` on an actor.
    #[allow(clippy::too_many_arguments)]
    fn edit_text(
        &mut self,
        env: &ActorEnv<'_>,
        scene: usize,
        frame: i32,
        arid: i32,
        text: &Option<String>,
        shape: Option<i32>,
        font: Option<Tag>,
        material: Option<Tag>,
    ) -> Result<i32> {
        let s = self.open_scene(scene)?;
        let i = s.actor_index(arid).ok_or_else(|| no_actor(scene, arid))?;
        let tag = s.actors[i].actor.template;
        let old = self.text_template_info(env, &tag)?;
        let new = crate::TextTemplate {
            text: text.clone().unwrap_or_else(|| old.text.clone()),
            shape: shape.unwrap_or(old.shape),
            font: font.unwrap_or(old.font),
        };
        if new != old && crate::text3d::is_blank(&new.text) {
            // FChangeActrTdt: "delete the actor" (FRemActr)
            return self.actor_op(env, scene, frame, &ActorOp::Delete { arid });
        }
        match &font {
            // (The font is the library's; `old`'s is the movie's.)
            Some(f) => self.check_source(env.library(), f.sid)?,
            None if new != old => self.check_listed(env.library(), new.font.sid)?,
            None => {}
        }
        if new != old {
            self.check_text_template(env, &new)?;
        }
        if let Some(m) = &material {
            self.check_material(env, m)?;
        }
        let mut arid_now = arid;
        if new != old {
            let new_arid = self.new_arid(scene)?;
            let template = self.add_text_template(&new)?;
            let s = self.open_scene(scene)?;
            let a = &mut s.actors[i];
            // ACTR::FChangeTagTmpl: the new template; costume events on body part sets
            // the new body doesn't have (TDTs have one) are removed.
            a.actor.template = template;
            a.template_chunk = Some(ChunkId::new(template.ctg, template.cno));
            let before = a.actor.events.len();
            let keep: Vec<bool> = a
                .actor
                .events
                .iter()
                .map(|e| !matches!(e.kind, mm_movie::file::ActorEventKind::Costume { set, .. } if set >= 1))
                .collect();
            if keep.iter().any(|k| !k) {
                let mut it = keep.iter();
                a.actor
                    .events
                    .retain(|_| *it.next().expect("one per event"));
                // The data order lists entries; drop the removed ones and renumber.
                a.event_layout = match &a.event_layout {
                    Layout::Order(o) if o.len() == before => {
                        let mut new_index = Vec::with_capacity(before);
                        let mut n = 0;
                        for k in &keep {
                            new_index.push(n);
                            n += usize::from(*k);
                        }
                        let o: Vec<usize> = o
                            .iter()
                            .filter(|&&e| keep[e])
                            .map(|&e| new_index[e])
                            .collect();
                        if o.windows(2).all(|w| w[0] < w[1]) {
                            Layout::Index
                        } else {
                            Layout::Order(o)
                        }
                    }
                    _ => Layout::Index,
                };
            }
            // pactr->SetArid(aridNil); FAddToRollCall(pactr, pstn): a new entry.
            a.actor.arid = new_arid;
            s.dirty = true;
            self.roll_call.push(RollCallEntry {
                name: new.text.clone(),
                arid: new_arid,
                ref_count: 1,
                browser_flags: BRWS_PROP | BRWS_TDT,
                template,
            });
            self.arid_lim = self.arid_lim.max(new_arid.saturating_add(1));
            // RemFromRollCall(pactrDup): the old entry stays, with one reference less.
            self.count_refs(&[arid], -1);
            self.ensure_source_in(Some(env.library()), new.font.sid)?;
            self.dirty = true;
            arid_now = new_arid;
        }
        if let Some(m) = material {
            self.text_material(env, scene, frame, arid_now, m)?;
        }
        Ok(arid_now)
    }

    /// A generic material of the library (`MTRL`), as the easel's colour browser offers,
    /// that may go in this movie.
    fn check_material(&self, env: &ActorEnv<'_>, m: &Tag) -> Result<()> {
        if m.ctg != tags::MTRL || env.library().resolve(m)?.is_none() {
            return Err(Error::not_found(format!(
                "material {} is not in the library",
                mm_movie::load::show_tag(m)
            )));
        }
        self.check_source(env.library(), m.sid)
    }

    /// The `TMPL` embedded in an `ACTR` of 3-D text actor `arid` (an open scene's, else
    /// one of the loaded file), if it is still in the movie.
    fn text_template(&self, arid: i32) -> Option<ChunkId> {
        for s in &self.scenes {
            let SceneSlot::Open(d) = s else { continue };
            for a in &d.actors {
                if a.actor.arid == arid
                    && let Some(id) = a.template_chunk
                    && self.has_template(id)
                {
                    return Some(id);
                }
            }
        }
        self.snapshot.chunks_with_tag(tags::ACTR).find_map(|c| {
            let data = self.snapshot.data(c).ok()?;
            // ACTF: bo, osk, XYZ dxyzFullRte, arid, ...
            let (mut r, _) = ByteReader::with_bo_osk(&data, "ACTF").ok()?;
            r.skip(12).ok()?;
            if r.i32().ok()? != arid {
                return None;
            }
            let t = self.snapshot.child_by_chid(c.id, ChildId(0), tags::TMPL)?;
            self.chunks.contains(t.id).then_some(t.id)
        })
    }
}

pub(crate) fn no_actor(scene: usize, arid: i32) -> Error {
    Error::not_found(format!("scene {scene} has no actor {arid}"))
}

/// An actor operation as an undoable [`Command`], at a scene and frame.
pub struct ActorCommand<'e, 'l> {
    pub env: &'e ActorEnv<'l>,
    pub scene: usize,
    pub frame: i32,
    pub op: ActorOp,
    /// The arid the last run changed (the new actor's for [`ActorOp::Add`]; -1 for
    /// [`ActorOp::Chop`] and [`ActorOp::ChopBack`]).
    pub arid: Option<i32>,
}

impl<'e, 'l> ActorCommand<'e, 'l> {
    pub fn new(env: &'e ActorEnv<'l>, scene: usize, frame: i32, op: ActorOp) -> Self {
        ActorCommand {
            env,
            scene,
            frame,
            op,
            arid: None,
        }
    }
}

impl Command for ActorCommand<'_, '_> {
    fn label(&self) -> String {
        self.op.label().to_string()
    }

    fn apply(&mut self, ed: &mut Edit<'_>) -> Result<Effect> {
        ed.touch_movie();
        let doc = ed.touch_scene(self.scene)?;
        let arid = doc.actor_op(self.env, self.scene, self.frame, &self.op)?;
        self.arid = Some(arid);
        *ed.cursor = Cursor {
            scene: Some(self.scene),
            frame: self.frame,
        };
        Ok(match self.op {
            ActorOp::Chop | ActorOp::ChopBack => Effect::Scene(self.scene),
            _ => Effect::Actor {
                scene: self.scene,
                arid,
            },
        })
    }

    fn renamed(&self) -> Option<(usize, i32, i32)> {
        match self.op {
            ActorOp::EditText { arid, .. } => (self.arid)
                .filter(|&now| now != arid)
                .map(|now| (self.scene, arid, now)),
            _ => None,
        }
    }
}
