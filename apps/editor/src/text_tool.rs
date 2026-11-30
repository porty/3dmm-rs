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

/// Stored text (paragraphs end in CR LF) as typed text (`\n`).
pub fn typed_form(stored: &str) -> String {
    stored.replace("\r\n", "\n")
}

/// The edit that turns `old` into `new` (both typed form): the stored-character range of
/// `old` to replace (a paragraph mark is two stored characters) and its new text, or
/// `None` if they are equal.
pub fn text_change(old: &str, new: &str) -> Option<(std::ops::Range<usize>, String)> {
    if old == new {
        return None;
    }
    let a: Vec<char> = old.chars().collect();
    let b: Vec<char> = new.chars().collect();
    let p = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let max_s = a.len().min(b.len()) - p;
    let s = a
        .iter()
        .rev()
        .zip(b.iter().rev())
        .take(max_s)
        .take_while(|(x, y)| x == y)
        .count();
    // Typed index → stored index: each `\n` before it is CR LF.
    let stored = |i: usize| i + a[..i].iter().filter(|&&c| c == '\n').count();
    let range = stored(p)..stored(a.len() - s);
    Some((range, b[p..b.len() - s].iter().collect()))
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

    /// A text box operation on the selected box at the cursor.
    fn selected_text_op(&mut self, f: impl FnOnce(usize) -> TextOp) {
        self.commit_text();
        let (Some(scene), Some(tbox)) = (self.cursor().scene, self.selected_text) else {
            self.status = "Select a text box first".into();
            return;
        };
        let frame = self.cursor().frame;
        let left = self.text_command(TextCommand::new(scene, frame, f(tbox)));
        if left.is_none() && self.text_file(tbox).is_none() {
            self.selected_text = None;
        }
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
        self.refresh_preview();
        let Some(b) = self.text_file(tbox) else {
            return;
        };
        let text = typed_form(&b.text.text);
        let mut edit = TextEdit::new(text.clone());
        edit.set_caret(text.len());
        self.text_edit = edit;
        self.text_committed = text;
        self.editing = Some(tbox);
        self.selected_text = Some(tbox);
        self.focus_text = true;
        self.status = "Type the text; Esc or a click outside ends typing".into();
    }

    /// Commit what was typed since the last commit (one "Typing" step).
    pub(crate) fn commit_text(&mut self) {
        let (Some(tbox), Some(scene)) = (self.editing, self.cursor().scene) else {
            return;
        };
        let Some((range, text)) = text_change(&self.text_committed, &self.text_edit.text) else {
            return;
        };
        let frame = self.cursor().frame;
        let typed = self.text_edit.text.clone();
        let op = TextOp::Text {
            tbox,
            range: Some(range),
            text,
        };
        if self
            .text_command(TextCommand::new(scene, frame, op))
            .is_some()
        {
            self.text_committed = typed;
        } else {
            // Not storable (outside Windows-1252): back to what the box holds.
            let keep = self.text_committed.clone();
            self.text_edit.replace_text(keep);
        }
    }

    /// Stop typing (committing it).
    pub(crate) fn end_text_edit(&mut self) {
        self.commit_text();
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
        } else if self.text_edit.text != self.text_committed && now - self.typed_at > TYPING_PAUSE_S
        {
            self.commit_text();
        }
    }

    /// The characters the style tools change: the selection while typing (stored
    /// characters), else the whole box.
    fn style_range(&self) -> Option<std::ops::Range<usize>> {
        self.editing?;
        let (a, b) = self.text_edit.range();
        if a == b {
            return None;
        }
        let t = &self.text_edit.text;
        let (a, b) = (char_index(t, a.min(b)), char_index(t, a.max(b)));
        let chars: Vec<char> = t.chars().collect();
        let stored = |i: usize| i + chars[..i].iter().filter(|&&c| c == '\n').count();
        Some(stored(a)..stored(b))
    }

    /// The character properties at the start of what the style tools change.
    fn style_here(&self) -> Option<CharProps> {
        let b = self.text_file(self.selected_text?)?;
        let at = self.style_range().map_or(0, |r| r.start);
        let rt = &b.text;
        rt.runs
            .iter()
            .find(|r| r.start <= at && at < r.end)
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
        self.commit_text();
        let range = self.style_range();
        self.selected_text_op(|tbox| TextOp::Format {
            tbox,
            range,
            change,
        });
    }

    pub(crate) fn toggle_style(&mut self, bit: u32) {
        let cur = self.style_here().map_or(0, |p| p.style);
        self.format_text(CharChange::Style(cur ^ bit));
    }

    pub(crate) fn step_size(&mut self, d: i32) {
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
        self.commit_text();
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
                    b.first_frame,
                    if b.end_frame == mm_movie::file::NFRM_INVALID {
                        "end".to_string()
                    } else {
                        (b.end_frame - 1).to_string()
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
                .child(el().w(8.0))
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
            .child(fg.wrap())
            .child(heading(theme, "Background"))
            .child(bg.wrap());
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

    #[test]
    fn changes() {
        assert_eq!(text_change("abc", "abc"), None);
        assert_eq!(text_change("", "Hi"), Some((0..0, "Hi".into())));
        assert_eq!(text_change("Hello", "Help"), Some((3..5, "p".into())));
        // After a paragraph mark, stored indices count it twice.
        assert_eq!(text_change("a\nbc", "a\nbXc"), Some((4..4, "X".into())));
        assert_eq!(text_change("a\nb", "ab"), Some((1..3, String::new())));
        assert_eq!(text_change("aaa", "aa"), Some((2..3, String::new())));
    }

    #[test]
    fn palette_choices() {
        let i = nearest_index([255, 0, 0]);
        let c = mm_image::Palette::studio().get(i);
        assert!(c[0] > 150 && c[1] < 100 && c[2] < 100, "{c:?}");
    }
}
