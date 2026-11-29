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

export function resolveUrl(rel) {
    return new URL(rel, globalThis.document?.baseURI ?? globalThis.location?.href).href;
}

export function hasCacheStorage() {
    return typeof globalThis.caches?.open === "function";
}

// --- Downloads -----------------------------------------------------------------------

// Read a response's body into one buffer: `expected` bytes long when given (> 0), so the
// body is not held twice (chunks and their concatenation); a body longer than that is an
// error as soon as it gets there.
async function readBody(response, onProgress, expected) {
    const header = Number(response.headers.get("content-length")) || 0;
    const total = expected > 0 ? expected : header;
    if (!response.body?.getReader) {
        const bytes = new Uint8Array(await response.arrayBuffer());
        onProgress?.(bytes.length, total || bytes.length);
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
        onProgress?.(loaded, total);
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
// taken from a stale HTTP cache. Resolves to `{ bytes, cached }`.
export async function fetchBytes(url, cacheName, size, sha256, onProgress) {
    let cache = null;
    if (cacheName && hasCacheStorage()) {
        try {
            cache = await caches.open(cacheName);
            const hit = await cache.match(url);
            if (hit) {
                const bytes = await readBody(hit, onProgress, size);
                if (!(await mismatch(bytes, size, sha256))) return { bytes, cached: true };
                await cache.delete(url);
            }
        } catch {
            if (cache) await cache.delete(url).catch(() => {});
        }
    }
    const response = await fetch(url, { cache: "no-cache" });
    if (!response.ok) throw new Error(`${url}: HTTP ${response.status} ${response.statusText}`);
    const bytes = await readBody(response, onProgress, size);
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
