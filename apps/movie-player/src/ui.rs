//! The player's window: the layouts (wide, narrow, full screen), the controls below the
//! stage, the menus, and what shows before a movie is open.

use super::*;

/// Height of the seek bar and of the controls row below it.
const SEEK_H: f32 = 30.0;
const CONTROLS_H: f32 = 44.0;
/// Width of the time labels either side of the seek bar.
const TIME_W: f32 = 58.0;
/// Where the tooltips of the bars above and below the stage go: beside their button
/// (flipped to its other side at the window's edge), inside the bar. Above or below they
/// would land on the stage, which on the web may be a canvas laid over the page that hides
/// them.
const BESIDE: Side = Side::Right;

impl Player {
    pub(crate) fn ui(&self, cx: &mut Cx<Self>, theme: &Theme) -> El {
        let root_w = cx.layout_size("root").map_or(Self::SIZE.0, |[w, _]| w);
        let narrow = root_w < NARROW;
        self.narrow.set(narrow);
        let fullscreen = mm_gui::is_fullscreen(cx);
        self.fullscreen.set(fullscreen);
        self.hover_none.set(cx.hover_none());
        let layout = (self.is_fullscreen(), narrow);
        self.layout_seen.set(layout);
        let root = if self.is_fullscreen() {
            self.fullscreen_layout(cx, theme)
        } else {
            self.window_layout(cx, theme, narrow)
        };
        // A menu opened in another layout has lost its button: closed on the next tick.
        let root = match self.menu {
            Some(m) if self.menu_layout == layout => root.child(self.menu_el(theme, m)),
            _ => root,
        };
        // A movie dropped on the window opens (the web build has its own, page-wide).
        #[cfg(not(target_arch = "wasm32"))]
        let root = root
            .on_drop_files(|s: &mut Player, files, _| {
                if let Some(p) = files.first() {
                    s.open_dropped_path(p);
                }
            })
            .accepts_extensions(&["3mm", "vmm"]);
        root
    }

    /// The usual window: sidebar, top bar, stage, seek bar, controls, status line.
    fn window_layout(&self, cx: &mut Cx<Self>, theme: &Theme, narrow: bool) -> El {
        let main_w = cx.layout_size("main").map_or(980.0, |[w, _]| w);
        let drawer = narrow && self.drawer;
        let mut main = col()
            .key("main")
            .w(0.0)
            .min_w(0.0)
            .grow(1.0)
            .h_full()
            .child(self.top_bar(theme, narrow, main_w));
        if drawer {
            // Narrow: the sidebar takes the window until a movie is picked.
            main = main.child(
                col()
                    .key("drawer")
                    .w_full()
                    .grow(1.0)
                    .min_h(0.0)
                    .padding(10.0)
                    .gap(8.0)
                    .fill(theme.panel)
                    .child(self.sidebar_content(theme)),
            );
        } else {
            if let Some(failed) = &self.failed {
                main = main.child(self.failed_row(theme, failed));
            }
            if let Some((text, lines)) = &self.warning {
                main = main.child(warning_row(
                    theme,
                    "sounds-warning",
                    text,
                    lines,
                    self.warning_open,
                    |s: &mut Player| s.warning_open = !s.warning_open,
                    |s: &mut Player| s.warning = None,
                ));
            }
            #[cfg(not(target_arch = "wasm32"))]
            if self.export.open && self.session.is_some() {
                main = main.child(self.export_panel(theme, main_w));
            }
            main = main
                .child(self.stage_area(cx, theme, narrow))
                .child(self.seek_row(cx, theme))
                .child(self.controls_row(theme, main_w, false))
                .child(self.status_row(theme, narrow));
        }
        let mut root = row().key("root").w_full().h_full().fill(theme.bg);
        if self.sidebar && !narrow {
            root = root.child(
                col()
                    .key("sidebar")
                    .w(300.0)
                    .h_full()
                    .padding(10.0)
                    .gap(8.0)
                    .fill(theme.panel)
                    .border(1.0, theme.panel_border)
                    .child(self.sidebar_content(theme)),
            );
        }
        // The main column has a zero basis and no minimum width (as in
        // `widgets::sidebar_layout`): the stage takes exactly the space left over.
        root.child(main)
    }

    /// Full screen: the stage alone, the seek bar and controls over its bottom edge while
    /// they show.
    fn fullscreen_layout(&self, cx: &mut Cx<Self>, theme: &Theme) -> El {
        let w = cx.layout_size("root").map_or(1280.0, |[w, _]| w);
        let mut root = col()
            .key("root")
            .w_full()
            .h_full()
            .fill(theme.stage)
            .on_pointer_move_local(|s: &mut Player, _, tx| {
                if s.controls_hidden {
                    s.activity(tx.clock());
                } else {
                    // Only the time moved: nothing on screen changes.
                    s.last_activity = tx.clock();
                    tx.live_only();
                }
            })
            .child(self.stage_area(cx, theme, false));
        if !self.controls_hidden {
            root = root.child(
                col()
                    .key("fs-controls")
                    .pin(Some(0.0), None, Some(0.0), Some(0.0))
                    .pt(4.0)
                    .fill(theme.panel)
                    .border(1.0, theme.panel_border)
                    .on_hover_change(|s: &mut Player, inside, tx| {
                        s.over_controls = inside;
                        s.activity(tx.clock());
                    })
                    // While a control here has the keyboard they stay; when it leaves, the
                    // wait starts again.
                    .on_focus_within_change(|s: &mut Player, within, tx| {
                        s.focus_in_controls = within;
                        s.activity(tx.clock());
                    })
                    .child(self.seek_row(cx, theme))
                    .child(self.controls_row(theme, w, true)),
            );
        }
        root
    }

    /// Movies and scenes (and the content panel in a browser).
    fn sidebar_content(&self, theme: &Theme) -> El {
        let n_movies = self.movies.len();
        let n_scenes = self.session.as_ref().map_or(0, |s| s.scenes.len());
        let cur_scene = self.session.as_ref().map(|s| s.cur.scene);
        let sidebar = col().h_full().w_full().gap(8.0);
        #[cfg(target_arch = "wasm32")]
        let sidebar = sidebar.child(
            self.web
                .content
                .view::<Player>(theme, |s: &mut Player| &mut s.web.content),
        );
        if self.folders.worthwhile() {
            let sidebar = sidebar.child(self.movie_folders(theme));
            // The movies need the room more than an empty list.
            return if n_scenes == 0 {
                sidebar
            } else {
                sidebar.child(
                    col()
                        .w_full()
                        .grow(1.0)
                        .h(0.0)
                        .min_h(0.0)
                        .gap(8.0)
                        .child(heading(theme, "Scenes"))
                        .child(self.scene_list(theme, n_scenes, cur_scene)),
                )
            };
        }
        sidebar
            .child(heading(theme, "Movies"))
            .child(list_with(
                theme,
                "movies",
                n_movies,
                self.selected_movie,
                // A click leaves the keys to the player: Up and Down are the volume, not
                // the next movie to load.
                true,
                |s: &Player, i| {
                    s.movies.get(i).map_or_else(String::new, |m| {
                        format!("{}  · {}", m.name, m.last_folder())
                    })
                },
                |s: &mut Player, i| s.select_movie(i),
            ))
            .child(caption(
                theme,
                if n_movies == 0 {
                    if cfg!(target_arch = "wasm32") {
                        "No movies listed yet".to_string()
                    } else {
                        "No movies listed yet: use Open…".to_string()
                    }
                } else {
                    format!("{n_movies} movies")
                },
            ))
            .child(heading(theme, "Scenes"))
            .child(self.scene_list(theme, n_scenes, cur_scene))
    }

    fn scene_list(&self, theme: &Theme, n_scenes: usize, cur_scene: Option<usize>) -> El {
        list_with(
            theme,
            "scenes",
            n_scenes,
            cur_scene,
            true,
            |s: &Player, i| {
                s.session
                    .as_ref()
                    .and_then(|ses| ses.scenes.get(i))
                    .map_or_else(String::new, |r| {
                        format!(
                            "{}. {}  · {} fr · {}",
                            i + 1,
                            r.name,
                            r.frames,
                            fmt_time(r.start_ms)
                        )
                    })
            },
            |s: &mut Player, i| {
                s.goto_scene(i);
                if s.narrow.get() {
                    s.drawer = false;
                }
            },
        )
    }

    /// The movies, a folder at a time: a search over all of them, the way back up, and the
    /// open folder's folders and movies (or what the search found).
    fn movie_folders(&self, theme: &Theme) -> El {
        let f = &self.folders;
        let searching = f.searching();
        let n = f.count();
        let mut field = row()
            .key("movie-search-box")
            .w_full()
            .h(30.0)
            .pl(8.0)
            .pr(4.0)
            .gap(6.0)
            .radius(6.0)
            .fill(theme.bg)
            .border(1.0, theme.panel_border)
            .center_y()
            .child(mm_gui::rune::icon(&icons::SEARCH, 15.0).color(theme.text_dim))
            .child(
                text_input(&self.search, theme.body)
                    .key("movie-search")
                    .grow(1.0)
                    .min_w(0.0)
                    .label("Search all movies")
                    .single_line()
                    .placeholder("Search all movies", theme.text_dim)
                    .color(theme.text)
                    .on_edit(|s: &mut Player| &mut s.search)
                    .on_input_change(|s: &mut Player, _| s.on_search())
                    .on_input_key(|s: &mut Player, e, tx| match e.key {
                        mm_gui::Key::Escape => {
                            if s.search.text.is_empty() {
                                tx.blur();
                            } else {
                                s.clear_search();
                            }
                            true
                        }
                        // Down to the list.
                        mm_gui::Key::Down if s.folders.count() > 0 => {
                            s.folders.cursor = Some(0);
                            s.list_scroll = Some(ListScroll::Top);
                            tx.focus("movies-scroll", true);
                            true
                        }
                        _ => false,
                    })
                    // Enter opens the first hit.
                    .on_submit(|s: &mut Player, _| {
                        if s.folders.searching() {
                            s.on_list_row(0, RowAct::Enter { repeat: false });
                        }
                    }),
            );
        if !self.search.text.is_empty() {
            field = field.child(small_icon_button(
                "movie-search-clear",
                &icons::CLOSE,
                "Clear the search",
                theme.text_dim,
                |s: &mut Player| s.clear_search(),
            ));
        }
        let crumbs = f.crumbs();
        let mut out = col()
            .key("movie-folders")
            .w_full()
            .grow(2.0)
            .h(0.0)
            .min_h(0.0)
            .gap(8.0)
            // Backspace in the list: up a folder.
            .on_key(|s: &mut Player, e, _| e.key == mm_gui::Key::Backspace && s.folder_up())
            .child(heading(theme, "Movies"))
            .child(field);
        if !searching && !crumbs.is_empty() {
            let mut trail = row().grow(1.0).min_w(0.0).gap(2.0).center_y().child(crumb(
                theme,
                "crumb-top",
                "All",
                false,
                |s: &mut Player| {
                    s.open_folder(0, false);
                },
            ));
            let last = crumbs.len() - 1;
            for (i, &n) in crumbs.iter().enumerate() {
                let name = f.folder(n).map_or("", |n| n.label.as_str());
                trail = trail.child(caption(theme, "›").a11y_hidden()).child(crumb(
                    theme,
                    &format!("crumb-{i}"),
                    name,
                    i == last,
                    move |s: &mut Player| s.open_folder(n, false),
                ));
            }
            out = out.child(
                row()
                    .key("crumbs")
                    .w_full()
                    .gap(4.0)
                    .center_y()
                    .role("navigation")
                    .label("Folders")
                    .child(icon_button(
                        theme,
                        "folder-up",
                        &icons::BACK,
                        "Up a folder",
                        &["⌫"],
                        false,
                        |s: &mut Player| {
                            s.folder_up();
                        },
                    ))
                    .child(trail),
            );
        }
        let th = *theme;
        let here = f.here();
        out.child(list_rows_high(
            theme,
            "movies",
            n,
            f.cursor,
            true,
            // Fingers need more than a mouse.
            match (searching, self.hover_none.get()) {
                (false, false) => 26.0,
                (false, true) => 38.0,
                // (Two lines: the name, and where it is.)
                (true, false) => 40.0,
                (true, true) => 46.0,
            },
            move |s: &Player, i, picked| s.folder_row(&th, i, picked),
            |s: &mut Player, i, act| s.on_list_row(i, act),
        ))
        .child(caption(
            theme,
            match (searching, n) {
                (true, 0) => "No movie found".to_string(),
                (true, 1) => "1 movie found".to_string(),
                (true, n) => format!("{n} movies found"),
                _ => movies(here.total),
            },
        ))
    }

    /// A folder or movie of the list.
    fn folder_row(&self, theme: &Theme, i: usize, picked: bool) -> ListRow {
        let (ink, dim) = if picked {
            (theme.on_accent, theme.on_accent.alpha(0.88))
        } else {
            (theme.text, theme.text_dim)
        };
        // The same room before every name.
        let mark = |icon: Option<&'static mm_gui::rune::Icon>, ink| {
            let slot = el().w(18.0).min_w(18.0).center().a11y_hidden();
            match icon {
                Some(i) => slot.child(mm_gui::rune::icon(i, 16.0).color(ink)),
                None => slot,
            }
        };
        let side = |s: String| caption(theme, s).color(dim).max_lines(1).truncate();
        match self.folders.item(i) {
            Some(Item::Folder(n)) => {
                let Some(f) = self.folders.folder(n) else {
                    return ListRow::default();
                };
                ListRow {
                    label: f.label.clone(),
                    name: Some(format!("{}, folder, {}", f.label, movies(f.total))),
                    leading: Some(mark(Some(&icons::FOLDER), dim)),
                    trailing: Some(side(f.total.to_string())),
                    below: None,
                }
            }
            Some(Item::Movie(m)) => {
                let Some(e) = self.movies.get(m) else {
                    return ListRow::default();
                };
                let open = self.selected_movie == Some(m) && self.failed.is_none();
                let from = self.folders.from(m);
                let place = self.folders.searching().then(|| match from {
                    Some(f) => self.folders.place(m) + " › " + f,
                    None => self.folders.place(m),
                });
                let from = from.filter(|_| place.is_none());
                let mut name = e.name.clone();
                if let Some(p) = place.as_deref().or(from).filter(|p| !p.is_empty()) {
                    name += &format!(", in {p}");
                }
                if open {
                    name += ", open";
                }
                let mut after = row().gap(6.0).center_y();
                if let Some(from) = from {
                    after = after.child(side(from.to_string()).max_w(110.0));
                }
                if !e.note.is_empty() {
                    name += &format!(", {}", e.note);
                    after = after.child(side(e.note.clone()).max_w(90.0));
                }
                ListRow {
                    label: e.name.clone(),
                    below: place,
                    name: Some(name),
                    leading: Some(mark(open.then_some(&icons::PLAY), ink)),
                    trailing: Some(after),
                }
            }
            None => ListRow::default(),
        }
    }

    /// Why the last movie didn't open.
    fn failed_row(&self, theme: &Theme, (name, why): &(String, String)) -> El {
        let text_ = format!("{name} didn't open: {why}");
        row()
            .key("failed")
            .w_full()
            .px(12.0)
            .py(6.0)
            .gap(8.0)
            .center_y()
            .fill(theme.track)
            .role("alert")
            .label(text_.clone())
            .child(
                text(text_)
                    .font(theme.body)
                    .color(theme.text)
                    .wrap()
                    .max_lines(4)
                    .grow(1.0)
                    .min_w(0.0),
            )
            .child(small_icon_button(
                "failed-close",
                &icons::CLOSE,
                "Dismiss",
                theme.text,
                |s: &mut Player| {
                    s.failed = None;
                    // (It is not the open movie.)
                    s.selected_movie = None;
                },
            ))
    }

    /// Sidebar toggle, the movie's title, the options menu, Export… and Open….
    fn top_bar(&self, theme: &Theme, narrow: bool, main_w: f32) -> El {
        let shown = if narrow { self.drawer } else { self.sidebar };
        let downloading = self.downloading();
        let title = match (&self.session, &self.loading) {
            _ if downloading.is_some() => downloading.unwrap_or_default(),
            (_, Some(l)) => format!("Loading {}…", l.name),
            (Some(s), None) => s.title().to_string(),
            (None, None) => "3D Movie Maker player".to_string(),
        };
        let mut bar = row()
            .key("toolbar")
            .w_full()
            .h(44.0)
            .px(8.0)
            .gap(8.0)
            .center_y()
            .fill(theme.panel)
            .child(
                icon_button(
                    theme,
                    "sidebar-toggle",
                    &icons::SIDEBAR,
                    if shown {
                        "Hide the movie list"
                    } else {
                        "Show the movie list"
                    },
                    &[],
                    false,
                    |s: &mut Player| s.toggle_sidebar(),
                )
                .help_side(BESIDE),
            )
            .child(
                text(title)
                    .font(theme.title)
                    .color(theme.text)
                    .max_lines(1)
                    .truncate()
                    .grow(1.0)
                    .min_w(0.0),
            )
            .child(
                menu_button(
                    theme,
                    "options",
                    if main_w < 420.0 {
                        "View"
                    } else {
                        "View options"
                    },
                    "Picture and sound options",
                    self.menu == Some(Menu::Options),
                    |s: &mut Player| s.toggle_menu(Menu::Options),
                )
                .help_side(BESIDE),
            );
        #[cfg(not(target_arch = "wasm32"))]
        if self.session.is_some() && !narrow {
            bar = bar.child(toggle_button(
                theme,
                "export",
                "Export…",
                self.export.open,
                |s: &mut Player| s.export.open = !s.export.open,
            ));
        }
        bar = bar.child(open_file_button_tagged(
            theme,
            "open",
            "Open…",
            FileRequest::new("Open a 3D Movie Maker movie").filter("3DMM movies", &["3mm", "vmm"]),
            |s: &mut Player| s.begin_user_open(),
            |s: &mut Player, token, r| s.on_picked(token, r),
        ));
        bar
    }

    /// The stage, or what stands in for it: the content picker (desktop, first run), or a
    /// note on how to open a movie.
    fn stage_area(&self, cx: &mut Cx<Self>, theme: &Theme, narrow: bool) -> El {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(p) = &self.picker {
            return mm_gui::content::content_picker(
                theme,
                p,
                |s: &mut Player| s.picker.get_or_insert_with(Default::default),
                |s: &mut Player, path| s.use_content(path),
            );
        }
        if self.session.is_none() {
            return self.empty_stage(theme, narrow);
        }
        let smooth = self.mode == Mode::Smooth;
        let stage = self.view.element_with(
            cx,
            "stage",
            ViewOptions {
                scaling: if self.pixel_exact {
                    Scaling::Integer
                } else {
                    Scaling::Fit
                },
                filter: if smooth && !self.pixel_exact {
                    Filter::Linear
                } else {
                    Filter::Nearest
                },
                // Only the menus and the full-screen controls are drawn over the stage.
                overlay: true,
                covers: STAGE_COVERS,
            },
            theme.stage,
            |s: &mut Player, e, input| s.on_view(e, input),
        );
        // The picture's own presses are `on_view`'s; a double-click on the bars around it
        // goes full screen too.
        stage.on_double_press_tx(|s: &mut Player, tx| s.double_click_fullscreen(tx.clock()))
    }

    /// Before a movie is open: what to do next.
    fn empty_stage(&self, theme: &Theme, narrow: bool) -> El {
        let (title, hint) = if let Some(d) = self.downloading() {
            (d, String::new())
        } else if let Some(l) = &self.loading {
            (format!("Loading {}…", l.name), String::new())
        } else if self.lib.is_none() {
            (
                "No content loaded".to_string(),
                if cfg!(target_arch = "wasm32") {
                    "Load the 3D Movie Maker content in the movie list, then choose a movie."
                        .to_string()
                } else {
                    "Choose where the 3D Movie Maker content is.".to_string()
                },
            )
        } else {
            (
                "No movie open".to_string(),
                "Choose one from the movie list, open one of your own, or drop a .3mm or \
                 .vmm file here."
                    .to_string(),
            )
        };
        let mut buttons = row().gap(8.0).center();
        let list_hidden = if narrow { !self.drawer } else { !self.sidebar };
        // Full screen has no movie list to show.
        if list_hidden && !self.is_fullscreen() {
            buttons = buttons.child(button(
                theme,
                "empty-list",
                "Show the movie list",
                |s: &mut Player| s.toggle_sidebar(),
            ));
        }
        if self.lib.is_some() && self.loading.is_none() {
            buttons = buttons.child(open_file_button_tagged(
                theme,
                "empty-open",
                "Open a movie…",
                FileRequest::new("Open a 3D Movie Maker movie")
                    .filter("3DMM movies", &["3mm", "vmm"]),
                |s: &mut Player| s.begin_user_open(),
                |s: &mut Player, token, r| s.on_picked(token, r),
            ));
        }
        col()
            .key("stage")
            .grow(1.0)
            .w_full()
            .h_full()
            .min_h(0.0)
            .padding(24.0)
            .gap(12.0)
            .center()
            .fill(theme.stage)
            .child(text(title).font(theme.title).color(theme.text))
            .child(
                text(hint)
                    .font(theme.body)
                    .color(theme.text_dim)
                    .max_w(460.0)
                    .align(Align::Center),
            )
            .child(buttons)
    }

    /// The seek bar: time on screen, the bar, the movie's length.
    fn seek_row(&self, cx: &mut Cx<Self>, theme: &Theme) -> El {
        let total_ms = self.session.as_ref().map_or(0.0, |s| s.total_ms);
        let width = cx
            .layout_size("seek")
            .map_or(600.0, |[w, _]| w - 2.0 * TIME_W - 36.0)
            .max(60.0);
        let time = |ms: f64, key: &str| {
            text(fmt_time(ms))
                .key(key)
                .font(theme.mono)
                .color(theme.text_dim)
                .w(TIME_W)
                .a11y_hidden()
        };
        row()
            .key("seek")
            .w_full()
            .h(SEEK_H)
            .px(10.0)
            .gap(8.0)
            .center_y()
            .fill(theme.panel)
            .child(time(self.pos_ms, "time-now"))
            .child(
                slider_with(
                    theme,
                    "timeline",
                    "Position in the movie",
                    format!("{} of {}", fmt_time(self.pos_ms), fmt_time(total_ms)),
                    (
                        (self.pos_ms / 1000.0) as f32,
                        0.0,
                        ((total_ms / 1000.0) as f32).max(0.001),
                        5.0,
                    ),
                    width,
                    |s: &mut Player, v| s.seek_time(f64::from(v) * 1000.0),
                )
                .disabled(self.session.is_none()),
            )
            .child(time(total_ms, "time-total").align(Align::End))
            // Nothing to seek in yet.
            .opacity(if self.session.is_some() { 1.0 } else { 0.4 })
    }

    /// Transport, speed, sound and full screen. `fullscreen`: the controls over the stage.
    fn controls_row(&self, theme: &Theme, width: f32, fullscreen: bool) -> El {
        let tiny = width < 460.0;
        let mut bar = row()
            .key("controls")
            .w_full()
            .h(CONTROLS_H)
            .px(8.0)
            .gap(4.0)
            .center_y()
            .fill(theme.panel)
            .role("toolbar")
            .label("Playback");
        if !tiny {
            bar = bar.child(
                icon_button(
                    theme,
                    "rewind",
                    &icons::START,
                    "Back to the start",
                    &["Home"],
                    false,
                    |s: &mut Player| s.stop(),
                )
                .help_side(BESIDE),
            );
        }
        bar = bar
            .child(
                icon_button(
                    theme,
                    "prev",
                    &icons::FRAME_BACK,
                    "Previous frame",
                    &["←"],
                    false,
                    |s: &mut Player| s.step_frame(false),
                )
                .help_side(BESIDE),
            )
            .child(
                icon_button(
                    theme,
                    "play",
                    if self.playing {
                        &icons::PAUSE
                    } else {
                        &icons::PLAY
                    },
                    if self.playing { "Pause" } else { "Play" },
                    &["Space"],
                    self.playing,
                    |s: &mut Player| s.toggle_play(),
                )
                .help_side(BESIDE),
            )
            .child(
                icon_button(
                    theme,
                    "next",
                    &icons::FRAME_ON,
                    "Next frame",
                    &["→"],
                    false,
                    |s: &mut Player| s.step_frame(true),
                )
                .help_side(BESIDE),
            );
        if !tiny {
            bar = bar.child(
                icon_button(
                    theme,
                    "end",
                    &icons::END,
                    "To the end",
                    &["End"],
                    false,
                    |s: &mut Player| s.go_end(),
                )
                .help_side(BESIDE),
            );
        }
        // Named with its value ("Playback speed: 2×"), which its label alone doesn't say.
        bar = bar.child(el().w(6.0)).child(
            menu_button(
                theme,
                "speed",
                &speed_label(self.speed),
                &format!("Playback speed: {}", speed_label(self.speed)),
                self.menu == Some(Menu::Speed),
                |s: &mut Player| s.toggle_menu(Menu::Speed),
            )
            .help_side(BESIDE),
        );
        bar = bar.child(el().w(6.0));
        #[cfg(target_arch = "wasm32")]
        if self.audio.is_none() || mm_gui::web::audio_waits_for_gesture() {
            // Any click starts the sound; this one says so.
            bar = bar.child(button(
                theme,
                "sound-on",
                if tiny { "Sound on" } else { "Turn sound on" },
                |s: &mut Player| {
                    s.web.audio_tried = false;
                },
            ));
        }
        if let Some(a) = &self.audio {
            bar = bar.child(
                icon_button(
                    theme,
                    "mute",
                    if a.muted {
                        &icons::MUTED
                    } else {
                        &icons::VOLUME
                    },
                    if a.muted { "Unmute" } else { "Mute" },
                    &["M"],
                    false,
                    |s: &mut Player| s.toggle_mute(),
                )
                .help_side(BESIDE),
            );
            if width >= 560.0 {
                // The volume set, muted or not (the button says which): a step from it
                // moves it, not from nothing.
                let v = a.volume;
                bar = bar.child(
                    slider_with(
                        theme,
                        "volume",
                        "Volume",
                        format!("{:.0} %{}", v * 100.0, if a.muted { ", muted" } else { "" }),
                        (v, 0.0, 1.0, 0.1),
                        90.0,
                        |s: &mut Player, v| s.set_volume(v, true),
                    )
                    .opacity(if a.muted { 0.5 } else { 1.0 })
                    .help_side(BESIDE),
                );
            }
        }
        bar = bar.child(spacer());
        if fullscreen && let Some(s) = &self.session {
            // The status line is hidden in full screen: a click pause, and the scene and
            // frame, here instead.
            let mut what = if self.waits_for_click() {
                "Click the picture to go on".to_string()
            } else {
                String::new()
            };
            if !tiny {
                if !what.is_empty() {
                    what += " · ";
                }
                what += &format!(
                    "scene {}/{} · frame {}",
                    s.cur.scene + 1,
                    s.scenes.len(),
                    s.cur.frame
                );
            }
            if !what.is_empty() {
                bar = bar.child(caption(theme, what).max_lines(1).truncate().min_w(0.0));
            }
        }
        bar.child(
            icon_button(
                theme,
                "fullscreen",
                if fullscreen {
                    &icons::EXIT_FULL_SCREEN
                } else {
                    &icons::FULL_SCREEN
                },
                if fullscreen {
                    "Leave full screen"
                } else {
                    "Full screen"
                },
                &[if fullscreen { "Esc" } else { "F" }],
                false,
                |s: &mut Player| s.toggle_fullscreen(),
            )
            .help_side(BESIDE),
        )
    }

    /// Where the movie is, problems, the sound, and the last message.
    fn status_row(&self, theme: &Theme, narrow: bool) -> El {
        let status = row()
            .key("status")
            .w_full()
            .h(26.0)
            .px(10.0)
            .gap(16.0)
            .center_y()
            .fill(theme.panel);
        if narrow {
            // Room for little: where the movie is, and the last message.
            return status
                .child(label(theme, self.info()).truncate().grow(1.0).min_w(0.0))
                .child(
                    caption(theme, self.status.clone())
                        .truncate()
                        .max_w(140.0)
                        .help_when_truncated(self.status.clone()),
                );
        }
        // The movie's place first; the messages share what is left (whole in the tooltip).
        let msg = |s: String| {
            caption(theme, s.clone())
                .truncate()
                .max_w(280.0)
                .help_when_truncated(s)
        };
        status
            .child(label(theme, self.info()).truncate().grow(1.0).min_w(240.0))
            .child(msg(self.problems()))
            .child(msg(self.sound_status()))
            .child(msg(self.status.clone()))
    }

    /// The open pop-up menu.
    fn menu_el(&self, theme: &Theme, m: Menu) -> El {
        let close = |s: &mut Player| s.menu = None;
        match m {
            Menu::Speed => {
                let items = SPEEDS
                    .iter()
                    .enumerate()
                    .map(|(i, &v)| {
                        menu_choice(
                            theme,
                            &format!("speed-{i}"),
                            &speed_label(v),
                            &(i + 1).to_string(),
                            self.speed == v,
                            move |s: &mut Player, _| {
                                s.set_speed(v);
                                s.menu = None;
                            },
                        )
                    })
                    .collect();
                menu(
                    theme,
                    "menu",
                    "speed",
                    (Side::Top, Align::Start),
                    120.0,
                    items,
                    close,
                )
            }
            Menu::Options => {
                let mut items = vec![
                    menu_heading(theme, "Picture"),
                    menu_item(
                        theme,
                        "opt-smooth",
                        "Smooth (true colour)",
                        "S",
                        Some(self.mode == Mode::Smooth),
                        |s: &mut Player, _| {
                            s.mode = match s.mode {
                                Mode::Faithful => Mode::Smooth,
                                Mode::Smooth => Mode::Faithful,
                            };
                            s.apply_settings();
                        },
                    ),
                    menu_item(
                        theme,
                        "opt-motion",
                        "Smooth motion",
                        "B",
                        Some(self.smooth_motion),
                        |s: &mut Player, _| s.toggle_smooth_motion(),
                    ),
                    menu_item(
                        theme,
                        "opt-text",
                        "Text boxes",
                        "T",
                        Some(self.text),
                        |s: &mut Player, _| {
                            s.text = !s.text;
                            s.apply_settings();
                        },
                    ),
                    menu_item(
                        theme,
                        "opt-exact",
                        "Whole-pixel scaling",
                        "",
                        Some(self.pixel_exact),
                        |s: &mut Player, _| s.pixel_exact = !s.pixel_exact,
                    ),
                    menu_heading(theme, "Render resolution"),
                ];
                for n in 1..=3u32 {
                    items.push(menu_choice(
                        theme,
                        &format!("opt-res-{n}"),
                        &format!("{n}× ({}×{})", 544 * n, 306 * n),
                        "",
                        self.render_scale == n,
                        move |s: &mut Player, _| {
                            s.render_scale = n;
                            s.apply_settings();
                        },
                    ));
                }
                self.edition_menu(theme, &mut items);
                if self.audio.is_some() {
                    items.push(menu_heading(theme, "Music"));
                    items.push(menu_item(
                        theme,
                        "opt-soundfont",
                        "SoundFont…",
                        "",
                        None,
                        |s: &mut Player, tx| {
                            s.menu = None;
                            mm_gui::files::pick_file(
                                tx,
                                FileRequest::new("Choose a General MIDI SoundFont")
                                    .filter("SoundFonts", &["sf2"]),
                                |s: &mut Player, r| s.on_soundfont(r),
                            );
                        },
                    ));
                }
                menu(
                    theme,
                    "menu",
                    "options",
                    (Side::Bottom, Align::End),
                    250.0,
                    items,
                    close,
                )
            }
        }
    }
}

/// `1 movie`, `12 movies`.
fn movies(n: usize) -> String {
    if n == 1 {
        "1 movie".to_string()
    } else {
        format!("{n} movies")
    }
}

/// A folder of the way to the open one, to go back to (`here`: the open one itself).
fn crumb(
    theme: &Theme,
    key: &str,
    name: &str,
    here: bool,
    on_press: impl Fn(&mut Player) + 'static,
) -> El {
    let c = el()
        .key(key)
        .h(26.0)
        .px(5.0)
        .min_w(0.0)
        .radius(5.0)
        .center()
        .child(
            text(name.to_string())
                .font(theme.label)
                .color(if here { theme.text } else { theme.text_dim })
                .max_lines(1)
                .truncate(),
        );
    if here {
        return c;
    }
    c.role("button")
        .label(name)
        .hover_fill(theme.hover)
        .press_fill(theme.press)
        .cursor(mm_gui::rune::Cursor::Pointer)
        .on_press(on_press)
        .focusable(true)
        .keyboard_focus_only()
}

#[cfg(not(target_arch = "wasm32"))]
impl Player {
    /// A file dropped on the window (only `.3mm` and `.vmm` files are accepted).
    fn open_dropped_path(&mut self, p: &std::path::Path) {
        self.selected_movie = self.movies.iter().position(|m| m.path() == Some(p));
        self.reveal_selected();
        self.begin_user_open();
        if self.narrow.get() {
            self.drawer = false;
        }
        self.open_path(p, false);
    }
}
