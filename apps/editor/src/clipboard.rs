//! Cut, copy and paste (`MVU::FCmdClip`, `FDoClip`): Ctrl+X, Ctrl+C and Ctrl+V on the
//! selected text box, else the selected actor (Shift: everything after the frame, not
//! only this entrance), else the current scene; "Copy path" takes only the actor's path
//! (`toolCopyRte`), which pastes onto the selected actor. The clipboard is the app's own
//! (on the web too): a clip carries the sounds and 3-D text it needs, so it pastes into
//! another movie opened later. A pasted actor stands at the camera's placement point,
//! and dragging it there with Select places it as retail's place tool does
//! (`MVU::_PositionActr`: the whole path moves and the actor turns towards the drag).

use mm_edit::{Clip, CutCommand, CutWhat, PasteCommand, Pasted};

use crate::{Panel, Studio, Tool};

impl Studio {
    /// Ctrl+C (`cut` false) or Ctrl+X: the selected text box, actor or the scene.
    pub(crate) fn copy(&mut self, cut: bool, whole: bool) {
        if cut && self.selected_text.is_some() {
            // The box goes: its typing ends first (as Delete does), so the field isn't
            // left editing the box that takes its number.
            self.end_text_edit();
        }
        self.commit_text();
        let Some(scene) = self.cursor().scene else {
            self.status = "Nothing to copy: the movie has no scene".into();
            return;
        };
        let frame = self.cursor().frame;
        let what = if let Some(t) = self.selected_text {
            CutWhat::TextBox(t)
        } else if let Some(arid) = self.selected {
            CutWhat::Actor { arid, all: whole }
        } else {
            CutWhat::Scene
        };
        let verb = if cut { "Cut" } else { "Copied" };
        let clip = if cut {
            let mut cmd = CutCommand::new(self.env.as_ref(), scene, frame, what);
            match self.project.editor.run(&mut cmd) {
                Ok(e) => {
                    let clip = cmd.clip.take();
                    drop(cmd);
                    self.changed(e);
                    clip
                }
                Err(e) => {
                    self.status = format!("Cut: {e}");
                    return;
                }
            }
        } else {
            let doc = self.project.doc();
            let r = match what {
                CutWhat::TextBox(t) => doc.copy_text_box(scene, t),
                CutWhat::Actor { arid, all } => match self.env.as_ref() {
                    Some(env) => doc.copy_actor(env, scene, frame, arid, all, false),
                    None => {
                        self.status = "Actors need the content library".into();
                        return;
                    }
                },
                CutWhat::Scene => doc.copy_scene(self.env.as_ref(), scene),
            };
            match r {
                Ok(c) => Some(c),
                Err(e) => {
                    self.status = format!("Copy: {e}");
                    return;
                }
            }
        };
        if let Some(c) = clip {
            self.status = format!("{verb} the {}", c.kind());
            self.clipboard = Some(c);
        }
        if cut {
            if matches!(what, CutWhat::TextBox(_)) {
                self.selected_text = None;
            }
            self.check_selection();
        }
    }

    /// "Copy path": the selected actor's path from this frame (`FCopyRte`).
    pub(crate) fn copy_path(&mut self, whole: bool) {
        let (Some(scene), Some(arid), Some(env)) =
            (self.cursor().scene, self.selected, self.env.as_ref())
        else {
            self.status = "Select an actor to copy its path".into();
            return;
        };
        let frame = self.cursor().frame;
        match self
            .project
            .doc()
            .copy_actor(env, scene, frame, arid, whole, true)
        {
            Ok(c) => {
                self.status = "Copied the path: select an actor and paste (Ctrl+V)".into();
                self.clipboard = Some(c);
            }
            Err(e) => self.status = format!("Copy path: {e}"),
        }
    }

    /// Ctrl+V: an actor or text box at this frame, a path onto the selected actor, a
    /// scene after the current one.
    pub(crate) fn paste(&mut self) {
        self.commit_text();
        let Some(clip) = self.clipboard.clone() else {
            self.status = "The clipboard is empty".into();
            return;
        };
        let is_scene = matches!(clip, Clip::Scene(_));
        let (scene, frame) = match (self.cursor().scene, is_scene) {
            (Some(s), true) => (s + 1, 0),
            (None, true) => (0, 0),
            (Some(s), false) => (s, self.cursor().frame),
            (None, false) => {
                self.status = "Add a scene to paste into".into();
                return;
            }
        };
        let mut cmd = PasteCommand::new(self.env.as_ref(), scene, frame, clip);
        cmd.onto = self.selected;
        match self.project.editor.run(&mut cmd) {
            Ok(e) => {
                let pasted = cmd.pasted;
                drop(cmd);
                self.changed(e);
                match pasted {
                    Some(Pasted::Actor(arid)) => {
                        self.selected = Some(arid);
                        self.selected_text = None;
                        self.placing = Some((arid, scene, frame));
                        self.tool = Tool::Select;
                        self.action.disarm();
                        self.panel = Panel::Inspector;
                        self.status =
                            format!("Pasted {}: drag it to place it", self.actor_name(arid));
                    }
                    Some(Pasted::Path(arid)) => {
                        self.status = format!("Pasted the path onto {}", self.actor_name(arid));
                    }
                    Some(Pasted::TextBox(t)) => {
                        self.selected = None;
                        self.select_text(t);
                        self.status = "Pasted the text box".into();
                    }
                    Some(Pasted::Scene(i)) => {
                        self.status = format!("Pasted the scene as scene {}", i + 1);
                    }
                    None => {}
                }
            }
            Err(e) => self.status = format!("Paste: {e}"),
        }
    }
}
