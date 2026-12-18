//! The inspector's Action section: the actor's actions, a preview of the one chosen, and
//! the frame it starts at, as the Studio's action browser (`BRWA` in
//! `SRC/STUDIO/BROWSER.CPP`).
//!
//! Choosing an action in the list only previews it: it plays over and over in the box and
//! the movie doesn't change. Pausing, stepping or scrubbing stops at a frame, and that is
//! the frame the action starts at; while it plays it starts at its first (the Studio's
//! rule, `_celnStart`). *Apply* puts it on the actor at the current frame (`FSetAction`,
//! unfrozen); *Record with it* arms the record tool, and the press that starts the
//! recording puts the action on first, in the same undo step.
//!
//! With nothing chosen the box follows the actor: its action and frame as on the stage.
//! A choice is dropped when another actor is selected, in another scene or movie, or when
//! the actor has another action than when it was made (the cursor moved, an undo).
//!
//! The picture is drawn (`mm_movie::action`) only when it changes and the box shows, and
//! ticks are asked for only while it plays.

use std::cell::Cell;
use std::rc::Rc;

use mm_edit::{Edit, PathCommand, PathOp};
use mm_gui::rune::Pixels;
use mm_gui::widgets::{ListRow, RowAct, list_rows, slider_with};
use mm_movie::ActorFrame;
use mm_movie::action::{ActionPoser, ActionRenderer, CEL_S};

use super::*;
use crate::inspector::Section;

/// How many rows of the list show at once: as many as fit the panel below the box and its
/// controls ([`ABOVE_LIST`] points, without the box), within these.
const ROWS: (usize, usize) = (5, 12);
const ABOVE_LIST: f32 = 170.0;
/// The 3-D text section's height, above this one for such an actor.
const TEXT3D: f32 = 140.0;
/// In a low panel the box is this high, with the buttons beside it, this wide: the list is
/// what's wanted there.
const LOW_BOX: f32 = 94.0;
/// In one lower still it is this high, under the list.
const TINY: f32 = 250.0;
const TINY_BOX: f32 = 60.0;
const BESIDE: f32 = 106.0;
/// The widest and highest picture drawn, in pixels (a larger box scales it up).
const MAX_PX: (f32, f32) = (900.0, 420.0);

/// The actor previewed, and what it does at the cursor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Actor {
    scene: usize,
    arid: i32,
    /// Its action there.
    action: i32,
    cel: i32,
}

/// An action chosen for the actor, not applied.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Choice {
    anid: usize,
    /// The cel shown.
    cel: usize,
    playing: bool,
    /// When the next cel is due (none yet: the next tick sets it).
    next_at: Option<f64>,
}

/// What an [`ActionPoser`] was made for: the document generation, scene, frame and arid.
type PoserKey = (u64, usize, i32, i32);

/// The state of the preview.
#[derive(Default)]
pub struct ActionPreview {
    actor: Option<Actor>,
    choice: Option<Choice>,
    /// The record tool starts with the choice ([`Studio::record_with_action`]).
    armed: bool,
    /// The box is on screen (not scrolled away), and whether the last view had one.
    visible: Rc<Cell<bool>>,
    placed: Cell<bool>,
    /// The row to bring into the list's view: the action of an actor just looked at.
    reveal: Option<usize>,
    /// The system asks for less motion: a choice doesn't play by itself.
    still: Cell<bool>,
    /// The height of the panel's visible part.
    panel_h: Cell<f32>,
    /// The box's size in device pixels.
    space: (u32, u32),
    poser: Option<(PoserKey, Option<ActionPoser>)>,
    renderer: ActionRenderer,
    /// The background the renderer has the colours of.
    palette_of: Option<Tag>,
    pixels: Pixels,
    /// What `pixels` shows.
    drawn: Option<(u64, usize, usize, (u32, u32))>,
    /// Goes up when the body in the box looks different.
    look: u64,
    /// Why there is no picture.
    error: String,
    /// Pictures drawn so far (for the tests).
    pub(crate) pictures: u64,
}

impl ActionPreview {
    /// Forget the choice and everything made for the open movie and content.
    pub fn reset(&mut self) {
        self.actor = None;
        self.choice = None;
        self.armed = false;
        self.poser = None;
        self.renderer = ActionRenderer::default();
        self.palette_of = None;
        self.drawn = None;
        self.error.clear();
        self.reveal = None;
    }

    /// The arid of the actor previewed, for the one that takes its place
    /// ([`Studio::follow_actor`]): the choice, and a recording waiting to start, stay.
    pub fn actor_mut(&mut self) -> Option<&mut i32> {
        self.actor.as_mut().map(|a| &mut a.arid)
    }

    /// The scene `from` has the number `to` now (it was moved, or that was undone): the
    /// actor previewed there is still it.
    pub fn follow_scene(&mut self, from: usize, to: usize) {
        if let Some(a) = self.actor.as_mut().filter(|a| a.scene == from) {
            a.scene = to;
        }
    }

    /// Another scene is shown: its actor isn't the one previewed, even if its numbers are
    /// the same. The next look lets the choice go.
    pub fn forget_actor(&mut self) {
        if let Some(a) = self.actor.as_mut() {
            a.scene = usize::MAX;
        }
    }

    /// The record tool no longer starts with the choice.
    pub fn disarm(&mut self) {
        self.armed = false;
    }

    /// What the view knows that a tick doesn't.
    pub fn note_view(&self, reduced_motion: bool, panel_h: Option<f32>) {
        self.still.set(reduced_motion);
        self.panel_h.set(panel_h.unwrap_or_default());
        // Set again if the view places the box.
        self.placed.set(false);
    }
}

/// `cel` of an action with `n` cels, moved by `d` around the loop.
fn wrap(cel: usize, d: isize, n: usize) -> usize {
    let n = n.max(1) as i64;
    (cel as i64 + d as i64).rem_euclid(n) as usize
}

/// An action put on an actor and the path recorded with it, as one command: what the
/// Studio's record tool does after its action browser applied one.
pub struct RecordWithAction<'e, 'l> {
    pub action: ActorCommand<'e, 'l>,
    pub path: PathCommand<'e, 'l>,
}

impl Command for RecordWithAction<'_, '_> {
    fn label(&self) -> String {
        self.path.label()
    }

    fn apply(&mut self, ed: &mut Edit<'_>) -> mm_core::Result<Effect> {
        self.action.apply(ed)?;
        self.path.apply(ed)
    }
}

impl Studio {
    /// The operation that puts action `anid` on `arid`, from cel `cel` (`BRWA::
    /// _ApplySelection`: never frozen).
    fn action_op(arid: i32, (anid, cel): (i32, i32)) -> ActorOp {
        ActorOp::Action {
            arid,
            anid,
            cel,
            freeze: false,
        }
    }

    /// Put action `anid` on the selected actor at this frame, starting at cel `cel`.
    pub(crate) fn set_action(&mut self, anid: i32, cel: i32) -> bool {
        self.selected
            .is_some_and(|arid| self.actor_op(Self::action_op(arid, (anid, cel))).is_some())
    }

    /// The cels of action `anid` of the selected actor.
    fn cel_count(&self, anid: usize) -> usize {
        self.selected_frame()
            .and_then(|a| a.body.template.actions.get(anid))
            .map_or(0, |a| a.cels.len())
    }

    /// The action and cel the box shows, and whether it plays.
    fn previewed(&self) -> Option<(usize, usize, bool)> {
        if let Some(c) = self.action.choice {
            return Some((c.anid, c.cel, c.playing));
        }
        let a = self.action.actor?;
        let anid = usize::try_from(a.action).ok()?;
        let n = i64::try_from(self.cel_count(anid)).unwrap_or(0).max(1);
        let cel = i64::from(a.cel).rem_euclid(n) as usize;
        Some((anid, cel, false))
    }

    /// The choice as it would be applied: its action and the cel it starts at.
    pub(crate) fn chosen_action(&self) -> Option<(i32, i32)> {
        let c = self.action.choice?;
        let cel = if c.playing { 0 } else { c.cel };
        Some((i32::try_from(c.anid).ok()?, i32::try_from(cel).ok()?))
    }

    pub(crate) fn action_name(&self, anid: i32) -> String {
        self.selected_frame()
            .and_then(|a| {
                a.body
                    .template
                    .actions
                    .get(usize::try_from(anid).ok()?)
                    .map(|a| a.name.trim().to_string())
            })
            .unwrap_or_default()
    }

    /// The name of the action a recording is made with: the one chosen for it, or the one
    /// the actor has.
    pub(crate) fn recording_name(&self) -> String {
        let anid = match self.gesture {
            tools::Gesture::Record { action, .. } => action.map(|a| a.0),
            _ => self.chosen_action().map(|a| a.0),
        };
        let anid = anid.or_else(|| self.selected_frame().map(|a| a.action));
        let name = anid.map_or_else(String::new, |a| self.action_name(a));
        match tracks::plain_name(&name) {
            "" => "Walk".into(),
            n => n.to_string(),
        }
    }

    /// Take over what the selected actor does at the cursor, dropping a choice made for
    /// another actor or action. Returns whether anything changed.
    pub(crate) fn sync_action(&mut self) -> bool {
        // Between an edit and its picture there is nothing to compare with.
        let c = self.cursor();
        let current = self.shown.as_ref().is_some_and(|s| {
            s.generation == self.project.generation
                && Some(s.scene) == c.scene
                && s.frame == c.frame
        });
        if self.selected.is_some() && c.scene.is_some() && !current {
            return false;
        }
        let actor = self
            .selected_frame()
            .filter(|_| self.selected_text.is_none())
            .zip(c.scene)
            .map(|(a, scene)| Actor {
                scene,
                arid: a.arid,
                action: a.action,
                cel: a.cel,
            });
        if actor == self.action.actor {
            return false;
        }
        let key = |a: Option<Actor>| a.map(|a| (a.scene, a.arid, a.action));
        if key(actor) != key(self.action.actor) {
            let chose = self.action.choice.take().is_some();
            self.action.reveal = actor.and_then(|a| usize::try_from(a.action).ok());
            if chose && std::mem::take(&mut self.action.armed) && self.tool == Tool::Record {
                self.set_tool(Tool::Select);
                self.status = "The action to record with was let go: the actor does something \
                               else here"
                    .into();
            }
        }
        self.action.actor = actor;
        true
    }

    /// Preview action `anid` (a press on its row, or the arrow keys): it plays from its
    /// first cel. The one already chosen stays as it is, so that a double-click applies it
    /// from the frame it was stopped at.
    pub(crate) fn choose_action(&mut self, anid: usize) {
        self.look_at_action();
        if self.action.actor.is_none() || self.action.choice.is_some_and(|c| c.anid == anid) {
            return;
        }
        self.action.choice = Some(Choice {
            anid,
            cel: 0,
            playing: self.cel_count(anid) > 1 && !self.action.still.get(),
            next_at: None,
        });
        self.say_armed();
    }

    /// The preview is wanted, so the movie pauses (it holds the preview while it plays).
    fn look_at_action(&mut self) {
        self.playing = false;
        self.sync_action();
    }

    /// [`Studio::sync_action`] with the movie as it is now, not as it was at the last tick:
    /// before the choice is used. Returns whether it is of the selected actor here.
    fn action_is_current(&mut self) -> bool {
        // Typing in the 3-D text before it is a step of its own.
        self.end_text3d_run();
        self.playing = false;
        self.refresh_shown();
        self.sync_action();
        let c = self.cursor();
        let generation = self.project.generation;
        (self.shown.as_ref()).is_some_and(|s| (s.generation, s.frame) == (generation, c.frame))
            && (self.action.actor)
                .is_some_and(|a| (Some(a.scene), Some(a.arid)) == (c.scene, self.selected))
    }

    /// Play the preview, or stop at the cel it shows.
    pub(crate) fn toggle_action_play(&mut self) {
        self.look_at_action();
        if let Some((anid, cel, playing)) = self.previewed()
            && self.cel_count(anid) > 1
        {
            self.action.choice = Some(Choice {
                anid,
                cel,
                playing: !playing,
                next_at: None,
            });
        }
    }

    /// Stop at cel `cel`: the action starts there.
    pub(crate) fn stop_action_at(&mut self, cel: usize) {
        self.look_at_action();
        if let Some((anid, ..)) = self.previewed() {
            let n = self.cel_count(anid);
            if n > 1 {
                self.action.choice = Some(Choice {
                    anid,
                    cel: cel.min(n - 1),
                    playing: false,
                    next_at: None,
                });
            }
        }
    }

    /// Stop, and go a cel back or on (around the loop).
    pub(crate) fn step_action(&mut self, d: isize) {
        self.look_at_action();
        if let Some((anid, cel, _)) = self.previewed() {
            self.stop_action_at(wrap(cel, d, self.cel_count(anid)));
        }
    }

    /// Back to what the actor does here.
    pub(crate) fn drop_action_choice(&mut self) {
        if self.action_armed() {
            self.set_tool(Tool::Select);
        }
        self.action.choice = None;
    }

    /// Put the chosen action on the actor, from the chosen cel: one undoable step.
    pub(crate) fn apply_action(&mut self) {
        let chose = self.action.choice.is_some();
        let current = self.action_is_current();
        let Some((anid, cel)) = self.chosen_action().filter(|_| current) else {
            self.status = if chose {
                "Not applied: the actor does something else here now. Choose the action again"
            } else {
                "Choose an action, or a frame to start it at, first"
            }
            .into();
            return;
        };
        let name = self.action_name(anid);
        if self.set_action(anid, cel) {
            // The actor has it now: the box follows the actor, and recording goes on
            // with it as it is.
            self.action.choice = None;
            self.status = format!("Action: {name}, from its frame {}", cel + 1);
        }
    }

    /// Record a path with the chosen action: the record tool is out, and the press on the
    /// stage puts the action on and records, as one undoable step. Nothing changes before.
    /// Pressed again, the tool goes away. With nothing chosen this is the record tool, until
    /// an action is.
    pub(crate) fn record_with_action(&mut self) {
        self.look_at_action();
        if self.action_armed() {
            self.set_tool(Tool::Select);
            return;
        }
        self.set_tool(Tool::Record);
        self.action.armed = true;
        self.say_armed();
    }

    /// Say what the recording that waits to start is made with.
    fn say_armed(&mut self) {
        if let Some((anid, _)) = self.armed_action() {
            self.status = format!(
                "Drag {} on the stage to record a walk with {}",
                self.selected
                    .map_or_else(String::new, |a| self.actor_name(a)),
                self.action_name(anid)
            );
        }
    }

    /// Whether "Record with it" is on: it took out the record tool, which is still out.
    pub(crate) fn action_armed(&self) -> bool {
        self.action.armed && self.tool == Tool::Record
    }

    /// The press that starts a recording: whether it may. Not if it was to be made with an
    /// action chosen for something that is no longer so (and then the tool is put away).
    pub(crate) fn may_record(&mut self) -> bool {
        self.armed_action().is_none() || (self.action_is_current() && self.armed_action().is_some())
    }

    /// The action a recording that starts now puts on first.
    pub(crate) fn armed_action(&self) -> Option<(i32, i32)> {
        self.action_armed().then(|| self.chosen_action()).flatten()
    }

    /// A recording as it would be with `action` put on first, in a copy of the document:
    /// the live picture's.
    pub(crate) fn put_action_in(
        env: &ActorEnv<'_>,
        doc: &mut mm_edit::MovieDoc,
        (scene, frame): (usize, i32),
        arid: i32,
        action: (i32, i32),
    ) -> Result<(), String> {
        let op = Self::action_op(arid, action);
        doc.actor_op(env, scene, frame, &op)
            .map(drop)
            .map_err(|e| format!("{}: {e}", op.label()))
    }

    /// Record `path` with `action` put on first.
    pub(crate) fn record_command(
        &mut self,
        scene: usize,
        frame: i32,
        action: (i32, i32),
        path: PathOp,
    ) {
        self.commit_text();
        self.end_text3d_run();
        let Some(env) = self.env.as_ref() else {
            return;
        };
        let label = path.label();
        let mut cmd = RecordWithAction {
            action: ActorCommand::new(env, scene, frame, Self::action_op(path.arid(), action)),
            path: PathCommand::new(env, scene, frame, path),
        };
        let name = self.action_name(action.0);
        let was = self.project.editor.save_point();
        match self.project.editor.run(&mut cmd) {
            Ok(e) => {
                let (end, arid) = (cmd.path.end.unwrap_or(frame), cmd.path.op.arid());
                // Done: the next recording goes on with the action it has.
                self.action.choice = None;
                self.changed(e);
                if self.project.editor.save_point() != was {
                    self.recorded_from(scene, arid, frame);
                }
                self.status = format!(
                    "{label} with {name}: frames {}–{}",
                    self.frame_no(frame),
                    self.frame_no(end)
                );
            }
            Err(e) => self.status = format!("{label}: {e}"),
        }
    }

    // ---- the picture ----

    /// Whether the section stays as it is because the movie plays (with the same actor).
    fn action_held(&self) -> bool {
        self.playing
            && (self.action.actor).is_some_and(|a| {
                (Some(a.scene), Some(a.arid)) == (self.cursor().scene, self.selected)
            })
    }

    /// Whether the box is there to be seen.
    fn action_shows(&self) -> bool {
        self.layout.inspector
            && self.panel == Panel::Inspector
            && self.section_open(Section::Action)
            && self.action.actor.is_some()
            && self.action.visible.get()
    }

    /// Keep the preview up to date at clock `now`. Returns whether the view must be built
    /// again, and when to come back.
    pub(crate) fn action_tick(&mut self, now: f64) -> (bool, Option<f64>) {
        if !self.action.placed.get() {
            // The box went: it says so itself only when it scrolls away.
            self.action.visible.set(false);
        }
        // A gesture on the stage has the time: the preview waits, and what the live picture
        // shows isn't the movie's.
        if self.gesture_live() {
            return (false, None);
        }
        // Nor does it follow the movie while it plays: the stage shows that.
        if self.action_held() {
            return (false, None);
        }
        let mut changed = self.sync_action();
        if !self.action_shows() {
            return (changed, None);
        }
        let mut wake = None;
        if let Some(c) = self.action.choice.filter(|c| c.playing) {
            let n = self.cel_count(c.anid);
            let (cel, next) = match c.next_at {
                Some(at) if now >= at => {
                    // On time, or from now after a wait (out of sight, a slow computer).
                    let next = if now - at < CEL_S {
                        at + CEL_S
                    } else {
                        now + CEL_S
                    };
                    (wrap(c.cel, 1, n), next)
                }
                Some(at) => (c.cel, at),
                None => (c.cel, now + CEL_S),
            };
            changed |= cel != c.cel;
            self.action.choice = Some(Choice {
                cel,
                next_at: Some(next),
                ..c
            });
            wake = Some(next);
        }
        changed |= self.draw_action();
        (changed, wake)
    }

    /// The row of the list to bring into view, once the list is there.
    pub(crate) fn action_reveal(&mut self) -> Option<String> {
        if !self.action.placed.get() {
            return None;
        }
        self.action.reveal.take().map(row_key)
    }

    /// Draw what the box shows, unless it is drawn. Returns whether it was drawn.
    fn draw_action(&mut self) -> bool {
        let (Some(a), Some((anid, cel, _))) = (self.action.actor, self.previewed()) else {
            return false;
        };
        // Of the picture on the stage, which may be behind the movie while 3-D text is
        // typed in a large one: the preview goes on with the body it has.
        let Some(sh) = self.shown.as_ref().filter(|sh| sh.scene == a.scene) else {
            return false;
        };
        let frame = sh.frame;
        let key = (sh.generation, a.scene, frame, a.arid);
        let size = self.action.space;
        let same = self.action.poser.as_ref().is_some_and(|p| p.0 == key);
        if size.0 < 8
            || size.1 < 8
            || same && self.action.drawn == Some((self.action.look, anid, cel, size))
        {
            return false;
        }
        let Some(index) = self.selected_frame().map(|f| f.index) else {
            return false;
        };
        let Some(movie) = self
            .preview
            .as_ref()
            .filter(|p| p.generation == key.0)
            .map(|p| p.movie.clone())
        else {
            return false;
        };
        if !same {
            // Posing is quick, its bounds and the picture aren't: they are kept if the actor
            // looks the same at this frame, or after this edit.
            let now = ActionPoser::new(&movie, a.scene, index, frame);
            let ap = &mut self.action;
            let looks_same = match (&mut ap.poser, now) {
                (Some((k, Some(was))), Some(now)) => {
                    *k = key;
                    was.update(now, anid)
                }
                (p, now) => {
                    *p = Some((key, now));
                    false
                }
            };
            if !looks_same {
                ap.look += 1;
            }
            let bg = movie
                .scenes
                .get(a.scene)
                .and_then(|s| s.background.as_ref());
            if self.action.palette_of != bg.map(|b| b.tag) {
                let studio = mm_image::Palette::studio();
                self.action.palette_of = bg.map(|b| b.tag);
                self.action.look += 1;
                self.action.renderer.set_palette(match bg {
                    Some(b) => b.background.screen_palette(&studio),
                    None => studio,
                });
            }
        }
        let ap = &mut self.action;
        if ap.drawn == Some((ap.look, anid, cel, size)) {
            return false;
        }
        ap.drawn = Some((ap.look, anid, cel, size));
        ap.pictures += 1;
        let Some((_, Some(poser))) = ap.poser.as_mut() else {
            ap.error = "This actor can't be shown".into();
            return true;
        };
        // Large pixels are averaged from four; small ones (a dense display) don't show it.
        let samples = if size.0 * size.1 <= 100_000 { 2 } else { 1 };
        match ap.renderer.render(poser, anid, cel, size, samples) {
            Ok(_) if poser.bounds(anid).is_none() => {
                ap.error = "Nothing of the actor shows in this action".into();
            }
            Ok(img) => {
                ap.error.clear();
                ap.pixels.set(img.width, img.height, img.rgba);
            }
            Err(_)
                if poser
                    .body()
                    .template
                    .actions
                    .get(anid)
                    .is_none_or(|a| a.cels.is_empty()) =>
            {
                ap.error = "This action has no frames".into();
            }
            Err(e) => ap.error = format!("This frame can't be shown: {e}"),
        }
        true
    }

    // ---- the section ----

    /// The Action section's contents, `width` points wide, for the selected actor `a`.
    pub(crate) fn action_section(&self, theme: &Theme, a: &ActorFrame, width: f32) -> El {
        let width = width.max(60.0);
        let names: Vec<String> = a
            .body
            .template
            .actions
            .iter()
            .map(|a| a.name.trim().to_string())
            .collect();
        // While the movie plays the section is as it was, all of it.
        let held = self.action_held();
        let action = match self.action.actor {
            Some(was) if held => was.action,
            _ => a.action,
        };
        let current = usize::try_from(action).ok().filter(|&i| i < names.len());
        let shown = self.previewed();
        let name = |i: Option<usize>| {
            i.and_then(|i| names.get(i))
                .cloned()
                .unwrap_or_else(|| "?".into())
        };
        let anid = shown.map(|s| s.0).or(current);
        let chosen = self.action.choice.is_some();

        // What is in the box: the actor's own action, or one only looked at.
        let badge = |text: &str, on: bool| {
            el().px(6.0)
                .h(18.0)
                .radius(9.0)
                .center()
                .fill(if on { theme.accent } else { theme.track })
                .child(
                    caption(theme, text)
                        .color(if on { theme.on_accent } else { theme.text })
                        .max_lines(1),
                )
        };
        let title = row()
            .key("action-title")
            .role("status")
            .label(if chosen {
                format!("Preview: {}. Now: {}", name(anid), name(current))
            } else {
                format!("Now: {}", name(current))
            })
            .w_full()
            .h(22.0)
            .gap(6.0)
            .center_y()
            .child(if chosen {
                badge("Preview", true)
            } else {
                badge("Now", false)
            })
            .child(
                label(theme, name(anid))
                    .truncate()
                    .max_lines(1)
                    .w(0.0)
                    .grow(1.0)
                    .min_w(0.0),
            );
        let title = if chosen {
            title.child(
                tip(
                    button(theme, "action-back", "Back", |s: &mut Studio| {
                        s.drop_action_choice()
                    }),
                    &format!("Back to what the actor does here: {}", name(current)),
                    &[],
                )
                .h(22.0)
                .px(8.0),
            )
        } else {
            title
        };

        // A low panel has a lower box, for the list's sake.
        let text = a.body.is_text() && self.section_open(Section::Text3d);
        let panel = match self.action.panel_h.get() {
            h if h > 0.0 => h,
            // Not laid out yet.
            _ => 470.0,
        } - if text { TEXT3D } else { 0.0 };
        let tiny = panel < TINY;
        let panel = panel - ABOVE_LIST;
        let least = ROWS.0 as f32 * mm_gui::widgets::ROW_HEIGHT;
        let beside = width >= 200.0 && (tiny || panel - least < 130.0);
        let (box_w, height) = if beside {
            let high = if tiny { TINY_BOX } else { LOW_BOX };
            (width - BESIDE - 6.0, high)
        } else {
            let high = (width * 0.55).min(panel - least);
            (width, high.clamp(90.0, 190.0).round())
        };
        self.action.placed.set(true);
        let visible = self.action.visible.clone();
        let mut pic = el()
            .key("action-box")
            .role("img")
            .label(match shown {
                Some((_, cel, _)) => format!("{}, frame {}", name(anid), cel + 1),
                None => name(anid),
            })
            .size(box_w, height)
            .radius(6.0)
            .fill(theme.bg)
            .border(1.0, theme.panel_border)
            .center()
            .on_layout_tx(|s: &mut Studio, [_, _, w, h], tx| {
                let k = tx.scale().max(0.1);
                let fit = (MAX_PX.0 / (w * k).max(1.0))
                    .min(MAX_PX.1 / (h * k).max(1.0))
                    .min(1.0);
                let px = |v: f32| (v * k * fit).round().max(1.0) as u32;
                let space = (px(w), px(h));
                if s.action.space == space {
                    // It only moved (the panel scrolled).
                    tx.live_only();
                } else {
                    s.action.space = space;
                    tx.wake_after(std::time::Duration::ZERO);
                }
            })
            .on_visible_any(move |on, tx| {
                visible.set(on);
                tx.live_only();
                tx.wake_after(std::time::Duration::ZERO);
            });
        if !self.action.error.is_empty() {
            pic = pic.child(
                caption(theme, self.action.error.clone())
                    .wrap()
                    .max_w(box_w - 20.0),
            );
        } else if self.action.drawn.is_some() {
            pic = pic.child(el().size(box_w, height).pixels(&self.action.pixels));
        }

        if chosen && anid != current {
            // What the actor does meanwhile, in the corner.
            pic = pic.child(
                el().absolute(8.0, 5.0).child(
                    caption(theme, format!("Now: {}", name(current)))
                        .max_lines(1)
                        .truncate()
                        .max_w(box_w - 16.0),
                ),
            );
        }

        // Play, step, scrub. Kept in place for an action of one cel, so the list doesn't
        // jump under the pointer.
        let (cel, playing) = shown.map_or((0, false), |s| (s.1, s.2));
        let n = anid.map_or(0, |i| self.cel_count(i));
        let steps = n > 1;
        let small = |key: &str, icon, help: &str, f: fn(&mut Studio)| {
            let b = icon_button(theme, key, icon, help, &[], false, move |s: &mut Studio| {
                f(s)
            })
            .size(28.0, 28.0);
            if steps {
                b
            } else {
                b.disabled(true).opacity(0.35)
            }
        };
        let scrub_w = (width - 3.0 * 28.0 - 4.0 * 2.0 - 6.0).max(30.0);
        let scrub = slider_with(
            theme,
            "action-scrub",
            "The action's frame",
            format!("{} of {n}", cel + 1),
            (cel as f32, 0.0, (n.max(2) - 1) as f32, 1.0),
            scrub_w,
            |s: &mut Studio, v| s.stop_action_at(v.round().max(0.0) as usize),
        );
        let scrub = if steps {
            scrub
        } else {
            scrub.disabled(true).opacity(0.35)
        };
        let controls = row()
            .key("action-controls")
            .w_full()
            .gap(2.0)
            .center_y()
            .child(small(
                "action-prev",
                &icons::FRAME_BACK,
                "Stop, one frame back",
                |s| s.step_action(-1),
            ))
            .child(small(
                "action-play",
                if playing { &icons::PAUSE } else { &icons::PLAY },
                if playing {
                    "Stop here: the action starts at this frame"
                } else {
                    "Play the action over and over"
                },
                Studio::toggle_action_play,
            ))
            .child(small(
                "action-next",
                &icons::FRAME_ON,
                "Stop, one frame on",
                |s| s.step_action(1),
            ))
            .child(el().w(6.0))
            .child(scrub);

        // Which frame that is, and which one the action would start at.
        let position = match n {
            0 => "No frames".to_string(),
            1 => "One frame".to_string(),
            n => format!("Frame {} of {n}", cel + 1),
        };
        let start = match self.chosen_action() {
            None if held => "the movie plays".to_string(),
            None => "as on the stage".to_string(),
            Some(_) if n < 2 => String::new(),
            Some((_, cel)) => format!("Starts at frame {}", cel + 1),
        };
        let says = format!("{position}. {start}");
        let position = caption(theme, position).max_lines(1).truncate();
        let start = caption(theme, start)
            .color(if chosen { theme.text } else { theme.text_dim })
            .max_lines(1);
        let position = if beside {
            col().child(position).child(start)
        } else {
            row()
                .gap(6.0)
                .child(position.w(0.0).grow(1.0).min_w(0.0))
                .child(start)
        }
        .key("action-position")
        .role("status")
        .label(says)
        .w_full();

        // Beside the box the buttons take no height of their own.
        let spare = if beside { 60.0 } else { 0.0 };
        let fit = (panel + spare - height) / mm_gui::widgets::ROW_HEIGHT;
        let rows = match tiny {
            true => 3,
            false => (fit.max(0.0) as usize).clamp(ROWS.0, ROWS.1),
        };

        let can = chosen && n > 0;
        let apply = tip(
            button(theme, "action-apply", "Apply", |s: &mut Studio| {
                s.apply_action()
            }),
            "Give the actor this action from the current frame (double-click or Enter in the list)",
            &[],
        );
        let apply = if can {
            apply
                .fill(theme.accent)
                .hover_fill(theme.accent)
                .color(theme.on_accent)
        } else {
            apply.disabled(true).opacity(0.4)
        };
        let mut top = col().w_full().gap(6.0).child(title);
        let list = action_list(theme, names, anid, current, rows);
        // With so little room the list comes first.
        let list = match tiny {
            true => {
                top = top.child(list);
                None
            }
            false => Some(list),
        };
        let top = if beside {
            let side = col()
                .w(BESIDE)
                .gap(4.0)
                .child(apply.w_full())
                .child(position);
            top.child(row().w_full().gap(6.0).child(pic).child(side))
                .child(controls)
        } else {
            top.child(pic).child(controls).child(position).child(apply)
        };
        match list {
            Some(l) => top.child(l),
            None => top,
        }
    }
}

/// The actions: the one in the box is marked, and the one the actor has says "now". A
/// press or Up, Down, Home and End preview one; a double-click or Enter applies it.
fn action_list(
    theme: &Theme,
    names: Vec<String>,
    selected: Option<usize>,
    current: Option<usize>,
    shown: usize,
) -> El {
    let th = *theme;
    let n = names.len();
    let list = list_rows(
        theme,
        "actions",
        n,
        selected,
        false,
        move |_: &Studio, i, picked| {
            let name = names.get(i).cloned().unwrap_or_default();
            let now = current == Some(i);
            ListRow {
                name: now.then(|| format!("{name} (now)")),
                trailing: now.then(|| {
                    caption(&th, "now").color(if picked { th.on_accent } else { th.accent })
                }),
                label: name,
                below: None,
                leading: None,
            }
        },
        |s: &mut Studio, i, act| {
            match act {
                RowAct::Press | RowAct::Step { .. } => s.choose_action(i),
                // A held key applies once.
                RowAct::Double | RowAct::Enter { repeat: false } => s.apply_action(),
                RowAct::Enter { repeat: true } => {}
            }
            true
        },
    );
    col()
        .w_full()
        .h(n.clamp(1, shown) as f32 * mm_gui::widgets::ROW_HEIGHT + 4.0)
        .child(list.label("Actions"))
}

fn row_key(i: usize) -> String {
    format!("actions-row-{i}")
}

#[cfg(test)]
mod tests;
