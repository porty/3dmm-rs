//! The movie's scenes: the picker by the timeline, and the panel with their thumbnails where
//! they are added, copied, moved, deleted, and given another set or transition.

use mm_gui::rune::{ScrollSpec, icon};
use mm_gui::text;
use mm_gui::widgets::{menu_choice, small_icon_button};

use crate::look;

use super::*;

/// Scene thumbnails (`THUM` is 144 × 81).
const THUMB: (f32, f32) = (112.0, 63.0);

impl Studio {
    /// The name of scene `i` (its background's, mostly).
    fn scene_name_of(&self, i: usize) -> String {
        let info = self.project.doc().scene_info(i);
        info.map(|s| s.name.trim().to_string()).unwrap_or_default()
    }

    pub(crate) fn scene_name(&self) -> String {
        let here = self.cursor().scene;
        here.map_or_else(String::new, |i| self.scene_name_of(i))
    }

    /// Which scene this is, and the way to the others.
    pub(crate) fn scene_pick(&self, theme: &Theme, h: f32) -> El {
        let i = self.cursor().scene.map_or(0, |i| i + 1);
        let name = format!("Scene {i} / {}", self.scene_count());
        let open = self.menu == Some(Menu::Scenes);
        row()
            .key("scene-pick")
            .role("button")
            .label(format!(
                "Scene {i} of {}: go to another",
                self.scene_count()
            ))
            .help("Go to another scene")
            .help_keys(["Page Up", "Page Down"])
            .help_side(Side::Top)
            .has_popup(mm_gui::rune::HasPopup::Menu)
            .expanded(open)
            .h(h)
            .px(10.0)
            .gap(6.0)
            .radius(8.0)
            .center_y()
            .fill(if open { theme.hover } else { theme.track })
            .hover_fill(theme.hover)
            .press_fill(theme.press)
            .cursor(mm_gui::rune::Cursor::Pointer)
            .focusable(true)
            .keyboard_focus_only()
            .on_press(|s: &mut Studio| s.toggle_menu(Menu::Scenes))
            .child(icon(&icons::LAYERS, 18.0).color(theme.text_dim))
            .child(text(name).font(look::STRONG).color(theme.text).max_lines(1))
            .child(icon(&icons::CHEVRON_DOWN, 16.0).color(theme.text_dim))
    }

    /// The picker's items: the scenes, and the ways to add and change them.
    pub(crate) fn scene_items(&self, theme: &Theme) -> Vec<El> {
        let here = self.cursor().scene;
        let mut list = col().key("scene-items").w_full().gap(1.0);
        for i in 0..self.scene_count() {
            list = list.child(menu_choice(
                theme,
                &format!("scene-item-{i}"),
                &format!("{}. {}", i + 1, self.scene_name_of(i)),
                "",
                here == Some(i),
                move |s: &mut Studio, _| {
                    s.menu = None;
                    s.goto_scene(i);
                },
            ));
        }
        vec![
            col()
                .w_full()
                .max_h(280.0)
                .scroll(ScrollSpec::default())
                .child(list),
            el().w_full().h(1.0).my(3.0).fill(theme.panel_border),
            menu_item(
                theme,
                "scene-item-add",
                "Add a scene…",
                "",
                None,
                |s: &mut Studio, _| {
                    s.menu = None;
                    s.ask_new_scene();
                },
            ),
            menu_item(
                theme,
                "scene-item-all",
                "All scenes…",
                "",
                None,
                |s: &mut Studio, _| {
                    s.menu = None;
                    s.scenes_open = true;
                },
            ),
        ]
    }

    /// Choosing a new scene's set: the library's Sets panel.
    pub(crate) fn ask_new_scene(&mut self) {
        self.set_tool(Tool::Select);
        self.bg_choice = None;
        self.open_library(LibTab::Backgrounds);
        self.status = "Click a set, then a camera view, to add a scene".into();
    }

    /// The scenes' panel, under the top bar's button.
    pub(crate) fn scenes_panel(&self, theme: &Theme, window_w: f32) -> El {
        let cur = self.cursor().scene;
        let n = self.scene_count();
        let mut tiles = row().key("scene-strip").w_full().flex_wrap().gap(6.0);
        for i in 0..n {
            let caption = format!("{}. {}", i + 1, self.scene_name_of(i));
            let img = self.thumbs.get(i).and_then(|t| t.0.as_ref());
            tiles = tiles.child(
                tile(
                    theme,
                    &format!("scene-{i}"),
                    img,
                    &caption,
                    cur == Some(i),
                    THUMB,
                    move |s: &mut Studio| s.goto_scene(i),
                )
                .help(caption.as_str())
                .on_secondary_press(move |s: &mut Studio, _, _| {
                    if s.cursor().scene != Some(i) {
                        s.goto_scene(i);
                    }
                    s.menu = Some(Menu::Scene(i));
                }),
            );
        }
        tiles = tiles.child(
            col()
                .key("scene-add")
                .role("button")
                .label("Add a scene")
                .help("Add a scene: choose a set and a camera view")
                .w(THUMB.0 + 8.0)
                .h(THUMB.1 + 26.0)
                .gap(4.0)
                .radius(6.0)
                .center()
                .border(1.5, theme.panel_border)
                .border_dash(5.0, 4.0)
                .hover_fill(theme.hover)
                .cursor(mm_gui::rune::Cursor::Pointer)
                .on_press(|s: &mut Studio| {
                    s.scenes_open = false;
                    s.ask_new_scene();
                })
                .focusable(true)
                .keyboard_focus_only()
                .child(icon(&icons::PLUS, 22.0).color(theme.text_dim))
                .child(caption(theme, "Add scene")),
        );
        let mut c = col()
            .key("scenes-panel")
            .role("region")
            .label("Scenes")
            .w((window_w - 24.0).min(532.0))
            .max_h((self.fit().h - self.fit().header() - 24.0).max(200.0))
            .padding(14.0)
            .gap(10.0)
            .radius(10.0)
            .fill(theme.panel)
            .border(1.0, theme.panel_border)
            .shadow(6.0, 28.0, mm_gui::Color::BLACK.alpha(0.55))
            .hit()
            .child(
                row()
                    .w_full()
                    .gap(8.0)
                    .center_y()
                    .child(text("Scenes").font(look::H1).color(theme.text))
                    .child(caption(
                        theme,
                        match cur {
                            Some(i) => format!("{} of {n}", i + 1),
                            None => "None yet".into(),
                        },
                    ))
                    .child(spacer())
                    .child(small_icon_button(
                        "scenes-close",
                        &icons::CLOSE,
                        "Close the scenes",
                        theme.text,
                        |s: &mut Studio| s.scenes_open = false,
                    )),
            )
            .child(
                col()
                    .key("scene-scroll")
                    .w_full()
                    .shrink()
                    .min_h(0.0)
                    .scroll(ScrollSpec::default())
                    .child(tiles),
            );
        if let Some(i) = cur {
            c = c.child(self.scene_actions(theme, i, n));
        }
        c
    }

    /// What can be done with scene `i` of `n`, the one at the cursor.
    fn scene_actions(&self, theme: &Theme, i: usize, n: usize) -> El {
        let b = |key: &str, label: &str, what: &str, on: bool, f: fn(&mut Studio)| {
            let press = move |s: &mut Studio| {
                if on {
                    f(s);
                }
            };
            button(theme, key, label, press)
                .help(what)
                .disabled(!on)
                .opacity(if on { 1.0 } else { 0.45 })
        };
        let transition =
            (self.project.doc().scene_info(i)).map_or("none", |s| transition_name(s.transition));
        inspector::buttons()
            .child(b(
                "mgr-dup",
                "Duplicate",
                "A copy of this scene after it",
                true,
                |s| s.duplicate_scene(),
            ))
            .child(b(
                "mgr-left",
                "◀ Earlier",
                "Move this scene before the one before it",
                i > 0,
                |s| s.move_scene(-1),
            ))
            .child(b(
                "mgr-right",
                "Later ▶",
                "Move this scene after the next",
                i + 1 < n,
                |s| s.move_scene(1),
            ))
            .child(b(
                "mgr-bkgd",
                "Change set…",
                "Another background for this scene",
                true,
                |s| {
                    s.scenes_open = false;
                    s.bg_choice = None;
                    s.open_library(LibTab::Backgrounds);
                },
            ))
            .child(b(
                "mgr-transition",
                &format!("Transition: {transition}"),
                "How this scene gives way to the next: click for another",
                true,
                |s| s.cycle_transition(),
            ))
            .child(b("mgr-del", "Delete", "Delete this scene", true, |s| {
                s.delete_scene()
            }))
    }
}
