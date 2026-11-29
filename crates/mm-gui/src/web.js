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

function onGesture() {
    activated = true;
    for (const ref of contexts) {
        const ctx = ref.deref();
        if (ctx && ctx.state === "suspended") ctx.resume().catch(() => {});
    }
}
for (const type of ["pointerdown", "pointerup", "keydown", "touchend", "click"]) {
    globalThis.addEventListener?.(type, onGesture, { capture: true, passive: true });
}

export function userActivated() {
    return activated || !!globalThis.navigator?.userActivation?.hasBeenActive;
}

// "running", "suspended", "closed", or "none" (no AudioContext yet).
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

async function readBody(response, onProgress) {
    const total = Number(response.headers.get("content-length")) || 0;
    if (!response.body?.getReader) {
        const bytes = new Uint8Array(await response.arrayBuffer());
        onProgress?.(bytes.length, total || bytes.length);
        return bytes;
    }
    const reader = response.body.getReader();
    const chunks = [];
    let loaded = 0;
    for (;;) {
        const { done, value } = await reader.read();
        if (done) break;
        chunks.push(value);
        loaded += value.length;
        onProgress?.(loaded, total);
    }
    const bytes = new Uint8Array(loaded);
    let at = 0;
    for (const c of chunks) {
        bytes.set(c, at);
        at += c.length;
    }
    return bytes;
}

// Fetch `url` as bytes, reporting `onProgress(loaded, total)` (total 0 when unknown). With a
// cache name, an answer kept in that Cache Storage cache is used instead, and a fresh one is
// kept there. Resolves to `{ bytes, cached }`.
export async function fetchBytes(url, cacheName, onProgress) {
    let cache = null;
    if (cacheName && hasCacheStorage()) {
        try {
            cache = await caches.open(cacheName);
            const hit = await cache.match(url);
            if (hit) return { bytes: await readBody(hit, onProgress), cached: true };
        } catch {
            cache = null;
        }
    }
    const response = await fetch(url);
    if (!response.ok) throw new Error(`${url}: HTTP ${response.status} ${response.statusText}`);
    const bytes = await readBody(response, onProgress);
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

// --- Folders -------------------------------------------------------------------------

// Let the user pick a folder (`<input type="file" webkitdirectory>`, in every current
// browser) and read the files `want(path)` accepts. Resolves to an array of
// `[relativePath, Uint8Array]`, or null when cancelled. `onProgress(done, total)` counts files.
export function pickFolder(want, onProgress) {
    return new Promise((resolve, reject) => {
        const input = document.createElement("input");
        input.type = "file";
        input.webkitdirectory = true;
        input.multiple = true;
        input.style.cssText = "position:fixed;left:-9999px;top:-9999px;width:1px;height:1px;opacity:0;";
        document.body.append(input);
        let settled = false;
        let focusTimer = 0;
        const done = (value, error) => {
            if (settled) return;
            settled = true;
            clearTimeout(focusTimer);
            globalThis.removeEventListener("focus", onFocus);
            input.remove();
            if (error) reject(error);
            else resolve(value);
        };
        // Older browsers fire no "cancel": a focus return without files is one.
        const onFocus = () => {
            clearTimeout(focusTimer);
            focusTimer = setTimeout(() => {
                if (!input.files?.length) done(null);
            }, 1000);
        };
        input.addEventListener("cancel", () => done(null));
        input.addEventListener("change", async () => {
            if (settled) return;
            settled = true;
            clearTimeout(focusTimer);
            globalThis.removeEventListener("focus", onFocus);
            try {
                const files = [...(input.files ?? [])]
                    .map(f => [f.webkitRelativePath || f.name, f])
                    .filter(([path]) => want(path));
                const out = [];
                let n = 0;
                for (const [path, f] of files) {
                    out.push([path, new Uint8Array(await f.arrayBuffer())]);
                    onProgress?.(++n, files.length);
                }
                input.remove();
                resolve(out);
            } catch (err) {
                input.remove();
                reject(err);
            }
        });
        globalThis.addEventListener("focus", onFocus);
        try {
            input.click();
        } catch (err) {
            done(null, err);
        }
    });
}

// Yield to the browser (one macrotask), so a long job split into steps lets frames through.
export function nextTask() {
    return new Promise(resolve => setTimeout(resolve, 0));
}
