//! 3-D text (milestone M10), as the Studio's 3-D text easel (`ESLT`): in the actor
//! browser, the text, font and shape of a new 3-D text actor, placed with a click on the
//! floor like any actor (`MVIE::FInsTdt`); in the inspector of a selected 3-D text
//! actor, its text, font and shape changed in one step (`MVIE::FChangeActrTdt`, which
//! gives the actor a new roll-call entry and arid). Its material is the Materials
//! browser's, on body part set 0, as the easel's colour browser sets it
//! (`FSetCostumeCore`).

use mm_core::Tag;
use mm_edit::ActorOp;
use mm_edit::text3d::{MAX_TEXT, SHAPE_COUNT, TextTemplate};
use mm_gui::rune::{TextEdit, text_input};
use mm_gui::widgets::{button, caption, heading, label};
use mm_gui::{El, Theme, col, el, row};
use mm_movie::tdt::SHAPE_NAMES;

use crate::{Placing, Studio, Tool};

/// The easel's settings: the new actor's, and the draft for the selected one.
pub struct Text3dUi {
    /// The text of a new actor (the Studio starts with the product's name).
    pub text: TextEdit,
    pub shape: i32,
    /// Index into [`Studio::fonts`].
    pub font: usize,
    /// The selected actor the draft below was loaded from.
    pub editing: Option<i32>,
    pub edit_text: TextEdit,
    pub edit_shape: i32,
    pub edit_font: usize,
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
            edit_shape: 0,
            edit_font: 0,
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
        let s = doc.scene(self.cursor().scene?)?;
        let a = &s.actors[s.actor_index(arid)?];
        doc.text_template_info(env, &a.actor.template).ok()
    }

    /// Load the draft from the selected actor unless it is already its.
    fn text3d_sync(&mut self, arid: i32) {
        if self.text3d.editing == Some(arid) {
            return;
        }
        let Some(t) = self.text3d_of(arid) else {
            return;
        };
        let fonts = self.fonts();
        self.text3d.edit_text = TextEdit::new(t.text);
        self.text3d.edit_shape = t.shape;
        self.text3d.edit_font = fonts.iter().position(|(f, _)| *f == t.font).unwrap_or(0);
        self.text3d.editing = Some(arid);
    }

    /// The easel's OK on the selected actor: `ActorOp::EditText` with the draft. The
    /// actor gets a new arid when the text, shape or font changed.
    pub(crate) fn apply_text3d(&mut self, arid: i32) {
        self.text3d_sync(arid);
        let fonts = self.fonts();
        let font = fonts.get(self.text3d.edit_font).map(|f| f.0);
        let op = ActorOp::EditText {
            arid,
            text: Some(self.text3d.edit_text.text.clone()),
            shape: Some(self.text3d.edit_shape),
            font,
            material: None,
        };
        self.text3d.editing = None;
        if let Some(new) = self.actor_op(op) {
            if self.scene_arids().contains(&new) {
                self.selected = Some(new);
            }
            self.check_selection();
        }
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
                &self.text3d.text,
                |s: &mut Studio| &mut s.text3d.text,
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

    /// The inspector's section for a selected 3-D text actor.
    pub(crate) fn text3d_edit_section(&self, theme: &Theme, arid: i32) -> El {
        let Some(cur) = self.text3d_of(arid) else {
            return col();
        };
        let fonts = self.fonts();
        let n = fonts.len().max(1);
        let draft = self.text3d.editing == Some(arid);
        let (shape, font) = if draft {
            (self.text3d.edit_shape, self.text3d.edit_font)
        } else {
            (
                cur.shape,
                fonts.iter().position(|(f, _)| *f == cur.font).unwrap_or(0),
            )
        };
        let font_name = fonts.get(font).map_or("?", |f| f.1.as_str()).to_string();
        // The actor's text until the first edit loads the draft (`text3d_sync`).
        let current = TextEdit::new(cur.text.clone());
        let field = text_box(
            theme,
            "t3d-edit-text",
            if draft {
                &self.text3d.edit_text
            } else {
                &current
            },
            move |s: &mut Studio| {
                s.text3d_sync(arid);
                &mut s.text3d.edit_text
            },
        );
        col()
            .w_full()
            .gap(6.0)
            .child(heading(theme, "3-D text"))
            .child(field)
            .child(picker(
                theme,
                "t3d-edit-font",
                format!("Font: {font_name}"),
                move |s: &mut Studio, d| {
                    s.text3d_sync(arid);
                    s.text3d.edit_font = step(s.text3d.edit_font, n, d);
                },
            ))
            .child(picker(
                theme,
                "t3d-edit-shape",
                format!("Shape: {}", shape_name(shape)),
                move |s: &mut Studio, d| {
                    s.text3d_sync(arid);
                    s.text3d.edit_shape =
                        step(s.text3d.edit_shape as usize, SHAPE_COUNT as usize, d) as i32;
                },
            ))
            .child(
                row()
                    .gap(6.0)
                    .child(button(
                        theme,
                        "t3d-apply",
                        "Change text",
                        move |s: &mut Studio| s.apply_text3d(arid),
                    ))
                    .child(button(theme, "t3d-revert", "Revert", |s: &mut Studio| {
                        s.text3d.editing = None
                    })),
            )
            .child(
                caption(
                    theme,
                    "Changing the text, font or shape makes it a new cast member; only spaces \
                     delete it.",
                )
                .wrap(),
            )
    }
}

/// A one-line text field.
fn text_box(
    theme: &Theme,
    key: &str,
    edit: &TextEdit,
    get: impl Fn(&mut Studio) -> &mut TextEdit + 'static,
) -> El {
    el().key(format!("{key}-box"))
        .w_full()
        .h(28.0)
        .px(8.0)
        .radius(6.0)
        .fill(theme.track)
        .center_y()
        .child(
            text_input(edit, theme.body)
                .key(key)
                .w_full()
                .label("3-D text")
                .single_line()
                .color(theme.text)
                .on_edit(get),
        )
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
    //! byte, as the same `mm-edit` commands. Needs `MM_CONTENT_DIR`.

    use super::*;
    use crate::project::Project;
    use mm_content::Library;
    use mm_edit::{
        ActorCommand, ActorEnv, BackgroundInfo, Costume, Editor, MovieDoc, SceneCommand,
    };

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
        // The inspector: change the text and the shape.
        s.text3d_sync(arid);
        s.text3d.edit_text = TextEdit::new("Bye".to_string());
        s.text3d.edit_shape = 6;
        s.apply_text3d(arid);
        let new = s.selected.expect("the changed actor stays selected");
        assert_ne!(new, arid);
        assert_eq!(s.actor_name(new), "Bye");
        s.present();

        let env = ActorEnv::new(lib).unwrap();
        let mut ed = Editor::new(MovieDoc::new("").unwrap());
        ed.run(&mut SceneCommand::Add {
            at: 0,
            background: BackgroundInfo::from_library(lib, bg).unwrap(),
            camera: 1,
        })
        .unwrap();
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
            ActorOp::EditText {
                arid,
                text: Some("Bye".into()),
                shape: Some(6),
                font: Some(fonts[2].0),
                material: None,
            },
        ];
        for op in ops {
            ed.run(&mut ActorCommand::new(&env, 0, 1, op)).unwrap();
        }
        let (mine, _) = s.project.save_bytes(Some(lib)).unwrap();
        let mut q = Project::new_movie().unwrap();
        q.editor = ed;
        let (theirs, _) = q.save_bytes(Some(lib)).unwrap();
        assert!(mine == theirs, "the session's file differs from mm-edit's");
        let movie = std::sync::Arc::new(mm_movie::Movie::load_bytes(lib, mine).unwrap());
        let mut p = mm_movie::Player::new(movie, mm_movie::PlayerOptions::default());
        assert!(p.by_ref().count() > 0);
        assert!(p.warnings().is_empty(), "{:?}", p.warnings());
    }
}
