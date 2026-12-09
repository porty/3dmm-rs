//! The library (left): what can be added to the movie, in tabs: actors and props (and the
//! cast), backgrounds (a new scene, or the scene's new background), sounds, and text (text
//! boxes and 3-D text). Each list has a filter. What is selected is edited in the inspector
//! (right).

use mm_gui::rune::{ScrollSpec, TextEdit, text_input};
use mm_gui::widgets::tabs;

use super::*;

/// The library's tabs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LibTab {
    Actors,
    Backgrounds,
    Sounds,
    Text,
}

impl LibTab {
    pub const ALL: [LibTab; 4] = [
        LibTab::Actors,
        LibTab::Backgrounds,
        LibTab::Sounds,
        LibTab::Text,
    ];

    /// The tab's key (scripts tap it) and its name.
    pub fn key_name(self) -> (&'static str, &'static str) {
        match self {
            LibTab::Actors => ("lib-actors", "Actors"),
            LibTab::Backgrounds => ("lib-backgrounds", "Backgrounds"),
            LibTab::Sounds => ("lib-sounds", "Sounds"),
            LibTab::Text => ("lib-text", "Text"),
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
        .h(30.0)
        .px(8.0)
        .gap(6.0)
        .radius(6.0)
        .fill(theme.track)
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
    /// Shows the library at `tab`.
    pub(crate) fn open_library(&mut self, tab: LibTab) {
        self.lib_tab = tab;
        if !self.layout.library {
            self.toggle_library();
        }
    }

    /// Whether the library shows tab `tab`.
    pub(crate) fn library_shows(&self, tab: LibTab) -> bool {
        self.layout.library && self.lib_tab == tab
    }

    pub(crate) fn library_panel(&self, theme: &Theme, width: f32) -> El {
        let items: Vec<(&str, &str)> = LibTab::ALL.iter().map(|t| t.key_name()).collect();
        let selected = LibTab::ALL
            .iter()
            .position(|t| *t == self.lib_tab)
            .unwrap_or(0);
        // The room inside the panel's padding.
        let inner = (width - 20.0).max(100.0);
        #[cfg_attr(not(target_arch = "wasm32"), allow(unused_mut))]
        let mut content = match self.lib_tab {
            LibTab::Actors => self.actors_tab(theme, inner),
            LibTab::Backgrounds => self.backgrounds_tab(theme, inner),
            LibTab::Sounds => self.sound_panel(theme),
            LibTab::Text => self.text_tab(theme),
        };
        // In a browser, before there is content: the ways to load it.
        #[cfg(target_arch = "wasm32")]
        if self.lib.is_none() {
            content = col().w_full().gap(8.0).child(
                self.web
                    .content
                    .view::<Studio>(theme, |s| &mut s.web.content),
            );
        }
        col()
            .key("library")
            .w(width)
            .h_full()
            .fill(theme.panel)
            .border(1.0, theme.panel_border)
            .child(tabs(
                theme,
                "library-tabs",
                &items,
                selected,
                |s: &mut Studio, i| s.lib_tab = LibTab::ALL[i],
            ))
            .child(
                col()
                    .key("library-scroll")
                    .w_full()
                    .grow(1.0)
                    .min_h(0.0)
                    .padding(10.0)
                    .gap(8.0)
                    .scroll(ScrollSpec::default())
                    .child(content),
            )
    }

    /// Picture tiles filling `width`: `(key, picture, caption, selected, pick)` each.
    fn grid(
        theme: &Theme,
        width: f32,
        ratio: f32,
        tiles: Vec<(String, Option<&Image>, String, bool, Pick)>,
    ) -> El {
        let gap = 4.0;
        let cols = (((width + gap) / (TILE.0 * 0.85 + 8.0 + gap)).floor() as usize).max(1);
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
    fn backgrounds_tab(&self, theme: &Theme, width: f32) -> El {
        if self.catalog.backgrounds.is_empty() {
            return caption(
                theme,
                "No backgrounds: load the 3D Movie Maker content first.",
            )
            .wrap();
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
                    button(theme, "bg-back", "◀ Backgrounds", |s: &mut Studio| {
                        s.bg_choice = None
                    }),
                    "Back to all the backgrounds",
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
        let tiles: Vec<_> = self
            .catalog
            .backgrounds
            .iter()
            .enumerate()
            .filter(|(_, b)| filter_keeps(&f, &b.name))
            .map(|(i, b)| {
                let tag = b.tag;
                let pick: Pick = std::rc::Rc::new(move |s: &mut Studio| s.choose_background(tag));
                (
                    format!("bg-{i}"),
                    b.image.as_ref(),
                    b.name.clone(),
                    self.scene_background() == Some(tag),
                    pick,
                )
            })
            .collect();
        let empty = tiles.is_empty();
        let mut c = col()
            .w_full()
            .gap(8.0)
            .child(filter_box(
                theme,
                "bg-filter",
                &self.bg_filter,
                "Filter backgrounds",
                |s| &mut s.bg_filter,
            ))
            .child(
                caption(
                    theme,
                    "Click a background to see its camera views and start a scene.",
                )
                .wrap(),
            )
            .child(Self::grid(theme, width, TILE.1 / TILE.0, tiles));
        if empty {
            c = c.child(caption(theme, "No background has that name."));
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
    fn actors_tab(&self, theme: &Theme, width: f32) -> El {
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
            "Filter actors and props",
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
            c = c.child(caption(theme, "Add a scene first (Backgrounds).").wrap());
        } else {
            c = c.child(caption(theme, "Click one, then click the floor on the stage.").wrap());
        }
        let ratio = TILE.1 / TILE.0;
        let mut any = false;
        for (prop, title) in [(false, "Actors"), (true, "Props")] {
            let tiles: Vec<_> = self
                .catalog
                .templates
                .iter()
                .enumerate()
                .filter(|(_, t)| t.prop == prop && filter_keeps(&f, &t.name))
                .map(|(i, t)| {
                    let tag = t.tag;
                    let pick: Pick = std::rc::Rc::new(move |s: &mut Studio| s.choose_template(tag));
                    (
                        format!("tmpl-{i}"),
                        t.image.as_ref(),
                        t.name.clone(),
                        chosen == Some(tag),
                        pick,
                    )
                })
                .collect();
            if !tiles.is_empty() {
                any = true;
                c = c
                    .child(heading(theme, title))
                    .child(Self::grid(theme, width, ratio, tiles));
            }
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
        // On the desktop: add a content pack (`mmactor import`) to the library.
        #[cfg(not(target_arch = "wasm32"))]
        {
            c = c.child(tip(
                mm_gui::files::open_folder_button(
                    theme,
                    "content-pack",
                    "Add content pack…",
                    "Add a content pack (a folder made by mmactor import)",
                    mm_content::memory::is_content_file,
                    |s: &mut Studio, r| s.add_content_pack(r),
                ),
                "Add the actors and props of a content pack (a folder made by mmactor import)",
                &[],
            ));
        }
        c
    }

    /// Text boxes (the two text tools) and 3-D text.
    fn text_tab(&self, theme: &Theme) -> El {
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
