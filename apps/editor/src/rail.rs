//! The rail at the window's left edge: a labelled button for each panel of the library,
//! which opens beside it, or over the stage where the window is too narrow for both.

use mm_gui::rune::{ScrollSpec, TextStyle, icon, memo};
use mm_gui::text;

use crate::look::{self, Fit};

use super::*;

impl Studio {
    /// The window's size as of the last layout.
    pub(crate) fn fit(&self) -> Fit {
        self.fit.get()
    }

    /// Whether the library shows, beside the stage or over it.
    pub(crate) fn library_open(&self) -> bool {
        if self.fit().narrow() {
            self.lib_over
        } else {
            self.layout.library
        }
    }

    /// Shows or hides the library. Beside the stage that is remembered; over it, it is open
    /// only until something is chosen.
    pub(crate) fn set_library_open(&mut self, open: bool) {
        if self.fit().narrow() {
            self.lib_over = open;
        } else if self.layout.library != open {
            self.layout.library = open;
            self.remember();
        }
    }

    pub(crate) fn toggle_library(&mut self) {
        self.set_library_open(!self.library_open());
    }

    /// Shows the library at `tab`.
    pub(crate) fn open_library(&mut self, tab: LibTab) {
        self.lib_tab = tab;
        self.set_library_open(true);
    }

    /// Whether the library shows tab `tab`.
    pub(crate) fn library_shows(&self, tab: LibTab) -> bool {
        self.library_open() && self.lib_tab == tab
    }

    /// The rail: the open panel's button closes it.
    pub(crate) fn rail(&self, theme: &Theme) -> El {
        let fit = self.fit();
        let w = fit.rail();
        let open = self.library_open().then_some(self.lib_tab);
        let items = memo("rail-items", (open, fit.small(), w.to_bits()), || {
            self.rail_items(theme)
        });
        col()
            .key("rail")
            .role("toolbar")
            .label("Library")
            .w(w)
            .min_w(w)
            .h_full()
            .fill(theme.panel)
            .border_sides([0.0, 1.0, 0.0, 0.0], theme.panel_border)
            .scroll(ScrollSpec::default())
            .child(items)
    }

    fn rail_items(&self, theme: &Theme) -> El {
        let fit = self.fit();
        let mut items = col()
            .w_full()
            .gap(4.0)
            .px(5.0)
            .py(if fit.small() { 4.0 } else { 10.0 });
        for tab in LibTab::ALL {
            let (key, name) = tab.key_name();
            let on = self.library_shows(tab);
            let ink = if on { theme.accent } else { theme.text_dim };
            let tipt = tab.tip();
            items = items.child(
                col()
                    .key(key)
                    .role("button")
                    .label(name)
                    .help(tipt)
                    .help_side(Side::Right)
                    .expanded(on)
                    .w_full()
                    .h(fit.rail_item())
                    .gap(3.0)
                    .radius(8.0)
                    .center()
                    .fill(if on {
                        look::rail_on()
                    } else {
                        mm_gui::Color::TRANSPARENT
                    })
                    .hover_fill(if on { look::rail_on() } else { theme.hover })
                    .press_fill(theme.press)
                    .cursor(mm_gui::rune::Cursor::Pointer)
                    .on_press(move |s: &mut Studio| {
                        if s.library_shows(tab) {
                            s.set_library_open(false);
                        } else {
                            s.open_library(tab);
                        }
                    })
                    .focusable(true)
                    .keyboard_focus_only()
                    .child(icon(tab.icon(), if fit.small() { 20.0 } else { 22.0 }).color(ink))
                    .child(
                        text(name)
                            .font(TextStyle::new(11.5, 600.0))
                            .color(ink)
                            .max_lines(1),
                    ),
            );
        }
        items
    }

    /// The open panel of the library, `width` points wide.
    pub(crate) fn library_panel(&self, theme: &Theme, width: f32) -> El {
        let pad = 12.0;
        let inner = (width - 2.0 * pad).max(100.0);
        let content = match self.lib_tab {
            LibTab::Actors => self.actors_tab(theme, inner),
            LibTab::Backgrounds => self.backgrounds_tab(theme, inner),
            LibTab::Sounds => col()
                .w_full()
                .gap(8.0)
                .child(self.sound_panel(theme))
                .child(heading(theme, "Sounds at this frame"))
                .child(self.sounds_here_view(theme, None, false)),
            LibTab::Text => self.text_tab(theme),
            LibTab::Camera => self.camera_tab(theme, inner),
        };
        let name = self.lib_tab.key_name().1;
        col()
            .key("library")
            .role("region")
            .label(name)
            .w(width)
            .h_full()
            .fill(theme.panel)
            .border_sides([0.0, 1.0, 0.0, 0.0], theme.panel_border)
            .child(
                row()
                    .w_full()
                    .h(if self.fit().small() { 38.0 } else { 46.0 })
                    .pl(pad)
                    .pr(6.0)
                    .center_y()
                    .child(text(name).font(look::H1).color(theme.text))
                    .child(spacer())
                    .child(
                        icon_button(
                            theme,
                            "library-close",
                            &icons::CLOSE,
                            "Close this panel",
                            &["["],
                            false,
                            |s: &mut Studio| s.set_library_open(false),
                        )
                        .help_side(Side::Bottom),
                    ),
            )
            .children(
                self.step_line(theme, guide::Place::Library(self.lib_tab))
                    .map(|l| el().w_full().px(pad).pb(8.0).child(l.w_full())),
            )
            .child(
                col()
                    .key("library-scroll")
                    .w_full()
                    .grow(1.0)
                    .min_h(0.0)
                    .px(pad)
                    .pb(pad)
                    .gap(8.0)
                    .scroll(ScrollSpec::default())
                    .child(content),
            )
    }

    /// The camera views of the scene's background, and where the view changes.
    fn camera_tab(&self, theme: &Theme, width: f32) -> El {
        let c = col().w_full().gap(8.0);
        if self.cursor().scene.is_none() {
            return c.child(caption(theme, "Add a scene first (Sets).").wrap());
        }
        let f = self.frame_no(self.cursor().frame);
        let mut c = c.child(
            caption(
                theme,
                format!("Click a view to show the scene from it, from frame {f} on."),
            )
            .wrap(),
        );
        if let Some(why) = self.one_view() {
            c = c.child(caption(theme, why).wrap());
        }
        if let Some(bg) = self.scene_background() {
            c = c.child(self.camera_tiles(
                theme,
                "libcam",
                &bg,
                Some(self.camera_here()),
                width,
                |s, cam| {
                    s.set_camera(cam);
                    s.lib_over = false;
                },
            ));
        }
        let changes = self.camera_changes();
        c = c.child(heading(theme, "Changes in this scene"));
        if changes.is_empty() {
            return c.child(caption(theme, "None: it has one view throughout.").wrap());
        }
        for (at, view) in changes {
            let what = format!("Camera {} from frame {}", view + 1, self.frame_no(at));
            c = c.child(
                row()
                    .w_full()
                    .gap(4.0)
                    .center_y()
                    .child(
                        button(
                            theme,
                            &format!("libcam-go-{at}"),
                            &what,
                            move |s: &mut Studio| s.set_frame(at),
                        )
                        .help("Go to this frame")
                        .grow(1.0),
                    )
                    .child(icon_button(
                        theme,
                        &format!("libcam-del-{at}"),
                        &icons::TRASH,
                        &format!("Remove “{what}”"),
                        &[],
                        false,
                        move |s: &mut Studio| {
                            s.remove_camera(at);
                        },
                    )),
            );
        }
        c
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preview_tests::{press, rect};
    use crate::scene_time::tests::{busy, click, settle, window};

    /// The rail opens each panel, and closes the open one: beside the stage, or over it in
    /// a narrow window, where a press on the stage or Escape puts it away.
    #[test]
    fn panels_open_from_the_rail() {
        for size in [(1440.0, 900.0), (900.0, 600.0)] {
            let Some((mut s, ..)) = busy() else { return };
            s.fit.set(Fit {
                w: size.0,
                h: size.1,
            });
            s.set_library_open(false);
            let mut rt = window(s, size);
            settle(&mut rt);
            let of = |rt: &_| rect(rt, "stage").map(f32::round);
            let stage = of(&rt);
            for tab in LibTab::ALL {
                let (key, _) = tab.key_name();
                click(&mut rt, key);
                assert!(rt.state.library_shows(tab));
                let [x, y, w, h] = rect(&rt, "library");
                assert!(x + w <= size.0 && y + h <= size.1 && w >= 200.0);
                let now = of(&rt);
                if size.0 < 1000.0 {
                    assert_eq!(now, stage, "over the stage");
                } else {
                    assert!(now[0] >= x + w, "beside it");
                }
            }
            click(&mut rt, LibTab::Camera.key_name().0);
            assert!(!rt.state.library_open());
            assert!(rt.presented("library").is_none());
            settle(&mut rt);
            assert_eq!(of(&rt), stage);
        }
    }

    #[test]
    fn a_popover_goes_away() {
        let Some((s, ..)) = busy() else { return };
        let was = s.layout.library;
        let mut rt = window(s, (900.0, 600.0));
        click(&mut rt, LibTab::Sounds.key_name().0);
        press(&mut rt, Key::Escape);
        settle(&mut rt);
        assert!(!rt.state.library_open());
        click(&mut rt, LibTab::Sounds.key_name().0);
        click(&mut rt, "library-close");
        assert!(!rt.state.library_open());
        assert_eq!(rt.state.layout.library, was, "the wide window's is kept");
    }

    /// Every button of the rail can be reached in a low window.
    #[test]
    fn a_low_window() {
        let Some((s, ..)) = busy() else { return };
        let rt = window(s, (900.0, 420.0));
        let mut below = 0.0;
        for tab in LibTab::ALL {
            let [_, y, _, h] = rect(&rt, tab.key_name().0);
            assert!(y >= below && h >= 50.0, "{tab:?}: {y} {h}");
            below = y + h;
        }
    }
}
