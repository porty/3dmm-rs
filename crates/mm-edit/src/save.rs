//! Saving a [`MovieDoc`] the way 3D Movie Maker 1.0 saves (`docs/editor-design.md` §2, §7).
//!
//! The chunk numbers of rewritten scenes come from the order in which retail creates
//! chunks, so that order is followed exactly:
//!
//! * `MVIE::FAutoSave` per dirty scene: `SCEN::FWrite` into new chunks while the old
//!   scene exists, adopt the new `SCEN` at the scene's chid, a new roll call `GST`
//!   (chid 0) and source list `GST` (chid 1), the `MVIE` name, then `DeleteChild` of
//!   the old scene and the old `GST`s.
//! * `SCEN::FWrite`: `SCEN`; for each start event an `ACTR` (`ACTR::FWrite`: adopt the
//!   embedded `TMPL`, `ACTF`, `PATH`, `GGAE`) or a `TBOX` (`TBOX::FWrite` →
//!   `TXRD::FSaveToChunk`: `RTXT`, `TEXT`, `GLMP`, `AGPA` if there are font arguments);
//!   then `GGFR`, `GGST`, `THUM`, and the `SCENH` and name.
//! * `MVIE::_FDoMtrlTmplGC`, then `CFL::FSave` to a new file.
//!
//! A session that changed several scenes saved each one when the user left it
//! (`MVIE::FSwitchScen` → `FAutoSave`) and the last one on Save; this module replays
//! that with the dirty scenes in index order, the last cycle being the Save itself
//! (which drops roll-call entries with `cactRef == 0`).

use std::collections::{BTreeSet, HashMap};

use mm_chunky::{ChunkData, ChunkId, ChunkyDoc, Kid};
use mm_core::{ChunkNumber, ChunkTag, Error, Result, SID_USE_CRF, Tag};
use mm_movie::encode::{self, Format, Layout, RichTextRecord};
use mm_movie::file::{ActorEventKind, SceneEvent, SceneEventKind, SceneFile, tags};
use mm_movie::text::{AGPA, GLMP, TEXT};

use crate::doc::{MovieDoc, SceneDoc, SceneSlot, StartKind, Thumb, kid_of};

/// How to save.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SaveOptions {
    /// Remove user sounds that only the movie refers to (`MVIE::_DoSndGarbageCollection`
    /// with `fPurgeAll`), as retail does when the document is closed and the user agrees.
    /// Without it they are kept, except deleted ones (no data), which retail always
    /// removes when it closes the document.
    pub purge_unused_sounds: bool,
}

/// The working file during a save: the chunk graph and the order chunks were created in.
struct Session {
    doc: ChunkyDoc,
    created: Vec<ChunkId>,
    fmt: Format,
}

impl Session {
    /// `CFL::FAdd`: a new chunk at the lowest free number.
    fn add(&mut self, tag: ChunkTag, data: Vec<u8>) -> Result<ChunkId> {
        let id = self.doc.add(tag, ChunkData::Raw(data))?;
        self.created.push(id);
        Ok(id)
    }

    /// `CFL::FAddChild`.
    fn add_child(
        &mut self,
        parent: ChunkId,
        chid: u32,
        tag: ChunkTag,
        data: Vec<u8>,
    ) -> Result<ChunkId> {
        let id = self.add(tag, data)?;
        self.doc.adopt_child(parent, id, chid)?;
        Ok(id)
    }

    fn adopt_extras(&mut self, parent: ChunkId, kids: &[Kid]) -> Result<()> {
        for k in kids {
            if self.doc.contains(k.id) {
                self.doc.adopt_child(parent, k.id, k.chid)?;
            }
        }
        Ok(())
    }

    /// [`Session::adopt_extras`] for a rewritten `SCEN`, whose actors and text boxes are
    /// renumbered 0, 1, 2, ...: an extra `ACTR` or `TBOX` at a chid the new scene (or
    /// another extra) already uses moves to the lowest free chid of its tag, so that no
    /// chid names two of them and the start events keep naming the scene's own.
    fn adopt_scene_extras(&mut self, scen: ChunkId, kids: &[Kid]) -> Result<()> {
        let renumbered = [tags::ACTR, tags::TBOX];
        let mut taken: BTreeSet<(ChunkTag, u32)> = self
            .doc
            .get(scen)
            .map(|c| c.kids.iter().map(|k| (k.id.tag, k.chid.0)).collect())
            .unwrap_or_default();
        let (keep, moved): (Vec<Kid>, Vec<Kid>) = kids
            .iter()
            .partition(|k| !renumbered.contains(&k.id.tag) || taken.insert((k.id.tag, k.chid.0)));
        self.adopt_extras(scen, &keep)?;
        for k in moved {
            if !self.doc.contains(k.id) {
                continue;
            }
            let chid = (0..=u32::MAX)
                .find(|c| !taken.contains(&(k.id.tag, *c)))
                .ok_or_else(|| Error::invalid(format!("{scen}: no free chid")))?;
            taken.insert((k.id.tag, chid));
            self.doc.adopt_child(scen, k.id, chid)?;
        }
        Ok(())
    }

    /// The user-sound adoption of `SCEN::FWrite` and `ACTR::FWrite`: unless the scene
    /// already has an `MSND` at `chid`, adopt the one the tag names if it exists.
    fn adopt_sound(&mut self, scen: ChunkId, chid: u32, cno: ChunkNumber) -> Result<()> {
        let msnd = ChunkId::new(tags::MSND, cno);
        if kid_of(&self.doc, scen, chid, tags::MSND).is_none() && self.doc.contains(msnd) {
            self.doc.adopt_child(scen, msnd, chid)?;
        }
        Ok(())
    }

    /// `SCEN::FWrite`: the scene in new chunks; returns the new `SCEN`.
    fn write_scene(&mut self, s: &SceneDoc) -> Result<ChunkId> {
        let scen = self.add(tags::SCEN, Vec::new())?;
        for e in &s.frame {
            if let SceneEventKind::Sound(snd) = &e.kind {
                for (chid, t) in &snd.sounds {
                    if t.sid == SID_USE_CRF {
                        self.adopt_sound(scen, *chid, t.cno)?;
                    }
                }
            }
        }
        let mut start = Vec::with_capacity(s.start.len());
        let (mut chid_actr, mut chid_tbox) = (0u32, 0u32);
        for e in &s.start {
            let kind =
                match &e.kind {
                    StartKind::Actor(i) => {
                        let a = s.actors.get(*i).ok_or_else(|| {
                            Error::invalid(format!("start event names actor {i}"))
                        })?;
                        let actr = self.add_child(scen, chid_actr, tags::ACTR, Vec::new())?;
                        self.write_actor(a, actr, scen)?;
                        chid_actr += 1;
                        SceneEventKind::AddActor {
                            chid: chid_actr - 1,
                            actor: None,
                        }
                    }
                    StartKind::TextBox(i) => {
                        let t = s.tboxes.get(*i).ok_or_else(|| {
                            Error::invalid(format!("start event names text box {i}"))
                        })?;
                        let tbox = self.add_child(scen, chid_tbox, tags::TBOX, Vec::new())?;
                        self.write_tbox(t, tbox)?;
                        chid_tbox += 1;
                        SceneEventKind::AddTextBox {
                            chid: chid_tbox - 1,
                            text_box: None,
                        }
                    }
                    StartKind::Background(t) => SceneEventKind::Background(*t),
                    StartKind::Camera(c) => SceneEventKind::Camera(*c),
                    StartKind::Unknown { sevt, data } => SceneEventKind::Unknown {
                        sevt: *sevt,
                        data: data.clone(),
                    },
                };
            start.push(SceneEvent {
                frame: e.frame,
                kind,
            });
        }
        let ggfr = encode::scene_events(&s.frame, self.fmt, &Layout::Index)?;
        self.add_child(scen, 0, tags::GGFR, ggfr)?;
        let ggst = encode::scene_events(&start, self.fmt, &Layout::Index)?;
        self.add_child(scen, 1, tags::GGST, ggst)?;
        // MVIE::FAddToCmvi (the scene sorter, the scene browser) needs every scene's
        // THUM: a scene without one gets a blank thumbnail.
        let thumb = match &s.thumbnail {
            Thumb::Kept(id) => self.doc.data(*id)?.into_owned(),
            Thumb::Fresh(b) => b.clone(),
            Thumb::None => blank_thumbnail()?,
        };
        self.add_child(scen, 0, tags::THUM, thumb)?;
        self.adopt_scene_extras(scen, &s.extra_kids)?;
        self.doc.set_name(scen, &s.name)?;
        let scenh = encode::scene_header(s.first_frame, s.last_frame, s.transition, self.fmt);
        self.doc
            .replace_data(scen, ChunkData::Raw(scenh.to_vec()))?;
        Ok(scen)
    }

    /// `ACTR::FWrite` into the new, empty `ACTR` `actr` of the new scene `scen`.
    fn write_actor(&mut self, a: &crate::ActorDoc, actr: ChunkId, scen: ChunkId) -> Result<()> {
        let actor = &a.actor;
        if actor.template.sid == SID_USE_CRF {
            let tmpl = a
                .template_chunk
                .unwrap_or_else(|| ChunkId::new(actor.template.ctg, actor.template.cno));
            if !self.doc.contains(tmpl) {
                return Err(Error::invalid(format!(
                    "3-D text actor {}: embedded template {tmpl} is missing",
                    actor.arid
                )));
            }
            if !self.doc.is_descendant(tmpl, actr) {
                self.doc.adopt_child(actr, tmpl, 0)?;
            }
        }
        let actf = encode::actor_header(actor, self.fmt);
        self.doc.replace_data(actr, ChunkData::Raw(actf.to_vec()))?;
        let path = encode::route(&actor.route, self.fmt)?;
        self.add_child(actr, 0, tags::PATH, path)?;
        let layout = match &a.event_layout {
            Layout::Order(v) if v.len() == actor.events.len() => a.event_layout.clone(),
            _ => Layout::Index,
        };
        let ggae = encode::actor_events(&actor.events, self.fmt, &layout)?;
        self.add_child(actr, 0, tags::GGAE, ggae)?;
        for e in &actor.events {
            if let ActorEventKind::Sound(s) = &e.kind
                && s.tag.sid == SID_USE_CRF
            {
                self.adopt_sound(scen, s.chid, s.tag.cno)?;
            }
        }
        self.adopt_extras(actr, &a.extra_kids)
    }

    /// `TBOX::FWrite` into the new, empty `TBOX` `tbox`.
    fn write_tbox(&mut self, t: &crate::TboxDoc, tbox: ChunkId) -> Result<()> {
        let rt = match &t.record {
            Some(r) => r.encode()?,
            None => RichTextRecord::from_rich_text(&t.text_box.text, self.fmt)?.encode()?,
        };
        // TXRD::FSaveToChunk
        let rtxt = self.add(tags::RTXT, rt.rtxt)?;
        self.add_child(rtxt, 0, TEXT, rt.text)?;
        self.add_child(rtxt, 0, GLMP, rt.glmp)?;
        if let Some(agpa) = rt.agpa {
            self.add_child(rtxt, 0, AGPA, agpa)?;
        }
        self.adopt_extras(rtxt, &t.rtxt_extra_kids)?;
        self.doc.adopt_child(tbox, rtxt, 0)?;
        let tboxh = encode::text_box_header(&t.text_box, self.fmt);
        self.doc
            .replace_data(tbox, ChunkData::Raw(tboxh.to_vec()))?;
        self.adopt_extras(tbox, &t.extra_kids)
    }
}

/// A blank 144 × 81 thumbnail in retail's form (`MBMP::PmbmpNew` of the thumbnail
/// offscreen, index 250 transparent): black, studio index 0.
pub fn blank_thumbnail() -> Result<Vec<u8>> {
    let img = mm_image::IndexedImage::from_pixels(144, 81, vec![0; 144 * 81])?.with_color_key(250);
    Ok(mm_image::Mbmp::from_image(&img, mm_image::mbmp::EncodeOptions::default())?.to_bytes())
}

impl MovieDoc {
    /// The file this document saves as, without changing the document.
    ///
    /// An unchanged document is the file exactly as loaded. Otherwise the dirty scenes are rewritten as retail rewrites
    /// them (see the [module docs](self)), unused embedded materials and templates are
    /// collected, and the file gets retail's layout: data in index order, no free map,
    /// the index's data area in creation order.
    pub fn to_bytes(&self, opts: &SaveOptions) -> Result<Vec<u8>> {
        if !self.is_dirty() && !opts.purge_unused_sounds {
            // The file as loaded, including bytes a re-serialisation would not keep
            // (the free map, padding garbage in the index).
            return Ok(self.snapshot.bytes().to_vec());
        }
        let mut w = Session {
            doc: self.chunks.clone(),
            created: Vec::new(),
            fmt: Format::RETAIL,
        };
        // Sounds imported in this session were written when they were imported
        // (`MSND::FWriteWave`, then `FAdoptChild` under `MVIE`), before any scene.
        for s in &self.imports {
            s.write(&mut w.doc, self.mvie, w.fmt)?;
            w.created.push(s.msnd);
            w.created.extend(s.wave);
        }
        // So were 3-D text templates (`TDT::FWrite` from `MVIE::FInsTdt` and
        // `FChangeActrTdt`), as loners the actors' `ACTR`s adopt.
        for t in &self.text_templates {
            t.write(&mut w.doc, w.fmt)?;
            w.created.extend([t.tmpl, t.tdt]);
        }
        let dirty: Vec<(usize, &SceneDoc)> = self
            .scenes
            .iter()
            .enumerate()
            .filter_map(|(i, s)| match s {
                SceneSlot::Open(d) if d.is_dirty() => Some((i, &**d)),
                _ => None,
            })
            .collect();
        // Chunks of the loaded file that open scenes still use (a copied scene's kept
        // thumbnail, embedded templates, unknown children) must outlive the deletion of
        // the scene they came from: hold them as loners until every scene is written.
        let pins = self.pin_used_chunks(&mut w)?;
        self.relink_scenes(&mut w)?;
        if dirty.is_empty() {
            self.autosave(&mut w, None, true)?;
        }
        for (n, (i, s)) in dirty.iter().enumerate() {
            self.autosave(&mut w, Some((*i, s)), n + 1 == dirty.len())?;
        }
        for (id, loner) in pins {
            // adopting clears the loner flag; otherwise give the chunk its own back
            if w.doc.get(id).is_some_and(|c| c.loner) {
                w.doc.set_loner(id, loner)?;
                if !loner && w.doc.parent_count(id) == 0 {
                    w.doc.delete(id)?;
                }
            }
        }
        self.collect_garbage(&mut w)?;
        self.purge_sounds(&mut w, opts.purge_unused_sounds)?;
        let order = self.index_data_order(&w);
        w.doc.set_compact_layout(&order);
        // CFL::FSave(kctgSoc, ...) on Windows (kboCur).
        w.doc
            .set_creator(ChunkTag::new(b"SOC "))
            .set_byte_order(mm_core::ByteOrder::Little);
        w.doc.to_bytes()
    }

    /// Save: [`MovieDoc::to_bytes`], then continue from the saved file (every scene is
    /// stored again, the history of chunk creation is that of the new file).
    pub fn save(&mut self, opts: &SaveOptions) -> Result<Vec<u8>> {
        let bytes = self.to_bytes(opts)?;
        *self = MovieDoc::open(bytes.clone())?;
        Ok(bytes)
    }

    /// Give the loaded `SCEN`s the chids of their scenes' new positions after scenes were
    /// inserted, removed or moved (`MVIE::_MoveChids`, `ChangeChid` in `FSetCmvi`), and
    /// delete removed scenes (`FRemScenCore`'s `DeleteChild`), as retail does at the time
    /// of the edit, before any scene is written.
    fn relink_scenes(&self, w: &mut Session) -> Result<()> {
        let want: Vec<Option<ChunkId>> = self
            .scenes
            .iter()
            .map(|s| match s {
                SceneSlot::Stored(id) => Some(*id),
                SceneSlot::Open(d) => d.origin,
            })
            .collect();
        let unchanged = want.len() == self.loaded_scenes.len()
            && want
                .iter()
                .zip(&self.loaded_scenes)
                .all(|(a, b)| *a == Some(*b));
        if unchanged {
            return Ok(());
        }
        let mvie = self.mvie;
        for (chid, id) in self.loaded_scenes.iter().enumerate() {
            w.doc.remove_kid(mvie, *id, chid as u32);
        }
        for (chid, id) in want.iter().enumerate() {
            if let Some(id) = id {
                w.doc.adopt_child(mvie, *id, chid as u32)?;
            }
        }
        for id in &self.loaded_scenes {
            if !want.contains(&Some(*id)) && w.doc.contains(*id) && w.doc.parent_count(*id) == 0 {
                w.doc.delete(*id)?;
            }
        }
        Ok(())
    }

    /// Make the chunks open scenes use from outside their own `SCEN` loners for the time
    /// of the save; returns them with their own loner flags. (A scene's own chunks are
    /// taken over by its new `SCEN` before the old one is deleted, as in retail, so they
    /// need no protection, and their numbers are freed as retail frees them.)
    fn pin_used_chunks(&self, w: &mut Session) -> Result<Vec<(ChunkId, bool)>> {
        let mut out: Vec<(ChunkId, bool)> = Vec::new();
        for (origin, id) in self.open_scene_chunks() {
            if out.iter().any(|(p, _)| *p == id)
                || origin.is_some_and(|o| w.doc.is_descendant(id, o))
            {
                continue;
            }
            if let Some(c) = w.doc.get(id) {
                out.push((id, c.loner));
                w.doc.set_loner(id, true)?;
            }
        }
        Ok(out)
    }

    /// Chunks of the loaded file that open scenes keep using when written (kept
    /// thumbnails, embedded templates and unknown children), with the `SCEN` each scene
    /// was decoded from.
    fn open_scene_chunks(&self) -> Vec<(Option<ChunkId>, ChunkId)> {
        let mut out = Vec::new();
        for s in &self.scenes {
            let SceneSlot::Open(d) = s else { continue };
            let mut ids = Vec::new();
            if let Thumb::Kept(id) = d.thumbnail {
                ids.push(id);
            }
            ids.extend(d.extra_kids.iter().map(|k| k.id));
            for a in &d.actors {
                ids.extend(a.template_chunk);
                ids.extend(a.extra_kids.iter().map(|k| k.id));
            }
            for t in &d.tboxes {
                ids.extend(t.extra_kids.iter().map(|k| k.id));
                ids.extend(t.rtxt_extra_kids.iter().map(|k| k.id));
            }
            out.extend(ids.into_iter().map(|id| (d.origin, id)));
        }
        out
    }

    /// One `MVIE::FAutoSave`, with the scene `scene` open.
    fn autosave(
        &self,
        w: &mut Session,
        scene: Option<(usize, &SceneDoc)>,
        clean: bool,
    ) -> Result<()> {
        let mvie = self.mvie;
        let mut old_scene = None;
        if let Some((i, s)) = scene {
            let new = w.write_scene(s)?;
            old_scene = kid_of(&w.doc, mvie, i as u32, tags::SCEN).map(|id| (id, i as u32));
            w.doc.adopt_child(mvie, new, i as u32)?;
        }
        let roll_call: Vec<_> = self
            .roll_call
            .iter()
            .filter(|e| !clean || e.ref_count != 0)
            .cloned()
            .collect();
        let old_roll_call = kid_of(&w.doc, mvie, 0, tags::GST);
        w.add_child(mvie, 0, tags::GST, encode::roll_call(&roll_call, w.fmt)?)?;
        let old_sources = kid_of(&w.doc, mvie, 1, tags::GST);
        w.add_child(mvie, 1, tags::GST, encode::sources(&self.sources, w.fmt)?)?;
        w.doc.set_name(mvie, &self.title)?;
        if let Some((id, chid)) = old_scene {
            w.doc.delete_child(mvie, id, chid)?;
        }
        if let Some(id) = old_roll_call {
            w.doc.delete_child(mvie, id, 0)?;
        }
        if let Some(id) = old_sources {
            w.doc.delete_child(mvie, id, 1)?;
        }
        Ok(())
    }

    /// `MVIE::_FDoMtrlTmplGC`: `CFL::Delete` every `MTRL` and `TMPL` no `sid` 0 tag of a
    /// scene names. That removes the unreferenced ones without parents and clears the
    /// loner flag of the others.
    fn collect_garbage(&self, w: &mut Session) -> Result<()> {
        let candidates: Vec<ChunkId> = [tags::MTRL, tags::TMPL]
            .into_iter()
            .flat_map(|t| {
                w.doc
                    .chunks_with_tag(t)
                    .map(|(id, _)| id)
                    .collect::<Vec<_>>()
            })
            .collect();
        // Deleting a chunk that has parents and is not a loner changes nothing.
        let matters = |doc: &ChunkyDoc, id: ChunkId| {
            doc.parent_count(id) == 0 || doc.get(id).is_some_and(|c| c.loner)
        };
        if !candidates.iter().any(|id| matters(&w.doc, *id)) {
            return Ok(());
        }
        let used = self.used_tags()?;
        for id in candidates {
            let tag = Tag::new(SID_USE_CRF, id.tag, id.number);
            if !used.contains(&(tag.ctg, tag.cno)) && w.doc.contains(id) {
                w.doc.delete(id)?;
            }
        }
        Ok(())
    }

    /// The `(ctg, cno)` of every `sid` 0 tag the scenes use (`SCEN::FAddTagsToTagl`).
    fn used_tags(&self) -> Result<BTreeSet<(ChunkTag, ChunkNumber)>> {
        let mut out = BTreeSet::new();
        let mut put = |t: &Tag| {
            if t.sid == SID_USE_CRF {
                out.insert((t.ctg, t.cno));
            }
        };
        for (i, slot) in self.scenes.iter().enumerate() {
            let decoded;
            let (frame, start_tags, actors): (&[SceneEvent], Vec<Tag>, Vec<&mm_movie::ActorFile>) =
                match slot {
                    SceneSlot::Open(d) => (
                        &d.frame,
                        d.background().into_iter().collect(),
                        d.actors.iter().map(|a| &a.actor).collect(),
                    ),
                    SceneSlot::Stored(id) => {
                        decoded = SceneFile::parse(&self.snapshot, i as u32, id.number)?.0;
                        (
                            &decoded.frame_events,
                            decoded.background().into_iter().collect(),
                            decoded.actors.iter().collect(),
                        )
                    }
                };
            start_tags.iter().for_each(&mut put);
            for e in frame {
                if let SceneEventKind::Sound(s) = &e.kind {
                    s.sounds.iter().for_each(|(_, t)| put(t));
                }
            }
            for a in actors {
                put(&a.template);
                for e in &a.events {
                    match &e.kind {
                        ActorEventKind::Costume { tag, .. } => put(tag),
                        ActorEventKind::Sound(s) => put(&s.tag),
                        _ => {}
                    }
                }
            }
        }
        Ok(out)
    }

    /// `MVIE::_DoSndGarbageCollection` (MOVIE.CPP) when the document closes: user sounds no scene
    /// uses (only the movie is their parent) go if they have no data (a deleted sound),
    /// which retail always does, and all of them with `all` (the user said yes to
    /// `FQueryPurgeSounds`); last chid first.
    fn purge_sounds(&self, w: &mut Session, all: bool) -> Result<()> {
        let kids: Vec<Kid> = w
            .doc
            .get(self.mvie)
            .map(|c| c.kids.clone())
            .unwrap_or_default();
        for k in kids.iter().rev() {
            if k.id.tag != tags::MSND || w.doc.parent_count(k.id) > 1 {
                continue;
            }
            let has_data = w.doc.get(k.id).is_some_and(|c| !c.kids.is_empty());
            if all || !has_data {
                w.doc.delete_child(self.mvie, k.id, k.chid)?;
            }
        }
        Ok(())
    }

    /// The order of the index's data area: the loaded chunks as in the loaded file, then
    /// the chunks created by this save, in creation order.
    fn index_data_order(&self, w: &Session) -> Vec<ChunkId> {
        let mut loaded: HashMap<ChunkId, usize> = HashMap::new();
        for (i, c) in self.snapshot.chunks().iter().enumerate() {
            loaded
                .entry(c.id)
                .or_insert(self.snapshot.index_entry_offset(i).unwrap_or(usize::MAX));
        }
        let mut last_created: HashMap<ChunkId, usize> = HashMap::new();
        for (i, id) in w.created.iter().enumerate() {
            last_created.insert(*id, i);
        }
        let mut keyed: Vec<((u8, usize), ChunkId)> = w
            .doc
            .ids()
            .map(|id| match last_created.get(&id) {
                Some(&i) => ((1, i), id),
                None => ((0, loaded.get(&id).copied().unwrap_or(usize::MAX)), id),
            })
            .collect();
        keyed.sort();
        keyed.into_iter().map(|(_, id)| id).collect()
    }
}
