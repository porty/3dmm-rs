//! The library (left): what can be added to the movie, in panels the rail (`rail`) opens:
//! actors and props (and the cast), sets (a background for a new scene, or the scene's new
//! one), sounds, text (text boxes and 3-D text), and the scene's camera views. The long lists
//! have a filter. What is selected is edited in the inspector (right).

use mm_gui::rune::{TextEdit, memo, text_input};

use super::*;

/// The library's panels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LibTab {
    Actors,
    Backgrounds,
    Sounds,
    Text,
    Camera,
}

impl LibTab {
    pub const ALL: [LibTab; 5] = [
        LibTab::Actors,
        LibTab::Backgrounds,
        LibTab::Sounds,
        LibTab::Text,
        LibTab::Camera,
    ];

    /// The key of its button in the rail (scripts tap it) and its name.
    pub fn key_name(self) -> (&'static str, &'static str) {
        match self {
            LibTab::Actors => ("lib-actors", "Actors"),
            LibTab::Backgrounds => ("lib-backgrounds", "Sets"),
            LibTab::Sounds => ("lib-sounds", "Sound"),
            LibTab::Text => ("lib-text", "Text"),
            LibTab::Camera => ("lib-camera", "Camera"),
        }
    }

    pub fn tip(self) -> &'static str {
        match self {
            LibTab::Actors => "Actors and props to put on the stage",
            LibTab::Backgrounds => "Backgrounds for a new scene, or for this one",
            LibTab::Sounds => "Sounds, music and speech",
            LibTab::Text => "Text boxes, credits and 3-D text",
            LibTab::Camera => "The scene's camera views",
        }
    }

    pub fn icon(self) -> &'static mm_gui::rune::Icon {
        match self {
            LibTab::Actors => &icons::PEOPLE,
            LibTab::Backgrounds => &icons::PICTURE,
            LibTab::Sounds => &icons::MUSIC,
            LibTab::Text => &icons::TEXT,
            LibTab::Camera => &icons::CAMERA,
        }
    }
}

/// Whether `name` is kept by the filter text `filter` (no filter keeps everything; case
/// is ignored).
pub fn filter_keeps(filter: &str, name: &str) -> bool {
    let f = filter.trim();
    f.is_empty() || name.to_lowercase().contains(&f.to_lowercase())
}

/// A one-line filter field.
pub fn filter_box(
    theme: &Theme,
    key: &str,
    edit: &TextEdit,
    placeholder: &str,
    get: fn(&mut Studio) -> &mut TextEdit,
) -> El {
    row()
        .key(format!("{key}-box").as_str())
        .w_full()
        .h(34.0)
        .px(9.0)
        .gap(6.0)
        .radius(7.0)
        .fill(theme.bg)
        .border(1.0, theme.panel_border)
        .center_y()
        .child(mm_gui::rune::icon(&icons::SEARCH, 16.0).color(theme.text_dim))
        .child(
            text_input(edit, theme.body)
                .key(key)
                .grow(1.0)
                .min_w(0.0)
                .label(placeholder)
                .single_line()
                .placeholder(placeholder, theme.text_dim)
                .color(theme.text)
                .on_edit(get),
        )
}

/// What a tile does when pressed.
pub type Pick = std::rc::Rc<dyn Fn(&mut Studio)>;

impl Studio {
    /// Picture tiles filling `width`: `(key, picture, caption, selected, pick)` each.
    fn grid(
        theme: &Theme,
        width: f32,
        ratio: f32,
        tiles: Vec<(String, Option<&Image>, String, bool, Pick)>,
    ) -> El {
        let gap = 4.0;
        // (At the panel's usual width, two.)
        let cols = (((width + gap) / (100.0 + 8.0 + gap)).floor() as usize).max(1);
        let w = ((width - gap * (cols - 1) as f32) / cols as f32 - 8.0)
            .floor()
            .max(40.0);
        let size = (w, (w * ratio).round());
        let mut out = col().w_full().gap(gap);
        let mut it = tiles.into_iter().peekable();
        while it.peek().is_some() {
            let mut r = row().gap(gap);
            for (key, img, cap, on, pick) in it.by_ref().take(cols) {
                r = r.child(tile(
                    theme,
                    &key,
                    img,
                    &cap,
                    on,
                    size,
                    move |s: &mut Studio| pick(s),
                ));
            }
            out = out.child(r);
        }
        out
    }

    /// The camera views of background `bkgd`, `current` marked; a click calls `on_pick`.
    pub(crate) fn camera_tiles(
        &self,
        theme: &Theme,
        prefix: &str,
        bkgd: &Tag,
        current: Option<i32>,
        width: f32,
        on_pick: fn(&mut Studio, i32),
    ) -> El {
        let cams = self.catalog.cameras_of(bkgd);
        let n = if cams.is_empty() {
            self.camera_count(bkgd)
        } else {
            cams.len()
        };
        let tiles = (0..n)
            .map(|i| {
                let img = cams
                    .iter()
                    .find(|c| c.index == i)
                    .and_then(|c| c.image.as_ref());
                let pick: Pick = std::rc::Rc::new(move |s: &mut Studio| on_pick(s, i as i32));
                (
                    format!("{prefix}-{i}"),
                    img,
                    format!("Camera {}", i + 1),
                    current == Some(i as i32),
                    pick,
                )
            })
            .collect();
        Self::grid(theme, width, TILE.1 / TILE.0, tiles)
    }

    /// Backgrounds: a click shows the background's camera views; a view adds a scene with
    /// it, or the background replaces the current scene's.
    pub(crate) fn backgrounds_tab(&self, theme: &Theme, width: f32) -> El {
        if self.catalog.backgrounds.is_empty() {
            return caption(theme, "No sets: load the 3D Movie Maker content first.").wrap();
        }
        // Step 2: the chosen background's camera views.
        if let Some(tag) = self.bg_choice {
            let name = self
                .catalog
                .background(&tag)
                .map_or_else(String::new, |b| b.name.clone());
            let mut c = col()
                .w_full()
                .gap(8.0)
                .child(row().w_full().gap(6.0).center_y().child(tip(
                    button(theme, "bg-back", "◀ Sets", |s: &mut Studio| {
                        s.bg_choice = None
                    }),
                    "Back to all the sets",
                    &[],
                )))
                .child(label(theme, name).font(theme.title))
                .child(caption(theme, "Click a camera view to add a new scene with it.").wrap())
                .child(
                    self.camera_tiles(theme, "cam", &tag, None, width, |s, cam| {
                        if let Some(tag) = s.bg_choice {
                            s.add_scene(tag, cam);
                        }
                    }),
                );
            if let Some(scene) = self.cursor().scene {
                c = c.child(tip(
                    button(
                        theme,
                        "bg-replace",
                        &format!("Use for scene {}", scene + 1),
                        |s: &mut Studio| {
                            if let Some(tag) = s.bg_choice {
                                s.replace_background(tag);
                            }
                        },
                    ),
                    "Replace the current scene's background (its sounds and camera changes \
                     go)",
                    &[],
                ));
            }
            return c;
        }
        let f = self.bg_filter.text.clone();
        let current = self.scene_background();
        let shown = || {
            (self.catalog.backgrounds.iter().enumerate()).filter(|(_, b)| filter_keeps(&f, &b.name))
        };
        let empty = shown().next().is_none();
        // (Many pictures: kept for as long as they are the same.)
        let version = (self.catalogs, &f, current, width.to_bits());
        let grid = memo("sets", version, || {
            let tiles = shown().map(|(i, b)| {
                let tag = b.tag;
                let pick: Pick = std::rc::Rc::new(move |s: &mut Studio| s.choose_background(tag));
                (
                    format!("bg-{i}"),
                    b.image.as_ref(),
                    b.name.clone(),
                    current == Some(tag),
                    pick,
                )
            });
            Self::grid(theme, width, TILE.1 / TILE.0, tiles.collect())
        });
        let mut c = col()
            .w_full()
            .gap(8.0)
            .child(filter_box(
                theme,
                "bg-filter",
                &self.bg_filter,
                "Find a set",
                |s| &mut s.bg_filter,
            ))
            .child(
                caption(
                    theme,
                    "A set is a scene's background. Click one to see its camera views and start a scene.",
                )
                .wrap(),
            )
            .child(grid);
        if empty {
            c = c.child(caption(theme, "No set has that name."));
        }
        c
    }

    /// A background was clicked: its camera views show (they are made now).
    pub(crate) fn choose_background(&mut self, tag: Tag) {
        self.bg_choice = Some(tag);
        if let Some(lib) = self.lib.clone() {
            let n = self.camera_count(&tag);
            self.catalog.cameras(&lib, &tag, n);
        }
    }

    /// Actors and props, and the cast: the movie's actors not in this scene.
    pub(crate) fn actors_tab(&self, theme: &Theme, width: f32) -> El {
        let chosen = match self.tool {
            Tool::Place(Placing::Template(t)) => Some(t),
            _ => None,
        };
        let cast_chosen = match self.tool {
            Tool::Place(Placing::Cast(a)) => Some(a),
            _ => None,
        };
        let f = self.actor_filter.text.clone();
        let mut c = col().w_full().gap(8.0).child(filter_box(
            theme,
            "actor-filter",
            &self.actor_filter,
            "Find an actor or prop",
            |s| &mut s.actor_filter,
        ));
        if self.catalog.templates.is_empty() {
            return c
                .child(caption(theme, "No actors: load the 3D Movie Maker content first.").wrap());
        }
        if chosen.is_some() || cast_chosen.is_some() {
            c = c
                .child(caption(theme, "Click the floor on the stage to place it, or:").wrap())
                .child(button(
                    theme,
                    "place-point",
                    "Place at the camera's spot",
                    |s: &mut Studio| s.place_at_point(),
                ));
        } else if self.cursor().scene.is_none() {
            c = c.child(caption(theme, "Add a scene first (Sets).").wrap());
        } else {
            c = c.child(caption(theme, "Click one, then click the floor on the stage.").wrap());
        }
        let ratio = TILE.1 / TILE.0;
        let mut any = false;
        for (prop, title) in [(false, "Actors"), (true, "Props")] {
            let shown = || {
                (self.catalog.templates.iter().enumerate())
                    .filter(|(_, t)| t.prop == prop && filter_keeps(&f, &t.name))
            };
            if shown().next().is_none() {
                continue;
            }
            any = true;
            // (Many pictures: kept for as long as they are the same.)
            let version = (self.catalogs, &f, chosen, width.to_bits());
            let grid = memo(title, version, || {
                let tiles = shown().map(|(i, t)| {
                    let tag = t.tag;
                    let pick: Pick = std::rc::Rc::new(move |s: &mut Studio| s.choose_template(tag));
                    (
                        format!("tmpl-{i}"),
                        t.image.as_ref(),
                        t.name.clone(),
                        chosen == Some(tag),
                        pick,
                    )
                });
                Self::grid(theme, width, ratio, tiles.collect())
            });
            c = c.child(heading(theme, title)).child(grid);
        }
        // The cast: the movie's actors (roll call, `BRWR`) not in this scene.
        let here = self.scene_arids();
        let cast: Vec<_> = self
            .project
            .doc()
            .roll_call()
            .iter()
            .filter(|e| !here.contains(&e.arid) && filter_keeps(&f, &e.name))
            .map(|e| {
                let arid = e.arid;
                let img = self
                    .catalog
                    .templates
                    .iter()
                    .find(|t| t.tag == e.template)
                    .and_then(|t| t.image.as_ref());
                let pick: Pick = std::rc::Rc::new(move |s: &mut Studio| s.choose_cast(arid));
                (
                    format!("cast-{arid}"),
                    img,
                    e.name.clone(),
                    cast_chosen == Some(arid),
                    pick,
                )
            })
            .collect();
        if !cast.is_empty() {
            any = true;
            c = c
                .child(heading(theme, "Cast (other scenes)"))
                .child(Self::grid(theme, width, ratio, cast));
        }
        if !any {
            c = c.child(caption(theme, "Nothing has that name."));
        }
        c
    }

    /// Text boxes (the two text tools) and 3-D text.
    pub(crate) fn text_tab(&self, theme: &Theme) -> El {
        col()
            .w_full()
            .gap(8.0)
            .child(heading(theme, "Text boxes"))
            .child(
                row()
                    .gap(6.0)
                    .child(tip(
                        toggle_button(
                            theme,
                            "lib-story",
                            "Story text",
                            self.tool == Tool::Text { story: true },
                            |s: &mut Studio| s.set_tool(Tool::Text { story: true }),
                        ),
                        "Drag a rectangle on the stage for a story text box",
                        &["T"],
                    ))
                    .child(tip(
                        toggle_button(
                            theme,
                            "lib-credits",
                            "Credits",
                            self.tool == Tool::Text { story: false },
                            |s: &mut Studio| s.set_tool(Tool::Text { story: false }),
                        ),
                        "Drag a rectangle on the stage for scrolling credits",
                        &["C"],
                    )),
            )
            .child(
                caption(
                    theme,
                    "Choose one, then drag a rectangle on the stage and type. Click a box to \
                     style it in the inspector.",
                )
                .wrap(),
            )
            .child(self.text3d_add_section(theme))
    }
}
