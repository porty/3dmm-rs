//! File dialogs.
//!
//! * [`open_file_button`] picks a file and hands over its **bytes and name** (plus its path
//!   when it has one). It is backed by Rune's `Tx::pick_file`, so it works wherever Rune can
//!   pick files: desktop dialogs (rfd on macOS and Windows, the XDG desktop portal on Linux),
//!   Android's document picker, and the browser's `<input type="file">`. On the desktop the
//!   bytes are read on the UI thread when the answer arrives; in a browser they are read
//!   asynchronously (`FileHandle::read`) and handed over a frame or so later, which works in
//!   every browser (no JSPI).
//! * [`open_folder_button`] picks a folder and hands over the files in it that a filter
//!   wants, with their relative paths: `<input type="file" webkitdirectory>` in a browser,
//!   the folder dialog (and a walk of the folder) on the desktop.
//! * [`open_button`] / [`save_button`] hand over a path (`Tx::open_file` / `Tx::save_file`):
//!   desktop only; on the web, and on Linux desktops without a portal, the callback receives
//!   `Err`. A browser saves with `web::pick_save_file` and `web::save_to` (in place, File
//!   System Access API) or `web::download`.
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

/// Largest file [`open_file_button`] reads (1 GiB; 512 MiB in a browser tab, which holds
/// it next to the app and what is made from it); bigger files give `Err`, before they are
/// read.
pub const MAX_OPEN_BYTES: u64 = if cfg!(target_arch = "wasm32") {
    512 << 20
} else {
    1 << 30
};

/// A button that shows an Open dialog, reads the chosen file and hands its name and bytes to
/// `on_result` on a later frame. Works on desktop, Android and the web. `S` must be the app
/// type given to [`crate::run`] (on the web the bytes land through it).
pub fn open_file_button<S: 'static>(
    theme: &crate::Theme,
    key: &str,
    label: &str,
    request: FileRequest,
    on_result: impl Fn(&mut S, OpenedResult) + Clone + 'static,
) -> El {
    dialog_button(theme, key, label, move |tx| {
        pick_file(tx, request.clone(), on_result.clone());
    })
}

/// [`open_file_button`] for an app that also opens files other ways (a drop, a list): `chosen`
/// runs the moment a file is chosen, before it is read, and its value (a generation number,
/// say) comes back with the result, so a read that finishes after something newer was
/// opened can be ignored. `None` with the result: nothing was chosen (cancelled, an error).
pub fn open_file_button_tagged<S: 'static, T: 'static>(
    theme: &crate::Theme,
    key: &str,
    label: &str,
    request: FileRequest,
    chosen: impl Fn(&mut S) -> T + Clone + 'static,
    on_result: impl Fn(&mut S, Option<T>, OpenedResult) + Clone + 'static,
) -> El {
    dialog_button(theme, key, label, move |tx| {
        pick_file_tagged(tx, request.clone(), chosen.clone(), on_result.clone());
    })
}

/// [`pick_file`] with [`open_file_button_tagged`]'s `chosen`.
pub fn pick_file_tagged<S: 'static, T: 'static>(
    tx: &mut Tx,
    request: FileRequest,
    chosen: impl Fn(&mut S) -> T + 'static,
    on_result: impl Fn(&mut S, Option<T>, OpenedResult) + 'static,
) {
    let tag = std::rc::Rc::new(std::cell::RefCell::new(None::<T>));
    let take = tag.clone();
    pick_file_then(
        tx,
        request,
        move |s: &mut S| *tag.borrow_mut() = Some(chosen(s)),
        move |s: &mut S, r| on_result(s, take.borrow_mut().take(), r),
    );
}

/// What [`open_file_button`] does when pressed, for a control of another kind (a menu item):
/// shows the Open dialog and hands the chosen file's name and bytes to `on_result` later.
pub fn pick_file<S: 'static>(
    tx: &mut Tx,
    request: FileRequest,
    on_result: impl Fn(&mut S, OpenedResult) + 'static,
) {
    pick_file_then(tx, request, |_: &mut S| {}, on_result);
}

/// [`pick_file`], calling `chosen` as soon as a file is chosen (before it is read).
fn pick_file_then<S: 'static>(
    tx: &mut Tx,
    request: FileRequest,
    chosen: impl Fn(&mut S) + 'static,
    on_result: impl Fn(&mut S, OpenedResult) + 'static,
) {
    tx.pick_file(request.options(), move |s: &mut S, r, _| match r {
        #[cfg(target_arch = "wasm32")]
        Ok(Some(h)) if h.path().is_none() => {
            chosen(s);
            crate::web::spawn::<S, _, _>(async move {
                let r = read_handle_async(&h).await.map(Some);
                move |s: &mut S| on_result(s, r)
            });
        }
        r => {
            if matches!(r, Ok(Some(_))) {
                chosen(s);
            }
            let r = r
                .map_err(|e| e.to_string())
                .and_then(|h| h.map(|h| read_handle(&h)).transpose());
            on_result(s, r)
        }
    });
}

/// Reads a browser-picked file without blocking (no JSPI needed), capped at
/// [`MAX_OPEN_BYTES`]: its size is checked before anything is read.
#[cfg(target_arch = "wasm32")]
pub async fn read_handle_async(h: &FileHandle) -> Result<OpenedFile, String> {
    let name = h.name().to_string();
    let bytes = match h.js_file() {
        Some(f) => crate::web::read_js_file(&f, MAX_OPEN_BYTES).await,
        None => h.read().await.map_err(|e| e.to_string()),
    }
    .map_err(|e| format!("{name}: {e}"))?;
    if bytes.len() as u64 > MAX_OPEN_BYTES {
        return Err(format!("{name}: larger than {} MB", MAX_OPEN_BYTES >> 20));
    }
    Ok(OpenedFile {
        name,
        path: None,
        bytes,
    })
}

/// Files of a folder chosen with [`open_folder_button`]: `(path relative to the folder's
/// parent, so starting with the folder's own name, bytes)`.
pub type FolderFiles = Vec<(String, Vec<u8>)>;

/// The outcome of [`open_folder_button`]: `Ok(Some(files))`, `Ok(None)` when cancelled.
pub type FolderResult = Result<Option<FolderFiles>, String>;

/// Largest number of directory levels [`open_folder_button`] walks on the desktop.
#[cfg(not(target_arch = "wasm32"))]
const MAX_FOLDER_DEPTH: usize = 8;

/// A button that lets the user choose a folder and hands the files in it (and below) that
/// `want` accepts to `on_result`, with their relative paths. In a browser this is
/// `<input type="file" webkitdirectory>` (every current browser), read asynchronously; on
/// the desktop the folder dialog, then a walk of the folder. `S` is the app type.
pub fn open_folder_button<S: 'static>(
    theme: &crate::Theme,
    key: &str,
    label: &str,
    title: &str,
    want: fn(&str) -> bool,
    on_result: impl Fn(&mut S, FolderResult) + Clone + 'static,
) -> El {
    let title = title.to_string();
    dialog_button(theme, key, label, move |tx| {
        pick_folder(tx, &title, want, on_result.clone());
    })
}

/// What [`open_folder_button`] does when pressed, for a control of another kind (a menu
/// item): lets the user choose a folder and hands the files `want` accepts to `on_result`.
pub fn pick_folder<S: 'static>(
    tx: &mut Tx,
    title: &str,
    want: fn(&str) -> bool,
    on_result: impl Fn(&mut S, FolderResult) + 'static,
) {
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (&tx, title);
        crate::web::spawn::<S, _, _>(async move {
            let limits = crate::web::FolderLimits::default();
            let r = crate::web::pick_folder(want, limits, |_, _| {}).await;
            move |s: &mut S| on_result(s, r)
        });
    }
    #[cfg(not(target_arch = "wasm32"))]
    tx.open_folder(FileRequest::new(title).options(), move |s: &mut S, r, _| {
        let r = r
            .map_err(|e| e.to_string())
            .and_then(|p| p.map(|p| read_folder(&p, want)).transpose());
        on_result(s, r)
    });
}

/// What [`save_button`] does when pressed, for a control of another kind (a menu item).
pub fn pick_save_path<S: 'static>(
    tx: &mut Tx,
    request: FileRequest,
    on_result: impl Fn(&mut S, FileResult) + 'static,
) {
    tx.save_file(request.options(), move |s: &mut S, r, _| {
        on_result(s, r.map_err(|e| e.to_string()))
    });
}

/// The files under `dir` that `want` accepts, as [`open_folder_button`] hands them over.
#[cfg(not(target_arch = "wasm32"))]
pub fn read_folder(dir: &std::path::Path, want: fn(&str) -> bool) -> Result<FolderFiles, String> {
    fn walk(
        dir: &std::path::Path,
        rel: &str,
        depth: usize,
        want: fn(&str) -> bool,
        out: &mut FolderFiles,
    ) -> Result<(), String> {
        let rd = std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let mut entries: Vec<_> = rd.flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let name = e.file_name().to_string_lossy().into_owned();
            let path = format!("{rel}/{name}");
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() {
                if depth < MAX_FOLDER_DEPTH {
                    walk(&e.path(), &path, depth + 1, want, out)?;
                }
            } else if want(&path) {
                let bytes = std::fs::read(e.path()).map_err(|err| format!("{path}: {err}"))?;
                out.push((path, bytes));
            }
        }
        Ok(())
    }
    let top = dir
        .file_name()
        .map_or_else(|| ".".to_string(), |n| n.to_string_lossy().into_owned());
    let mut out = Vec::new();
    walk(dir, &top, 0, want, &mut out)?;
    Ok(out)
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

    #[test]
    fn reads_wanted_files_of_a_folder() {
        let d = std::env::temp_dir().join(format!("mm-gui-folder-{}", std::process::id()));
        std::fs::create_dir_all(d.join("sub")).unwrap();
        std::fs::write(d.join("a.3cn"), b"a").unwrap();
        std::fs::write(d.join("x.avi"), b"x").unwrap();
        std::fs::write(d.join("sub/b.3mm"), b"b").unwrap();
        let top = d.file_name().unwrap().to_string_lossy().into_owned();
        let got = read_folder(&d, |p| !p.ends_with(".avi")).unwrap();
        assert_eq!(
            got,
            [
                (format!("{top}/a.3cn"), b"a".to_vec()),
                (format!("{top}/sub/b.3mm"), b"b".to_vec())
            ]
        );
        std::fs::remove_dir_all(&d).unwrap();
    }
}
