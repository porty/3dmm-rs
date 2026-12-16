//! The line over the timeline: the scene, what is going on, the zoom and Trim scene's bar.

use super::*;

impl Studio {
    /// Under an empty stage.
    pub(super) fn no_scene(&self, theme: &Theme, head: f32) -> El {
        row().w_full().h(head).center_y().child(caption(
            theme,
            "The scene's frames will be here: its camera, actors and sounds, each on a row.",
        ))
    }

    pub(super) fn timeline_head(&self, theme: &Theme, frames: (i32, i32)) -> El {
        let fit = self.fit();
        let h = fit.button() - 4.0;
        let mut r = row()
            .key("timeline-head")
            .gap(if fit.small() { 6.0 } else { 10.0 })
            .center_y()
            .child(self.scene_pick(theme, h))
            .child(
                text(self.scene_name())
                    .key("scene-name")
                    .font(look::H2)
                    .color(theme.text)
                    .max_lines(1)
                    .truncate()
                    .w(0.0)
                    .grow(1.0)
                    .min_w(0.0),
            );
        for e in self.head_notes(theme, frames) {
            r = r.child(e);
        }
        let zoom = |key: &str, pic, what: &str, f: fn(&mut Studio)| {
            icon_button(
                theme,
                key,
                pic,
                what,
                &["Ctrl+Wheel"],
                false,
                move |s: &mut Studio| f(s),
            )
            .help_side(Side::Top)
            .w(30.0)
        };
        r = r
            .child(
                tip(
                    button(theme, "frame-add", "+ Frame", |s: &mut Studio| {
                        s.extend_scene()
                    })
                    .h(h),
                    "Add a frame at the end of the scene",
                    &["+"],
                )
                .help_side(Side::Top),
            )
            .child(
                row()
                    .key("zoom")
                    .child(zoom(
                        "zoom-out",
                        &icons::MINUS,
                        "Zoom the timeline out",
                        |s| s.zoom_timeline(0.5),
                    ))
                    .child(zoom("zoom-in", &icons::PLUS, "Zoom the timeline in", |s| {
                        s.zoom_timeline(2.0)
                    }))
                    .child(
                        zoom("zoom-fit", &icons::FIT, "Show the whole scene", |s| {
                            s.zoom_timeline(0.0)
                        })
                        .disabled(self.zoom <= 1.0)
                        .opacity(if self.zoom <= 1.0 {
                            0.45
                        } else {
                            1.0
                        }),
                    ),
            );
        let open = self.menu == Some(Menu::Trim);
        r.child(
            row()
                .key("trim-group")
                .gap(1.0)
                .child(
                    look::big_button(
                        theme,
                        "trim",
                        "Trim scene",
                        Some(&icons::SCISSORS),
                        Kind::Plain,
                        h,
                    )
                    .px(10.0)
                    .corners([8.0, 0.0, 0.0, 8.0])
                    .help("Choose where the scene ends, and see what goes")
                    .help_side(Side::Top)
                    .on_press(|s: &mut Studio| s.start_trim()),
                )
                .child(
                    el().key("trim-menu")
                        .role("button")
                        .label("End or start the scene at this frame")
                        .help("End or start the scene at this frame")
                        .help_side(Side::Top)
                        .has_popup(mm_gui::rune::HasPopup::Menu)
                        .expanded(open)
                        .size(26.0, h)
                        .corners([0.0, 8.0, 8.0, 0.0])
                        .center()
                        .fill(if open { theme.hover } else { theme.track })
                        .hover_fill(theme.hover)
                        .press_fill(theme.press)
                        .cursor(mm_gui::rune::Cursor::Pointer)
                        .focusable(true)
                        .keyboard_focus_only()
                        .on_press(|s: &mut Studio| s.toggle_menu(Menu::Trim))
                        .child(icon(&icons::CHEVRON_DOWN, 16.0).color(theme.text_dim)),
                ),
        )
    }

    /// What is going on, at the right of the head: the end being dragged, or how far a
    /// recording is.
    pub(super) fn head_notes(&self, theme: &Theme, frames: (i32, i32)) -> Vec<El> {
        let mut v = Vec::new();
        // (A narrow window has room for one of them.)
        if let Some(t) = self.finish_target()
            && !(self.fit().narrow() && (self.walk().is_some() || self.end_drag.is_some()))
        {
            let text = self.finish_text(t);
            v.push(
                row()
                    .key("finish-note")
                    .role("note")
                    .label(text.clone())
                    .gap(6.0)
                    .center_y()
                    .child(icon(&icons::FLAG, 18.0).color(theme.accent))
                    .child(
                        mm_gui::text(text)
                            .font(look::STRONG)
                            .color(theme.accent)
                            .max_lines(1),
                    ),
            );
        }
        let (text, color) = match (self.end_drag, self.walk()) {
            (Some(d), _) if d.to != d.last => {
                let (n, what) = match d.to < d.last {
                    true => (d.last - d.to, "cut"),
                    false => (d.to - d.last, "added"),
                };
                let at = d.to - frames.0 + 1;
                let text = format!("Ends at frame {at} · {} {what}", frames_text(n));
                let cut = d.to < d.last;
                (text, if cut { look::red() } else { theme.accent })
            }
            (None, Some(w)) => {
                let (text, pace) = self.countdown(frames, w.end);
                (text, pace.color(theme))
            }
            _ => return v,
        };
        v.push(
            mm_gui::text(text.clone())
                .key("walk-note")
                .role("status")
                .label(text)
                .font(look::STRONG)
                .color(color)
                .max_lines(1),
        );
        v
    }

    /// The bar that stands in for the head while the scene is trimmed.
    pub(super) fn trim_bar(
        &self,
        cx: &mut Cx<Self>,
        theme: &Theme,
        (first, last): (i32, i32),
        t: Trimming,
    ) -> El {
        let fit = self.fit();
        let h = fit.button() - 4.0;
        let (keep, cut) = (t.to - first + 1, last - t.to);
        let w = cx
            .layout_size("trim-slider-box")
            .map_or(300.0, |[w, _]| w)
            .max(40.0);
        let apply = look::big_button(theme, "trim-apply", "Apply trim", None, Kind::Main, h)
            .help("End the scene there: what comes after goes (Undo brings it back)")
            .help_side(Side::Top);
        // (The slider stays where it is, whatever the numbers.)
        let digits = format!("{}", last - first + 1).len() as f32;
        row()
            .key("trim-bar")
            .role("group")
            .label("Trim scene")
            .gap(12.0)
            .center_y()
            .child(text("Trim scene").font(look::H2).color(theme.text))
            .child(el().w(1.0).h(22.0).fill(theme.panel_border))
            .child(
                text(format!("Keep 1–{keep}"))
                    .key("trim-keep")
                    .role("status")
                    .label(format!("Keep frames 1 to {keep}"))
                    .min_w(48.0 + 9.0 * digits)
                    .font(look::STRONG)
                    .color(theme.text)
                    .max_lines(1),
            )
            .child(
                el().key("trim-slider-box")
                    .w(0.0)
                    .grow(1.0)
                    .min_w(40.0)
                    .h(20.0)
                    .child(
                        slider_with(
                            &Theme {
                                knob: theme.accent,
                                ..*theme
                            },
                            "trim-slider",
                            "The last frame to keep",
                            format!("{keep} of {}", last - first + 1),
                            (t.to as f32, first as f32, last.max(first + 1) as f32, 1.0),
                            w,
                            |s: &mut Studio, v| s.trim_to(v.round() as i32),
                        )
                        .help_side(Side::Top),
                    ),
            )
            .child(
                text(format!("Cut {}", frames_text(cut)))
                    .key("trim-cut")
                    .role("status")
                    .label(format!("Cut {}", frames_text(cut)))
                    .min_w(74.0 + 9.0 * digits)
                    .font(look::STRONG)
                    .color(if cut > 0 { look::red() } else { theme.text_dim })
                    .max_lines(1),
            )
            .child(
                look::big_button(theme, "trim-cancel", "Cancel", None, Kind::Plain, h)
                    .help("Keep the scene as it is")
                    .help_keys(["Esc"])
                    .help_side(Side::Top)
                    .on_press(|s: &mut Studio| s.trimming = None),
            )
            .child(if cut > 0 {
                apply.on_press(|s: &mut Studio| s.apply_trim())
            } else {
                apply.disabled(true).opacity(0.45)
            })
    }
}
