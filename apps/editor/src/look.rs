//! The editor's own look: dark surfaces with one mint accent, larger buttons than the shared
//! widgets', and the sizes of the window's parts, which are smaller in a small window
//! ([`Fit`]).

use mm_gui::rune::{Cursor, Icon, TextStyle, icon};
use mm_gui::{Color, El, Theme, row, text};

/// A colour from its sRGB form, `0xRRGGBB`.
pub fn rgb(v: u32) -> Color {
    let c = |shift: u32| {
        let c = (v >> shift & 0xff) as f32 / 255.0;
        match c {
            c if c <= 0.04045 => c / 12.92,
            c => ((c + 0.055) / 1.055).powf(2.4),
        }
    };
    Color {
        r: c(16),
        g: c(8),
        b: c(0),
        a: 1.0,
    }
}

/// The colours the shared widgets draw with.
pub fn theme() -> Theme {
    Theme {
        bg: rgb(0x101216),
        panel: rgb(0x1a1d23),
        panel_border: rgb(0x343942),
        text: rgb(0xf3f5f9),
        text_dim: rgb(0xb0b8c6),
        accent: rgb(0x68efd1),
        on_accent: rgb(0x092820),
        hover: rgb(0x363b46),
        press: rgb(0x424855),
        track: rgb(0x2a2e37),
        knob: rgb(0xf3f5f9),
        stage: rgb(0x0c0e12),
        ..Theme::new(true)
    }
}

/// A recording, and what is cut away.
pub fn red() -> Color {
    rgb(0xff8390)
}

/// The keyboard focus ring.
pub fn focus() -> Color {
    rgb(0xffcb6b)
}

/// The chosen library panel's button in the rail.
pub fn rail_on() -> Color {
    rgb(0x1f3d3b)
}

pub const H1: TextStyle = TextStyle::new(17.0, 700.0);
pub const H2: TextStyle = TextStyle::new(14.0, 650.0);
pub const SMALL_CAPS: TextStyle = TextStyle::new(10.5, 700.0).tracking(0.08);
pub const STRONG: TextStyle = TextStyle::new(13.0, 600.0);

/// The row of the transform tools, in a window that isn't small.
pub const TRANSFORM_BAR: f32 = 38.0;

/// How big the window's parts are, from the window's size.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fit {
    pub w: f32,
    pub h: f32,
}

impl Fit {
    /// No room for the library beside the stage: it opens over it.
    pub fn narrow(self) -> bool {
        self.w <= 1100.0
    }

    /// A small window either way: everything is closer together.
    pub fn small(self) -> bool {
        self.narrow() || self.h <= 740.0
    }

    fn pick(self, small: f32, usual: f32) -> f32 {
        if self.small() { small } else { usual }
    }

    pub fn header(self) -> f32 {
        self.pick(50.0, 56.0)
    }

    pub fn rail(self) -> f32 {
        self.pick(68.0, 78.0)
    }

    /// A button of the rail.
    pub fn rail_item(self) -> f32 {
        self.pick(56.0, 64.0)
    }

    /// The row over the stage, and the one under it.
    pub fn stage_head(self) -> f32 {
        self.pick(36.0, 44.0)
    }

    pub fn transport(self) -> f32 {
        self.pick(44.0, 52.0)
    }

    /// The timeline with its head.
    pub fn timeline(self) -> f32 {
        if self.h <= 740.0 {
            (self.h * 0.33).clamp(170.0, 220.0).round()
        } else {
            (self.h * 0.28).clamp(220.0, 350.0).round()
        }
    }

    /// The names left of the timeline's rows.
    pub fn names(self) -> f32 {
        self.pick(126.0, 165.0)
    }

    pub fn status(self) -> f32 {
        self.pick(22.0, 24.0)
    }

    /// The app's badge in the top bar.
    pub fn badge(self) -> f32 {
        self.pick(30.0, 36.0)
    }

    /// The main buttons' height.
    pub fn button(self) -> f32 {
        self.pick(34.0, 38.0)
    }
}

/// What a [`big_button`] looks like.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// The one thing to do next, in the accent colour.
    Main,
    Plain,
}

/// A button of the window's frame: `height` points high, with an icon.
pub fn big_button(
    theme: &Theme,
    key: &str,
    label: &str,
    pic: Option<&'static Icon>,
    kind: Kind,
    height: f32,
) -> El {
    let (fill, hover, ink) = match kind {
        Kind::Main => (
            theme.accent,
            theme.accent.mix(Color::WHITE, 0.3),
            theme.on_accent,
        ),
        Kind::Plain => (theme.track, theme.hover, theme.text),
    };
    let mut b = row()
        .key(key)
        .role("button")
        .label(label)
        .h(height)
        .px(14.0)
        .gap(8.0)
        .radius(8.0)
        .center()
        .fill(fill)
        .hover_fill(hover)
        .press_fill(if kind == Kind::Main {
            theme.accent.mix(Color::BLACK, 0.2)
        } else {
            theme.press
        })
        .cursor(Cursor::Pointer)
        .focusable(true)
        .keyboard_focus_only();
    if let Some(p) = pic {
        b = b.child(icon(p, 18.0).color(ink));
    }
    b.child(
        text(label.to_string())
            .font(STRONG)
            .color(ink)
            .max_lines(1)
            .truncate()
            .min_w(0.0),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The contrast of `a` on `b` (WCAG 2).
    fn contrast(a: Color, b: Color) -> f32 {
        let l = |c: Color| 0.2126 * c.r + 0.7152 * c.g + 0.0722 * c.b + 0.05;
        let (a, b) = (l(a), l(b));
        a.max(b) / a.min(b)
    }

    #[test]
    fn text_is_readable() {
        let t = theme();
        for (what, ink, on) in [
            ("text", t.text, t.panel),
            ("dim text", t.text_dim, t.panel),
            ("dim text on a button", t.text_dim, t.track),
            ("dim text, hovered", t.text_dim, t.hover),
            ("text on a pressed button", t.text, t.press),
            ("accent text", t.accent, t.panel),
            ("the rail's chosen button", t.accent, rail_on()),
            ("on the accent", t.on_accent, t.accent),
            ("a recording", red(), t.panel),
        ] {
            let c = contrast(ink, on);
            assert!(c >= 4.5, "{what}: {c}");
        }
    }

    #[test]
    fn the_parts_leave_the_stage_room() {
        for (w, h) in [
            (900.0, 600.0),
            (900.0, 1000.0),
            (1400.0, 860.0),
            (1440.0, 900.0),
            (1600.0, 620.0),
        ] {
            let f = Fit { w, h };
            let parts = f.header() + f.stage_head() + f.transport() + f.timeline() + f.status();
            let parts = parts + if f.small() { 0.0 } else { TRANSFORM_BAR };
            assert!(h - parts >= 230.0, "{w}×{h}: {}", h - parts);
        }
    }
}
