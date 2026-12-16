//! What to do next in a new movie, until the first walk is recorded: a set, a view, an
//! actor, where it stands, what it does, and the recording. One line at the place where
//! that is done; it can be put away, and never asks for anything.

use crate::look;

use super::*;

/// Where the line shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// In the library's panel, at this tab.
    Library(LibTab),
    Stage,
    /// By the button that records.
    Inspector,
}

impl Studio {
    /// What to do next and where, in a movie just begun.
    pub(crate) fn next_step(&self) -> Option<(Place, String)> {
        if !self.guide
            || self.lib.is_none()
            || self.playing
            || self.gesture_live()
            || self.editing.is_some()
        {
            return None;
        }
        let sets = Place::Library(LibTab::Backgrounds);
        if self.scene_count() == 0 {
            return Some(match self.bg_choice {
                None => (sets, "Choose a set for your first scene.".into()),
                Some(_) => (sets, "Now choose the view to see it from.".into()),
            });
        }
        let name = || match self.selected {
            Some(a) => self.actor_name(a),
            None => "the actor".into(),
        };
        Some(if matches!(self.tool, Tool::Place(_)) {
            (
                Place::Stage,
                "Click the floor where the actor is to stand.".into(),
            )
        } else if self.scene_arids().is_empty() {
            (
                Place::Library(LibTab::Actors),
                "Choose an actor to put on the stage.".into(),
            )
        } else if self.selected.is_none() {
            (Place::Stage, "Click the actor to select it.".into())
        } else if self.tool == Tool::Record {
            let text = format!("Hold the mouse on {} and drag to record its walk.", name());
            (Place::Stage, text)
        } else {
            let text = format!("Choose what {} does, then press Record.", name());
            (Place::Inspector, text)
        })
    }

    /// The line, if it belongs at `place` now. One for a panel that isn't open is on the
    /// stage, with a button that opens it.
    pub(crate) fn step_line(&self, theme: &Theme, place: Place) -> Option<El> {
        let (at, text) = self.next_step()?;
        let shows = match at {
            Place::Library(tab) => self.library_shows(tab),
            Place::Inspector => self.layout.inspector && self.panel == Panel::Inspector,
            Place::Stage => true,
        };
        let on_stage = !shows && self.scene_count() > 0;
        if place != if on_stage { Place::Stage } else { at } || !(shows || on_stage) {
            return None;
        }
        let words = mm_gui::text(text.clone())
            .font(look::STRONG)
            .color(theme.text);
        let words = match place {
            Place::Stage => words.max_lines(1).truncate().min_w(0.0),
            _ => words.wrap().w(0.0).grow(1.0).min_w(0.0),
        };
        let mut line = row()
            .key("next-step")
            .role("note")
            .label(text)
            .pl(10.0)
            .pr(2.0)
            .py(3.0)
            .gap(8.0)
            .radius(8.0)
            .center_y()
            .fill(look::rail_on())
            .border(1.0, theme.accent.alpha(0.45))
            .child(words);
        if on_stage {
            line = line.child(button(
                theme,
                "next-step-show",
                "Show",
                move |s: &mut Studio| match at {
                    Place::Library(tab) => s.open_library(tab),
                    _ => {
                        s.panel = Panel::Inspector;
                        s.layout.inspector = true;
                        s.remember();
                    }
                },
            ));
        }
        Some(
            line.child(
                icon_button(
                    theme,
                    "next-step-close",
                    &icons::CLOSE,
                    "No more hints for this movie",
                    &[],
                    false,
                    |s: &mut Studio| s.guide = false,
                )
                .size(26.0, 26.0),
            ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preview_tests::{name_of, rect};
    use crate::scene_time::tests::{click, settle, window};
    use crate::tool_tests::{at, down, drag, plane, setup, up};

    /// From nothing to the first walk, each line where its step is done.
    #[test]
    fn the_first_walk() {
        for size in [(1440.0, 900.0), (900.0, 600.0)] {
            let Some((mut s, ..)) = setup() else { return };
            s.new_movie();
            s.fit.set(look::Fit {
                w: size.0,
                h: size.1,
            });
            let narrow = size.0 < 1000.0;
            let mut rt = window(s, size);
            let inside = |rt: &_, outer: &str| {
                let (a, b) = (rect(rt, "next-step"), rect(rt, outer));
                assert!(
                    a[0] >= b[0] - 1.0
                        && a[0] + a[2] <= b[0] + b[2] + 1.0
                        && a[1] >= b[1] - 1.0
                        && a[1] + a[3] <= b[1] + b[3] + 1.0,
                    "{a:?} in {outer} {b:?} at {size:?}"
                );
            };
            if narrow {
                // The card on the empty stage says it.
                assert!(rt.presented("next-step").is_none());
            }
            click(&mut rt, "empty-new-scene");
            assert!(name_of(&rt, "next-step").contains("set"));
            inside(&rt, "library");
            click(&mut rt, "bg-0");
            assert!(name_of(&rt, "next-step").contains("view"));
            click(&mut rt, "cam-0");
            assert_eq!(rt.state.scene_count(), 1);
            if narrow {
                // Over the stage it has closed: the line there opens the next panel.
                inside(&rt, "stage-box");
                click(&mut rt, "next-step-show");
            }
            assert!(rt.state.library_shows(LibTab::Actors));
            assert!(name_of(&rt, "next-step").contains("actor"));
            inside(&rt, "library");
            let t = rt.state.catalog.templates.iter().position(|t| !t.prop);
            let tag = rt.state.catalog.templates[t.unwrap()].tag;
            rt.update(move |s, _| s.choose_template(tag));
            settle(&mut rt);
            assert!(name_of(&rt, "next-step").contains("floor"));
            inside(&rt, "stage-box");
            rt.update(|s, _| {
                // (A text box selected before gives way to the new actor.)
                s.selected_text = Some(0);
                s.click_stage(272.0, 250.0);
                assert!(s.selected.is_some() && s.selected_text.is_none());
                s.present();
            });
            settle(&mut rt);
            inside(&rt, "inspector");
            click(&mut rt, "action-record");
            assert!(name_of(&rt, "next-step").contains("drag"));
            inside(&rt, "stage-box");
            rt.update(|s, _| {
                plane(s);
                let t0 = s.clock + 1.0;
                down(s, 272.0, 250.0, at(t0));
                for k in 1..40 {
                    let t = t0 + f64::from(k) / 30.0;
                    drag(s, 272.0 + 2.0 * k as f32, 250.0, at(t));
                    s.gesture_tick(t);
                }
                up(s, at(t0 + 1.4));
            });
            settle(&mut rt);
            assert!(rt.presented("next-step").is_none());
            assert!(!rt.state.guide);
            // (Also with the recording undone: it is known now.)
            rt.update(|s, _| s.undo());
            settle(&mut rt);
            assert!(rt.presented("next-step").is_none());
        }
    }

    /// It can be put away, and an opened movie has none.
    #[test]
    fn no_more_of_it() {
        let Some((mut s, ..)) = setup() else { return };
        s.new_movie();
        let mut rt = window(s, (1440.0, 900.0));
        click(&mut rt, "empty-new-scene");
        click(&mut rt, "next-step-close");
        assert!(rt.presented("next-step").is_none());
        let Some((s, ..)) = crate::scene_time::tests::busy() else {
            return;
        };
        let p = project::Project::new_movie().unwrap();
        let mut s = s;
        let old = std::mem::replace(&mut s.project, p);
        s.replace_project(old);
        assert!(!s.guide && s.next_step().is_none());
    }
}
