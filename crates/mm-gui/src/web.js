// Browser helpers for mm-gui's `web` module (wasm32 only). wasm-bindgen copies this file
// into the build's `snippets/` folder; it runs once, when the page imports app.js.

// --- User activation and sound -------------------------------------------------------
//
// Browsers keep an AudioContext suspended until the page has had a user gesture, and some
// only let `resume()` work inside one. Every AudioContext the page makes (cpal makes the
// player's) is remembered, and each click, tap or key press resumes the suspended ones.

let activated = false;
const contexts = [];

const Native = globalThis.AudioContext || globalThis.webkitAudioContext;
if (Native) {
    class TrackedAudioContext extends Native {
        constructor(...args) {
            super(...args);
            contexts.push(new WeakRef(this));
        }
    }
    globalThis.AudioContext = TrackedAudioContext;
    if (globalThis.webkitAudioContext) globalThis.webkitAudioContext = TrackedAudioContext;
}

// Whether an AudioContext is waiting to be resumed: "suspended", or a state some browsers
// add (iOS Safari's "interrupted", after a call or another app took the audio).
function resumable(ctx) {
    return ctx.state !== "running" && ctx.state !== "closed";
}

function resumeAll() {
    for (const ref of contexts) {
        const ctx = ref.deref();
        if (ctx && resumable(ctx)) ctx.resume().catch(() => {});
    }
}

function onGesture() {
    activated = true;
    resumeAll();
}
for (const type of ["pointerdown", "pointerup", "keydown", "touchend", "click"]) {
    globalThis.addEventListener?.(type, onGesture, { capture: true, passive: true });
}
// Coming back to the tab (iOS interrupts the audio when the page goes to the background):
// try at once; where that needs a gesture, the next one does it.
globalThis.document?.addEventListener?.("visibilitychange", () => {
    if (document.visibilityState === "visible" && activated) resumeAll();
});

export function userActivated() {
    return activated || !!globalThis.navigator?.userActivation?.hasBeenActive;
}

// "running", "suspended", "interrupted" (iOS), "closed", or "none" (no AudioContext yet).
export function audioState() {
    for (let i = contexts.length - 1; i >= 0; i--) {
        const ctx = contexts[i].deref();
        if (ctx && ctx.state !== "closed") return ctx.state;
    }
    return "none";
}

// --- Page ----------------------------------------------------------------------------

export function queryParam(name) {
    try {
        return new URLSearchParams(globalThis.location?.search ?? "").get(name) ?? undefined;
    } catch {
        return undefined;
    }
}

export function globalString(name) {
    const v = globalThis[name];
    return typeof v === "string" ? v : undefined;
}

// Put `name=value` in the page's address (or take it out: `value` undefined), without
// loading anything or adding to the browser's history.
export function setQueryParam(name, value) {
    try {
        const url = new URL(globalThis.location.href);
        if ((url.searchParams.get(name) ?? undefined) === value) return;
        if (value === undefined) url.searchParams.delete(name);
        else url.searchParams.set(name, value);
        globalThis.history.replaceState(globalThis.history.state, "", url);
    } catch {}
}

export function resolveUrl(rel) {
    return new URL(rel, globalThis.document?.baseURI ?? globalThis.location?.href).href;
}

export function hasCacheStorage() {
    return typeof globalThis.caches?.open === "function";
}

// --- Downloads -----------------------------------------------------------------------

// Read a response's body into one buffer: `expected` bytes long when given (> 0), so the
// body is not held twice (chunks and their concatenation); a body longer than that is an
// error as soon as it gets there. `stop` (an `AbortSignal`) gives it up.
async function readBody(response, onProgress, expected, stop) {
    const header = Number(response.headers.get("content-length")) || 0;
    const total = expected > 0 ? expected : header;
    if (!response.body?.getReader) {
        const bytes = new Uint8Array(await response.arrayBuffer());
        onProgress(bytes.length, total || bytes.length);
        stop.throwIfAborted();
        return bytes;
    }
    const reader = response.body.getReader();
    let buf = new Uint8Array(expected > 0 ? expected : 0);
    let loaded = 0;
    for (;;) {
        const { done, value } = await reader.read();
        if (done) break;
        if (expected > 0 && loaded + value.length > expected) {
            reader.cancel().catch(() => {});
            throw new Error(`${response.url}: longer than the ${expected} bytes expected`);
        }
        if (loaded + value.length > buf.length) {
            const grown = new Uint8Array(Math.max(buf.length * 2, loaded + value.length, 1 << 16));
            grown.set(buf.subarray(0, loaded));
            buf = grown;
        }
        buf.set(value, loaded);
        loaded += value.length;
        onProgress(loaded, total);
        if (stop.aborted) {
            reader.cancel().catch(() => {});
            stop.throwIfAborted();
        }
    }
    return loaded === buf.length ? buf : buf.slice(0, loaded);
}

function hex(buffer) {
    return [...new Uint8Array(buffer)].map(b => b.toString(16).padStart(2, "0")).join("");
}

// Why `bytes` are not what was expected (`size` < 0 and `sha256` empty: anything goes), or
// null. The hash needs a secure context (as Cache Storage does).
async function mismatch(bytes, size, sha256) {
    if (size >= 0 && bytes.length !== size) return `${bytes.length} bytes, expected ${size}`;
    if (sha256 && globalThis.crypto?.subtle) {
        const got = hex(await crypto.subtle.digest("SHA-256", bytes));
        if (got !== sha256.toLowerCase()) return `SHA-256 ${got}, expected ${sha256}`;
    }
    return null;
}

// Fetch `url` as bytes, reporting `onProgress(loaded, total)` (total 0 when unknown).
// `size` (-1: unknown) and `sha256` (hex, or empty) are checked before the bytes are used
// or cached. With a cache name, a valid answer kept in that Cache Storage cache is used
// instead (an invalid one is deleted and fetched again), and a fresh one is kept there.
// Requests revalidate with the server (`cache: "no-cache"`), so a redeployed file is never
// taken from a stale HTTP cache. Resolves to `{ bytes, cached }`. `onProgress` returning
// false gives it up, whether it comes from the server or the cache (which keeps what it has).
export async function fetchBytes(url, cacheName, size, sha256, onProgress) {
    const giveUp = new AbortController();
    const stop = giveUp.signal;
    const progress = (loaded, total) => {
        if (onProgress?.(loaded, total) === false) giveUp.abort(new Error(`${url}: cancelled`));
    };
    let cache = null;
    if (cacheName && hasCacheStorage()) {
        try {
            cache = await caches.open(cacheName);
            const hit = await cache.match(url);
            if (hit) {
                const bytes = await readBody(hit, progress, size, stop);
                if (!(await mismatch(bytes, size, sha256))) return { bytes, cached: true };
                await cache.delete(url);
            }
        } catch {
            stop.throwIfAborted(); // (nothing is wrong with what is cached)
            if (cache) await cache.delete(url).catch(() => {});
        }
    }
    const response = await fetch(url, { cache: "no-cache", signal: stop });
    if (!response.ok) throw new Error(`${url}: HTTP ${response.status} ${response.statusText}`);
    const bytes = await readBody(response, progress, size, stop);
    const bad = await mismatch(bytes, size, sha256);
    if (bad) throw new Error(`${url}: ${bad} (try reloading the page)`);
    if (cache) {
        try {
            const headers = { "content-type": "application/octet-stream", "content-length": String(bytes.length) };
            await cache.put(url, new Response(bytes, { headers }));
        } catch {
            // Quota or private mode: carry on without the cache.
        }
    }
    return { bytes, cached: false };
}

// Whether `url` is in the cache `cacheName`.
export async function isCached(url, cacheName) {
    if (!hasCacheStorage()) return false;
    try {
        const cache = await caches.open(cacheName);
        return !!(await cache.match(url));
    } catch {
        return false;
    }
}

// Delete the caches whose names start with `prefix`, except `keep`.
export async function pruneCaches(prefix, keep) {
    if (!hasCacheStorage()) return;
    try {
        for (const name of await caches.keys()) {
            if (name.startsWith(prefix) && name !== keep) await caches.delete(name);
        }
    } catch {}
}

// Delete one cache.
export async function deleteCache(name) {
    if (!hasCacheStorage()) return false;
    try {
        return await caches.delete(name);
    } catch {
        return false;
    }
}

// --- Folders and files ----------------------------------------------------------------

// The pick still waiting for an answer: a new pick abandons it.
let pending = null;

// Let the user pick a folder (`<input type="file" webkitdirectory>`, in every current
// browser). Resolves to the files `want(path)` accepts, as `[relativePath, File]` (nothing
// is read yet), or null when cancelled. `limits` = `{ files, fileBytes, totalBytes }`: a
// pick over any of them rejects before anything is read.
//
// Cancelling: browsers with the input's "cancel" event say so. Older ones say nothing; there
// the pick stays open (a late "change" still counts) until the next pick abandons it.
export function pickFolder(want, limits) {
    pending?.abandon();
    return new Promise((resolve, reject) => {
        const input = document.createElement("input");
        input.type = "file";
        input.webkitdirectory = true;
        input.multiple = true;
        input.style.cssText = "position:fixed;left:-9999px;top:-9999px;width:1px;height:1px;opacity:0;";
        document.body.append(input);
        let settled = false;
        const me = { abandon: () => done(null) };
        pending = me;
        const done = (value, error) => {
            if (settled) return;
            settled = true;
            if (pending === me) pending = null;
            input.remove();
            if (error) reject(error);
            else resolve(value);
        };
        if ("oncancel" in input) input.addEventListener("cancel", () => done(null));
        input.addEventListener("change", () => {
            try {
                const all = [...(input.files ?? [])];
                if (!all.length) return done(null);
                const files = [];
                let total = 0;
                for (const f of all) {
                    const path = f.webkitRelativePath || f.name;
                    if (!want(path)) continue;
                    if (files.length >= limits.files) {
                        throw new Error(`more than ${limits.files} content files and movies`);
                    }
                    if (f.size > limits.fileBytes) {
                        throw new Error(`${path}: larger than ${Math.floor(limits.fileBytes / 2 ** 20)} MB`);
                    }
                    total += f.size;
                    if (total > limits.totalBytes) {
                        throw new Error(`the content files and movies come to more than ${Math.floor(limits.totalBytes / 2 ** 20)} MB`);
                    }
                    files.push([path, f]);
                }
                done(files);
            } catch (err) {
                done(null, err);
            }
        });
        try {
            input.click();
        } catch (err) {
            done(null, err);
        }
    });
}

// The size of a picked `File`, or of the file behind a `FileSystemFileHandle`.
export async function fileSize(f) {
    if (typeof f?.size === "number") return f.size;
    if (typeof f?.getFile === "function") return (await f.getFile()).size;
    return -1;
}

// The bytes of a picked `File` (or `FileSystemFileHandle`).
export async function readFile(f) {
    const file = typeof f?.getFile === "function" ? await f.getFile() : f;
    return new Uint8Array(await file.arrayBuffer());
}

// Yield to the browser (one macrotask), so a long job split into steps lets frames through.
export function nextTask() {
    return new Promise(resolve => setTimeout(resolve, 0));
}

// --- Saving files -----------------------------------------------------------------------
//
// Where the browser has the File System Access API (Chromium), Save As shows the system's
// save dialog and the page keeps the chosen file's handle, so later saves write the same
// file in place. Elsewhere the bytes are offered as a download. Byte arguments are views
// of wasm memory: they are copied before anything awaits.
//
// `known` is what the file held when the page last read or wrote it (its size and SHA-256,
// null where the browser can't make one; null: never), so that a save doesn't replace what another tab or program has written
// since. The contents are compared, not the time: that also changes when a file is only
// copied back or synchronised, and can be too coarse to tell two saves apart.

const handles = new Map(); // id -> { handle, known }
let nextHandle = 1;

function keepHandle(handle, known = null) {
    const id = nextHandle++;
    handles.set(id, { handle, known });
    return id;
}

function kept(id) {
    const h = handles.get(id);
    if (!h) throw new Error("the file is no longer available: use Save As…");
    return h;
}

// `bytes`: an ArrayBuffer or a view. Never fails: without a hash only the size is known.
async function contentsOf(bytes) {
    const size = bytes.byteLength;
    try {
        return { size, hash: new Uint8Array(await crypto.subtle.digest("SHA-256", bytes)).join() };
    } catch (err) {
        console.warn("no SHA-256 of a file:", err);
        return { size, hash: null };
    }
}

// Whether the file of `handle` holds something else than `known`. A file that is gone has
// nothing to lose.
async function changedSince(handle, known) {
    if (!known) return false;
    let file;
    try {
        file = await handle.getFile();
    } catch (err) {
        if (err?.name === "NotFoundError") return false;
        throw err;
    }
    if (file.size !== known.size) return true;
    if (known.hash === null) return false;
    const { hash } = await contentsOf(await file.arrayBuffer());
    return hash !== null && hash !== known.hash;
}

// Run `f` while no other tab of the site is in here.
async function alone(f) {
    if (!navigator.locks) return f();
    return navigator.locks.request("3dmm-rs-save-file", f);
}

export function canSaveInPlace() {
    return typeof globalThis.showSaveFilePicker === "function";
}

export function canOpenInPlace() {
    return typeof globalThis.showOpenFilePicker === "function";
}

// `ext`: one extension without the dot, or several separated by commas.
function pickerTypes(description, ext, mime) {
    const exts = ext.split(",").map((e) => "." + e.trim());
    return [{ description, accept: { [mime || "application/octet-stream"]: exts } }];
}

// Offer `bytes` as a download named `name`.
export function download(bytes, name, mime) {
    const blob = new Blob([new Uint8Array(bytes)], { type: mime || "application/octet-stream" });
    const url = URL.createObjectURL(blob);
    const a = document.createElement("a");
    a.href = url;
    a.download = name;
    a.style.display = "none";
    document.body.append(a);
    a.click();
    a.remove();
    // Long enough for the browser to start the download from it.
    setTimeout(() => URL.revokeObjectURL(url), 60_000);
}

async function write(handle, bytes) {
    const w = await handle.createWritable();
    try {
        await w.write(bytes);
        await w.close();
    } catch (err) {
        await w.abort?.().catch(() => {});
        throw err;
    }
}

// Ask where to save (the save dialog). Resolves to `{ id, name }` (a handle kept for
// `saveTo`), `null` when cancelled, or `{ id: 0 }` when there is no dialog or it may not
// show (no user gesture): the caller downloads instead.
export async function pickSaveFile(name, description, ext, mime) {
    if (!canSaveInPlace()) return { id: 0, name };
    try {
        const handle = await showSaveFilePicker({
            suggestedName: name,
            types: pickerTypes(description, ext, mime),
            id: "mm-" + ext.split(",")[0],
        });
        return { id: keepHandle(handle), name: handle.name };
    } catch (err) {
        if (err?.name === "AbortError") return null;
        if (err?.name === "SecurityError" || err?.name === "NotAllowedError") return { id: 0, name };
        throw err;
    }
}

// Write `bytes` to the file of handle `id`, asking for permission first when the browser
// wants it (a file opened for reading). Resolves to `{ name, changed }`: with `changed`
// nothing was written, as the file isn't what the page last read from it or wrote to it
// (never so with `replace`).
export async function saveTo(id, bytes, replace) {
    const copy = new Uint8Array(bytes);
    const h = kept(id);
    const handle = h.handle;
    if (handle.queryPermission && (await handle.queryPermission({ mode: "readwrite" })) !== "granted") {
        if ((await handle.requestPermission({ mode: "readwrite" })) !== "granted") {
            throw new Error(`no permission to write ${handle.name}`);
        }
    }
    return alone(async () => {
        // First, so that nothing can fail once the file is replaced, nor time pass between
        // the check and the write.
        const known = await contentsOf(copy);
        if (!replace && (await changedSince(handle, h.known))) return { name: handle.name, changed: true };
        await write(handle, copy);
        h.known = known;
        return { name: handle.name, changed: false };
    });
}

// Forget a handle.
export function dropHandle(id) {
    handles.delete(id);
}

// Open a file with the File System Access API's open dialog, keeping its handle so the file
// can be saved in place. Resolves to `{ id, name, bytes }`, or null when cancelled. Fails,
// keeping no handle, when the file can't be read or is larger than `max` bytes.
export async function openWithHandle(description, ext, mime, max) {
    try {
        const [handle] = await showOpenFilePicker({
            types: pickerTypes(description, ext, mime),
            id: "mm-" + ext.split(",")[0],
        });
        if (!handle) return null;
        let whole;
        try {
            whole = await readWhole(handle, max);
        } catch (err) {
            throw new Error(`${handle.name}: ${err?.message ?? err}`);
        }
        const { bytes, known } = whole;
        return { id: keepHandle(handle, known), name: handle.name, bytes };
    } catch (err) {
        if (err?.name === "AbortError") return null;
        throw err;
    }
}

// The bytes of `handle`'s file, and what is known of them.
async function readWhole(handle, max) {
    const tooLarge = (size) => {
        if (size > max) throw new Error(`larger than ${Math.floor(max / 2 ** 20)} MB`);
    };
    const file = await handle.getFile();
    tooLarge(file.size);
    const bytes = new Uint8Array(await file.arrayBuffer());
    tooLarge(bytes.length);
    return { bytes, known: await contentsOf(bytes) };
}

// The file of handle `id` as it is now, as `openWithHandle` resolves to it. On an error the
// handle is forgotten.
export async function readAgain(id, max) {
    const h = kept(id);
    try {
        const { bytes, known } = await readWhole(h.handle, max);
        h.known = known;
        return { id, name: h.handle.name, bytes };
    } catch (err) {
        dropHandle(id);
        throw err;
    }
}

// --- A small key-value store (IndexedDB) ------------------------------------------------
//
// For per-browser conveniences such as an editor's autosave: one database, one object
// store, records `{ bytes, name, time }` by key.

const DB_NAME = "3dmm-rs";
const STORE = "store";
let dbPromise = null;

// The page is being closed (from its `pagehide` until a `pageshow`): no heartbeat then.
let pageClosed = false;
globalThis.addEventListener?.("pagehide", () => { pageClosed = true; }, { capture: true });
globalThis.addEventListener?.("pageshow", () => { pageClosed = false; }, { capture: true });

// Records whose page went are marked closed in localStorage (see `heartbeat`): written at
// once, where an IndexedDB transaction started by a page being unloaded is aborted.
const CLOSED = "3dmm-rs:closed:";
function closedMark(key) {
    try { return globalThis.localStorage?.getItem(CLOSED + key) != null; } catch { return false; }
}
function setClosedMark(key, on) {
    try {
        if (on) globalThis.localStorage?.setItem(CLOSED + key, String(Date.now()));
        else globalThis.localStorage?.removeItem(CLOSED + key);
    } catch { /* no localStorage: pages are told apart by their heartbeats alone */ }
}


function openDb() {
    if (!globalThis.indexedDB) return Promise.reject(new Error("this browser has no IndexedDB"));
    dbPromise ??= new Promise((resolve, reject) => {
        const req = indexedDB.open(DB_NAME, 1);
        req.onupgradeneeded = () => req.result.createObjectStore(STORE);
        req.onsuccess = () => {
            const db = req.result;
            db.onversionchange = () => { db.close(); dbPromise = null; };
            resolve(db);
        };
        req.onerror = () => { dbPromise = null; reject(req.error ?? new Error("IndexedDB failed")); };
        req.onblocked = () => { dbPromise = null; reject(new Error("IndexedDB is blocked by another tab")); };
    });
    return dbPromise;
}

function request(mode, run) {
    return openDb().then(db => new Promise((resolve, reject) => {
        const tx = db.transaction(STORE, mode);
        const req = run(tx.objectStore(STORE));
        let result;
        req.onsuccess = () => { result = req.result; };
        tx.oncomplete = () => resolve(result);
        tx.onerror = () => reject(tx.error ?? req.error ?? new Error("IndexedDB failed"));
        tx.onabort = () => reject(tx.error ?? new Error("IndexedDB: aborted (storage full?)"));
    }));
}

export function storePut(key, bytes, name) {
    const record = { bytes: new Uint8Array(bytes), name, time: Date.now() };
    return request("readwrite", s => s.put(record, key)).then(() => record.time);
}

// The record (`{ bytes, name, time }` when it is one of `storePut`'s: checked by the
// caller) or null.
export async function storeGet(key) {
    const r = await request("readonly", s => s.get(key));
    return r ?? null;
}

// `[{ key, name, time, size }]` for the records whose keys start with `prefix` (`size` -1:
// not a `storePut` record). The bytes stay here.
export async function storeList(prefix) {
    const db = await openDb();
    return new Promise((resolve, reject) => {
        const tx = db.transaction(STORE, "readonly");
        const out = [];
        const req = tx.objectStore(STORE).openCursor(IDBKeyRange.bound(prefix, prefix + "\uffff"));
        req.onsuccess = () => {
            const c = req.result;
            if (!c) return;
            const v = c.value;
            const ok = v && v.bytes instanceof Uint8Array;
            out.push({
                key: String(c.key),
                name: typeof v?.name === "string" ? v.name : "",
                time: Number(v?.time) || 0,
                size: ok ? v.bytes.length : -1,
                done: !!v?.done,
                closed: closedMark(String(c.key)),
            });
            c.continue();
        };
        tx.oncomplete = () => resolve(out);
        tx.onerror = () => reject(tx.error ?? req.error ?? new Error("IndexedDB failed"));
        tx.onabort = () => reject(tx.error ?? new Error("IndexedDB: aborted"));
    });
}

// Mark the record under `key` done (or not): resolves to whether there was one.
export async function storeMarkDone(key, done) {
    const db = await openDb();
    return new Promise((resolve, reject) => {
        const tx = db.transaction(STORE, "readwrite");
        const s = tx.objectStore(STORE);
        let found = false;
        const get = s.get(key);
        get.onsuccess = () => {
            const r = get.result;
            if (r && typeof r === "object") {
                found = true;
                r.done = !!done;
                s.put(r, key);
            }
        };
        tx.oncomplete = () => resolve(found);
        tx.onerror = () => reject(tx.error ?? new Error("IndexedDB failed"));
        tx.onabort = () => reject(tx.error ?? new Error("IndexedDB: aborted"));
    });
}

export function storeDelete(key) {
    return request("readwrite", s => s.delete(key)).then(() => { setClosedMark(key, false); return true; });
}

// Delete the record under `key` (and the heartbeat under `beatKey`) unless the record's or
// the heartbeat's time is `since` or later: its page may be alive. Times after `until`
// have no say (the clock was put back since), nor any of a record marked closed (its page
// went). Resolves to whether the record is gone.
export async function storeDeleteStale(key, beatKey, since, until) {
    const closed = closedMark(key);
    const db = await openDb();
    return new Promise((resolve, reject) => {
        const tx = db.transaction(STORE, "readwrite");
        const s = tx.objectStore(STORE);
        let gone = false;
        const rec = s.get(key);
        const beat = s.get(beatKey);
        // Requests of a transaction complete in order: the record's is done here.
        beat.onsuccess = () => {
            const time = v => {
                const t = Number(v?.time) || 0;
                return t > until ? -Infinity : t;
            };
            if (closed || Math.max(time(rec.result), time(beat.result)) < since) {
                s.delete(key);
                s.delete(beatKey);
                gone = true;
            } else {
                gone = rec.result === undefined;
            }
        };
        tx.oncomplete = () => {
            if (gone) setClosedMark(key, false);
            resolve(gone);
        };
        tx.onerror = () => reject(tx.error ?? new Error("IndexedDB failed"));
        tx.onabort = () => reject(tx.error ?? new Error("IndexedDB: aborted"));
    });
}

// A heartbeat, for telling live pages without Web Locks: `{ time }` under `key` now, every
// `ms` and whenever the page is shown again; after each, `f(found, null)` with whether the
// store has a record under `watch`, or `f(false, error)` when the heartbeat could not be
// written. When the page is being closed (`pagehide`) the record under `watch` is marked
// closed (`storeList`'s `closed`) and the heartbeat deleted: other pages need not wait
// for the heartbeat to grow old. A page shown again from the back-forward cache unmarks
// it. Lives as long as the page.
export function heartbeat(key, watch, ms, f) {
    const call = (found, error) => {
        try { f(found, error); } catch (err) { console.error(err); }
    };
    const beat = () => {
        if (pageClosed) return;
        setClosedMark(watch, false);
        openDb().then(db => new Promise((resolve, reject) => {
            const tx = db.transaction(STORE, "readwrite");
            const s = tx.objectStore(STORE);
            s.put({ time: Date.now() }, key);
            const count = s.count(watch);
            tx.oncomplete = () => resolve(count.result > 0);
            tx.onerror = () => reject(tx.error ?? new Error("IndexedDB failed"));
            tx.onabort = () => reject(tx.error ?? new Error("IndexedDB: aborted (storage full?)"));
        })).then(found => call(found, null), err => {
            call(false, String(err?.message ?? err ?? "IndexedDB failed"));
        });
    };
    beat();
    setInterval(beat, ms);
    globalThis.addEventListener?.("visibilitychange", () => {
        if (document.visibilityState === "visible") beat();
    }, { capture: true });
    globalThis.addEventListener?.("pagehide", () => {
        setClosedMark(watch, true);
        // Best effort: a page being unloaded may not get to delete it.
        request("readwrite", s => s.delete(key)).catch(() => {});
    }, { capture: true });
    globalThis.addEventListener?.("pageshow", event => { if (event.persisted) beat(); }, { capture: true });
}

// Resolve after `ms` milliseconds.
export function sleep(ms) {
    return new Promise(resolve => setTimeout(resolve, ms));
}

// --- Tabs -------------------------------------------------------------------------------
//
// Web Locks (every current browser) tell this page's records from those of pages that are
// gone: a page holds a lock named after its record for as long as it lives.

export function sessionId() {
    try {
        return crypto.randomUUID();
    } catch {
        return Date.now().toString(36) + "-" + Math.random().toString(36).slice(2);
    }
}

const releasers = new Map();

// Take the lock `name` if nobody holds it, keeping it until `lockRelease` or the page goes.
// Resolves to whether this page holds it (false without Web Locks).
export function lockHold(name) {
    const locks = globalThis.navigator?.locks;
    if (typeof locks?.request !== "function") return Promise.resolve(false);
    if (releasers.has(name)) return Promise.resolve(true);
    return new Promise(resolve => {
        locks.request(name, { ifAvailable: true }, lock => {
            if (!lock) {
                resolve(false);
                return undefined;
            }
            return new Promise(release => {
                releasers.set(name, release);
                resolve(true);
            });
        }).catch(() => resolve(false));
    });
}

export function lockRelease(name) {
    const release = releasers.get(name);
    releasers.delete(name);
    release?.();
}

// The names of the locks held or waited for by any page of this site, or null without Web
// Locks.
export async function locksHeld() {
    const locks = globalThis.navigator?.locks;
    if (typeof locks?.query !== "function") return null;
    try {
        const s = await locks.query();
        return [...(s.held ?? []), ...(s.pending ?? [])].map(l => l.name);
    } catch {
        return null;
    }
}

// --- Page lifecycle ---------------------------------------------------------------------

// Call `f(leaving)` whenever the page is hidden: another tab or a minimised window
// (`visibilitychange` to hidden: false), closing or navigating away (`pagehide`: true). The
// listeners are on the window in the capture phase, so they run before any the app's
// toolkit put on the document.
export function onPageHidden(f) {
    const fire = leaving => {
        try { f(leaving); } catch (err) { console.error(err); }
    };
    globalThis.addEventListener?.("visibilitychange", () => {
        if (document.visibilityState === "hidden") fire(false);
    }, { capture: true });
    globalThis.addEventListener?.("pagehide", () => fire(true), { capture: true });
}

// Whether leaving the page (closing the tab, reloading, navigating away) should ask first.
let warnOnLeave = false;
globalThis.addEventListener?.("beforeunload", event => {
    if (!warnOnLeave) return;
    event.preventDefault();
    event.returnValue = "";
});

export function setLeaveWarning(on) {
    warnOnLeave = !!on;
}

// --- Framebuffer views over Rune's CPU canvas -------------------------------------------
//
// Where the browser offers neither WebGPU nor WebGL2 on a real GPU, Rune paints the whole
// page on the CPU, every pixel of an image in wasm: a movie picture scaled up to a large
// stage costs tens of milliseconds per frame (100+ at 2x DPI). A view that allows it shows
// its frames in a canvas of its own instead, laid over its place in the page
// (`mm_gui::FramebufferView`). It takes no input (`pointer-events: none`): the stage under
// it, which Rune draws empty, keeps it.
//
// The canvas has one pixel per device pixel, and the frame is scaled into it here as Rune
// draws it: over the device pixels between the image's rounded edges, each pixel showing
// the texel under its centre (nearest neighbour), or bilinear for a linear filter
// (`drawImage` with smoothing). Letting the browser scale a frame-sized canvas with CSS
// `image-rendering: pixelated` would not do: at a fractional scale (544 → 816 device
// pixels) it may scale by a whole factor, then smooth the rest, making colours the frame
// doesn't have, and it lands texel edges on other pixels than Rune.

// Whether Rune draws the page on its CPU canvas right now.
export function cpuCanvas() {
    return !!globalThis.document?.querySelector("canvas[data-rune-cpu]");
}

const overlays = new Map();

function overlay(id) {
    let o = overlays.get(id);
    if (!o) {
        const canvas = document.createElement("canvas");
        canvas.dataset.mmStage = String(id);
        canvas.setAttribute("aria-hidden", "true");
        canvas.width = canvas.height = 0;
        canvas.style.cssText = "position:fixed;left:0;top:0;width:0;height:0;" +
            "pointer-events:none;z-index:1;display:none";
        // Right after Rune's canvas: above it, below anything later in the page.
        const rune = document.querySelector("canvas[data-rune-canvas]");
        if (rune) rune.after(canvas); else document.body.append(canvas);
        o = {
            canvas, ctx: canvas.getContext("2d"),
            // The image's device rectangle relative to the canvas: [x, y, w, h].
            at: [0, 0, 0, 0], smooth: false, seen: false, clip: "",
            // The frame (`frame`, an ImageData) and, for the linear filter, a canvas of it.
            frame: null, src: null,
            // Nearest neighbour, for this frame size and place: the texel column and row of
            // each canvas column and row (-1 outside the image), and the scaled picture.
            out: null, cols: null, rows: null, mapped: "",
        };
        overlays.set(id, o);
    }
    return o;
}

// Draws the frame on the visible canvas.
function blit(o) {
    const { canvas, ctx, frame } = o;
    const [ax, ay, aw, ah] = o.at;
    if (!frame || canvas.width === 0 || canvas.height === 0 || aw <= 0 || ah <= 0) return;
    if (o.smooth) {
        if (!o.src) o.src = document.createElement("canvas");
        if (o.src.width !== frame.width || o.src.height !== frame.height) {
            o.src.width = frame.width;
            o.src.height = frame.height;
        }
        o.src.getContext("2d").putImageData(frame, 0, 0);
        ctx.clearRect(0, 0, canvas.width, canvas.height);
        ctx.imageSmoothingEnabled = true;
        ctx.imageSmoothingQuality = "low";
        ctx.drawImage(o.src, ax, ay, aw, ah);
        return;
    }
    const cw = canvas.width, ch = canvas.height;
    const key = `${cw} ${ch} ${o.at} ${frame.width} ${frame.height}`;
    if (o.mapped !== key) {
        // The texel under each pixel centre, as Rune samples it.
        const map = (n, a, span, texels) => {
            const m = new Int32Array(n);
            for (let i = 0; i < n; i++) {
                const t = Math.floor((i + 0.5 - a) * texels / span);
                m[i] = i < a || i >= a + span ? -1 : Math.min(texels - 1, Math.max(0, t));
            }
            return m;
        };
        o.cols = map(cw, ax, aw, frame.width);
        o.rows = map(ch, ay, ah, frame.height);
        o.out = new ImageData(cw, ch);
        o.mapped = key;
    }
    const src = new Uint32Array(frame.data.buffer);
    const out = new Uint32Array(o.out.data.buffer);
    const { cols, rows } = o;
    const fw = frame.width;
    for (let y = 0; y < ch; y++) {
        const sy = rows[y], row = y * cw;
        if (sy < 0) {
            out.fill(0, row, row + cw);
        } else if (y > 0 && sy === rows[y - 1]) {
            // The same texel row as the row above: a copy.
            out.copyWithin(row, row - cw, row);
        } else {
            const from = sy * fw;
            for (let x = 0; x < cw; x++) {
                const sx = cols[x];
                out[row + x] = sx < 0 ? 0 : src[from + sx];
            }
        }
    }
    ctx.putImageData(o.out, 0, 0);
}

// A view build starts: overlays not placed during it are hidden at its end.
export function overlaysBegin() {
    for (const o of overlays.values()) o.seen = false;
}

export function overlaysEnd() {
    for (const o of overlays.values()) {
        if (!o.seen) o.canvas.style.display = "none";
    }
}

// Rune left its CPU canvas (its GPU surface is up) while overlays still show: hides them
// and returns true, so the views are rebuilt to draw their frames through Rune again.
// Checked every poll, since a paused view presents nothing that would notice.
export function overlaysStale() {
    let shown = false;
    for (const o of overlays.values()) shown ||= o.canvas.style.display !== "none";
    if (!shown || cpuCanvas()) return false;
    for (const o of overlays.values()) o.canvas.style.display = "none";
    return true;
}

// A view's overlay is no longer needed (the view was dropped).
export function overlayRemove(id) {
    overlays.get(id)?.canvas.remove();
    overlays.delete(id);
}

// Show overlay `id` over the rectangle `x, y, w, h` (CSS pixels, relative to Rune's canvas),
// leaving `holes` (a Float32Array of `x, y, w, h` rectangles, same coordinates) uncovered:
// elements Rune draws over the view (a menu, full-screen controls) show through them.
export function overlayPlace(id, x, y, w, h, smooth, holes) {
    const o = overlay(id);
    o.seen = true;
    const at = document.querySelector("canvas[data-rune-canvas]")?.getBoundingClientRect();
    // Rune draws the image over the device pixels between its rounded edges, stretched.
    const dpr = globalThis.devicePixelRatio || 1;
    const dev = v => Math.round(v * dpr);
    const xa = dev((at?.left ?? 0) + x), ya = dev((at?.top ?? 0) + y);
    const xb = dev((at?.left ?? 0) + x + w), yb = dev((at?.top ?? 0) + y + h);
    // The canvas's edges are whole CSS pixels that are also whole device pixels (browsers
    // may put a fractional CSS edge on another device pixel than asked, or stretch the
    // canvas by a pixel), with one canvas pixel per device pixel; the image goes at its
    // device offset inside, and the canvas around it stays transparent.
    const aligned = (v, step) => {
        for (let c = step < 0 ? Math.floor(v / dpr) : Math.ceil(v / dpr), k = 0; k < 32; c += step, k++) {
            if (Math.abs(c * dpr - Math.round(c * dpr)) < 1e-6) return Math.round(c * dpr);
        }
        return v;
    };
    const x0 = aligned(xa, -1), y0 = aligned(ya, -1);
    const cw = Math.max(0, aligned(xb, 1) - x0), ch = Math.max(0, aligned(yb, 1) - y0);
    const s = o.canvas.style;
    s.left = `${x0 / dpr}px`;
    s.top = `${y0 / dpr}px`;
    s.width = `${cw / dpr}px`;
    s.height = `${ch / dpr}px`;
    s.display = "";
    // The holes, in the canvas's own CSS pixels, cut out of its box (even-odd: the holes
    // must not overlap, or an overlap would be covered again; the caller makes them
    // disjoint).
    let clip = "";
    if (holes && holes.length >= 4) {
        const ox = x0 / dpr - (at?.left ?? 0), oy = y0 / dpr - (at?.top ?? 0);
        const n = v => Math.round(v * 100) / 100;
        clip = `M0 0H${n(cw / dpr)}V${n(ch / dpr)}H0Z`;
        for (let i = 0; i + 3 < holes.length; i += 4) {
            const hx = holes[i] - ox, hy = holes[i + 1] - oy;
            clip += `M${n(hx)} ${n(hy)}h${n(holes[i + 2])}v${n(holes[i + 3])}h${n(-holes[i + 2])}Z`;
        }
        clip = `path(evenodd, "${clip}")`;
    }
    if (o.clip !== clip) {
        o.clip = clip;
        s.clipPath = clip;
    }
    const place = [xa - x0, ya - y0, xb - xa, yb - ya];
    const moved = place.some((v, i) => v !== o.at[i]);
    const resized = o.canvas.width !== cw || o.canvas.height !== ch;
    if (resized) {
        o.canvas.width = cw;
        o.canvas.height = ch;
    }
    if (resized || moved || o.smooth !== !!smooth) {
        o.at = place;
        o.smooth = !!smooth;
        blit(o);
    }
}

// Put a frame (`width * height * 4` RGBA bytes, a view of wasm memory) on overlay `id`
// (copied into an ImageData in the JS heap first: wasm-backed ones are far slower).
export function overlayPut(id, width, height, rgba) {
    const o = overlay(id);
    if (width === 0 || height === 0) {
        o.frame = null;
        return;
    }
    if (o.frame?.width !== width || o.frame?.height !== height) o.frame = new ImageData(width, height);
    o.frame.data.set(rgba);
    blit(o);
}

// --- Full screen ---------------------------------------------------------------------
//
// The whole page goes full screen (not Rune's canvas, which winit would pick): the stage
// overlay canvas beside it must stay visible. Esc is the browser's own way out.

let fullscreenFlips = 0;
globalThis.document?.addEventListener?.("fullscreenchange", () => { fullscreenFlips++; });
globalThis.document?.addEventListener?.("webkitfullscreenchange", () => { fullscreenFlips++; });

export function isFullscreen() {
    const d = globalThis.document;
    return !!(d?.fullscreenElement || d?.webkitFullscreenElement);
}

// Whether the browser lets the page go full screen (iPhone Safari doesn't).
export function fullscreenAvailable() {
    const d = globalThis.document;
    return !!(d?.fullscreenEnabled || d?.webkitFullscreenEnabled);
}

// How many times the page entered or left full screen (the app compares).
export function fullscreenFlipCount() {
    return fullscreenFlips;
}

// Resolves to whether the page is now as asked: false when the browser refused (no user
// gesture, an iframe without allowfullscreen, a policy) or has no Fullscreen API.
export function setFullscreen(on) {
    const d = globalThis.document;
    if (!d) return Promise.resolve(false);
    const settled = p => (p && typeof p.then === "function")
        ? p.then(() => isFullscreen() === on, () => false)
        // Old WebKit returns nothing: look once the change had a moment to happen.
        : new Promise(r => setTimeout(() => r(isFullscreen() === on), 250));
    try {
        if (on && !isFullscreen()) {
            const e = d.documentElement;
            const go = e.requestFullscreen || e.webkitRequestFullscreen;
            if (!go) return Promise.resolve(false);
            return settled(go.call(e, { navigationUI: "hide" }));
        } else if (!on && isFullscreen()) {
            const go = d.exitFullscreen || d.webkitExitFullscreen;
            if (!go) return Promise.resolve(false);
            return settled(go.call(d));
        }
        return Promise.resolve(true);
    } catch {
        return Promise.resolve(false);
    }
}

// --- Small per-browser preferences (localStorage) --------------------------------------
//
// Storage can be missing or throw (private windows, blocked site data, sandboxed frames):
// reads then give nothing and writes are dropped.

export function prefGet(key) {
    try {
        return globalThis.localStorage?.getItem(key) ?? undefined;
    } catch {
        return undefined;
    }
}

export function prefSet(key, value) {
    try {
        globalThis.localStorage?.setItem(key, value);
    } catch {
        // Full, or not allowed: not remembered.
    }
}

// --- Dropping a file on the page ---------------------------------------------------------
//
// `f(name, file)` gets the first file dropped anywhere on the page (as it arrives: reading
// it is up to `f`). Rune's canvas would
// refuse the drop (it takes drops only into a focused text field), so these listeners run
// first, in the capture phase, and keep file drags from it.

let dropTarget = null;

export function onDropFile(f) {
    const first = dropTarget === null;
    dropTarget = f;
    if (!first) return;
    const files = e => e.dataTransfer?.types && Array.from(e.dataTransfer.types).includes("Files");
    globalThis.addEventListener?.("dragover", e => {
        if (!files(e)) return;
        e.preventDefault();
        e.stopImmediatePropagation();
        e.dataTransfer.dropEffect = "copy";
    }, { capture: true });
    globalThis.addEventListener?.("drop", e => {
        if (!files(e)) return;
        e.preventDefault();
        e.stopImmediatePropagation();
        const file = e.dataTransfer.files?.[0];
        if (file && dropTarget) dropTarget(file.name, file);
    }, { capture: true });
}
