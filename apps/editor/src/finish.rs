//! "Finish with": the frame a recording is to end with, where another actor stops or at the
//! scene's end. It only shows how far that is (a line on the timeline, the count while
//! recording), unless "Stop there" is on: then the recording ends at that frame by itself.
//! And the way back to where the last recording began, for the next actor.
//!
//! Nothing of this is in the movie.

use mm_edit::{PathOp, path::MouseSample};

use crate::look::{self, Kind};
use crate::scene_time::{Pace, Walk, left_text};
use crate::tools::Gesture;

use super::*;

/// What a recording is to finish with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Target {
    /// The actor that stops there; none is the scene's end.
    pub arid: Option<i32>,
    pub frame: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Choice {
    None,
    At(Target),
}

/// What was chosen, and the recording to go back to the start of.
#[derive(Debug, Default)]
pub struct Finish {
    /// The choice, and what it is for: the scene and the actor to be recorded.
    choice: Option<((usize, i32), Choice)>,
    /// End the recording there, though the mouse is still down.
    pub stop_there: bool,
    /// The scene and frame the last recording began at.
    back: Option<(usize, i32)>,
}

impl Finish {
    /// Another scene or movie: what was chosen meant something else.
    pub fn forget(&mut self) {
        self.choice = None;
        self.back = None;
    }

    /// The last recording is no more, or the frames before it.
    pub fn forget_back(&mut self) {
        self.back = None;
    }
}

impl Studio {
    /// Whose walk is or would be recorded, and from which frame.
    fn finish_for(&self) -> Option<(usize, i32, i32)> {
        let scene = self.cursor().scene?;
        match self.walk() {
            Some(w) => Some((scene, w.arid, w.from)),
            None => Some((scene, self.selected?, self.cursor().frame)),
        }
    }

    /// What a recording from here can finish with: where each other actor stops after this
    /// frame, soonest first, then the scene's end.
    pub(crate) fn finish_options(&self) -> Vec<Target> {
        let (Some((_, arid, from)), Some((_, last))) = (self.finish_for(), self.frames()) else {
            return Vec::new();
        };
        let mut v = Vec::new();
        if let Some(rows) = self.rows() {
            for a in rows.tracks.actors.iter().filter(|a| a.arid != arid) {
                v.extend(a.stops.iter().map(|&frame| Target {
                    arid: Some(a.arid),
                    frame,
                }));
            }
        }
        v.push(Target {
            arid: None,
            frame: last,
        });
        v.retain(|t| t.frame > from && t.frame <= last);
        v.sort_by_key(|t| (t.arid.is_none(), t.frame));
        v
    }

    /// What the recording is to finish with: what was chosen for this actor and is still
    /// there, or else where another one stops next. With no other actor stopping later,
    /// nothing.
    pub(crate) fn finish_target(&self) -> Option<Target> {
        let (scene, arid, _) = self.finish_for()?;
        let options = self.finish_options();
        match self.finish.choice {
            Some((of, Choice::None)) if of == (scene, arid) => return None,
            Some((of, Choice::At(t))) if of == (scene, arid) => {
                // The scene's end may be another frame now.
                let same = |o: &&Target| **o == t || (t.arid.is_none() && o.arid.is_none());
                if let Some(o) = options.iter().find(same) {
                    return Some(*o);
                }
            }
            _ => {}
        }
        options.into_iter().find(|t| t.arid.is_some())
    }

    pub(crate) fn choose_finish(&mut self, t: Option<Target>) {
        if let Some((scene, arid, _)) = self.finish_for() {
            let c = t.map_or(Choice::None, Choice::At);
            self.finish.choice = Some(((scene, arid), c));
        }
    }

    /// "Alexander · 36".
    pub(crate) fn finish_name(&self, t: Option<Target>) -> String {
        match t {
            None => "None".into(),
            Some(Target {
                arid: Some(a),
                frame,
            }) => format!("{} · {}", self.actor_name(a), self.frame_no(frame)),
            Some(Target { frame, .. }) => format!("Scene’s end · {}", self.frame_no(frame)),
        }
    }

    /// "Alexander stops at 36".
    pub(crate) fn finish_text(&self, t: Target) -> String {
        let f = self.frame_no(t.frame);
        match t.arid {
            Some(a) => format!("{} stops at {f}", self.actor_name(a)),
            None => format!("The scene ends at {f}"),
        }
    }

    /// How far a walk that has come to `end` is from what it is to finish with (or from the
    /// scene's end, with nothing chosen), and the colour of that.
    pub(crate) fn countdown(&self, frames: (i32, i32), end: i32) -> (String, Pace) {
        match self.finish_target() {
            Some(t) if t.arid.is_some() => {
                let to = (frames.0, t.frame);
                let text = match i64::from(end) - i64::from(t.frame) {
                    n if n > 0 => {
                        let a = t.arid.map_or_else(String::new, |a| self.actor_name(a));
                        format!("+{n} past {a}’s stop")
                    }
                    0 => "At its stop".into(),
                    _ => left_text(to, end),
                };
                (text, Pace::of(to, end))
            }
            _ => (left_text(frames, end), Pace::of(frames, end)),
        }
    }

    // ---- Stop there ----

    /// With "Stop there" on, cuts the recording's mouse off where it reaches the frame to
    /// finish with, as if it had been let go there. Returns whether it got that far.
    pub(crate) fn stop_at_finish(&mut self) -> bool {
        if !self.finish.stop_there {
            return false;
        }
        let Some(t) = self.finish_target().map(|t| t.frame) else {
            return false;
        };
        let Gesture::Record { samples, .. } = &self.gesture else {
            return false;
        };
        let all = samples.clone();
        let ends = |s: &Self, v: &[MouseSample]| s.recorded_to(v.to_vec()).unwrap_or(i32::MIN);
        match ends(self, &all).cmp(&t) {
            std::cmp::Ordering::Less => return false,
            std::cmp::Ordering::Equal => return true,
            std::cmp::Ordering::Greater if all.len() < 2 => return false,
            std::cmp::Ordering::Greater => {}
        }
        // The first of the mouse's reports that gets there.
        let (mut lo, mut hi) = (1, all.len());
        while hi - lo > 1 {
            let mid = lo + (hi - lo) / 2;
            match ends(self, &all[..mid]) >= t {
                true => hi = mid,
                false => lo = mid,
            }
        }
        let mut keep = all[..hi].to_vec();
        if ends(self, &keep) > t {
            // The reports were further apart than a frame: some way to that one.
            let (a, b) = (keep[hi - 2], keep[hi - 1]);
            let part = |time: u32| {
                let k = f64::from(time - a.time) / f64::from((b.time - a.time).max(1));
                let mix = |a: i32, b: i32| {
                    (f64::from(a) + (f64::from(b) - f64::from(a)) * k).round() as i32
                };
                let mut s = b;
                s.time = time;
                s.point.x = mix(a.point.x, b.point.x);
                s.point.y = mix(a.point.y, b.point.y);
                s.point.z = mix(a.point.z, b.point.z);
                s
            };
            let (mut lo, mut hi) = (a.time, b.time);
            while hi - lo > 1 {
                let mid = lo + (hi - lo) / 2;
                if let Some(l) = keep.last_mut() {
                    *l = part(mid);
                }
                match ends(self, &keep) >= t {
                    true => hi = mid,
                    false => lo = mid,
                }
            }
            if let Some(l) = keep.last_mut() {
                *l = part(hi);
            }
        }
        if let Gesture::Record { samples, .. } = &mut self.gesture {
            *samples = keep;
        }
        true
    }

    /// The frame the recording would end at with the mouse's reports `samples`.
    fn recorded_to(&self, samples: Vec<MouseSample>) -> Option<i32> {
        let (scene, frame, mut op) = self.gesture_op()?;
        let PathOp::Record { input, .. } = &mut op else {
            return None;
        };
        *input = mm_edit::PathInput::Mouse(samples);
        let env = self.env.as_ref()?;
        let mut doc = self.project.doc().clone();
        if let Gesture::Record {
            action: Some(a), ..
        } = self.gesture
        {
            Self::put_action_in(env, &mut doc, (scene, frame), op.arid(), a).ok()?;
        }
        doc.path_op(env, scene, frame, &op).ok()
    }

    // ---- back to the start ----

    /// A recording from `frame` is in the movie: the next actor's may begin there too.
    pub(crate) fn recorded_from(&mut self, scene: usize, frame: i32) {
        self.finish.back = Some((scene, frame));
        self.guide = false;
    }

    /// The frame to go back to, if the cursor isn't there.
    pub(crate) fn back_to(&self) -> Option<i32> {
        let (scene, f) = self.finish.back?;
        let (first, last) = self.frames()?;
        let c = self.cursor();
        (c.scene == Some(scene) && c.frame != f && (first..=last).contains(&f)).then_some(f)
    }

    pub(crate) fn go_back(&mut self) {
        match self.back_to() {
            Some(f) => {
                self.set_frame(f);
                self.status = format!("Frame {}: where the last recording began", self.frame_no(f));
            }
            None => self.status = "No recording to go back to the start of".into(),
        }
    }

    // ---- the panel ----

    /// The items of the "Finish with" menu.
    pub(crate) fn finish_items(&self, theme: &Theme) -> Vec<El> {
        let now = self.finish_target();
        let mut v = vec![mm_gui::widgets::menu_heading(theme, "Finish with")];
        let all = self.finish_options().into_iter().map(Some).chain([None]);
        for (i, t) in all.enumerate() {
            v.push(mm_gui::widgets::menu_choice(
                theme,
                &format!("finish-item-{i}"),
                &self.finish_name(t),
                "",
                t == now,
                move |s: &mut Studio, _| {
                    s.menu = None;
                    s.choose_finish(t);
                },
            ));
        }
        v
    }

    /// Under the inspector's sections: what to finish with, and the button that records.
    pub(crate) fn record_footer(&self, theme: &Theme) -> El {
        let small = self.fit().small();
        let h = if small { 32.0 } else { 38.0 };
        let target = self.finish_target();
        let can = !self.finish_options().is_empty();
        let name = self.finish_name(target);
        let (who, at) = match target {
            None if small => ("Finish with…".to_string(), String::new()),
            None => (name.clone(), String::new()),
            Some(t) => (
                t.arid
                    .map_or_else(|| "Scene’s end".into(), |a| self.actor_name(a)),
                format!(" · {}", self.frame_no(t.frame)),
            ),
        };
        let open = self.menu == Some(Menu::Finish);
        let pick = row()
            .key("finish-pick")
            .role("button")
            .label(format!("Finish with: {name}"))
            .help("Record up to where another actor stops, or the scene’s end: a guide, unless “Stop there” is on")
            .help_side(Side::Top)
            .has_popup(mm_gui::rune::HasPopup::Menu)
            .expanded(open)
            .w(0.0)
            .grow(1.0)
            .min_w(0.0)
            .h(h)
            .px(9.0)
            .gap(6.0)
            .radius(8.0)
            .center_y()
            .fill(if open { theme.hover } else { theme.track })
            .hover_fill(theme.hover)
            .press_fill(theme.press)
            .cursor(mm_gui::rune::Cursor::Pointer)
            .focusable(true)
            .keyboard_focus_only()
            .on_press(|s: &mut Studio| s.toggle_menu(Menu::Finish))
            .child(mm_gui::rune::icon(&icons::FLAG, 16.0).color(match target {
                Some(_) => theme.accent,
                None => theme.text_dim,
            }))
            .child(
                // (The frame stays, however long the name.)
                row()
                    .w(0.0)
                    .grow(1.0)
                    .min_w(0.0)
                    .child(
                        mm_gui::text(who)
                            .font(look::STRONG)
                            .color(theme.text)
                            .max_lines(1)
                            .truncate()
                            .shrink()
                            .min_w(0.0),
                    )
                    .child(
                        mm_gui::text(at)
                            .font(look::STRONG)
                            .color(theme.text)
                            .max_lines(1),
                    ),
            )
            ;
        let pick = if small {
            pick
        } else {
            pick.child(mm_gui::rune::icon(&icons::CHEVRON_DOWN, 14.0).color(theme.text_dim))
        };
        let stop = toggle_button(
            theme,
            "finish-stop",
            "Stop there",
            self.finish.stop_there,
            |s: &mut Studio| s.finish.stop_there = !s.finish.stop_there,
        )
        .help("End the recording at that frame by itself, even while the mouse is down")
        .help_side(Side::Top)
        .role("switch")
        .h(h);
        let action = self.recording_name();
        let armed = self.action_armed();
        let record = look::big_button(
            theme,
            "action-record",
            &format!("Record {}", action.to_lowercase()),
            Some(&icons::RECORD),
            if armed { Kind::Plain } else { Kind::Main },
            if small { 34.0 } else { 40.0 },
        )
        .w_full()
        .checked(armed)
        .help("Then drag on the stage: the actor does this along the path, from this frame")
        .help_side(Side::Top)
        .on_press(|s: &mut Studio| s.record_with_action());
        let record = if armed {
            record.border(2.0, theme.accent)
        } else {
            record
        };
        let mut c = col()
            .key("record-footer")
            .w_full()
            .px(12.0)
            .py(if small { 6.0 } else { 10.0 })
            .gap(if small { 5.0 } else { 6.0 })
            .border_sides([1.0, 0.0, 0.0, 0.0], theme.panel_border);
        // (What to do next takes the place of the other words.)
        let step = self.step_line(theme, guide::Place::Inspector);
        let words = step.is_none() && !small;
        if let Some(l) = step {
            c = c.child(l.w_full());
        }
        if words {
            c = c.child(caption(theme, "Finish with"));
        }
        let mut line = row().w_full().gap(6.0).child(pick);
        if can {
            line = line.child(stop);
        }
        c = c.child(line).child(record);
        if words || armed {
            let who = self
                .selected
                .map_or_else(String::new, |a| self.actor_name(a));
            c = c.child(
                caption(theme, format!("Drag {who} on the stage to trace a path."))
                    .key("record-hint")
                    .max_lines(2)
                    .wrap(),
            );
        }
        c
    }

    /// Over the inspector's sections while recording: how far it is and what comes.
    pub(crate) fn recording_panel(&self, theme: &Theme, w: Walk) -> El {
        let frames = self.frames().unwrap_or((w.from, w.end));
        let (left, pace) = self.countdown(frames, w.end);
        let (target, stop) = (self.finish_target(), self.finish.stop_there);
        let what = match target {
            Some(t) if stop => format!("{}: the recording stops there.", self.finish_text(t)),
            Some(t) => format!("{}. Let go to stop.", self.finish_text(t)),
            None => "Let go to stop.".into(),
        };
        col()
            .key("recording-panel")
            .role("region")
            .label("Recording")
            .w_full()
            .h_full()
            .px(14.0)
            .py(14.0)
            .gap(10.0)
            .fill(theme.panel)
            .hit()
            .child(
                row()
                    .gap(8.0)
                    .center_y()
                    .child(el().size(10.0, 10.0).radius(5.0).fill(look::red()))
                    .child(
                        mm_gui::text(format!("Recording · {}", self.recording_name()))
                            .font(look::H2)
                            .color(look::red())
                            .max_lines(1)
                            .truncate()
                            .min_w(0.0),
                    ),
            )
            .child(
                mm_gui::text(left.clone())
                    .key("panel-left")
                    .role("status")
                    .label(left)
                    .font(mm_gui::rune::TextStyle::new(22.0, 700.0))
                    .color(match pace {
                        Pace::Calm => theme.text,
                        p => p.color(theme),
                    })
                    .wrap(),
            )
            .child(label(theme, what).color(theme.text_dim).wrap())
            .child(caption(theme, "Esc cancels.").color(theme.text_dim))
    }
}

#[cfg(test)]
mod tests;
