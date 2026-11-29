//! Colours and text styles shared by the apps, derived from Rune's tokens.

use rune::tok::{self, type_};
use rune::{Color, TextStyle};

/// The palette every mm-gui widget draws with.
#[derive(Clone, Copy, Debug)]
pub struct Theme {
    pub dark: bool,
    pub bg: Color,
    pub panel: Color,
    pub panel_border: Color,
    pub text: Color,
    pub text_dim: Color,
    pub accent: Color,
    pub on_accent: Color,
    pub hover: Color,
    pub press: Color,
    pub track: Color,
    pub knob: Color,
    /// Behind framebuffer views (letterbox).
    pub stage: Color,
    pub body: TextStyle,
    pub label: TextStyle,
    pub title: TextStyle,
    pub section: TextStyle,
    pub mono: TextStyle,
}

impl Theme {
    pub fn new(dark: bool) -> Self {
        let t = tok::theme(dark);
        Theme {
            dark,
            bg: t.bg,
            panel: t.card,
            panel_border: t.separator,
            text: t.text,
            text_dim: t.text_secondary,
            accent: tok::accent(0, dark),
            on_accent: Color::WHITE,
            hover: t.hover,
            press: t.press,
            track: t.control_off,
            knob: t.knob,
            stage: if dark {
                rune::oklch(0.12, 0.0, 0.0)
            } else {
                rune::oklch(0.25, 0.0, 0.0)
            },
            body: type_::BODY,
            label: type_::LABEL,
            title: type_::TITLE,
            section: type_::SECTION,
            mono: type_::MONO_CAPTION.mono(),
        }
    }
}
