//! Text boxes on the stage (milestone M7c): a box made by dragging a rectangle with the
//! text tool, typing in place (a Rune text field over the box), and the style toolbar:
//! font, size, bold, italic, underline, colour, alignment, background, story or credits,
//! showing and hiding from the frame, deleting. Each is a `TextCommand`
//! (`mm_edit::text`, the ports of `MVIE::FInsTbox`, `TBOX::SetRc`, `TXRD::FApplyChp` and
//! the rest).
//!
//! Typing is committed as one "Typing" step when the typing ends (a click elsewhere,
//! Escape, Done, another command) or after a pause: the characters that changed between
//! the box's text and the field's are replaced (`TextOp::Text` with that range), so the
//! formatting of the rest stays, and new characters take the formatting of the one
//! before them, as in retail.

use mm_edit::{CharChange, TextCommand, TextOp};
use mm_gui::rune::{TextEdit, TextStyle, text_input};
use mm_gui::widgets::{button, caption, heading, label, spacer, toggle_button};
use mm_gui::{Cx, El, Theme, col, el, row};
use mm_movie::file::TextBoxFile;
use mm_movie::text::{Acr, CharProps, Justify, style};

use crate::{Studio, Tool};

/// The fonts the text metrics know (`mm_movie::winfont`), the Studio's first.
pub const FONTS: [&str; 4] = ["Comic Sans MS", "Arial", "Times New Roman", "Courier New"];
/// The sizes the size buttons step through (the Studio's font size list).
pub const SIZES: [i32; 12] = [8, 10, 12, 14, 16, 18, 20, 24, 28, 36, 48, 72];

/// Typing is committed after this long without a key (seconds).
const TYPING_PAUSE_S: f64 = 1.5;

/// Text colours offered: studio palette indices nearest to these colours (black is the
/// default, which a text box draws yellow).
const SWATCHES: [[u8; 3]; 10] = [
    [255, 255, 255],
    [255, 0, 0],
    [255, 128, 0],
    [255, 255, 0],
    [0, 192, 0],
    [0, 255, 255],
    [0, 64, 255],
    [160, 0, 255],
    [255, 128, 192],
    [128, 128, 128],
];

/// Studio palette index nearest to `rgb`.
fn nearest_index(rgb: [u8; 3]) -> u8 {
    let pal = mm_image::Palette::studio();
    let mut best = (u32::MAX, 0u8);
    for i in 10..246u16 {
        let c = pal.get(i as u8);
        let d: u32 = (0..3)
            .map(|k| (i32::from(c[k]) - i32::from(rgb[k])).unsigned_abs().pow(2))
            .sum();
        if d < best.0 {
            best = (d, i as u8);
        }
    }
    best.1
}

/// A UI colour from sRGB bytes.
pub fn hex(c: [u8; 3]) -> mm_gui::Color {
    // Rune's colours are linear.
    let lin = |v: u8| {
        let v = f32::from(v) / 255.0;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    mm_gui::Color {
        r: lin(c[0]),
        g: lin(c[1]),
        b: lin(c[2]),
        a: 1.0,
    }
}

/// Stored text as typed text: a paragraph mark (CR LF, or a lone CR or LF as other
/// programs may have stored it) is one `\n`.
pub fn typed_form(stored: &str) -> String {
    typed_form_map(stored).0
}

/// [`typed_form`], and the stored character index of each typed character (and of the
/// end).
pub fn typed_form_map(stored: &str) -> (String, Vec<usize>) {
    let c: Vec<char> = stored.chars().collect();
    let (mut out, mut map) = (String::with_capacity(stored.len()), Vec::new());
    let mut i = 0;
    while i < c.len() {
        map.push(i);
        if c[i] == '\r' {
            out.push('\n');
            i += if c.get(i + 1) == Some(&'\n') { 2 } else { 1 };
        } else {
            out.push(c[i]);
            i += 1;
        }
    }
    map.push(c.len());
    (out, map)
}

/// Changed regions closer than this many characters are one edit (the few characters
/// between them are typed over).
const MERGE_GAP: usize = 3;
/// Beyond this many single-character differences, the change is one edit.
const MAX_DIFF: usize = 400;

/// A changed region: `old` characters `a0..a1` became `new` characters `b0..b1`.
type Hunk = (usize, usize, usize, usize);

/// The regions where `a` and `b` differ (Myers' diff on characters), in order.
fn diff_hunks(a: &[char], b: &[char]) -> Vec<Hunk> {
    let p = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let s = a[p..]
        .iter()
        .rev()
        .zip(b[p..].iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    let (x, y) = (&a[p..a.len() - s], &b[p..b.len() - s]);
    if x.is_empty() && y.is_empty() {
        return Vec::new();
    }
    let whole = vec![(0, x.len(), 0, y.len())];
    let mut hunks = myers(x, y, MAX_DIFF).unwrap_or(whole);
    // Close regions are one.
    let mut out: Vec<Hunk> = Vec::new();
    for h in hunks.drain(..) {
        match out.last_mut() {
            Some(l) if h.0 - l.1 < MERGE_GAP => {
                l.1 = h.1;
                l.3 = h.3;
            }
            _ => out.push(h),
        }
    }
    out.into_iter()
        .map(|(a0, a1, b0, b1)| (a0 + p, a1 + p, b0 + p, b1 + p))
        .collect()
}

/// Myers' O(ND) diff of `x` and `y` with at most `max_d` differences, as changed regions.
fn myers(x: &[char], y: &[char], max_d: usize) -> Option<Vec<Hunk>> {
    let (n, m) = (x.len() as isize, y.len() as isize);
    let off = max_d as isize + 1;
    let mut v = vec![0isize; 2 * off as usize + 1];
    // The furthest points before each round, for k in -d-1..=d+1.
    let mut trace: Vec<Vec<isize>> = Vec::new();
    for d in 0..=max_d as isize {
        trace.push(v[(off - d - 1) as usize..=(off + d + 1) as usize].to_vec());
        let mut k = -d;
        while k <= d {
            let i = (off + k) as usize;
            let mut px = if k == -d || (k != d && v[i - 1] < v[i + 1]) {
                v[i + 1]
            } else {
                v[i - 1] + 1
            };
            let mut py = px - k;
            while px < n && py < m && x[px as usize] == y[py as usize] {
                px += 1;
                py += 1;
            }
            v[i] = px;
            if px >= n && py >= m {
                return Some(backtrack(&trace, n, m, d));
            }
            k += 2;
        }
    }
    None
}

/// The edits of a Myers path ending at `(n, m)` after `d` rounds, grouped into regions.
fn backtrack(trace: &[Vec<isize>], n: isize, m: isize, d: isize) -> Vec<Hunk> {
    // Single edits, from the end: (x, y) before the edit, and whether it inserts.
    let mut edits = Vec::new();
    let (mut x, mut y) = (n, m);
    for d in (1..=d).rev() {
        let w = &trace[d as usize];
        let get = |k: isize| w[(k + d + 1) as usize];
        let k = x - y;
        let pk = if k == -d || (k != d && get(k - 1) < get(k + 1)) {
            k + 1
        } else {
            k - 1
        };
        let px = get(pk);
        let py = px - pk;
        edits.push((px as usize, py as usize, pk == k + 1));
        x = px;
        y = py;
    }
    edits.reverse();
    let mut out: Vec<Hunk> = Vec::new();
    for (ex, ey, ins) in edits {
        let (ex1, ey1) = if ins { (ex, ey + 1) } else { (ex + 1, ey) };
        match out.last_mut() {
            Some(l) if l.1 == ex && l.3 == ey => {
                l.1 = ex1;
                l.3 = ey1;
            }
            _ => out.push((ex, ex1, ey, ey1)),
        }
    }
    out
}

/// The edits that turn the box's stored text into `new` (typed form): `old` is the
/// stored text's typed form and `map` its stored indices ([`typed_form_map`]). Each is
/// the stored-character range to replace and its new text; the characters between keep
/// their formatting.
pub fn text_changes(old: &str, map: &[usize], new: &str) -> Vec<(std::ops::Range<usize>, String)> {
    let a: Vec<char> = old.chars().collect();
    let b: Vec<char> = new.chars().collect();
    diff_hunks(&a, &b)
        .into_iter()
        .map(|(a0, a1, b0, b1)| (map[a0]..map[a1], b[b0..b1].iter().collect()))
        .collect()
}

/// What can be typed into a box: Windows-1252 characters, tabs and line breaks (CR LF
/// and CR become `\n`). Returns the text and how many characters were left out.
pub fn storable(text: &str) -> (String, usize) {
    let t = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut dropped = 0;
    let out = t
        .chars()
        .filter(|&c| {
            let mut buf = [0u8; 4];
            let ok = matches!(c, '\t' | '\n')
                || (!c.is_control()
                    && mm_core::stn::encode_cp1252(c.encode_utf8(&mut buf)).is_some());
            if !ok {
                dropped += 1;
            }
            ok
        })
        .collect();
    (out, dropped)
}

/// Byte offset in `s` → character index.
fn char_index(s: &str, byte: usize) -> usize {
    s.char_indices().take_while(|(i, _)| *i < byte).count()
}

impl Studio {
    /// The text box `tbox` of the current scene, as saved.
    pub(crate) fn text_file(&self, tbox: usize) -> Option<&TextBoxFile> {
        let scene = self.cursor().scene?;
        self.preview
            .as_ref()?
            .movie
            .data
            .scenes
            .get(scene)?
            .text_boxes
            .get(tbox)
    }

    pub(crate) fn text_rect(&self, tbox: usize) -> Option<[i32; 4]> {
        self.text_file(tbox).map(|b| b.rect)
    }

    pub(crate) fn select_text(&mut self, tbox: usize) {
        if self.editing.is_some_and(|e| e != tbox) {
            self.end_text_edit();
        }
        self.selected_text = Some(tbox);
        self.selected = None;
        self.overlay += 1;
    }

    /// Run a text box command; returns the box it left.
    pub(crate) fn text_command(&mut self, mut cmd: TextCommand) -> Option<usize> {
        let label = cmd.op.label();
        match self.project.editor.run(&mut cmd) {
            Ok(e) => {
                self.changed(e);
                self.status = label.to_string();
                cmd.tbox
            }
            Err(e) => {
                self.status = format!("{label}: {e}");
                None
            }
        }
    }

    /// A text box operation on the selected box at the cursor. While typing, the field
    /// gets the keyboard back afterwards (a style button took it).
    fn selected_text_op(&mut self, f: impl FnOnce(usize) -> TextOp) {
        if !self.commit_text() {
            return;
        }
        let (Some(scene), Some(tbox)) = (self.cursor().scene, self.selected_text) else {
            self.status = "Select a text box first".into();
            return;
        };
        let frame = self.cursor().frame;
        let boxes = |s: &Studio| s.project.doc().scene(scene).map(|d| d.tboxes.len());
        let before = boxes(self);
        self.text_command(TextCommand::new(scene, frame, f(tbox)));
        // The others after it moved down: the index names another box now.
        let deleted = boxes(self).is_none_or(|n| before.is_some_and(|b| n < b) || tbox >= n);
        if deleted {
            // Deleted (hidden at or before its first frame): nothing is typed in it now.
            self.selected_text = None;
            self.editing = None;
            self.overlay += 1;
        } else if self.editing.is_some() {
            self.focus_text = true;
        }
    }

    /// The box's text as stored now (the document's, else the preview's).
    pub(crate) fn stored_text(&self, tbox: usize) -> Option<String> {
        let scene = self.cursor().scene?;
        match self.project.doc().scene(scene) {
            Some(d) => d.tboxes.get(tbox).map(|b| b.text_box.text.text.clone()),
            None => self.text_file(tbox).map(|b| b.text.text.clone()),
        }
    }

    /// Whether there is typing not committed yet.
    pub(crate) fn typing_pending(&self) -> bool {
        self.editing.is_some() && self.text_edit.text != self.text_committed
    }

    /// The text tool's rectangle: a new box, then typing goes into it.
    pub(crate) fn add_text_box(&mut self, rect: [i32; 4], story: bool) -> Option<usize> {
        let scene = self.cursor().scene?;
        let frame = self.cursor().frame;
        let tbox =
            self.text_command(TextCommand::new(scene, frame, TextOp::Add { rect, story }))?;
        self.tool = Tool::Select;
        self.selected_text = Some(tbox);
        self.selected = None;
        self.editing = None;
        self.refresh_preview();
        self.begin_text_edit(tbox);
        Some(tbox)
    }

    /// Start typing in box `tbox`.
    pub(crate) fn begin_text_edit(&mut self, tbox: usize) {
        if self.editing == Some(tbox) {
            // Already typing there: the field gets the keyboard back.
            self.focus_text = true;
            return;
        }
        self.end_text_edit();
        self.refresh_preview();
        let Some(stored) = self.stored_text(tbox) else {
            return;
        };
        let text = typed_form(&stored);
        let mut edit = TextEdit::new(text.clone());
        edit.set_caret(text.len());
        self.text_edit = edit;
        self.text_committed = text;
        self.editing = Some(tbox);
        self.editing_scene = self.cursor().scene;
        self.selected_text = Some(tbox);
        self.focus_text = true;
        self.status = "Type the text; Esc or a click outside ends typing".into();
    }

    /// Leave out of the field what a box can't store (characters outside Windows-1252,
    /// control characters), keeping the caret where it was in the rest.
    fn storable_field(&mut self) -> usize {
        let (text, dropped) = storable(&self.text_edit.text);
        if text != self.text_edit.text {
            let (caret, _) = self.text_edit.range();
            let before = storable(&self.text_edit.text[..caret]).0;
            self.text_edit.replace_text(text);
            self.text_edit.set_caret(before.len());
        }
        dropped
    }

    /// Commit what was typed since the last commit (one "Typing" step, however many
    /// places changed). Returns false if it could not be stored (the typing stays in the
    /// field).
    pub(crate) fn commit_text(&mut self) -> bool {
        let (Some(tbox), Some(scene)) = (self.editing, self.cursor().scene) else {
            return true;
        };
        if self.editing_scene != Some(scene) {
            // Its scene went (deleted, moved, undone): the typing has nowhere to go.
            self.editing = None;
            return true;
        }
        let dropped = self.storable_field();
        let Some(stored) = self.stored_text(tbox) else {
            // The box went away.
            self.editing = None;
            return true;
        };
        let (old, map) = typed_form_map(&stored);
        let edits = text_changes(&old, &map, &self.text_edit.text);
        let left_out = |n: usize| {
            format!(
                " ({n} character{} left out: 3D Movie Maker stores only Windows-1252 text)",
                if n == 1 { "" } else { "s" }
            )
        };
        if edits.is_empty() {
            self.text_committed = self.text_edit.text.clone();
            if dropped > 0 {
                self.status = format!("Typing{}", left_out(dropped));
            }
            return true;
        }
        let frame = self.cursor().frame;
        let mut cmd = mm_edit::TypingCommand {
            scene,
            frame,
            tbox,
            edits,
        };
        match self.project.editor.run(&mut cmd) {
            Ok(e) => {
                self.changed(e);
                self.text_committed = self.text_edit.text.clone();
                self.status = "Typing".into();
                if dropped > 0 {
                    self.status += &left_out(dropped);
                }
                true
            }
            Err(e) => {
                self.status = format!("Typing: {e}");
                false
            }
        }
    }

    /// Stop typing (committing it; what can't be stored is dropped, with a message).
    pub(crate) fn end_text_edit(&mut self) {
        self.end_text3d_run();
        if !self.commit_text() {
            let keep = self.text_committed.clone();
            self.text_edit.replace_text(keep);
            self.status += " (typing undone)";
        }
        if self.editing.take().is_some() {
            self.overlay += 1;
        }
    }

    /// Typing paused long enough: commit it.
    pub(crate) fn text_tick(&mut self, now: f64) {
        if self.editing.is_none() {
            return;
        }
        if self.text_edit.text != self.text_seen {
            self.text_seen = self.text_edit.text.clone();
            self.typed_at = now;
        } else if self.text_edit.text != self.text_committed
            && now - self.typed_at > TYPING_PAUSE_S
            && !self.commit_text()
        {
            // Not storable: tried again after another pause.
            self.typed_at = now;
        }
    }

    /// The characters the style tools change: the selection while typing (stored
    /// characters; a caret is an insertion point, whose typing formatting changes), else
    /// the whole box. Call after committing the typing.
    fn style_range(&self) -> Option<std::ops::Range<usize>> {
        let tbox = self.editing?;
        let (a, b) = self.text_edit.range();
        let t = &self.text_edit.text;
        let (a, b) = (char_index(t, a.min(b)), char_index(t, a.max(b)));
        let (_, map) = typed_form_map(&self.stored_text(tbox)?);
        let stored = |i: usize| map.get(i).or(map.last()).copied().unwrap_or(0);
        Some(stored(a)..stored(b))
    }

    /// The box's rich text as it is now (the document's, else the preview's).
    pub(crate) fn box_text(&self, tbox: usize) -> Option<&mm_movie::text::RichText> {
        let scene = self.cursor().scene?;
        match self.project.doc().scene(scene) {
            Some(d) => d.tboxes.get(tbox).map(|b| &b.text_box.text),
            None => self.text_file(tbox).map(|b| &b.text),
        }
    }

    /// The character properties of what the style tools change: its first character's,
    /// or at an insertion point what typing there takes (`TXRG::_FetchChpSel`).
    fn style_here(&self) -> Option<CharProps> {
        let tbox = self.selected_text?;
        let rt = self.box_text(tbox)?;
        let range = self.style_range();
        let caret = range.as_ref().is_some_and(|r| r.is_empty());
        let mut at = range.as_ref().map_or(0, |r| r.start);
        // An insertion point given formatting (or an empty box).
        if let Some((ins_at, props)) = self
            .cursor()
            .scene
            .and_then(|s| self.project.doc().scene(s))
            .and_then(|d| d.tboxes.get(tbox))
            .and_then(|d| d.insert_props.as_ref())
            && (rt.text.is_empty() || (caret && *ins_at == at))
        {
            return Some(props.clone());
        }
        if caret && at > 0 {
            // The preceding character's, unless the caret starts a non-empty paragraph.
            let chars: Vec<char> = rt.text.chars().collect();
            let para_start = matches!(chars.get(at - 1), Some('\n' | '\r'));
            let empty_para = !matches!(chars.get(at), Some(c) if *c != '\r' && *c != '\n');
            if !para_start || empty_para {
                at -= 1;
            }
        }
        rt.runs
            .iter()
            .find(|r| r.start <= at && at < r.end)
            .or(rt.runs.last().filter(|r| r.end <= at))
            .or(rt.runs.first())
            .map(|r| r.props.clone())
            .or_else(|| {
                Some(CharProps {
                    style: 0,
                    font: rt.default_font.clone(),
                    size: rt.default_size,
                    offset: 0,
                    fore: Acr::BLACK,
                    back: Acr::Clear,
                })
            })
    }

    pub(crate) fn format_text(&mut self, change: CharChange) {
        if !self.commit_text() {
            return;
        }
        let range = self.style_range();
        self.selected_text_op(|tbox| TextOp::Format {
            tbox,
            range,
            change,
        });
    }

    pub(crate) fn toggle_style(&mut self, bit: u32) {
        if !self.commit_text() {
            return;
        }
        let cur = self.style_here().map_or(0, |p| p.style);
        self.format_text(CharChange::Style(cur ^ bit));
    }

    pub(crate) fn step_size(&mut self, d: i32) {
        if !self.commit_text() {
            return;
        }
        let cur = self
            .style_here()
            .map_or(mm_edit::text::DEFAULT_SIZE, |p| p.size);
        let next = if d > 0 {
            SIZES.iter().copied().find(|&s| s > cur).unwrap_or(cur)
        } else {
            SIZES
                .iter()
                .rev()
                .copied()
                .find(|&s| s < cur)
                .unwrap_or(cur)
        };
        if next != cur {
            self.format_text(CharChange::Size(next));
        }
    }

    pub(crate) fn align_text(&mut self, justify: Justify) {
        if !self.commit_text() {
            return;
        }
        let range = self.style_range();
        self.selected_text_op(|tbox| TextOp::Align {
            tbox,
            range,
            justify,
        });
    }

    pub(crate) fn text_background(&mut self, color: Acr) {
        self.selected_text_op(|tbox| TextOp::Background { tbox, color });
    }

    pub(crate) fn text_story(&mut self, story: bool) {
        self.selected_text_op(|tbox| TextOp::Story { tbox, story });
    }

    pub(crate) fn show_text(&mut self, show: bool) {
        self.selected_text_op(|tbox| {
            if show {
                TextOp::Show { tbox }
            } else {
                TextOp::Hide { tbox }
            }
        });
    }

    pub(crate) fn delete_text(&mut self) {
        self.end_text_edit();
        self.selected_text_op(|tbox| TextOp::Delete { tbox });
        self.selected_text = None;
    }

    // ---- views ----

    /// The text box panel: style toolbar and lifetime.
    pub(crate) fn text_panel(&self, theme: &Theme, tbox: usize) -> El {
        let mut c = col().w_full().gap(8.0).child(
            row()
                .w_full()
                .center_y()
                .child(heading(theme, format!("Text box {}", tbox + 1)))
                .child(spacer())
                .child(button(theme, "text-done", "Done", |s: &mut Studio| {
                    s.end_text_edit();
                    s.selected_text = None;
                    s.overlay += 1;
                })),
        );
        let Some(b) = self.text_file(tbox) else {
            return c.child(caption(theme, "Not in this scene."));
        };
        let props = self.style_here();
        let font = props
            .as_ref()
            .map_or(mm_edit::text::DEFAULT_FONT.to_string(), |p| p.font.clone());
        let size = props
            .as_ref()
            .map_or(mm_edit::text::DEFAULT_SIZE, |p| p.size);
        let st = props.as_ref().map_or(0, |p| p.style);
        let frame = self.cursor().frame;
        let shown = b.visible_at(frame);
        let story = b.story;
        let justify = b
            .text
            .paragraphs
            .first()
            .map_or(Justify::Left, |p| p.props.justify);
        let editing = self.editing == Some(tbox);
        c = c
            .child(caption(
                theme,
                format!(
                    "{} · frames {}–{}",
                    if story { "story" } else { "credits (scrolls)" },
                    self.frame_no(b.first_frame),
                    if b.end_frame == mm_movie::file::NFRM_INVALID {
                        "end".to_string()
                    } else {
                        self.frame_no(b.end_frame - 1).to_string()
                    }
                ),
            ))
            .child(if editing {
                caption(theme, "Typing: select characters to style only those.").wrap()
            } else {
                button(theme, "text-edit", "Edit text", move |s: &mut Studio| {
                    s.begin_text_edit(tbox)
                })
            });
        // Font.
        let mut fonts = col().w_full().gap(4.0);
        for (i, f) in FONTS.iter().enumerate() {
            let on = font.eq_ignore_ascii_case(f);
            fonts = fonts.child(toggle_button(
                theme,
                &format!("font-{i}"),
                f,
                on,
                move |s: &mut Studio| s.format_text(CharChange::Font(FONTS[i].to_string())),
            ));
        }
        c = c.child(heading(theme, "Font")).child(fonts).child(
            row()
                .gap(6.0)
                .center_y()
                .child(button(theme, "size-down", "A−", |s: &mut Studio| {
                    s.step_size(-1)
                }))
                .child(label(theme, format!("{size} px")))
                .child(button(theme, "size-up", "A+", |s: &mut Studio| {
                    s.step_size(1)
                })),
        );
        c = c.child(
            row()
                .w_full()
                .flex_wrap()
                .gap(6.0)
                .child(toggle_button(
                    theme,
                    "bold",
                    "B",
                    st & style::BOLD != 0,
                    |s: &mut Studio| s.toggle_style(style::BOLD),
                ))
                .child(toggle_button(
                    theme,
                    "italic",
                    "I",
                    st & style::ITALIC != 0,
                    |s: &mut Studio| s.toggle_style(style::ITALIC),
                ))
                .child(toggle_button(
                    theme,
                    "underline",
                    "U",
                    st & style::UNDERLINE != 0,
                    |s: &mut Studio| s.toggle_style(style::UNDERLINE),
                ))
                // (A narrow panel has these on a line of their own.)
                .child(
                    row()
                        .gap(6.0)
                        .child(toggle_button(
                            theme,
                            "align-left",
                            "⇤",
                            justify == Justify::Left,
                            |s: &mut Studio| s.align_text(Justify::Left),
                        ))
                        .child(toggle_button(
                            theme,
                            "align-center",
                            "↔",
                            justify == Justify::Center,
                            |s: &mut Studio| s.align_text(Justify::Center),
                        ))
                        .child(toggle_button(
                            theme,
                            "align-right",
                            "⇥",
                            justify == Justify::Right,
                            |s: &mut Studio| s.align_text(Justify::Right),
                        )),
                ),
        );
        // Colours.
        let swatch = |key: String, rgb: [u8; 3], f: Box<dyn Fn(&mut Studio)>| {
            el().key(key.as_str())
                .size(22.0, 22.0)
                .radius(4.0)
                .border(1.0, theme.panel_border)
                .fill(hex(rgb))
                .cursor(mm_gui::rune::Cursor::Pointer)
                .on_press(move |s: &mut Studio| f(s))
        };
        let pal = mm_image::Palette::studio();
        let mut fg = row().gap(4.0).child(swatch(
            "color-default".into(),
            [255, 255, 0],
            Box::new(|s: &mut Studio| s.format_text(CharChange::Color(Acr::BLACK))),
        ));
        let mut bg = row()
            .gap(4.0)
            .child(button(theme, "back-none", "None", |s: &mut Studio| {
                s.text_background(Acr::Clear)
            }));
        for (i, rgb) in SWATCHES.iter().enumerate() {
            let idx = nearest_index(*rgb);
            let shown = pal.get(idx);
            fg = fg.child(swatch(
                format!("color-{i}"),
                shown,
                Box::new(move |s: &mut Studio| s.format_text(CharChange::Color(Acr::Index(idx)))),
            ));
            if i < 6 {
                bg = bg.child(swatch(
                    format!("back-{i}"),
                    shown,
                    Box::new(move |s: &mut Studio| s.text_background(Acr::Index(idx))),
                ));
            }
        }
        c = c
            .child(heading(theme, "Colour"))
            .child(fg.w_full().flex_wrap())
            .child(heading(theme, "Background"))
            .child(bg.w_full().flex_wrap());
        c.child(heading(theme, "Box"))
            .child(
                row()
                    .gap(6.0)
                    .child(toggle_button(
                        theme,
                        "text-story",
                        "Story",
                        story,
                        |s: &mut Studio| s.text_story(true),
                    ))
                    .child(toggle_button(
                        theme,
                        "text-credits",
                        "Credits",
                        !story,
                        |s: &mut Studio| s.text_story(false),
                    )),
            )
            .child(
                row()
                    .gap(6.0)
                    .child(if shown {
                        button(theme, "text-hide", "Hide from here", |s: &mut Studio| {
                            s.show_text(false)
                        })
                    } else {
                        button(theme, "text-show", "Show from here", |s: &mut Studio| {
                            s.show_text(true)
                        })
                    })
                    .child(button(theme, "text-delete", "Delete", |s: &mut Studio| {
                        s.delete_text()
                    })),
            )
    }

    /// The text field over the box being typed in, placed over the stage picture.
    pub(crate) fn text_overlay(&self, cx: &mut Cx<Self>, theme: &Theme) -> Option<El> {
        let tbox = self.editing?;
        let b = self.text_file(tbox)?;
        let [w, h] = cx.layout_size("stage")?;
        let [iw, ih] = cx.layout_size("stage-image")?;
        let (sw, sh) = mm_edit::text::STAGE;
        let k = iw / sw as f32;
        let (ox, oy) = ((w - iw) / 2.0, (h - ih) / 2.0);
        let [l, t, r, bt] = b.rect;
        let inset = mm_edit::text::BORDER as f32;
        let size = (b.text.default_size as f32 * k).clamp(10.0, 48.0);
        let field = text_input(&self.text_edit, TextStyle::new(size, 500.0))
            .key("tbox-input")
            .label("Text box")
            .color(hex([255, 255, 0]))
            .w_full()
            .h_full()
            .on_edit(|s: &mut Studio| &mut s.text_edit)
            .on_submit(|s: &mut Studio, _| s.text_edit.insert("\n"));
        let _ = (sh, ih, theme);
        Some(
            el().key("tbox-editor")
                .absolute(ox + (l as f32 + inset) * k, oy + (t as f32 + inset) * k)
                .size(
                    ((r - l) as f32 - 2.0 * inset).max(8.0) * k,
                    ((bt - t) as f32 - 2.0 * inset).max(8.0) * k,
                )
                .fill(hex([0, 0, 0]).alpha(0.6))
                .child(field),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The edits that turn `old` (stored with CR LF marks) into `new`.
    fn changes_of(old: &str, new: &str) -> Vec<(std::ops::Range<usize>, String)> {
        let (t, map) = typed_form_map(&old.replace('\n', "\r\n"));
        text_changes(&t, &map, new)
    }

    #[test]
    fn changes() {
        let one = |old: &str, new: &str| {
            let c = changes_of(old, new);
            assert!(c.len() <= 1, "{c:?}");
            c.into_iter().next()
        };
        assert_eq!(one("abc", "abc"), None);
        assert_eq!(one("", "Hi"), Some((0..0, "Hi".into())));
        assert_eq!(one("Hello", "Help"), Some((3..5, "p".into())));
        // After a paragraph mark, stored indices count it twice.
        assert_eq!(one("a\nbc", "a\nbXc"), Some((4..4, "X".into())));
        assert_eq!(one("a\nb", "ab"), Some((1..3, String::new())));
        assert_eq!(one("aaa", "aa"), Some((2..3, String::new())));
        // A word typed over is one edit.
        assert_eq!(
            one("Hello world\nBye", "Hello there\nBye"),
            Some((6..11, "there".into()))
        );
        // Edits far apart stay apart, so what is between keeps its formatting.
        assert_eq!(
            changes_of("one two three", "1 two 3!"),
            vec![(0..3, "1".into()), (8..13, "3!".into())]
        );
        assert_eq!(
            changes_of("abcdefghij", "XabcdefghijY"),
            vec![(0..0, "X".into()), (10..10, "Y".into())]
        );
    }

    /// Paragraph marks other programs store (a lone LF or CR) are one typed `\n`.
    #[test]
    fn foreign_marks() {
        let (t, map) = typed_form_map("a\nb\rc\r\nd");
        assert_eq!(t, "a\nb\nc\nd");
        assert_eq!(map, vec![0, 1, 2, 3, 4, 5, 7, 8]);
        assert_eq!(
            text_changes(&t, &map, "a\nb\nc\ndX"),
            vec![(8..8, "X".into())]
        );
        assert_eq!(
            text_changes(&t, &map, "a\nbc\nd"),
            vec![(3..4, String::new())]
        );
    }

    #[test]
    fn storable_text() {
        assert_eq!(
            storable("caf\u{e9} \u{20ac}5"),
            ("caf\u{e9} \u{20ac}5".into(), 0)
        );
        assert_eq!(storable("a\u{3b1}b\u{1f600}c"), ("abc".into(), 2));
        assert_eq!(storable("a\r\nb\rc\u{7}"), ("a\nb\nc".into(), 1));
    }

    #[test]
    fn palette_choices() {
        let i = nearest_index([255, 0, 0]);
        let c = mm_image::Palette::studio().get(i);
        assert!(c[0] > 150 && c[1] < 100 && c[2] < 100, "{c:?}");
    }
}
