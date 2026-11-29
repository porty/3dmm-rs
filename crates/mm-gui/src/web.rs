//! Browser support (wasm32 only): running async work and landing its result in app state,
//! downloads with progress and Cache Storage, folder picks, the page's query string, and
//! whether the user has interacted yet (for sound).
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

/// Bytes done and total (0 when unknown) of a running job; shared with the app's state.
#[derive(Clone, Default, Debug)]
pub struct Progress(Rc<Cell<(f64, f64)>>);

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
    on_progress: impl FnMut(f64, f64) + 'static,
) -> Result<Fetched, String> {
    let on_progress = Closure::<dyn FnMut(f64, f64)>::new(on_progress);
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
