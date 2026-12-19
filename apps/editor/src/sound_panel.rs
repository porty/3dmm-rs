//! The sound panel (milestone M7c): the library's sounds by class with their names
//! (retail's sound browsers, `BRWM`), the movie's own (imported) sounds, adding the chosen
//! one to the scene or to the selected actor (the Sounder, Looper and Matcher tools, Ctrl
//! to queue), importing a WAVE, MP3 or MIDI file (`MVIE::FCopySndFileToMvie`), and the listener
//! (`ESLL`): the sounds at this frame with their volume, and deleting them. Every change is
//! a `SoundCommand` (`mm_edit::sound`).
//!
//! Choosing a sound plays it (a preview, `sound_preview`), as does the button each sound
//! has here and in the listener; that changes nothing but the panel's own state.

use std::collections::{HashSet, VecDeque};
use std::sync::Arc;

use mm_audio::unplayable::{self, Reason, Unplayable};
use mm_core::Tag;
use mm_edit::{SoundCommand, SoundHere, SoundOp, SoundTarget};
use mm_gui::files::{FileRequest, OpenedResult, open_file_button};
use mm_gui::rune::text;
use mm_gui::rune::{TextEdit, text_input};
use mm_gui::widgets::{
    ListRow, RowAct, button, caption, heading, label, list_rows, small_icon_button, toggle_button,
    wide_button,
};
use mm_gui::{Color, El, Theme, col, el, icons, row};
use mm_movie::file::SoundType;

use crate::audio::PreviewEvent;
use crate::library::LibTab;
use crate::sound_preview::length_text;
use crate::{Clip, Studio};

/// Which sounds the browser lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SoundTab {
    /// The library's sounds of a class.
    Class(SoundType),
    /// The movie's own sounds (imported).
    Movie,
}

/// One step of the listener's volume (an eighth of full).
pub const VOLUME_STEP: i32 = mm_edit::sound::VOLUME_FULL / 8;

pub fn class_name(t: SoundType) -> &'static str {
    match t {
        SoundType::Effect => "effect",
        SoundType::Speech => "speech",
        SoundType::Music => "music",
        _ => "sound",
    }
}

/// Where a preview was started: only the button there is its stop button, and it stops when
/// its row there goes (another tab, filtered away, deleted, undone, another frame). The row
/// may still be scrolled out of view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviewFrom {
    /// The library's list of sounds.
    List,
    /// The sound of `target` and type `sty` at frame `frame` of scene `scene`, in the
    /// library or the inspector.
    Here {
        inspector: bool,
        target: SoundTarget,
        sty: SoundType,
        scene: usize,
        frame: i32,
    },
}

/// How long (seconds) the selection must rest after a held arrow key moved it before its
/// sound plays (more than the pause between two repeats).
const SETTLE_S: f64 = 0.2;

/// The data of a sound of the movie's own.
type OwnData = Arc<[u8]>;

/// The preview that plays or waits, as the panel started it.
pub struct Previewing {
    from: PreviewFrom,
    tags: Vec<Tag>,
    /// By its button, not by selecting its row: then it is always said why it isn't heard.
    asked: bool,
    /// The movie's own sounds among them, as they were: an undo and another import can
    /// put a different sound at the same number.
    own: Vec<(Tag, OwnData)>,
    /// The document generation `own` was last compared at.
    generation: u64,
}

/// Whether a sound at this frame is actor `only`'s (any is, without one).
fn is_of(h: &SoundHere, only: Option<i32>) -> bool {
    match (only, h.target) {
        (None, _) => true,
        (Some(a), SoundTarget::Actor { arid, .. }) => a == arid,
        (Some(_), SoundTarget::Scene) => false,
    }
}

/// A sound's length at the right of its name: smaller, in `ink`; a dash if unknown.
fn length_el(theme: &Theme, length: Option<String>, ink: Color) -> El {
    text(length.unwrap_or_else(|| "–".into()))
        .font(mm_gui::rune::TextStyle {
            size: 11.0,
            ..theme.label
        })
        .color(ink)
        .max_lines(1)
}

/// The panel's settings.
pub struct SoundUi {
    pub tab: SoundTab,
    /// The chosen sound.
    pub pick: Option<Tag>,
    pub filter: TextEdit,
    /// The Looper (scene sounds).
    pub looping: bool,
    /// Ctrl: after the sound of its type at this frame.
    pub queue: bool,
    /// The Matcher: an actor sound plays with the action's cels.
    pub motion_match: bool,
    /// On the selected actor rather than the scene.
    pub on_actor: bool,
    /// The listener's list: `(generation, scene, frame)` it was made for. Its sounds are
    /// the movie's, as the library names them ([`Studio::library_tag`]).
    pub here: Option<((u64, usize, i32), Vec<SoundHere>)>,
    /// The copy of the document the list is made from (listing opens scenes), by
    /// generation: made once per change, not once per frame while playing.
    pub here_doc: Option<(u64, mm_edit::MovieDoc)>,
    /// The sound playing on its own.
    pub preview: Option<Previewing>,
    /// Why the last preview wasn't heard, as put in the status line.
    preview_note: Option<String>,
    /// Why sounds weren't heard, as far as it was said: once each while only selecting.
    told: Vec<String>,
    /// The sound a held arrow key is at, and when it plays if it stays there (`None`:
    /// from the next tick on).
    settle: Option<(Tag, Option<f64>)>,
    /// Sound files to import once the status line has said so ([`SLOW_IMPORT_BYTES`]).
    imports: VecDeque<WaitingImport>,
}

/// The warning that the movie has sounds that can't be played.
#[derive(Default)]
pub(crate) struct SoundWarning {
    /// What it says, and the list if that doesn't name them all; while it shows.
    pub text: Option<(String, Vec<String>)>,
    /// Whether the list shows.
    pub open: bool,
    sounds: Vec<Unplayable>,
    /// Those of the movie's waves that are more than are held in memory, and the sounds the
    /// scenes used, at what generation, when that was worked out.
    left_out: Vec<Unplayable>,
    used: (Option<u64>, Vec<mm_movie::load::SoundKey>),
    /// The sounds it was dismissed with: it comes back only for others (pasted from another
    /// movie), not with an undo or a save.
    dismissed: HashSet<Unplayable>,
    /// The document's generation, and its sounds, it was made for.
    seen: Option<u64>,
    of: Vec<(mm_chunky::ChunkId, Option<mm_chunky::ChunkId>, String)>,
}

impl SoundWarning {
    pub fn dismiss(&mut self) {
        let all = self.sounds.iter().chain(&self.left_out);
        self.dismissed.extend(all.cloned());
        self.text = None;
    }

    /// Whether it says something it wasn't dismissed with. Which waves are too many changes
    /// with the order the scenes play them in: that there are some is told once.
    fn has_news(&self) -> bool {
        let long = |s: &Unplayable| s.reason == Reason::TooLong;
        let told = self.dismissed.iter().any(long);
        (self.sounds.iter().chain(&self.left_out))
            .any(|s| !self.dismissed.contains(s) && !(told && long(s)))
    }

    /// Look at the waves' lengths in the playable `movie` of `generation`, if its scenes use
    /// other sounds than when they were last looked at. Whether that was done.
    fn measure(&mut self, generation: u64, movie: &Arc<mm_movie::Movie>) -> bool {
        if self.used.0 == Some(generation) {
            return false;
        }
        let first = self.used.0.replace(generation).is_none();
        if !first && movie.sounds().map(|(k, _)| k).eq(&self.used.1) {
            return false;
        }
        self.used.1 = movie.sounds().map(|(k, _)| *k).collect();
        self.left_out = unplayable::left_out(movie, mm_audio::timeline::MAX_MOVIE_SAMPLES)
            .into_iter()
            .map(|(_, u)| u)
            .collect();
        true
    }
}

/// What a sound file was chosen for, when it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SoundFor {
    /// `Project::id`.
    pub project: u64,
    /// Speech or an effect.
    sty: SoundType,
}

/// A sound file waiting to be imported.
struct WaitingImport {
    sty: SoundType,
    name: String,
    bytes: Vec<u8>,
    /// Dropped on the window, rather than chosen in the panel.
    dropped: bool,
    /// The frames it has waited.
    frames: u32,
}

/// A file at least this large is imported a moment after the status line says so: a song of
/// 10 minutes takes over a second, in a browser without a frame drawn meanwhile.
const SLOW_IMPORT_BYTES: usize = 256 << 10;

impl Default for SoundUi {
    fn default() -> Self {
        SoundUi {
            tab: SoundTab::Class(SoundType::Effect),
            pick: None,
            filter: TextEdit::default(),
            looping: false,
            queue: false,
            motion_match: false,
            on_actor: false,
            here: None,
            here_doc: None,
            preview: None,
            preview_note: None,
            told: Vec::new(),
            settle: None,
            imports: VecDeque::new(),
        }
    }
}

impl SoundUi {
    /// Forget the files waiting to be imported.
    pub fn drop_imports(&mut self) {
        self.imports.clear();
    }
}

impl Studio {
    /// The name of a sound (library or the movie's).
    pub(crate) fn sound_name(&self, tag: &Tag) -> String {
        if tag.sid == mm_core::SID_USE_CRF {
            return self
                .project
                .doc()
                .user_sound(tag.cno)
                .map_or_else(|| format!("sound {}", tag.cno), |s| s.info.name.clone());
        }
        self.catalog
            .sound_name(tag)
            .map_or_else(|| format!("sound {}", tag.cno), str::to_string)
    }

    /// The sounds listed under the current tab and filter: `(tag, name)`.
    pub(crate) fn sound_list(&self) -> Vec<(Tag, String)> {
        self.listed_sounds()
            .map(|(tag, name)| (tag, name.to_string()))
            .collect()
    }

    fn lists_sound(&self, tag: &Tag) -> bool {
        self.listed_sounds().any(|(t, _)| t == *tag)
    }

    fn listed_sounds(&self) -> Box<dyn Iterator<Item = (Tag, &str)> + '_> {
        let f = self.sound.filter.text.trim().to_lowercase();
        let keep = move |n: &str| f.is_empty() || n.to_lowercase().contains(&f);
        match self.sound.tab {
            SoundTab::Class(c) => Box::new(
                self.catalog
                    .sounds_of(c)
                    .map(|s| (s.tag, s.name.as_str()))
                    .filter(move |s| keep(s.1)),
            ),
            SoundTab::Movie => Box::new(
                self.project
                    .doc()
                    .sounds()
                    .iter()
                    .filter(|s| !s.info.invalid)
                    .map(|s| {
                        let tag = Tag {
                            sid: mm_core::SID_USE_CRF,
                            ctg: mm_core::ChunkTag::new(b"MSND"),
                            cno: s.id.number,
                        };
                        (tag, s.info.name.as_str())
                    })
                    .filter(move |s| keep(s.1)),
            ),
        }
    }

    /// A sound's length in milliseconds, if it is known. A library sound's is kept in the
    /// catalog, the movie's own are in the document itself.
    pub(crate) fn sound_ms(&self, tag: &Tag) -> Option<f64> {
        if tag.sid == mm_core::SID_USE_CRF {
            let s = self.project.doc().user_sound(tag.cno)?;
            return s.info.duration_ms.filter(|_| !s.info.invalid);
        }
        self.catalog.sound_ms(self.lib.as_deref()?, tag, self.clock)
    }

    /// How the length of sounds played one after another reads, if it is known.
    fn length_of(&self, tags: &[Tag]) -> Option<String> {
        let ms: Option<f64> = tags.iter().map(|t| self.sound_ms(t)).sum();
        length_text(ms?)
    }

    // ---- previews ----

    /// A sound decoded, and its data if it is the movie's own.
    pub(crate) fn sound_clip(&self, tag: &Tag) -> Result<(Clip, Option<OwnData>), String> {
        const NO_DATA: &str = "it is silent (a deleted sound)";
        let decode = |kind, data: &[u8]| Clip::decode(kind, data).map_err(|e| e.to_string());
        if tag.sid == mm_core::SID_USE_CRF {
            let doc = self.project.doc();
            let kind = doc.user_sound(tag.cno).and_then(|s| s.info.kind);
            let (_, data) = doc
                .user_sound_data(tag.cno)
                .map_err(|e| e.to_string())?
                .ok_or(NO_DATA)?;
            return Ok((decode(kind, &data)?, Some(data)));
        }
        let lib = self.lib.as_deref().ok_or("the content is not loaded")?;
        let clip = crate::browse::library_sound(lib, tag, |info, data| {
            decode(info.kind, data.ok_or(NO_DATA)?)
        })??;
        Ok((clip, None))
    }

    /// A row of the list was chosen (clicked, or reached with the arrow keys): it plays
    /// from its start, also when it was the chosen one.
    pub(crate) fn choose_sound(&mut self, tag: Tag) {
        self.sound.pick = Some(tag);
        self.play_sounds(vec![tag], PreviewFrom::List, false);
    }

    /// A held arrow key passes a row: it is chosen, and plays once the key lets it be
    /// ([`preview_tick`](Self::preview_tick)), so the sounds passed aren't even decoded.
    fn pass_sound(&mut self, tag: Tag) {
        self.stop_sound_preview();
        self.sound.pick = Some(tag);
        self.sound.settle = Some((tag, None));
    }

    /// What was done to the row of `tag` in the list; whether it was taken.
    fn sound_row(&mut self, tag: Tag, act: RowAct) -> bool {
        match act {
            RowAct::Press | RowAct::Step { repeat: false } => self.choose_sound(tag),
            RowAct::Step { repeat: true } => self.pass_sound(tag),
            RowAct::Enter { repeat: false } => self.press_play(vec![tag], PreviewFrom::List),
            // (The clicks played it.)
            RowAct::Double | RowAct::Enter { repeat: true } => {}
        }
        true
    }

    /// Whether these sounds play (or wait to), started there.
    pub(crate) fn plays_here(&self, tags: &[Tag], from: PreviewFrom) -> bool {
        self.audio.is_preview(tags) && self.sound.preview.as_ref().is_some_and(|p| p.from == from)
    }

    /// A sound's play button: stop it if it plays (or waits to), else play it. In the list
    /// it is then the chosen sound too, so Add adds what was heard.
    pub(crate) fn press_play(&mut self, tags: Vec<Tag>, from: PreviewFrom) {
        if self.plays_here(&tags, from) {
            self.stop_sound_preview();
            return;
        }
        if let (PreviewFrom::List, [tag]) = (from, &tags[..]) {
            self.sound.pick = Some(*tag);
        }
        self.play_sounds(tags, from, true);
    }

    /// Play sounds once, one after another, at full volume, on their own: the movie
    /// pauses, and what played before stops.
    fn play_sounds(&mut self, tags: Vec<Tag>, from: PreviewFrom, asked: bool) {
        self.stop_sound_preview();
        if let Some(why) = self.audio.unavailable() {
            return self.not_played(&tags, &why, asked);
        }
        let (mut clips, mut own) = (Vec::new(), Vec::new());
        for tag in &tags {
            match self.sound_clip(tag) {
                Ok((clip, data)) => {
                    clips.push(clip);
                    own.extend(data.map(|d| (*tag, d)));
                }
                Err(e) => return self.not_played(&tags, &e, asked),
            }
        }
        self.playing = false;
        // What was said of an earlier one no longer holds.
        if let Some(note) = self.sound.preview_note.take()
            && self.status == note
        {
            self.status.clear();
        }
        self.sound.preview = Some(Previewing {
            from,
            tags: tags.clone(),
            asked,
            own,
            generation: self.project.generation,
        });
        self.audio.preview(tags, clips);
    }

    /// Say why sounds aren't heard; a reason said before only if they were `asked` for by
    /// their button, as going through the list would else repeat it at every row.
    fn not_played(&mut self, tags: &[Tag], why: &str, asked: bool) {
        let told = self.sound.told.iter().any(|t| t == why);
        if told && !asked {
            return;
        }
        if !told {
            self.sound.told.push(why.to_string());
        }
        let names: Vec<String> = tags.iter().map(|t| self.sound_name(t)).collect();
        self.status = format!("“{}” is not played: {why}", names.join(" → "));
        self.sound.preview_note = Some(self.status.clone());
    }

    pub(crate) fn stop_sound_preview(&mut self) {
        self.sound.preview = None;
        self.sound.settle = None;
        self.audio.stop_preview();
    }

    /// When to come back for the preview, or for one that waits for a held key.
    pub(crate) fn preview_wake(&self, now: f64) -> Option<f64> {
        let settles = self.sound.settle.map(|(_, at)| at.unwrap_or(now));
        settles.or_else(|| self.audio.preview_wake(now))
    }

    /// Play the sound a held arrow key was let go at; returns whether it did.
    fn settle_tick(&mut self, now: f64) -> bool {
        let Some((tag, at)) = self.sound.settle else {
            return false;
        };
        if self.sound.pick != Some(tag)
            || !self.library_shows(LibTab::Sounds)
            || !self.lists_sound(&tag)
        {
            self.sound.settle = None;
            return false;
        }
        match at {
            None => self.sound.settle = Some((tag, Some(now + SETTLE_S))),
            Some(at) if now >= at => {
                self.play_sounds(vec![tag], PreviewFrom::List, false);
                return true;
            }
            Some(_) => {}
        }
        false
    }

    /// Whether the preview's sounds are still what and where they were.
    fn preview_stands(&mut self) -> bool {
        let Some(p) = &self.sound.preview else {
            return false;
        };
        let doc = self.project.doc();
        if p.generation != self.project.generation
            && !p.own.iter().all(|(tag, data)| {
                doc.user_sound_data(tag.cno)
                    .is_ok_and(|d| d.is_some_and(|d| d.1 == *data))
            })
        {
            return false;
        }
        let shown = match p.from {
            PreviewFrom::List => {
                self.library_shows(LibTab::Sounds) && p.tags.iter().all(|t| self.lists_sound(t))
            }
            PreviewFrom::Here {
                inspector,
                target,
                sty,
                scene,
                frame,
            } => {
                let at = self.cursor();
                let only = if inspector { self.selected } else { None };
                (if inspector {
                    self.inspector_shows_sounds()
                } else {
                    self.library_shows(LibTab::Sounds)
                }) && (at.scene, at.frame) == (Some(scene), frame)
                    && self.sound.here.as_ref().is_some_and(|(_, here)| {
                        here.iter().any(|h| {
                            is_of(h, only)
                                && (h.target, h.sty) == (target, sty)
                                && h.sounds == p.tags
                        })
                    })
            }
        };
        if let Some(p) = self.sound.preview.as_mut() {
            p.generation = self.project.generation;
        }
        shown
    }

    /// Keep the preview going at clock `now`, or stop it when its row went. Returns whether
    /// what is shown changed.
    pub(crate) fn preview_tick(&mut self, now: f64) -> bool {
        let settled = self.settle_tick(now);
        self.playing_tick(now) || settled
    }

    fn playing_tick(&mut self, now: f64) -> bool {
        if !self.audio.previewing() {
            return self.sound.preview.take().is_some();
        }
        if !self.preview_stands() {
            self.stop_sound_preview();
            return true;
        }
        match self.audio.preview_tick(now) {
            None | Some(PreviewEvent::Started) => false,
            Some(PreviewEvent::Ended) => {
                self.sound.preview = None;
                true
            }
            Some(PreviewEvent::Failed(why)) => {
                if let Some(p) = self.sound.preview.take() {
                    self.not_played(&p.tags, &why, p.asked);
                }
                true
            }
        }
    }

    /// A sound's play button (stop, while it plays), its icon in `ink`.
    fn play_button(
        &self,
        key: &str,
        tags: &[Tag],
        name: &str,
        from: PreviewFrom,
        ink: Color,
    ) -> El {
        let (icon, what) = if self.plays_here(tags, from) {
            (&icons::STOP, "Stop")
        } else {
            (&icons::PLAY, "Play")
        };
        let tags = tags.to_vec();
        small_icon_button(
            key,
            icon,
            &format!("{what} “{name}”"),
            ink,
            move |s: &mut Studio| s.press_play(tags.clone(), from),
        )
    }

    /// Run a sound operation at the cursor; returns the tag it added or imported.
    pub(crate) fn sound_op(&mut self, op: SoundOp) -> Option<Tag> {
        self.commit_text();
        let Some(scene) = self.cursor().scene else {
            self.status = "Add a scene first".into();
            return None;
        };
        let frame = self.cursor().frame;
        let label = op.label();
        let mut cmd = SoundCommand::new(self.env.as_ref(), scene, frame, op);
        match self.project.editor.run(&mut cmd) {
            Ok(e) => {
                let tag = cmd.tag;
                self.changed(e);
                self.status = label.to_string();
                tag
            }
            Err(e) => {
                self.status = format!("{label}: {e}");
                None
            }
        }
    }

    /// Where the panel's sound goes.
    pub(crate) fn sound_target(&self) -> SoundTarget {
        match self.selected {
            Some(arid) if self.sound.on_actor => SoundTarget::Actor {
                arid,
                motion_match: self.sound.motion_match,
            },
            _ => SoundTarget::Scene,
        }
    }

    /// Add the chosen sound (the panel's Add button).
    pub(crate) fn add_sound(&mut self) {
        let Some(sound) = self.sound.pick else {
            self.status = "Choose a sound first".into();
            return;
        };
        let target = self.sound_target();
        let scene = target == SoundTarget::Scene;
        self.sound_op(SoundOp::Add {
            target,
            sound,
            looping: self.sound.looping && scene,
            queue: self.sound.queue,
            volume: None,
            sty: None,
        });
    }

    /// What a sound file chosen now is for: this movie; as speech on the speech tab, else as
    /// an effect.
    pub(crate) fn sound_for(&self) -> SoundFor {
        SoundFor {
            project: self.project.id,
            sty: match self.sound.tab {
                SoundTab::Class(SoundType::Speech) => SoundType::Speech,
                _ => SoundType::Effect,
            },
        }
    }

    #[cfg(test)]
    pub(crate) fn import_sound(&mut self, name: &str, bytes: Vec<u8>) -> Option<Tag> {
        self.import_sound_as(name, bytes, self.sound_for().sty)
    }

    /// Import a WAVE or MP3 as `sty`, a MIDI file as music.
    fn import_sound_as(&mut self, name: &str, bytes: Vec<u8>, sty: SoundType) -> Option<Tag> {
        let stem = std::path::Path::new(name)
            .file_stem()
            .map_or_else(|| name.to_string(), |s| s.to_string_lossy().into_owned());
        let tag = self.sound_op(SoundOp::Import {
            name: stem,
            sty,
            file: Arc::from(bytes),
            pcm: false,
        })?;
        self.sound.tab = SoundTab::Movie;
        self.sound.pick = Some(tag);
        Some(tag)
    }

    /// Look again for sounds that can't be played, if the movie's sounds changed. Whether the
    /// warning did.
    pub(crate) fn sound_warning_tick(&mut self) -> bool {
        let w = &mut self.sound_warning;
        let generation = self.project.generation;
        let mut look = false;
        if w.seen != Some(generation) {
            w.seen = Some(generation);
            let doc = self.project.doc();
            let of = || (doc.sounds().iter()).map(|s| (s.id, s.info.data, &s.info.name));
            if !of().eq(w.of.iter().map(|(a, b, c)| (*a, *b, c))) {
                w.of = of().map(|(a, b, c)| (a, b, c.clone())).collect();
                w.sounds = doc.unplayable_sounds();
                look = true;
            }
        }
        // (The playable form of the movie can be made later than its document.)
        if let Some(p) = &self.preview
            && p.generation == generation
        {
            look |= w.measure(generation, &p.movie);
        }
        if !look {
            return false;
        }
        let all: Vec<Unplayable> = w.sounds.iter().chain(&w.left_out).cloned().collect();
        let text = (w.has_news().then(|| unplayable::summary(&all))).flatten();
        let text = text.map(|t| {
            let kept = " Saving keeps these sounds.";
            (t + kept, unplayable::lines(&all))
        });
        let changed = text != w.text;
        w.text = text;
        changed
    }

    /// Import a sound file chosen or dropped: a small one at once, a large one when the
    /// status line has been drawn. One chosen for a movie that isn't open any more (the file
    /// took that long to read) is left out.
    pub(crate) fn import_soon(
        &mut self,
        to: SoundFor,
        name: String,
        bytes: Vec<u8>,
        dropped: bool,
    ) {
        if to.project != self.project.id {
            self.alert(format!(
                "{name} was not imported: another movie was opened before it was read"
            ));
            return;
        }
        let large = bytes.len() >= SLOW_IMPORT_BYTES;
        if large {
            self.status = format!("Importing {name}…");
        }
        self.sound.imports.push_back(WaitingImport {
            sty: to.sty,
            name,
            bytes,
            dropped,
            frames: 0,
        });
        // After the ones before it, if any wait.
        if !large && self.sound.imports.len() == 1 {
            self.import_waiting();
        }
    }

    /// Import the file that has waited longest.
    fn import_waiting(&mut self) {
        let Some(w) = self.sound.imports.pop_front() else {
            return;
        };
        if self.import_sound_as(&w.name, w.bytes, w.sty).is_none() {
            // The status line may go on to something else at once (the save this was for).
            let why = self.status.split_once(": ").map_or("", |s| s.1);
            self.alert(format!("{} was not imported: {why}", w.name));
        } else if w.dropped {
            self.open_library(LibTab::Sounds);
            self.notify(format!("Imported {}", w.name));
        }
    }

    /// Import all that wait, before something else happens to the movie.
    pub(crate) fn finish_imports(&mut self) {
        while !self.sound.imports.is_empty() {
            self.import_waiting();
        }
    }

    /// One waiting file each time, the status line having been drawn. Whether one was.
    pub(crate) fn import_tick(&mut self) -> bool {
        let Some(w) = self.sound.imports.front_mut() else {
            return false;
        };
        if w.frames < 2 {
            w.frames += 1;
            return false;
        }
        self.import_waiting();
        if let Some(w) = self.sound.imports.front() {
            self.status = format!("Importing {}…", w.name);
        }
        true
    }

    pub(crate) fn imports_wait(&self) -> bool {
        !self.sound.imports.is_empty()
    }

    pub(crate) fn on_wave(&mut self, to: SoundFor, r: OpenedResult) {
        match r {
            Ok(Some(f)) => {
                self.import_soon(to, f.name, f.bytes, false);
            }
            Ok(None) => {}
            Err(e) => self.status = format!("Import: {e}"),
        }
    }

    /// The listener's list for the cursor, made again when the document or cursor moved.
    pub(crate) fn refresh_sounds_here(&mut self) -> bool {
        let Some(scene) = self.cursor().scene else {
            let had = self.sound.here.take().is_some();
            return had;
        };
        let key = (self.project.generation, scene, self.cursor().frame);
        if self.sound.here.as_ref().is_some_and(|h| h.0 == key) {
            return false;
        }
        // Listing opens the scene: do it on a copy.
        if self.sound.here_doc.as_ref().is_none_or(|d| d.0 != key.0) {
            self.sound.here_doc = Some((key.0, self.project.doc().clone()));
        }
        let Some((_, doc)) = self.sound.here_doc.as_mut() else {
            return false;
        };
        let mut list = doc
            .sounds_at(self.env.as_ref(), scene, key.2)
            .unwrap_or_default();
        // From here on (their names, lengths and previews) they are library sounds.
        for t in list.iter_mut().flat_map(|h| &mut h.sounds) {
            *t = self.library_tag(*t);
        }
        self.sound.here = Some((key, list));
        true
    }

    pub(crate) fn here_volume(&mut self, h: &SoundHere, d: i32) {
        let volume = (h.volume + d).clamp(0, mm_edit::sound::VOLUME_FULL);
        if volume != h.volume {
            self.sound_op(SoundOp::Volume {
                target: h.target,
                sty: h.sty,
                volume,
            });
        }
    }

    pub(crate) fn here_delete(&mut self, h: &SoundHere) {
        self.sound_op(SoundOp::Remove {
            target: h.target,
            sty: h.sty,
        });
    }

    pub(crate) fn sound_panel(&self, theme: &Theme) -> El {
        let mut c = col().w_full().gap(8.0);
        let tabs = [
            (SoundTab::Class(SoundType::Effect), "Effects"),
            (SoundTab::Class(SoundType::Music), "Music"),
            (SoundTab::Class(SoundType::Speech), "Speech"),
            (SoundTab::Movie, "Movie"),
        ];
        let mut t = row().w_full().flex_wrap().gap(4.0);
        for (i, (tab, name)) in tabs.into_iter().enumerate() {
            t = t.child(toggle_button(
                theme,
                &format!("snd-tab-{i}"),
                name,
                self.sound.tab == tab,
                move |s: &mut Studio| {
                    s.sound.tab = tab;
                    s.sound.pick = None;
                },
            ));
        }
        c = c.child(t).child(
            el().key("snd-filter-box")
                .w_full()
                .h(28.0)
                .px(8.0)
                .radius(6.0)
                .fill(theme.track)
                .center_y()
                .child(
                    text_input(&self.sound.filter, theme.body)
                        .key("snd-filter")
                        .w_full()
                        .label("Filter sounds")
                        .single_line()
                        .placeholder("Filter by name", theme.text_dim)
                        .color(theme.text)
                        .on_edit(|s: &mut Studio| &mut s.sound.filter),
                ),
        );
        let items = self.sound_list();
        let tags: Vec<Tag> = items.iter().map(|i| i.0).collect();
        let n = items.len();
        let picked = self
            .sound
            .pick
            .and_then(|p| tags.iter().position(|t| *t == p));
        let th = *theme;
        c = c.child(col().w_full().h(26.0 * 9.0 + 4.0).child(list_rows(
            theme,
            "sounds",
            n,
            picked,
            false,
            move |s: &Studio, i, picked| {
                let Some((tag, name)) = items.get(i) else {
                    return ListRow::default();
                };
                let (ink, dim) = if picked {
                    (th.on_accent, th.on_accent.alpha(0.88))
                } else {
                    (th.text_dim, th.text_dim)
                };
                let length = s.length_of(&[*tag]);
                let play = s
                    .play_button(
                        &format!("snd-play-{i}"),
                        &[*tag],
                        name,
                        PreviewFrom::List,
                        ink,
                    )
                    // Enter on the row does it: no Tab stop at every row.
                    .tab_index(-1);
                ListRow {
                    label: name.clone(),
                    below: None,
                    name: Some(match &length {
                        Some(l) => format!("{name}, {l}"),
                        None => name.clone(),
                    }),
                    leading: Some(play),
                    trailing: Some(length_el(&th, length, dim)),
                }
            },
            move |s: &mut Studio, i, act| tags.get(i).is_some_and(|t| s.sound_row(*t, act)),
        )));
        if n == 0 {
            c = c.child(
                caption(
                    theme,
                    if self.sound.tab == SoundTab::Movie {
                        "No sounds in the movie: Import… adds one (WAV, MP3 or MIDI)."
                    } else {
                        "No sounds (load the content library)."
                    },
                )
                .wrap(),
            );
        }
        // (The button's dialog keeps what it was when the button was pressed.)
        let to = self.sound_for();
        c = c.child(open_file_button(
            theme,
            "snd-import",
            "Import…",
            FileRequest::new("Import a sound")
                .filter("Sounds (WAVE, MP3, MIDI)", &crate::SOUND_EXTENSIONS),
            move |s: &mut Studio, r| s.on_wave(to, r),
        ));
        // Where it goes and how.
        let actor = self.selected.map(|a| self.actor_name(a));
        let on_actor = self.sound.on_actor && actor.is_some();
        c = c.child(heading(theme, "Add at this frame to"));
        let mut to = row().gap(4.0).child(toggle_button(
            theme,
            "snd-to-scene",
            "Scene",
            !on_actor,
            |s: &mut Studio| s.sound.on_actor = false,
        ));
        if let Some(name) = &actor {
            to = to.child(toggle_button(
                theme,
                "snd-to-actor",
                name,
                on_actor,
                |s: &mut Studio| s.sound.on_actor = true,
            ));
        }
        let mut opts = row().gap(4.0).child(toggle_button(
            theme,
            "snd-queue",
            "Queue",
            self.sound.queue,
            |s: &mut Studio| s.sound.queue = !s.sound.queue,
        ));
        opts = if on_actor {
            opts.child(toggle_button(
                theme,
                "snd-match",
                "Match motion",
                self.sound.motion_match,
                |s: &mut Studio| s.sound.motion_match = !s.sound.motion_match,
            ))
        } else {
            opts.child(toggle_button(
                theme,
                "snd-loop",
                "Loop",
                self.sound.looping,
                |s: &mut Studio| s.sound.looping = !s.sound.looping,
            ))
        };
        c = c.child(to).child(opts).child(wide_button(
            theme,
            "snd-add",
            &match self.sound.pick {
                Some(t) => format!("Add “{}”", self.sound_name(&t)),
                None => "Add (choose a sound)".to_string(),
            },
            |s: &mut Studio| s.add_sound(),
        ));
        c
    }

    /// The listener: the sounds at this frame (only actor `only`'s, if given), each with
    /// its volume, Louder, Quieter and Delete (and a menu with them on a right-click).
    /// `inspector`: shown in the inspector (its keys start `insp-`), else in the library.
    pub(crate) fn sounds_here_view(&self, theme: &Theme, only: Option<i32>, inspector: bool) -> El {
        let pre = if inspector { "insp-here" } else { "here" };
        let mut c = col().w_full().gap(6.0);
        // The listener.
        let (at, here) = match &self.sound.here {
            Some(((_, scene, frame), here)) => ((*scene, *frame), &here[..]),
            None => ((0, 0), &[][..]),
        };
        let mine = |h: &SoundHere| is_of(h, only);
        if !here.iter().any(mine) {
            c = c.child(caption(theme, "No sounds at this frame."));
        }
        for (i, h) in here.iter().enumerate() {
            if !mine(h) {
                continue;
            }
            let who = match h.target {
                SoundTarget::Scene => "Scene".to_string(),
                SoundTarget::Actor { arid, .. } => self.actor_name(arid),
            };
            let what: Vec<String> = h.sounds.iter().map(|t| self.sound_name(t)).collect();
            let mut flags = String::new();
            if h.looping {
                flags += " · loop";
            }
            if h.motion_match {
                flags += " · motion";
            }
            let (hd, hu, hx) = (h.clone(), h.clone(), h.clone());
            c = c.child(
                col()
                    .key(format!("{pre}-{i}").as_str())
                    .w_full()
                    .gap(2.0)
                    .padding(6.0)
                    .radius(6.0)
                    .fill(theme.track)
                    .on_secondary_press(move |s: &mut Studio, _, _| s.open_sound_menu(i, inspector))
                    .child(
                        row()
                            .w_full()
                            .gap(6.0)
                            .center_y()
                            .child(self.play_button(
                                &format!("{pre}-{i}-play"),
                                &h.sounds,
                                &what.join(" → "),
                                PreviewFrom::Here {
                                    inspector,
                                    target: h.target,
                                    sty: h.sty,
                                    scene: at.0,
                                    frame: at.1,
                                },
                                theme.text_dim,
                            ))
                            .child(
                                label(theme, what.join(" → "))
                                    .truncate()
                                    .grow(1.0)
                                    .min_w(0.0),
                            )
                            .child(length_el(theme, self.length_of(&h.sounds), theme.text_dim)),
                    )
                    .child(caption(
                        theme,
                        format!(
                            "{who} · {} · {}%{flags}",
                            class_name(h.sty),
                            h.volume * 100 / mm_edit::sound::VOLUME_FULL
                        ),
                    ))
                    .child(
                        row()
                            .gap(4.0)
                            .child(button(
                                theme,
                                &format!("{pre}-{i}-down"),
                                "Vol −",
                                move |s: &mut Studio| s.here_volume(&hd, -VOLUME_STEP),
                            ))
                            .child(button(
                                theme,
                                &format!("{pre}-{i}-up"),
                                "Vol +",
                                move |s: &mut Studio| s.here_volume(&hu, VOLUME_STEP),
                            ))
                            .child(button(
                                theme,
                                &format!("{pre}-{i}-del"),
                                "Delete",
                                move |s: &mut Studio| s.here_delete(&hx),
                            )),
                    ),
            );
        }
        c
    }
}

#[cfg(test)]
mod warning_tests {
    use super::*;

    #[test]
    fn dismissed_for_all_waves_past_the_cap() {
        let u = |name: &str, reason| Unplayable {
            name: name.into(),
            reason,
        };
        let mut w = SoundWarning {
            left_out: vec![u("a", Reason::TooLong)],
            ..Default::default()
        };
        assert!(w.has_news());
        w.dismiss();
        assert!(!w.has_news());
        // Others are too many after an edit.
        w.left_out = vec![u("b", Reason::TooLong), u("c", Reason::TooLong)];
        assert!(!w.has_news());
        // Something else is news.
        w.sounds = vec![u("d", Reason::Damaged)];
        assert!(w.has_news());
    }
}
