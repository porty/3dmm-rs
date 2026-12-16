//! Commands and multi-level undo (`docs/editor-design.md` §5).
//!
//! Undo follows retail's design: a command keeps **snapshots of the units it changes**
//! and undoing swaps them back in, as `AUND` swaps a copy of the whole actor and `SUNC`
//! a saved scene (`SRC/ENGINE/ACTREDIT.CPP`, `SCENE.CPP`). The units are one scene
//! ([`SceneSlot`]: a stored scene stays a cheap chunk reference), the scene list
//! (insert, remove and move record only the position and the slot, like `MUNS`), and
//! the movie-level parts (title, roll call, sources). Applying the snapshots of an
//! entry returns the snapshots that redo it, so undo and redo are exact: the document
//! saves to the same bytes as before the command and after it.
//!
//! Retail keeps one level (`SetCundbMax(1)`, `MOVIE.CPP`) and clears it on Save. The
//! [`Editor`] keeps [`Editor::DEFAULT_LIMIT`] levels within a byte budget, and saving
//! (which doesn't change the document) keeps them.
//!
//! A control that changes the document as the user goes (a text field, a picker) makes one
//! step of a run of changes with [`Editor::amend`]: each change takes the open step back
//! and runs again from where it started, so the step is what one command with the last
//! values would have made.

use mm_core::stn::encode_stn;
use mm_core::{Error, Result};
use mm_movie::file::{RollCallEntry, Transition, Wait};

use crate::doc::{MovieDoc, SceneDoc, SceneSlot};
use crate::ops::BackgroundInfo;
use crate::sources::SourceList;

/// Where the user is: the scene and frame an edit happened at (`MUNB::_iscen`,
/// `_nfrm`). Undo goes back there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Cursor {
    /// The current scene, if the movie has any.
    pub scene: Option<usize>,
    pub frame: i32,
}

/// What a command changed, for views to refresh.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    /// Nothing.
    None,
    /// One scene's contents.
    Scene(usize),
    /// One actor of a scene (and the roll call).
    Actor { scene: usize, arid: i32 },
    /// The scene list.
    SceneList,
    /// Movie-level parts (title).
    Movie,
}

/// The movie-level parts a command may change.
#[derive(Debug, Clone, PartialEq)]
struct MovieState {
    title: String,
    roll_call: Vec<RollCallEntry>,
    sources: SourceList,
    arid_lim: i32,
    sounds: Vec<crate::doc::UserSound>,
    imports: Vec<crate::sound::ImportedSound>,
    text_templates: Vec<crate::text3d::NewTextTemplate>,
    dirty: bool,
}

/// One reversible change. [`Change::apply`] performs it and returns its inverse.
#[derive(Debug, Clone)]
enum Change {
    /// Swap scene `i`'s slot with this one.
    Slot(usize, Box<SceneSlot>),
    /// Insert this slot at `i`.
    Insert(usize, Box<SceneSlot>),
    /// Remove the slot at `i`.
    Remove(usize),
    /// Move the slot at `from` to `to`.
    Move(usize, usize),
    /// Swap the movie-level parts.
    Movie(Box<MovieState>),
}

impl MovieDoc {
    fn movie_state(&self) -> MovieState {
        MovieState {
            title: self.title.clone(),
            roll_call: self.roll_call.clone(),
            sources: self.sources.clone(),
            arid_lim: self.arid_lim,
            sounds: self.sounds.clone(),
            imports: self.imports.clone(),
            text_templates: self.text_templates.clone(),
            dirty: self.dirty,
        }
    }

    fn swap_movie_state(&mut self, s: &mut MovieState) {
        std::mem::swap(&mut self.title, &mut s.title);
        std::mem::swap(&mut self.roll_call, &mut s.roll_call);
        std::mem::swap(&mut self.sources, &mut s.sources);
        std::mem::swap(&mut self.arid_lim, &mut s.arid_lim);
        std::mem::swap(&mut self.sounds, &mut s.sounds);
        std::mem::swap(&mut self.imports, &mut s.imports);
        std::mem::swap(&mut self.text_templates, &mut s.text_templates);
        std::mem::swap(&mut self.dirty, &mut s.dirty);
    }
}

impl Change {
    fn apply(self, doc: &mut MovieDoc) -> Change {
        match self {
            Change::Slot(i, mut s) => {
                std::mem::swap(&mut doc.scenes[i], &mut *s);
                Change::Slot(i, s)
            }
            Change::Insert(i, s) => {
                doc.scenes.insert(i, *s);
                Change::Remove(i)
            }
            Change::Remove(i) => Change::Insert(i, Box::new(doc.scenes.remove(i))),
            Change::Move(from, to) => {
                let s = doc.scenes.remove(from);
                doc.scenes.insert(to, s);
                Change::Move(to, from)
            }
            Change::Movie(mut m) => {
                doc.swap_movie_state(&mut m);
                Change::Movie(m)
            }
        }
    }

    /// Where applying this takes scene `i` (`None`: away), or where having applied its
    /// inverse did (`inverse`).
    fn scene_after(&self, i: usize, inverse: bool) -> Option<usize> {
        let (insert, at) = match *self {
            Change::Insert(at, _) => (!inverse, at),
            Change::Remove(at) => (inverse, at),
            Change::Move(from, to) => {
                let (from, to) = if inverse { (to, from) } else { (from, to) };
                if i == from {
                    return Some(to);
                }
                let i = i - usize::from(from < i);
                return Some(i + usize::from(to <= i));
            }
            Change::Slot(..) | Change::Movie(_) => return Some(i),
        };
        if insert {
            Some(i + usize::from(at <= i))
        } else {
            (at != i).then(|| i - usize::from(at < i))
        }
    }

    /// Whether undoing this would leave the document's contents as they are: a scene
    /// snapshot equal to the scene now (opening a stored scene or marking it dirty is
    /// not a change), or movie-level parts equal to the current ones.
    fn is_noop(&self, doc: &MovieDoc) -> bool {
        let same = |a: &SceneDoc, b: &SceneDoc| {
            if a.dirty == b.dirty {
                a == b
            } else {
                let mut a = a.clone();
                a.dirty = b.dirty;
                a == *b
            }
        };
        match self {
            Change::Slot(i, old) => match (&**old, doc.scenes.get(*i)) {
                (SceneSlot::Stored(a), Some(SceneSlot::Stored(b))) => a == b,
                (SceneSlot::Stored(id), Some(SceneSlot::Open(d))) => {
                    d.origin == Some(*id)
                        && (!d.dirty
                            || SceneDoc::decode(&doc.snapshot, *i as u32, *id)
                                .is_ok_and(|o| same(&o, d)))
                }
                (SceneSlot::Open(a), Some(SceneSlot::Open(b))) => same(a, b),
                _ => false,
            },
            Change::Move(from, to) => from == to,
            Change::Insert(..) | Change::Remove(_) => false,
            Change::Movie(m) => {
                let now = doc.movie_state();
                (&m.title, &m.roll_call, &m.sources, m.arid_lim, &m.imports)
                    == (
                        &now.title,
                        &now.roll_call,
                        &now.sources,
                        now.arid_lim,
                        &now.imports,
                    )
                    && m.text_templates == now.text_templates
            }
        }
    }

    /// Rough memory use, for the history's byte budget.
    fn bytes(&self) -> usize {
        let scene = |s: &SceneSlot| match s {
            SceneSlot::Stored(_) => 16,
            SceneSlot::Open(d) => scene_bytes(d),
        };
        match self {
            Change::Slot(_, s) | Change::Insert(_, s) => 32 + scene(s),
            Change::Remove(_) | Change::Move(..) => 32,
            Change::Movie(m) => {
                64 + m.title.len()
                    + m.roll_call.iter().map(|e| 64 + e.name.len()).sum::<usize>()
                    + m.sources.iter().map(|s| 16 + s.1.len()).sum::<usize>()
                    + m.sounds.len() * 128
                    + m.imports.len() * 128
                    + m.text_templates.len() * 128
            }
        }
    }
}

fn scene_bytes(d: &SceneDoc) -> usize {
    let actors: usize = d
        .actors
        .iter()
        .map(|a| 256 + a.actor.events.len() * 96 + a.actor.route.len() * 24)
        .sum();
    let tboxes: usize = d
        .tboxes
        .iter()
        .map(|t| 256 + t.text_box.text.text.len() * 4)
        .sum();
    let thumb = match &d.thumbnail {
        crate::Thumb::Fresh(b) => b.len(),
        _ => 0,
    };
    256 + d.start.len() * 48 + d.frame.len() * 96 + actors + tboxes + thumb
}

/// A command in progress: the document, the cursor, and the snapshots taken so far.
/// Commands change the document through it so that what they touch is recorded first.
pub struct Edit<'a> {
    doc: &'a mut MovieDoc,
    /// The cursor; commands move it to where their result is.
    pub cursor: &'a mut Cursor,
    /// Inverse changes, in the order they were recorded.
    undo: Vec<Change>,
    /// Scenes snapshotted since the last change to the scene list.
    saved_scenes: Vec<usize>,
    movie_saved: bool,
}

impl<'a> Edit<'a> {
    /// The document, read-only.
    pub fn doc(&self) -> &MovieDoc {
        self.doc
    }

    /// Scene `i`'s slot is about to change: snapshot it (once until the scene list
    /// changes), and give access to the document.
    pub fn touch_scene(&mut self, i: usize) -> Result<&mut MovieDoc> {
        let slot = self
            .doc
            .scenes
            .get(i)
            .ok_or_else(|| Error::not_found(format!("scene {i}")))?;
        if !self.saved_scenes.contains(&i) {
            self.undo.push(Change::Slot(i, Box::new(slot.clone())));
            self.saved_scenes.push(i);
        }
        Ok(self.doc)
    }

    /// The movie-level parts (title, roll call, sources) are about to change.
    pub fn touch_movie(&mut self) -> &mut MovieDoc {
        if !self.movie_saved {
            self.undo
                .push(Change::Movie(Box::new(self.doc.movie_state())));
            self.movie_saved = true;
        }
        self.doc
    }

    /// Insert a scene at `at` (`MVIE::FInsScenCore`; `MUNS` records it).
    pub fn insert_scene(&mut self, at: usize, scene: SceneDoc) -> Result<()> {
        self.touch_movie();
        self.doc.insert_scene(at, scene)?;
        self.undo.push(Change::Remove(at));
        self.saved_scenes.clear();
        Ok(())
    }

    /// Remove scene `at` (`MVIE::FRemScenCore`).
    pub fn remove_scene(&mut self, at: usize) -> Result<()> {
        self.touch_movie();
        let slot = self.doc.remove_scene(at)?;
        self.undo.push(Change::Insert(at, Box::new(slot)));
        self.saved_scenes.clear();
        Ok(())
    }

    /// Move scene `from` to `to`.
    pub fn move_scene(&mut self, from: usize, to: usize) -> Result<()> {
        self.touch_movie();
        self.doc.move_scene(from, to)?;
        self.undo.push(Change::Move(to, from));
        self.saved_scenes.clear();
        Ok(())
    }
}

/// An editing command (`docs/editor-design.md` §5).
pub trait Command {
    /// For the Undo/Redo menu items.
    fn label(&self) -> String;
    /// Change the document through `ed`, which records what is touched.
    fn apply(&mut self, ed: &mut Edit<'_>) -> Result<Effect>;
    /// `(scene, from, to)` if it gave an actor another arid, once applied (a 3-D text
    /// change: `MVIE::FChangeActrTdt`).
    fn renamed(&self) -> Option<(usize, i32, i32)> {
        None
    }
}

/// What the last change of an [`Editor`]'s document did to what views hold on to: the
/// scene the cursor was at, and an actor's arid. Told by the step itself, since another
/// scene can come to have the same number, and an actor the only other arid.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Follow {
    /// The scene the cursor was at, and its number now (`None`: it is gone).
    pub from: Option<usize>,
    pub to: Option<usize>,
    /// `(scene, from, to)`: an actor of scene `scene` (as numbered now) has arid `to`.
    pub arid: Option<(usize, i32, i32)>,
    /// For each scene there was, its number now (`None`: it is gone).
    pub scenes: Vec<Option<usize>>,
}

/// One undoable step.
#[derive(Debug, Clone)]
struct Entry {
    label: String,
    /// Changes that, applied in order, revert (or redo) the step.
    changes: Vec<Change>,
    /// [`Command::renamed`], as it was run.
    renamed: Option<(usize, i32, i32)>,
    /// Where the edit happened (undo goes back there) and where it left the user.
    before: Cursor,
    after: Cursor,
    bytes: usize,
    /// The document states before and after the step ([`SavePoint`]s).
    state_before: u64,
    state_after: u64,
}

/// A state of an [`Editor`]'s document, to mark saved later ([`Editor::mark_saved_at`]):
/// a save that finishes after more edits marks the state it wrote, not the current one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SavePoint(u64);

/// A state id no editor has used.
fn next_state() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

impl Entry {
    /// What applying the changes will do to scene `from`.
    fn scene_after(&self, from: Option<usize>) -> Option<usize> {
        (self.changes.iter()).try_fold(from?, |i, c| c.scene_after(i, false))
    }

    /// What the command did to scene `from`: the changes are those that take it back.
    fn scene_made(&self, from: Option<usize>) -> Option<usize> {
        (self.changes.iter().rev()).try_fold(from?, |i, c| c.scene_after(i, true))
    }

    /// Apply the changes; the entry then holds their inverses (in the order that reverts
    /// them).
    fn flip(&mut self, doc: &mut MovieDoc) {
        let changes = std::mem::take(&mut self.changes);
        let mut inv: Vec<Change> = changes.into_iter().map(|c| c.apply(doc)).collect();
        inv.reverse();
        self.changes = inv;
    }
}

/// A document with a cursor and an undo history.
#[derive(Debug, Clone)]
pub struct Editor {
    doc: MovieDoc,
    cursor: Cursor,
    undo: Vec<Entry>,
    redo: Vec<Entry>,
    limit: usize,
    byte_limit: usize,
    /// The document's state id ([`SavePoint`]), and that of the last save. A state undo,
    /// redo or [`Editor::amend`] can't go back to any more has an id that never comes
    /// again, so nothing need be done when one is dropped.
    state: u64,
    saved: u64,
    /// The last undo step is open ([`Editor::amend`]).
    open: Option<OpenStep>,
    follow: Follow,
}

/// What starting the open step threw away, put back if it comes to change nothing.
#[derive(Debug, Clone)]
struct OpenStep {
    redo: Vec<Entry>,
    /// The oldest steps, which went over the limits with this one.
    trimmed: Vec<Entry>,
}

impl Editor {
    /// History length kept by default.
    pub const DEFAULT_LIMIT: usize = 100;
    /// Memory the history may use by default.
    pub const DEFAULT_BYTE_LIMIT: usize = 64 << 20;

    pub fn new(doc: MovieDoc) -> Editor {
        let cursor = Cursor {
            scene: (doc.scene_count() > 0).then_some(0),
            frame: doc.scene_info(0).map(|i| i.first_frame).unwrap_or(1),
        };
        let state = next_state();
        Editor {
            doc,
            cursor,
            undo: Vec::new(),
            redo: Vec::new(),
            limit: Self::DEFAULT_LIMIT,
            byte_limit: Self::DEFAULT_BYTE_LIMIT,
            state,
            saved: state,
            open: None,
            follow: Follow::default(),
        }
    }

    /// Set the history limits (entries, bytes) for what can be undone; at least one entry
    /// is kept. They hold after every command, undo and redo: the oldest steps go. Steps
    /// waiting to be redone are never dropped for them (the next change clears them), so
    /// with lowered limits redoing them drops old steps too. (Without a change of limits
    /// the two together never exceed them.)
    pub fn set_limits(&mut self, entries: usize, bytes: usize) {
        self.limit = entries.max(1);
        self.byte_limit = bytes;
        self.trim();
    }

    pub fn doc(&self) -> &MovieDoc {
        &self.doc
    }

    /// The document, for changes outside the history (which is cleared).
    pub fn doc_mut(&mut self) -> &mut MovieDoc {
        self.undo.clear();
        self.redo.clear();
        self.state = next_state();
        self.open = None;
        &mut self.doc
    }

    pub fn into_doc(self) -> MovieDoc {
        self.doc
    }

    pub fn cursor(&self) -> Cursor {
        self.cursor
    }

    /// Go to a scene and frame (not an edit, but going elsewhere closes an open step).
    pub fn set_cursor(&mut self, c: Cursor) {
        if c != self.cursor {
            self.open = None;
        }
        self.cursor = c;
    }

    /// Run a command; on failure the document is left as it was.
    pub fn run(&mut self, cmd: &mut dyn Command) -> Result<Effect> {
        self.open = None;
        let from = self.cursor.scene;
        let count = self.doc.scene_count();
        let (effect, entry) = self.apply(cmd)?;
        self.follow = Follow {
            from,
            to: entry.as_ref().map_or(from, |e| e.scene_made(from)),
            arid: entry.as_ref().and_then(|e| e.renamed),
            scenes: (0..count)
                .map(|i| entry.as_ref().map_or(Some(i), |e| e.scene_made(Some(i))))
                .collect(),
        };
        if let Some(e) = entry {
            self.redo.clear();
            self.record(e);
        }
        Ok(effect)
    }

    /// Run a command as the next of a run of changes that are one step: the open step, if
    /// there is one, is taken back first, so `cmd` is made for the document as it was
    /// before that step ([`ActorOp::EditText`](crate::ActorOp::EditText) names the arid
    /// the actor had then) and the step becomes exactly what running only `cmd` would
    /// have made. Without an open step this is [`Editor::run`], leaving the step open.
    ///
    /// A command that changes nothing (the values are the first ones again) leaves no
    /// step, and what could be undone and redone, and the saved state, as they were before
    /// the run of changes. On failure the step stays as it was, and open.
    ///
    /// The step closes with [`Editor::end_step`], any other command, undo, redo, a save,
    /// or going to another scene or frame.
    pub fn amend(&mut self, cmd: &mut dyn Command) -> Result<Effect> {
        let cursor = self.cursor;
        let (mut at, mut named) = (cursor.scene, None);
        let mut scenes: Vec<_> = (0..self.doc.scene_count()).map(Some).collect();
        let mut last = None;
        if let Some(o) = &mut self.open
            && let Some(mut e) = self.undo.pop()
        {
            self.undo.splice(0..0, o.trimmed.drain(..));
            at = e.scene_after(at);
            for s in &mut scenes {
                *s = e.scene_after(*s);
            }
            named = e.renamed;
            e.flip(&mut self.doc);
            self.cursor = e.before;
            self.state = e.state_before;
            last = Some(e);
        }
        let applied = self.apply(cmd);
        if let Ok((_, e)) = &applied {
            // From the actor as the step left it before to the one it is now.
            let now = e.as_ref().and_then(|e| e.renamed);
            let arid = match (named, now) {
                (Some((s, a, b)), None) => Some((s, b, a)),
                (Some((s, a, b)), Some((t, c, d))) if (s, a) == (t, c) => Some((s, b, d)),
                (_, now) => now,
            };
            if let Some(e) = e {
                for s in &mut scenes {
                    *s = e.scene_made(*s);
                }
            }
            self.follow = Follow {
                scenes,
                from: cursor.scene,
                to: e.as_ref().map_or(at, |e| e.scene_made(at)),
                arid: arid.filter(|(_, a, b)| a != b),
            };
        }
        match applied {
            Ok((effect, Some(e))) => {
                if self.open.is_none() {
                    self.open = Some(OpenStep {
                        redo: std::mem::take(&mut self.redo),
                        trimmed: Vec::new(),
                    });
                }
                self.record(e);
                Ok(effect)
            }
            Ok((effect, None)) => {
                if let Some(o) = self.open.take() {
                    self.redo = o.redo;
                    self.trim(); // (only if the limits were changed meanwhile)
                }
                Ok(effect)
            }
            Err(err) => {
                if let Some(mut e) = last {
                    e.flip(&mut self.doc);
                    self.record(e);
                }
                self.cursor = cursor;
                Err(err)
            }
        }
    }

    /// Close the open step ([`Editor::amend`]): the next change is a step of its own.
    pub fn end_step(&mut self) {
        self.open = None;
    }

    /// Whether the last step is open: the next [`Editor::amend`] replaces it.
    pub fn step_is_open(&self) -> bool {
        self.open.is_some()
    }

    /// Run a command without recording it: what it did, and the step that reverts it
    /// (none if it changed nothing). On failure the document is left as it was.
    fn apply(&mut self, cmd: &mut dyn Command) -> Result<(Effect, Option<Entry>)> {
        let before = self.cursor;
        let mut ed = Edit {
            doc: &mut self.doc,
            cursor: &mut self.cursor,
            undo: Vec::new(),
            saved_scenes: Vec::new(),
            movie_saved: false,
        };
        let res = cmd.apply(&mut ed);
        let undo = std::mem::take(&mut ed.undo);
        let mut entry = Entry {
            label: cmd.label(),
            bytes: undo.iter().map(Change::bytes).sum(),
            changes: undo.into_iter().rev().collect(),
            renamed: cmd.renamed(),
            before,
            after: self.cursor,
            state_before: self.state,
            state_after: 0,
        };
        match res {
            Ok(effect) => {
                if entry.changes.iter().all(|c| c.is_noop(&self.doc)) {
                    // Nothing changed (a scene was at most opened or marked dirty): put
                    // the slots back as they were and record nothing.
                    entry.flip(&mut self.doc);
                    return Ok((effect, None));
                }
                entry.state_after = next_state();
                Ok((effect, Some(entry)))
            }
            Err(e) => {
                entry.flip(&mut self.doc);
                self.cursor = before;
                Err(e)
            }
        }
    }

    /// `entry` is the last step: the document is as it left it.
    fn record(&mut self, entry: Entry) {
        self.state = entry.state_after;
        self.undo.push(entry);
        self.trim();
    }

    /// Drop the oldest steps over the limits (an open step keeps them until it closes).
    fn trim(&mut self) {
        let mut bytes: usize = self.undo.iter().map(|e| e.bytes).sum();
        let mut n = 0;
        while self.undo.len() - n > self.limit
            || (self.undo.len() - n > 1 && bytes > self.byte_limit)
        {
            bytes -= self.undo[n].bytes;
            n += 1;
        }
        let dropped = self.undo.drain(..n);
        if let Some(o) = &mut self.open {
            o.trimmed.extend(dropped);
        }
    }

    /// What the last command, undo or redo did to the scene the cursor was at, and to an
    /// actor's arid.
    pub fn follow(&self) -> &Follow {
        &self.follow
    }

    /// Where applying `e` takes each scene.
    fn scenes_after(&self, e: &Entry) -> Vec<Option<usize>> {
        (0..self.doc.scene_count())
            .map(|i| e.scene_after(Some(i)))
            .collect()
    }

    /// What has become of actor `arid` of scene `scene`, as they were right after the step
    /// that left the document in state `point` ([`Editor::save_point`]): the scene's number
    /// and the actor's arid now. `None` if that step is undone, or too long ago to be in the
    /// history, or the scene is gone. (The actor may be, too.)
    pub fn since(&self, point: SavePoint, scene: usize, arid: i32) -> Option<(usize, i32)> {
        let i = (self.undo.iter()).rposition(|e| e.state_after == point.0)?;
        (self.undo[i + 1..].iter()).try_fold((scene, arid), |(s, a), e| {
            let s = e.scene_made(Some(s))?;
            Some(match e.renamed {
                Some((of, from, to)) if (of, from) == (s, a) => (s, to),
                _ => (s, a),
            })
        })
    }

    /// The number of steps [`Editor::undo`] can revert.
    pub fn undo_count(&self) -> usize {
        self.undo.len()
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// The label of the step [`Editor::undo`] would revert.
    pub fn undo_label(&self) -> Option<&str> {
        self.undo.last().map(|e| e.label.as_str())
    }

    /// The label of the step [`Editor::redo`] would repeat.
    pub fn redo_label(&self) -> Option<&str> {
        self.redo.last().map(|e| e.label.as_str())
    }

    /// Revert the last step and go back to where it happened. Returns false if there is
    /// nothing to undo.
    pub fn undo(&mut self) -> bool {
        let Some(mut e) = self.undo.pop() else {
            return false;
        };
        self.follow = Follow {
            from: self.cursor.scene,
            to: e.scene_after(self.cursor.scene),
            arid: e.renamed.map(|(s, a, b)| (s, b, a)),
            scenes: self.scenes_after(&e),
        };
        e.flip(&mut self.doc);
        self.cursor = e.before;
        self.state = e.state_before;
        self.redo.push(e);
        self.open = None;
        true
    }

    /// Repeat the last undone step ([`Editor::set_limits`] hold for it as for a new one).
    pub fn redo(&mut self) -> bool {
        let Some(mut e) = self.redo.pop() else {
            return false;
        };
        self.follow = Follow {
            from: self.cursor.scene,
            to: e.scene_after(self.cursor.scene),
            arid: e.renamed,
            scenes: self.scenes_after(&e),
        };
        e.flip(&mut self.doc);
        self.cursor = e.after;
        self.open = None;
        self.record(e);
        true
    }

    /// Whether the document changed since it was opened or last [marked
    /// saved](Editor::mark_saved).
    pub fn is_modified(&self) -> bool {
        self.saved != self.state
    }

    /// The document was saved in its current state (the history is kept).
    pub fn mark_saved(&mut self) {
        self.saved = self.state;
        self.open = None;
    }

    /// No state is the saved one any more (a failed write may have left anything in the
    /// file): the document is modified until the next save.
    pub fn forget_saved(&mut self) {
        self.saved = 0; // no state's id
    }

    /// The document's current state, for [`Editor::mark_saved_at`].
    pub fn save_point(&self) -> SavePoint {
        SavePoint(self.state)
    }

    /// The document was saved as it was at `point` (a save started then, finished now):
    /// that state, wherever it is in the history, is the saved one. If it is no longer
    /// in the history, no state is (the document is modified until the next save).
    pub fn mark_saved_at(&mut self, point: SavePoint) {
        self.saved = point.0;
        if self.saved == self.state {
            self.open = None; // it must stay what was saved
        }
    }
}

/// The scene operations of milestone M2 as commands.
#[derive(Debug, Clone)]
pub enum SceneCommand {
    /// `MVIE::FAddScen`: a new scene from a background at position `at`, then (as the
    /// splot machine does) a camera change to `camera` at its first frame.
    Add {
        at: usize,
        background: BackgroundInfo,
        camera: i32,
    },
    /// `MVIE::FRemScen`.
    Remove { scene: usize },
    /// Copy a scene to position `at`.
    Duplicate { scene: usize, at: usize },
    /// The scene sorter: move a scene.
    Move { from: usize, to: usize },
    /// `SCEN::FSetBkgd` at `frame`.
    SetBackground {
        scene: usize,
        background: BackgroundInfo,
        frame: i32,
    },
    /// `SCEN::FChangeCam` at `frame` (check the camera exists with [`check_camera`]).
    Camera {
        scene: usize,
        frame: i32,
        camera: i32,
    },
    /// `SCEN::FSetTransition`.
    Transition {
        scene: usize,
        transition: Transition,
    },
    /// `SCEN::FPause` at `frame` ([`Wait::None`] removes the pause).
    Pause {
        scene: usize,
        frame: i32,
        wait: Wait,
    },
    /// `SCEN::FGotoFrm` past an end: the scene is extended to `frame`.
    Extend { scene: usize, frame: i32 },
    /// `SCEN::FChop` at `frame`.
    Chop { scene: usize, frame: i32 },
    /// `SCEN::FChopBack` at `frame`.
    ChopBack { scene: usize, frame: i32 },
    /// `SCEN::FSetName`.
    Rename { scene: usize, name: String },
    /// The movie title (the `MVIE` name).
    Title(String),
}

impl Command for SceneCommand {
    fn label(&self) -> String {
        match self {
            SceneCommand::Add { .. } => "New Scene",
            SceneCommand::Remove { .. } => "Delete Scene",
            SceneCommand::Duplicate { .. } => "Duplicate Scene",
            SceneCommand::Move { .. } => "Move Scene",
            SceneCommand::SetBackground { .. } => "Background",
            SceneCommand::Camera { .. } => "Camera View",
            SceneCommand::Transition { .. } => "Transition",
            SceneCommand::Pause { .. } => "Pause",
            SceneCommand::Extend { .. } => "Add Frames",
            SceneCommand::Chop { .. } => "Trim Scene End",
            SceneCommand::ChopBack { .. } => "Trim Scene Start",
            SceneCommand::Rename { .. } => "Rename Scene",
            SceneCommand::Title(_) => "Title",
        }
        .to_string()
    }

    fn apply(&mut self, ed: &mut Edit<'_>) -> Result<Effect> {
        let at_frame = |ed: &mut Edit<'_>, scene: usize, frame: i32| {
            *ed.cursor = Cursor {
                scene: Some(scene),
                frame,
            };
        };
        match self {
            SceneCommand::Add {
                at,
                background,
                camera,
            } => {
                check_camera(background, *camera)?;
                ed.insert_scene(*at, SceneDoc::new())?;
                let doc = ed.touch_scene(*at)?;
                doc.set_background(*at, background, 1)?;
                doc.change_camera(*at, 1, *camera)?;
                at_frame(ed, *at, 1);
                Ok(Effect::SceneList)
            }
            SceneCommand::Remove { scene } => {
                ed.remove_scene(*scene)?;
                let n = ed.doc().scene_count();
                let s = (n > 0).then(|| (*scene).min(n - 1));
                let frame = s
                    .and_then(|s| ed.doc().scene_info(s).ok())
                    .map_or(1, |i| i.first_frame);
                *ed.cursor = Cursor { scene: s, frame };
                Ok(Effect::SceneList)
            }
            SceneCommand::Duplicate { scene, at } => {
                // Opening the source scene is not a change, but its slot is restored too.
                let src = *scene;
                ed.touch_scene(src)?.open_scene(src)?;
                let copy = ed.doc().scene(src).cloned().expect("opened above");
                let mut copy = copy;
                copy.origin = None;
                ed.insert_scene(*at, copy)?;
                let first = ed.doc().scene(*at).map_or(1, |s| s.first_frame);
                at_frame(ed, *at, first);
                Ok(Effect::SceneList)
            }
            SceneCommand::Move { from, to } => {
                ed.move_scene(*from, *to)?;
                let frame = ed.cursor.frame;
                at_frame(ed, *to, frame);
                Ok(Effect::SceneList)
            }
            SceneCommand::SetBackground {
                scene,
                background,
                frame,
            } => {
                ed.touch_movie();
                ed.touch_scene(*scene)?
                    .set_background(*scene, background, *frame)?;
                at_frame(ed, *scene, *frame);
                Ok(Effect::Scene(*scene))
            }
            SceneCommand::Camera {
                scene,
                frame,
                camera,
            } => {
                ed.touch_scene(*scene)?
                    .change_camera(*scene, *frame, *camera)?;
                at_frame(ed, *scene, *frame);
                Ok(Effect::Scene(*scene))
            }
            SceneCommand::Transition { scene, transition } => {
                ed.touch_scene(*scene)?
                    .set_transition(*scene, *transition)?;
                Ok(Effect::Scene(*scene))
            }
            SceneCommand::Pause { scene, frame, wait } => {
                ed.touch_scene(*scene)?.set_pause(*scene, *frame, *wait)?;
                at_frame(ed, *scene, *frame);
                Ok(Effect::Scene(*scene))
            }
            SceneCommand::Extend { scene, frame } => {
                ed.touch_scene(*scene)?.extend_scene(*scene, *frame)?;
                at_frame(ed, *scene, *frame);
                Ok(Effect::Scene(*scene))
            }
            SceneCommand::Chop { scene, frame } => {
                ed.touch_scene(*scene)?.chop(*scene, *frame)?;
                at_frame(ed, *scene, *frame);
                Ok(Effect::Scene(*scene))
            }
            SceneCommand::ChopBack { scene, frame } => {
                ed.touch_scene(*scene)?.chop_back(*scene, *frame)?;
                at_frame(ed, *scene, *frame);
                Ok(Effect::Scene(*scene))
            }
            SceneCommand::Rename { scene, name } => {
                ed.touch_scene(*scene)?.set_scene_name(*scene, name)?;
                Ok(Effect::Scene(*scene))
            }
            SceneCommand::Title(t) => {
                let doc = ed.touch_movie();
                if doc.title() != t {
                    encode_stn(t)?;
                    doc.set_title(t.clone());
                }
                Ok(Effect::Movie)
            }
        }
    }
}

/// `SCEN::FChangeCam` builds the tag of the background's `CAM` child and fails if there
/// is none.
pub fn check_camera(bkgd: &BackgroundInfo, camera: i32) -> Result<()> {
    if camera < 0 || camera as usize >= bkgd.cameras {
        return Err(Error::invalid(format!(
            "{} has {} camera views (0..{}); no camera {camera}",
            bkgd.name,
            bkgd.cameras,
            bkgd.cameras.saturating_sub(1)
        )));
    }
    Ok(())
}
