//! 3-D text (milestone M10), as the Studio's 3-D text easel (`ESLT`): in the actor
//! browser, the text, font and shape of a new 3-D text actor, placed with a click on the
//! floor like any actor (`MVIE::FInsTdt`); in the inspector of a selected 3-D text
//! actor, its text, font and shape, shown on the stage as they change. Its material is
//! the Materials browser's, on body part set 0, as the easel's colour browser sets it
//! (`FSetCostumeCore`).
//!
//! The easel's OK (`MVIE::FChangeActrTdt`, `ActorOp::EditText`) gives the actor a new
//! roll-call entry, arid and template, and deletes it when the text is only spaces. So
//! a run of changes of one control (typing, the font, the shape) is one step of the
//! history, made again from the actor as it was with every change (`Editor::amend`):
//! the movie is the one that a single OK with the last values makes. The run ends after
//! [`PAUSE_S`] without a change, with a change of another control, another command, a
//! save, undo or redo, and when the selection, scene or frame changes or the movie plays.
//! Text that can't be 3-D text (only spaces, too long, characters it has no letters for)
//! stays in the field, with the reason under it, and the stage keeps the last good one.

use mm_core::Tag;
use mm_edit::text3d::{MAX_TEXT, SHAPE_COUNT, TextTemplate, is_blank};
use mm_edit::{ActorCommand, ActorOp};
use mm_gui::rune::{TextEdit, text_input};
use mm_gui::widgets::{button, caption, heading, label};
use mm_gui::{El, Theme, col, el, row};
use mm_movie::tdt::SHAPE_NAMES;

use crate::{Placing, Studio, Tool};

/// A run of changes ends after this long without one (seconds).
pub(crate) const PAUSE_S: f64 = 1.0;

/// When making a changed movie's picture takes longer than this (seconds; a large
/// movie), it is made once no change came for [`SETTLE_S`], so that typing goes on
/// smoothly, or when the stage has been behind for [`BEHIND_S`].
const SLOW_S: f64 = 0.1;
const SETTLE_S: f64 = 0.25;
const BEHIND_S: f64 = 1.5;

/// What changes a 3-D text actor: a run of changes is of one of these.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Control {
    Text,
    Font,
    Shape,
}

/// A run of changes of one control: the history's open step.
#[derive(Debug, Clone)]
pub struct Run {
    control: Control,
    /// The actor before it, and as it is now.
    from: i32,
    arid: i32,
    /// When it last changed, or its picture was last made (so a slow picture doesn't
    /// count as a pause): set by the next tick when `touched`.
    at: f64,
    touched: bool,
    /// The generation of the preview at the last tick.
    picture: Option<u64>,
    /// Since when the stage waits for changes to stop ([`SLOW_S`]).
    behind: Option<f64>,
}

/// The easel's settings: the new actor's, and the selected one's.
pub struct Text3dUi {
    /// The text of a new actor (the Studio starts with the product's name).
    pub text: TextEdit,
    pub shape: i32,
    /// Index into [`Studio::fonts`].
    pub font: usize,
    /// The selected actor the fields below are of, up to date with the document.
    pub editing: Option<i32>,
    /// The inspector's text field.
    pub edit_text: TextEdit,
    /// The actor's text, shape and font (what the stage shows).
    pub current: Option<TextTemplate>,
    /// Why the field's text isn't on the stage, if it isn't.
    pub problem: Option<String>,
    /// The changes being made.
    pub run: Option<Run>,
    /// How long the last changed movie's picture took to make (seconds).
    pub cost: f64,
}

impl Default for Text3dUi {
    fn default() -> Self {
        Text3dUi {
            // vapp.GetStnProduct: the easel's default string.
            text: TextEdit::new("3D Movie Maker".to_string()),
            shape: 0,
            font: 0,
            editing: None,
            edit_text: TextEdit::default(),
            current: None,
            problem: None,
            run: None,
            cost: 0.0,
        }
    }
}

fn step(i: usize, n: usize, d: isize) -> usize {
    if n == 0 {
        return 0;
    }
    (i as isize + d).rem_euclid(n as isize) as usize
}

fn shape_name(shape: i32) -> &'static str {
    usize::try_from(shape)
        .ok()
        .and_then(|i| SHAPE_NAMES.get(i))
        .copied()
        .unwrap_or("?")
}

/// Why `text` can't be 3-D text, for the line under its field (whether the font has its
/// characters is for the document to say).
pub(crate) fn text_problem(text: &str) -> Option<String> {
    let mut buf = [0u8; 4];
    if is_blank(text) {
        return Some("Type some text (the Delete button deletes the actor).".into());
    }
    if let Some(c) = text
        .chars()
        .find(|c| mm_core::stn::encode_cp1252(c.encode_utf8(&mut buf)).is_none())
    {
        return Some(format!(
            "3D Movie Maker has no {c:?}: it stores only Windows-1252 text."
        ));
    }
    let n = text.chars().count();
    (n > MAX_TEXT).then(|| format!("{n} characters: at most {MAX_TEXT} fit."))
}

impl Studio {
    /// The 3-D fonts as the easel's font browser lists them (`TFTH` by number; the
    /// first is the default, `STDIO::FCmdNewSpletter`): `(tag, name)`.
    pub(crate) fn fonts(&self) -> Vec<(Tag, String)> {
        let Some(lib) = self.lib.as_deref() else {
            return Vec::new();
        };
        let mut v: Vec<(Tag, String)> = lib
            .entries_of(mm_content::EntryKind::Font)
            .map(|e| (e.tag, e.name.clone()))
            .collect();
        v.sort_by_key(|(t, _)| (t.sid, t.cno));
        v
    }

    /// The new actor's template as chosen.
    pub(crate) fn new_text_template(&self) -> Option<TextTemplate> {
        let fonts = self.fonts();
        let (font, _) = fonts.get(self.text3d.font.min(fonts.len().checked_sub(1)?))?;
        Some(TextTemplate {
            text: self.text3d.text.text.clone(),
            shape: self.text3d.shape,
            font: *font,
        })
    }

    /// Choose to place a new 3-D text actor: click the floor next.
    pub(crate) fn choose_text3d(&mut self) {
        self.set_tool(Tool::Place(Placing::Text3d));
        self.status = "Click the floor to place the 3-D text (Esc cancels)".into();
    }

    /// The selected 3-D text actor's text, shape and font (`TDT::GetInfo`).
    fn text3d_of(&self, arid: i32) -> Option<TextTemplate> {
        let env = self.env.as_ref()?;
        let doc = self.project.doc();
        let template = doc.actor_template(self.cursor().scene?, arid).ok()??;
        doc.text_template_info(env, &template).ok()
    }

    /// Bring the inspector's values up to date with the selected actor, if anything
    /// changed. A text field that shows the actor's text already keeps its caret and
    /// selection; otherwise the caret goes to the end of what changed.
    pub(crate) fn text3d_sync(&mut self) {
        if self.text3d.editing == self.selected {
            return;
        }
        let t = self.selected.and_then(|arid| self.text3d_of(arid));
        self.text3d.editing = self.selected;
        self.text3d.current = t;
        self.text3d_restore_field();
    }

    /// The field shows the actor's text again. Returns whether it didn't.
    fn text3d_restore_field(&mut self) -> bool {
        self.text3d.problem = None;
        let Some(t) = &self.text3d.current else {
            return false;
        };
        let field = &mut self.text3d.edit_text;
        if field.text == t.text {
            return false;
        }
        let same_end: usize = (t.text.chars().rev())
            .zip(field.text.chars().rev())
            .take_while(|(a, b)| a == b)
            .map(|(a, _)| a.len_utf8())
            .sum();
        field.replace_text(t.text.clone());
        field.set_caret(t.text.len() - same_end);
        true
    }

    /// Change the selected 3-D text actor with one of its controls (`op`, given the
    /// actor), as part of the run of changes of that control if one is going on. The
    /// selection follows the actor to its new arid.
    fn text3d_change(
        &mut self,
        control: Control,
        op: impl FnOnce(i32) -> ActorOp,
    ) -> Result<(), String> {
        let (Some(arid), Some(scene)) = (self.selected, self.cursor().scene) else {
            return Err("Select a 3-D text actor".into());
        };
        // As undo does: the picture is about to be another.
        self.playing = false;
        self.cancel_gesture();
        let going = self.project.editor.step_is_open()
            && (self.text3d.run.as_ref()).is_some_and(|r| r.control == control && r.arid == arid);
        if !going {
            self.end_text3d_run();
        }
        let from = self.text3d.run.as_ref().map_or(arid, |r| r.from);
        let Some(env) = self.env.as_ref() else {
            return Err("Actors need the content library".into());
        };
        let frame = self.cursor().frame;
        let mut cmd = ActorCommand::new(env, scene, frame, op(from));
        let effect = match self.project.editor.amend(&mut cmd) {
            Ok(e) => e,
            Err(e) => return Err(e.to_string()),
        };
        let now = cmd.arid.unwrap_or(arid);
        self.status = cmd.op.label().to_string();
        drop(cmd);
        let behind = self.text3d.run.take().and_then(|r| r.behind);
        // Back to the first values leaves no step.
        self.text3d.run = self.project.editor.step_is_open().then_some(Run {
            control,
            from,
            arid: now,
            at: self.clock,
            touched: true,
            picture: None,
            behind,
        });
        self.follow_actor(arid, now);
        // Until the new picture is made, the actor in the old one is this one; its path
        // is the same whatever its text, so the track stays.
        for a in self.shown.iter_mut().flat_map(|s| &mut s.state.actors) {
            if a.arid == arid {
                a.arid = now;
            }
        }
        let was = (self.project.generation, scene, arid);
        self.changed(effect);
        if let Some(t) = self.track.as_mut().filter(|t| t.0 == was) {
            t.0 = (self.project.generation, scene, now);
        }
        self.text3d_sync();
        Ok(())
    }

    /// Actor `from` became `to` (`FChangeActrTdt`, or its undo): what names it follows.
    fn follow_actor(&mut self, from: i32, to: i32) {
        let follow = |a: &mut i32| {
            if *a == from {
                *a = to;
            }
        };
        self.selected.as_mut().map(follow);
        if let Some(p) = self.placing.as_mut() {
            follow(&mut p.0)
        }
        if let Some(p) = self.points.as_mut() {
            follow(&mut p.arid)
        }
        self.costume_set.0.as_mut().map(follow);
    }

    /// After undo or redo, from the scene's actors before it: the selection follows an
    /// actor whose only change is its arid (a 3-D text change undone or redone), which
    /// keeps its place among them.
    pub(crate) fn follow_history(&mut self, (scene, before): (Option<usize>, Vec<i32>)) {
        let now = self.scene_arids();
        if self.cursor().scene != scene || now.len() != before.len() {
            return;
        }
        let mut other = before.iter().zip(&now).filter(|(a, b)| a != b);
        if let (Some((&a, &b)), None) = (other.next(), other.next()) {
            self.follow_actor(a, b);
        }
    }

    /// The text field changed.
    pub(crate) fn text3d_typed(&mut self) {
        // Undo is the movie's (a run of typing is one step of it), not the field's.
        self.text3d.edit_text.clear_history();
        let text = self.text3d.edit_text.text.clone();
        let Some(current) = &self.text3d.current else {
            return;
        };
        self.text3d.problem = None;
        if text == current.text {
            return;
        }
        let problem = match text_problem(&text) {
            Some(p) => {
                // Typing all the same: the font's or shape's run is over.
                if self
                    .text3d
                    .run
                    .as_ref()
                    .is_some_and(|r| r.control != Control::Text)
                {
                    self.end_text3d_run();
                }
                Some(p)
            }
            None => self
                .text3d_change(Control::Text, |arid| ActorOp::EditText {
                    arid,
                    text: Some(text),
                    shape: None,
                    font: None,
                    material: None,
                })
                .err(),
        };
        self.text3d.problem = problem;
        if let Some(r) = &mut self.text3d.run {
            r.touched = true; // still typing
        }
    }

    /// The text field lost the keyboard: what can't be 3-D text goes from it.
    pub(crate) fn text3d_leave(&mut self) {
        self.end_text3d_run();
        if self.text3d_restore_field()
            && let Some(t) = &self.text3d.current
        {
            self.status = format!("The 3-D text is still \u{201c}{}\u{201d}", t.text);
        }
    }

    /// Undo, with text in the field that isn't on the stage: the last good text comes back
    /// to the field, whether or not its run is over, and the next undo takes the run back.
    /// Returns whether there was such text.
    pub(crate) fn text3d_undo_typing(&mut self) -> bool {
        self.text3d_sync();
        let undone = self.text3d_restore_field();
        if undone {
            self.status = "Undid the typing".into();
        }
        undone
    }

    /// The next (`d` 1) or previous font, passing over those without a character of the
    /// text.
    pub(crate) fn text3d_step_font(&mut self, d: isize) {
        self.text3d_sync();
        let Some(current) = self.text3d.current.clone() else {
            return;
        };
        if self.text3d_refuse_blank(&current, "font") {
            return;
        }
        let fonts = self.fonts();
        let n = fonts.len();
        let mut at = (fonts.iter().position(|(f, _)| *f == current.font)).unwrap_or(if d < 0 {
            0
        } else {
            n.saturating_sub(1)
        });
        let mut passed = String::new();
        for _ in 1..n.max(2) {
            at = step(at, n, d);
            let Some((font, name)) = fonts.get(at) else {
                return;
            };
            match self.text3d_change(Control::Font, |arid| ActorOp::EditText {
                arid,
                text: None,
                shape: None,
                font: Some(*font),
                material: None,
            }) {
                Ok(()) => break,
                Err(e) => passed = format!(" ({name}: {e})"),
            }
        }
        self.status = format!("Font{passed}");
    }

    /// A stored text of only spaces (no editor makes one) can't have another font or shape:
    /// `FChangeActrTdt` would delete the actor. Returns whether it is one, saying so.
    fn text3d_refuse_blank(&mut self, t: &TextTemplate, what: &str) -> bool {
        let blank = is_blank(&t.text);
        if blank {
            self.status =
                format!("This 3-D text is only spaces: type some text to change its {what}");
        }
        blank
    }

    /// The next or previous shape.
    pub(crate) fn text3d_step_shape(&mut self, d: isize) {
        self.text3d_sync();
        let Some(current) = self.text3d.current.clone() else {
            return;
        };
        if self.text3d_refuse_blank(&current, "shape") {
            return;
        }
        let shape = step(current.shape.max(0) as usize, SHAPE_COUNT as usize, d) as i32;
        if let Err(e) = self.text3d_change(Control::Shape, |arid| ActorOp::EditText {
            arid,
            text: None,
            shape: Some(shape),
            font: None,
            material: None,
        }) {
            self.status = format!("Shape: {e}");
        }
    }

    /// The run of changes is over: the next one is a step of its own.
    pub(crate) fn end_text3d_run(&mut self) {
        if self.text3d.run.take().is_some() {
            self.project.editor.end_step();
        }
    }

    /// [`Studio::present`], but while a slow movie's 3-D text is being changed only once
    /// the changes stop for a moment ([`SLOW_S`]): then when to look again instead.
    pub(crate) fn text3d_present(&mut self, now: f64) -> Result<bool, f64> {
        let fresh =
            |s: &Studio| (s.preview.as_ref()).is_some_and(|p| p.generation == s.project.generation);
        let current = fresh(self);
        if let Some(r) = self.text3d.run.as_mut()
            && !current
            && self.text3d.cost > SLOW_S
        {
            let due = (r.at + SETTLE_S).min(*r.behind.get_or_insert(now) + BEHIND_S);
            if now < due {
                return Err(due);
            }
            r.behind = None;
        }
        let t = mm_gui::rune::time::Instant::now();
        let changed = self.present();
        if !current && fresh(self) {
            self.text3d.cost = t.elapsed().as_secs_f64();
        }
        Ok(changed)
    }

    /// Keep the inspector up to date, and end a run of changes that paused or whose actor
    /// isn't selected any more. Returns when to look again.
    pub(crate) fn text3d_tick(&mut self, now: f64) -> Option<f64> {
        self.text3d_sync();
        let picture = self.preview.as_ref().map(|p| p.generation);
        let r = self.text3d.run.as_mut()?;
        if r.touched || r.picture != picture {
            r.at = now;
        }
        let made = std::mem::take(&mut r.touched);
        r.picture = picture;
        if self.selected != Some(r.arid)
            || !self.project.editor.step_is_open()
            || now - r.at >= PAUSE_S
        {
            self.end_text3d_run();
            return None;
        }
        // The change's picture is made in this tick: the pause counts from the next.
        Some(if made { now } else { r.at + PAUSE_S })
    }

    /// The actor browser's 3-D text section.
    pub(crate) fn text3d_add_section(&self, theme: &Theme) -> El {
        let fonts = self.fonts();
        if fonts.is_empty() {
            return col();
        }
        let font = self.text3d.font.min(fonts.len() - 1);
        let n = fonts.len();
        let chosen = self.tool == Tool::Place(Placing::Text3d);
        col()
            .w_full()
            .gap(6.0)
            .child(heading(theme, "3-D text"))
            .child(text_box(
                theme,
                "t3d-new-text",
                text_field(theme, "t3d-new-text", &self.text3d.text)
                    .on_edit(|s: &mut Studio| &mut s.text3d.text),
            ))
            .child(picker(
                theme,
                "t3d-new-font",
                format!("Font: {}", fonts[font].1),
                move |s: &mut Studio, d| s.text3d.font = step(font, n, d),
            ))
            .child(picker(
                theme,
                "t3d-new-shape",
                format!("Shape: {}", shape_name(self.text3d.shape)),
                |s: &mut Studio, d| {
                    s.text3d.shape = step(s.text3d.shape as usize, SHAPE_COUNT as usize, d) as i32
                },
            ))
            .child(row().gap(6.0).center_y().child(button(
                theme,
                "t3d-add",
                if chosen {
                    "Click the floor…"
                } else {
                    "Add 3-D text"
                },
                |s: &mut Studio| s.choose_text3d(),
            )))
            .child(
                caption(
                    theme,
                    format!(
                        "Up to {MAX_TEXT} characters. Choose its material with Materials… once \
                         it is on stage."
                    ),
                )
                .wrap(),
            )
    }

    /// The inspector's section for a selected 3-D text actor. Nothing in it is keyed by
    /// the actor: its arid changes as the text does, and the field keeps the keyboard.
    pub(crate) fn text3d_edit_section(&self, theme: &Theme, arid: i32) -> El {
        // Up to date since the last tick (`text3d_sync`), or read from the document.
        let synced = self.text3d.editing == Some(arid);
        let current = if synced {
            self.text3d.current.clone()
        } else {
            self.text3d_of(arid)
        };
        let Some(current) = current else {
            return col();
        };
        let font = self
            .fonts()
            .into_iter()
            .find(|(f, _)| *f == current.font)
            .map_or("not in the content".into(), |(_, name)| name);
        let unsynced = TextEdit::new(current.text.clone());
        let edit = if synced {
            &self.text3d.edit_text
        } else {
            &unsynced
        };
        let field = text_field(theme, "t3d-edit-text", edit)
            .on_edit(|s: &mut Studio| {
                s.text3d_sync();
                &mut s.text3d.edit_text
            })
            .on_input_change(|s: &mut Studio, _| s.text3d_typed())
            .on_input_key(|s: &mut Studio, e, _| {
                // The movie's undo and redo, which the field's typing is part of.
                let redo = match e.edit_command() {
                    _ if s.text3d.edit_text.is_composing() => return false,
                    Some('z') => e.mods.shift,
                    Some('y') => true,
                    _ => return false,
                };
                if redo {
                    s.redo()
                } else {
                    s.undo()
                }
                true
            })
            .on_submit(|_: &mut Studio, tx| tx.blur())
            .on_focus_change(|s: &mut Studio, focused, _| {
                if !focused {
                    s.text3d_leave();
                }
            });
        let mut c = col()
            .w_full()
            .gap(6.0)
            .child(heading(theme, "3-D text"))
            .child(text_box(theme, "t3d-edit-text", field));
        if let Some(p) = self.text3d.problem.as_ref().filter(|_| synced) {
            let hint = format!("Not on the stage yet: {p}");
            c = c.child(
                label(theme, hint.as_str())
                    .key("t3d-problem")
                    .role("status")
                    .label(hint.as_str())
                    .w_full()
                    .wrap(),
            );
        }
        c.child(picker(
            theme,
            "t3d-edit-font",
            format!("Font: {font}"),
            |s: &mut Studio, d| s.text3d_step_font(d),
        ))
        .child(picker(
            theme,
            "t3d-edit-shape",
            format!("Shape: {}", shape_name(current.shape)),
            |s: &mut Studio, d| s.text3d_step_shape(d),
        ))
        .child(
            caption(
                theme,
                "Changes show on the stage as you make them; Undo takes back a run of them. \
                 The actor is named after its text in the cast.",
            )
            .wrap(),
        )
    }
}

/// A one-line text field's input.
fn text_field(theme: &Theme, key: &str, edit: &TextEdit) -> El {
    text_input(edit, theme.body)
        .key(key)
        .w_full()
        .label("3-D text")
        .single_line()
        .color(theme.text)
}

/// The box round a [`text_field`].
fn text_box(theme: &Theme, key: &str, field: El) -> El {
    el().key(format!("{key}-box"))
        .w_full()
        .h(28.0)
        .px(8.0)
        .radius(6.0)
        .fill(theme.track)
        .center_y()
        .child(field)
}

/// `◀ name ▶`.
fn picker(
    theme: &Theme,
    key: &str,
    name: String,
    f: impl Fn(&mut Studio, isize) + Clone + 'static,
) -> El {
    let g = f.clone();
    row()
        .gap(6.0)
        .center_y()
        .child(button(
            theme,
            &format!("{key}-prev"),
            "◀",
            move |s: &mut Studio| f(s, -1),
        ))
        .child(label(theme, name).w(200.0))
        .child(button(
            theme,
            &format!("{key}-next"),
            "▶",
            move |s: &mut Studio| g(s, 1),
        ))
}

#[cfg(test)]
mod tests {
    //! A 3-D text session through the panel's handlers saves the same file, byte for
    //! byte, as the same `mm-edit` commands; what is one undo step and what isn't; what
    //! the stage shows meanwhile. Needs `MM_CONTENT_DIR`.

    use super::*;
    use crate::project::Project;
    use mm_content::Library;
    use mm_edit::{
        ActorCommand, ActorEnv, BackgroundInfo, Costume, Editor, MovieDoc, Place, SceneCommand,
    };
    use mm_gui::{Key, KeyEvent};

    impl Studio {
        /// Type into the 3-D text field: every character is a change, as Rune makes them.
        fn type3d(&mut self, what: &str) {
            for c in what.chars() {
                self.text3d_sync();
                self.text3d.edit_text.insert(c.encode_utf8(&mut [0; 4]));
                self.text3d_typed();
            }
        }

        /// Backspace `n` times.
        fn back3d(&mut self, n: usize) {
            for _ in 0..n {
                self.text3d_sync();
                let key = KeyEvent {
                    key: Key::Backspace,
                    mods: Default::default(),
                };
                self.text3d.edit_text.key(&key, None);
                self.text3d_typed();
            }
        }

        /// Select everything in the field and type over it.
        fn over3d(&mut self, what: &str) {
            self.text3d_sync();
            let n = self.text3d.edit_text.text.len();
            self.text3d.edit_text.set_selection(0, n);
            self.text3d.edit_text.insert(what);
            self.text3d_typed();
        }

        /// A tick at `now`, as far as 3-D text goes.
        fn tick3d(&mut self, now: f64) {
            self.clock = now;
            self.text3d_tick(now);
            self.present();
            self.text3d_tick(now);
        }

        fn saved(&self) -> Vec<u8> {
            self.project.save_bytes(self.lib.as_deref()).unwrap().0
        }

        fn steps(&self) -> usize {
            self.project.editor.undo_count()
        }

        /// The text, shape and font number of the selected actor on the stage (the
        /// picture's, not the document's).
        fn picture3d(&self) -> (String, i32) {
            let a = self.selected_frame().expect("on stage");
            let t = a.body.text.as_ref().expect("3-D text");
            (t.text.clone(), t.shape)
        }
    }

    /// A movie with "Hello" selected, saved (no unsaved changes).
    fn hello() -> Option<(Studio, i32)> {
        let Ok(lib) = Library::from_env() else {
            eprintln!("MM_CONTENT_DIR not set; skipping");
            return None;
        };
        let mut s = Studio::new(Some(lib), String::new());
        let bg = s.catalog.backgrounds[0].tag;
        s.add_scene(bg, 1);
        s.extend_scene();
        s.extend_scene();
        s.goto(0, 2);
        s.present();
        s.text3d.text = TextEdit::new("Hello".to_string());
        s.choose_text3d();
        s.click_stage(272.0, 250.0);
        let arid = s.selected.expect("placed and selected");
        s.project.editor.mark_saved();
        s.tick3d(1.0);
        assert!(!s.modified());
        Some((s, arid))
    }

    #[test]
    fn text3d_session_equals_commands() {
        let Ok(lib) = Library::from_env() else {
            eprintln!("MM_CONTENT_DIR not set; skipping");
            return;
        };
        let mut s = Studio::new(Some(lib), String::new());
        let lib = s.lib.clone().unwrap();
        let lib = &*lib;
        let bg = s.catalog.backgrounds[0].tag;
        s.add_scene(bg, 1);
        s.present();
        s.text3d.text = TextEdit::new("Hi there".to_string());
        s.text3d.shape = 1;
        s.text3d.font = 2;
        s.choose_text3d();
        s.click_stage(272.0, 250.0);
        let arid = s.selected.expect("placed and selected");
        let place = s.last_place.unwrap();
        let fonts = s.fonts();
        let material = s.catalog.materials[5].tag;
        s.set_material(material);
        s.present();
        // The inspector: the text retyped, then another shape and font.
        s.back3d(6);
        s.type3d("ya \u{3b1}");
        s.back3d(2);
        for _ in 0..5 {
            s.text3d_step_shape(1);
        }
        s.text3d_step_font(-1);
        let new = s.selected.expect("the changed actor stays selected");
        assert_eq!(new, arid + 3, "a new arid for each of the three steps");
        assert_eq!(s.actor_name(new), "Hiya");
        s.present();
        assert_eq!(s.picture3d(), ("Hiya".into(), 6));

        let env = ActorEnv::new(lib).unwrap();
        let mut ed = Editor::new(MovieDoc::new("").unwrap());
        ed.run(&mut SceneCommand::Add {
            at: 0,
            background: BackgroundInfo::from_library(lib, bg).unwrap(),
            camera: 1,
        })
        .unwrap();
        let edit = |arid, text: Option<&str>, shape, font| ActorOp::EditText {
            arid,
            text: text.map(str::to_string),
            shape,
            font,
            material: None,
        };
        let ops = [
            ActorOp::AddText {
                text: TextTemplate {
                    text: "Hi there".into(),
                    shape: 1,
                    font: fonts[2].0,
                },
                material: None,
                place,
            },
            ActorOp::Costume {
                arid,
                costume: Costume::Generic { set: 0, material },
            },
            edit(arid, Some("Hiya"), None, None),
            edit(arid + 1, None, Some(6), None),
            edit(arid + 2, None, None, Some(fonts[1].0)),
        ];
        for op in ops {
            ed.run(&mut ActorCommand::new(&env, 0, 1, op)).unwrap();
        }
        assert_eq!(s.steps(), ed.undo_count());
        let mine = s.saved();
        let mut q = Project::new_movie().unwrap();
        q.editor = ed;
        let (theirs, _) = q.save_bytes(Some(lib)).unwrap();
        assert!(mine == theirs, "the session's file differs from mm-edit's");
        let movie = std::sync::Arc::new(mm_movie::Movie::load_bytes(lib, mine).unwrap());
        let mut p = mm_movie::Player::new(movie, mm_movie::PlayerOptions::default());
        assert!(p.by_ref().count() > 0);
        assert!(p.warnings().is_empty(), "{:?}", p.warnings());
    }

    /// Typing shows at once and is one step, the selection following the actor through
    /// undo and redo; a pause starts another.
    #[test]
    fn typing_is_live_and_one_step() {
        let Some((mut s, arid)) = hello() else { return };
        let (n, start) = (s.steps(), s.saved());
        s.back3d(1);
        s.tick3d(1.1);
        assert_eq!(s.picture3d().0, "Hell");
        s.type3d("p!");
        s.tick3d(1.9);
        assert_eq!(s.picture3d().0, "Hellp!");
        s.tick3d(2.8); // 0.9 s: still going
        s.type3d("?");
        s.tick3d(3.0);
        assert_eq!((s.steps(), s.selected), (n + 1, Some(arid + 1)));
        assert!(s.modified());
        let typed = s.saved();
        s.tick3d(4.1); // a pause
        assert!(s.text3d.run.is_none());
        s.type3d("?");
        assert_eq!((s.steps(), s.selected), (n + 2, Some(arid + 2)));
        s.undo();
        assert_eq!(s.selected, Some(arid + 1));
        assert!(s.saved() == typed);
        s.undo();
        s.tick3d(4.2);
        assert_eq!((s.steps(), s.selected), (n, Some(arid)));
        assert!(s.saved() == start && !s.modified());
        assert_eq!(s.text3d.edit_text.text, "Hello", "the field follows");
        assert_eq!(s.picture3d().0, "Hello");
        s.redo();
        assert_eq!(s.selected, Some(arid + 1));
        assert!(s.saved() == typed);
        s.tick3d(4.3);
        assert_eq!(s.text3d.edit_text.text, "Hellp!?");
        // Typing goes on from there as a new step, and what was undone is gone.
        s.type3d("x");
        assert!(!s.project.editor.can_redo());
        assert_eq!(s.steps(), n + 2);
    }

    /// Nothing typed is lost, however many changes come between two ticks, and a slow
    /// picture is no pause.
    #[test]
    fn slow_ticks_lose_nothing() {
        let Some((mut s, _)) = hello() else { return };
        let n = s.steps();
        s.over3d("T");
        s.type3d("he quick brown fox");
        // The tick that makes the picture, which takes three seconds.
        s.clock = 1.5;
        s.text3d_tick(1.5);
        s.present();
        // The next, with nothing typed yet, doesn't take them for a pause.
        s.clock = 4.5;
        assert_eq!(s.text3d_tick(4.5), Some(4.5 + PAUSE_S));
        assert!(s.text3d.run.is_some());
        s.type3d(" jumps");
        s.tick3d(4.6);
        assert_eq!(s.picture3d().0, "The quick brown fox jumps");
        assert_eq!(s.text3d.edit_text.text, "The quick brown fox jumps");
        assert_eq!(s.steps(), n + 1, "one run");
        s.undo();
        assert!(!s.modified());
    }

    /// The font and shape of a stored text of only spaces don't delete its actor.
    #[test]
    fn blank_stored_text_stays() {
        let Some((s, arid)) = hello() else { return };
        // The same movie with spaces for the text.
        let mut bytes = s.saved();
        let mut found = 0;
        while let Some(i) = bytes.windows(5).position(|w| w == b"Hello") {
            bytes[i..i + 5].fill(b' ');
            found += 1;
        }
        assert!(found >= 2, "the TMPL's name and the TDT's: {found}");
        let mut s = Studio::new(s.lib.as_deref().cloned(), String::new());
        s.project = Project::open("x.3mm".into(), None, bytes).unwrap();
        s.goto(0, 2);
        s.present();
        s.selected = Some(arid);
        s.text3d_sync();
        eprintln!(
            "DBG {:?} {:?} {:?} {:?}",
            s.selected,
            s.scene_arids(),
            s.cursor(),
            s.project.doc().scene(0).map(|x| s
                .project
                .doc()
                .text_template_info(s.env.as_ref().unwrap(), &x.actors[0].actor.template))
        );
        assert_eq!(s.text3d.current.as_ref().unwrap().text, "     ");
        let start = s.saved();
        s.text3d_step_font(1);
        assert!(s.status.contains("only spaces"), "{}", s.status);
        s.text3d_step_shape(-1);
        assert!(s.status.contains("only spaces"), "{}", s.status);
        assert!(s.saved() == start && s.steps() == 0);
        assert_eq!(s.selected, Some(arid));
        // Text makes it an actor like any other.
        s.over3d("Hi");
        s.text3d_step_shape(1);
        assert_eq!(s.steps(), 2);
        s.present();
        assert_eq!(s.picture3d().0, "Hi");
    }

    /// The 3-D text of a movie just opened, in a scene nothing has changed yet.
    #[test]
    fn a_movie_just_opened() {
        let Some((s, arid)) = hello() else { return };
        let bytes = s.saved();
        let mut s = Studio::new(s.lib.as_deref().cloned(), String::new());
        s.project = Project::open("x.3mm".into(), None, bytes).unwrap();
        s.goto(0, 2);
        s.present();
        s.selected = Some(arid);
        s.tick3d(1.0);
        assert_eq!(s.text3d.edit_text.text, "Hello");
        assert!(!s.modified());
        s.type3d("!");
        s.tick3d(1.1);
        assert_eq!(s.picture3d().0, "Hello!");
        s.undo();
        s.tick3d(1.2);
        assert_eq!(s.text3d.edit_text.text, "Hello");
        assert_eq!(s.picture3d().0, "Hello");
        assert!(!s.modified());
    }

    /// The preview made after another shows what one made on its own does: every change of
    /// a run has the template number of the one before, with another text.
    #[test]
    fn the_preview_is_the_movie() {
        let Some((mut s, _)) = hello() else { return };
        let same = |s: &Studio| {
            let lib = s.lib.as_deref().unwrap();
            let bytes = s.project.doc().to_bytes(&Default::default()).unwrap();
            let alone = mm_movie::Movie::load_bytes(lib, bytes);
            let alone = alone.unwrap();
            let shown = &s.preview.as_ref().unwrap().movie;
            assert_eq!(shown.warnings, alone.warnings);
            let mut tags = Vec::new();
            for (a, b) in shown.scenes.iter().zip(&alone.scenes) {
                assert_eq!(a.bodies.len(), b.bodies.len());
                for (a, b) in a.bodies.iter().zip(&b.bodies) {
                    let (a, b) = (a.as_ref().unwrap(), b.as_ref().unwrap());
                    assert_eq!((a.tag, a.name()), (b.tag, b.name()));
                    assert_eq!(format!("{:?}", a.text), format!("{:?}", b.text));
                    let actions = |b: &mm_movie::Body| format!("{:?}", b.template.actions);
                    assert!(actions(a) == actions(b), "{}", a.name());
                    tags.push(a.tag);
                }
            }
            tags
        };
        let first = same(&s);
        let mut now = 1.0;
        let mut seen = Vec::new();
        for change in 0..12 {
            match change {
                0..4 => s.type3d(["a", "b", "c", "d"][change]),
                4..6 => s.back3d(1),
                6..8 => s.text3d_step_font(1),
                8..10 => s.text3d_step_shape(1),
                10 => s.undo(),
                _ => s.redo(),
            }
            now += 0.1;
            s.tick3d(now);
            seen.push(same(&s));
        }
        assert_ne!(seen[0], first);
        assert_eq!(seen[0], seen[3], "the number is used again");
    }

    /// The text, the font and the shape are steps of their own, however quickly they
    /// follow; each picker's clicks are one.
    #[test]
    fn each_control_is_a_step() {
        let Some((mut s, _)) = hello() else { return };
        let n = s.steps();
        let font = s.text3d.current.clone().unwrap().font;
        s.type3d("!!");
        s.text3d_step_shape(1);
        s.text3d_step_shape(1);
        assert_eq!(s.steps(), n + 2);
        s.text3d_step_font(1);
        s.text3d_step_font(1);
        assert_eq!(s.steps(), n + 3);
        s.type3d("!");
        assert_eq!(s.steps(), n + 4);
        s.tick3d(1.1);
        assert_eq!(s.picture3d(), ("Hello!!!".into(), 2));
        s.undo();
        s.undo();
        s.tick3d(1.2);
        let t = s.text3d.current.clone().unwrap();
        assert_eq!((t.text.as_str(), t.shape, t.font), ("Hello!!", 2, font));
        s.undo();
        s.tick3d(1.3);
        assert_eq!(s.picture3d(), ("Hello!!".into(), 0));
        s.undo();
        assert!(!s.modified());
    }

    /// Back at the first text (or shape): no step, nothing unsaved, and what could be
    /// redone still can be.
    #[test]
    fn back_to_the_start_is_no_step() {
        let Some((mut s, arid)) = hello() else { return };
        let n = s.steps();
        let start = s.saved();
        s.type3d("ab");
        s.back3d(2);
        assert_eq!((s.steps(), s.selected), (n, Some(arid)));
        assert!(!s.modified() && s.saved() == start);
        s.type3d("c");
        assert_eq!((s.steps(), s.selected), (n + 1, Some(arid + 1)));
        s.undo();
        for _ in 0..SHAPE_COUNT {
            s.text3d_step_shape(1);
        }
        assert_eq!((s.steps(), s.selected), (n, Some(arid)));
        assert!(!s.modified() && s.saved() == start);
        assert!(s.project.editor.can_redo());
    }

    /// Only spaces, characters 3D Movie Maker can't store and too many of them: the last
    /// good text stays on the stage and in the movie, with the reason; leaving the field
    /// puts it back there.
    #[test]
    fn text_that_cannot_be_shown() {
        let Some((mut s, arid)) = hello() else { return };
        let n = s.steps();
        let start = s.saved();
        for (text, why) in [
            ("", "Type some text"),
            ("   ", "Type some text"),
            ("\u{3b1}", "Windows-1252"),
            (&"x".repeat(51), "at most 50"),
        ] {
            s.over3d(text);
            s.tick3d(1.1);
            let p = s.text3d.problem.clone().unwrap_or_default();
            assert!(p.contains(why), "{text:?}: {p}");
            assert_eq!(s.text3d.edit_text.text, text, "the typing stays");
            assert_eq!(s.picture3d().0, "Hello");
            assert_eq!((s.steps(), s.selected), (n, Some(arid)));
            assert!(s.saved() == start && !s.modified());
            s.text3d_leave();
            assert_eq!(s.text3d.edit_text.text, "Hello");
            assert_eq!(s.text3d.problem, None);
        }
        // Over an empty field in one go, it is one change from "Hello".
        s.over3d("");
        s.type3d("Bye");
        assert_eq!((s.steps(), s.selected), (n + 1, Some(arid + 1)));
        assert_eq!(s.text3d.problem, None);
        // Undo takes back what isn't on the stage, then the run: while it goes on, and
        // after it has paused.
        for pause in [false, true] {
            s.over3d("");
            if pause {
                s.tick3d(5.0);
                s.tick3d(6.1);
            }
            assert_eq!(s.text3d.run.is_none(), pause);
            s.undo();
            assert_eq!(s.text3d.edit_text.text, "Bye", "{pause}");
            assert_eq!(s.text3d.problem, None);
            assert_eq!((s.steps(), s.selected), (n + 1, Some(arid + 1)));
            s.undo();
            s.text3d_sync();
            assert_eq!(s.text3d.edit_text.text, "Hello", "{pause}");
            assert_eq!((s.steps(), s.selected), (n, Some(arid)));
            assert!(s.saved() == start);
            s.over3d("Bye");
        }
        s.undo();
        s.text3d_sync();
        // Another control: the field goes back to the stage's text.
        s.over3d("");
        s.text3d_step_shape(1);
        assert_eq!(s.text3d.edit_text.text, "Hello");
        assert_eq!(s.text3d.problem, None);
    }

    /// A font without one of the text's characters is passed over, not got stuck at.
    #[test]
    fn fonts_without_a_character_are_passed_over() {
        let Some((mut s, _)) = hello() else { return };
        let n = s.fonts().len();
        let mut passed = 0;
        for c in (0x80u8..=0xff)
            .map(|b| mm_core::stn::decode_single_byte(&[b], mm_core::stn::Osk::SbWin))
        {
            s.over3d(&c);
            if s.text3d.problem.is_some() {
                continue;
            }
            let font = s.text3d.current.clone().unwrap().font;
            let mut seen = 1;
            loop {
                s.text3d_step_font(1);
                let t = s.text3d.current.clone().unwrap();
                assert_eq!(t.text, c);
                if t.font == font || seen > n {
                    break;
                }
                seen += 1;
            }
            assert!(seen <= n, "{c:?}");
            passed += n - seen;
        }
        eprintln!("{n} fonts; passed over {passed} times");
    }

    /// Saving in the middle saves what is shown; undo then is an unsaved change.
    #[test]
    fn save_mid_run() {
        let Some((mut s, arid)) = hello() else { return };
        let n = s.steps();
        s.type3d(" w");
        let dir = std::env::temp_dir().join(format!("movie-editor-live-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        #[cfg(not(target_arch = "wasm32"))]
        assert!(s.save_to(dir.join("a.3mm")));
        let file = std::fs::read(dir.join("a.3mm")).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        let (_, m) = mm_movie::MovieFile::from_bytes(file).unwrap();
        assert!(m.roll_call.iter().any(|e| e.name == "Hello w"));
        assert!(!s.modified());
        s.type3d("orld");
        assert_eq!(s.steps(), n + 2, "a step of its own after the save");
        s.undo();
        assert!(!s.modified());
        assert_eq!(s.actor_name(s.selected.unwrap()), "Hello w");
        s.undo();
        assert!(s.modified());
        assert_eq!(s.selected, Some(arid));
    }

    /// The caret and selection stay where they were through the changes of arid; after
    /// undo the caret is at the end of what changed.
    #[test]
    fn the_caret_stays() {
        let Some((mut s, _)) = hello() else { return };
        s.text3d_sync();
        s.text3d.edit_text.set_caret(2);
        s.type3d("XY");
        s.tick3d(1.1);
        assert_eq!(s.text3d.edit_text.text, "HeXYllo");
        assert_eq!(s.text3d.edit_text.range(), (4, 4));
        s.text3d.edit_text.set_selection(1, 3);
        s.tick3d(1.2);
        s.text3d_step_shape(1);
        s.tick3d(1.3);
        assert_eq!(s.text3d.edit_text.range(), (1, 3), "another control");
        // The field has no undo of its own to get out of step with the movie's.
        assert_eq!(s.text3d.edit_text.history_len(), (0, 0));
        s.undo();
        s.undo();
        s.tick3d(1.4);
        assert_eq!(s.text3d.edit_text.text, "Hello");
        assert_eq!(s.text3d.edit_text.range(), (2, 2));
    }

    /// What ends a run: going to another frame, another selection, playing, deleting
    /// (which deletes the actor as it is now), leaving the scene.
    #[test]
    fn what_ends_a_run() {
        let Some((mut s, _)) = hello() else { return };
        let n = s.steps();
        s.type3d("1");
        s.step_frame(1);
        s.tick3d(1.1);
        s.type3d("2");
        assert_eq!(s.steps(), n + 2);
        let arid = s.selected.unwrap();
        s.select_actor(arid);
        s.type3d("3");
        assert_eq!(s.steps(), n + 3);
        s.selected = None;
        s.tick3d(1.2);
        assert!(s.text3d.run.is_none() && !s.project.editor.step_is_open());
        s.selected = Some(s.scene_arids()[0]);
        s.type3d("4");
        s.toggle_play();
        assert!(s.playing && s.text3d.run.is_none());
        s.type3d("5");
        assert!(!s.playing, "typing stops playback");
        assert_eq!(s.steps(), n + 5);
        s.delete_actor();
        s.tick3d(1.3);
        assert!(s.scene_arids().is_empty() && s.text3d.run.is_none());
        assert_eq!(s.steps(), n + 6);
        s.undo();
        assert_eq!(s.actor_name(s.scene_arids()[0]), "Hello12345");
        // Deselected: undo doesn't select, and goes on working.
        s.undo();
        assert_eq!(s.actor_name(s.scene_arids()[0]), "Hello1234");
        // Another scene in the middle of a run.
        s.selected = Some(s.scene_arids()[0]);
        s.type3d("6");
        let steps = s.steps();
        let bg = s.catalog.backgrounds[1].tag;
        s.add_scene(bg, 0);
        s.tick3d(1.4);
        assert!(s.text3d.run.is_none() && s.text3d.editing.is_none());
        s.goto_scene(0);
        s.goto(0, 2);
        s.selected = Some(s.scene_arids()[0]);
        s.type3d("7");
        assert_eq!(s.steps(), steps + 2);
        s.delete_scene();
        s.tick3d(1.5);
        assert_eq!(s.scene_count(), 1);
        s.undo();
        assert_eq!(s.actor_name(s.scene_arids()[0]), "Hello123467");
    }

    /// A pasted actor waiting to be placed is still that after its text changed.
    #[test]
    fn what_names_the_actor_follows() {
        let Some((mut s, _)) = hello() else { return };
        s.copy(false, false);
        s.paste();
        let pasted = s.selected.unwrap();
        s.type3d("!");
        let now = s.selected.unwrap();
        assert_ne!(now, pasted);
        assert_eq!(s.placing.map(|p| p.0), Some(now));
        s.undo();
        assert_eq!(s.selected, Some(pasted));
        assert_eq!(s.placing.map(|p| p.0), Some(pasted));
    }

    /// Actor `arid` keeps its material, action and path, and its place among the actors.
    #[test]
    fn nothing_on_the_actor_is_lost() {
        let Some((mut s, _)) = hello() else { return };
        s.set_material(s.catalog.materials[5].tag);
        s.set_action(3);
        s.rotate(0.0, 45.0);
        let what = |s: &Studio| {
            let sc = s.project.doc().scene(0).unwrap();
            let i = sc.actor_index(s.selected.unwrap()).unwrap();
            let a = &sc.actors[i].actor;
            (
                i,
                a.events.clone(),
                a.route.clone(),
                a.first_frame,
                a.last_frame,
            )
        };
        let before = what(&s);
        s.type3d(" there");
        s.text3d_step_font(1);
        s.text3d_step_shape(1);
        assert_eq!(what(&s), before);
    }

    /// The actor's track doesn't depend on its text, so it isn't made again.
    #[test]
    fn the_track_is_the_same() {
        let Some((mut s, _)) = hello() else { return };
        s.set_action(3);
        s.present();
        s.type3d(" there");
        s.text3d_step_shape(4);
        let kept = s.track.clone().unwrap();
        s.present();
        assert_eq!(s.track.as_ref().unwrap().0, kept.0, "kept");
        assert!(!kept.1.is_empty());
        s.track = None;
        s.refresh_track();
        let made = s.track.clone().unwrap();
        assert_eq!(made.0, kept.0);
        assert_eq!(made.1, kept.1);
    }

    /// A movie whose picture is slow to make: typing isn't held up by it, the actor stays
    /// in the inspector meanwhile, and the stage catches up.
    #[test]
    fn slow_movies_settle_first() {
        let Some((mut s, _)) = hello() else { return };
        let tick = |s: &mut Studio, now: f64| {
            s.clock = now;
            s.text3d.cost = 0.5;
            s.text3d_tick(now);
            s.text3d_present(now).is_ok()
        };
        s.type3d(" t");
        assert!(!tick(&mut s, 2.0));
        assert_eq!(
            s.picture3d().0,
            "Hello",
            "the picture waits, the actor is there"
        );
        s.type3d("h");
        assert!(!tick(&mut s, 2.2));
        assert!(!tick(&mut s, 2.4));
        assert!(tick(&mut s, 2.46));
        assert_eq!(s.picture3d().0, "Hello th");
        // Typing on and on: not more than BEHIND_S behind.
        let mut now = 3.0;
        s.type3d("e");
        while !tick(&mut s, now) {
            now += 0.1;
            s.type3d("x");
            assert!(now < 5.0);
        }
        assert!((4.4..4.7).contains(&now), "{now}");
        // Anything else shows what there is at once.
        s.type3d("y");
        assert!(!tick(&mut s, now + 0.1));
        s.end_text3d_run();
        assert!(tick(&mut s, now + 0.11));
    }

    /// How long a change takes, on the movies (`.3mm`, or folders of them) named in
    /// `MM_LIVE_MOVIES`: `cargo test --release -p movie-editor live_timing -- --ignored
    /// --nocapture`.
    #[test]
    #[ignore = "a measurement; needs MM_LIVE_MOVIES"]
    fn live_timing() {
        use std::time::Instant;
        let Some(movies) = std::env::var_os("MM_LIVE_MOVIES") else {
            return;
        };
        let lib = Library::from_env().unwrap();
        for path in std::env::split_paths(&movies) {
            let mut s = Studio::new(Some(lib.clone()), String::new());
            let bytes = std::fs::read(&path).unwrap();
            let size = bytes.len();
            s.open_bytes_now("a.3mm".into(), None, bytes);
            // A new 3-D text actor in the middle scene's last frame.
            let scene = s.scene_count() / 2;
            s.goto_scene(scene);
            s.goto_last_frame();
            let t = s.new_text_template().unwrap();
            let Some(arid) = s.actor_op(ActorOp::AddText {
                text: t,
                material: None,
                place: Place::default(),
            }) else {
                eprintln!("{}: {}", path.display(), s.status);
                continue;
            };
            s.selected = Some(arid);
            s.tick3d(1.0);
            let ms = |t: Instant| t.elapsed().as_secs_f64() * 1e3;
            let (mut change, mut build, mut seek, mut draw) = (vec![], vec![], vec![], vec![]);
            for i in 0..12 {
                let t = Instant::now();
                s.type3d("a");
                change.push(ms(t));
                let t = Instant::now();
                s.refresh_preview();
                build.push(ms(t));
                let t = Instant::now();
                s.refresh_shown();
                seek.push(ms(t));
                let t = Instant::now();
                s.present();
                draw.push(ms(t));
                s.text3d_tick(1.1 + f64::from(i) * 0.1);
            }
            let mid = |v: &mut Vec<f64>| {
                v.sort_by(f64::total_cmp);
                v[v.len() / 2]
            };
            eprintln!(
                "{:>6} KB {:>3} scenes, {:>4} frames in: change {:6.2}  preview {:7.2}  \
                 frame {:6.2}  draw {:6.2} ms  {}",
                size >> 10,
                s.scene_count(),
                s.cursor().frame,
                mid(&mut change),
                mid(&mut build),
                mid(&mut seek),
                mid(&mut draw),
                path.file_name().unwrap().to_string_lossy()
            );
        }
    }
}
