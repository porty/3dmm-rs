//! The bottom of the window, across its whole width: the scenes as a strip of thumbnails
//! (with Add scene at its end), then the current scene's frames: the scrubber and a lane
//! per actor with its lifetime.

use mm_gui::rune::ScrollSpec;

use super::*;

/// Scene thumbnails in the strip (`THUM` is 144 × 81).
const STRIP_THUMB: (f32, f32) = (112.0, 63.0);
/// The actor names left of the lanes.
const NAME_W: f32 = 120.0;
/// A lane's height, and the room between lanes.
const LANE_H: f32 = 16.0;
const LANE_GAP: f32 = 2.0;

impl Studio {
    /// The scene strip and the timeline.
    pub(crate) fn bottom(&self, cx: &mut Cx<Self>, theme: &Theme) -> El {
        col()
            .key("bottom")
            .w_full()
            .fill(theme.panel)
            .border_sides([1.0, 0.0, 0.0, 0.0], theme.panel_border)
            .child(self.scene_strip(theme))
            .child(self.timeline(cx, theme))
    }

    fn scene_strip(&self, theme: &Theme) -> El {
        let cur = self.cursor().scene;
        let mut tiles = row().key("scene-list-row").gap(6.0).center_y();
        for i in 0..self.scene_count() {
            let name = self
                .project
                .doc()
                .scene_info(i)
                .map(|s| s.name)
                .unwrap_or_default();
            let caption = format!("{}. {}", i + 1, name.trim());
            let img = self.thumbs.get(i).and_then(|t| t.0.as_ref());
            tiles = tiles.child(
                tile(
                    theme,
                    &format!("scene-{i}"),
                    img,
                    &caption,
                    cur == Some(i),
                    STRIP_THUMB,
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
        let add_on = self.library_shows(LibTab::Backgrounds);
        tiles = tiles.child(
            col()
                .key("scene-add")
                .role("button")
                .label("Add a scene")
                .help("Add a scene: choose a background and a camera view")
                .w(STRIP_THUMB.0 + 8.0)
                .h(STRIP_THUMB.1 + 26.0)
                .gap(4.0)
                .radius(6.0)
                .center()
                .border(
                    1.5,
                    if add_on {
                        theme.accent
                    } else {
                        theme.panel_border
                    },
                )
                .border_dash(5.0, 4.0)
                .hover_fill(theme.hover)
                .cursor(mm_gui::rune::Cursor::Pointer)
                .on_press(|s: &mut Studio| s.ask_new_scene())
                .focusable(true)
                .keyboard_focus_only()
                .child(mm_gui::rune::icon(&icons::PLUS, 22.0).color(theme.text_dim))
                .child(caption(theme, "Add scene")),
        );
        row()
            .key("scenes")
            .w_full()
            .px(10.0)
            .pt(8.0)
            .pb(4.0)
            .gap(8.0)
            .child(
                col()
                    .key("scene-strip")
                    .w(0.0)
                    .grow(1.0)
                    .min_w(0.0)
                    .scroll_x()
                    .child(tiles),
            )
    }

    /// Choosing a new scene's background: the library's Backgrounds tab.
    pub(crate) fn ask_new_scene(&mut self) {
        self.set_tool(Tool::Select);
        self.bg_choice = None;
        self.open_library(LibTab::Backgrounds);
        self.status = "Click a background, then a camera view, to add a scene".into();
    }

    pub(crate) fn timeline(&self, cx: &mut Cx<Self>, theme: &Theme) -> El {
        let width = cx
            .layout_size("timeline")
            .map_or(600.0, |[w, _]| w - 20.0)
            .max(200.0);
        let Some((first, last)) = self.frames() else {
            return col()
                .key("timeline")
                .w_full()
                .h(36.0)
                .px(10.0)
                .center_y()
                .child(caption(theme, "Add a scene to start the movie"));
        };
        let frame = self.cursor().frame;
        // The zoom controls' room at the scrub bar's end.
        let zoom_w = 120.0;
        let bar_w = (width - NAME_W - 8.0).max(50.0);
        let scrub = row()
            .w_full()
            .gap(8.0)
            .center_y()
            .child(
                caption(theme, format!("Frame {frame}"))
                    .w(NAME_W)
                    .max_lines(1),
            )
            .child(slider(
                theme,
                "scrub",
                frame as f32,
                first as f32,
                (last as f32).max(first as f32 + 0.001),
                (bar_w - zoom_w - 8.0).max(50.0),
                |s: &mut Studio, v| s.set_frame(v.round() as i32),
            ))
            .child(
                row()
                    .w(zoom_w)
                    .gap(2.0)
                    .center_y()
                    .child(icon_button(
                        theme,
                        "zoom-out",
                        &icons::MINUS,
                        "Zoom the lanes out",
                        &["Ctrl+Wheel"],
                        false,
                        |s: &mut Studio| s.zoom_timeline(0.5),
                    ))
                    .child(icon_button(
                        theme,
                        "zoom-in",
                        &icons::PLUS,
                        "Zoom the lanes in",
                        &["Ctrl+Wheel"],
                        false,
                        |s: &mut Studio| s.zoom_timeline(2.0),
                    ))
                    .child(icon_button(
                        theme,
                        "zoom-fit",
                        &icons::FIT,
                        "Fit the scene in the lanes",
                        &[],
                        self.zoom <= 1.0,
                        |s: &mut Studio| s.zoom = 1.0,
                    )),
            );
        // One lane per actor: its lifetime in the scene. The names stay put; the bars
        // scroll sideways when zoomed in. A press or drag on the bars seeks (and selects
        // the lane's actor).
        let actors: Vec<(i32, i32, i32)> = self
            .preview
            .as_ref()
            .and_then(|p| p.movie.data.scenes.get(self.cursor().scene?))
            .map(|s| {
                s.actors
                    .iter()
                    .map(|a| (a.arid, a.first_frame, a.last_frame.unwrap_or(a.first_frame)))
                    .collect()
            })
            .unwrap_or_default();
        if actors.is_empty() {
            return col()
                .key("timeline")
                .w_full()
                .px(10.0)
                .pb(8.0)
                .gap(6.0)
                .child(scrub)
                .child(caption(theme, "No actors in this scene yet."));
        }
        let lanes_w = bar_w * self.zoom;
        let span = (last - first).max(1) as f32;
        let at = |f: i32| ((f - first) as f32 / span).clamp(0.0, 1.0) * (lanes_w - 2.0);
        let mut names = col().w(NAME_W).gap(LANE_GAP);
        let mut bars = col().w(lanes_w).gap(LANE_GAP);
        for &(arid, a, b) in &actors {
            let picked = self.selected == Some(arid);
            let (x0, x1) = (at(a), at(b.max(a)));
            let color = if picked { theme.accent } else { theme.text_dim };
            names = names.child(
                caption(theme, self.actor_name(arid))
                    .key(format!("lane-{arid}").as_str())
                    .max_lines(1)
                    .w(NAME_W)
                    .h(LANE_H)
                    .center_y()
                    .cursor(mm_gui::rune::Cursor::Pointer)
                    .on_press(move |s: &mut Studio| {
                        s.select_actor(arid);
                        if let Some(sc) = s.cursor().scene {
                            let f = s.cursor().frame;
                            if f < a || f > b {
                                s.goto(sc, a);
                            }
                        }
                    }),
            );
            bars = bars.child(
                el().key(format!("lane-{arid}-bar").as_str())
                    .w(lanes_w)
                    .h(LANE_H)
                    .center_y()
                    .child(
                        el().w(lanes_w).h(12.0).radius(3.0).fill(theme.track).child(
                            el().absolute(x0, 0.0)
                                .size((x1 - x0).max(4.0), 12.0)
                                .radius(3.0)
                                .fill(color),
                        ),
                    ),
            );
        }
        // The playhead: a line across every lane.
        let n = actors.len() as f32;
        let lanes_h = n * LANE_H + (n - 1.0) * LANE_GAP;
        bars = bars.child(
            el().key("playhead")
                .absolute(at(frame), 0.0)
                .size(2.0, lanes_h)
                .fill(theme.text),
        );
        let seek = move |s: &mut Studio, x: f32| {
            let f = first + ((x / lanes_w.max(1.0)) * span).round() as i32;
            s.set_frame(f.clamp(first, last));
        };
        let arids: Vec<i32> = actors.iter().map(|a| a.0).collect();
        let bars = bars
            .key("lanes")
            .cursor(mm_gui::rune::Cursor::Pointer)
            .on_drag(move |s: &mut Studio, d, _tx| match d.phase {
                mm_gui::rune::Phase::Down => {
                    let lane = (d.y / (LANE_H + LANE_GAP)).max(0.0) as usize;
                    if let Some(&arid) = arids.get(lane) {
                        s.select_actor(arid);
                    }
                    seek(s, d.x);
                }
                mm_gui::rune::Phase::Move => seek(s, d.x),
                mm_gui::rune::Phase::Up => {}
            });
        col()
            .key("timeline")
            .w_full()
            .px(10.0)
            .pb(8.0)
            .gap(6.0)
            .child(scrub)
            .child(
                row()
                    .key("lanes-box")
                    .w_full()
                    .max_h(90.0)
                    .gap(8.0)
                    .scroll(ScrollSpec::default())
                    .on_wheel(|s: &mut Studio, e: mm_gui::rune::WheelEvent, _tx| {
                        if !(e.mods.cmd || e.mods.ctrl) || e.dy == 0.0 {
                            return false;
                        }
                        s.zoom_timeline(if e.dy > 0.0 { 1.25 } else { 0.8 });
                        true
                    })
                    .child(names)
                    .child(
                        col()
                            .key("lanes-scroll")
                            .grow(1.0)
                            .min_w(0.0)
                            .scroll_x()
                            .child(bars),
                    ),
            )
    }

    /// Zooms the lanes by `by` (1 fits the scene; up to 32 times).
    pub(crate) fn zoom_timeline(&mut self, by: f32) {
        self.zoom = (self.zoom * by).clamp(1.0, 32.0);
    }
}
