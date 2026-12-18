//! Browser support (wasm32 only): running async work and landing its result in app state,
//! downloads with progress and Cache Storage, folder picks, the page's query string,
//! whether the user has interacted yet (for sound), saving files (in place with the File
//! System Access API where the browser has it, else as a download), a small IndexedDB
//! store (for autosaves), and a hook for when the page is hidden.
//!
//! The JavaScript side is `web.js`, which wasm-bindgen ships in the build's `snippets/`.
//! Nothing here needs JSPI, SharedArrayBuffer or cross-origin isolation.

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::future::Future;
use std::rc::Rc;
use std::time::Duration;

use js_sys::{Array, Function, Promise, Reflect, Uint8Array};
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;

#[wasm_bindgen(module = "/src/web.js")]
extern "C" {
    #[wasm_bindgen(js_name = userActivated)]
    fn js_user_activated() -> bool;
    #[wasm_bindgen(js_name = audioState)]
    fn js_audio_state() -> String;
    #[wasm_bindgen(js_name = queryParam)]
    fn js_query_param(name: &str) -> Option<String>;
    #[wasm_bindgen(js_name = setQueryParam)]
    fn js_set_query_param(name: &str, value: Option<&str>);
    #[wasm_bindgen(js_name = globalString)]
    fn js_global_string(name: &str) -> Option<String>;
    #[wasm_bindgen(js_name = resolveUrl, catch)]
    fn js_resolve_url(rel: &str) -> Result<String, JsValue>;
    #[wasm_bindgen(js_name = hasCacheStorage)]
    fn js_has_cache_storage() -> bool;
    #[wasm_bindgen(js_name = fetchBytes)]
    fn js_fetch_bytes(
        url: &str,
        cache: Option<String>,
        size: f64,
        sha256: &str,
        on_progress: &Function,
    ) -> Promise;
    #[wasm_bindgen(js_name = isCached)]
    fn js_is_cached(url: &str, cache: &str) -> Promise;
    #[wasm_bindgen(js_name = pruneCaches)]
    fn js_prune_caches(prefix: &str, keep: &str) -> Promise;
    #[wasm_bindgen(js_name = deleteCache)]
    fn js_delete_cache(name: &str) -> Promise;
    #[wasm_bindgen(js_name = pickFolder)]
    fn js_pick_folder(want: &Function, limits: &JsValue) -> Promise;
    #[wasm_bindgen(js_name = fileSize)]
    fn js_file_size(file: &JsValue) -> Promise;
    #[wasm_bindgen(js_name = readFile)]
    fn js_read_file(file: &JsValue) -> Promise;
    #[wasm_bindgen(js_name = nextTask)]
    fn js_next_task() -> Promise;
    #[wasm_bindgen(js_name = canSaveInPlace)]
    fn js_can_save_in_place() -> bool;
    #[wasm_bindgen(js_name = canOpenInPlace)]
    fn js_can_open_in_place() -> bool;
    #[wasm_bindgen(js_name = download, catch)]
    fn js_download(bytes: &[u8], name: &str, mime: &str) -> Result<(), JsValue>;
    #[wasm_bindgen(js_name = pickSaveFile)]
    fn js_pick_save_file(name: &str, description: &str, ext: &str, mime: &str) -> Promise;
    #[wasm_bindgen(js_name = saveTo)]
    fn js_save_to(id: u32, bytes: &[u8], replace: bool) -> Promise;
    #[wasm_bindgen(js_name = dropHandle)]
    fn js_drop_handle(id: u32);
    #[wasm_bindgen(js_name = openWithHandle)]
    fn js_open_with_handle(description: &str, ext: &str, mime: &str, max: f64) -> Promise;
    #[wasm_bindgen(js_name = readAgain)]
    fn js_read_again(id: u32, max: f64) -> Promise;
    #[wasm_bindgen(js_name = storePut)]
    fn js_store_put(key: &str, bytes: &[u8], name: &str) -> Promise;
    #[wasm_bindgen(js_name = storeGet)]
    fn js_store_get(key: &str) -> Promise;
    #[wasm_bindgen(js_name = storeDelete)]
    fn js_store_delete(key: &str) -> Promise;
    #[wasm_bindgen(js_name = storeDeleteStale)]
    fn js_store_delete_stale(key: &str, beat_key: &str, since: f64, until: f64) -> Promise;
    #[wasm_bindgen(js_name = sleep)]
    fn js_sleep(ms: f64) -> Promise;
    #[wasm_bindgen(js_name = heartbeat)]
    fn js_heartbeat(key: &str, watch: &str, ms: f64, f: &Function);
    #[wasm_bindgen(js_name = storeMarkDone)]
    fn js_store_mark_done(key: &str, done: bool) -> Promise;
    #[wasm_bindgen(js_name = storeList)]
    fn js_store_list(prefix: &str) -> Promise;
    #[wasm_bindgen(js_name = sessionId)]
    fn js_session_id() -> String;
    #[wasm_bindgen(js_name = lockHold)]
    fn js_lock_hold(name: &str) -> Promise;
    #[wasm_bindgen(js_name = lockRelease)]
    fn js_lock_release(name: &str);
    #[wasm_bindgen(js_name = locksHeld)]
    fn js_locks_held() -> Promise;
    #[wasm_bindgen(js_name = onPageHidden)]
    fn js_on_page_hidden(f: &Function);
    #[wasm_bindgen(js_name = setLeaveWarning)]
    fn js_set_leave_warning(on: bool);
    #[wasm_bindgen(js_name = cpuCanvas)]
    fn js_cpu_canvas() -> bool;
    #[wasm_bindgen(js_name = overlaysBegin)]
    fn js_overlays_begin();
    #[wasm_bindgen(js_name = overlaysEnd)]
    fn js_overlays_end();
    #[wasm_bindgen(js_name = overlayPlace)]
    fn js_overlay_place(id: u32, x: f32, y: f32, w: f32, h: f32, smooth: bool, holes: &[f32]);
    #[wasm_bindgen(js_name = overlayPut)]
    fn js_overlay_put(id: u32, width: u32, height: u32, rgba: &[u8]);
    #[wasm_bindgen(js_name = overlaysStale)]
    fn js_overlays_stale() -> bool;
    #[wasm_bindgen(js_name = overlayRemove)]
    fn js_overlay_remove(id: u32);
    #[wasm_bindgen(js_name = isFullscreen)]
    fn js_is_fullscreen() -> bool;
    #[wasm_bindgen(js_name = fullscreenAvailable)]
    fn js_fullscreen_available() -> bool;
    #[wasm_bindgen(js_name = fullscreenFlipCount)]
    fn js_fullscreen_flip_count() -> u32;
    #[wasm_bindgen(js_name = setFullscreen)]
    fn js_set_fullscreen(on: bool) -> Promise;
    #[wasm_bindgen(js_name = prefGet)]
    fn js_pref_get(key: &str) -> Option<String>;
    #[wasm_bindgen(js_name = prefSet)]
    fn js_pref_set(key: &str, value: &str);
    #[wasm_bindgen(js_name = onDropFile)]
    fn js_on_drop_file(f: &Function);
}

thread_local! {
    /// The running app's `rune::AppHandle<S>` (set by [`crate::run`]).
    static HANDLE: RefCell<Option<Box<dyn Any>>> = const { RefCell::new(None) };
    /// Results waiting for the UI thread, by id (closures over app state aren't `Send`,
    /// which `AppHandle::update` asks for; only the id crosses).
    static PARKED: RefCell<HashMap<u64, Box<dyn Any>>> = RefCell::new(HashMap::new());
    static NEXT_ID: Cell<u64> = const { Cell::new(0) };
}

pub(crate) fn set_handle<S: 'static>(h: rune::AppHandle<S>) {
    HANDLE.with(|slot| *slot.borrow_mut() = Some(Box::new(h)));
}

fn handle<S: 'static>() -> Option<rune::AppHandle<S>> {
    HANDLE.with(|slot| {
        slot.borrow()
            .as_ref()?
            .downcast_ref::<rune::AppHandle<S>>()
            .cloned()
    })
}

type Landing<S> = Box<dyn FnOnce(&mut S)>;

/// Run `work` (a future: downloads, file reads) and apply what it returns to the app's
/// state on the UI thread, followed by a [`crate::App::tick`] and a redraw. `S` is the
/// app type passed to [`crate::run`]; for any other type the result is dropped.
pub fn spawn<S, F, L>(work: F)
where
    S: 'static,
    F: Future<Output = L> + 'static,
    L: FnOnce(&mut S) + 'static,
{
    wasm_bindgen_futures::spawn_local(async move {
        let land = work.await;
        land_now::<S>(Box::new(land));
    });
}

/// Apply `land` to the app's state on the UI thread soon (from a callback outside Rune's
/// handlers, say).
pub fn land<S: 'static>(land: impl FnOnce(&mut S) + 'static) {
    land_now::<S>(Box::new(land));
}

fn land_now<S: 'static>(land: Landing<S>) {
    let Some(h) = handle::<S>() else {
        return;
    };
    let id = NEXT_ID.with(|n| {
        let id = n.get();
        n.set(id + 1);
        id
    });
    PARKED.with(|p| p.borrow_mut().insert(id, Box::new(land)));
    h.update(move |s, tx| {
        let parked = PARKED.with(|p| p.borrow_mut().remove(&id));
        if let Some(Ok(f)) = parked.map(|b| b.downcast::<Landing<S>>()) {
            f(s);
        }
        tx.wake_after(Duration::ZERO);
    });
}

/// Whether the user has clicked, tapped or pressed a key on the page yet (browsers start
/// sound only after that).
pub fn user_activated() -> bool {
    js_user_activated()
}

/// The page's sound state: `"running"`, `"suspended"` (waiting for a click),
/// `"interrupted"` (iOS), `"closed"`, or `"none"` before any output was opened.
pub fn audio_state() -> String {
    js_audio_state()
}

/// Whether the page's sound output exists but is not playing until the user clicks, taps
/// or presses a key ([`audio_state`] neither `"running"`, `"closed"` nor `"none"`).
pub fn audio_waits_for_gesture() -> bool {
    waits_for_gesture(&audio_state())
}

fn waits_for_gesture(state: &str) -> bool {
    !matches!(state, "running" | "closed" | "none")
}

/// A parameter of the page's query string (`?movie=x` → `query("movie")`).
pub fn query(name: &str) -> Option<String> {
    js_query_param(name)
}

/// Put `name=value` in the page's address (`None`: take `name` out), so that reloading or
/// sharing the address comes back to it. Nothing is loaded.
pub fn set_query(name: &str, value: Option<&str>) {
    js_set_query_param(name, value);
}

/// A string the page set on `globalThis` (configuration from the HTML).
pub fn global_string(name: &str) -> Option<String> {
    js_global_string(name)
}

/// `rel` resolved against the page's URL.
pub fn resolve_url(rel: &str) -> String {
    js_resolve_url(rel).unwrap_or_else(|_| rel.to_string())
}

/// Whether the browser offers Cache Storage (secure contexts: HTTPS or localhost).
pub fn has_cache_storage() -> bool {
    js_has_cache_storage()
}

/// Bytes done and total (0 when unknown) of a running job, and whether it is still wanted;
/// shared with the app's state.
#[derive(Clone, Default, Debug)]
pub struct Progress(Rc<Cell<(f64, f64)>>, Rc<Cell<bool>>);

impl Progress {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn set(&self, done: f64, total: f64) {
        self.0.set((done, total));
    }
    /// `(done, total)`.
    pub fn get(&self) -> (f64, f64) {
        self.0.get()
    }
    /// The job's result is no longer wanted: a download that looks stops ([`fetch_while`]).
    pub fn cancel(&self) {
        self.1.set(true);
    }
    pub fn cancelled(&self) -> bool {
        self.1.get()
    }
}

fn js_error(e: JsValue) -> String {
    e.as_string()
        .or_else(|| {
            Reflect::get(&e, &"message".into())
                .ok()
                .and_then(|m| m.as_string())
        })
        .unwrap_or_else(|| format!("{e:?}"))
}

/// A download: its bytes and whether they came from Cache Storage.
pub struct Fetched {
    pub bytes: Vec<u8>,
    pub cached: bool,
}

/// What a download must be: its length and SHA-256 (lowercase hex), where known.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Expect {
    pub size: Option<u64>,
    pub sha256: Option<String>,
}

/// Download `url` (relative to the page) as bytes, calling `on_progress(loaded, total)` as
/// they arrive (total 0 when unknown). With `cache`, the answer is taken from, or kept in,
/// that Cache Storage cache, so a reload doesn't download it again. Requests revalidate
/// with the server (no stale HTTP cache). Bytes that are not what `expect` says are an
/// error and never cached; a cached answer that isn't is deleted and fetched again.
pub async fn fetch(
    url: &str,
    cache: Option<&str>,
    expect: &Expect,
    mut on_progress: impl FnMut(f64, f64) + 'static,
) -> Result<Fetched, String> {
    fetch_while(url, cache, expect, move |done, total| {
        on_progress(done, total);
        true
    })
    .await
}

/// [`fetch`], given up (an error) once `on_progress` returns false.
pub async fn fetch_while(
    url: &str,
    cache: Option<&str>,
    expect: &Expect,
    on_progress: impl FnMut(f64, f64) -> bool + 'static,
) -> Result<Fetched, String> {
    let on_progress = Closure::<dyn FnMut(f64, f64) -> bool>::new(on_progress);
    let promise = js_fetch_bytes(
        url,
        cache.map(str::to_string),
        expect.size.map_or(-1.0, |n| n as f64),
        expect.sha256.as_deref().unwrap_or(""),
        on_progress.as_ref().unchecked_ref(),
    );
    let r = JsFuture::from(promise).await.map_err(js_error)?;
    drop(on_progress);
    let bytes = Reflect::get(&r, &"bytes".into()).map_err(js_error)?;
    let cached = Reflect::get(&r, &"cached".into())
        .ok()
        .and_then(|c| c.as_bool())
        .unwrap_or(false);
    Ok(Fetched {
        bytes: bytes.unchecked_into::<Uint8Array>().to_vec(),
        cached,
    })
}

/// Whether `url` is kept in the cache `cache`.
pub async fn is_cached(url: &str, cache: &str) -> bool {
    JsFuture::from(js_is_cached(url, cache))
        .await
        .ok()
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

/// Delete the caches named `prefix…` other than `keep` (older versions of the same data).
pub async fn prune_caches(prefix: &str, keep: &str) {
    let _ = JsFuture::from(js_prune_caches(prefix, keep)).await;
}

/// Delete the cache `name`; whether there was one.
pub async fn delete_cache(name: &str) -> bool {
    JsFuture::from(js_delete_cache(name))
        .await
        .ok()
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

/// What a folder pick may read: checked against the files' sizes before any is read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FolderLimits {
    /// Most wanted files.
    pub files: usize,
    /// Largest wanted file.
    pub file_bytes: u64,
    /// Largest total of the wanted files.
    pub total_bytes: u64,
}

impl Default for FolderLimits {
    /// What a browser tab can hold next to the app (the original content is about 80 MB).
    fn default() -> Self {
        FolderLimits {
            files: 20_000,
            file_bytes: 256 << 20,
            total_bytes: 512 << 20,
        }
    }
}

/// Files chosen in a folder pick, not read yet: `(relative path, browser File)`.
pub type PickedFiles = Vec<(String, JsValue)>;

/// Let the user pick a folder and keep the files whose relative path (starting with the
/// folder's own name) `want` accepts, without reading them ([`read_picked`] does).
/// `Ok(None)` when cancelled. A pick of more or larger files than `limits` allow is an
/// error. Call it from a press handler: browsers open pickers only shortly after a user
/// gesture. Where the browser doesn't say when the picker is cancelled, the future stays
/// pending until the next pick (a late answer still counts).
pub async fn pick_folder_files(
    want: fn(&str) -> bool,
    limits: FolderLimits,
) -> Result<Option<PickedFiles>, String> {
    let want = Closure::<dyn FnMut(String) -> bool>::new(move |p: String| want(&p));
    let js_limits = js_sys::Object::new();
    for (k, v) in [
        ("files", limits.files as f64),
        ("fileBytes", limits.file_bytes as f64),
        ("totalBytes", limits.total_bytes as f64),
    ] {
        Reflect::set(&js_limits, &k.into(), &v.into()).map_err(js_error)?;
    }
    let r = JsFuture::from(js_pick_folder(want.as_ref().unchecked_ref(), &js_limits))
        .await
        .map_err(js_error)?;
    drop(want);
    if r.is_null() || r.is_undefined() {
        return Ok(None);
    }
    let list: Array = r.unchecked_into();
    Ok(Some(
        list.iter()
            .map(|item| {
                let pair: Array = item.unchecked_into();
                (pair.get(0).as_string().unwrap_or_default(), pair.get(1))
            })
            .collect(),
    ))
}

/// Read picked files one at a time (each copied into wasm memory and dropped on the JS
/// side before the next), with a yield in between; none may be larger than `max` bytes.
/// `on_progress(done, total)` counts files.
pub async fn read_picked(
    files: PickedFiles,
    max: u64,
    mut on_progress: impl FnMut(f64, f64),
) -> Result<Vec<(String, Vec<u8>)>, String> {
    let total = files.len() as f64;
    let mut out = Vec::with_capacity(files.len());
    for (i, (path, file)) in files.into_iter().enumerate() {
        let bytes = read_js_file(&file, max)
            .await
            .map_err(|e| format!("{path}: {e}"))?;
        out.push((path, bytes));
        on_progress(i as f64 + 1.0, total);
        yield_now().await;
    }
    Ok(out)
}

/// [`pick_folder_files`], then [`read_picked`].
pub async fn pick_folder(
    want: fn(&str) -> bool,
    limits: FolderLimits,
    on_progress: impl FnMut(f64, f64),
) -> Result<Option<Vec<(String, Vec<u8>)>>, String> {
    match pick_folder_files(want, limits).await? {
        Some(files) => read_picked(files, limits.file_bytes, on_progress)
            .await
            .map(Some),
        None => Ok(None),
    }
}

/// The size of a browser `File` or `FileSystemFileHandle` (from its metadata; nothing is
/// read).
pub async fn file_size(file: &JsValue) -> Result<u64, String> {
    let n = JsFuture::from(js_file_size(file))
        .await
        .map_err(js_error)?
        .as_f64()
        .unwrap_or(-1.0);
    if n < 0.0 {
        return Err("not a file".into());
    }
    Ok(n as u64)
}

/// Read a browser `File` or `FileSystemFileHandle`, refusing (before reading) one larger
/// than `max` bytes.
pub async fn read_js_file(file: &JsValue, max: u64) -> Result<Vec<u8>, String> {
    let size = file_size(file).await?;
    if size > max {
        return Err(format!("larger than {} MB", max >> 20));
    }
    let bytes = JsFuture::from(js_read_file(file)).await.map_err(js_error)?;
    let bytes: Uint8Array = bytes.unchecked_into();
    if u64::from(bytes.length()) > max {
        return Err(format!("larger than {} MB", max >> 20));
    }
    Ok(bytes.to_vec())
}

/// Let the browser run (draw a frame, take input) before continuing a long job.
pub async fn yield_now() {
    let _ = JsFuture::from(js_next_task()).await;
}

/// Wait `s` seconds (a timer: a hidden page's may run late).
pub async fn sleep(s: f64) {
    let _ = JsFuture::from(js_sleep(s * 1000.0)).await;
}

// ---- Saving files ----

/// What a file is, for the save and open dialogs: e.g. `("3DMM movies", "3mm",
/// "application/octet-stream")`.
#[derive(Clone, Copy, Debug)]
pub struct FileKind<'a> {
    pub description: &'a str,
    /// The extension, without the dot; for an open dialog several may be given,
    /// comma-separated (`"3mm,vmm"`).
    pub ext: &'a str,
    pub mime: &'a str,
}

/// A file the page may write again: a File System Access API handle, kept on the JS side.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FileHandleId(u32);

impl FileHandleId {
    /// Forget the handle (the page can no longer write that file).
    pub fn drop_handle(self) {
        js_drop_handle(self.0);
    }
}

/// Where Save As put the bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SaveTarget {
    /// A file chosen in the save dialog (File System Access API, Chromium): its handle, for
    /// saving again in place, and its name.
    File(FileHandleId, String),
    /// No save dialog in this browser (or it may not show): the caller offers a download
    /// under this name.
    Download(String),
}

/// Whether the browser has the File System Access API's save dialog, so a file can be saved
/// in place (Chromium-based browsers on the desktop).
pub fn can_save_in_place() -> bool {
    js_can_save_in_place()
}

/// Whether the browser has the File System Access API's open dialog, which hands over a
/// file that can be saved in place.
pub fn can_open_in_place() -> bool {
    js_can_open_in_place()
}

/// Offer `bytes` to the user as a download named `name` (the browser saves it to its
/// downloads folder or asks where).
pub fn download(bytes: &[u8], name: &str, mime: &str) -> Result<(), String> {
    js_download(bytes, name, mime).map_err(js_error)
}

/// Ask where to save a file suggested as `name`: the browser's save dialog where there is
/// one ([`SaveTarget::File`]; nothing is written yet, see [`save_to`]), else
/// [`SaveTarget::Download`]. `Ok(None)` when the user cancelled. Call it from a press
/// handler: the dialog shows only shortly after a user gesture (without one the answer is
/// a download).
pub async fn pick_save_file(name: &str, kind: FileKind<'_>) -> Result<Option<SaveTarget>, String> {
    let r = JsFuture::from(js_pick_save_file(
        name,
        kind.description,
        kind.ext,
        kind.mime,
    ))
    .await
    .map_err(js_error)?;
    if r.is_null() || r.is_undefined() {
        return Ok(None);
    }
    let id = Reflect::get(&r, &"id".into())
        .ok()
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0) as u32;
    let name = Reflect::get(&r, &"name".into())
        .ok()
        .and_then(|v| v.as_string())
        .unwrap_or_else(|| name.to_string());
    Ok(Some(if id == 0 {
        SaveTarget::Download(name)
    } else {
        SaveTarget::File(FileHandleId(id), name)
    }))
}

/// What [`save_to`] did; with the file's name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Saved {
    Written(String),
    /// Nothing: the file is not as the page last read or wrote it (another tab or program
    /// saved it since).
    Changed(String),
}

/// Write `bytes` over the file of `handle` (asking the user for permission first when the
/// browser wants it, as for a file opened for reading), unless it was changed since the
/// page read or wrote it and `replace` is false. The write replaces the file whole when it
/// is done; a failed one leaves it as it was.
pub async fn save_to(handle: FileHandleId, bytes: &[u8], replace: bool) -> Result<Saved, String> {
    // `saveTo` copies the bytes before it awaits anything.
    let r = JsFuture::from(js_save_to(handle.0, bytes, replace))
        .await
        .map_err(js_error)?;
    let get = |k: &str| Reflect::get(&r, &k.into()).ok();
    let name = get("name").and_then(|v| v.as_string()).unwrap_or_default();
    Ok(if get("changed").is_some_and(|v| v.is_truthy()) {
        Saved::Changed(name)
    } else {
        Saved::Written(name)
    })
}

/// Open a file with the File System Access API's open dialog (see [`can_open_in_place`]),
/// keeping its handle so it can be saved in place with [`save_to`]. `Ok(None)` when
/// cancelled. Files larger than `max` bytes are refused before they are read.
pub async fn open_with_handle(
    kind: FileKind<'_>,
    max: u64,
) -> Result<Option<(crate::files::OpenedFile, FileHandleId)>, String> {
    let r = JsFuture::from(js_open_with_handle(
        kind.description,
        kind.ext,
        kind.mime,
        max as f64,
    ))
    .await
    .map_err(js_error)?;
    if r.is_null() || r.is_undefined() {
        return Ok(None);
    }
    opened(&r).map(Some)
}

/// The file of `handle` as it is now ([`open_with_handle`] read it a while ago). On an
/// error the handle is forgotten.
pub async fn read_again(
    handle: FileHandleId,
    max: u64,
) -> Result<crate::files::OpenedFile, String> {
    let r = JsFuture::from(js_read_again(handle.0, max as f64))
        .await
        .map_err(js_error)?;
    opened(&r).map(|(f, _)| f)
}

/// What `openWithHandle` resolved to. On an error the handle is forgotten.
fn opened(r: &JsValue) -> Result<(crate::files::OpenedFile, FileHandleId), String> {
    let id = FileHandleId(
        Reflect::get(r, &"id".into())
            .ok()
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0) as u32,
    );
    let name = Reflect::get(r, &"name".into())
        .ok()
        .and_then(|v| v.as_string())
        .unwrap_or_default();
    let bytes = Reflect::get(r, &"bytes".into())
        .ok()
        .and_then(|b| b.dyn_into::<Uint8Array>().ok());
    let Some(bytes) = bytes else {
        id.drop_handle();
        return Err(format!("{name}: could not be read"));
    };
    let file = crate::files::OpenedFile {
        name,
        path: None,
        bytes: bytes.to_vec(),
    };
    Ok((file, id))
}

// ---- A small key-value store (IndexedDB) ----

/// A record of the page's store: bytes, a name, and when it was put (ms since 1970).
#[derive(Clone, Debug, PartialEq)]
pub struct Stored {
    pub bytes: Vec<u8>,
    pub name: String,
    pub time_ms: f64,
}

/// Keep `bytes` under `key` in the browser's IndexedDB (database `3dmm-rs`), replacing what
/// was there. A per-browser convenience (an editor's autosave), not storage the user
/// manages: private windows and cleared site data lose it. Returns the time it was put.
pub async fn store_put(key: &str, bytes: &[u8], name: &str) -> Result<f64, String> {
    // `storePut` copies the bytes before it awaits anything.
    let r = JsFuture::from(js_store_put(key, bytes, name))
        .await
        .map_err(js_error)?;
    Ok(r.as_f64().unwrap_or(0.0))
}

/// The record under `key`, if any. A record that is not one of [`store_put`]'s, or whose
/// bytes are longer than `max`, is an error, found before its bytes are copied.
pub async fn store_get(key: &str, max: usize) -> Result<Option<Stored>, String> {
    let r = JsFuture::from(js_store_get(key)).await.map_err(js_error)?;
    if r.is_null() || r.is_undefined() {
        return Ok(None);
    }
    let get = |k: &str| Reflect::get(&r, &k.into()).ok();
    let bytes: Uint8Array = get("bytes")
        .and_then(|b| b.dyn_into::<Uint8Array>().ok())
        .ok_or_else(|| "not a record of this app".to_string())?;
    let n = bytes.length() as usize;
    if n > max {
        return Err(format!(
            "{} MB, larger than the {} MB allowed",
            n >> 20,
            max >> 20
        ));
    }
    Ok(Some(Stored {
        bytes: bytes.to_vec(),
        name: get("name").and_then(|v| v.as_string()).unwrap_or_default(),
        time_ms: get("time").and_then(|v| v.as_f64()).unwrap_or(0.0),
    }))
}

/// What the store has under a key, without its bytes.
#[derive(Clone, Debug, PartialEq)]
pub struct StoredInfo {
    pub key: String,
    pub name: String,
    pub time_ms: f64,
    /// The bytes' length; `None` for a record that isn't one of [`store_put`]'s.
    pub size: Option<usize>,
    /// Marked done ([`store_mark_done`]).
    pub done: bool,
    /// Marked closed by the [`heartbeat`] of its page as the page went.
    pub closed: bool,
}

/// Mark the record under `key` done, or not done any more: a mark for the app (the
/// editor's: the page no longer needs it once the page is gone). [`store_put`] clears it.
/// Returns whether there was a record.
pub async fn store_mark_done(key: &str, done: bool) -> Result<bool, String> {
    JsFuture::from(js_store_mark_done(key, done))
        .await
        .map(|v| v.as_bool().unwrap_or(false))
        .map_err(js_error)
}

/// The records whose keys start with `prefix` (bytes not copied).
pub async fn store_list(prefix: &str) -> Result<Vec<StoredInfo>, String> {
    let r = JsFuture::from(js_store_list(prefix))
        .await
        .map_err(js_error)?;
    let list: Array = r.dyn_into().map_err(|_| "IndexedDB: no list".to_string())?;
    Ok(list
        .iter()
        .map(|v| {
            let get = |k: &str| Reflect::get(&v, &k.into()).ok();
            StoredInfo {
                key: get("key").and_then(|v| v.as_string()).unwrap_or_default(),
                name: get("name").and_then(|v| v.as_string()).unwrap_or_default(),
                time_ms: get("time").and_then(|v| v.as_f64()).unwrap_or(0.0),
                size: get("size")
                    .and_then(|v| v.as_f64())
                    .filter(|n| *n >= 0.0)
                    .map(|n| n as usize),
                done: get("done").and_then(|v| v.as_bool()).unwrap_or(false),
                closed: get("closed").and_then(|v| v.as_bool()).unwrap_or(false),
            }
        })
        .collect())
}

// ---- Tabs ----

/// A new id for this page's session (random; a UUID where the browser makes them).
pub fn session_id() -> String {
    js_session_id()
}

/// Take the Web Lock `name` for as long as this page lives (or until [`lock_release`]),
/// if no page of this site holds it. Returns whether this page has it now (also false
/// without the Web Locks API). Other pages see it in [`locks_held`] until then.
pub async fn lock_hold(name: &str) -> bool {
    JsFuture::from(js_lock_hold(name))
        .await
        .ok()
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

/// Let go of a lock taken with [`lock_hold`].
pub fn lock_release(name: &str) {
    js_lock_release(name);
}

/// The names of the Web Locks held (or waited for) by any page of this site, or `None`
/// where the browser has no Web Locks API.
pub async fn locks_held() -> Option<Vec<String>> {
    let r = JsFuture::from(js_locks_held()).await.ok()?;
    let list: Array = r.dyn_into().ok()?;
    Some(list.iter().filter_map(|v| v.as_string()).collect())
}

/// Delete the record under `key`.
pub async fn store_delete(key: &str) -> Result<(), String> {
    JsFuture::from(js_store_delete(key))
        .await
        .map(|_| ())
        .map_err(js_error)
}

/// Delete the record under `key` and the heartbeat under `beat_key` (see [`heartbeat`])
/// unless either was written at `since_ms` or later (ms since 1970): the page that keeps
/// them may be alive. A record marked closed has no say, nor do times after `until_ms`
/// (`f64::INFINITY`: every time counts). Returns whether the record is gone.
pub async fn store_delete_stale(
    key: &str,
    beat_key: &str,
    since_ms: f64,
    until_ms: f64,
) -> Result<bool, String> {
    JsFuture::from(js_store_delete_stale(key, beat_key, since_ms, until_ms))
        .await
        .map(|v| v.as_bool().unwrap_or(false))
        .map_err(js_error)
}

/// A heartbeat in the store, for telling the pages that are alive where the browser has
/// no Web Locks: `{ time }` under `key` now, every `every_s` seconds and whenever the
/// page is shown again (browsers may run a hidden page's timers only once a minute);
/// `f(Ok(found))` after each, with whether the store has a record under `watch` (whose
/// closed mark it clears), or `f(Err(..))` when it could not be written. When the page is
/// closed (`pagehide`) the heartbeat is deleted and the record marked closed
/// ([`StoredInfo::closed`]). Lives as long as the page.
pub fn heartbeat(
    key: &str,
    watch: &str,
    every_s: f64,
    mut f: impl FnMut(Result<bool, String>) + 'static,
) {
    let f = Closure::<dyn FnMut(bool, Option<String>)>::new(
        move |found: bool, error: Option<String>| {
            f(match error {
                Some(e) => Err(e),
                None => Ok(found),
            })
        },
    );
    js_heartbeat(key, watch, every_s * 1000.0, f.as_ref().unchecked_ref());
    f.forget();
}

// ---- Page lifecycle ----

/// Call `f` whenever the page is hidden: the user switches tabs, minimises the window
/// (`visibilitychange` to hidden: `f(false)`), or closes or leaves the page (`pagehide`:
/// `f(true)`). The page may be frozen or gone soon after, so `f` should start what it must
/// do at once (it can't wait for the next frame). `f` runs inside the event; work it lands
/// in the app with [`land`] runs in the same task when the page is only hidden (Rune drains
/// updates from a microtask, and browsers run microtasks before freezing a page). A page
/// being closed is different: winit ends the app's event loop in its own `pagehide`
/// handler, so what `f(true)` lands may never run; and an IndexedDB request may not
/// complete on a page being unloaded. Lives as long as the page.
pub fn on_page_hidden(f: impl FnMut(bool) + 'static) {
    let f = Closure::<dyn FnMut(bool)>::new(f);
    js_on_page_hidden(f.as_ref().unchecked_ref());
    f.forget();
}

/// Whether leaving the page (closing the tab, reloading, following a link away) asks the
/// user first (the browser's own "leave site?" dialog, `beforeunload`).
pub fn set_leave_warning(on: bool) {
    js_set_leave_warning(on);
}

/// Milliseconds since 1970 (the browser's clock).
pub fn date_now_ms() -> f64 {
    js_sys::Date::now()
}

// --- Framebuffer views over Rune's CPU canvas (`web.js`) ---------------------------------

/// Whether Rune draws the page on its CPU canvas (no WebGPU, no hardware WebGL2), where a
/// [`crate::FramebufferView`] that allows it shows its frames in an overlay canvas.
pub(crate) fn cpu_canvas() -> bool {
    js_cpu_canvas()
}

/// A view build starts (overlays not placed during it are hidden when it ends).
pub(crate) fn overlays_begin() {
    js_overlays_begin();
}

pub(crate) fn overlays_end() {
    js_overlays_end();
}

/// Shows overlay `id` over `[x, y, w, h]` (points, the window's coordinates), leaving the
/// rectangles in `holes` (`x, y, w, h` each, same coordinates) uncovered.
pub(crate) fn overlay_place(id: u32, [x, y, w, h]: [f32; 4], smooth: bool, holes: &[f32]) {
    js_overlay_place(id, x, y, w, h, smooth, holes);
}

/// Puts a frame on overlay `id`.
pub(crate) fn overlay_put(id: u32, width: u32, height: u32, rgba: &[u8]) {
    js_overlay_put(id, width, height, rgba);
}

/// True (and the overlays hidden) when overlays show although Rune has left its CPU
/// canvas: the view must be rebuilt.
pub(crate) fn overlays_stale() -> bool {
    js_overlays_stale()
}

/// Removes overlay `id` (its view was dropped).
pub(crate) fn overlay_remove(id: u32) {
    js_overlay_remove(id);
}

// --- Full screen, preferences, dropped files ----------------------------------------------

/// Whether the page is full screen through the Fullscreen API ([`set_fullscreen`]). The
/// browser's own full screen (F11) doesn't count: the page can't leave that one.
pub fn is_fullscreen() -> bool {
    js_is_fullscreen()
}

/// Whether the browser lets the page go full screen (iPhone Safari doesn't).
pub fn fullscreen_available() -> bool {
    js_fullscreen_available()
}

/// Counts the page's full-screen changes (Esc, the browser's own controls): a view that
/// depends on [`is_fullscreen`] is rebuilt when it moves.
pub(crate) fn fullscreen_flips() -> u32 {
    js_fullscreen_flip_count()
}

/// Takes the whole page full screen (the Fullscreen API on the document, so the stage
/// overlay stays visible) or back. Browsers allow it only shortly after a click or key
/// press; otherwise nothing happens.
pub fn set_fullscreen(on: bool) {
    let _ = js_set_fullscreen(on);
}

/// [`set_fullscreen`], then `refused` on app state `S` if the browser turned it down.
pub fn request_fullscreen<S: 'static>(on: bool, refused: impl FnOnce(&mut S) + 'static) {
    let p = js_set_fullscreen(on);
    wasm_bindgen_futures::spawn_local(async move {
        let done = JsFuture::from(p).await.ok().and_then(|v| v.as_bool());
        if done != Some(true) {
            land::<S>(refused);
        }
    });
}

/// A preference remembered in this browser (`localStorage`), if storage works here.
pub fn pref(key: &str) -> Option<String> {
    js_pref_get(key)
}

/// Remembers a preference in this browser; dropped where storage is unavailable or full.
pub fn set_pref(key: &str, value: &str) {
    js_pref_set(key, value);
}

/// What happens to a file dropped on the page ([`on_drop_file`]). Each drop has a number,
/// higher for later ones: an app that also opens files other ways ignores a `Read` whose
/// drop was superseded since its `Started`.
#[derive(Debug)]
pub enum Dropped {
    /// Not a kind the app takes (its name failed the `accept` test); nothing is read.
    Refused { drop: u64, name: String },
    /// Being read (it may wait for an earlier drop's read to finish first).
    Started { drop: u64, name: String },
    /// Read: the bytes, or why not.
    Read {
        drop: u64,
        name: String,
        bytes: Result<Vec<u8>, String>,
    },
}

/// The drops waiting to be read: one is read at a time, and of those that come meanwhile
/// only the last waits (the others are dropped: a later drop replaces them anyway).
#[derive(Default)]
struct DropQueue {
    next: u64,
    /// The drop being read, and when its read started (ms): a read that hasn't settled
    /// after [`DROP_READ_STUCK_MS`] no longer holds up later drops.
    reading: Option<(u64, f64)>,
    waiting: Option<(u64, String, JsValue)>,
}

/// A file read this long (ms) is taken to be stuck (a file on a network share that went
/// away): the next drop is read without waiting for it.
const DROP_READ_STUCK_MS: f64 = 30_000.0;

/// Forgets the drops being read or waiting (the app opened something else): a read still
/// running lands as usual (the app ignores it by its number) but no longer holds up the
/// next drop, and the one waiting isn't read.
pub fn forget_drops() {
    DROPS.with(|q| {
        let mut q = q.borrow_mut();
        q.reading = None;
        q.waiting = None;
    });
}

thread_local! {
    static DROPS: RefCell<DropQueue> = RefCell::new(DropQueue::default());
}

/// Files dropped on the page: the first file of each drop, if `accept` takes its name, is
/// read (at most `max` bytes, else an error) and lands in app state `S` through `land`
/// ([`Dropped`]). One file is read at a time. A later call replaces the handler.
pub fn on_drop_file<S: 'static>(
    max: u64,
    accept: impl Fn(&str) -> bool + 'static,
    land: impl Fn(&mut S, Dropped) + Clone + 'static,
) {
    fn read_next<S: 'static>(
        max: u64,
        land: impl Fn(&mut S, Dropped) + Clone + 'static,
        (drop, name, file): (u64, String, JsValue),
    ) {
        spawn::<S, _, _>(async move {
            let bytes = read_js_file(&file, max)
                .await
                .map_err(|e| format!("{name}: {e}"));
            // The next one waiting, if any, starts as this one lands (unless this read was
            // forgotten or given up on meanwhile, and another is going on).
            let next = DROPS.with(|q| {
                let mut q = q.borrow_mut();
                if q.reading.is_some_and(|(d, _)| d != drop) {
                    return None;
                }
                let next = q.waiting.take();
                q.reading = next.as_ref().map(|n| (n.0, date_now_ms()));
                next
            });
            if let Some(n) = next {
                read_next::<S>(max, land.clone(), n);
            }
            move |s: &mut S| land(s, Dropped::Read { drop, name, bytes })
        });
    }
    let f = Closure::<dyn FnMut(String, JsValue)>::new(move |name: String, file: JsValue| {
        let land = land.clone();
        let drop = DROPS.with(|q| {
            let mut q = q.borrow_mut();
            q.next += 1;
            q.next
        });
        if !accept(&name) {
            crate::web::land::<S>(move |s| land(s, Dropped::Refused { drop, name }));
            return;
        }
        let start = {
            let (land, name) = (land.clone(), name.clone());
            move |s: &mut S| land(s, Dropped::Started { drop, name })
        };
        crate::web::land::<S>(start);
        let now = DROPS.with(|q| {
            let mut q = q.borrow_mut();
            let busy = q
                .reading
                .is_some_and(|(_, at)| date_now_ms() - at < DROP_READ_STUCK_MS);
            if busy {
                q.waiting = Some((drop, name.clone(), file.clone()));
                false
            } else {
                q.reading = Some((drop, date_now_ms()));
                true
            }
        });
        if now {
            read_next::<S>(max, land, (drop, name, file));
        }
    });
    js_on_drop_file(f.as_ref().unchecked_ref());
    f.forget();
}
