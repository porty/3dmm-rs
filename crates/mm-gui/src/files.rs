//! Native file dialogs.
//!
//! Backed by Rune's `Tx::open_file` / `Tx::save_file`: rfd on macOS and Windows, the XDG
//! desktop portal (FileChooser over D-Bus) on Linux. On the web, and on Linux desktops without
//! a portal, the callback receives `Err`. In headless runs the dialog stays open until a
//! script answers it (`{"type": "file-dialog", "path": ...}`).

use std::path::PathBuf;

use rune::{El, FileDialogOptions, Tx};

/// What to ask for.
#[derive(Clone, Debug, Default)]
pub struct FileRequest {
    pub title: String,
    /// `(name, extensions without dots)`, e.g. `("3DMM movies", &["3mm"])`.
    pub filters: Vec<(String, Vec<String>)>,
    pub directory: Option<PathBuf>,
    pub file_name: Option<String>,
}

impl FileRequest {
    pub fn new(title: impl Into<String>) -> Self {
        FileRequest {
            title: title.into(),
            ..Default::default()
        }
    }

    pub fn filter(mut self, name: &str, extensions: &[&str]) -> Self {
        self.filters.push((
            name.into(),
            extensions.iter().map(|e| (*e).into()).collect(),
        ));
        self
    }

    fn options(self) -> FileDialogOptions {
        FileDialogOptions {
            title: self.title,
            directory: self.directory,
            file_name: self.file_name,
            filters: self.filters,
        }
    }
}

/// The outcome: `Ok(Some(path))`, `Ok(None)` when cancelled, `Err` when no dialog could show.
pub type FileResult = Result<Option<PathBuf>, String>;

/// A button that shows an Open dialog and hands the answer to `on_result` on a later frame.
pub fn open_button<S: 'static>(
    theme: &crate::Theme,
    key: &str,
    label: &str,
    request: FileRequest,
    on_result: impl Fn(&mut S, FileResult) + Clone + 'static,
) -> El {
    dialog_button(theme, key, label, move |tx| {
        let on_result = on_result.clone();
        tx.open_file(request.clone().options(), move |s: &mut S, r, _| {
            on_result(s, r.map_err(|e| e.to_string()))
        });
    })
}

/// A button that shows a Save dialog.
pub fn save_button<S: 'static>(
    theme: &crate::Theme,
    key: &str,
    label: &str,
    request: FileRequest,
    on_result: impl Fn(&mut S, FileResult) + Clone + 'static,
) -> El {
    dialog_button(theme, key, label, move |tx| {
        let on_result = on_result.clone();
        tx.save_file(request.clone().options(), move |s: &mut S, r, _| {
            on_result(s, r.map_err(|e| e.to_string()))
        });
    })
}

fn dialog_button(
    theme: &crate::Theme,
    key: &str,
    label: &str,
    ask: impl Fn(&mut Tx) + 'static,
) -> El {
    crate::widgets::button_tx(theme, key, label, move |tx| ask(tx))
}
