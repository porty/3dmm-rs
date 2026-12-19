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
    /// A triangle with an exclamation mark.
    WARNING,
    "warning",
    r#"<path d="M12 4L21 19.5H3Z" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linejoin="round"/><path d="M12 10V14.2" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/><circle cx="12" cy="16.9" r="1.1" fill="currentColor"/>"#
);
icon!(
    /// ■
    STOP,
    "stop",
    r#"<rect x="6" y="6" width="12" height="12" rx="1.5" fill="currentColor"/>"#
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
icon!(
    /// A window with a panel on its right: show or hide the inspector.
    SIDEBAR_RIGHT,
    "sidebar-right",
    r#"<rect x="3.5" y="5" width="17" height="14" rx="2" fill="none" stroke="currentColor" stroke-width="1.6"/><path d="M14.5 5V19" stroke="currentColor" stroke-width="1.6"/><path d="M16.5 8.5H18.5M16.5 11H18.5M16.5 13.5H18.5" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"/>"#
);
icon!(
    /// An arrow curving back to the left: undo.
    UNDO,
    "undo",
    r#"<path d="M9 7.5L4.5 12L9 16.5" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/><path d="M5 12H14.5C17.3 12 19.5 14.2 19.5 17V18" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"/>"#
);
icon!(
    /// An arrow curving on to the right: redo.
    REDO,
    "redo",
    r#"<path d="M15 7.5L19.5 12L15 16.5" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/><path d="M19 12H9.5C6.7 12 4.5 14.2 4.5 17V18" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"/>"#
);
icon!(
    /// A floppy disk: save.
    SAVE,
    "save",
    r#"<path d="M5 4.5H16L19.5 8V19.5H4.5V5Z" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linejoin="round"/><path d="M8 4.5V9H15V4.5" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linejoin="round"/><rect x="7.5" y="13" width="9" height="6.5" rx="0.5" fill="currentColor"/>"#
);
icon!(
    /// An open folder: open a file.
    OPEN,
    "open",
    r#"<path d="M3.5 18.5V6.5C3.5 5.9 3.9 5.5 4.5 5.5H9.5L11.5 7.5H18.5C19.1 7.5 19.5 7.9 19.5 8.5V10" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linejoin="round"/><path d="M3.5 18.5L6.5 11H21L18 18.5Z" fill="currentColor" stroke="currentColor" stroke-width="1.5" stroke-linejoin="round"/>"#
);
icon!(
    /// A question mark in a circle: help, the keyboard shortcuts.
    HELP,
    "help",
    r#"<circle cx="12" cy="12" r="8.5" fill="none" stroke="currentColor" stroke-width="1.7"/><path d="M9.5 9.5C9.5 8.1 10.6 7 12 7C13.4 7 14.5 8.1 14.5 9.4C14.5 11.4 12 11.5 12 13.6" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/><circle cx="12" cy="16.8" r="1.2" fill="currentColor"/>"#
);
icon!(
    /// A mouse pointer: the select tool.
    POINTER,
    "pointer",
    r#"<path d="M6 3.5L18 13.5L12.6 14.2L15.6 20L13.2 21L10.3 15.2L6 19Z" fill="currentColor" stroke="currentColor" stroke-width="1.2" stroke-linejoin="round"/>"#
);
icon!(
    /// A filled dot in a ring: record.
    RECORD,
    "record",
    r#"<circle cx="12" cy="12" r="8" fill="none" stroke="currentColor" stroke-width="1.6"/><circle cx="12" cy="12" r="4.5" fill="currentColor"/>"#
);
icon!(
    /// Three dots joined by a path: clicked points of a walk.
    POINTS,
    "points",
    r#"<path d="M5.5 17.5L11 8.5L18.5 14" fill="none" stroke="currentColor" stroke-width="1.6" stroke-dasharray="2 2"/><circle cx="5.5" cy="17.5" r="2.4" fill="currentColor"/><circle cx="11" cy="8.5" r="2.4" fill="currentColor"/><circle cx="18.5" cy="14" r="2.4" fill="currentColor"/>"#
);
icon!(
    /// A capital T: a text box.
    TEXT,
    "text",
    r#"<path d="M5 6.5V4.5H19V6.5M12 4.5V19.5M9 19.5H15" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"#
);
icon!(
    /// Lines of text with an arrow going up: scrolling credits.
    CREDITS,
    "credits",
    r#"<path d="M4 8H12M4 12H12M4 16H12M4 20H10" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/><path d="M18 20V5M14.5 8.5L18 5L21.5 8.5" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>"#
);
icon!(
    /// A plus sign: add.
    PLUS,
    "plus",
    r#"<path d="M12 5V19M5 12H19" stroke="currentColor" stroke-width="2" stroke-linecap="round"/>"#
);
icon!(
    /// A minus sign: remove, less, zoom out.
    MINUS,
    "minus",
    r#"<path d="M5 12H19" stroke="currentColor" stroke-width="2" stroke-linecap="round"/>"#
);
icon!(
    /// A waste bin: delete.
    TRASH,
    "trash",
    r#"<path d="M4.5 7H19.5M9.5 7V4.5H14.5V7" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"/><path d="M6.5 7L7.5 19.5H16.5L17.5 7" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linejoin="round"/><path d="M10 10.5V16.5M14 10.5V16.5" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/>"#
);
icon!(
    /// A magnifying glass: filter, search.
    SEARCH,
    "search",
    r#"<circle cx="10.5" cy="10.5" r="5.5" fill="none" stroke="currentColor" stroke-width="1.8"/><path d="M14.7 14.7L19.5 19.5" stroke="currentColor" stroke-width="2" stroke-linecap="round"/>"#
);
icon!(
    /// A small right chevron (a closed section).
    CHEVRON_RIGHT,
    "chevron-right",
    r#"<path d="M10 7L15 12L10 17" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"#
);
icon!(
    /// A folder.
    FOLDER,
    "folder",
    r#"<path d="M3.5 7C3.5 6.2 4.2 5.5 5 5.5H9.3L11.5 8H19C19.8 8 20.5 8.7 20.5 9.5V17C20.5 17.8 19.8 18.5 19 18.5H5C4.2 18.5 3.5 17.8 3.5 17Z" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linejoin="round"/>"#
);
icon!(
    /// A left arrow: back, to the folder around this one.
    BACK,
    "back",
    r#"<path d="M19 12H5.5M11 6L5 12L11 18" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"#
);
icon!(
    /// Two arrows apart: fit to the width.
    FIT,
    "fit",
    r#"<path d="M3.5 12H20.5M7 8.5L3.5 12L7 15.5M17 8.5L20.5 12L17 15.5" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>"#
);
icon!(
    /// Two people: actors.
    PEOPLE,
    "people",
    r#"<circle cx="9" cy="8" r="3.6" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"/><path d="M2.8 19.5V18C2.8 15.4 4.9 13.6 7.4 13.6H10.6C13.1 13.6 15.2 15.4 15.2 18V19.5M15.6 4.7C17.2 5.1 18.2 6.4 18.2 8C18.2 9.6 17.2 10.9 15.6 11.3M18 13.9C19.9 14.4 21.2 16 21.2 18V19.5" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"/>"#
);
icon!(
    /// A framed landscape: a set (a background).
    PICTURE,
    "picture",
    r#"<rect x="3.5" y="4.5" width="17" height="15" rx="1.5" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"/><circle cx="8.6" cy="9.4" r="1.7" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"/><path d="M4 17.5L9.5 13L12.5 15.5L16 11.5L20.3 15.5" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"/>"#
);
icon!(
    /// Two notes: sounds.
    MUSIC,
    "music",
    r#"<path d="M9 17.5V6.5L19.5 4.5V15.5M9 10L19.5 8" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"/><circle cx="6.4" cy="17.5" r="2.6" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"/><circle cx="16.9" cy="15.5" r="2.6" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"/>"#
);
icon!(
    /// A film camera: the camera views.
    CAMERA,
    "camera",
    r#"<rect x="3" y="6.5" width="12.5" height="11" rx="1.5" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"/><path d="M15.5 10.5L21 7.5V16.5L15.5 13.5" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"/>"#
);
icon!(
    /// Sheets on a pile: the scenes.
    LAYERS,
    "layers",
    r#"<path d="M12 3.5L21 8.2L12 13L3 8.2Z" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"/><path d="M3 12.3L12 17L21 12.3M3 16.2L12 21L21 16.2" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"/>"#
);
icon!(
    /// A flag on its pole: the frame to finish at.
    FLAG,
    "flag",
    r#"<path d="M5.5 21V4M5.5 4.5H18.5L15.5 9L18.5 13.5H5.5" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"/>"#
);
icon!(
    /// Scissors: trim.
    SCISSORS,
    "scissors",
    r#"<circle cx="6" cy="6.5" r="2.7" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"/><circle cx="6" cy="17.5" r="2.7" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"/><path d="M8.2 8.1L20 18.5M8.2 15.9L20 5.5" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"/>"#
);
icon!(
    /// A clapperboard: the movie.
    CLAPPER,
    "clapper",
    r#"<path d="M3.5 10.5H20.5V19C20.5 19.6 20.1 20 19.5 20H4.5C3.9 20 3.5 19.6 3.5 19Z" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"/><path d="M3.5 10.5L2.8 7L19.6 3.5L20.4 7L3.5 10.5M7.2 6.2L9.6 9.2M12 5.2L14.4 8.2M16.6 4.3L18.4 7.2" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"/>"#
);
icon!(
    /// Bars of different heights: a sound over time.
    SOUND_BARS,
    "sound-bars",
    r#"<path d="M3.5 10.5V13.5M7 7.5V16.5M10.5 4.5V19.5M14 8.5V15.5M17.5 6V18M21 10.5V13.5" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/>"#
);
icon!(
    /// A cross: close.
    CLOSE,
    "close",
    r#"<path d="M6.5 6.5L17.5 17.5M17.5 6.5L6.5 17.5" stroke="currentColor" stroke-width="1.9" stroke-linecap="round"/>"#
);
icon!(
    /// An arrow turning back to a line: back to where it began.
    BACK_TO,
    "back-to",
    r#"<path d="M4.5 5V19M9 12H20M13 8L9 12L13 16" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"/>"#
);
icon!(
    /// An arrow down to a line: paths stay on the ground.
    GROUND,
    "ground",
    r#"<path d="M3.5 19.5H20.5M12 4V14.5M8 10.8L12 14.8L16 10.8" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"/>"#
);
icon!(
    /// A frame with a plus: one more frame.
    FRAME_ADD,
    "frame-add",
    r#"<rect x="3.5" y="6" width="9.5" height="12" rx="1.5" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"/><path d="M18.5 9V15M15.5 12H21.5" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"/>"#
);
icon!(
    /// A turn round an upright line.
    SPIN,
    "spin",
    r#"<path d="M12 3V8.5M12 16.5V21" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"/><path d="M7.5 9.2C5 9.9 3.5 11 3.5 12.3C3.5 14.6 7.3 16.4 12 16.4C16.7 16.4 20.5 14.6 20.5 12.3C20.5 11 19 9.9 16.5 9.2M16.2 12.4L16 9L19.4 8.4" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"/>"#
);
icon!(
    /// Something upright tipping over forwards.
    TIP,
    "tip",
    r#"<path d="M3.5 20H20.5M6.5 20V6.5" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"/><path d="M6.5 20L16.5 11" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"/><path d="M9.5 4.5C13 4.8 16 6.2 17.8 8.4M18.3 4.9L18 8.7L14.2 8.6" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"/>"#
);
icon!(
    /// A turn in a circle, seen face on.
    ROLL,
    "roll",
    r#"<path d="M18.9 8A8 8 0 1 0 20 12M19.6 3.8L19.2 8.3L14.8 7.9" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"/><circle cx="12" cy="12" r="1.6" fill="currentColor"/>"#
);
icon!(
    /// A square and arrows out of its corners: size.
    SIZE,
    "size",
    r#"<rect x="4" y="11" width="9" height="9" rx="1.5" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"/><path d="M13.5 4H20V10.5M20 4L12.8 11.2" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"/>"#
);
icon!(
    /// Up and down arrows, and in from the sides: stretch.
    STRETCH,
    "stretch",
    r#"<path d="M12 3V21M8.8 6L12 2.8L15.2 6M8.8 18L12 21.2L15.2 18M2.5 12H7M5.2 10L7.2 12L5.2 14M21.5 12H17M18.8 10L16.8 12L18.8 14" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"/>"#
);
