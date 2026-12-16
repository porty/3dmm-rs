//! The scene over its frames: where it ends and starts (Trim: `SCEN::FChopCore`,
//! `FChopBackCore`; "+ Frame"), the camera view and its changes, and how far a walk being
//! recorded is from the scene's end.

use mm_movie::file::SceneEventKind;

use crate::tools::Gesture;

use super::*;

/// The scene's end being dragged on the timeline. Nothing changes until the release, and
/// nothing at all if the movie has changed meanwhile.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EndDrag {
    /// The state of the movie ([`Project::generation`](crate::Project::generation)) at the
    /// press: a scene has no name of its own, and another one can come to have its number.
    pub generation: u64,
    /// The scene, its last frame, and the one it is dragged to.
    pub scene: usize,
    pub last: i32,
    pub to: i32,
    /// Where the handle was at the press.
    pub from: i32,
    /// Points a frame, and the last frame the lanes have room for.
    pub pitch: f32,
    pub room: i32,
}

/// A walk that isn't in the movie yet: being recorded, or through clicked points.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Walk {
    pub arid: i32,
    /// Its first and last frame.
    pub from: i32,
    pub end: i32,
}

/// How far a walk that ends at `end` is from the end of its scene, of frames `first` to
/// `last`. One with a single frame has no end to keep to: the walk makes its length.
pub fn left_text((first, last): (i32, i32), end: i32) -> String {
    if last == first {
        let n = i64::from(end) - i64::from(first) + 1;
        return format!("Now {n} frame{}", if n == 1 { "" } else { "s" });
    }
    match i64::from(last) - i64::from(end) {
        0 => "Last frame".into(),
        1 => "1 frame left".into(),
        n if n > 0 => format!("{n} frames left"),
        n => format!("+{} past the end", -n),
    }
}

/// How many frames the scene has as shown: a scene of one frame grows with the walk.
pub fn length_shown((first, last): (i32, i32), end: i32) -> i32 {
    (if last == first { end.max(last) } else { last }) - first + 1
}

/// How a walk's end is to the scene's, for the colour of its note.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pace {
    Calm,
    /// Half a second from the end, or at it.
    Near,
    Past,
}

impl Pace {
    pub fn of((first, last): (i32, i32), end: i32) -> Self {
        match i64::from(last) - i64::from(end) {
            _ if last == first => Pace::Calm,
            n if n < 0 => Pace::Past,
            0..=3 => Pace::Near,
            _ => Pace::Calm,
        }
    }

    pub fn color(self, theme: &Theme) -> mm_gui::Color {
        let l = if theme.dark { 0.78 } else { 0.5 };
        match self {
            Pace::Calm => walk_color(theme),
            Pace::Near => mm_gui::rune::oklch(l, 0.15, 75.0),
            Pace::Past => mm_gui::rune::oklch(l - 0.06, 0.18, 30.0),
        }
    }
}

/// The last frame the lanes have room for, in a scene of frames `first` to `last`: some
/// past the end, to drag it to. While a walk goes past the end there is more room, a
/// quarter at a time, so that the lanes mostly stay where they are.
pub fn lanes_room(first: i32, last: i32, end: i32) -> i32 {
    let len = |to: i32| to.saturating_sub(first);
    let mut room = last.saturating_add((len(last) / 8).max(12));
    while end >= room && room < i32::MAX {
        room = room.saturating_add((len(room) / 4).max(12));
    }
    room
}

/// A walk that isn't in the movie yet is drawn in.
pub fn walk_color(theme: &Theme) -> mm_gui::Color {
    mm_gui::rune::oklch(if theme.dark { 0.78 } else { 0.5 }, 0.11, 180.0)
}

/// Why the scene can't be trimmed.
const NO_CONTENT: &str = "needs the 3D Movie Maker content";

impl Studio {
    /// Frame `f` of the current scene as it is shown: counted from the scene's first.
    pub(crate) fn frame_no(&self, f: i32) -> i32 {
        f - self.frames().map_or(1, |(a, _)| a) + 1
    }

    /// The walk being recorded on the stage, as of its last live picture.
    pub(crate) fn recording(&self) -> Option<Walk> {
        match self.gesture {
            Gesture::Record {
                arid,
                scene,
                frame,
                end,
                ..
            } if self.cursor().scene == Some(scene) => Some(Walk {
                arid,
                from: frame,
                end,
            }),
            _ => None,
        }
    }

    /// The walk being recorded, or the one through the points clicked so far.
    pub(crate) fn walk(&self) -> Option<Walk> {
        self.recording().or_else(|| {
            let p = self.points.as_ref()?;
            Some(Walk {
                arid: p.arid,
                from: p.frame,
                end: p.end?,
            })
        })
    }

    /// The frame the timeline shows: the cursor's, or where a recording is.
    pub(crate) fn frame_shown(&self) -> i32 {
        self.recording().map_or(self.cursor().frame, |w| w.end)
    }

    /// "frames 1–37, 12 frames left", for the status line.
    pub(crate) fn walk_text(&self, from: i32, end: i32) -> String {
        let left = self.frames().map_or_else(String::new, |f| {
            let left = self.countdown(f, end).0;
            // ("+3 past Alexander’s stop" keeps its name.)
            let mut c = left.chars();
            let first = c.next().map(|c| c.to_ascii_lowercase());
            format!(
                ", {}{}",
                first.map_or_else(String::new, String::from),
                c.as_str()
            )
        });
        format!(
            "frames {}–{}{left}",
            self.frame_no(from),
            self.frame_no(end)
        )
    }

    // ---- the scene's end and start ----

    pub(crate) fn extend_scene(&mut self) {
        if let (Some(scene), Some((_, last))) = (self.cursor().scene, self.frames()) {
            self.playing = false;
            self.run(&mut SceneCommand::Extend {
                scene,
                frame: last + 1,
            });
        }
    }

    /// The scene ends at frame `to`, its last: what comes after goes (paths, sounds, text
    /// boxes, camera changes, actors that only enter later), or frames are added up to it.
    /// The cursor stays where it is if it can. One undoable step; returns whether anything
    /// changed.
    pub(crate) fn trim_end(&mut self, to: i32) -> bool {
        let (Some(scene), Some((first, last))) = (self.cursor().scene, self.frames()) else {
            return false;
        };
        self.end_drag = None;
        self.trimming = None;
        if to == last || to < first || (to < last && !self.may_trim()) {
            return false;
        }
        self.before_trim();
        let at = self.cursor().frame;
        let done = if to > last {
            self.run(&mut SceneCommand::Extend { scene, frame: to })
                .is_some()
        } else {
            self.chop(ActorOp::Chop, to)
        };
        if done {
            self.goto(scene, at);
            self.status = format!(
                "The scene ends at frame {} ({})",
                self.frame_no(to),
                if to > last {
                    format!("{} added", frames_text(to - last))
                } else {
                    format!("{} cut", frames_text(last - to))
                }
            );
        }
        done
    }

    /// The scene starts at frame `from`, its first: what comes before goes, and everything
    /// is at this frame as it was. One undoable step; returns whether anything changed.
    pub(crate) fn trim_start(&mut self, from: i32) -> bool {
        let Some((first, last)) = self.frames() else {
            return false;
        };
        if from <= first || from > last || !self.may_trim() {
            return false;
        }
        self.before_trim();
        let done = self.chop(ActorOp::ChopBack, from);
        if done {
            self.status = format!(
                "The scene starts here ({} cut, {} left)",
                frames_text(from - first),
                frames_text(last - from + 1)
            );
        }
        done
    }

    /// Whether the scene can be cut: what that does to the actors takes their templates.
    /// Says so if not.
    pub(crate) fn may_trim(&mut self) -> bool {
        if self.env.is_none() {
            self.status = format!("Trimming the scene {NO_CONTENT}");
        }
        self.env.is_some()
    }

    /// Typing is kept (a step of its own), and the movie stops.
    fn before_trim(&mut self) {
        self.playing = false;
        self.cancel_gesture();
        self.end_text_edit();
    }

    fn chop(&mut self, op: ActorOp, frame: i32) -> bool {
        let boxes = self.box_count();
        let done = self.actor_op_at(op, frame).is_some();
        self.boxes_moved(boxes);
        done
    }

    /// How many text boxes the current scene has.
    pub(crate) fn box_count(&self) -> Option<usize> {
        let d = self.project.doc().scene(self.cursor().scene?)?;
        Some(d.tboxes.len())
    }

    /// The scene had `before` text boxes: with another number now, the selected one's may be
    /// another box's.
    pub(crate) fn boxes_moved(&mut self, before: Option<usize>) {
        if self.box_count() != before && self.selected_text.take().is_some() {
            self.editing = None;
            self.overlay += 1;
        }
    }

    /// The items that trim the scene at the cursor.
    pub(crate) fn trim_items(&self, theme: &Theme) -> Vec<El> {
        let Some((first, last)) = self.frames() else {
            return Vec::new();
        };
        let f = self.cursor().frame;
        let can = self.env.is_some();
        let item = |key: &str, label: &str, cut: i32, none: &str, cmd: Cmd| {
            let cut = if can { cut } else { 0 };
            let hint = match cut {
                _ if !can => NO_CONTENT.to_string(),
                n if n > 0 => format!("cuts {}", frames_text(n)),
                _ => none.to_string(),
            };
            let e = menu_item(theme, key, label, &hint, None, move |s: &mut Studio, tx| {
                if cut > 0 {
                    s.menu = None;
                    s.command(cmd, tx);
                }
            });
            if cut > 0 { e } else { off(e) }
        };
        vec![
            mm_gui::widgets::menu_heading(theme, "Scene"),
            item(
                "trim-end",
                "End scene here",
                last - f,
                "this is its last frame",
                Cmd::EndHere,
            ),
            item(
                "trim-start",
                "Start scene here",
                f - first,
                "this is its first frame",
                Cmd::StartHere,
            ),
        ]
    }

    // ---- the camera view ----

    /// Shows the scene from view `camera` from this frame on, to the next change. The
    /// actors stay where they are.
    pub(crate) fn set_camera(&mut self, camera: i32) {
        if let Some(scene) = self.cursor().scene {
            self.playing = false;
            let frame = self.cursor().frame;
            // (Not the number of steps, which stops growing at the history's limits.)
            self.commit_text();
            let before = self.project.editor.save_point();
            let ran = self.run(&mut SceneCommand::Camera {
                scene,
                frame,
                camera,
            });
            if ran.is_some() {
                self.status = if self.project.editor.save_point() == before {
                    format!("Camera {} is the view here already", camera + 1)
                } else {
                    format!("Camera {} from frame {}", camera + 1, self.frame_no(frame))
                };
            }
        }
    }

    /// The camera changes of the current scene: `(frame, view)`, one for each frame whose
    /// view is another than that of the frame before. (The view the scene starts with is no
    /// change.)
    pub(crate) fn camera_changes(&self) -> Vec<(i32, i32)> {
        let scene = self
            .cursor()
            .scene
            .and_then(|i| self.preview.as_ref()?.movie.data.scenes.get(i));
        let Some(s) = scene else {
            return Vec::new();
        };
        let mut out: Vec<(i32, i32)> = Vec::new();
        let mut start = 0;
        for e in &s.frame_events {
            let SceneEventKind::Camera(c) = e.kind else {
                continue;
            };
            if e.frame <= s.first_frame {
                start = c;
                continue;
            }
            out.pop_if(|l| l.0 == e.frame);
            if out.last().map_or(start, |l| l.1) != c {
                out.push((e.frame, c));
            }
        }
        out
    }

    /// Takes away the camera change at frame `f`: the view before it goes on, to the next
    /// change. That is choosing the view before it at `f` (`FChangeCamCore` then stores
    /// none). The cursor stays.
    pub(crate) fn remove_camera(&mut self, f: i32) -> bool {
        self.refresh_preview();
        let changes = self.camera_changes();
        let (Some(scene), Some(i)) = (self.cursor().scene, changes.iter().position(|c| c.0 == f))
        else {
            return false;
        };
        let camera = match i.checked_sub(1) {
            Some(i) => changes[i].1,
            None => self.first_camera(),
        };
        self.playing = false;
        let at = self.cursor().frame;
        let done = self
            .run(&mut SceneCommand::Camera {
                scene,
                frame: f,
                camera,
            })
            .is_some();
        if done {
            self.goto(scene, at);
            self.status = format!(
                "Camera change at frame {} removed: camera {} goes on",
                self.frame_no(f),
                camera + 1
            );
        }
        done
    }

    /// The view the current scene starts with.
    pub(crate) fn first_camera(&self) -> i32 {
        let scene = self
            .cursor()
            .scene
            .and_then(|i| self.preview.as_ref()?.movie.data.scenes.get(i));
        scene.map_or(0, |s| {
            s.frame_events
                .iter()
                .take_while(|e| e.frame <= s.first_frame)
                .filter_map(|e| match e.kind {
                    SceneEventKind::Camera(c) => Some(c),
                    _ => None,
                })
                .last()
                .unwrap_or(0)
        })
    }

    /// The view of the current frame.
    pub(crate) fn camera_here(&self) -> i32 {
        let f = self.cursor().frame;
        self.camera_changes()
            .iter()
            .rev()
            .find(|c| c.0 <= f)
            .map_or_else(|| self.first_camera(), |c| c.1)
    }

    /// Why there is no view to choose for the current scene, if there is none.
    pub(crate) fn one_view(&self) -> Option<&'static str> {
        let n = self
            .scene_background()
            .map_or(0, |bg| self.catalog.cameras_of(&bg).len());
        match n {
            0 => Some("This scene's background isn't in the content"),
            1 => Some("This background has only one camera view"),
            _ => None,
        }
    }

    /// The button of the camera views, with the current one's name.
    pub(crate) fn camera_button(&self, theme: &Theme) -> El {
        let name = format!("Camera {}", self.camera_here() + 1);
        let no = self.one_view();
        let (tipt, on) = (
            no.unwrap_or("Change the camera view from this frame on"),
            no.is_none(),
        );
        let b = menu_button(
            theme,
            "camera",
            &name,
            tipt,
            self.menu == Some(Menu::Cameras),
            move |s: &mut Studio| {
                if on {
                    s.playing = false;
                    s.toggle_menu(Menu::Cameras);
                }
            },
        )
        .label(format!("Camera view: {name}"))
        .help_side(Side::Bottom);
        if on { b } else { off(b) }
    }

    /// The camera views, under their button.
    pub(crate) fn camera_menu(&self, theme: &Theme) -> El {
        const W: f32 = 412.0;
        let f = self.cursor().frame;
        let mut items = vec![mm_gui::widgets::menu_heading(
            theme,
            &format!("Camera view from frame {}", self.frame_no(f)),
        )];
        if let Some(bg) = self.scene_background() {
            items.push(
                col()
                    .key("camera-scroll")
                    .w_full()
                    .max_h(300.0)
                    .px(4.0)
                    .scroll(ScrollSpec::default())
                    .child(self.camera_tiles(
                        theme,
                        "camera-view",
                        &bg,
                        Some(self.camera_here()),
                        W - 16.0,
                        |s, cam| {
                            s.menu = None;
                            s.set_camera(cam);
                        },
                    )),
            );
        }
        items.push(
            col().w_full().px(8.0).py(4.0).child(
                caption(
                    theme,
                    "The actors stay where they are. The view lasts until the next camera \
                     change, marked on the timeline.",
                )
                .wrap(),
            ),
        );
        if self.camera_changes().iter().any(|c| c.0 == f) {
            items.push(self.remove_camera_item(theme, f));
        }
        menu(
            theme,
            "menu",
            "camera",
            (Side::Bottom, Align::End),
            W,
            items,
            |s: &mut Studio| s.menu = None,
        )
    }

    fn remove_camera_item(&self, theme: &Theme, f: i32) -> El {
        menu_item(
            theme,
            "camera-remove",
            "Remove this camera change",
            "",
            None,
            move |s: &mut Studio, tx| {
                s.menu = None;
                s.command(Cmd::RemoveCamera(f), tx);
            },
        )
    }

    /// The menu of the camera change at frame `f`.
    pub(crate) fn camera_mark_items(&self, theme: &Theme, f: i32) -> Vec<El> {
        let view = self
            .camera_changes()
            .iter()
            .find(|c| c.0 == f)
            .map_or(0, |c| c.1);
        let no = self.one_view();
        let on = no.is_none();
        let change = menu_item(
            theme,
            "camera-change",
            "Change the view…",
            "",
            None,
            move |s: &mut Studio, _| {
                if on {
                    s.set_frame(f);
                    s.menu = Some(Menu::Cameras);
                }
            },
        );
        let change = match no {
            Some(why) => off(change.help(why)),
            None => change,
        };
        vec![
            mm_gui::widgets::menu_heading(
                theme,
                &format!("Camera {} from frame {}", view + 1, self.frame_no(f)),
            ),
            change,
            self.remove_camera_item(theme, f),
        ]
    }
}

/// "1 frame", "12 frames".
pub fn frames_text(n: i32) -> String {
    format!("{n} frame{}", if n == 1 { "" } else { "s" })
}

/// A control that can't be used now.
fn off(e: El) -> El {
    e.disabled(true)
        .opacity(0.45)
        .hover_fill(mm_gui::Color::TRANSPARENT)
        .press_fill(mm_gui::Color::TRANSPARENT)
        .cursor(mm_gui::rune::Cursor::Default)
}

#[cfg(test)]
pub(crate) mod tests;
