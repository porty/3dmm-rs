//! Around the stage: the tools and the camera view over it, playing and the scrubber under
//! it, and the names and the recording's badge drawn on it.

use mm_gui::text;
use mm_gui::widgets::{Segment, segmented, slider_with};

use crate::look;

use super::*;

/// A name over an actor on the stage.
#[derive(Debug, Clone, PartialEq)]
pub struct Tag {
    pub name: String,
    /// Where its box's top is, in stage pixels.
    pub at: (f32, f32),
    /// The selected actor's (the others are only referred to).
    pub selected: bool,
}

impl Studio {
    /// Over the stage: the tools as one segmented control (icons only where there is no room
    /// for their names), and the camera view.
    pub(crate) fn tool_bar(&self, theme: &Theme, width: f32) -> El {
        let fit = self.fit();
        let busy = self.points.is_some() || matches!(self.tool, Tool::Place(_));
        let icon_only = match (busy, fit.small()) {
            (true, _) => width < 960.0,
            (false, true) => width < 1120.0,
            (false, false) => width < 740.0,
        };
        let tools: [(&str, &'static mm_gui::rune::Icon, &str, Tool, &str, &str); 5] = [
            (
                "tool-select",
                &icons::POINTER,
                "Select",
                Tool::Select,
                "Select and move actors and text boxes",
                "V",
            ),
            (
                "tool-record",
                &icons::RECORD,
                "Record",
                Tool::Record,
                "Drag to record the selected actor's walk",
                "R",
            ),
            (
                "tool-points",
                &icons::POINTS,
                "Points",
                Tool::Points,
                "Click the points of a walk (Enter finishes)",
                "P",
            ),
            (
                "tool-text",
                &icons::TEXT,
                "Story Text",
                Tool::Text { story: true },
                "Drag a rectangle for a story text box",
                "T",
            ),
            (
                "tool-credits",
                &icons::CREDITS,
                "Credits",
                Tool::Text { story: false },
                "Drag a rectangle for scrolling credits",
                "C",
            ),
        ];
        let segs: Vec<Segment> = tools
            .iter()
            .map(|(key, icon, label, _, tipt, k)| Segment {
                key: key.to_string(),
                icon: Some(*icon),
                label: label.to_string(),
                tip: tipt.to_string(),
                keys: vec![k.to_string()],
                icon_only,
            })
            .collect();
        let selected = tools.iter().position(|t| t.3 == self.tool);
        let mut r = row()
            .key("tools")
            .w_full()
            .h(fit.stage_head())
            .px(if fit.small() { 8.0 } else { 12.0 })
            .gap(if fit.small() { 6.0 } else { 8.0 })
            .center_y()
            .child(segmented(
                theme,
                "tool-group",
                &segs,
                selected,
                move |s: &mut Studio, i| s.set_tool(tools[i].3),
            ));
        if fit.small() && !busy {
            // (In a window with the height for it they have a row of their own.)
            r = r
                .child(self.transform_tools(
                    theme,
                    !(580.0..800.0).contains(&width),
                    width >= 580.0,
                ))
                .children(self.transform_reset(theme).filter(|_| width >= 660.0));
        }
        if let Tool::Place(_) = self.tool {
            r = r.child(
                caption(theme, "Placing: click the floor (Esc cancels)")
                    .key("placing-note")
                    .max_lines(1),
            );
        }
        if let Some(p) = &self.points {
            r = r
                .child(
                    button(
                        theme,
                        "points-finish",
                        &format!("Finish ({})", p.points.len()),
                        |s: &mut Studio| {
                            s.finish_points();
                        },
                    )
                    .help("Record the walk through the points clicked")
                    .help_keys(["Enter"]),
                )
                .child(
                    button(theme, "points-hold", "Stand 1 s", |s: &mut Studio| {
                        s.hold_point()
                    })
                    .help("Stand still for a second at the last point"),
                );
        }
        let ground = if icon_only {
            icon_button(
                theme,
                "ground",
                &icons::GROUND,
                "Respect ground",
                &["G"],
                self.ground,
                |s: &mut Studio| s.ground = !s.ground,
            )
            .help("Respect ground: paths stay on or above the floor")
            .role("checkbox")
            .checked(self.ground)
        } else {
            toggle_button(
                theme,
                "ground",
                "Respect ground",
                self.ground,
                |s: &mut Studio| s.ground = !s.ground,
            )
            .help("Paths stay on or above the floor")
            .help_keys(["G"])
        };
        r = r.child(ground).child(spacer());
        if self.frames().is_some() {
            r = r.child(self.camera_button(theme));
        }
        r
    }

    /// Under the stage: play, a frame either way, the scrubber over the scene's frames, and
    /// where the cursor is.
    pub(crate) fn transport(&self, cx: &mut Cx<Self>, theme: &Theme) -> El {
        let fit = self.fit();
        let b = |key: &str,
                 icon: &'static mm_gui::rune::Icon,
                 help: &str,
                 keys: &[&str],
                 f: fn(&mut Studio)| {
            icon_button(
                theme,
                key,
                icon,
                help,
                keys,
                false,
                move |s: &mut Studio| {
                    if s.frames().is_some() {
                        f(s)
                    }
                },
            )
            .help_side(Side::Top)
            .w(32.0)
        };
        let size = if fit.small() { 34.0 } else { 40.0 };
        let (pic, what) = if self.playing {
            (&icons::PAUSE, "Pause")
        } else {
            (&icons::PLAY, "Play from here")
        };
        let play = el()
            .key("play")
            .role("button")
            .label(what)
            .help(what)
            .help_keys(["Space"])
            .help_side(Side::Top)
            .size(size, size)
            .min_w(size)
            .radius(size / 2.0)
            .center()
            .fill(theme.text)
            .hover_fill(mm_gui::Color::WHITE)
            .press_fill(theme.text_dim)
            .cursor(mm_gui::rune::Cursor::Pointer)
            .focusable(true)
            .keyboard_focus_only()
            .on_press(|s: &mut Studio| s.toggle_play())
            .child(mm_gui::rune::icon(pic, size * 0.6).color(theme.bg));
        let buttons = row()
            .key("transport-buttons")
            .gap(2.0)
            .center_y()
            .child(b(
                "frame-first",
                &icons::START,
                "The scene's first frame",
                &["Home"],
                Studio::goto_first_frame,
            ))
            .child(b(
                "frame-prev",
                &icons::FRAME_BACK,
                "One frame back",
                &["←"],
                |s| s.step_frame(-1),
            ))
            .child(play)
            .child(b(
                "frame-next",
                &icons::FRAME_ON,
                "One frame on",
                &["→"],
                |s| s.step_frame(1),
            ))
            .child(b(
                "frame-last",
                &icons::END,
                "The scene's last frame",
                &["End"],
                Studio::goto_last_frame,
            ));
        let mut bar = row()
            .key("transport")
            .w_full()
            .h(fit.transport())
            .px(12.0)
            .gap(12.0)
            .center_y()
            .child(buttons);
        if let Some(f) = self
            .back_to()
            .filter(|_| !self.playing && !self.gesture_live())
        {
            let text = format!("Back to {}", self.frame_no(f));
            bar = bar.child(
                look::big_button(
                    theme,
                    "back-to-start",
                    &text,
                    Some(&icons::BACK_TO),
                    look::Kind::Plain,
                    fit.button() - 4.0,
                )
                .px(10.0)
                .help("To the frame the last recording began at, for the next actor")
                .help_keys(["B"])
                .help_side(Side::Top)
                .on_press(|s: &mut Studio| s.go_back()),
            );
        }
        if let Some((first, last)) = self.frames() {
            let frame = self.frame_shown();
            let end = scene_time::length_shown((first, last), frame) + first - 1;
            let w = cx
                .layout_size("scrub-box")
                .map_or(300.0, |[w, _]| w)
                .max(40.0);
            let th = Theme {
                knob: theme.accent,
                ..*theme
            };
            bar = bar.child(
                el().key("scrub-box")
                    .w(0.0)
                    .grow(1.0)
                    .min_w(40.0)
                    .h(20.0)
                    .child(
                        slider_with(
                            &th,
                            "scrub",
                            "Frame",
                            format!("{} of {}", frame - first + 1, end - first + 1),
                            (frame as f32, first as f32, end.max(first + 1) as f32, 1.0),
                            w,
                            move |s: &mut Studio, v| {
                                s.set_frame((v.round() as i32).clamp(first, last))
                            },
                        )
                        .help_side(Side::Top),
                    ),
            );
            bar = bar.child(
                row()
                    .key("position")
                    .role("status")
                    .label(self.position_text())
                    .gap(4.0)
                    .center_y()
                    .child(
                        text(format!("{}", frame - first + 1))
                            .font(look::H2)
                            .color(theme.text),
                    )
                    .child(
                        text(format!("/ {}", end - first + 1))
                            .font(look::H2)
                            .color(theme.text_dim),
                    ),
            );
        } else {
            bar = bar.child(caption(theme, self.position_text()).key("position"));
        }
        bar
    }

    /// Where the picture is in the stage's box: its left and top, and points a stage pixel.
    pub(crate) fn picture_at(&self, cx: &mut Cx<Self>) -> (f32, f32, f32) {
        let (bw, bh) = cx
            .layout_size("stage-box")
            .map_or((0.0, 0.0), |[w, h]| (w, h));
        let (fw, fh) = stage::stage_size();
        let k = (bw / fw as f32).min(bh / fh as f32).max(0.0);
        let at = ((bw - fw as f32 * k) / 2.0, (bh - fh as f32 * k) / 2.0, k);
        self.picture.set(at);
        at
    }

    /// The names over the actors, as of the picture on the stage: the selected one's, and
    /// while recording that of the one to finish with, with the frame it stops at.
    pub(crate) fn name_tags(&self, state: &FrameState, cam: &mm_render::Camera) -> Vec<Tag> {
        let one = |arid: i32, name: String, selected: bool| {
            let at = SelectBox::of(state, arid)?.crown(cam)?;
            Some(Tag { name, at, selected })
        };
        let with = (self.recording().and(self.finish_target()))
            .and_then(|t| one(t.arid?, self.finish_name(Some(t)), false));
        // (The transform tools' handles and their amounts go there instead.)
        let own = (self.selected.filter(|_| self.transform_kind().is_none()))
            .and_then(|a| one(a, self.actor_name(a), true));
        with.into_iter().chain(own).collect()
    }

    /// What is drawn over the picture: the names, and what is being recorded.
    pub(crate) fn stage_marks(&self, cx: &mut Cx<Self>, theme: &Theme) -> Vec<El> {
        /// Room for a name, which is in the middle of it.
        const W: f32 = 200.0;
        const H: f32 = 26.0;
        const BADGE_W: f32 = 320.0;
        let (ox, oy, k) = self.picture_at(cx);
        if k <= 0.0 || self.shown.is_none() || self.empty_state(theme).is_some() {
            return Vec::new();
        }
        let (pw, ph) = {
            let (w, h) = stage::stage_size();
            (w as f32 * k, h as f32 * k)
        };
        let mut v = self.transform_marks((ox, oy, k));
        for (i, t) in self.tags.iter().enumerate() {
            let x = (t.at.0 * k).clamp(30.0, (pw - 30.0).max(30.0));
            let y = (t.at.1 * k - H - 4.0).clamp(2.0, (ph - H - 2.0).max(2.0));
            // (Not under the recording's badge, which says who it is as well.)
            if t.selected && self.recording().is_some() && y < 46.0 && x < BADGE_W {
                continue;
            }
            let (fill, ink) = match t.selected {
                true => (theme.accent, theme.on_accent),
                false => (look::rgb(0x202032), theme.text),
            };
            v.push(
                row()
                    .key(format!("name-tag-{i}").as_str())
                    .instant_changes()
                    .absolute(ox + x - W / 2.0, oy + y)
                    .size(W, H)
                    .center()
                    .child(
                        el().key(format!("name-tag-{i}-text").as_str())
                            .role("note")
                            .label(t.name.as_str())
                            .h(H)
                            .max_w(W)
                            .px(9.0)
                            .radius(6.0)
                            .center()
                            .fill(fill)
                            .child(
                                text(t.name.clone())
                                    .font(look::STRONG)
                                    .color(ink)
                                    .max_lines(1)
                                    .truncate(),
                            ),
                    ),
            );
        }
        if let (Some(w), Some(frames)) = (self.recording(), self.frames()) {
            let left = self.countdown(frames, w.end).0;
            v.push(
                row()
                    .key("recording-badge")
                    .absolute(ox + 14.0, oy + 12.0)
                    .h(30.0)
                    .px(12.0)
                    .gap(8.0)
                    .radius(15.0)
                    .center_y()
                    .fill(look::rgb(0xad2142))
                    .child(el().size(9.0, 9.0).radius(4.5).fill(mm_gui::Color::WHITE))
                    .child(
                        text(format!("Recording {}", self.actor_name(w.arid)))
                            .font(look::STRONG)
                            .color(mm_gui::Color::WHITE)
                            .max_lines(1),
                    )
                    .child(
                        text(left.clone())
                            .key("frames-left")
                            .role("status")
                            .label(left)
                            .font(look::STRONG)
                            .color(mm_gui::Color::WHITE)
                            .max_lines(1),
                    ),
            );
        }
        v
    }
}
