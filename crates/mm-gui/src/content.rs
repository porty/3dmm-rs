//! The first-run content picker of the desktop apps: "Locate your 3D Movie Maker CD, ISO
//! or installed folder". It offers what was found on the computer (a CD in a drive, an
//! installed copy), a folder dialog, an ISO file dialog and a typed path (for desktops
//! without a file dialog, such as Linux without the XDG desktop portal). What to do with
//! the chosen path (open it, remember it) is the app's: `on_pick`.

use std::path::PathBuf;

use rune::{El, FileDialogOptions, TextEdit, col, el, row, text, text_input};

use crate::Theme;
use crate::widgets::{button, button_tx, caption, label};

/// The picker's state, kept in the app.
#[derive(Default)]
pub struct ContentPicker {
    /// The typed path.
    pub path: TextEdit,
    /// Why the last choice didn't work (shown under the buttons).
    pub error: String,
    /// Places found on this computer that hold the content, offered as buttons.
    pub found: Vec<PathBuf>,
}

impl ContentPicker {
    /// A picker offering `found`, with `error` shown (why the content wasn't opened).
    pub fn new(found: Vec<PathBuf>, error: impl Into<String>) -> Self {
        ContentPicker {
            path: TextEdit::default(),
            error: error.into(),
            found,
        }
    }
}

/// The title shown at the top of the picker.
pub const TITLE: &str = "Locate your 3D Movie Maker CD, ISO or installed folder";

/// The picker panel. `get` reaches the [`ContentPicker`] in the app `S`; `on_pick` gets
/// the chosen path (a folder or an ISO image file).
pub fn content_picker<S: 'static>(
    theme: &Theme,
    picker: &ContentPicker,
    get: impl Fn(&mut S) -> &mut ContentPicker + Clone + 'static,
    on_pick: impl Fn(&mut S, PathBuf) + Clone + 'static,
) -> El {
    let mut panel = col()
        .key("content-picker")
        .w_full()
        .max_w(720.0)
        .padding(24.0)
        .gap(12.0)
        .radius(10.0)
        .fill(theme.panel)
        .border(1.0, theme.panel_border)
        .child(label(theme, TITLE).font(theme.title))
        .child(
            caption(
                theme,
                "3dmm-rs plays and edits movies with the original 3D Movie Maker's actors, \
                 rooms, sounds and music, which cannot be shipped with it. Choose the CD (its \
                 drive), an ISO image of the CD (.iso), or the folder where 3D Movie Maker is \
                 installed (Microsoft Kids\\3D Movie Maker, or McZee's Cut's content-files). \
                 Your choice is remembered for next time.",
            )
            .wrap(),
        );
    for (i, p) in picker.found.iter().enumerate() {
        let path = p.clone();
        let pick = on_pick.clone();
        panel = panel.child(button(
            theme,
            &format!("content-found-{i}"),
            &format!("Use {}", p.display()),
            move |s: &mut S| pick(s, path.clone()),
        ));
    }
    let folder_pick = on_pick.clone();
    let folder_get = get.clone();
    let folder = button_tx(theme, "content-folder", "CD or folder…", move |tx| {
        let pick = folder_pick.clone();
        let get = folder_get.clone();
        tx.open_folder(
            FileDialogOptions {
                title: "Choose the 3D Movie Maker CD or folder".into(),
                ..Default::default()
            },
            move |s: &mut S, r, _| match r {
                Ok(Some(p)) => pick(s, p),
                Ok(None) => {}
                Err(e) => {
                    get(s).error = format!("No folder dialog here ({e}): type the path below.")
                }
            },
        );
    });
    let iso_pick = on_pick.clone();
    let iso_get = get.clone();
    let iso = button_tx(theme, "content-iso", "ISO image…", move |tx| {
        let pick = iso_pick.clone();
        let get = iso_get.clone();
        tx.open_file(
            FileDialogOptions {
                title: "Choose an ISO image of the 3D Movie Maker CD".into(),
                filters: vec![
                    ("CD images".into(), vec!["iso".into(), "ISO".into()]),
                    ("All files".into(), vec!["*".into()]),
                ],
                ..Default::default()
            },
            move |s: &mut S, r, _| match r {
                Ok(Some(p)) => pick(s, p),
                Ok(None) => {}
                Err(e) => get(s).error = format!("No file dialog here ({e}): type the path below."),
            },
        );
    });
    panel = panel.child(row().gap(8.0).child(folder).child(iso));
    let typed_get = get.clone();
    let use_get = get.clone();
    let use_pick = on_pick.clone();
    let field = el()
        .key("content-path-box")
        .w_full()
        .h(28.0)
        .px(8.0)
        .radius(6.0)
        .fill(theme.track)
        .center_y()
        .grow(1.0)
        .child(
            text_input(&picker.path, theme.body)
                .key("content-path")
                .w_full()
                .label("Path to the CD, ISO image or folder")
                .single_line()
                .color(theme.text)
                .on_edit(move |s: &mut S| &mut typed_get(s).path),
        );
    panel = panel.child(caption(theme, "or type its path:")).child(
        row()
            .w_full()
            .gap(8.0)
            .center_y()
            .child(field)
            .child(button(theme, "content-use", "Use", move |s: &mut S| {
                let p = use_get(s).path.text.trim().to_string();
                if p.is_empty() {
                    use_get(s).error = "Type a path first.".into();
                } else {
                    use_pick(s, PathBuf::from(p));
                }
            })),
    );
    if !picker.error.is_empty() {
        panel = panel.child(
            text(picker.error.clone())
                .font(theme.label)
                .color(rune::oklch(0.72, 0.17, 30.0))
                .wrap(),
        );
    }
    col()
        .key("content-picker-area")
        .w_full()
        .h_full()
        .grow(1.0)
        .padding(24.0)
        .center()
        .fill(theme.stage)
        .child(panel)
}
