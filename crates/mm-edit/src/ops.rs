//! Scene and movie operations (editor milestone M2), ported from the `Core` functions of
//! `SRC/ENGINE/MOVIE.CPP` and `SCENE.CPP`. These change the document directly; undo is
//! added by [`crate::history`].
//!
//! Frame-based operations take the frame the user is at (retail's `_nfrmCur`): retail
//! keeps a scene positioned at a frame and inserts new frame events after the events of
//! that frame (`SCEN::_FAddSev` inserts at `_isevFrmLim`).

use mm_chunky::{ChunkData, ChunkyDoc};
use mm_content::SourceTable;
use mm_core::{ChunkTag, Error, Result, Tag};
use mm_movie::encode::{self, Format};
use mm_movie::file::{
    MovieHeader, NFRM_INVALID, SceneEvent, SceneEventKind, SceneFile, SceneSound, SoundType,
    Transition, Wait, tags,
};

use crate::doc::{MovieDoc, SceneDoc, SceneSlot, StartEvent, StartKind, Thumb};

/// The source-list entry of a new movie (as in every Studio-saved sample).
pub const DEFAULT_SOURCE: (i32, &str) = (2, "3D Movie Maker/3DMovie");

/// What a background brings to a scene (`BKGD`): its tag, name, camera count and
/// default sound. Built from the content with [`BackgroundInfo::from_library`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackgroundInfo {
    pub tag: Tag,
    /// The `BKGD` chunk name, which becomes the scene name (`BKGD::GetName`).
    pub name: String,
    /// Number of camera views (`CAM` children at chids 0, 1, ...).
    pub cameras: usize,
    /// The default sound (`BKGD::GetDefaultSound`), if the background has one that
    /// resolves: `(tag, volume, looping, sty)`.
    pub sound: Option<DefaultSound>,
    /// The title the product it is from is registered under, for the movie's source list
    /// (`None`: the built-in registration of its sid, if any).
    pub title: Option<String>,
}

/// A background's default sound.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DefaultSound {
    pub tag: Tag,
    /// `vlm` (0x10000 = full).
    pub volume: i32,
    pub looping: bool,
    /// The sound's type (`MSND::Sty`).
    pub sty: SoundType,
}

impl BackgroundInfo {
    /// Look a background up in the content (`BKGD` chunk `tag`).
    pub fn from_library(lib: &mm_content::Library, tag: Tag) -> Result<BackgroundInfo> {
        let r = lib
            .resolve(&tag)?
            .ok_or_else(|| Error::not_found(format!("background {tag:?}")))?;
        let bkgd = mm_bkgd::Background::load(&r.file, r.id.number)?;
        let sound = bkgd.sound.and_then(|s| {
            // FCacheTagToHD + MSND::FReadMsnd: a sound that doesn't resolve is skipped.
            let sr = lib.resolve(&s.sound).ok()??;
            let chunk = sr.chunk()?;
            let info = mm_movie::SoundInfo::from_chunk(&sr.file, chunk).ok()?;
            Some(DefaultSound {
                tag: s.sound,
                volume: s.volume,
                looping: s.looping != 0,
                sty: info.sty,
            })
        });
        Ok(BackgroundInfo {
            tag,
            name: bkgd.name,
            cameras: bkgd.cameras.len(),
            sound,
            title: (lib.product(tag.sid))
                .and_then(|p| p.registered_title())
                .map(str::to_string),
        })
    }

    /// Find a background by name (case-insensitive) or chunk number (decimal or `0x`).
    pub fn find(lib: &mm_content::Library, name_or_cno: &str) -> Result<BackgroundInfo> {
        use mm_content::EntryKind;
        let by_name = lib
            .find_by_name(name_or_cno, &[EntryKind::Background])
            .first()
            .map(|e| e.tag);
        let tag = match by_name {
            Some(t) => t,
            None => {
                let cno: mm_core::ChunkNumber = name_or_cno
                    .parse()
                    .map_err(|_| Error::not_found(format!("no background \"{name_or_cno}\"")))?;
                lib.find_by_cno(EntryKind::Background, cno)
                    .ok_or_else(|| Error::not_found(format!("no background {cno}")))?
                    .tag
            }
        };
        Self::from_library(lib, tag)
    }
}

impl SceneDoc {
    /// An empty scene (`SCEN::PscenNew`): frames 1..=1, a dissolve at the end, no events.
    /// It has no background until [`MovieDoc::set_background`].
    pub fn new() -> SceneDoc {
        SceneDoc {
            origin: None,
            name: String::new(),
            first_frame: 1,
            last_frame: 1,
            transition: Transition::Dissolve,
            start: Vec::new(),
            frame: Vec::new(),
            actors: Vec::new(),
            tboxes: Vec::new(),
            thumbnail: Thumb::None,
            extra_kids: Vec::new(),
            dirty: true,
        }
    }

    /// `_isevFrmLim` with the scene at `frame`: the index of the first frame event after
    /// `frame`.
    fn frame_lim(&self, frame: i32) -> usize {
        self.frame.partition_point(|e| e.frame <= frame)
    }

    /// The arids of the scene's actors (`_pglpactr`).
    pub fn arids(&self) -> Vec<i32> {
        self.actors.iter().map(|a| a.actor.arid).collect()
    }

    pub(crate) fn check_frame(&self, frame: i32) -> Result<()> {
        if frame < self.first_frame || frame > self.last_frame {
            return Err(Error::invalid(format!(
                "frame {frame} is outside the scene ({}..={})",
                self.first_frame, self.last_frame
            )));
        }
        Ok(())
    }

    /// `SCEN::FSetBkgdCore` with the scene at `frame`: replace the background (or add it
    /// as the first start event), take its name, drop every frame event, and add its
    /// default sound at `frame`.
    pub fn set_background(&mut self, bkgd: &BackgroundInfo, frame: i32) {
        match self
            .start
            .iter_mut()
            .find(|e| matches!(e.kind, StartKind::Background(_)))
        {
            Some(e) => e.kind = StartKind::Background(bkgd.tag),
            None => self.start.insert(
                0,
                StartEvent {
                    frame: 0,
                    kind: StartKind::Background(bkgd.tag),
                },
            ),
        }
        self.name = bkgd.name.clone();
        // "Remove stale scene events"
        self.frame.clear();
        if let Some(s) = &bkgd.sound {
            // FAddSndCore(fLoop, fQueue = false, vlm, sty, 1, &tag) into an empty list.
            self.frame.push(SceneEvent {
                frame,
                kind: SceneEventKind::Sound(SceneSound {
                    volume: s.volume,
                    sty: s.sty,
                    looping: s.looping,
                    sounds: vec![(0, s.tag)],
                }),
            });
        }
        self.dirty = true;
    }

    /// `SCEN::FChangeCamCore`: switch to camera `icam` at `frame`. A change to the view
    /// already in effect stores nothing (and a change at this frame back to the previous
    /// view is removed); a later change to the same view becomes redundant and is
    /// removed. Returns whether anything changed.
    pub fn change_camera(&mut self, frame: i32, icam: i32) -> Result<bool> {
        self.check_frame(frame)?;
        let lim = self.frame_lim(frame);
        let cam_at = |s: &SceneDoc, i: usize| match s.frame[i].kind {
            SceneEventKind::Camera(c) => Some(c),
            _ => None,
        };
        let mut old = 0;
        let mut changed = false;
        let mut lim_now = lim;
        let mut done = false;
        for isev in (0..lim).rev() {
            let Some(cur) = cam_at(self, isev) else {
                continue;
            };
            if self.frame[isev].frame == frame {
                // the previous camera before this one
                old = (0..isev).rev().find_map(|j| cam_at(self, j)).unwrap_or(0);
                if old == icam {
                    self.frame.remove(isev);
                    lim_now -= 1;
                    changed = true;
                } else if cur != icam {
                    self.frame[isev].kind = SceneEventKind::Camera(icam);
                    changed = true;
                }
                done = true;
            } else {
                old = cur;
            }
            break;
        }
        if !done && old != icam {
            self.frame.insert(
                lim_now,
                SceneEvent {
                    frame,
                    kind: SceneEventKind::Camera(icam),
                },
            );
            lim_now += 1;
            changed = true;
        }
        // LSuccess: a later change to the same camera is now redundant.
        if let Some(j) = (lim_now..self.frame.len()).find(|&j| cam_at(self, j).is_some())
            && cam_at(self, j) == Some(icam)
        {
            self.frame.remove(j);
            changed = true;
        }
        if changed {
            self.dirty = true;
        }
        Ok(changed)
    }

    /// The camera in effect at `frame` (0 before any change).
    pub fn camera_at(&self, frame: i32) -> i32 {
        self.frame[..self.frame_lim(frame)]
            .iter()
            .rev()
            .find_map(|e| match e.kind {
                SceneEventKind::Camera(c) => Some(c),
                _ => None,
            })
            .unwrap_or(0)
    }

    /// `SCEN::FPauseCore`: set the pause at `frame` (replacing one already there), or
    /// remove it with [`Wait::None`]. Returns the previous pause ([`Wait::None`] if
    /// there was none). Retail would store a `witNil` pause when asked to remove one that
    /// doesn't exist; that is a no-op here.
    pub fn set_pause(&mut self, frame: i32, wait: Wait) -> Result<Wait> {
        self.check_frame(frame)?;
        let lim = self.frame_lim(frame);
        for isev in (0..lim).rev() {
            if self.frame[isev].frame != frame {
                break;
            }
            if let SceneEventKind::Pause(old) = self.frame[isev].kind {
                if wait == Wait::None {
                    self.frame.remove(isev);
                } else {
                    self.frame[isev].kind = SceneEventKind::Pause(wait);
                }
                if old != wait {
                    self.dirty = true;
                }
                return Ok(old);
            }
        }
        if wait != Wait::None {
            self.frame.insert(
                lim,
                SceneEvent {
                    frame,
                    kind: SceneEventKind::Pause(wait),
                },
            );
            self.dirty = true;
        }
        Ok(Wait::None)
    }

    /// `SCEN::FGotoFrm` past either end of the scene: going to a frame after the last
    /// one makes it the last frame; going before the first moves the first frame back,
    /// taking the camera change of the old first frame with it (`_MoveBackFirstFrame`).
    /// Fails, changing nothing, if the new range is one the reader would repair
    /// ([`mm_movie::file::valid_frames`]: frame numbers out of range, `klwMax`, or more
    /// than [`mm_movie::file::MAX_SCENE_FRAMES`] frames).
    pub fn extend_to(&mut self, frame: i32) -> Result<()> {
        let range = (frame.min(self.first_frame), frame.max(self.last_frame));
        if frame == NFRM_INVALID || mm_movie::file::valid_frames(range.0, range.1) != Ok(range) {
            return Err(Error::invalid(format!(
                "can't extend scene {}..={} to frame {frame}",
                self.first_frame, self.last_frame
            )));
        }
        if frame > self.last_frame {
            self.last_frame = frame;
            self.dirty = true;
        } else if frame < self.first_frame {
            let first = self.first_frame;
            let mut isev = 0;
            while isev < self.frame.len() && self.frame[isev].frame == first {
                if matches!(self.frame[isev].kind, SceneEventKind::Camera(_)) {
                    let mut e = self.frame.remove(isev);
                    e.frame = frame;
                    self.frame.insert(0, e);
                }
                isev += 1;
            }
            self.first_frame = frame;
            self.dirty = true;
        }
        Ok(())
    }

    /// Actors that a chop at `frame` would change (retail runs `ACTR::DeleteFwdCore` /
    /// `DeleteBackCore` on them, which needs the actor editing port of milestone M3).
    fn actors_crossing(&self, frame: i32, forward: bool) -> Vec<i32> {
        self.actors
            .iter()
            .filter(|a| {
                let first = a.actor.first_frame;
                let last = a.actor.last_frame.unwrap_or(NFRM_INVALID);
                if forward { last > frame } else { first < frame }
            })
            .map(|a| a.actor.arid)
            .collect()
    }

    fn remove_tbox(&mut self, i: usize) {
        self.tboxes.remove(i);
        self.start.retain(|e| e.kind != StartKind::TextBox(i));
        for e in &mut self.start {
            if let StartKind::TextBox(j) = &mut e.kind
                && *j > i
            {
                *j -= 1;
            }
        }
    }

    /// `SCEN::FChopCore` at `frame`: the scene ends there. Text boxes that start later
    /// are removed and those shown at `frame` last to the end; frame events after it are
    /// dropped. Fails if an actor lives past `frame` (actor chopping comes with M3).
    pub fn chop(&mut self, frame: i32) -> Result<()> {
        self.check_frame(frame)?;
        if frame == self.last_frame {
            return Ok(());
        }
        let crossing = self.actors_crossing(frame, true);
        if !crossing.is_empty() {
            return Err(Error::unsupported(format!(
                "chopping actors (arids {crossing:?}) needs actor editing (milestone M3)"
            )));
        }
        let mut i = 0;
        while i < self.tboxes.len() {
            let life = tbox_lifetime(&self.tboxes[i].text_box, self.last_frame);
            if life.is_some_and(|(start, _)| start > frame) {
                self.remove_tbox(i);
                continue;
            }
            if life.is_some_and(|(_, last)| last >= frame) {
                self.tboxes[i].text_box.end_frame = NFRM_INVALID;
            }
            i += 1;
        }
        let lim = self.frame_lim(frame);
        self.frame.truncate(lim);
        self.last_frame = frame;
        self.dirty = true;
        Ok(())
    }

    /// `SCEN::FChopBackCore` at `frame`: the scene starts there. Text boxes that end
    /// before are removed and earlier ones start at `frame`; frame events before it are
    /// dropped except the latest camera change, which moves to `frame`. Fails if an actor
    /// lives before `frame`.
    pub fn chop_back(&mut self, frame: i32) -> Result<()> {
        self.check_frame(frame)?;
        if frame == self.first_frame {
            return Ok(());
        }
        let crossing = self.actors_crossing(frame, false);
        if !crossing.is_empty() {
            return Err(Error::unsupported(format!(
                "chopping actors (arids {crossing:?}) needs actor editing (milestone M3)"
            )));
        }
        let mut i = 0;
        while i < self.tboxes.len() {
            let life = tbox_lifetime(&self.tboxes[i].text_box, self.last_frame);
            if life.is_some_and(|(_, last)| last < frame) {
                self.remove_tbox(i);
                continue;
            }
            let t = &mut self.tboxes[i].text_box;
            if t.first_frame < frame {
                t.first_frame = frame;
            }
            i += 1;
        }
        let mut lim = self.frame_lim(frame);
        let mut copy_cam = true;
        while lim > 0 {
            lim -= 1;
            if matches!(self.frame[lim].kind, SceneEventKind::Camera(_)) && copy_cam {
                copy_cam = false;
                self.frame[lim].frame = frame;
            } else if self.frame[lim].frame != frame {
                self.frame.remove(lim);
            }
        }
        self.first_frame = frame;
        self.dirty = true;
        Ok(())
    }
}

/// `TBOX::FGetLifetime`: the first and last frame a text box is shown, or `None` when its
/// lifetime is invalid (`_nfrmMax < _nfrmFirst`). "To the end" (`klwMax`) lasts to the
/// scene's last frame.
fn tbox_lifetime(t: &mm_movie::file::TextBoxFile, scene_last: i32) -> Option<(i32, i32)> {
    if t.end_frame < t.first_frame {
        return None;
    }
    let last = if t.end_frame == NFRM_INVALID {
        scene_last
    } else {
        t.end_frame.checked_sub(1)?
    };
    Some((t.first_frame, last))
}

impl Default for SceneDoc {
    fn default() -> Self {
        Self::new()
    }
}

impl MovieDoc {
    /// A new, empty movie, as retail's working file is after `MVIE::_FMakeCrfValid`: the
    /// `MVIE` (an `MFP`, the only loner, named `title`), an empty roll call `GST` (chid
    /// 0) and the source list `GST` (chid 1) with [`DEFAULT_SOURCE`]. It is dirty, so
    /// saving rewrites the roll call and source list as retail's first Save does.
    pub fn new(title: &str) -> Result<MovieDoc> {
        let fmt = Format::RETAIL;
        let mut d = ChunkyDoc::new(ChunkTag::new(b"SOC "));
        let mvie = d.add(
            tags::MVIE,
            ChunkData::Raw(encode::movie_header(&MovieHeader::RETAIL).to_vec()),
        )?;
        d.set_loner(mvie, true)?;
        let roll = d.add(tags::GST, ChunkData::Raw(encode::roll_call(&[], fmt)?))?;
        d.adopt_child(mvie, roll, 0)?;
        let src = vec![(DEFAULT_SOURCE.0, DEFAULT_SOURCE.1.to_string())];
        let g = d.add(tags::GST, ChunkData::Raw(encode::sources(&src, fmt)?))?;
        d.adopt_child(mvie, g, 1)?;
        d.set_name(mvie, title)?;
        let order: Vec<_> = d.ids().collect();
        d.set_compact_layout(&order);
        let mut doc = MovieDoc::open(d.to_bytes()?)?;
        doc.dirty = true;
        Ok(doc)
    }

    fn check_insert(&self, at: usize) -> Result<()> {
        if at > self.scenes.len() {
            return Err(Error::invalid(format!(
                "scene position {at} is past the end ({} scenes)",
                self.scenes.len()
            )));
        }
        Ok(())
    }

    /// Open scene `i` for a change and mark it dirty.
    pub fn scene_mut(&mut self, i: usize) -> Result<&mut SceneDoc> {
        let s = self.open_scene(i)?;
        s.dirty = true;
        Ok(s)
    }

    /// The arids of scene `i`'s actors, decoding a stored scene if needed.
    pub fn scene_arids(&self, i: usize) -> Result<Vec<i32>> {
        match self
            .scenes
            .get(i)
            .ok_or_else(|| Error::not_found(format!("scene {i}")))?
        {
            SceneSlot::Open(d) => Ok(d.arids()),
            SceneSlot::Stored(id) => {
                let (s, _) = SceneFile::parse(&self.snapshot, i as u32, id.number)?;
                Ok(s.actors.iter().map(|a| a.arid).collect())
            }
        }
    }

    /// The template of an actor of scene `i`, if it is there, decoding a stored scene if
    /// needed (without opening it).
    pub fn actor_template(&self, i: usize, arid: i32) -> Result<Option<Tag>> {
        let slot = (self.scenes.get(i)).ok_or_else(|| Error::not_found(format!("scene {i}")))?;
        Ok(match slot {
            SceneSlot::Open(d) => d.actor_index(arid).map(|k| d.actors[k].actor.template),
            SceneSlot::Stored(id) => {
                let (s, _) = SceneFile::parse(&self.snapshot, i as u32, id.number)?;
                (s.actors.iter())
                    .find(|a| a.arid == arid)
                    .map(|a| a.template)
            }
        })
    }

    /// Scene `i`'s background, decoding a stored scene if needed (without opening it).
    pub fn scene_background(&self, i: usize) -> Result<Option<Tag>> {
        match self
            .scenes
            .get(i)
            .ok_or_else(|| Error::not_found(format!("scene {i}")))?
        {
            SceneSlot::Open(d) => Ok(d.background()),
            SceneSlot::Stored(id) => {
                let (s, _) = SceneFile::parse(&self.snapshot, i as u32, id.number)?;
                Ok(s.background())
            }
        }
    }

    /// `cactRef` of each arid += `delta` (`FAddToRollCall` / `RemFromRollCall`).
    pub(crate) fn count_refs(&mut self, arids: &[i32], delta: i32) {
        for arid in arids {
            if let Some(e) = self.roll_call.iter_mut().find(|e| e.arid == *arid) {
                e.ref_count = e.ref_count.saturating_add(delta).max(0);
            }
        }
    }

    /// Make sure the source list names product `sid` (design §7): add its
    /// `"Long/Short"` title from the built-in registrations if it is missing.
    pub fn ensure_source(&mut self, sid: i32) {
        self.ensure_source_in(None, sid);
    }

    /// [`ensure_source`](Self::ensure_source), preferring the title `lib`'s product with
    /// that sid was registered under (a content pack's `products.tsv`), as
    /// `TAGM::FMergeGstSource` records the installed product's registry title.
    pub fn ensure_source_in(&mut self, lib: Option<&mm_content::Library>, sid: i32) {
        if sid == mm_core::SID_USE_CRF || self.sources.iter().any(|(s, _)| *s == sid) {
            return;
        }
        if let Some(title) = Self::source_title(lib, sid) {
            self.sources.push((sid, title));
            self.dirty = true;
        }
    }

    /// [`ensure_source`](Self::ensure_source) for a background and its default sound.
    fn ensure_background_source(&mut self, bkgd: &BackgroundInfo) {
        match &bkgd.title {
            Some(t) => self.ensure_source_titled(bkgd.tag.sid, t),
            None => self.ensure_source(bkgd.tag.sid),
        }
        if let Some(snd) = &bkgd.sound {
            self.ensure_source(snd.tag.sid);
        }
    }

    fn source_title(lib: Option<&mm_content::Library>, sid: i32) -> Option<String> {
        lib.and_then(|l| l.product(sid))
            .and_then(|p| p.registered_title().map(str::to_string))
            .or_else(|| SourceTable::builtin().get(sid).map(|s| s.title()))
    }

    /// Fail when content of product `sid` could not be found again by a saved movie: the
    /// movie's source list doesn't name it and the product has no registered title (a
    /// directory without a `products.tsv`, under a sid local to this library). Its tags
    /// would be written with a sid nothing binds.
    pub fn check_source(&self, lib: &mm_content::Library, sid: i32) -> Result<()> {
        if sid == mm_core::SID_USE_CRF
            || self.sources.iter().any(|(s, _)| *s == sid)
            || Self::source_title(Some(lib), sid).is_some()
        {
            return Ok(());
        }
        let what = lib.product(sid).map_or_else(
            || format!("sid {sid}"),
            |p| format!("\"{}\" (sid {sid})", p.name),
        );
        Err(Error::invalid(format!(
            "product {what} has no registration, so a saved movie could not find its content again: give its directory a products.tsv (`sid<TAB>Long name/Short name`; content packs have one)"
        )))
    }

    /// `MVIE::FInsScenCore`: insert a scene at position `at` (later scenes move down) and
    /// count its actors in the roll call (`FAddActrsToRollCall`).
    pub fn insert_scene(&mut self, at: usize, mut scene: SceneDoc) -> Result<()> {
        self.check_insert(at)?;
        scene.dirty = true;
        let arids = scene.arids();
        self.scenes.insert(at, SceneSlot::Open(Box::new(scene)));
        self.count_refs(&arids, 1);
        self.dirty = true;
        Ok(())
    }

    /// `MVIE::FAddScen` + `FNewScenInsCore`: a new scene at `at` with background `bkgd`
    /// (its name and default sound, `SCEN::FSetBkgdCore`).
    pub fn add_scene(&mut self, at: usize, bkgd: &BackgroundInfo) -> Result<()> {
        self.check_insert(at)?;
        let mut s = SceneDoc::new();
        let first = s.first_frame;
        s.set_background(bkgd, first);
        self.ensure_background_source(bkgd);
        self.insert_scene(at, s)
    }

    /// `MVIE::FRemScenCore`: remove scene `at` (later scenes move up) and uncount its
    /// actors in the roll call (`RemActrsFromRollCall`; entries left unused are dropped
    /// when saving). Returns the removed slot.
    pub fn remove_scene(&mut self, at: usize) -> Result<SceneSlot> {
        let arids = self.scene_arids(at)?;
        let slot = self.scenes.remove(at);
        self.count_refs(&arids, -1);
        self.dirty = true;
        Ok(slot)
    }

    /// Copy scene `i` to position `at` (as a new scene with the same contents; its
    /// actors keep their arids and are counted again in the roll call).
    pub fn duplicate_scene(&mut self, i: usize, at: usize) -> Result<()> {
        self.check_insert(at)?;
        let mut copy = self.open_scene(i)?.clone();
        copy.origin = None;
        self.insert_scene(at, copy)
    }

    /// Move scene `from` to position `to` (the scene sorter, `MVIE::FSetCmvi`, which
    /// only changes the `SCEN` chids).
    pub fn move_scene(&mut self, from: usize, to: usize) -> Result<()> {
        let n = self.scenes.len();
        if from >= n || to >= n {
            return Err(Error::invalid(format!(
                "can't move scene {from} to {to} ({n} scenes)"
            )));
        }
        if from != to {
            let s = self.scenes.remove(from);
            self.scenes.insert(to, s);
            self.dirty = true;
        }
        Ok(())
    }

    /// `SCEN::FSetBkgdCore` on scene `i` at `frame`; see [`SceneDoc::set_background`].
    pub fn set_background(&mut self, i: usize, bkgd: &BackgroundInfo, frame: i32) -> Result<()> {
        let s = self.open_scene(i)?;
        s.check_frame(frame)?;
        s.set_background(bkgd, frame);
        self.ensure_background_source(bkgd);
        Ok(())
    }

    /// `SCEN::FChangeCamCore` on scene `i`; see [`SceneDoc::change_camera`].
    pub fn change_camera(&mut self, i: usize, frame: i32, icam: i32) -> Result<bool> {
        if icam < 0 {
            return Err(Error::invalid(format!("camera {icam}")));
        }
        let s = self.open_scene(i)?;
        let changed = s.change_camera(frame, icam)?;
        Ok(changed)
    }

    /// `SCEN::SetTransitionCore`: the transition played when scene `i` ends.
    pub fn set_transition(&mut self, i: usize, t: Transition) -> Result<()> {
        let s = self.open_scene(i)?;
        if s.transition != t {
            s.transition = t;
            s.dirty = true;
        }
        Ok(())
    }

    /// Replace scene `i`'s thumbnail (an open scene; the thumbnail is written when the
    /// scene is). Not an edit: it doesn't make the scene dirty.
    pub fn set_thumbnail(&mut self, i: usize, thumb: Thumb) -> Result<()> {
        self.open_scene(i)?.thumbnail = thumb;
        Ok(())
    }

    /// `SCEN::SetNameCore`.
    pub fn set_scene_name(&mut self, i: usize, name: &str) -> Result<()> {
        let s = self.open_scene(i)?;
        if s.name != name {
            s.name = name.to_string();
            s.dirty = true;
        }
        Ok(())
    }

    /// `SCEN::FPauseCore` on scene `i`; see [`SceneDoc::set_pause`].
    pub fn set_pause(&mut self, i: usize, frame: i32, wait: Wait) -> Result<Wait> {
        self.open_scene(i)?.set_pause(frame, wait)
    }

    /// `SCEN::FGotoFrm` past an end of scene `i`; see [`SceneDoc::extend_to`].
    pub fn extend_scene(&mut self, i: usize, frame: i32) -> Result<()> {
        self.open_scene(i)?.extend_to(frame)
    }

    /// `SCEN::FChopCore` on scene `i`; see [`SceneDoc::chop`].
    pub fn chop(&mut self, i: usize, frame: i32) -> Result<()> {
        self.open_scene(i)?.chop(frame)
    }

    /// `SCEN::FChopBackCore` on scene `i`; see [`SceneDoc::chop_back`].
    pub fn chop_back(&mut self, i: usize, frame: i32) -> Result<()> {
        self.open_scene(i)?.chop_back(frame)
    }
}
