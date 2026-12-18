//! The working document: [`MovieDoc`] and the scenes decoded from it.

use std::collections::{BTreeMap, BTreeSet};

use mm_chunky::group::StringTable;
use mm_chunky::{ChunkId, ChunkyDoc, ChunkyFile, Kid};
use mm_core::{ByteReader, ChildId, ChunkNumber, ChunkTag, Error, Result, SID_USE_CRF, Tag};
use mm_movie::encode::{Layout, RichTextRecord, stored_layout};
use mm_movie::file::{
    ActorEventKind, ActorFile, MovieHeader, RollCallEntry, SceneEvent, SceneEventKind, SceneFile,
    TextBoxFile, Transition, read_tag, tags,
};
use mm_movie::sound::SoundInfo;
use mm_movie::text::{AGPA, GLMP, TEXT};

use crate::sources::SourceList;

/// A movie being edited. See the [crate docs](crate).
///
/// ```no_run
/// # fn demo(bytes: Vec<u8>) -> mm_core::Result<()> {
/// let mut doc = mm_edit::MovieDoc::open(bytes)?;
/// doc.mark_scene_dirty(0)?; // decode scene 0 and have it rewritten on save
/// let saved: Vec<u8> = doc.save(&mm_edit::SaveOptions::default())?;
/// # Ok(()) }
/// ```
#[derive(Debug, Clone)]
pub struct MovieDoc {
    /// The working graph: everything not decoded lives here.
    pub(crate) chunks: ChunkyDoc,
    /// The file `chunks` was loaded from: stored scenes are decoded from it, and its index
    /// gives the creation order of the loaded chunks.
    pub(crate) snapshot: ChunkyFile,
    /// The first `MVIE` (`MVIE::PmvieNew`).
    pub(crate) mvie: ChunkId,
    pub(crate) header: MovieHeader,
    pub(crate) title: String,
    pub(crate) roll_call: Vec<RollCallEntry>,
    pub(crate) sources: SourceList,
    pub(crate) arid_lim: i32,
    pub(crate) scenes: Vec<SceneSlot>,
    /// The `SCEN` chunks of the loaded file, by chid: saving relinks them when scenes
    /// were inserted, removed or moved.
    pub(crate) loaded_scenes: Vec<ChunkId>,
    pub(crate) sounds: Vec<UserSound>,
    /// Sounds imported since the file was loaded (`MVIE::FCopySndFileToMvie`), written
    /// as `MSND` + `WAVE` at their chunk numbers when the movie is saved. Each is also in
    /// `sounds`.
    pub(crate) imports: Vec<crate::sound::ImportedSound>,
    /// 3-D text templates made since the file was loaded (`MVIE::FInsTdt`,
    /// `FChangeActrTdt`), written as `TMPL` + `TDT ` at their chunk numbers when the
    /// movie is saved.
    pub(crate) text_templates: Vec<crate::text3d::NewTextTemplate>,
    /// Movie-level changes (title, roll call, sources).
    pub(crate) dirty: bool,
    /// Which opened movie this is (copies of it share it): a clip pasted back into the
    /// movie it came from uses its sounds and templates rather than copies.
    pub(crate) identity: u64,
}

/// The next [`MovieDoc::identity`].
static NEXT_IDENTITY: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// A scene of a [`MovieDoc`], index = `SCEN` child id of `MVIE`.
#[derive(Debug, Clone)]
pub enum SceneSlot {
    /// Untouched: the scene's chunks stay as they are.
    Stored(ChunkId),
    /// Decoded, maybe dirty.
    Open(Box<SceneDoc>),
}

/// What a scene list shows without decoding the scene: its `SCENH`, name and thumbnail.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SceneInfo {
    /// The `SCEN` chunk (of the loaded file; `None` for a scene not saved yet).
    pub id: Option<ChunkId>,
    pub name: String,
    pub first_frame: i32,
    pub last_frame: i32,
    pub transition: Transition,
    /// The `THUM` chunk (chid 0), if any.
    pub thumbnail: Option<ChunkId>,
}

/// A user sound stored in the movie: an `MSND` child of `MVIE`.
#[derive(Debug, Clone, PartialEq)]
pub struct UserSound {
    pub chid: u32,
    pub id: ChunkId,
    pub info: SoundInfo,
}

/// A scene decoded for editing, at the granularity of `SCEN::FWrite`.
///
/// Start events reference actors and text boxes by index into [`SceneDoc::actors`] and
/// [`SceneDoc::tboxes`], as `PACTR`/`PTBOX` do in memory; child ids are assigned when the
/// scene is written (0, 1, 2, ... in start-event order, as retail renumbers them).
#[derive(Debug, Clone, PartialEq)]
pub struct SceneDoc {
    /// The `SCEN` this was decoded from (in the loaded file).
    pub origin: Option<ChunkId>,
    pub name: String,
    pub first_frame: i32,
    pub last_frame: i32,
    /// Played when the scene ends.
    pub transition: Transition,
    /// `GGST`, in stored order: retail has the actors newest first, then the background,
    /// then the text boxes.
    pub start: Vec<StartEvent>,
    /// `GGFR`: sounds, camera changes and pauses, sorted by frame.
    pub frame: Vec<SceneEvent>,
    pub actors: Vec<ActorDoc>,
    pub tboxes: Vec<TboxDoc>,
    pub thumbnail: Thumb,
    /// Children of the `SCEN` that the scene's own structures don't account for (unknown
    /// tags, or known ones at chids nothing refers to). A rewritten scene adopts them at
    /// the same chids; retail would drop them.
    pub extra_kids: Vec<Kid>,
    pub(crate) dirty: bool,
}

/// One start event (`GGST`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartEvent {
    /// `SEV.nfrm`: uninitialised memory in retail; kept as stored, 0 for new events.
    pub frame: i32,
    pub kind: StartKind,
}

/// What a start event does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartKind {
    /// `sevtAddActr`: index into [`SceneDoc::actors`].
    Actor(usize),
    /// `sevtAddTbox`: index into [`SceneDoc::tboxes`].
    TextBox(usize),
    /// `sevtSetBkgd`.
    Background(Tag),
    /// `sevtChngCamera` (retail never writes one as a start event).
    Camera(i32),
    /// Unknown `sevt`, kept with its bytes.
    Unknown { sevt: i32, data: Vec<u8> },
}

/// An actor: `ACTF`, route and events.
#[derive(Debug, Clone, PartialEq)]
pub struct ActorDoc {
    /// The decoded actor. `chid` and `cno` are those of the loaded file and are not used
    /// when writing.
    pub actor: ActorFile,
    /// Data order of the stored `GGAE`: retail's live group keeps the order of its edit
    /// history, and writes it back that way.
    pub event_layout: Layout,
    /// The embedded `TMPL` of a 3-D text actor (`sid` 0 template), kept as it is and
    /// adopted by the rewritten actor (`ACTR::FWrite`).
    pub template_chunk: Option<ChunkId>,
    /// Children of the `ACTR` other than `PATH`, `GGAE` and the embedded `TMPL`.
    pub extra_kids: Vec<Kid>,
}

/// A text box: `TBOXH` and its rich text.
#[derive(Debug, Clone, PartialEq)]
pub struct TboxDoc {
    pub text_box: TextBoxFile,
    /// The rich text exactly as stored, written back while the text is unchanged. Set it
    /// to `None` when [`TextBoxFile::text`] changes; the text is then written in the form
    /// Kauai gives a freshly typed document ([`RichTextRecord::from_rich_text`]).
    pub record: Option<RichTextRecord>,
    /// Children of the `TBOX` other than its `RTXT`.
    pub extra_kids: Vec<Kid>,
    /// Children of the `RTXT` other than `TEXT`, `GLMP` and `AGPA`.
    pub rtxt_extra_kids: Vec<Kid>,
    /// The character properties formatting gave an insertion point (`TXRG::_chpIns`), and
    /// that point (a stored character index): text typed there takes them. An emptied box
    /// keeps the formatting of what was deleted (at 0). Not saved: a Kauai document has
    /// nowhere to keep them, so only an empty box's font and size (the document defaults)
    /// survive saving.
    pub insert_props: Option<(usize, mm_movie::text::CharProps)>,
}

/// A scene thumbnail.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Thumb {
    /// The stored `THUM`. A rewritten scene writes its (unpacked) data into a new `THUM`,
    /// as retail writes back the `MBMP` it read when it did not redraw the scene.
    Kept(ChunkId),
    /// A new `MBMP`.
    Fresh(Vec<u8>),
    /// No thumbnail.
    None,
}

/// A broken invariant found by [`MovieDoc::validate`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    /// Where (e.g. `scene 2 actor 0`).
    pub context: String,
    pub message: String,
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.context, self.message)
    }
}

fn problem(context: impl Into<String>, message: impl Into<String>) -> Problem {
    Problem {
        context: context.into(),
        message: message.into(),
    }
}

/// The first child of `id` with this chid and tag.
pub(crate) fn kid_of(doc: &ChunkyDoc, id: ChunkId, chid: u32, tag: ChunkTag) -> Option<ChunkId> {
    doc.get(id)?
        .kids
        .iter()
        .find(|k| k.chid.0 == chid && k.id.tag == tag)
        .map(|k| k.id)
}

impl MovieDoc {
    /// Open a movie held in memory. A v3DMM movie (`.vmm`) is refused: its expansions
    /// would be lost when it is saved (the movie editor opens it and keeps them).
    pub fn open(bytes: impl Into<Vec<u8>>) -> Result<MovieDoc> {
        let bytes = bytes.into();
        if mm_movie::vmm::is_vmm(&bytes) {
            return Err(Error::unsupported(
                "a v3DMM movie (.vmm): open it in the movie editor, which keeps the expansions it carries",
            ));
        }
        Self::from_file(ChunkyFile::from_bytes(bytes)?)
    }

    /// Open a parsed movie file: decodes the movie-level parts only.
    pub fn from_file(file: ChunkyFile) -> Result<MovieDoc> {
        let chunks = ChunkyDoc::from_file(&file);
        let mvie = file
            .chunks_with_tag(tags::MVIE)
            .next()
            .ok_or_else(|| Error::not_found("no MVIE chunk (not a movie)"))?;
        let mvie_id = mvie.id;
        let title = mvie.name.clone().unwrap_or_default();
        let data = file.data(mvie)?;
        let (mut r, osk) = ByteReader::with_bo_osk(&data, "MFP")?;
        let header = MovieHeader {
            order: r.order(),
            osk,
            version: r.i16().unwrap_or(0),
            version_back: r.i16().unwrap_or(0),
        };
        let gst = |chid: u32| file.child_by_chid(mvie_id, ChildId(chid), tags::GST);
        let roll_call = match gst(0) {
            Some(c) => parse_roll_call(&file.data(c)?)?,
            None => Vec::new(),
        };
        let sources = match gst(1) {
            Some(c) => parse_sources(&file.data(c)?)?,
            None => Vec::new(),
        };
        // FReadRollCall: arids are allocated from the highest one + 1.
        let arid_lim = roll_call
            .iter()
            .map(|e| e.arid.saturating_add(1))
            .max()
            .unwrap_or(0)
            .max(0);
        // PmvieNew counts scenes until the first missing chid.
        let mut scen_kids: BTreeMap<u32, ChunkId> = BTreeMap::new();
        for (c, chid) in file.children(mvie_id) {
            if c.id.tag == tags::SCEN {
                // the first kid with a chid, as FGetKidChidCtg finds it
                scen_kids.entry(chid.0).or_insert(c.id);
            }
        }
        let mut scenes = Vec::new();
        while let Some(id) = scen_kids.get(&(scenes.len() as u32)) {
            scenes.push(SceneSlot::Stored(*id));
        }
        let loaded_scenes = scenes
            .iter()
            .filter_map(|s| match s {
                SceneSlot::Stored(id) => Some(*id),
                SceneSlot::Open(_) => None,
            })
            .collect();
        let mut sounds = Vec::new();
        let mut measured = mm_movie::sound::Measured::default();
        for (c, chid) in file.children(mvie_id) {
            if c.id.tag == tags::MSND
                && let Ok(info) = SoundInfo::from_chunk_with(&file, c, &mut measured)
            {
                sounds.push(UserSound {
                    chid: chid.0,
                    id: c.id,
                    info,
                });
            }
        }
        Ok(MovieDoc {
            chunks,
            snapshot: file,
            mvie: mvie_id,
            header,
            title,
            roll_call,
            sources: SourceList::loaded(sources),
            arid_lim,
            scenes,
            loaded_scenes,
            sounds,
            imports: Vec::new(),
            text_templates: Vec::new(),
            dirty: false,
            identity: NEXT_IDENTITY.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        })
    }

    /// The working chunk graph (scenes not opened, and everything else not decoded).
    pub fn chunks(&self) -> &ChunkyDoc {
        &self.chunks
    }

    /// The `MVIE` chunk.
    pub fn mvie(&self) -> ChunkId {
        self.mvie
    }

    /// The movie header (`MFP`), never rewritten.
    pub fn header(&self) -> MovieHeader {
        self.header
    }

    /// The title (the `MVIE` chunk name).
    pub fn title(&self) -> &str {
        &self.title
    }

    /// Change the title.
    pub fn set_title(&mut self, title: impl Into<String>) {
        self.title = title.into();
        self.dirty = true;
    }

    /// The roll call (`GST` chid 0), in file order.
    pub fn roll_call(&self) -> &[RollCallEntry] {
        &self.roll_call
    }

    /// The source list (`GST` chid 1): `(sid, "Long/Short")`.
    pub fn sources(&self) -> &[(i32, String)] {
        &self.sources
    }

    /// The next free actor id (`_aridLim`).
    pub fn arid_lim(&self) -> i32 {
        self.arid_lim
    }

    /// The user sounds (`MSND` children of `MVIE`), those imported since loading last.
    pub fn sounds(&self) -> &[UserSound] {
        &self.sounds
    }

    /// Number of scenes.
    pub fn scene_count(&self) -> usize {
        self.scenes.len()
    }

    /// The scene slots.
    pub fn scenes(&self) -> &[SceneSlot] {
        &self.scenes
    }

    /// Whether saving would change anything.
    pub fn is_dirty(&self) -> bool {
        self.dirty
            || self
                .scenes
                .iter()
                .any(|s| matches!(s, SceneSlot::Open(d) if d.dirty))
    }

    /// A scene's header, name and thumbnail, without decoding it.
    pub fn scene_info(&self, i: usize) -> Result<SceneInfo> {
        match self.slot(i)? {
            SceneSlot::Open(d) => Ok(SceneInfo {
                id: d.origin,
                name: d.name.clone(),
                first_frame: d.first_frame,
                last_frame: d.last_frame,
                transition: d.transition,
                thumbnail: match d.thumbnail {
                    Thumb::Kept(id) => Some(id),
                    _ => None,
                },
            }),
            SceneSlot::Stored(id) => {
                let id = *id;
                let c = self
                    .chunks
                    .get(id)
                    .ok_or_else(|| Error::not_found(format!("{id}")))?;
                let data = c.data()?;
                if data.len() != 16 {
                    return Err(Error::invalid(format!(
                        "SCENH is {} bytes (expected 16)",
                        data.len()
                    )));
                }
                let (mut r, _) = ByteReader::with_bo_osk(&data, "SCENH")?;
                let last_frame = r.i32()?;
                let first_frame = r.i32()?;
                let transition = Transition::from_raw(r.i32()?);
                Ok(SceneInfo {
                    id: Some(id),
                    name: c.name().unwrap_or_default().to_string(),
                    first_frame,
                    last_frame,
                    transition,
                    thumbnail: kid_of(&self.chunks, id, 0, tags::THUM),
                })
            }
        }
    }

    fn slot(&self, i: usize) -> Result<&SceneSlot> {
        self.scenes
            .get(i)
            .ok_or_else(|| Error::not_found(format!("scene {i}")))
    }

    /// The decoded scene, if it was opened.
    pub fn scene(&self, i: usize) -> Option<&SceneDoc> {
        match self.scenes.get(i)? {
            SceneSlot::Open(d) => Some(d),
            SceneSlot::Stored(_) => None,
        }
    }

    /// Decode a scene for editing (`SCEN::PscenRead`), if it isn't open yet. Opening alone
    /// doesn't make it dirty. Fails, leaving it stored, if the scene can't be decoded
    /// without loss (the decoder skipped or repaired something).
    pub fn open_scene(&mut self, i: usize) -> Result<&mut SceneDoc> {
        if let SceneSlot::Stored(id) = *self.slot(i)? {
            let d = SceneDoc::decode(&self.snapshot, i as u32, id)?;
            self.scenes[i] = SceneSlot::Open(Box::new(d));
        }
        match &mut self.scenes[i] {
            SceneSlot::Open(d) => Ok(d),
            SceneSlot::Stored(_) => unreachable!("opened above"),
        }
    }

    /// Open a scene and mark it changed, so that saving rewrites it.
    pub fn mark_scene_dirty(&mut self, i: usize) -> Result<()> {
        self.open_scene(i)?.dirty = true;
        Ok(())
    }

    /// Check the document invariants (`docs/editor-design.md` §4) on the open scenes and
    /// the movie-level parts.
    pub fn validate(&self) -> Vec<Problem> {
        let mut out = Vec::new();
        let mut arids = BTreeSet::new();
        for e in &self.roll_call {
            if !arids.insert(e.arid) {
                out.push(problem("roll call", format!("arid {} twice", e.arid)));
            }
        }
        for (i, s) in self.scenes.iter().enumerate() {
            // MVIE::FAddToCmvi needs every scene's THUM (saving gives a rewritten scene
            // a blank one if it has none).
            let thum = match s {
                SceneSlot::Open(d) => match d.thumbnail {
                    Thumb::Kept(id) => self.chunks.contains(id),
                    Thumb::Fresh(_) | Thumb::None => true,
                },
                SceneSlot::Stored(id) => kid_of(&self.chunks, *id, 0, tags::THUM).is_some(),
            };
            if !thum {
                out.push(problem(format!("scene {i}"), "no thumbnail (THUM)"));
            }
            if let SceneSlot::Open(d) = s {
                d.validate(&format!("scene {i}"), &arids, self, &mut out);
            }
        }
        out
    }
}

fn parse_roll_call(data: &[u8]) -> Result<Vec<RollCallEntry>> {
    let gst = StringTable::parse_gst(data)?;
    let mut out = Vec::new();
    for e in gst.iter().flatten() {
        let mut r = ByteReader::new(e.extra, gst.order);
        out.push(RollCallEntry {
            name: e.text.clone(),
            arid: r.i32()?,
            ref_count: r.i32()?,
            browser_flags: r.u32()?,
            template: read_tag(&mut r)?,
        });
    }
    Ok(out)
}

fn parse_sources(data: &[u8]) -> Result<Vec<(i32, String)>> {
    let gst = StringTable::parse_gst(data)?;
    let mut out = Vec::new();
    for e in gst.iter().flatten() {
        let sid = ByteReader::new(e.extra, gst.order).i32()?;
        out.push((sid, e.text.clone()));
    }
    Ok(out)
}

/// The kids of `id` in `file`.
fn kids(file: &ChunkyFile, id: ChunkId) -> Vec<Kid> {
    file.get_id(id).map(|c| c.kids.clone()).unwrap_or_default()
}

/// The first kid `(tag, chid)` of `id`, as `child_by_chid` finds it.
fn first_kid(file: &ChunkyFile, id: ChunkId, chid: u32, tag: ChunkTag) -> Option<Kid> {
    file.child_by_chid(id, ChildId(chid), tag).map(|c| Kid {
        id: c.id,
        chid: ChildId(chid),
    })
}

impl SceneDoc {
    /// Decode the scene `SCEN` `id` at chid `chid` of the movie.
    pub(crate) fn decode(file: &ChunkyFile, chid: u32, id: ChunkId) -> Result<SceneDoc> {
        let (s, warnings) = SceneFile::parse(file, chid, id.number)?;
        if let Some(w) = warnings.first() {
            return Err(Error::invalid(format!(
                "scene {chid} can't be decoded without loss ({} problems, first: {w})",
                warnings.len()
            )));
        }
        let mut used: Vec<Kid> = Vec::new();
        used.extend(first_kid(file, id, 0, tags::GGFR));
        used.extend(first_kid(file, id, 1, tags::GGST));
        used.extend(first_kid(file, id, 0, tags::THUM));

        let mut actors = Vec::new();
        for a in &s.actors {
            used.push(Kid {
                id: ChunkId::new(tags::ACTR, a.cno),
                chid: ChildId(a.chid),
            });
            actors.push(ActorDoc::decode(file, a.clone())?);
        }
        let mut tboxes = Vec::new();
        for t in &s.text_boxes {
            used.push(Kid {
                id: ChunkId::new(tags::TBOX, t.cno),
                chid: ChildId(t.chid),
            });
            tboxes.push(TboxDoc::decode(file, t.clone())?);
        }
        let mut start = Vec::with_capacity(s.start_events.len());
        for e in &s.start_events {
            let kind = match &e.kind {
                SceneEventKind::AddActor { actor: Some(i), .. } => StartKind::Actor(*i),
                SceneEventKind::AddTextBox {
                    text_box: Some(i), ..
                } => StartKind::TextBox(*i),
                SceneEventKind::Background(t) => StartKind::Background(*t),
                SceneEventKind::Camera(c) => StartKind::Camera(*c),
                SceneEventKind::Unknown { sevt, data } => StartKind::Unknown {
                    sevt: *sevt,
                    data: data.clone(),
                },
                other => {
                    return Err(Error::invalid(format!(
                        "scene {chid}: {other:?} in the start events"
                    )));
                }
            };
            start.push(StartEvent {
                frame: e.frame,
                kind,
            });
        }
        // User sounds are named twice: by the tag's cno and by the scene's MSND child at
        // the event's chid. Retail plays (and the decoder resolves) the child, and
        // MVIE::FResolveSndTag updates the tag in memory when the sound is used, so a
        // stale cno (left by a sound import) is corrected here. Otherwise SCEN::FWrite
        // would adopt the MSND the stale tag names.
        let msnd_at = |chid: u32| first_kid(file, id, chid, tags::MSND).map(|k| k.id.number);
        let mut frame = s.frame_events;
        for e in &mut frame {
            if let SceneEventKind::Sound(snd) = &mut e.kind {
                for (chid, t) in &mut snd.sounds {
                    if t.sid == SID_USE_CRF
                        && let Some(cno) = msnd_at(*chid)
                    {
                        t.cno = cno;
                    }
                }
            }
        }
        for a in &mut actors {
            for e in &mut a.actor.events {
                if let ActorEventKind::Sound(snd) = &mut e.kind
                    && snd.tag.sid == SID_USE_CRF
                    && let Some(cno) = msnd_at(snd.chid)
                {
                    snd.tag.cno = cno;
                }
            }
        }
        // MSND kids are derived from the sound events when the scene is written
        // (SCEN::FWrite, ACTR::FWrite), like retail, so none of them are extra.
        let extra_kids = kids(file, id)
            .into_iter()
            .filter(|k| k.id.tag != tags::MSND && !used.contains(k))
            .collect();
        Ok(SceneDoc {
            origin: Some(id),
            name: s.name,
            first_frame: s.first_frame,
            last_frame: s.last_frame,
            transition: s.transition,
            start,
            frame,
            actors,
            tboxes,
            thumbnail: s.thumbnail.map_or(Thumb::None, Thumb::Kept),
            extra_kids,
            dirty: false,
        })
    }

    /// Whether saving rewrites the scene.
    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    /// Mark the scene changed (commands do this).
    pub fn set_dirty(&mut self) {
        self.dirty = true;
    }

    /// The background (first `sevtSetBkgd`, `SCEN::FGetTagBkgd`).
    pub fn background(&self) -> Option<Tag> {
        self.start.iter().find_map(|e| match e.kind {
            StartKind::Background(t) => Some(t),
            _ => None,
        })
    }

    /// The user sounds the scene's events use: `(chid, MSND cno)` of every `sid` 0 tag,
    /// frame events first, then each actor's events in start-event order (the order in
    /// which `SCEN::FWrite` and `ACTR::FWrite` adopt them).
    pub fn user_sounds(&self) -> Vec<(u32, ChunkNumber)> {
        let mut out = Vec::new();
        for e in &self.frame {
            if let SceneEventKind::Sound(s) = &e.kind {
                for (chid, t) in &s.sounds {
                    if t.sid == SID_USE_CRF {
                        out.push((*chid, t.cno));
                    }
                }
            }
        }
        for e in &self.start {
            if let StartKind::Actor(i) = e.kind
                && let Some(a) = self.actors.get(i)
            {
                for ev in &a.actor.events {
                    if let ActorEventKind::Sound(s) = &ev.kind
                        && s.tag.sid == SID_USE_CRF
                    {
                        out.push((s.chid, s.tag.cno));
                    }
                }
            }
        }
        out
    }

    fn validate(&self, ctx: &str, arids: &BTreeSet<i32>, doc: &MovieDoc, out: &mut Vec<Problem>) {
        let bkgds = self
            .start
            .iter()
            .filter(|e| matches!(e.kind, StartKind::Background(_)))
            .count();
        if bkgds != 1 {
            out.push(problem(ctx, format!("{bkgds} backgrounds (expected 1)")));
        }
        let mut actor_refs = vec![0usize; self.actors.len()];
        let mut tbox_refs = vec![0usize; self.tboxes.len()];
        for e in &self.start {
            match e.kind {
                StartKind::Actor(i) => match actor_refs.get_mut(i) {
                    Some(n) => *n += 1,
                    None => out.push(problem(ctx, format!("start event names actor {i}"))),
                },
                StartKind::TextBox(i) => match tbox_refs.get_mut(i) {
                    Some(n) => *n += 1,
                    None => out.push(problem(ctx, format!("start event names text box {i}"))),
                },
                _ => {}
            }
        }
        for (i, n) in actor_refs.iter().enumerate() {
            if *n != 1 {
                out.push(problem(ctx, format!("actor {i} has {n} start events")));
            }
        }
        for (i, n) in tbox_refs.iter().enumerate() {
            if *n != 1 {
                out.push(problem(ctx, format!("text box {i} has {n} start events")));
            }
        }
        let mut last = i32::MIN;
        let mut cameras = BTreeSet::new();
        for e in &self.frame {
            if e.frame < last {
                out.push(problem(
                    ctx,
                    format!("frame events out of order at {}", e.frame),
                ));
            }
            last = e.frame;
            if e.frame < self.first_frame || e.frame > self.last_frame {
                out.push(problem(
                    ctx,
                    format!(
                        "frame event at {} outside {}..={}",
                        e.frame, self.first_frame, self.last_frame
                    ),
                ));
            }
            match e.kind {
                SceneEventKind::Sound(_) | SceneEventKind::Pause(_) => {}
                SceneEventKind::Camera(_) => {
                    if !cameras.insert(e.frame) {
                        out.push(problem(ctx, format!("two camera changes at {}", e.frame)));
                    }
                }
                _ => out.push(problem(ctx, format!("{:?} in the frame events", e.kind))),
            }
        }
        for (i, a) in self.actors.iter().enumerate() {
            let actx = format!("{ctx} actor {i}");
            if !arids.contains(&a.actor.arid) {
                out.push(problem(
                    &actx,
                    format!("arid {} not in the roll call", a.actor.arid),
                ));
            }
            if !matches!(
                a.actor.events.first().map(|e| &e.kind),
                Some(ActorEventKind::Add { .. })
            ) {
                out.push(problem(&actx, "the first event is not Add"));
            }
            let key = |r: &mm_movie::file::Rtel| (r.irpt, r.offset, r.dnfrm);
            if a.actor
                .events
                .windows(2)
                .any(|w| key(&w[1].rtel) < key(&w[0].rtel))
            {
                out.push(problem(&actx, "events not sorted by route location"));
            }
        }
        for (chid, cno) in self.user_sounds() {
            let id = ChunkId::new(tags::MSND, cno);
            if !doc.chunks.contains(id) && !doc.imports.iter().any(|s| s.msnd == id) {
                out.push(problem(
                    ctx,
                    format!("user sound chid {chid}: no MSND {cno:?}"),
                ));
            }
        }
    }
}

impl ActorDoc {
    fn decode(file: &ChunkyFile, actor: ActorFile) -> Result<ActorDoc> {
        let id = ChunkId::new(tags::ACTR, actor.cno);
        let ggae = first_kid(file, id, 0, tags::GGAE)
            .ok_or_else(|| Error::invalid(format!("{id}: no GGAE")))?;
        let event_layout = stored_layout(&file.data_of(ggae.id.tag, ggae.id.number)?)
            .ok_or_else(|| Error::invalid(format!("{id}: bad GGAE")))?;
        let mut used: Vec<Kid> = vec![ggae];
        used.extend(first_kid(file, id, 0, tags::PATH));
        let template_chunk = if actor.template.sid == SID_USE_CRF {
            let k = first_kid(file, id, 0, tags::TMPL);
            used.extend(k);
            k.map(|k| k.id)
        } else {
            None
        };
        let extra_kids = kids(file, id)
            .into_iter()
            .filter(|k| !used.contains(k))
            .collect();
        Ok(ActorDoc {
            actor,
            event_layout,
            template_chunk,
            extra_kids,
        })
    }
}

impl TboxDoc {
    fn decode(file: &ChunkyFile, text_box: TextBoxFile) -> Result<TboxDoc> {
        let id = ChunkId::new(tags::TBOX, text_box.cno);
        // The decoder found the RTXT at the chid TBOXH names.
        let data = file.data_of(id.tag, id.number)?;
        let (mut r, _) = ByteReader::with_bo_osk(&data, "TBOXH")?;
        r.skip(24)?;
        let rchid = r.u32()?;
        let rtxt = first_kid(file, id, rchid, tags::RTXT)
            .ok_or_else(|| Error::invalid(format!("{id}: no RTXT")))?;
        let record = RichTextRecord::load(file, rtxt.id).ok();
        let extra_kids = kids(file, id).into_iter().filter(|k| *k != rtxt).collect();
        let rtxt_used: Vec<Kid> = [TEXT, GLMP, AGPA]
            .into_iter()
            .filter_map(|t| first_kid(file, rtxt.id, 0, t))
            .collect();
        let rtxt_extra_kids = kids(file, rtxt.id)
            .into_iter()
            .filter(|k| !rtxt_used.contains(k))
            .collect();
        Ok(TboxDoc {
            text_box,
            record,
            extra_kids,
            rtxt_extra_kids,
            insert_props: None,
        })
    }
}
