//! The window's chrome: the top bar and its menus, the unsaved-changes prompt, dialogs, and
//! what there is instead of a stage before the first scene.

use mm_gui::text;
use mm_gui::widgets::menu_heading;

use crate::look::{self, Kind};
use crate::sound_panel::VOLUME_STEP;

use super::*;

impl Studio {
    /// The top bar: the movie's name and whether it is saved, the menus, undo, redo and
    /// save, the keys, the inspector's button, the scenes, and the movie from its start.
    pub(crate) fn toolbar(&self, theme: &Theme) -> El {
        let fit = self.fit();
        let undo = match self.project.editor.undo_label() {
            Some(l) => format!("Undo {l}"),
            None => "Nothing to undo".into(),
        };
        let redo = match self.project.editor.redo_label() {
            Some(l) => format!("Redo {l}"),
            None => "Nothing to redo".into(),
        };
        // Words with nothing behind them until the pointer is there, as in a menu bar.
        let menu_b = |key: &str, label: &str, tipt: &str, m: Menu| {
            let open = self.menu == Some(m);
            let mut b = menu_button(theme, key, label, tipt, open, move |s: &mut Studio| {
                s.toggle_menu(m)
            });
            if !open {
                b = b.fill(mm_gui::Color::TRANSPARENT);
            }
            b.pl(8.0).pr(2.0)
        };
        let badge = fit.badge();
        let mut name = col().min_w(0.0).shrink().child(
            text(self.title_text())
                .key("title")
                .font(look::H1)
                .color(theme.text)
                .max_lines(1)
                .truncate()
                .min_w(0.0),
        );
        if !fit.small() {
            name = name.child(
                caption(theme, self.saved_text())
                    .key("save-state")
                    .role("status")
                    .max_lines(1),
            );
        }
        let line = || el().w(1.0).h(24.0).fill(theme.panel_border);
        let button_h = fit.button();
        let items = vec![
            el().size(badge, badge)
                .min_w(badge)
                .radius(8.0)
                .center()
                .fill(theme.accent)
                .child(mm_gui::rune::icon(&icons::CLAPPER, badge * 0.6).color(theme.on_accent)),
            name.max_w(if fit.narrow() { 170.0 } else { 340.0 }),
            line(),
            row()
                .key("menu-bar")
                .gap(2.0)
                .child(menu_b(
                    "menu-file",
                    "File",
                    "New, open and save movies",
                    Menu::File,
                ))
                .child(menu_b(
                    "menu-edit",
                    "Edit",
                    "Undo, redo, cut, copy, paste",
                    Menu::Edit,
                ))
                .child(menu_b(
                    "menu-view",
                    "View",
                    "The panels and the layout",
                    Menu::View,
                )),
            line(),
            row()
                .gap(2.0)
                .child(icon_button(
                    theme,
                    "undo",
                    &icons::UNDO,
                    &undo,
                    &["Ctrl", "Z"],
                    false,
                    |s: &mut Studio| s.undo(),
                ))
                .child(icon_button(
                    theme,
                    "redo",
                    &icons::REDO,
                    &redo,
                    &["Ctrl", "Y"],
                    false,
                    |s: &mut Studio| s.redo(),
                ))
                .child(
                    icon_button(
                        theme,
                        "save",
                        &icons::SAVE,
                        "Save the movie",
                        &["Ctrl", "S"],
                        false,
                        |_: &mut Studio| {},
                    )
                    .on_press_tx(|s: &mut Studio, tx| s.file_save(tx)),
                ),
            spacer(),
            row()
                .gap(2.0)
                .child(
                    icon_button(
                        theme,
                        "help",
                        &icons::HELP,
                        "Keyboard shortcuts",
                        &["?"],
                        self.dialog == Some(Dialog::Shortcuts),
                        |s: &mut Studio| s.toggle_dialog(Dialog::Shortcuts),
                    )
                    .help_side(Side::Bottom),
                )
                .child(
                    icon_button(
                        theme,
                        "inspector-toggle",
                        &icons::SIDEBAR_RIGHT,
                        if self.layout.inspector {
                            "Hide the inspector"
                        } else {
                            "Show the inspector"
                        },
                        &["]"],
                        false,
                        |s: &mut Studio| s.toggle_inspector(),
                    )
                    .help_side(Side::Bottom),
                ),
            look::big_button(
                theme,
                "scenes-button",
                "Scenes",
                Some(&icons::LAYERS),
                Kind::Plain,
                button_h,
            )
            .expanded(self.scenes_open)
            .fill(if self.scenes_open {
                theme.hover
            } else {
                theme.track
            })
            .help("The movie's scenes: add, copy, move or delete them")
            .on_press(|s: &mut Studio| s.scenes_open = !s.scenes_open),
            self.preview_button(theme, button_h),
        ];
        toolbar(theme, items)
            .h(fit.header())
            .px(if fit.small() { 12.0 } else { 20.0 })
            .gap(if fit.small() { 8.0 } else { 12.0 })
            .border_sides([0.0, 0.0, 1.0, 0.0], theme.panel_border)
    }

    /// Plays the whole movie, from its first scene; pressed again, stops it.
    fn preview_button(&self, theme: &Theme, h: f32) -> El {
        let (label, pic, tipt) = if self.playing {
            ("Stop", &icons::PAUSE, "Stop the movie here")
        } else {
            ("Preview", &icons::PLAY, "Play the movie from its start")
        };
        look::big_button(theme, "preview", label, Some(pic), Kind::Main, h)
            .min_w(108.0)
            .help(tipt)
            .on_press(|s: &mut Studio| s.preview_movie())
    }

    /// The movie from its first scene's first frame, or a stop.
    pub(crate) fn preview_movie(&mut self) {
        if !self.playing {
            if self.scene_count() == 0 {
                self.status = "Nothing to play yet: add a scene first".into();
                return;
            }
            self.goto_scene(0);
        }
        self.toggle_play();
    }

    /// Whether the movie is saved, under its name.
    fn saved_text(&self) -> &'static str {
        if self.modified() {
            "Unsaved changes"
        } else if self.scene_count() == 0 {
            "New movie"
        } else {
            "All changes saved"
        }
    }

    /// The movie's name for the top bar, with a dot while there are unsaved changes.
    pub(crate) fn title_text(&self) -> String {
        if self.modified() {
            format!("{} •", self.project.title())
        } else {
            self.project.title().to_string()
        }
    }

    /// Save, or Save… when saving asks where (the movie has no file to write in place).
    pub(crate) fn save_label(&self) -> &'static str {
        #[cfg(target_arch = "wasm32")]
        let in_place = self.web.handle.is_some();
        #[cfg(not(target_arch = "wasm32"))]
        let in_place = self.project.path.is_some();
        if in_place { "Save" } else { "Save…" }
    }

    /// The open menu, as the last child of the window's root.
    pub(crate) fn menu_el(&self, theme: &Theme, m: Menu) -> El {
        let close = |s: &mut Studio| s.menu = None;
        let item = |key: &str, label: &str, hint: &str, cmd: Cmd| {
            menu_item(theme, key, label, hint, None, move |s: &mut Studio, tx| {
                s.menu = None;
                s.command(cmd, tx);
            })
        };
        let (anchor, side, width, items) = match m {
            Menu::File => {
                let mut v = vec![
                    item("new", "New movie", "Ctrl+N", Cmd::New),
                    item("open", "Open…", "Ctrl+O", Cmd::Open),
                ];
                #[cfg(target_arch = "wasm32")]
                v.push(item("samples", "Sample movies…", "", Cmd::Samples));
                v.extend([
                    item("save-file", self.save_label(), "Ctrl+S", Cmd::Save),
                    item("save-as", "Save As…", "Ctrl+Shift+S", Cmd::SaveAs),
                    menu_heading(theme, "Content"),
                ]);
                #[cfg(target_arch = "wasm32")]
                v.push(item(
                    "content",
                    "Load 3D Movie Maker content…",
                    "",
                    Cmd::Content,
                ));
                #[cfg(not(target_arch = "wasm32"))]
                v.push(item(
                    "content-pack",
                    "Add content pack…",
                    "",
                    Cmd::ContentPack,
                ));
                ("menu-file".to_string(), Side::Bottom, 260.0, v)
            }
            Menu::Edit => {
                let undo = match self.project.editor.undo_label() {
                    Some(l) => format!("Undo {l}"),
                    None => "Undo".into(),
                };
                let redo = match self.project.editor.redo_label() {
                    Some(l) => format!("Redo {l}"),
                    None => "Redo".into(),
                };
                (
                    "menu-edit".to_string(),
                    Side::Bottom,
                    330.0,
                    vec![
                        item("edit-undo", &undo, "Ctrl+Z", Cmd::Undo),
                        item("edit-redo", &redo, "Ctrl+Y", Cmd::Redo),
                        item("edit-cut", "Cut", "Ctrl+X", Cmd::Cut),
                        item("edit-copy", "Copy", "Ctrl+C", Cmd::Copy),
                        item("edit-paste", "Paste", "Ctrl+V", Cmd::Paste),
                        item("edit-delete", "Delete", "Del", Cmd::Delete),
                    ]
                    .into_iter()
                    .chain(self.trim_items(theme))
                    .collect(),
                )
            }
            Menu::View => (
                "menu-view".to_string(),
                Side::Bottom,
                240.0,
                vec![
                    menu_item(
                        theme,
                        "view-library",
                        "Library",
                        "[",
                        Some(self.layout.library),
                        |s: &mut Studio, _| {
                            s.menu = None;
                            s.toggle_library();
                        },
                    ),
                    menu_item(
                        theme,
                        "view-inspector",
                        "Inspector",
                        "]",
                        Some(self.layout.inspector),
                        |s: &mut Studio, _| {
                            s.menu = None;
                            s.toggle_inspector();
                        },
                    ),
                    item("view-reset", "Reset layout", "", Cmd::ResetLayout),
                    item("view-keys", "Keyboard shortcuts", "?", Cmd::Shortcuts),
                ],
            ),
            Menu::Stage(..) => {
                let clip = |v: &mut Vec<El>| {
                    v.extend([
                        item("ctx-cut", "Cut", "Ctrl+X", Cmd::Cut),
                        item("ctx-copy", "Copy", "Ctrl+C", Cmd::Copy),
                        item("ctx-paste", "Paste", "Ctrl+V", Cmd::Paste),
                        item("ctx-delete", "Delete", "Del", Cmd::Delete),
                    ])
                };
                let mut v = Vec::new();
                if self.selected_text.is_some() {
                    v.push(item("ctx-edit-text", "Edit text", "Enter", Cmd::EditText));
                    clip(&mut v);
                } else if let Some(arid) = self.selected {
                    v.push(menu_heading(theme, &self.actor_name(arid)));
                    clip(&mut v);
                    let frozen = self.selected_frame().map(|a| a.frozen);
                    if let Some(frozen) = frozen {
                        v.push(menu_item(
                            theme,
                            "ctx-freeze",
                            "Frozen (keeps its pose)",
                            "",
                            Some(frozen),
                            |s: &mut Studio, _| {
                                s.menu = None;
                                s.run_cmd(Cmd::Freeze);
                            },
                        ));
                        v.push(item("ctx-exit", "Exit stage", "", Cmd::ExitStage));
                    }
                    v.push(item("ctx-record", "Record from here", "R", Cmd::RecordHere));
                } else {
                    v.push(item("ctx-paste", "Paste", "Ctrl+V", Cmd::Paste));
                    v.push(menu_item(
                        theme,
                        "ctx-add-actor",
                        "Add an actor or prop…",
                        "A",
                        None,
                        |s: &mut Studio, _| {
                            s.menu = None;
                            s.open_library(LibTab::Actors);
                        },
                    ));
                    v.push(menu_item(
                        theme,
                        "ctx-add-text",
                        "Add a text box",
                        "T",
                        None,
                        |s: &mut Studio, _| {
                            s.menu = None;
                            s.set_tool(Tool::Text { story: true });
                        },
                    ));
                }
                ("stage-menu-anchor".to_string(), Side::Bottom, 230.0, v)
            }
            Menu::Trim => (
                "trim-menu".to_string(),
                Side::Top,
                330.0,
                self.trim_items(theme),
            ),
            Menu::Finish => (
                "finish-pick".to_string(),
                Side::Top,
                240.0,
                self.finish_items(theme),
            ),
            Menu::Scenes => (
                "scene-pick".to_string(),
                Side::Top,
                280.0,
                self.scene_items(theme),
            ),
            Menu::CameraMark(f) => (
                format!("cam-mark-{f}"),
                Side::Top,
                240.0,
                self.camera_mark_items(theme, f),
            ),
            Menu::Cameras => return self.camera_menu(theme),
            Menu::Scene(i) => {
                let n = self.scene_count();
                let mut v = vec![
                    menu_heading(theme, &format!("Scene {}", i + 1)),
                    item("ctx-scene-dup", "Duplicate", "", Cmd::DuplicateScene(i)),
                ];
                if i > 0 {
                    v.push(item(
                        "ctx-scene-left",
                        "Move left",
                        "",
                        Cmd::MoveScene(i, -1),
                    ));
                }
                if i + 1 < n {
                    v.push(item(
                        "ctx-scene-right",
                        "Move right",
                        "",
                        Cmd::MoveScene(i, 1),
                    ));
                }
                v.push(menu_item(
                    theme,
                    "ctx-scene-bkgd",
                    "Change background…",
                    "",
                    None,
                    move |s: &mut Studio, _| {
                        s.menu = None;
                        s.goto_scene(i);
                        s.bg_choice = None;
                        s.open_library(LibTab::Backgrounds);
                    },
                ));
                v.push(item("ctx-scene-del", "Delete", "", Cmd::DeleteScene(i)));
                (format!("scene-{i}"), Side::Top, 200.0, v)
            }
            Menu::Sound(i, inspector) => (
                if inspector {
                    format!("insp-here-{i}")
                } else {
                    format!("here-{i}")
                },
                Side::Bottom,
                200.0,
                vec![
                    item("ctx-snd-up", "Louder", "", Cmd::SoundVolume(i, VOLUME_STEP)),
                    item(
                        "ctx-snd-down",
                        "Quieter",
                        "",
                        Cmd::SoundVolume(i, -VOLUME_STEP),
                    ),
                    item("ctx-snd-del", "Delete", "", Cmd::SoundDelete(i)),
                ],
            ),
        };
        menu(
            theme,
            "menu",
            &anchor,
            (side, Align::Start),
            width,
            items,
            close,
        )
    }

    /// Opens menu `m`, or closes it if it is open.
    pub(crate) fn toggle_menu(&mut self, m: Menu) {
        if matches!(m, Menu::Edit | Menu::Trim) {
            // Their trims are at this frame, not where the movie would be by the click.
            self.playing = false;
        }
        self.menu = (self.menu != Some(m)).then_some(m);
    }

    /// Shows dialog `d`, or hides it if it shows.
    pub(crate) fn toggle_dialog(&mut self, d: Dialog) {
        self.menu = None;
        self.dialog = (self.dialog != Some(d)).then_some(d);
    }

    /// The Save As… dialog: a movie carrying v3DMM expansions saves as a `.vmm`.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn save_request(&self) -> FileRequest {
        let r = match self.project.extension() {
            "vmm" => FileRequest::new("Save the movie").filter("v3DMM movies", &["vmm"]),
            _ => FileRequest::new("Save the movie").filter("3DMM movies", &["3mm"]),
        };
        r.file_name_opt(self.project.name.clone())
    }

    pub(crate) fn prompt_bar(&self, theme: &Theme, p: Pending) -> El {
        let what = match p {
            Pending::New => "before starting a new movie",
            Pending::Open => "before opening another movie",
            Pending::Quit => "before quitting",
            #[cfg(target_arch = "wasm32")]
            Pending::Restore => "before restoring the changes kept in this browser",
        };
        let mut items = vec![label(
            theme,
            format!("Save the changes to {} {what}?", self.project.name),
        )];
        #[cfg(target_arch = "wasm32")]
        items.push(button(theme, "prompt-save", "Save…", |s: &mut Studio| {
            s.web_save()
        }));
        #[cfg(not(target_arch = "wasm32"))]
        items.push(if self.project.path.is_some() {
            button(theme, "prompt-save", "Save", |s: &mut Studio| {
                if s.save() {
                    s.finish_pending();
                }
            })
        } else {
            save_button(
                theme,
                "prompt-save",
                "Save As…",
                self.save_request(),
                |s: &mut Studio, r| s.on_save_as(r),
            )
        });
        items.push(match p {
            Pending::Open if self.waiting_open.is_some() => button(
                theme,
                "prompt-discard",
                "Don't Save, Open",
                |s: &mut Studio| s.finish_pending(),
            ),
            Pending::Open => button(
                theme,
                "prompt-discard",
                "Don't Save, Open…",
                |_: &mut Studio| {},
            )
            .on_press_tx(|s: &mut Studio, tx| s.discard_and_open(tx)),
            #[cfg(target_arch = "wasm32")]
            Pending::Restore => button(
                theme,
                "prompt-discard",
                "Don't Save, Restore",
                |s: &mut Studio| s.finish_pending(),
            ),
            _ => button(theme, "prompt-discard", "Don't Save", |s: &mut Studio| {
                s.finish_pending()
            }),
        });
        items.push(button(
            theme,
            "prompt-cancel",
            "Cancel",
            |s: &mut Studio| s.cancel_pending(),
        ));
        row()
            .key("prompt")
            .w_full()
            .h(44.0)
            .px(10.0)
            .gap(8.0)
            .center_y()
            .fill(theme.hover)
            .children(items)
    }
}

impl Studio {
    /// A dialog over the window (a click outside or Escape closes it).
    pub(crate) fn dialog_el(&self, theme: &Theme, d: Dialog) -> El {
        let (title, width, content) = match d {
            Dialog::Shortcuts => ("Keyboard shortcuts", 720.0, self.shortcuts_view(theme)),
            #[cfg(target_arch = "wasm32")]
            Dialog::Samples => ("Open a sample movie", 420.0, self.samples_panel(theme)),
            #[cfg(target_arch = "wasm32")]
            Dialog::Content => (
                "3D Movie Maker content",
                380.0,
                self.web
                    .content
                    .view::<Studio>(theme, |s| &mut s.web.content),
            ),
        };
        let card = col()
            .key("dialog")
            .role("dialog")
            .label(title)
            .w(width)
            .max_h(640.0)
            .padding(16.0)
            .gap(12.0)
            .radius(10.0)
            .fill(theme.panel)
            .border(1.0, theme.panel_border)
            .shadow(6.0, 24.0, mm_gui::Color::BLACK.alpha(0.45))
            .focus_group()
            .modal(true, |s: &mut Studio| s.dialog = None)
            .child(
                row()
                    .w_full()
                    .center_y()
                    .child(text(title).font(theme.title).color(theme.text))
                    .child(spacer())
                    .child(button(theme, "dialog-close", "Close", |s: &mut Studio| {
                        s.dialog = None
                    })),
            )
            .child(
                col()
                    .key("dialog-scroll")
                    .w_full()
                    .shrink()
                    .min_h(0.0)
                    .scroll(mm_gui::rune::ScrollSpec::default())
                    .child(content),
            );
        el().key("dialog-scrim")
            .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .fill(mm_gui::Color::BLACK.alpha(0.55))
            .center()
            .child(card)
    }

    /// The keys, by group, in two columns.
    fn shortcuts_view(&self, theme: &Theme) -> El {
        let group = |name: &str, keys: &[(&str, &str)]| {
            let mut c = col().w_full().gap(4.0).child(heading(theme, name));
            for (k, what) in keys {
                c = c.child(
                    row()
                        .w_full()
                        .gap(10.0)
                        .center_y()
                        .child(
                            text(k.to_string())
                                .font(theme.label)
                                .color(theme.text)
                                .w(150.0),
                        )
                        .child(caption(theme, what.to_string()).wrap().grow(1.0).min_w(0.0)),
                );
            }
            c
        };
        let half = SHORTCUTS.len().div_ceil(2);
        let column = |groups: &[(&str, &[(&str, &str)])]| {
            let mut c = col().w(0.0).grow(1.0).min_w(0.0).gap(14.0);
            for (name, keys) in groups {
                c = c.child(group(name, keys));
            }
            c
        };
        row()
            .key("shortcuts")
            .w_full()
            .gap(20.0)
            .child(column(&SHORTCUTS[..half]))
            .child(column(&SHORTCUTS[half..]))
    }
}

impl Studio {
    /// What the stage shows instead of a picture when there is nothing to show yet: the
    /// way to load the content (in a browser; the desktop has its content picker), or to
    /// start the first scene or open a movie.
    pub(crate) fn empty_state(&self, theme: &Theme) -> Option<El> {
        let with_tx = |key: &str, label: &str, f: fn(&mut Studio, &mut mm_gui::rune::Tx)| {
            button(theme, key, label, |_: &mut Studio| {}).on_press_tx(f)
        };
        let card = |title: &str, body: &str| {
            col()
                .key("empty")
                .w(440.0)
                .padding(24.0)
                .gap(12.0)
                .radius(12.0)
                .fill(theme.panel)
                .border(1.0, theme.panel_border)
                .child(text(title.to_string()).font(theme.title).color(theme.text))
                .child(caption(theme, body.to_string()).wrap())
        };
        let c = if self.lib.is_none() {
            #[cfg(not(target_arch = "wasm32"))]
            return None;
            #[cfg(target_arch = "wasm32")]
            card(
                "Load 3D Movie Maker content…",
                "The editor needs 3D Movie Maker's actors, props, backgrounds and sounds: the \
                 original content from this site, or your own CD's ISO image, a zip or a \
                 folder.",
            )
            .child(
                self.web
                    .content
                    .view::<Studio>(theme, |s| &mut s.web.content),
            )
        } else if self.scene_count() == 0 {
            // (They wrap: with the samples' button they are wider than the card.)
            let mut buttons = row()
                .w_full()
                .flex_wrap()
                .gap(8.0)
                .child(tip(
                    toggle_button(
                        theme,
                        "empty-new-scene",
                        "Choose a background",
                        true,
                        |s: &mut Studio| s.ask_new_scene(),
                    ),
                    "The library's Backgrounds tab: a background, then a camera view",
                    &[],
                ))
                .child(with_tx("empty-open", "Open a movie…", |s, tx| {
                    s.file_open(tx)
                }));
            #[cfg(target_arch = "wasm32")]
            if !self.web.content.movies.is_empty() {
                buttons = buttons.child(button(
                    theme,
                    "empty-samples",
                    "Open a sample movie…",
                    |s: &mut Studio| {
                        s.run_cmd(Cmd::Samples);
                    },
                ));
            }
            #[cfg(not(target_arch = "wasm32"))]
            let _ = &mut buttons;
            card(
                "Pick a background to start your first scene",
                "A movie is a list of scenes; each scene has a background seen through one \
                 of its camera views. Put actors and props on it from the library, then \
                 record their walks, add sounds and text.",
            )
            .child(buttons)
        } else {
            return None;
        };
        Some(
            el().key("stage")
                .w_full()
                .h_full()
                .fill(theme.stage)
                .center()
                .child(c),
        )
    }
}
