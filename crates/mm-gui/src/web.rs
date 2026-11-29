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
    fn js_pick_folder(want: &Function, on_progress: &Function) -> Promise;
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

/// The page's sound state: `"running"`, `"suspended"` (waiting for a click), `"closed"`,
/// or `"none"` before any output was opened.
pub fn audio_state() -> String {
    js_audio_state()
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

/// Let the user pick a folder and read the files whose relative path (starting with the
/// folder's own name) `want` accepts. `Ok(None)` when cancelled. `on_progress(done, total)`
/// counts files. Call it from a press handler: browsers open pickers only shortly after a
/// user gesture.
pub async fn pick_folder(
    want: fn(&str) -> bool,
    on_progress: impl FnMut(f64, f64) + 'static,
) -> Result<Option<Vec<(String, Vec<u8>)>>, String> {
    let want = Closure::<dyn FnMut(String) -> bool>::new(move |p: String| want(&p));
    let on_progress = Closure::<dyn FnMut(f64, f64)>::new(on_progress);
    let r = JsFuture::from(js_pick_folder(
        want.as_ref().unchecked_ref(),
        on_progress.as_ref().unchecked_ref(),
    ))
    .await
    .map_err(js_error)?;
    drop((want, on_progress));
    if r.is_null() || r.is_undefined() {
        return Ok(None);
    }
    let list: Array = r.unchecked_into();
    let mut out = Vec::with_capacity(list.length() as usize);
    for item in list.iter() {
        let pair: Array = item.unchecked_into();
        let path = pair.get(0).as_string().unwrap_or_default();
        let bytes = pair.get(1).unchecked_into::<Uint8Array>().to_vec();
        out.push((path, bytes));
    }
    Ok(Some(out))
}

/// Let the browser run (draw a frame, take input) before continuing a long job.
pub async fn yield_now() {
    let _ = JsFuture::from(js_next_task()).await;
}
