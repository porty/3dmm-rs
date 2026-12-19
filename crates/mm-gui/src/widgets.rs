//! Small widgets and layout helpers built from Rune primitives, styled by [`Theme`].
//!
//! Every handler takes plain `Fn(&mut S, ..)` closures over the app state, so app code doesn't
//! touch Rune's `Tx`.

use std::borrow::Cow;
use std::rc::Rc;

use rune::{Drag, El, GrowthSpec, Key, Phase, ScrollSpec, col, el, row, text};

use crate::theme::Theme;

/// Height of a list row in points.
pub const ROW_HEIGHT: f32 = 26.0;

/// A text label.
pub fn label(theme: &Theme, s: impl Into<String>) -> El {
    text(s.into()).font(theme.body).color(theme.text)
}

/// Secondary (dimmed) text.
pub fn caption(theme: &Theme, s: impl Into<String>) -> El {
    text(s.into()).font(theme.label).color(theme.text_dim)
}

/// A small upper-case section heading.
pub fn heading(theme: &Theme, s: impl Into<String>) -> El {
    text(s.into().to_uppercase())
        .font(theme.section)
        .color(theme.text_dim)
}

/// A push button. `key` must be unique among its siblings.
pub fn button<S: 'static>(
    theme: &Theme,
    key: &str,
    label: &str,
    on_press: impl Fn(&mut S) + 'static,
) -> El {
    styled_button(key, label, theme.track, theme.hover, theme.text, theme)
        .on_press(on_press)
        .focusable(true)
        .keyboard_focus_only()
}

/// A button drawn in the accent colour while `on` (play/pause, tool toggles).
pub fn toggle_button<S: 'static>(
    theme: &Theme,
    key: &str,
    label: &str,
    on: bool,
    on_press: impl Fn(&mut S) + 'static,
) -> El {
    let b = if on {
        styled_button(
            key,
            label,
            theme.accent,
            theme.accent,
            theme.on_accent,
            theme,
        )
    } else {
        styled_button(key, label, theme.track, theme.hover, theme.text, theme)
    };
    b.checked(on)
        .on_press(on_press)
        .focusable(true)
        .keyboard_focus_only()
}

/// A button whose handler gets Rune's `Tx` (for dialogs, clipboard, window actions).
pub fn button_tx(
    theme: &Theme,
    key: &str,
    label: &str,
    on_press: impl Fn(&mut rune::Tx) + 'static,
) -> El {
    styled_button(key, label, theme.track, theme.hover, theme.text, theme)
        .on_press_tx_any(on_press)
        .focusable(true)
        .keyboard_focus_only()
}

fn styled_button(
    key: &str,
    label: &str,
    fill: rune::Color,
    hover: rune::Color,
    ink: rune::Color,
    theme: &Theme,
) -> El {
    el().key(key)
        .role("button")
        .label(label)
        .h(28.0)
        .px(12.0)
        .radius(6.0)
        .center()
        .fill(fill)
        .hover_fill(hover)
        .press_fill(theme.press)
        .cursor(rune::Cursor::Pointer)
        .child(text(label.to_string()).font(theme.label).color(ink))
}

/// A [`button`] as wide as its parent whose label is cut short ("…") rather than run out of
/// it: for a label with a name in it. The whole label is its accessible name and tooltip.
pub fn wide_button<S: 'static>(
    theme: &Theme,
    key: &str,
    label: &str,
    on_press: impl Fn(&mut S) + 'static,
) -> El {
    row()
        .key(key)
        .role("button")
        .label(label)
        .help(label)
        .w_full()
        .h(28.0)
        .px(12.0)
        .radius(6.0)
        .center()
        .fill(theme.track)
        .hover_fill(theme.hover)
        .press_fill(theme.press)
        .cursor(rune::Cursor::Pointer)
        .child(
            text(label.to_string())
                .font(theme.label)
                .color(theme.text)
                .truncate(),
        )
        .on_press(on_press)
        .focusable(true)
        .keyboard_focus_only()
}

/// The width of a [`slider`]'s knob: its centre goes from half of it after the slider's left
/// edge to half of it before the right one.
pub const SLIDER_KNOB: f32 = 14.0;

/// A horizontal slider over `min..=max`, `width` points wide. `on_change` gets the new value
/// on press and while dragging.
pub fn slider<S: 'static>(
    theme: &Theme,
    key: &str,
    value: f32,
    min: f32,
    max: f32,
    width: f32,
    on_change: impl Fn(&mut S, f32) + 'static,
) -> El {
    let (h, knob, bar) = (20.0, SLIDER_KNOB, 4.0);
    let travel = width - knob;
    let span = if max > min { max - min } else { 1.0 };
    let u = ((value - min) / span).clamp(0.0, 1.0);
    let to_value = move |x: f32| min + ((x - knob / 2.0) / travel).clamp(0.0, 1.0) * span;
    el().key(key)
        .role("slider")
        .size(width, h)
        .cursor(rune::Cursor::Pointer)
        .on_drag(move |s: &mut S, d: &mut Drag, tx| match d.phase {
            Phase::Down | Phase::Move => {
                on_change(s, to_value(d.x));
                tx.instant();
            }
            Phase::Up => {}
        })
        .child(
            el().size(width, bar)
                .absolute(0.0, (h - bar) / 2.0)
                .radius(bar / 2.0)
                .fill(theme.track),
        )
        .child(
            el().size(knob / 2.0 + u * travel, bar)
                .absolute(0.0, (h - bar) / 2.0)
                .radius(bar / 2.0)
                .fill(theme.accent),
        )
        .child(
            el().key(format!("{key}-knob").as_str())
                .size(knob, knob)
                .absolute(u * travel, (h - knob) / 2.0)
                .radius(knob / 2.0)
                .fill(theme.knob),
        )
}

/// [`slider`] for the keyboard and assistive technology: `name` is its accessible name,
/// `value_text` how its value reads ("1:02.5", "80 %"). It takes keyboard focus (Tab, not a
/// click): Left/Down and Right/Up move it by `step` (Page Up and Down by ten), Home and End
/// to its ends; assistive technology's increment, decrement and set-value do the same.
/// Every change goes through `on_change`, clamped to `min..=max`. Its tooltip is under it.
#[allow(clippy::too_many_arguments)]
pub fn slider_with<S: 'static>(
    theme: &Theme,
    key: &str,
    name: &str,
    value_text: String,
    (value, min, max, step): (f32, f32, f32, f32),
    width: f32,
    on_change: impl Fn(&mut S, f32) + 'static,
) -> El {
    let set = Rc::new(move |s: &mut S, v: f32| on_change(s, v.clamp(min, max)));
    let (drag, step_by, limit, set_value) = (set.clone(), set.clone(), set.clone(), set);
    slider(theme, key, value, min, max, width, move |s: &mut S, v| {
        drag(s, v)
    })
    .label(name)
    .help(name)
    .help_side(rune::Side::Bottom)
    .a11y_value(value_text)
    .range_value(f64::from(value), f64::from(min), f64::from(max))
    .range_step(f64::from(step))
    .focusable(true)
    .keyboard_focus_only()
    .on_step(move |s: &mut S, n, _tx| step_by(s, value + n as f32 * step))
    .on_step_limit(move |s: &mut S, end, _tx| limit(s, if end { max } else { min }))
    // Assistive technology may send anything: NaN or an infinity is ignored.
    .on_set_value(move |s: &mut S, v, _tx| {
        if v.is_finite() {
            set_value(s, v as f32);
        }
    })
}

/// A square button showing `icon` (tinted like text; in the accent colour while `on`), with
/// `label` as its accessible name and tooltip, and `keys` (if any) as the tooltip's keycaps.
/// A click doesn't give it keyboard focus (so Space after a click isn't another press of it);
/// Tab does.
pub fn icon_button<S: 'static>(
    theme: &Theme,
    key: &str,
    icon: &'static rune::Icon,
    label: &str,
    keys: &[&str],
    on: bool,
    on_press: impl Fn(&mut S) + 'static,
) -> El {
    let (fill, hover, ink) = if on {
        (theme.accent, theme.accent, theme.on_accent)
    } else {
        (rune::Color::TRANSPARENT, theme.hover, theme.text)
    };
    el().key(key)
        .role("button")
        .label(label)
        .help(label)
        .help_keys(keys.iter().copied())
        .size(34.0, 32.0)
        .radius(6.0)
        .center()
        .fill(fill)
        .hover_fill(hover)
        .press_fill(theme.press)
        .cursor(rune::Cursor::Pointer)
        .on_press(on_press)
        .focusable(true)
        .keyboard_focus_only()
        .child(rune::icon(icon, 20.0).color(ink))
}

/// A small [`icon_button`] for use inside a list row or beside a line of text, its icon in
/// `ink`. A press of it is not also a press of the row it is in. Tab stops at it: in a list
/// of many rows take it out (`tab_index(-1)`) and give the list a key for it
/// ([`RowAct::Enter`]).
pub fn small_icon_button<S: 'static>(
    key: &str,
    icon: &'static rune::Icon,
    label: &str,
    ink: rune::Color,
    on_press: impl Fn(&mut S) + 'static,
) -> El {
    el().key(key)
        .role("button")
        .label(label)
        .help(label)
        .size(22.0, 22.0)
        .min_w(22.0)
        .radius(5.0)
        .center()
        .fill(rune::Color::TRANSPARENT)
        .hover_fill(ink.alpha(0.18))
        .press_fill(ink.alpha(0.3))
        .cursor(rune::Cursor::Pointer)
        .on_press(on_press)
        .focusable(true)
        .keyboard_focus_only()
        // Enter as well as Space, which a Rune button leaves to the window.
        .press_on_return()
        .child(rune::icon(icon, 14.0).color(ink))
}

/// A warning above the content, which stays until it is dismissed: `text`, and `lines` with
/// the details, if any, which a button shows (`open`) and hides. It takes no keyboard focus,
/// and is announced politely.
pub fn warning_row<S: 'static>(
    theme: &Theme,
    key: &str,
    text: &str,
    lines: &[String],
    open: bool,
    toggle: impl Fn(&mut S) + 'static,
    dismiss: impl Fn(&mut S) + 'static,
) -> El {
    let mut head = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(rune::icon(&crate::icons::WARNING, 18.0).color(theme.accent))
        .child(
            label(theme, text)
                .key(format!("{key}-text").as_str())
                .wrap()
                .max_lines(10)
                .grow(1.0)
                .min_w(0.0),
        );
    if !lines.is_empty() {
        let name = if open { "Hide list" } else { "Show all" };
        head = head.child(
            el().key(format!("{key}-more").as_str())
                .role("button")
                .label(name)
                .expanded(open)
                .h(26.0)
                .px(9.0)
                .radius(6.0)
                .center()
                .fill(theme.panel)
                .border(1.0, theme.panel_border)
                .hover_fill(theme.hover)
                .press_fill(theme.press)
                .on_press(toggle)
                .focusable(true)
                .keyboard_focus_only()
                .press_on_return()
                .child(label(theme, name)),
        );
    }
    head = head.child(small_icon_button(
        &format!("{key}-close"),
        &crate::icons::CLOSE,
        "Dismiss this warning",
        theme.text,
        dismiss,
    ));
    let mut c = col()
        .key(key)
        .role("status")
        .w_full()
        .px(12.0)
        .py(6.0)
        .gap(6.0)
        .fill(theme.track)
        .child(head);
    if open && !lines.is_empty() {
        c = c.child(
            col()
                .key(format!("{key}-list").as_str())
                .role("list")
                .label("Details")
                // (By the keyboard, to scroll it.)
                .focusable(true)
                .keyboard_focus_only()
                .w_full()
                .max_h(132.0)
                .px(26.0)
                .gap(2.0)
                .scroll(ScrollSpec::default())
                .children(lines.iter().map(|l| {
                    row()
                        .role("listitem")
                        .w_full()
                        .child(caption(theme, l.clone()).truncate().min_w(0.0))
                })),
        );
    }
    c
}

/// A button that opens a menu: `label` and a chevron. `open` marks it expanded (for assistive
/// technology) and highlights it. `key` is what [`menu`] anchors to.
pub fn menu_button<S: 'static>(
    theme: &Theme,
    key: &str,
    label: &str,
    tooltip: &str,
    open: bool,
    on_press: impl Fn(&mut S) + 'static,
) -> El {
    el().key(key)
        .role("button")
        .label(tooltip)
        .help(tooltip)
        .has_popup(rune::HasPopup::Menu)
        .expanded(open)
        .h(32.0)
        .pl(10.0)
        .pr(6.0)
        .gap(2.0)
        .radius(6.0)
        .center()
        .fill(if open { theme.hover } else { theme.track })
        .hover_fill(theme.hover)
        .press_fill(theme.press)
        .cursor(rune::Cursor::Pointer)
        .on_press(on_press)
        .focusable(true)
        .keyboard_focus_only()
        .child(text(label.to_string()).font(theme.label).color(theme.text))
        .child(rune::icon(&crate::icons::CHEVRON_DOWN, 16.0).color(theme.text_dim))
}

/// A pop-up menu next to the element keyed `anchor` (on `side` of it, flipped when there is
/// no room, its `align` edge lined up with the anchor's), holding `items` ([`menu_item`],
/// [`menu_heading`]). Add it as the last child of
/// the window's root element. A click outside or Escape calls `dismiss`; Up and Down move
/// between items. Keyed `key`, so a stage overlay can leave its place uncovered
/// ([`crate::ViewOptions::covers`]). `width` in points.
#[allow(clippy::too_many_arguments)]
pub fn menu<S: 'static>(
    theme: &Theme,
    key: &str,
    anchor: &str,
    (side, align): (rune::Side, rune::Align),
    width: f32,
    items: Vec<El>,
    dismiss: impl Fn(&mut S) + 'static,
) -> El {
    let mut m = col()
        .key(key)
        .role("menu")
        .w(width)
        .padding(4.0)
        .gap(1.0)
        .radius(8.0)
        .fill(theme.panel)
        .border(1.0, theme.panel_border)
        .shadow(4.0, 16.0, rune::Color::BLACK.alpha(0.35))
        .focus_group()
        .modal(true, dismiss)
        .anchored(anchor, side, align, 6.0);
    for i in items {
        m = m.child(i);
    }
    m
}

/// A menu item: a check mark while `checked` is `Some(true)` (room for one with
/// `Some(false)`; `None` for a plain command), `label`, and `hint` (a key) at the end.
pub fn menu_item<S: 'static>(
    theme: &Theme,
    key: &str,
    label: &str,
    hint: &str,
    checked: Option<bool>,
    on_press: impl Fn(&mut S, &mut rune::Tx) + 'static,
) -> El {
    let role = match checked {
        Some(_) => "menuitemcheckbox",
        None => "menuitem",
    };
    menu_item_as(theme, key, role, label, hint, checked, on_press)
}

/// A [`menu_item`] that is one of a set of choices, only one of which is on (a speed, a
/// resolution): checked while `on`, read as a radio item.
pub fn menu_choice<S: 'static>(
    theme: &Theme,
    key: &str,
    label: &str,
    hint: &str,
    on: bool,
    on_press: impl Fn(&mut S, &mut rune::Tx) + 'static,
) -> El {
    menu_item_as(theme, key, "menuitemradio", label, hint, Some(on), on_press)
}

fn menu_item_as<S: 'static>(
    theme: &Theme,
    key: &str,
    role: &'static str,
    label: &str,
    hint: &str,
    checked: Option<bool>,
    on_press: impl Fn(&mut S, &mut rune::Tx) + 'static,
) -> El {
    let mark = match checked {
        Some(true) => rune::icon(&crate::icons::CHECK, 16.0).color(theme.accent),
        _ => el().size(16.0, 16.0),
    };
    let mut item = row()
        .key(key)
        .role(role)
        .label(label)
        .w_full()
        .h(30.0)
        .px(8.0)
        .gap(8.0)
        .radius(5.0)
        .center_y()
        .hover_fill(theme.hover)
        .press_fill(theme.press)
        .cursor(rune::Cursor::Pointer)
        .on_press_tx(on_press)
        .focusable(true)
        .focus_fill(theme.hover);
    if let Some(c) = checked {
        item = item.checked(c);
    }
    item = item.child(mark).child(
        text(label.to_string())
            .font(theme.body)
            .color(theme.text)
            .max_lines(1)
            .truncate()
            .grow(1.0)
            .min_w(0.0),
    );
    if !hint.is_empty() {
        item = item.shortcut_hint(hint.to_string()).child(
            text(hint.to_string())
                .font(theme.label)
                .color(theme.text_dim),
        );
    }
    item
}

/// A small heading between groups of [`menu_item`]s.
pub fn menu_heading(theme: &Theme, s: &str) -> El {
    row()
        .w_full()
        .h(24.0)
        .px(8.0)
        .center_y()
        .child(heading(theme, s))
}

/// A scrolling, virtualized list of `count` text rows with single selection. Only the rows in
/// view are built, so it handles thousands of items. Up/Down move the selection while the list
/// has keyboard focus (click it, or Tab to it).
pub fn list<S: 'static>(
    theme: &Theme,
    key: &'static str,
    count: usize,
    selected: Option<usize>,
    row_label: impl Fn(&S, usize) -> String + 'static,
    on_select: impl Fn(&mut S, usize) + 'static,
) -> El {
    list_with(theme, key, count, selected, false, row_label, on_select)
}

/// [`list`]; with `click_lets_go`, a click on a row doesn't leave the list holding the
/// keyboard: the app's own keys (arrows, Space) work after it, rather than Up and Down
/// picking the next row (a list whose rows are slow to open, as movies are). The list still
/// takes the keyboard when Tab reaches it.
#[allow(clippy::too_many_arguments)]
pub fn list_with<S: 'static>(
    theme: &Theme,
    key: &'static str,
    count: usize,
    selected: Option<usize>,
    click_lets_go: bool,
    row_label: impl Fn(&S, usize) -> String + 'static,
    on_select: impl Fn(&mut S, usize) + 'static,
) -> El {
    list_rows(
        theme,
        key,
        count,
        selected,
        click_lets_go,
        move |s: &S, i, _| ListRow {
            label: row_label(s, i),
            ..ListRow::default()
        },
        move |s: &mut S, i, act| {
            if matches!(act, RowAct::Enter { .. } | RowAct::Double) {
                return false;
            }
            on_select(s, i);
            true
        },
    )
}

/// What was done to a row of [`list_rows`]. `repeat`: by a key held down.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowAct {
    /// Clicked (it may be the selected one already).
    Press,
    /// Clicked a second time at once (after a [`RowAct::Press`] for each click).
    Double,
    /// Reached with Up, Down, Home or End from another row.
    Step { repeat: bool },
    /// Enter on the selected row.
    Enter { repeat: bool },
}

/// A row of [`list_rows`]: its text, with an element before it (a button) and one after it
/// at the row's right edge. A long text is cut short ("…"); the other two keep their size.
#[derive(Default)]
pub struct ListRow {
    pub label: String,
    /// A second, smaller line under the label ([`list_rows_high`] with room for it).
    pub below: Option<String>,
    /// The row's accessible name, if not `label`.
    pub name: Option<String>,
    pub leading: Option<El>,
    pub trailing: Option<El>,
}

/// [`list_with`] whose rows have more than a text: `row` makes row `i` ([`ListRow`]), told
/// whether it is the selected one (drawn in the accent colour). Only rows in view are made.
/// `on_row` is told what was done to a row ([`RowAct`]) and whether it took it (an Enter it
/// didn't is the app's).
#[allow(clippy::too_many_arguments)]
pub fn list_rows<S: 'static>(
    theme: &Theme,
    key: &'static str,
    count: usize,
    selected: Option<usize>,
    click_lets_go: bool,
    make_row: impl Fn(&S, usize, bool) -> ListRow + 'static,
    on_row: impl Fn(&mut S, usize, RowAct) -> bool + 'static,
) -> El {
    list_rows_high(
        theme,
        key,
        count,
        selected,
        click_lets_go,
        ROW_HEIGHT,
        make_row,
        on_row,
    )
}

/// [`list_rows`] with rows `row_height` points high (taller ones for fingers).
#[allow(clippy::too_many_arguments)]
pub fn list_rows_high<S: 'static>(
    theme: &Theme,
    key: &'static str,
    count: usize,
    selected: Option<usize>,
    click_lets_go: bool,
    row_height: f32,
    make_row: impl Fn(&S, usize, bool) -> ListRow + 'static,
    on_row: impl Fn(&mut S, usize, RowAct) -> bool + 'static,
) -> El {
    let theme = *theme;
    let on_row = Rc::new(on_row);
    let press_row = on_row.clone();
    let rows = col()
        .key(key)
        .w_full()
        .growth(GrowthSpec::default())
        .virtual_rows(
            count,
            row_height,
            move |_: &S, i| Cow::Owned(row_key(key, i)),
            move |s: &S, i| {
                let picked = selected == Some(i);
                let (on_row, double) = (press_row.clone(), press_row.clone());
                let ListRow {
                    label,
                    below,
                    name,
                    leading,
                    trailing,
                } = make_row(s, i, picked);
                let whole = label.clone();
                let mut line = text(label)
                    .font(theme.body)
                    .color(if picked { theme.on_accent } else { theme.text })
                    .max_lines(1);
                let mut r = el();
                if leading.is_some() || trailing.is_some() || below.is_some() {
                    line = line.truncate().help_when_truncated(whole);
                    line = match below {
                        None => line.grow(1.0).min_w(0.0),
                        Some(b) => col().w(0.0).grow(1.0).min_w(0.0).child(line).child(
                            text(b)
                                .font(theme.label)
                                .color(if picked {
                                    theme.on_accent.alpha(0.88)
                                } else {
                                    theme.text_dim
                                })
                                .max_lines(1)
                                .truncate(),
                        ),
                    };
                    r = row().gap(6.0);
                }
                if let Some(n) = name {
                    r = r.label(n);
                }
                let (pl, pr) = (if leading.is_some() { 4.0 } else { 10.0 }, 10.0);
                r = r
                    .w_full()
                    .h(row_height)
                    .pl(pl)
                    .pr(pr)
                    .radius(5.0)
                    .center_y()
                    .role("option")
                    .checked(picked)
                    .fill(if picked {
                        theme.accent
                    } else {
                        rune::Color::TRANSPARENT
                    })
                    .hover_fill(if picked { theme.accent } else { theme.hover })
                    .on_press_tx(move |s: &mut S, tx| {
                        on_row(s, i, RowAct::Press);
                        if click_lets_go {
                            tx.blur();
                        }
                    })
                    .on_double_press(move |s: &mut S| {
                        double(s, i, RowAct::Double);
                    });
                if let Some(l) = leading {
                    r = r.child(l);
                }
                r = r.child(line);
                match trailing {
                    Some(t) => r.child(t),
                    None => r,
                }
            },
        );
    let box_key = format!("{key}-scroll");
    let rows_box = col()
        .key(box_key.as_str())
        .role("listbox")
        .scroll(ScrollSpec::default())
        .grow(1.0)
        .w_full()
        .focusable(true);
    let rows_box = if click_lets_go {
        rows_box.keyboard_focus_only()
    } else {
        rows_box
    };
    rows_box
        .on_key(move |s: &mut S, e, tx| {
            let repeat = tx.key_repeat();
            if let (Key::Enter, Some(i)) = (&e.key, selected) {
                // A focused control inside a row has its own Enter.
                return tx.focused() == Some(box_key.as_str())
                    && on_row(s, i, RowAct::Enter { repeat });
            }
            let next = match (&e.key, selected) {
                (Key::Down, Some(i)) if i + 1 < count => i + 1,
                (Key::Down, None) if count > 0 => 0,
                (Key::Up, Some(i)) if i > 0 => i - 1,
                (Key::Home, _) if count > 0 => 0,
                (Key::End, _) if count > 0 => count - 1,
                _ => return false,
            };
            // Home on the first row (End on the last) goes nowhere.
            if selected != Some(next) {
                on_row(s, next, RowAct::Step { repeat });
            }
            tx.scroll_into_view(row_key(key, next));
            // The list itself, in a panel that scrolls and shows only a part of it.
            tx.scroll_into_view(box_key.clone());
            true
        })
        .child(rows)
}

/// The element key of row `i` of the list `list` (to scroll to it); the list's scrolling box
/// is `{list}-scroll`.
pub fn row_key(list: &str, i: usize) -> String {
    format!("{list}-row-{i}")
}

/// The standard window layout: a fixed-width sidebar on the left, `main` filling the rest.
///
/// The main column has a zero basis and no minimum width, so it is exactly the space left
/// over: content sized from the column (such as an image rendered at the column's size)
/// cannot push it wider and make it grow frame after frame.
pub fn sidebar_layout(theme: &Theme, sidebar_width: f32, sidebar: El, main: El) -> El {
    row()
        .w_full()
        .h_full()
        .fill(theme.bg)
        .child(
            col()
                .key("sidebar")
                .w(sidebar_width)
                .h_full()
                .padding(10.0)
                .gap(8.0)
                .fill(theme.panel)
                .border(1.0, theme.panel_border)
                .child(sidebar),
        )
        .child(
            col()
                .key("main")
                .w(0.0)
                .min_w(0.0)
                .grow(1.0)
                .h_full()
                .child(main),
        )
}

/// A thin handle on the edge of a side panel that is `width` points wide: dragging it
/// hands `on_width` the width the drag asks for (the app clamps and keeps it), and a
/// double-click calls `on_reset`. `grows_right`: the panel is on the left, so dragging right
/// widens it. `label` is its tooltip and accessible name. Tab reaches it; then Left and Right
/// change the width by 16 points.
pub fn resize_grip<S: 'static>(
    theme: &Theme,
    key: &str,
    label: &str,
    width: f32,
    grows_right: bool,
    on_width: impl Fn(&mut S, f32) + 'static,
    on_reset: impl Fn(&mut S) + 'static,
) -> El {
    let sign = if grows_right { 1.0 } else { -1.0 };
    let on_width = Rc::new(on_width);
    let (drag, step) = (on_width.clone(), on_width);
    el().key(key)
        .role("separator")
        .label(label)
        .help(label)
        .w(6.0)
        .h_full()
        .hit()
        .fill(rune::Color::TRANSPARENT)
        .hover_fill(theme.accent.alpha(0.5))
        .press_fill(theme.accent)
        .focus_fill(theme.accent.alpha(0.5))
        .cursor(rune::Cursor::ResizeEw)
        .on_drag(move |s: &mut S, d: &mut Drag, tx| match d.phase {
            Phase::Down => d.data = width,
            Phase::Move => {
                drag(s, d.data + sign * d.dx);
                tx.instant();
            }
            Phase::Up => {}
        })
        .on_double_press(on_reset)
        .focusable(true)
        .keyboard_focus_only()
        .on_step(move |s: &mut S, n, _tx| step(s, width + sign * 16.0 * n as f32))
}

/// One choice of a [`segmented`] control.
#[derive(Clone, Debug, Default)]
pub struct Segment {
    /// The element's key (scripts tap it).
    pub key: String,
    pub icon: Option<&'static rune::Icon>,
    pub label: String,
    /// Its tooltip, and the keys shown in it.
    pub tip: String,
    pub keys: Vec<String>,
    /// Show only the icon (where there is little room).
    pub icon_only: bool,
}

/// A row of mutually exclusive choices drawn as one control (a segmented control): the one
/// at `selected` is drawn in the accent colour. `on_pick` gets the index of the item
/// pressed.
pub fn segmented<S: 'static>(
    theme: &Theme,
    key: &str,
    items: &[Segment],
    selected: Option<usize>,
    on_pick: impl Fn(&mut S, usize) + 'static,
) -> El {
    let on_pick = Rc::new(on_pick);
    let mut r = row()
        .key(key)
        .role("radiogroup")
        .h(32.0)
        .padding(2.0)
        .gap(2.0)
        .radius(8.0)
        .fill(theme.track)
        .center_y();
    for (i, seg) in items.iter().enumerate() {
        let Segment {
            key: k,
            icon,
            label,
            tip,
            keys,
            icon_only,
        } = seg;
        let on = selected == Some(i);
        let ink = if on { theme.on_accent } else { theme.text };
        let pick = on_pick.clone();
        let mut b = row()
            .key(k.as_str())
            .role("radio")
            .label(label.as_str())
            .help(tip.as_str())
            .help_keys(keys.iter().map(String::as_str))
            .checked(on)
            .h(28.0)
            .px(10.0)
            .gap(6.0)
            .radius(6.0)
            .center_y()
            .fill(if on {
                theme.accent
            } else {
                rune::Color::TRANSPARENT
            })
            .hover_fill(if on { theme.accent } else { theme.hover })
            .press_fill(theme.press)
            .cursor(rune::Cursor::Pointer)
            .on_press(move |s: &mut S| pick(s, i))
            .focusable(true)
            .keyboard_focus_only();
        if let Some(icon) = icon {
            b = b.child(rune::icon(icon, 16.0).color(ink));
        }
        if !label.is_empty() && !icon_only {
            b = b.child(text(label.clone()).font(theme.label).color(ink));
        }
        r = r.child(b);
    }
    r
}

/// A row of tabs: `(key, label)` each, the one at `selected` underlined in the accent colour.
/// `on_pick` gets the index of the tab pressed.
pub fn tabs<S: 'static>(
    theme: &Theme,
    key: &str,
    items: &[(&str, &str)],
    selected: usize,
    on_pick: impl Fn(&mut S, usize) + 'static,
) -> El {
    let on_pick = Rc::new(on_pick);
    let mut r = row()
        .key(key)
        .role("tablist")
        .w_full()
        .h(32.0)
        .gap(2.0)
        .border_sides([0.0, 0.0, 1.0, 0.0], theme.panel_border);
    for (i, (k, label)) in items.iter().enumerate() {
        let on = selected == i;
        let pick = on_pick.clone();
        r = r.child(
            col()
                .key(*k)
                .role("tab")
                .label(*label)
                .checked(on)
                .h_full()
                .px(3.0) // the least; `grow` shares out the rest
                .grow(1.0)
                .center()
                .hover_fill(theme.hover)
                .cursor(rune::Cursor::Pointer)
                .on_press(move |s: &mut S| pick(s, i))
                .focusable(true)
                .keyboard_focus_only()
                .child(
                    text(label.to_string())
                        .font(theme.label)
                        .color(if on { theme.text } else { theme.text_dim })
                        .max_lines(1),
                )
                .child(
                    el().pin(None, None, Some(0.0), Some(0.0))
                        .h(2.0)
                        .fill(if on {
                            theme.accent
                        } else {
                            rune::Color::TRANSPARENT
                        }),
                ),
        );
    }
    r
}

/// A horizontal bar of controls with standard spacing.
pub fn toolbar(theme: &Theme, children: impl IntoIterator<Item = El>) -> El {
    let mut bar = row()
        .key("toolbar")
        .w_full()
        .h(44.0)
        .px(10.0)
        .gap(8.0)
        .center_y()
        .fill(theme.panel);
    for c in children {
        bar = bar.child(c);
    }
    bar
}

/// A flexible gap that pushes following toolbar items to the far end.
pub fn spacer() -> El {
    el().grow(1.0)
}

/// A selectable picture tile: `image` drawn `w × h` points large (a placeholder box without
/// one) over a one-line caption, outlined in the accent colour while `selected`. `key` must
/// be unique in the window (scripts tap it).
pub fn tile<S: 'static>(
    theme: &Theme,
    key: &str,
    image: Option<&crate::Image>,
    caption: &str,
    selected: bool,
    (w, h): (f32, f32),
    on_press: impl Fn(&mut S) + 'static,
) -> El {
    let picture = match image {
        Some(i) if i.size().0 > 0 => i.element(w, h),
        _ => el().size(w, h).fill(theme.track),
    };
    let ring = if selected {
        theme.accent
    } else {
        rune::Color::TRANSPARENT
    };
    col()
        .key(key)
        .role("button")
        .label(caption)
        .checked(selected)
        .w(w + 8.0)
        .padding(4.0)
        .gap(3.0)
        .radius(6.0)
        .border(2.0, ring)
        .fill(if selected {
            theme.hover
        } else {
            rune::Color::TRANSPARENT
        })
        .hover_fill(theme.hover)
        .cursor(rune::Cursor::Pointer)
        .on_press(on_press)
        .focusable(true)
        .child(picture)
        .child(
            text(caption.to_string())
                .font(theme.label)
                .color(if selected { theme.text } else { theme.text_dim })
                .max_lines(1),
        )
}
