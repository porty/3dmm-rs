//! The timeline's rows: their names and what is on each of them.

use super::*;

impl Studio {
    /// The name left of a row. An actor's selects it; from the keyboard, Left and Right go
    /// from one thing it does to the next.
    pub(super) fn row_name(&self, theme: &Theme, r: Row, h: f32, rows: Option<&Rows>) -> El {
        let pic = |i| {
            el().size(26.0, 24.0)
                .min_w(26.0)
                .center()
                .child(icon(i, 18.0).color(theme.text_dim))
        };
        let (key, name, face, on) = match r {
            Row::Camera => (
                "lane-camera".into(),
                "Camera".into(),
                pic(&icons::CAMERA),
                false,
            ),
            Row::Text(i) => (
                format!("lane-text-{i}"),
                if i == 0 { "Text" } else { "" }.to_string(),
                pic(&icons::TEXT),
                false,
            ),
            Row::Sound(i) => (
                format!("lane-sound-{i}"),
                if i == 0 { "Sound" } else { "" }.to_string(),
                pic(&icons::SOUND_BARS),
                false,
            ),
            Row::Actor(arid) => (
                format!("lane-{arid}"),
                self.actor_name(arid),
                self.face(theme, arid, (h - 4.0).min(26.0)),
                self.selected == Some(arid),
            ),
        };
        let more = matches!(r, Row::Text(i) | Row::Sound(i) if i > 0);
        let mut e = row()
            .key(key.as_str())
            .w_full()
            .h(h)
            .px(4.0)
            .gap(8.0)
            .radius(5.0)
            .center_y();
        if !more {
            e = e.child(face).child(
                text(name.clone())
                    .font(look::STRONG)
                    .color(if on { theme.accent } else { theme.text })
                    .max_lines(1)
                    .truncate()
                    .w(0.0)
                    .grow(1.0)
                    .min_w(0.0),
            );
        }
        let Row::Actor(arid) = r else { return e };
        let spans = rows
            .and_then(|r| r.tracks.actor(arid))
            .map(|a| a.spans.clone())
            .unwrap_or_default();
        let on_stage = spans
            .first()
            .map(|a| a.first)
            .zip(spans.last().map(|a| a.last));
        e.role("button")
            .label(name)
            .checked(on)
            .help("Select it (← → on the keyboard: the next thing it does)")
            .help_side(Side::Top)
            .hover_fill(theme.hover)
            .cursor(mm_gui::rune::Cursor::Pointer)
            .focusable(true)
            .keyboard_focus_only()
            .on_press(move |s: &mut Studio| {
                s.select_actor(arid);
                let f = s.cursor().frame;
                if let Some((a, b)) = on_stage
                    && (f < a || f > b)
                {
                    s.set_frame(a);
                }
            })
            .on_step(move |s: &mut Studio, n, _tx| {
                s.select_actor(arid);
                let f = s.cursor().frame;
                let to = match n > 0 {
                    true => spans.iter().map(|s| s.first).find(|&a| a > f),
                    false => spans.iter().rev().map(|s| s.first).find(|&a| a < f),
                };
                if let Some(to) = to {
                    s.set_frame(to);
                }
            })
    }

    /// Actor `arid`'s picture, round, `size` points across.
    pub(crate) fn face(&self, theme: &Theme, arid: i32, size: f32) -> El {
        let doc = self.project.doc();
        let image = doc.roll_call_entry(arid).and_then(|e| {
            let t = self
                .catalog
                .templates
                .iter()
                .find(|t| t.tag == e.template)?;
            t.image.as_ref().filter(|i| i.size().1 > 0)
        });
        let e = el()
            .size(size, size)
            .min_w(size)
            .radius(size / 2.0)
            .fill(theme.track);
        match image {
            Some(i) => {
                // A little closer than the whole picture, which is mostly wall.
                let (w, h) = i.size();
                let h1 = size * 1.15;
                let w1 = h1 * w as f32 / h as f32;
                e.clip_rounded(size / 2.0).child(
                    i.element(w1, h1)
                        .absolute((size - w1) / 2.0, (size - h1) / 2.0),
                )
            }
            None => e
                .center()
                .child(icon(&icons::TEXT, size * 0.6).color(theme.text_dim)),
        }
    }

    /// A box over frames `a` to `b` of a row, with a word where there is room.
    pub(super) fn span_el(
        &self,
        scale: &Scale,
        (a, b): (i32, i32),
        (fill, ink): (mm_gui::Color, mm_gui::Color),
        words: &str,
        label: String,
        pattern: Option<El>,
    ) -> Option<El> {
        let (x, w) = scale.span(a, b)?;
        // (The gap between two spans.)
        let w = (w - 1.0).max(1.5);
        let mut e = el()
            .role("listitem")
            .label(label)
            .absolute(x, 0.0)
            .w(w)
            .h_full()
            .radius(4.0)
            .clip_rounded(4.0)
            .fill(fill);
        if let Some(p) = pattern {
            e = e.child(p.absolute(0.0, 0.0));
        }
        if w >= 24.0 && !words.is_empty() {
            e = e.child(
                row()
                    .absolute((-x).max(0.0) + 8.0, 0.0)
                    .w((w - 12.0 - (-x).max(0.0)).max(0.0))
                    .h_full()
                    .center_y()
                    .child(
                        // (Readable over a wave.)
                        el().px(4.0)
                            .ml(-4.0)
                            .min_w(0.0)
                            .shrink()
                            .radius(3.0)
                            .fill(fill)
                            .child(
                                text(words.to_string())
                                    .font(look::STRONG)
                                    .color(ink)
                                    .max_lines(1)
                                    .truncate()
                                    .min_w(0.0),
                            ),
                    ),
            );
        }
        Some(e)
    }

    pub(super) fn actor_row(
        &self,
        theme: &Theme,
        lane: El,
        scale: &Scale,
        (arid, walk, last): (i32, Option<Walk>, i32),
        rows: Option<&Rows>,
        live: bool,
    ) -> El {
        let name = self.actor_name(arid);
        let mut lane = lane
            .key(format!("lane-{arid}-bar").as_str())
            .label(name.as_str())
            .fill(theme.bg.alpha(0.45));
        let picked = self.selected == Some(arid);
        let found = rows.and_then(|r| {
            let i = r.actors.iter().position(|a| a.arid == arid)?;
            Some((&r.tracks.actors[i], &r.actors[i].labels))
        });
        // A recording goes over what was. What comes after it is what will be left there
        // (an old walk gone on with, a later entrance), quieter; until that is known,
        // nothing.
        let parts = |s: &mm_movie::ActorSpan| match walk {
            None => [Some((s.first, s.last, false)), None],
            Some(w) => [
                Some((s.first, s.last.min(w.from - 1), false)),
                live.then_some((s.first.max(w.end + 1), s.last, true)),
            ],
        };
        let mut slivers: Vec<(f32, f32, mm_gui::Color)> = Vec::new();
        if let Some((track, labels)) = found {
            let all = (track.spans.iter().zip(labels))
                .flat_map(|(s, what)| parts(s).into_iter().flatten().map(move |p| (s, what, p)));
            for (s, what, (a, b, after)) in all {
                if a > b {
                    continue;
                }
                let colors = match (s.doing, picked) {
                    (Doing::Moving | Doing::InPlace, _) if after => (rgb(0x33403f), rgb(0xc4d6d2)),
                    (Doing::Moving, true) => (rgb(0x63ddc4), rgb(0x062e22)),
                    (Doing::Moving, false) => (rgb(0xbba8fc), rgb(0x251647)),
                    (Doing::InPlace, true) => (rgb(0x1f5c50), rgb(0xc9fff0)),
                    (Doing::InPlace, false) => (rgb(0x4a3f78), rgb(0xe4dcff)),
                    (Doing::Still, _) => (rgb(0x30353d), rgb(0xc6cbd4)),
                };
                let Some((x, w)) = scale.span(a, b) else {
                    continue;
                };
                if w < LEAST_SPAN {
                    slivers.push((x, (w - 0.5).max(1.0), colors.0));
                    continue;
                }
                let (n0, n1) = (self.frame_no(a), self.frame_no(b));
                let words = match s.doing {
                    Doing::Still => what.clone(),
                    _ => format!("{what} · {n0}–{n1}"),
                };
                let label = match s.doing {
                    Doing::Still => format!("{what}, standing still, frames {n0} to {n1}"),
                    _ => format!("{what}, frames {n0} to {n1}"),
                };
                let still = (s.doing == Doing::Still).then(|| hatch(rgb(0x383d46), 14.0));
                if let Some(e) = self.span_el(scale, (a, b), colors, &words, label, still) {
                    lane = lane.child(e.key(format!("span-{arid}-{a}").as_str()));
                }
            }
        }
        if !slivers.is_empty() {
            lane = lane.child(
                canvas_with(move |[_, h], _| {
                    let one = |s: Shape, &(x, w, c): &(f32, f32, _)| s.rect([x, 0.0, w, h], c);
                    slivers.iter().fold(Shape::new(), one)
                })
                .absolute(0.0, 0.0)
                .w_full()
                .h_full(),
            );
        }
        if let Some(w) = walk {
            let live = self.recording().is_some();
            let what = match live {
                true => self.recording_name(),
                false => "Points".into(),
            };
            let n = self.frame_no(w.end);
            let colors = (rgb(0xff91a3), rgb(0x390714));
            if let Some(e) = self.span_el(
                scale,
                (w.from, w.end),
                colors,
                &format!("● {what} · {n}"),
                format!("{what}, frames {} to {n}", self.frame_no(w.from)),
                None,
            ) {
                lane = lane.child(e.key("walk-bar"));
            }
            let still = (rgb(0x30353d), rgb(0xc6cbd4));
            if !live && w.end < last {
                let label = "Not recorded yet".into();
                let pattern = Some(hatch(rgb(0x383d46), 14.0));
                let rest = self.span_el(scale, (w.end + 1, last), still, "", label, pattern);
                lane = lane.children(rest);
            }
        }
        lane
    }

    pub(super) fn camera_row(
        &self,
        theme: &Theme,
        lane: El,
        scale: &Scale,
        (first, last): (i32, i32),
    ) -> El {
        let changes = self.camera_changes();
        let mut lane = lane
            .key("camera-lane")
            .label("Camera")
            .fill(theme.bg.alpha(0.45));
        let colors = (rgb(0x34476b), rgb(0xd6e6ff));
        let starts = std::iter::once((first, self.first_camera(), false))
            .chain(changes.iter().map(|&(f, v)| (f, v, true)));
        let ends = changes.iter().map(|c| c.0 - 1).chain([last]);
        for ((f, view, change), end) in starts.zip(ends) {
            let words = format!("Camera {}", view + 1);
            let label = format!(
                "{words}, frames {} to {}",
                self.frame_no(f),
                self.frame_no(end)
            );
            // (A change has its number on a button of its own.)
            let shown = if change { "" } else { words.as_str() };
            let Some(e) = self.span_el(scale, (f, end), colors, shown, label, None) else {
                continue;
            };
            lane = lane.child(e.key(format!("cam-span-{f}").as_str()));
            if !change {
                continue;
            }
            let Some((x, w)) = scale.span(f, end) else {
                continue;
            };
            let what = format!("{words} from frame {}", self.frame_no(f));
            let wide = w >= 84.0;
            lane = lane.child(
                el().key(format!("cam-mark-{f}").as_str())
                    .role("button")
                    .label(what.as_str())
                    .help(format!("{what} (right-click: change or remove it)"))
                    .help_side(Side::Top)
                    .absolute(x, 0.0)
                    .h_full()
                    .min_w(18.0)
                    .px(if wide { 8.0 } else { 4.0 })
                    .radius(4.0)
                    .center()
                    .fill(rgb(0x4d689c))
                    .hover_fill(rgb(0x5f7db6))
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
                        text(if wide { words } else { format!("{}", view + 1) })
                            .font(look::STRONG)
                            .color(mm_gui::Color::WHITE)
                            .max_lines(1),
                    ),
            );
        }
        lane
    }

    pub(super) fn text_row(
        &self,
        theme: &Theme,
        lane: El,
        scale: &Scale,
        i: usize,
        rows: Option<&Rows>,
    ) -> El {
        let mut lane = lane
            .key(format!("text-lane-{i}").as_str())
            .label("Text")
            .fill(theme.bg.alpha(0.45));
        for t in rows
            .map_or(&[][..], |r| &r.texts)
            .iter()
            .filter(|t| t.lane == i)
        {
            let colors = match self.selected_text == Some(t.tbox) {
                true => (rgb(0x63ddc4), rgb(0x062e22)),
                false => (rgb(0x3b4a52), rgb(0xd5eaf2)),
            };
            let label = format!(
                "{}, frames {} to {}",
                t.label,
                self.frame_no(t.first),
                self.frame_no(t.last)
            );
            if let Some(e) = self.span_el(scale, (t.first, t.last), colors, &t.label, label, None) {
                lane = lane.child(e.key(format!("text-span-{}", t.tbox).as_str()));
            }
        }
        lane
    }

    pub(super) fn sound_row_el(
        &self,
        theme: &Theme,
        lane: El,
        scale: &Scale,
        i: usize,
        rows: Option<&Rows>,
    ) -> El {
        let mut lane = lane
            .key(format!("sound-lane-{i}").as_str())
            .label("Sound")
            .fill(theme.bg.alpha(0.45));
        let all = rows.map_or(&[][..], |r| &r.sounds);
        for (k, s) in all.iter().enumerate().filter(|(_, s)| s.lane == i) {
            let sp = &s.span;
            // (One that isn't known to end shows where it starts.)
            let last = if sp.timed { sp.last } else { sp.first };
            let Some((x, _)) = scale.span(sp.first, last) else {
                continue;
            };
            let label = format!(
                "{}, {}{}",
                s.name,
                match sp.timed {
                    true => format!(
                        "frames {} to {}",
                        self.frame_no(sp.first),
                        self.frame_no(last)
                    ),
                    false => format!("from frame {}", self.frame_no(sp.first)),
                },
                if sp.looping { ", over and over" } else { "" }
            );
            let wave = (self.timeline_cache.borrow().wave(&sp.sound.tag))
                // (A step's sound again and again is not one long wave.)
                .filter(|_| sp.timed && !sp.motion)
                .map(|p| wave_bars(p, x - scale.left(sp.first), scale.pitch(), sp.looping));
            let colors = (rgb(0x493929), rgb(0xffd299));
            let e = self.span_el(
                scale,
                (sp.first, last),
                colors,
                &s.name,
                label.clone(),
                wave,
            );
            lane = lane.children(e.map(|e| e.key(format!("sound-span-{k}").as_str()).help(label)));
        }
        lane
    }
}
