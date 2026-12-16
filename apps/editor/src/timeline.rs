//! The bottom of the window: the scene's frames. Over them the scenes' picker, trimming and
//! the zoom; then a ruler with frame numbers, and a row each for the camera views, every
//! actor, the text boxes and the sounds. The playhead and the scene's end, which drags, go
//! over all of them.
//!
//! A frame is a cell of the same width in every row, and its line is in the middle of it.

mod head;
mod rows;

use mm_gui::rune::{Drag, Path, Phase, ScrollSpec, Shape, canvas_with, icon, memo};
use mm_gui::text;
use mm_gui::widgets::slider_with;
use mm_movie::Doing;

use super::scene_time::{EndDrag, Walk, frames_text, lanes_room};
use super::tracks::{PEAKS_PER_S, Rows};
use super::*;
use crate::look::{self, Kind, rgb};

/// Between two rows, and right of the last frame.
const ROW_GAP: f32 = 4.0;
const END_PAD: f32 = 14.0;
/// The handle of the scene's end.
const HANDLE_W: f32 = 16.0;
const HANDLE_H: f32 = 42.0;
/// The bar that moves the zoomed frames.
const PAN_H: f32 = 12.0;
/// Narrower spans are only drawn, as there is no room for a word.
const LEAST_SPAN: f32 = 6.0;

/// How the frames are laid out: `first` to `room` over `zoom` times the width `w` that
/// shows, from `pan` points on.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Scale {
    pub first: i32,
    pub room: i32,
    pub w: f32,
    pub zoom: f32,
    pub pan: f32,
}

impl Default for Scale {
    fn default() -> Self {
        Scale {
            first: 1,
            room: 1,
            w: 600.0,
            zoom: 1.0,
            pan: 0.0,
        }
    }
}

impl Scale {
    /// Points a frame.
    pub fn pitch(&self) -> f32 {
        let n = (i64::from(self.room) - i64::from(self.first) + 1).max(1);
        self.w * self.zoom / n as f32
    }

    /// Where frame `f` starts, and its line.
    pub fn left(&self, f: i32) -> f32 {
        (i64::from(f) - i64::from(self.first)) as f32 * self.pitch() - self.pan
    }

    pub fn line(&self, f: i32) -> f32 {
        self.left(f) + self.pitch() / 2.0
    }

    /// Where frames `a` to `b` are: their left edge and width, as far as they show.
    fn span(&self, a: i32, b: i32) -> Option<(f32, f32)> {
        let (x0, x1) = (self.left(a).max(-8.0), self.left(b.saturating_add(1)));
        let x1 = x1.min(self.w + 8.0);
        (x1 > x0).then_some((x0, x1 - x0))
    }

    /// The frame at `x`.
    pub fn frame_at(&self, x: f32) -> i32 {
        let f = ((x + self.pan) / self.pitch().max(1e-6)).floor() as i64 + i64::from(self.first);
        f.clamp(i64::from(self.first), i64::from(self.room)) as i32
    }

    /// The furthest the frames can be moved along.
    fn most_pan(&self) -> f32 {
        (self.w * (self.zoom - 1.0)).max(0.0)
    }
}

/// The scene being trimmed: nothing changes until Apply.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Trimming {
    /// The state of the movie it began in, as [`EndDrag::generation`].
    pub generation: u64,
    pub scene: usize,
    pub last: i32,
    /// The last frame kept.
    pub to: i32,
}

/// A row of the timeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Row {
    Camera,
    Actor(i32),
    /// The text boxes' and the sounds' rows, by number.
    Text(usize),
    Sound(usize),
}

/// The frames between two numbers on the ruler: seconds (6 frames) where they fit, for
/// `pitch` points a frame.
pub fn ruler_step(pitch: f32) -> i32 {
    const STEPS: [i32; 14] = [
        1, 2, 3, 6, 12, 30, 60, 120, 300, 600, 1800, 3600, 18_000, 36_000,
    ];
    const ROOM: f32 = 42.0;
    (STEPS.into_iter().find(|&s| s as f32 * pitch >= ROOM)).unwrap_or(360_000)
}

/// The numbers on the ruler of a scene of `n` frames, with room for `room`: the first, each
/// whole step, and the last frame's, without those too close to these two.
pub fn ruler_numbers(n: i32, room: i32, step: i32) -> Vec<i32> {
    let far = |a: i32, b: i32| (a - b).abs() * 10 >= step * 8;
    let mut v = vec![1];
    let whole = (1..=room / step.max(1)).map(|i| i * step);
    v.extend(whole.filter(|&f| f > 1 && far(f, 1) && far(f, n) && f != n));
    if n > 1 {
        if !far(n, 1) {
            v.remove(0);
        }
        v.push(n);
    }
    v.sort_unstable();
    v
}

/// Diagonal stripes, in a box clipped to its corners.
fn hatch(color: mm_gui::Color, step: f32) -> El {
    canvas_with(move |[w, h], _| {
        let mut p = Path::new();
        let mut x = -h;
        while x < w {
            p = p.polygon(vec![
                [x, h],
                [x + step / 2.0, h],
                [x + step / 2.0 + h, 0.0],
                [x + h, 0.0],
            ]);
            x += step;
        }
        Shape::new().fill_path(&p, color)
    })
    .w_full()
    .h_full()
}

/// A wave's loudness as bars, from `x0` points after the sound's start, `frame_w` points a
/// frame (a sixth of a second); a loop starts again.
fn wave_bars(peaks: std::rc::Rc<Vec<f32>>, x0: f32, frame_w: f32, looping: bool) -> El {
    const STEP: f32 = 4.0;
    canvas_with(move |[w, h], _| {
        let mut s = Shape::new();
        let per_point = PEAKS_PER_S / 6.0 / frame_w.max(0.01);
        let mut x = STEP - x0.rem_euclid(STEP);
        while x < w && !peaks.is_empty() {
            let i = ((x + x0) * per_point) as usize;
            let i = match i {
                i if i < peaks.len() => i,
                _ if looping => i % peaks.len(),
                _ => break,
            };
            let to = (i + (STEP * per_point) as usize + 1).min(peaks.len());
            let v = peaks[i..to].iter().fold(0.0f32, |m, v| m.max(*v));
            let high = (v.powf(0.7) * (h - 10.0)).max(1.5);
            s = s.rect([x, (h - high) / 2.0, 2.0, high], rgb(0xb5885b));
            x += STEP;
        }
        s
    })
    .w_full()
    .h_full()
}

impl Studio {
    /// The scenes' picker and the frames.
    pub(crate) fn bottom(&self, cx: &mut Cx<Self>, theme: &Theme) -> El {
        let fit = self.fit();
        let side = if fit.small() { 12.0 } else { 20.0 };
        let head = if fit.small() { 44.0 } else { 52.0 };
        let c = col()
            .key("bottom")
            .w_full()
            .h(fit.timeline())
            .px(side)
            .fill(theme.panel)
            .border_sides([1.0, 0.0, 0.0, 0.0], theme.panel_border);
        let Some(frames) = self.frames() else {
            return c.child(self.no_scene(theme, head));
        };
        c.child(
            match self.trimming() {
                Some(t) => self.trim_bar(cx, theme, frames, t),
                None => self.timeline_head(theme, frames),
            }
            .w_full()
            .h(head)
            .min_h(head),
        )
        .child(self.timeline(cx, theme, frames))
    }

    /// The rows there are.
    pub(crate) fn row_list(&self, rows: Option<&Rows>) -> Vec<Row> {
        let mut v = vec![Row::Camera];
        if let Some(r) = rows {
            v.extend(r.actors.iter().map(|a| Row::Actor(a.arid)));
            v.extend((0..r.text_lanes()).map(Row::Text));
            v.extend((0..r.sound_lanes()).map(Row::Sound));
        }
        v
    }

    /// The ruler, the rows, and what goes over them.
    fn timeline(&self, cx: &mut Cx<Self>, theme: &Theme, frames: (i32, i32)) -> El {
        let fit = self.fit();
        let names_w = fit.names();
        let ruler_h = if fit.small() { 22.0 } else { 26.0 };
        let [w, h] = cx.layout_size("timeline").unwrap_or([900.0, 150.0]);
        let w = (w - names_w - END_PAD).max(60.0);
        let (first, last) = frames;
        // A recording moves the playhead and its actor's row as it goes.
        let frame = self.frame_shown();
        let walk = self.walk();
        let end = walk.map_or(last, |w| w.end);
        let room = match self.end_drag {
            Some(d) => d.room,
            None => lanes_room(first, last, end),
        };
        let mut scale = Scale {
            first,
            room,
            w,
            zoom: self.zoom,
            pan: self.pan,
        };
        scale.pan = scale.pan.clamp(0.0, scale.most_pan());
        self.scale.set(scale);
        let zoomed = self.zoom > 1.0;

        let live = self.live_rows();
        // While something is recorded, the scene as it would be if it ended now.
        let frames = live.as_ref().map_or(frames, |r| (first, r.last));
        let rows = live.clone().or_else(|| self.rows());
        let list = self.row_list(rows.as_deref());
        let space = h - ruler_h - if zoomed { PAN_H } else { 0.0 } - 6.0;
        let n = list.len() as f32;
        let (least, most) = if fit.small() {
            (24.0, 34.0)
        } else {
            (26.0, 40.0)
        };
        let row_h = ((space - (n - 1.0) * ROW_GAP) / n)
            .clamp(least, most)
            .floor();

        // Built again only when something in them changes: not for the playhead.
        let version = (
            (
                self.preview.as_ref().map(|p| p.generation),
                self.cursor().scene,
            ),
            (self.project.generation, frames, room),
            [w, self.zoom, scale.pan, row_h, names_w].map(f32::to_bits),
            (self.selected, self.selected_text, walk),
            self.timeline_cache.borrow().waves_known(),
            (self.live_key(), self.recording().is_some(), fit.small()),
        );
        let ruler = memo("ruler", version, || {
            self.ruler(theme, &scale, frames.1, ruler_h)
        });
        let body = memo("rows", version, || {
            self.lanes(
                theme,
                &scale,
                frames,
                (names_w, row_h),
                &list,
                rows.as_deref(),
            )
        });

        let mut over = Vec::new();
        let full = h - if zoomed { PAN_H } else { 0.0 };
        // What goes if the scene ends where it is dragged to, or is to be trimmed to.
        let to = match (self.trimming(), self.end_drag) {
            (Some(t), _) => Some(t.to),
            (None, Some(d)) => Some(d.to),
            _ => None,
        };
        if let Some(to) = to.filter(|&to| to < last)
            && let Some((x, cut_w)) = scale.span(to + 1, last)
        {
            let x0 = x.max(0.0);
            over.push(
                el().key("end-cut")
                    .absolute(names_w + x0, ruler_h)
                    .size((x + cut_w - x0).max(0.0), full - ruler_h)
                    .fill(rgb(0x280c1a).alpha(0.78))
                    .clip_rounded(3.0)
                    .child(hatch(rgb(0x6b2440).alpha(0.7), 18.0)),
            );
        }
        // Where a recording is to finish: a dashed line, with a flag on the ruler.
        if let Some(t) = self.finish_target().filter(|_| self.trimming().is_none())
            && let line = scale.line(t.frame)
            && (-1.0..=w + 1.0).contains(&line)
        {
            let color = theme.accent;
            over.push(
                canvas_with(move |[_, h], _| {
                    let mut s = Shape::new();
                    let mut y = ruler_h - 8.0;
                    while y < h {
                        s = s.rect([0.0, y, 2.0, 6.0f32.min(h - y)], color);
                        y += 10.0;
                    }
                    // (The flag: its pole, and the cloth to the right of it.)
                    s = s.rect([0.0, 0.0, 2.0, ruler_h - 8.0], color);
                    s.rect([2.0, 0.0, 10.0, 7.0], color)
                })
                .key("finish-line")
                .absolute(names_w + line - 1.0, 4.0)
                .size(14.0, full - 4.0),
            );
        }
        let line = scale.line(frame);
        if (-1.0..=w + 1.0).contains(&line) {
            let live = self.recording().is_some();
            let (color, ink) = match live {
                true => (rgb(0xff91a3), rgb(0x390714)),
                false => (theme.text, theme.bg),
            };
            let no = format!("{}", frame - first + 1);
            let pill = 14.0 + 8.0 * no.len() as f32;
            over.push(
                el().key("playhead")
                    .absolute(names_w + line - 1.0, 2.0)
                    .size(2.0, full - 2.0)
                    .fill(color),
            );
            over.push(
                row()
                    .key("playhead-number")
                    .absolute(names_w + line - pill / 2.0, 0.0)
                    .size(pill, 19.0)
                    .radius(5.0)
                    .center()
                    .fill(color)
                    .child(text(no).font(look::STRONG).color(ink).max_lines(1)),
            );
        }
        // The scene's end, just after its last frame; a recording carries it along.
        let end = match self.recording() {
            Some(_) => last.max(frame),
            None => to.unwrap_or(last),
        };
        let x = scale.left(end.saturating_add(1));
        if (-1.0..=w + END_PAD).contains(&x) {
            over.push(self.end_handle(
                theme,
                (names_w + x, ruler_h, full - ruler_h),
                last,
                scale.pitch(),
                room,
            ));
        }

        let mut c = col()
            .key("timeline")
            // The playhead is where the frame is, not on its way there.
            .instant_changes()
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .child(
                row()
                    .w_full()
                    .h(ruler_h)
                    .min_h(ruler_h)
                    .child(caption(theme, "Frames").w(names_w).min_w(names_w).pl(7.0))
                    .child(ruler),
            )
            .child(
                el().key("lanes-box")
                    .w_full()
                    .grow(1.0)
                    .min_h(0.0)
                    .scroll(ScrollSpec::default())
                    .on_wheel(|s: &mut Studio, e: mm_gui::rune::WheelEvent, _tx| {
                        if (e.mods.cmd || e.mods.ctrl) && e.dy != 0.0 {
                            s.zoom_timeline(if e.dy > 0.0 { 1.25 } else { 0.8 });
                            return true;
                        }
                        let dx = if e.mods.shift { e.dx + e.dy } else { e.dx };
                        if dx == 0.0 || s.zoom <= 1.0 {
                            return false;
                        }
                        s.pan_to(s.scale.get().pan - dx);
                        true
                    })
                    .child(body),
            );
        if zoomed {
            c = c.child(self.pan_bar(theme, &scale, names_w));
        }
        for e in over {
            c = c.child(e);
        }
        c
    }

    /// The frame numbers and a tick for each frame, or for each step where they are close.
    fn ruler(&self, theme: &Theme, scale: &Scale, last: i32, h: f32) -> El {
        let sc = *scale;
        let pitch = sc.pitch();
        let step = ruler_step(pitch);
        // Ticks at least 5 points apart.
        let mut tick = 1;
        for t in [
            1, 2, 3, 6, 12, 30, 60, 120, 300, 600, 1800, 3600, 18_000, 36_000,
        ] {
            tick = t;
            if t as f32 * pitch >= 5.0 {
                break;
            }
        }
        let (on, off) = (rgb(0x7b8494), rgb(0x454b57));
        let ticks = canvas_with(move |[w, h], _| {
            let mut s = Shape::new();
            let (a, b) = (sc.frame_at(0.0), sc.frame_at(w));
            let no = |f: i32| f - sc.first + 1;
            let mut k = (no(a) / tick) * tick;
            while k <= no(b) {
                let f = sc.first + k.max(1) - 1;
                let long = k % step == 0 || k <= 1;
                let high = if long { 7.0 } else { 4.0 };
                let color = if f <= last { on } else { off };
                s = s.rect([sc.line(f) - 0.5, h - high, 1.0, high], color);
                k += tick;
            }
            s
        });
        let mut r = el()
            .key("ruler")
            .w(sc.w)
            .h(h)
            .child(ticks.absolute(0.0, 0.0).size(sc.w, h));
        let n = last - sc.first + 1;
        for no in ruler_numbers(n, sc.room - sc.first + 1, step) {
            let x = sc.line(sc.first + no - 1);
            if !(-20.0..=sc.w + 20.0).contains(&x) {
                continue;
            }
            r = r.child(
                row().absolute(x - 30.0, 1.0).w(60.0).center().child(
                    caption(theme, format!("{no}"))
                        .color(if no <= n {
                            theme.text_dim
                        } else {
                            rgb(0x7b8494)
                        })
                        .max_lines(1),
                ),
            );
        }
        r
    }

    /// The names, and beside them the rows: a press or a drag there goes to that frame, and
    /// selects the row's actor or what is there.
    fn lanes(
        &self,
        theme: &Theme,
        scale: &Scale,
        frames: (i32, i32),
        (names_w, row_h): (f32, f32),
        list: &[Row],
        rows: Option<&Rows>,
    ) -> El {
        let live = self.live_key().is_some();
        let mut names = col().w(names_w).min_w(names_w).gap(ROW_GAP).pr(8.0);
        let mut bars = col()
            .key("lanes")
            .w(scale.w)
            .gap(ROW_GAP)
            .cursor(mm_gui::rune::Cursor::Pointer);
        let walk = self.walk();
        for &r in list {
            names = names.child(self.row_name(theme, r, row_h, rows));
            let lane = el().w_full().h(row_h).clip_rounded(5.0).role("list");
            bars = bars.child(match r {
                Row::Camera => self.camera_row(theme, lane, scale, frames),
                Row::Actor(arid) => {
                    let walk = walk.filter(|w| w.arid == arid);
                    self.actor_row(theme, lane, scale, (arid, walk, frames.1), rows, live)
                }
                Row::Text(i) => self.text_row(theme, lane, scale, i, rows),
                Row::Sound(i) => self.sound_row_el(theme, lane, scale, i, rows),
            });
        }
        let list_len = list.len();
        let list = list.to_vec();
        bars = bars.on_drag(move |s: &mut Studio, d: &mut Drag, tx| match d.phase {
            Phase::Down => {
                let i = (d.y / (row_h + ROW_GAP)).max(0.0) as usize;
                s.press_row(list.get(i).copied(), d.x);
            }
            // (Not for a hand that only trembled: a sound was gone to its start.)
            Phase::Move if d.dx.abs() > 3.0 => {
                s.seek_to(d.x);
                tx.instant();
            }
            _ => {}
        });
        let n = list_len as f32;
        let h = n * (row_h + ROW_GAP) - ROW_GAP + 4.0;
        row()
            .w_full()
            .h(h)
            .min_h(h)
            .items_start()
            .child(names)
            .child(bars)
    }

    /// Goes to the frame at `x` in the rows.
    fn seek_to(&mut self, x: f32) {
        if let Some((first, last)) = self.frames() {
            self.set_frame(self.scale.get().frame_at(x).clamp(first, last));
        }
    }

    /// A press at `x` in row `r`.
    fn press_row(&mut self, r: Option<Row>, x: f32) {
        self.seek_to(x);
        let f = self.scale.get().frame_at(x);
        let Some(rows) = self.live_rows().or_else(|| self.rows()) else {
            return;
        };
        match r {
            Some(Row::Actor(arid)) => self.select_actor(arid),
            Some(Row::Sound(lane)) => {
                let at = rows
                    .sounds
                    .iter()
                    .rev()
                    .find(|s| s.lane == lane && (s.span.first..=s.span.last).contains(&f));
                if let Some(s) = at {
                    self.set_frame(s.span.first);
                    if let Some(a) = s.span.arid {
                        self.select_actor(a);
                    }
                    self.status = format!("{}: from frame {}", s.name, self.frame_no(s.span.first));
                }
            }
            Some(Row::Text(lane)) => {
                let at = rows
                    .texts
                    .iter()
                    .find(|t| t.lane == lane && (t.first..=t.last).contains(&f));
                if let Some(t) = at {
                    self.select_text(t.tbox);
                }
            }
            _ => {}
        }
    }

    /// Moves the zoomed frames along.
    fn pan_bar(&self, theme: &Theme, scale: &Scale, names_w: f32) -> El {
        let w = scale.w;
        let thumb = (w / scale.zoom).max(24.0);
        let x = scale.pan / scale.most_pan().max(1.0) * (w - thumb);
        el().w_full().h(PAN_H).child(
            el().key("lanes-pan")
                .role("scrollbar")
                .label("Move along the frames")
                .absolute(names_w, 2.0)
                .size(w, PAN_H - 4.0)
                .radius(4.0)
                .fill(theme.bg)
                .on_drag(move |s: &mut Studio, d: &mut Drag, tx| {
                    let sc = s.scale.get();
                    let k = sc.most_pan() / (w - thumb).max(1.0);
                    match d.phase {
                        Phase::Down => {
                            // Where in the bar it is held: a press beside it brings it there.
                            let in_bar = d.x - sc.pan / k.max(1e-6);
                            d.data = match in_bar {
                                i if (0.0..=thumb).contains(&i) => i,
                                _ => thumb / 2.0,
                            };
                        }
                        Phase::Move => {}
                        Phase::Up => return,
                    }
                    s.pan_to((d.x - d.data) * k);
                    tx.instant();
                })
                .child(
                    el().key("lanes-thumb")
                        .absolute(x, 0.0)
                        .size(thumb, PAN_H - 4.0)
                        .radius(4.0)
                        .fill(rgb(0x5a6273)),
                ),
        )
    }

    pub(crate) fn pan_to(&mut self, pan: f32) {
        self.pan = pan.clamp(0.0, self.scale.get().most_pan());
    }

    /// Moves the zoomed frames so that the playhead shows.
    pub(crate) fn follow_playhead(&mut self) {
        let sc = Scale {
            zoom: self.zoom,
            ..self.scale.get()
        };
        let x = sc.line(self.frame_shown());
        let edge = (sc.w * 0.1).min(60.0);
        if x < edge || x > sc.w - edge {
            self.pan = (x + sc.pan - sc.w / 2.0).clamp(0.0, sc.most_pan());
        }
    }

    /// Scrolls to the selected actor's row, once for each selection.
    pub(crate) fn show_selected_row(&mut self, tx: &mut mm_gui::rune::Tx) {
        if self.selected != self.row_shown {
            self.row_shown = self.selected;
            if let Some(a) = self.selected {
                tx.scroll_into_view_in("lanes-box", format!("lane-{a}"));
            }
        }
    }

    /// The handle at the scene's end, at `(x, top, height)`: dragged left it cuts what comes
    /// after, dragged right it adds frames, both on the release; while the scene is being
    /// trimmed it moves where.
    fn end_handle(
        &self,
        theme: &Theme,
        (x, y, h): (f32, f32, f32),
        last: i32,
        pitch: f32,
        room: i32,
    ) -> El {
        const TIP: &str = "The scene's end: drag it to trim the scene, or to make it longer";
        let color = match self.end_drag.is_some() {
            true => theme.accent,
            false => rgb(0xe3e7ee),
        };
        let grip = HANDLE_H.min(h - 4.0);
        let shown = self.trimming().map_or(last, |t| t.to);
        el().key("end-handle")
            .role("slider")
            .label(TIP)
            .help(TIP)
            .a11y_value(format!("Frame {}", self.frame_no(shown)))
            .range_value(
                f64::from(self.frame_no(shown)),
                1.0,
                f64::from(self.frame_no(room)),
            )
            .range_step(1.0)
            .help_side(Side::Top)
            .absolute(x - 1.0, y)
            .size(HANDLE_W, h)
            .hit()
            .cursor(mm_gui::rune::Cursor::ResizeEw)
            .on_drag(move |s: &mut Studio, d: &mut Drag, tx| match d.phase {
                Phase::Down => {
                    s.playing = false;
                    let to = s.trimming().map_or(last, |t| t.to);
                    s.end_drag = s.cursor().scene.map(|scene| EndDrag {
                        generation: s.project.generation,
                        scene,
                        last,
                        to,
                        from: to,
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
                match s.trimming() {
                    Some(t) => s.trim_to(t.to.saturating_add(n)),
                    None => drop(s.trim_end(last.saturating_add(n).max(first))),
                }
            })
            .child(el().absolute(0.0, 0.0).size(2.0, h).fill(color))
            .child(
                row()
                    .absolute(0.0, (h - grip) / 2.0)
                    .size(HANDLE_W, grip)
                    .radius(4.0)
                    .gap(2.0)
                    .center()
                    .fill(color)
                    .child(el().size(2.0, 12.0).radius(1.0).fill(theme.panel))
                    .child(el().size(2.0, 12.0).radius(1.0).fill(theme.panel)),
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
        let mut to = d.from.saturating_add(by).min(d.room).max(first);
        if to < d.last && !self.may_trim() {
            to = d.last;
        }
        if self.trimming().is_some() {
            self.trim_to(to);
            to = to.min(d.last);
        }
        self.end_drag = Some(EndDrag { to, ..d });
        if self.trimming().is_some() || to == d.last && self.env.is_none() {
            return;
        }
        self.status = format!(
            "The scene's end: frame {} (release to end it there, Esc cancels)",
            to - first + 1
        );
    }

    /// The first frame of the scene whose end is dragged, while it is still the current one
    /// and the movie is as it was at the press.
    fn drag_scene(&self, d: &EndDrag) -> Option<i32> {
        let same = (self.cursor().scene, self.project.generation) == (Some(d.scene), d.generation);
        self.frames().filter(|_| same).map(|f| f.0)
    }

    /// The scene's end was let go: the scene ends there, unless the drag was cancelled, the
    /// scene changed meanwhile, or it is being trimmed (Apply does it).
    pub(crate) fn drop_end(&mut self, cancelled: bool) {
        let Some(d) = self.end_drag.take() else {
            return;
        };
        if self.trimming().is_some() {
            if cancelled {
                self.trim_to(d.from);
                self.status = "The trim is where it was (Esc again ends it)".into();
            }
        } else if cancelled {
            self.status = "Cancelled".into();
        } else if d.to == d.last && self.env.is_none() {
            // (The status says why it can't be cut.)
        } else if d.to == d.last {
            self.status = "The scene ends where it did".into();
        } else if self.drag_scene(&d).is_some() {
            self.trim_end(d.to);
        }
    }

    // ---- trimming ----

    /// The trim under way, while the movie is still as it was when it began.
    pub(crate) fn trimming(&self) -> Option<Trimming> {
        let t = self.trimming?;
        ((self.cursor().scene, self.project.generation) == (Some(t.scene), t.generation))
            .then_some(t)
    }

    /// Trim scene: the bar shows, cutting what is after this frame (nothing yet at the
    /// scene's first or last).
    pub(crate) fn start_trim(&mut self) {
        self.playing = false;
        self.end_text_edit();
        let (Some(scene), Some((first, last))) = (self.cursor().scene, self.frames()) else {
            return;
        };
        if !self.may_trim() {
            return;
        }
        if first == last {
            self.status = "The scene has only one frame: there is nothing to cut".into();
            return;
        }
        let f = self.cursor().frame;
        let to = if f > first && f < last { f } else { last };
        self.trimming = Some(Trimming {
            generation: self.project.generation,
            scene,
            last,
            to,
        });
        self.status = "Drag the scene's end to what to keep, then Apply trim (Esc cancels)".into();
    }

    /// The last frame to keep is `to`; the stage shows it.
    pub(crate) fn trim_to(&mut self, to: i32) {
        if let (Some(t), Some((first, last))) = (self.trimming(), self.frames()) {
            let to = to.clamp(first, last);
            self.set_frame(to);
            self.trimming = Some(Trimming { to, ..t });
        }
    }

    pub(crate) fn apply_trim(&mut self) {
        if let Some(t) = self.trimming() {
            self.trimming = None;
            self.trim_end(t.to);
        }
    }

    /// Zooms the timeline by `by` (1 fits the scene, as 0 does; up to 32 times), around the
    /// playhead if it shows.
    pub(crate) fn zoom_timeline(&mut self, by: f32) {
        let sc = self.scale.get();
        self.zoom = (self.zoom * by).clamp(1.0, 32.0);
        let new = Scale {
            zoom: self.zoom,
            pan: 0.0,
            ..sc
        };
        let f = self.frame_shown();
        let x = sc.left(f).clamp(0.0, sc.w);
        self.pan = (new.left(f) - x).clamp(0.0, new.most_pan());
    }
}

#[cfg(test)]
mod tests;
