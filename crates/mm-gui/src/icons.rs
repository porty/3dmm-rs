//! Icons for transport controls and toolbars, drawn by Rune from SVG in the element's
//! colour (so they don't depend on the UI font having ⏮, ⛶ or emoji glyphs). Use them with
//! [`crate::widgets::icon_button`].

use rune::Icon;

macro_rules! icon {
    ($(#[$doc:meta])* $name:ident, $id:literal, $body:literal) => {
        $(#[$doc])*
        pub static $name: Icon = Icon {
            name: concat!("mm-", $id),
            view: 24.0,
            body: $body,
        };
    };
}

icon!(
    /// ▶
    PLAY,
    "play",
    r#"<path d="M7 4.5L19.5 12L7 19.5Z" fill="currentColor" stroke="currentColor" stroke-width="1.5" stroke-linejoin="round"/>"#
);
icon!(
    /// ❚❚
    PAUSE,
    "pause",
    r#"<rect x="6" y="4.5" width="4.25" height="15" rx="1" fill="currentColor"/><rect x="13.75" y="4.5" width="4.25" height="15" rx="1" fill="currentColor"/>"#
);
icon!(
    /// To the start: a bar and a left triangle.
    START,
    "start",
    r#"<rect x="5" y="5" width="2.5" height="14" rx="1" fill="currentColor"/><path d="M19 5.5L9.5 12L19 18.5Z" fill="currentColor" stroke="currentColor" stroke-width="1.5" stroke-linejoin="round"/>"#
);
icon!(
    /// To the end: a right triangle and a bar.
    END,
    "end",
    r#"<rect x="16.5" y="5" width="2.5" height="14" rx="1" fill="currentColor"/><path d="M5 5.5L14.5 12L5 18.5Z" fill="currentColor" stroke="currentColor" stroke-width="1.5" stroke-linejoin="round"/>"#
);
icon!(
    /// One frame back: a small left triangle and a bar.
    FRAME_BACK,
    "frame-back",
    r#"<path d="M16.5 6.5L8.5 12L16.5 17.5Z" fill="currentColor" stroke="currentColor" stroke-width="1.5" stroke-linejoin="round"/><rect x="5" y="6" width="2" height="12" rx="1" fill="currentColor"/>"#
);
icon!(
    /// One frame on: a bar and a small right triangle.
    FRAME_ON,
    "frame-on",
    r#"<path d="M7.5 6.5L15.5 12L7.5 17.5Z" fill="currentColor" stroke="currentColor" stroke-width="1.5" stroke-linejoin="round"/><rect x="17" y="6" width="2" height="12" rx="1" fill="currentColor"/>"#
);
icon!(
    /// A speaker with sound waves.
    VOLUME,
    "volume",
    r#"<path d="M4 9.5H7.5L12 5.5V18.5L7.5 14.5H4Z" fill="currentColor" stroke="currentColor" stroke-width="1.5" stroke-linejoin="round"/><path d="M15.5 9C16.4 9.8 16.9 10.9 16.9 12C16.9 13.1 16.4 14.2 15.5 15M18 6.5C19.6 7.9 20.5 9.9 20.5 12C20.5 14.1 19.6 16.1 18 17.5" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/>"#
);
icon!(
    /// A speaker, crossed out.
    MUTED,
    "muted",
    r#"<path d="M4 9.5H7.5L12 5.5V18.5L7.5 14.5H4Z" fill="currentColor" stroke="currentColor" stroke-width="1.5" stroke-linejoin="round"/><path d="M15.5 9.5L20.5 14.5M20.5 9.5L15.5 14.5" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/>"#
);
icon!(
    /// Four corners pointing out: enter full screen.
    FULL_SCREEN,
    "full-screen",
    r#"<path d="M4.5 9V4.5H9M15 4.5H19.5V9M19.5 15V19.5H15M9 19.5H4.5V15" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"#
);
icon!(
    /// Four corners pointing in: leave full screen.
    EXIT_FULL_SCREEN,
    "exit-full-screen",
    r#"<path d="M9 4.5V9H4.5M19.5 9H15V4.5M15 19.5V15H19.5M4.5 15H9V19.5" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"#
);
icon!(
    /// A window with a panel on its left: show or hide the sidebar.
    SIDEBAR,
    "sidebar",
    r#"<rect x="3.5" y="5" width="17" height="14" rx="2" fill="none" stroke="currentColor" stroke-width="1.6"/><path d="M9.5 5V19" stroke="currentColor" stroke-width="1.6"/><path d="M5.5 8.5H7.5M5.5 11H7.5M5.5 13.5H7.5" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"/>"#
);
icon!(
    /// A small downward chevron (a menu opens).
    CHEVRON_DOWN,
    "chevron-down",
    r#"<path d="M7 10L12 15L17 10" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"#
);
icon!(
    /// A check mark (the chosen menu item).
    CHECK,
    "check",
    r#"<path d="M5.5 12.5L10 17L18.5 7.5" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"/>"#
);
icon!(
    /// Sliders: view options.
    OPTIONS,
    "options",
    r#"<path d="M4 7H20M4 17H20" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/><circle cx="9" cy="7" r="2.4" fill="currentColor"/><circle cx="15" cy="17" r="2.4" fill="currentColor"/>"#
);
