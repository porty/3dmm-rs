//! File dialogs.
//!
//! * [`open_file_button`] picks a file and hands over its **bytes and name** (plus its path
//!   when it has one). It is backed by Rune's `Tx::pick_file`, so it works wherever Rune can
//!   pick files: desktop dialogs (rfd on macOS and Windows, the XDG desktop portal on Linux),
//!   Android's document picker, and the browser's `<input type="file">`. The bytes are read
//!   on the UI thread when the answer arrives; in a browser that needs JSPI (Rune's blocking
//!   reads), and without it the callback receives `Err` with Rune's explanation.
//! * [`open_button`] / [`save_button`] hand over a path (`Tx::open_file` / `Tx::save_file`):
//!   desktop only; on the web, and on Linux desktops without a portal, the callback receives
//!   `Err`.
//!
//! In headless runs the dialog stays open until a script answers it
//! (`{"type": "file-dialog", "path": ...}`).

use std::path::PathBuf;

use rune::{El, FileDialogOptions, FileHandle, Tx};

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

/// A file chosen with [`open_file_button`] and read into memory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenedFile {
    /// The file name shown to the user (no directories), e.g. `"Jungle.3mm"`.
    pub name: String,
    /// The path, when the file lives on a local file system (not for browser or document
    /// provider picks).
    pub path: Option<PathBuf>,
    /// The contents.
    pub bytes: Vec<u8>,
}

/// The outcome of [`open_file_button`]: `Ok(Some(file))`, `Ok(None)` when cancelled, `Err`
/// when no dialog could show or the file could not be read.
pub type OpenedResult = Result<Option<OpenedFile>, String>;

/// Largest file [`open_file_button`] reads (1 GiB); bigger files give `Err`.
pub const MAX_OPEN_BYTES: u64 = 1 << 30;

/// A button that shows an Open dialog, reads the chosen file and hands its name and bytes to
/// `on_result` on a later frame. Works on desktop, Android and (with JSPI) the web.
pub fn open_file_button<S: 'static>(
    theme: &crate::Theme,
    key: &str,
    label: &str,
    request: FileRequest,
    on_result: impl Fn(&mut S, OpenedResult) + Clone + 'static,
) -> El {
    dialog_button(theme, key, label, move |tx| {
        let on_result = on_result.clone();
        tx.pick_file(request.clone().options(), move |s: &mut S, r, _| {
            let r = r
                .map_err(|e| e.to_string())
                .and_then(|h| h.map(|h| read_handle(&h)).transpose());
            on_result(s, r)
        });
    })
}

/// Reads a picked file (path-backed handles are read straight from disk, capped at
/// [`MAX_OPEN_BYTES`]).
pub fn read_handle(h: &FileHandle) -> Result<OpenedFile, String> {
    let name = h.name().to_string();
    let err = |e: std::io::Error| format!("{name}: {e}");
    let bytes = match h.path() {
        Some(p) => {
            use std::io::Read;
            let f = std::fs::File::open(p).map_err(err)?;
            let mut bytes = Vec::new();
            f.take(MAX_OPEN_BYTES + 1)
                .read_to_end(&mut bytes)
                .map_err(err)?;
            bytes
        }
        None => h.read_bytes().map_err(err)?,
    };
    if bytes.len() as u64 > MAX_OPEN_BYTES {
        return Err(format!("{name}: larger than {MAX_OPEN_BYTES} bytes"));
    }
    Ok(OpenedFile {
        name,
        path: h.path().map(PathBuf::from),
        bytes,
    })
}

/// A button that shows an Open dialog and hands the chosen path to `on_result` on a later
/// frame (desktop only; prefer [`open_file_button`], which also works on the web).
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_memory_and_path_handles() {
        let h = FileHandle::from_bytes("a.3mm", b"CHN2".to_vec());
        let f = read_handle(&h).unwrap();
        assert_eq!(
            (f.name.as_str(), f.path, &f.bytes[..]),
            ("a.3mm", None, &b"CHN2"[..])
        );
        let p = std::env::temp_dir().join(format!("mm-gui-files-{}", std::process::id()));
        std::fs::write(&p, b"data").unwrap();
        let f = read_handle(&FileHandle::from_path(&p)).unwrap();
        assert_eq!(f.bytes, b"data");
        assert_eq!(f.path.as_deref(), Some(p.as_path()));
        std::fs::remove_file(&p).unwrap();
        assert!(read_handle(&FileHandle::from_path(&p)).is_err());
    }
}
