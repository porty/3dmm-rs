//! The bottom of the window, across its whole width: the scenes as a strip of thumbnails
//! (with Add scene at its end), then the current scene's frames: the scrubber, a lane with
//! the camera changes and one per actor with its lifetime, and the scene's end, which drags.

use mm_gui::rune::{Drag, Phase, ScrollSpec};

use super::scene_time::{EndDrag, Pace, frames_text, lanes_room, left_text, walk_color};
use super::*;
use mm_gui::widgets::SLIDER_KNOB;

/// Scene thumbnails in the strip (`THUM` is 144 × 81).
const STRIP_THUMB: (f32, f32) = (112.0, 63.0);
/// The actor names left of the lanes.
const NAME_W: f32 = 120.0;
/// A lane's height, and the room between lanes.
const LANE_H: f32 = 16.0;
const LANE_GAP: f32 = 2.0;
/// The note in the camera lane (how far a recording is from the end), and how wide the
/// handle of the scene's end is.
const NOTE_W: f32 = 108.0;
const HANDLE_W: f32 = 10.0;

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
        // A recording moves the scrubber, the playhead and its actor's lane as it goes.
        let frame = self.frame_shown();
        let walk = self.walk();
        let end = walk.map_or(last, |w| w.end);
        let room = match self.end_drag {
            Some(d) => d.room,
            None => lanes_room(first, last, end),
        };
        // The scrubber and the lanes are as wide, over the same frames, so that its knob is
        // above the playhead; Trim, + Frame and the zoom are beside both.
        let side_w = 138.0;
        let bar_w = (width - NAME_W - side_w - 16.0).max(50.0);
        let frames = (first, last);
        // Where the scene ends as shown: dragged there, or pushed on by the walk.
        let ends = self.end_drag.map_or(last, |d| d.to).max(end.min(room));
        let lanes_w = bar_w * self.zoom;
        // The middle of a frame's line (that of the knob at its ends).
        let edge = SLIDER_KNOB / 2.0;
        let span = (room - first).max(1) as f32;
        let place = move |w: f32, f: i32| {
            edge + (f.clamp(first, room) - first) as f32 / span * (w - SLIDER_KNOB)
        };
        // (Not over the knob.)
        let beyond = place(bar_w, ends).max(place(bar_w, frame) + edge);
        let pitch = (lanes_w - SLIDER_KNOB) / span;
        let at = |f: i32| place(lanes_w, f);
        let scrub = row()
            .w_full()
            .gap(8.0)
            .center_y()
            .child(
                caption(theme, format!("Frame {}", frame - first + 1))
                    .w(NAME_W)
                    .max_lines(1),
            )
            .child(
                slider(
                    theme,
                    "scrub",
                    frame as f32,
                    first as f32,
                    room as f32,
                    bar_w,
                    move |s: &mut Studio, v| s.set_frame((v.round() as i32).clamp(first, last)),
                )
                // Past the scene's end there are no frames to go to.
                .child(
                    el().key("scrub-beyond")
                        .absolute(beyond, 8.0)
                        .size((bar_w - beyond).max(0.0), 4.0)
                        .fill(theme.panel.alpha(0.7)),
                ),
            )
            .child(
                row()
                    .w(side_w)
                    .gap(6.0)
                    .center_y()
                    .child(
                        menu_button(
                            theme,
                            "trim",
                            "Trim",
                            "End or start the scene at this frame",
                            self.menu == Some(Menu::Trim),
                            |s: &mut Studio| s.toggle_menu(Menu::Trim),
                        )
                        .help_side(Side::Top),
                    )
                    .child(
                        tip(
                            button(theme, "frame-add", "+ Frame", |s: &mut Studio| {
                                s.extend_scene()
                            }),
                            "Add a frame at the end of the scene",
                            &["+"],
                        )
                        .help_side(Side::Top),
                    ),
            );
        let zoom = row()
            .w(side_w)
            .gap(2.0)
            .justify_end()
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
            ));
        // The camera's lane, then one per actor: its lifetime in the scene (as the live
        // picture of a recording has it). The names stay put; the bars scroll sideways when
        // zoomed in. A press or drag on the bars seeks (and selects the lane's actor).
        let scene = self.cursor().scene;
        let live = (self.scratch.as_ref())
            .filter(|_| self.recording().is_some())
            .map(|s| &s.preview);
        let actors: Vec<(i32, i32, i32)> = live
            .or(self.preview.as_ref())
            .and_then(|p| p.movie.data.scenes.get(scene?))
            .map(|s| {
                s.actors
                    .iter()
                    .map(|a| (a.arid, a.first_frame, a.last_frame.unwrap_or(a.first_frame)))
                    .collect()
            })
            .unwrap_or_default();
        let track = || {
            el().absolute(at(first) - 1.0, 2.0)
                .size(at(ends) - at(first) + 2.0, 12.0)
                .radius(3.0)
                .fill(theme.track)
        };
        let mut names = col().w(NAME_W).gap(LANE_GAP).child(
            caption(theme, "Camera")
                .key("lane-camera")
                .max_lines(1)
                .w(NAME_W)
                .h(LANE_H)
                .center_y(),
        );
        let mut cameras = el().key("camera-lane").w(lanes_w).h(LANE_H).child(track());
        for (f, view) in self.camera_changes() {
            let what = format!("Camera {} from frame {}", view + 1, f - first + 1);
            cameras = cameras.child(
                el().key(format!("cam-mark-{f}").as_str())
                    .role("button")
                    .label(what.as_str())
                    .help(format!("{what} (right-click: change or remove it)"))
                    .help_side(Side::Top)
                    .absolute(at(f) - 1.0, 0.0)
                    .h(LANE_H)
                    .min_w(16.0)
                    .px(4.0)
                    .radius(3.0)
                    .center()
                    .fill(theme.accent)
                    .border(1.0, theme.panel)
                    .cursor(mm_gui::rune::Cursor::Pointer)
                    .on_press(move |s: &mut Studio| s.set_frame(f))
                    .on_secondary_press(move |s: &mut Studio, _, _| {
                        s.playing = false;
                        s.menu = Some(Menu::CameraMark(f));
                    })
                    .focusable(true)
                    .keyboard_focus_only()
                    .child(
                        mm_gui::text(format!("{}", view + 1))
                            .font(theme.section)
                            .color(theme.on_accent),
                    ),
            );
        }
        let mut bars = col().w(lanes_w).gap(LANE_GAP).child(cameras);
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
            let mut lane = el()
                .key(format!("lane-{arid}-bar").as_str())
                .w(lanes_w)
                .h(LANE_H)
                .child(track())
                .child(
                    el().absolute(x0 - 1.0, 2.0)
                        .size((x1 - x0 + 2.0).max(4.0), 12.0)
                        .radius(3.0)
                        .fill(color),
                );
            if let Some(w) = walk.filter(|w| w.arid == arid) {
                lane = lane.child(
                    el().key("walk-bar")
                        .absolute(at(w.from) - 1.0, 2.0)
                        .size((at(w.end) - at(w.from) + 2.0).max(4.0), 12.0)
                        .radius(3.0)
                        .fill(walk_color(theme)),
                );
            }
            bars = bars.child(lane);
        }
        let n = actors.len() as f32 + 1.0;
        let lanes_h = n * LANE_H + (n - 1.0) * LANE_GAP;
        // What a drag of the end would cut.
        if let Some(d) = self.end_drag.filter(|d| d.to < d.last) {
            bars = bars.child(
                el().key("end-cut")
                    .absolute(at(d.to) + 1.0, 0.0)
                    .size(at(d.last) - at(d.to), lanes_h)
                    .fill(theme.panel.alpha(0.75)),
            );
        }
        // The playhead: a line across every lane.
        bars = bars.child(
            el().key("playhead")
                .absolute(at(frame) - 1.0, 0.0)
                .size(2.0, lanes_h)
                .fill(match walk {
                    Some(_) if self.recording().is_some() => walk_color(theme),
                    _ => theme.text,
                }),
        );
        // The scene's end, just after its last frame.
        let handle_x = at(self.end_drag.map_or(last, |d| d.to)) + 1.0;
        bars = bars.child(self.end_handle(theme, (handle_x, lanes_h), last, pitch, room));
        let note = match (self.end_drag, walk) {
            (Some(d), _) if d.to != d.last => Some((
                if d.to < d.last {
                    format!("{} cut", frames_text(d.last - d.to))
                } else {
                    format!("{} added", frames_text(d.to - d.last))
                },
                format!("Ends at frame {}", d.to - first + 1),
                at(d.to),
                (theme.accent, theme.on_accent),
            )),
            (None, Some(w)) => Some((
                left_text(frames, w.end),
                String::new(),
                at(w.end),
                (Pace::of(frames, w.end).color(theme), theme.panel),
            )),
            _ => None,
        };
        if let Some((text, ends, x, (color, ink))) = note {
            let text = if ends.is_empty() {
                text
            } else {
                format!("{ends} · {text}")
            };
            let w = if ends.is_empty() {
                NOTE_W
            } else {
                2.0 * NOTE_W
            };
            // Beside the line, on the side with the room (before the end's handle).
            let x = if x >= w + 4.0 {
                x - w - 4.0
            } else {
                x + HANDLE_W + 6.0
            };
            bars = bars.child(
                row()
                    .key("walk-note")
                    .role("status")
                    .label(text.as_str())
                    .absolute(x, 0.0)
                    .size(w, LANE_H)
                    .radius(3.0)
                    .center()
                    .fill(color)
                    .child(mm_gui::text(text).font(theme.label).color(ink).max_lines(1)),
            );
        }
        let seek = move |s: &mut Studio, x: f32| {
            let f = first.saturating_add(((x - edge) / pitch).round() as i32);
            s.set_frame(f.clamp(first, last));
        };
        let arids: Vec<i32> = actors.iter().map(|a| a.0).collect();
        let bars = bars
            .key("lanes")
            .cursor(mm_gui::rune::Cursor::Pointer)
            .on_drag(move |s: &mut Studio, d, _tx| match d.phase {
                Phase::Down => {
                    let lane = (d.y / (LANE_H + LANE_GAP)).max(0.0) as usize;
                    if let Some(&arid) = lane.checked_sub(1).and_then(|i| arids.get(i)) {
                        s.select_actor(arid);
                    }
                    seek(s, d.x);
                }
                Phase::Move => seek(s, d.x),
                Phase::Up => {}
            });
        let mut lanes = col().grow(1.0).min_w(0.0).gap(LANE_GAP);
        lanes = lanes.child(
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
        );
        if actors.is_empty() {
            lanes = lanes.child(caption(theme, "No actors in this scene yet."));
        }
        col()
            .key("timeline")
            .w_full()
            .px(10.0)
            .pb(8.0)
            .gap(6.0)
            .child(scrub)
            .child(row().w_full().gap(8.0).child(lanes).child(zoom))
    }

    /// The handle at the scene's end, `(x, height)` in the lanes: dragged left it cuts what
    /// comes after, dragged right it adds frames, both on the release.
    fn end_handle(
        &self,
        theme: &Theme,
        (x, h): (f32, f32),
        last: i32,
        pitch: f32,
        room: i32,
    ) -> El {
        const TIP: &str = "The scene's end: drag it to trim the scene, or to make it longer";
        let dragged = self.end_drag.is_some();
        el().key("end-handle")
            .role("slider")
            .label(TIP)
            .help(TIP)
            .a11y_value(format!("Frame {}", self.frame_no(last)))
            .range_value(
                f64::from(self.frame_no(last)),
                1.0,
                f64::from(self.frame_no(room)),
            )
            .range_step(1.0)
            .help_side(Side::Top)
            .absolute(x, 0.0)
            .size(HANDLE_W, h)
            .hit()
            .cursor(mm_gui::rune::Cursor::ResizeEw)
            .on_drag(move |s: &mut Studio, d: &mut Drag, tx| match d.phase {
                Phase::Down => {
                    s.playing = false;
                    s.end_drag = s.cursor().scene.map(|scene| EndDrag {
                        scene,
                        last,
                        to: last,
                        pitch,
                        room,
                    });
                }
                Phase::Move => {
                    s.drag_end(d.dx);
                    tx.instant();
                }
                Phase::Up => s.drop_end(d.cancelled()),
            })
            .focusable(true)
            .keyboard_focus_only()
            .on_step(move |s: &mut Studio, n, _tx| {
                let first = s.frames().map_or(last, |f| f.0);
                s.trim_end(last.saturating_add(n).max(first));
            })
            .child(el().absolute(0.0, 0.0).size(2.0, h).fill(if dragged {
                theme.accent
            } else {
                theme.text_dim
            }))
            .child(
                el().absolute(0.0, 0.0)
                    .size(HANDLE_W, LANE_H)
                    .radius(3.0)
                    .center()
                    .fill(if dragged {
                        theme.accent
                    } else {
                        theme.text_dim
                    })
                    .child(el().size(2.0, 8.0).radius(1.0).fill(theme.panel)),
            )
    }

    /// The scene's end was dragged `dx` points from where it was.
    pub(crate) fn drag_end(&mut self, dx: f32) {
        let Some(d) = self.end_drag else { return };
        let Some(first) = self.drag_scene(&d) else {
            self.end_drag = None;
            return;
        };
        let by = (dx / d.pitch.max(0.001)).round() as i32;
        let mut to = d.last.saturating_add(by).min(d.room).max(first);
        if to < d.last && !self.may_trim() {
            to = d.last;
        }
        self.end_drag = Some(EndDrag { to, ..d });
        if to == d.last && self.env.is_none() {
            return;
        }
        self.status = format!(
            "The scene's end: frame {} (release to end it there, Esc cancels)",
            to - first + 1
        );
    }

    /// The first frame of the scene whose end is dragged, while it is still the current one
    /// and ends where it did.
    fn drag_scene(&self, d: &EndDrag) -> Option<i32> {
        let (first, last) = self.frames()?;
        (self.cursor().scene == Some(d.scene) && last == d.last).then_some(first)
    }

    /// The scene's end was let go: the scene ends there, unless the drag was cancelled or
    /// the scene changed meanwhile.
    pub(crate) fn drop_end(&mut self, cancelled: bool) {
        let Some(d) = self.end_drag.take() else {
            return;
        };
        if cancelled {
            self.status = "Cancelled".into();
        } else if d.to == d.last && self.env.is_none() {
            // (The status says why it can't be cut.)
        } else if d.to == d.last {
            self.status = "The scene ends where it did".into();
        } else if self.drag_scene(&d).is_some() {
            self.trim_end(d.to);
        }
    }

    /// Zooms the lanes by `by` (1 fits the scene; up to 32 times).
    pub(crate) fn zoom_timeline(&mut self, by: f32) {
        self.zoom = (self.zoom * by).clamp(1.0, 32.0);
    }
}
