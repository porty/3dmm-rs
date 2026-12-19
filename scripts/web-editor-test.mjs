// Headless Chromium checks of the web editor's autosave, saving and sound previews
// (docs/edit.md, "In a browser"). Usage:
//
//   BASE=http://localhost:8000/ node scripts/web-editor-test.mjs [cap hidden tabs invalid open save download race restorefail nolocks closed future beatfail rescan saverace replaced reopen reading digest conflict empty preview mp3 text3d action time tracks transform]
//
// BASE is the site's root (a local `scripts/web-site.sh` build served over HTTP, or the
// deployed site; `preview` needs its `--soundfont`); with no names every check runs (about eight minutes; `rescan` waits three). Needs
// `playwright-core` (PLAYWRIGHT: its module path or name) and a Chromium (CHROMIUM: its
// executable, default /usr/bin/chromium). Exits non-zero if a check fails.

const BASE = process.env.BASE || 'http://localhost:8000/';

async function launch() {
  const { chromium } = await import(process.env.PLAYWRIGHT || 'playwright-core');
  return chromium.launch({
    executablePath: process.env.CHROMIUM || '/usr/bin/chromium',
    headless: true,
    args: ['--mute-audio', '--disable-audio-output'],
  });
}
async function open(ctx, query = '', init) {
  const page = await ctx.newPage({ viewport: { width: 1400, height: 860 } });
  page.on('console', m => { if (m.type() === 'error') console.log('  CONSOLE', m.text().slice(0, 300)); });
  page.on('pageerror', e => console.log('  PAGEERROR', String(e).slice(0, 400)));
  if (init) await page.addInitScript(init);
  await page.goto(BASE + 'editor/' + query);
  await page.waitForSelector('canvas[data-rune-canvas]', { timeout: 60000 });
  return page;
}
async function text(page) {
  return page.evaluate(() => [...document.querySelectorAll('[data-rune-a11y] *')].map(e => (e.getAttribute('aria-label') || '').trim() || (e.children.length ? '' : (e.textContent || '').trim())).filter(Boolean).join(' | '));
}
async function waitText(page, re, ms = 60000) {
  const t0 = Date.now();
  for (;;) {
    const t = await text(page);
    if (re.test(t)) return t;
    if (Date.now() - t0 > ms) throw new Error(`timeout waiting for ${re}: ${t.slice(0, 1500)}`);
    await page.waitForTimeout(200);
  }
}
// The File menu's items (the toolbar's File button opens it), by the names the checks use.
const FILE_ITEMS = { 'New': 'New movie', 'Samples…': 'Sample movies…', 'Open…': 'Open…', 'Save': 'Save', 'Save…': 'Save…', 'Save As…': 'Save As…' };
function roles(page, name) {
  const opts = typeof name === 'string' ? { name, exact: true } : { name };
  return page.getByRole('button', opts).or(page.getByRole('menuitem', opts));
}
const FILE_MENU = 'New, open and save movies';
async function click(page, name) {
  if ((await roles(page, name).count()) === 0 && (typeof name !== 'string' || FILE_ITEMS[name])) {
    await page.getByRole('button', { name: FILE_MENU, exact: true }).first().click({ force: true });
    await page.waitForTimeout(300);
    if (typeof name === 'string') name = FILE_ITEMS[name];
  }
  await roles(page, name).first().click({ force: true });
}
async function has(page, name) {
  if ((await roles(page, name).count()) > 0) return true;
  if (typeof name !== 'string' || !FILE_ITEMS[name]) return false;
  // Look in the File menu, then close it.
  await page.getByRole('button', { name: FILE_MENU, exact: true }).first().click({ force: true });
  await page.waitForTimeout(300);
  const found = (await roles(page, FILE_ITEMS[name]).count()) > 0;
  await page.keyboard.press('Escape');
  await page.waitForTimeout(200);
  return found;
}
// Keys go to the canvas.
async function key(page, k) {
  await page.keyboard.press(k);
}
async function records(page) {
  return page.evaluate(() => new Promise((res, rej) => {
    const r = indexedDB.open('3dmm-rs', 1);
    r.onupgradeneeded = () => r.result.createObjectStore('store');
    r.onsuccess = () => {
      const db = r.result;
      const tx = db.transaction('store', 'readonly');
      const out = [];
      const c = tx.objectStore('store').openCursor();
      c.onsuccess = () => { const cur = c.result; if (!cur) return; out.push({ key: cur.key, name: cur.value?.name, size: cur.value?.bytes?.length, time: cur.value?.time, done: !!cur.value?.done }); cur.continue(); };
      tx.oncomplete = () => { db.close(); res(out); };
      tx.onerror = () => rej(tx.error);
    };
    r.onerror = () => rej(r.error);
  }));
}
async function leaveWarning(page) {
  return page.evaluate(() => { const e = new Event('beforeunload', { cancelable: true }); window.dispatchEvent(e); return e.defaultPrevented; });
}
function check(cond, msg) {
  if (!cond) { console.log('FAIL:', msg); process.exitCode = 1; } else console.log('ok:', msg);
}
const which = process.argv.slice(2);
const want = n => which.length === 0 || which.includes(n);
const b = await launch();
const sleep = ms => new Promise(r => setTimeout(r, ms));

// A press on the timeline's head, beside the scene's name, where there is nothing: the keys
// are the editor's from there on.
async function focus(p) { await p.mouse.click(700, 500); }
async function loaded(p) { await waitText(p, /Opened JUNGLE/i, 120000); await focus(p); }
async function edit(p) { await p.keyboard.press('+'); }
const mine = recs => recs.filter(r => String(r.key).startsWith('editor-autosave'));
// Put records into the store as a page that is gone left them: `[key, name, ageMs]`, the
// bytes those of the sample JUNGLE; `beats`: heartbeats `[key, ageMs]`.
async function plant(page, recs, beats = []) {
  await page.evaluate(([recs, beats]) => fetch('../data/samples/JUNGLE.3MM').then(r => r.arrayBuffer()).then(buf => new Promise((res, rej) => {
    const r = indexedDB.open('3dmm-rs', 1);
    r.onupgradeneeded = () => r.result.createObjectStore('store');
    r.onsuccess = () => {
      const tx = r.result.transaction('store', 'readwrite');
      for (const [key, name, age] of recs) tx.objectStore('store').put({ bytes: new Uint8Array(buf), name, time: Date.now() - age }, key);
      for (const [key, age] of beats) tx.objectStore('store').put({ time: Date.now() - age }, key);
      tx.oncomplete = () => { r.result.close(); res(); };
      tx.onerror = () => rej(tx.error);
    };
  })), [recs, beats]);
}
async function dropRecord(page, key) {
  await page.evaluate(key => new Promise((res, rej) => {
    const r = indexedDB.open('3dmm-rs', 1);
    r.onsuccess = () => {
      const tx = r.result.transaction('store', 'readwrite');
      tx.objectStore('store').delete(key);
      tx.oncomplete = () => { r.result.close(); res(); };
      tx.onerror = () => rej(tx.error);
    };
  }), key);
}

// The picture in `clip`, once it stays as it is. Only these prove what is drawn: the
// labels are the document's.
async function still(page, clip) {
  let last = await page.screenshot({ clip });
  for (let i = 0; i < 40; i++) {
    await sleep(250);
    const now = await page.screenshot({ clip });
    if (now.equals(last)) return now;
    last = now;
  }
  throw new Error('the picture never settles');
}
// Text typed, another and the first again: the first picture must come back, and the
// other one not be it, so what is drawn is the letters'.
async function drawsLetters(page, clip, type, [first, other]) {
  await type(first);
  const a = await still(page, clip);
  await type(other);
  const o = await still(page, clip);
  await type(first);
  return { changes: !o.equals(a), same: (await still(page, clip)).equals(a) };
}

// Item 8: the 30 s cap counts from the first change, before any store.
if (want('cap')) {
  console.log('== cap');
  const ctx = await b.newContext();
  const p = await open(ctx, '?movie=JUNGLE');
  await loaded(p);
  const t0 = Date.now();
  let first = null;
  while (Date.now() - t0 < 36000) {
    await edit(p);
    await sleep(1000);
    if (!first && mine(await records(p)).length) first = (Date.now() - t0) / 1000;
  }
  console.log('  first record after', first, 's');
  check(first && first >= 28 && first <= 33, 'changes every second are autosaved ~30 s after the first');
  await ctx.close();
}

// Item 7: the page-hidden autosave starts within the event's task (microtasks only).
if (want('hidden')) {
  console.log('== hidden');
  const ctx = await b.newContext();
  const p = await open(ctx, '?movie=JUNGLE');
  await loaded(p);
  await p.evaluate(() => {
    const put = IDBObjectStore.prototype.put;
    window.__puts = 0;
    IDBObjectStore.prototype.put = function (...a) { window.__puts++; return put.apply(this, a); };
  });
  await edit(p);
  await sleep(300);
  check(await leaveWarning(p), 'leaving asks before the change is autosaved');
  const n = await p.evaluate(async () => {
    const before = window.__puts;
    Object.defineProperty(document, 'visibilityState', { configurable: true, get: () => 'hidden' });
    Object.defineProperty(document, 'hidden', { configurable: true, get: () => true });
    document.dispatchEvent(new Event('visibilitychange'));
    for (let i = 0; i < 500; i++) await Promise.resolve();
    const n = window.__puts - before;
    delete document.visibilityState; delete document.hidden;
    document.dispatchEvent(new Event('visibilitychange'));
    return n;
  });
  check(n === 1, `hiding the page puts the record within the same task (${n} puts, no timers or frames)`);
  await sleep(500);
  check(mine(await records(p)).length === 1, 'the record is there');
  check(!(await leaveWarning(p)), 'no leave warning once autosaved');
  await ctx.close();
}

// Items 3 and 4: per-tab records, live tabs' records never offered, restore asks first.
if (want('tabs')) {
  console.log('== tabs');
  const ctx = await b.newContext();
  const a = await open(ctx, '?movie=JUNGLE');
  await loaded(a);
  await edit(a); await edit(a);
  await sleep(3000);
  const recA = mine(await records(a));
  check(recA.length === 1, 'tab A has a record');
  const bp = await open(ctx, '?movie=JUNGLE');
  await loaded(bp);
  await sleep(2500);
  check(!(await has(bp, 'Restore')), 'tab B is not offered live tab A\'s record');
  check(mine(await records(bp)).some(r => r.key === recA[0].key), 'tab B did not delete A\'s record');
  await a.close();
  await sleep(500);
  const c = await open(ctx, '?movie=JUNGLE');
  await loaded(c);
  await waitText(c, /Unsaved changes to JUNGLE.3mm were kept/, 10000);
  check(true, 'tab C (opened after A closed) offers A\'s record');
  const d = await open(ctx, '?movie=JUNGLE');
  await loaded(d);
  await sleep(2000);
  check(!(await has(d, 'Restore')), 'tab D is not offered the record C has claimed');
  await d.close();
  // Restore with unsaved changes asks first.
  await focus(c);
  await edit(c);
  await sleep(300);
  await click(c, 'Restore');
  await waitText(c, /before restoring/, 5000);
  check(true, 'Restore with unsaved changes asks first');
  await click(c, 'Cancel');
  await sleep(500);
  let t = await text(c);
  check(/frame 2 \(1–2\)/.test(t) && /Restore/.test(t), 'Cancel keeps the movie and the offer');
  // Autosaving goes on while the offer is up.
  await sleep(3000);
  const ownC = mine(await records(c)).filter(r => r.key !== recA[0].key);
  check(ownC.length === 1, 'tab C autosaves its own changes while the offer is up');
  await click(c, 'Restore');
  await waitText(c, /before restoring/, 5000);
  await click(c, "Don't Save, Restore");
  await waitText(c, /Restored JUNGLE.3mm/, 10000);
  t = await text(c);
  check(/\(1–3\)/.test(t), 'the restored movie has A\'s two extra frames');
  await sleep(3000);
  const after = mine(await records(c));
  check(!after.some(r => r.key === recA[0].key), 'A\'s record went once C kept the restored movie');
  check(after.length === 1 && after[0].key === ownC[0].key, 'C\'s own record has it');
  await ctx.close();
}

// Item 9: unreadable and oversized records are offered for discarding only.
if (want('invalid')) {
  console.log('== invalid');
  const ctx = await b.newContext();
  const p = await open(ctx);
  await p.evaluate(() => new Promise((res, rej) => {
    const r = indexedDB.open('3dmm-rs', 1);
    r.onupgradeneeded = () => r.result.createObjectStore('store');
    r.onsuccess = () => {
      const tx = r.result.transaction('store', 'readwrite');
      tx.objectStore('store').put({ bytes: 'nope', name: 'odd.3mm', time: Date.now() }, 'editor-autosave:odd');
      tx.objectStore('store').put({ bytes: new Uint8Array(65 << 20), name: 'huge.3mm', time: Date.now() - 1000 }, 'editor-autosave:huge');
      tx.oncomplete = () => { r.result.close(); res(); };
      tx.onerror = () => rej(tx.error);
    };
  }));
  const q = await open(ctx);
  let t = await waitText(q, /can't be restored/, 20000);
  check(/not a movie record/.test(t) && !(await has(q, 'Restore')), 'an odd record: Discard only');
  await click(q, 'Discard');
  t = await waitText(q, /huge.3mm can't be restored \(larger than 64 MB\)/, 5000);
  check(true, 'an oversized record: Discard only');
  await click(q, 'Discard');
  await sleep(1000);
  check(mine(await records(q)).length === 0, 'both discarded');
  await ctx.close();
}

// Item 2: a file that failed to open (or whose open was cancelled) is never saved to.
const fsa = () => {
  window.__writes = [];
  window.__release = null;
  window.__slow = false;
  const handle = (name, bytes) => ({
    name, kind: 'file',
    getFile: async () => new File([bytes], name),
    queryPermission: async () => 'granted',
    requestPermission: async () => 'granted',
    createWritable: async () => {
      let data;
      return {
        write: async d => { data = d; },
        close: async () => {
          if (window.__slow) await new Promise(r => { window.__release = r; });
          if (window.__fail) throw new DOMException('the disk is full', 'QuotaExceededError');
          bytes = data;
          window.__writes.push(name);
        },
        abort: async () => {},
      };
    },
  });
  window.__next = null;
  window.showOpenFilePicker = async () => {
    if (window.__next) return [await window.__next];
    return [handle('junk.3mm', new Uint8Array([1, 2, 3, 4]))];
  };
  window.__good = async () => handle('other.3mm', new Uint8Array(await (await fetch('../data/samples/JUNGLE.3MM')).arrayBuffer()));
  window.showSaveFilePicker = async o => handle(o?.suggestedName || 'saved.3mm', new Uint8Array());
};
if (want('open')) {
  console.log('== open');
  const ctx = await b.newContext();
  const p = await open(ctx, '?movie=JUNGLE', fsa);
  await loaded(p);
  await click(p, /^Open/);
  await waitText(p, /junk\.3mm|Open:|not a|chunky/i, 10000);
  console.log('  ', (await text(p)).split(' | ').slice(-1)[0]);
  // Another movie (a sample) replaces this one, then it is changed and saved.
  await click(p, 'Samples…');
  await click(p, 'JUNGLE');
  await waitText(p, /Opened JUNGLE/, 20000);
  await focus(p);
  await edit(p);
  await sleep(300);
  check(await has(p, 'Save…'), 'no file to save in place after a failed open');
  await p.keyboard.press('Control+s');
  await sleep(2000);
  console.log('  ', (await text(p)).split(' | ').slice(-3).join(' | '));
  let w = await p.evaluate(() => window.__writes);
  check(!w.includes('junk.3mm') && w.includes('JUNGLE.3mm'), `Save asks where (writes: ${w})`);
  // Cancelled: a file chosen while edits were made waits; Cancel drops it.
  await p.evaluate(() => { let r; window.__next = new Promise(x => { r = x; }); window.__resolveNext = async () => r(await window.__good()); });
  await click(p, 'Samples…');
  await click(p, 'JUNGLE');
  await waitText(p, /before opening|Opened JUNGLE/, 20000);
  if (await has(p, "Don't Save, Open")) await click(p, "Don't Save, Open");
  await waitText(p, /Opened JUNGLE/, 20000);
  await sleep(300);
  check(!(await text(p)).includes('unsaved'), 'a fresh sample');
  await click(p, /^Open/);
  await sleep(300);
  await focus(p);
  await edit(p);
  await sleep(300);
  console.log('  ', (await text(p)).split(' | ').slice(-3).join(' | '));
  await p.evaluate(() => window.__resolveNext());
  await waitText(p, /before opening another movie/, 10000);
  await click(p, 'Cancel');
  await sleep(300);
  await click(p, 'New');
  await waitText(p, /before starting a new movie/, 5000);
  await click(p, "Don't Save");
  await waitText(p, /New movie/, 5000);
  check(await has(p, 'Save…'), 'the new movie has no file to save in place');
  await p.evaluate(() => { window.__writes = []; });
  await focus(p);
  await p.keyboard.press('Control+s');
  await sleep(2000);
  w = await p.evaluate(() => window.__writes);
  check(!w.includes('other.3mm'), `the cancelled file is not written (writes: ${w})`);
  await ctx.close();
}

// Item 5: an in-place save keeps the movie unsaved (record, leave warning) until written.
if (want('save')) {
  console.log('== save');
  const ctx = await b.newContext();
  const p = await open(ctx, '?movie=JUNGLE', fsa);
  await loaded(p);
  await edit(p);
  await sleep(3000);
  check(mine(await records(p)).length === 1, 'autosaved');
  await p.evaluate(() => { window.__slow = true; });
  await click(p, 'Save As…');
  await sleep(1500);
  check(await p.evaluate(() => !!window.__release), 'the write is pending');
  check(await leaveWarning(p), 'leaving asks while the write is pending');
  await sleep(2500);
  check(mine(await records(p)).length === 1, 'the record stays while the write is pending');
  check((await text(p)).includes('unsaved'), 'still unsaved while pending');
  await p.evaluate(() => { window.__slow = false; window.__release(); });
  await waitText(p, /Saved JUNGLE.3mm/, 5000);
  await sleep(1500);
  check(!(await text(p)).includes('unsaved'), 'saved once written');
  check(mine(await records(p)).length === 0, 'the record goes once written');
  check(!(await leaveWarning(p)), 'no leave warning');
  // A change while the write is pending stays unsaved.
  await p.evaluate(() => { window.__slow = true; window.__release = null; });
  await edit(p);
  await click(p, 'Save');
  await sleep(1000);
  await edit(p);
  await sleep(300);
  await p.evaluate(() => { window.__slow = false; window.__release(); });
  await waitText(p, /Saved JUNGLE.3mm/, 5000);
  await sleep(3000);
  check((await text(p)).includes('unsaved'), 'a change made during the write is still unsaved');
  check(mine(await records(p)).length === 1, 'and autosaved');
  await ctx.close();
}

// The movie saved as A, changed to B, and undone back to A while B is being written: the
// file will hold B, so A counts as unsaved during the write and after it.
if (want('saverace')) {
  console.log('== saverace');
  const ctx = await b.newContext();
  const p = await open(ctx, '?movie=JUNGLE', fsa);
  const unsaved = async () => (await text(p)).includes('unsaved');
  const slow = on => p.evaluate(on => { window.__slow = on; if (on) window.__release = null; else window.__release(); }, on);
  const pending = () => p.waitForFunction(() => !!window.__release, null, { timeout: 10000 });
  await loaded(p);
  await edit(p);
  await click(p, 'Save As…');
  await waitText(p, /Saved JUNGLE.3mm/, 10000);
  await sleep(1500);
  check(!(await unsaved()) && mine(await records(p)).length === 0, 'A is saved');
  await focus(p);
  await edit(p);
  await slow(true);
  await key(p, 'Control+s');
  await pending();
  await key(p, 'Control+z');
  await sleep(500);
  check(await unsaved(), 'A again while B is written: unsaved');
  check(await leaveWarning(p), 'leaving asks');
  await sleep(3000);
  check(mine(await records(p)).length === 1, 'A is kept in the recovery record');
  await click(p, 'New');
  check(await waitText(p, /Don't Save/, 3000).then(() => true, () => false), 'New asks');
  if (await has(p, 'Cancel')) await click(p, 'Cancel');
  await slow(false);
  await waitText(p, /Saved JUNGLE.3mm/, 5000);
  await sleep(3000);
  check(await unsaved(), 'B written: A is still unsaved');
  check(mine(await records(p)).length === 1, 'and its record stays');
  await focus(p);
  await key(p, 'Control+y');
  await sleep(2000);
  check(!(await unsaved()) && mine(await records(p)).length === 0, 'redone to B: saved, the record goes');
  // A write that fails: the file may hold either.
  await edit(p);
  await slow(true);
  await p.evaluate(() => { window.__fail = true; });
  await key(p, 'Control+s');
  await pending();
  await key(p, 'Control+z');
  await slow(false);
  await waitText(p, /Save: /, 5000);
  await sleep(3000);
  check(await unsaved() && mine(await records(p)).length === 1, 'a failed write leaves nothing that counts as saved');
  // Saved again, and New asked for during the write: it goes ahead once B is written.
  await p.evaluate(() => { window.__fail = false; });
  await slow(true);
  await key(p, 'Control+s');
  await pending();
  await key(p, 'Control+s');
  check(await waitText(p, /Busy saving/, 3000).then(() => true, () => false), 'a second save waits its turn');
  await click(p, 'New');
  await waitText(p, /Don't Save/, 3000);
  await slow(false);
  check(await waitText(p, /New movie: choose a set/, 10000).then(() => true, () => false), 'New goes ahead once the write is done');
  // A movie replaced during its save: the new one is not what was saved.
  await click(p, 'Samples…');
  await click(p, 'JUNGLE');
  await waitText(p, /Opened JUNGLE/, 20000);
  await p.evaluate(() => { window.__writes = []; });
  await slow(true);
  await click(p, 'Save As…');
  await pending();
  await click(p, 'New');
  await waitText(p, /before starting a new movie/, 5000);
  await click(p, "Don't Save");
  await waitText(p, /New movie: choose a set/, 5000);
  await focus(p);
  await slow(false);
  await waitText(p, /Saved JUNGLE.3mm/, 5000);
  await sleep(500);
  const t = await text(p);
  check((await p.evaluate(() => window.__writes)).join() === 'JUNGLE.3mm', 'replaced during its save: the old movie is written');
  check(!/JUNGLE.3mm \(/.test(t) && await has(p, 'Save…'), 'and its file is not the new movie\'s');
  await ctx.close();
}

// Real files: the pickers hand over handles of the origin's private file system, which the
// tabs of a context share. `__pick` is the name they choose; with `__ask` the save dialog
// stays open until `__answer()`, with `__gate` a write until `__release()`.
const files = () => {
  window.__pick = 'movie.3mm';
  const handle = async () => (await navigator.storage.getDirectory()).getFileHandle(window.__pick, { create: true });
  window.showOpenFilePicker = async () => [await handle()];
  window.showSaveFilePicker = async () => {
    const h = await handle();
    if (window.__ask) await new Promise(r => { window.__answer = r; });
    return h;
  };
  const close = FileSystemWritableFileStream.prototype.close;
  FileSystemWritableFileStream.prototype.close = async function () {
    if (window.__gate) await new Promise(r => { window.__release = r; });
    return close.call(this);
  };
  window.__read = async name => {
    try {
      const f = await (await (await navigator.storage.getDirectory()).getFileHandle(name)).getFile();
      const b = new Uint8Array(await f.arrayBuffer());
      return { size: b.length, sum: b.reduce((a, x) => (a * 31 + x) >>> 0, 7) };
    } catch { return null; }
  };
  window.__put = async (name, bytes) => {
    const w = await (await (await navigator.storage.getDirectory()).getFileHandle(name, { create: true })).createWritable();
    await w.write(bytes);
    await w.close();
  };
  window.__copy = async (from, to) => window.__put(to, await (await (await (await navigator.storage.getDirectory()).getFileHandle(from)).getFile()).arrayBuffer());
};
const frames = async p => Number(((await text(p)).match(/\(1–(\d+)\)/) || [])[1]);
const same = (a, b) => JSON.stringify(a) === JSON.stringify(b);

// Save As for a movie that is replaced before its file is made: the chosen file is not
// given the movie open now.
if (want('replaced')) {
  console.log('== replaced');
  const ctx = await b.newContext();
  const p = await open(ctx, '?movie=JUNGLE', files);
  await loaded(p);
  const isNew = async what => {
    await sleep(1500);
    const t = await text(p);
    check(/not saved: another movie was opened/.test(t), `${what}: says so`);
    check(await has(p, 'Save…'), `${what}: the new movie has no file`);
    check(((await p.evaluate(() => window.__read('movie.3mm'))) || { size: 0 }).size === 0, `${what}: nothing is written`);
  };
  // New while the dialog is open.
  await p.evaluate(() => { window.__ask = true; });
  await click(p, 'Save As…');
  await p.waitForFunction(() => !!window.__answer, null, { timeout: 5000 });
  await click(p, 'New');
  await waitText(p, /New movie: choose a set/, 5000);
  await p.evaluate(() => window.__answer());
  await isNew('New during the dialog');
  // New as the dialog is answered, before the file is made (that waits for "Saving…" to
  // be drawn).
  await click(p, 'Samples…');
  await click(p, 'JUNGLE');
  await waitText(p, /Opened JUNGLE/, 20000);
  await p.evaluate(() => { window.__answer = null; });
  await click(p, 'Save As…');
  await p.waitForFunction(() => !!window.__answer, null, { timeout: 5000 });
  await p.getByRole('button', { name: FILE_MENU, exact: true }).first().click({ force: true });
  await p.waitForTimeout(300);
  const at = await roles(p, FILE_ITEMS.New).first().boundingBox();
  await p.evaluate(async ([x, y]) => {
    const c = document.querySelector('canvas[data-rune-canvas]');
    // No frame until both the dialog's answer and the press have arrived.
    const raf = window.requestAnimationFrame;
    window.__frames = [];
    window.requestAnimationFrame = f => { window.__frames.push(f); return 0; };
    await new Promise(r => raf(r));
    const o = { bubbles: true, cancelable: true, clientX: x, clientY: y, pointerId: 1, pointerType: 'mouse', isPrimary: true, button: 0 };
    for (const [t, buttons] of [['pointermove', 0], ['pointerdown', 1], ['pointerup', 0]]) c.dispatchEvent(new PointerEvent(t, { ...o, buttons }));
    window.__answer();
    for (let i = 0; i < 50; i++) await Promise.resolve();
    window.requestAnimationFrame = raf;
    for (const f of window.__frames) raf(f);
  }, [at.x + at.width / 2, at.y + at.height / 2]);
  await waitText(p, /New movie|not saved|Saved/, 10000);
  await isNew('New as the dialog closes');
  await ctx.close();
}

// The movie's own file opened while its changes are saved or dropped: what opens is what
// the file holds then, and a save after that is of it.
if (want('reopen')) {
  console.log('== reopen');
  const ctx = await b.newContext();
  const p = await open(ctx, '?movie=JUNGLE', files);
  await loaded(p);
  await click(p, 'Save As…');
  await waitText(p, /Saved movie.3mm/, 10000);
  const read = name => p.evaluate(n => window.__read(n), name);
  // Open…, the changes made while its dialog was up saved from the question.
  const openLate = async () => {
    await p.evaluate(() => {
      const pick = window.showOpenFilePicker;
      window.showOpenFilePicker = async () => {
        const h = await pick();
        const f = await h[0].getFile();
        const bytes = await f.arrayBuffer();
        // (The file as it was when chosen.)
        h[0].getFile = async () => { delete h[0].getFile; return new File([bytes], f.name, { lastModified: f.lastModified }); };
        await new Promise(r => { window.__opened = r; });
        return h;
      };
      window.__restore = () => { window.showOpenFilePicker = pick; };
    });
    await click(p, /^Open/);
    await p.waitForFunction(() => !!window.__opened, null, { timeout: 5000 });
    await focus(p);
    await edit(p);
    await sleep(300);
    await p.evaluate(() => { window.__opened(); window.__opened = null; window.__restore(); });
    await waitText(p, /before opening another movie/, 10000);
  };
  await openLate();
  const before = await read('movie.3mm');
  await click(p, 'Save…');
  await waitText(p, /Opened movie.3mm/, 10000);
  await sleep(1500);
  check(!same(await read('movie.3mm'), before), 'the change was saved');
  check(await frames(p) === 2, `the movie opened has it (${await frames(p)} frames)`);
  check(!(await text(p)).includes('unsaved'), 'and is as saved');
  const held = await read('movie.3mm');
  // Dropping the changes while a save of them is being written: the file opens after that.
  await openLate();
  await p.evaluate(() => { window.__gate = true; window.__release = null; });
  await click(p, 'Save…');
  await p.waitForFunction(() => !!window.__release, null, { timeout: 5000 });
  await click(p, "Don't Save, Open");
  await sleep(1000);
  check(!/Opened movie.3mm/.test(await text(p)), 'nothing opens while the write is pending');
  await p.evaluate(() => { window.__gate = false; window.__release(); });
  await waitText(p, /Opened movie.3mm/, 10000);
  await sleep(500);
  check(await frames(p) === 3 && !same(await read('movie.3mm'), held), `the file written opens (${await frames(p)} frames)`);
  // Written by something else meanwhile, the changes here dropped.
  await openLate();
  await p.evaluate(async () => window.__put('movie.3mm', await (await fetch('../data/samples/JUNGLE.3MM')).arrayBuffer()));
  await click(p, "Don't Save, Open");
  await waitText(p, /Opened movie.3mm/, 10000);
  await sleep(500);
  check(await frames(p) === 1, `the file as it is now opens (${await frames(p)} frames)`);
  await focus(p);
  await edit(p);
  await key(p, 'Control+s');
  await waitText(p, /Saved movie.3mm/, 10000);
  check(true, 'and is saved in place');
  // Another file of the same name is another movie: opened, it has no changes.
  await p.evaluate(async () => {
    const d = await (await navigator.storage.getDirectory()).getDirectoryHandle('other', { create: true });
    const h = await d.getFileHandle('movie.3mm', { create: true });
    const w = await h.createWritable();
    await w.write(await (await fetch('../data/samples/JUNGLE.3MM')).arrayBuffer());
    await w.close();
    window.showOpenFilePicker = async () => { await new Promise(r => { window.__opened = r; }); return [h]; };
  });
  await click(p, /^Open/);
  await p.waitForFunction(() => !!window.__opened, null, { timeout: 5000 });
  await focus(p);
  await edit(p);
  await sleep(300);
  await p.evaluate(() => window.__opened());
  await waitText(p, /before opening another movie/, 10000);
  await click(p, 'Save…');
  await waitText(p, /Opened movie.3mm/, 10000);
  await sleep(1000);
  check(await frames(p) === 1 && !(await text(p)).includes('unsaved'), 'an unrelated file of the same name opens unchanged');
  await ctx.close();
}

// Reading the file chosen in Open…: once, its handle kept only if that worked, and the
// changes made meanwhile asked about though the ones before were given up.
if (want('reading')) {
  console.log('== reading');
  const ctx = await b.newContext();
  const p = await open(ctx, '?movie=JUNGLE', () => {
    // The page's file handles (kept in a Map, with what is known of the file).
    window.__kept = new Set();
    const { set, delete: del } = Map.prototype;
    const mine = new WeakSet();
    Map.prototype.set = function (k, v) {
      if (v?.handle instanceof FileSystemFileHandle) { mine.add(this); window.__kept.add(k); }
      return set.call(this, k, v);
    };
    Map.prototype.delete = function (k) {
      if (mine.has(this)) window.__kept.delete(k);
      return del.call(this, k);
    };
    const { getFile } = FileSystemFileHandle.prototype;
    FileSystemFileHandle.prototype.getFile = async function () {
      if (window.__noFile) throw new DOMException('the file could not be read', 'NotReadableError');
      if (window.__readGate) await new Promise(r => { window.__readOn = r; });
      return getFile.call(this);
    };
    window.__reads = 0;
    const { arrayBuffer } = Blob.prototype;
    Blob.prototype.arrayBuffer = function () { if (this instanceof File) window.__reads++; return arrayBuffer.call(this); };
  });
  await p.evaluate(files);
  await loaded(p);
  await p.evaluate(async () => window.__put('movie.3mm', await (await fetch('../data/samples/JUNGLE.3MM')).arrayBuffer()));
  const kept = () => p.evaluate(() => window.__kept.size);
  await p.evaluate(() => { window.__noFile = true; });
  await click(p, /^Open/);
  await waitText(p, /could not be read/, 10000);
  check(await kept() === 0, `a file that can't be read is let go (${await kept()} handles kept)`);
  await p.evaluate(() => { window.__noFile = false; window.__reads = 0; });
  await click(p, /^Open/);
  await waitText(p, /Opened movie.3mm/, 10000);
  const reads = await p.evaluate(() => window.__reads);
  check(reads === 1, `the file is read once (${reads})`);
  check(await kept() === 1, 'and its handle kept');
  // Don't Save, Open…, and a change while the file is read.
  const discard = async () => {
    await focus(p);
    await edit(p);
    await sleep(300);
    await p.evaluate(() => { window.__readGate = true; window.__readOn = null; });
    await click(p, /^Open/);
    await waitText(p, /before opening another movie/, 5000);
    await click(p, "Don't Save, Open…");
    await p.waitForFunction(() => !!window.__readOn, null, { timeout: 5000 });
  };
  const on = () => p.evaluate(() => { window.__readGate = false; window.__readOn(); });
  await discard();
  await focus(p);
  await edit(p);
  await sleep(300);
  await on();
  await sleep(1500);
  check(/before opening another movie/.test(await text(p)), 'changed while the file was read: asked again');
  check(await frames(p) === 3 && (await text(p)).includes('unsaved'), `and the movie kept (${await frames(p)} frames)`);
  if (await has(p, 'Cancel')) await click(p, 'Cancel');
  await discard();
  await on();
  await waitText(p, /Opened movie.3mm/, 10000);
  await sleep(300);
  check(await frames(p) === 1 && !(await text(p)).includes('unsaved'), 'not changed: the file opens');
  await ctx.close();
}

// No SHA-256 (the browser fails to make one): files are saved, and said to be, all the same.
if (want('digest')) {
  console.log('== digest');
  const ctx = await b.newContext();
  const p = await open(ctx, '?movie=JUNGLE', files);
  await loaded(p);
  await p.evaluate(() => {
    const { digest } = SubtleCrypto.prototype;
    SubtleCrypto.prototype.digest = function (...a) {
      return window.__noDigest ? Promise.reject(new DOMException('no digest', 'OperationError')) : digest.apply(this, a);
    };
    window.__noDigest = true;
  });
  const read = () => p.evaluate(() => window.__read('movie.3mm'));
  const save = async what => {
    const before = await read();
    await focus(p);
    await edit(p);
    await sleep(200);
    await key(p, 'Control+s');
    await sleep(2000);
    const t = await text(p);
    check(!same(await read(), before), `${what}: the file is written`);
    check(/Saved movie.3mm/.test(t) && !t.includes('unsaved'), `${what}: and is said to be`);
  };
  await click(p, 'Save As…');
  await sleep(2000);
  check(/Saved movie.3mm/.test(await text(p)), 'Save As without a digest');
  if (await has(p, 'Save')) await save('Save');
  else check(false, 'the movie has its file');
  await click(p, /^Open/);
  await waitText(p, /Opened movie.3mm/, 10000).catch(() => {});
  check(/Opened movie.3mm/.test(await text(p)), 'Open without a digest');
  await save('a save after that');
  await p.evaluate(() => { window.__noDigest = false; });
  await save('a save with a digest again');
  await ctx.close();
}

// Two tabs with the same file: the second to save is asked before it replaces the other's.
if (want('conflict')) {
  console.log('== conflict');
  const ctx = await b.newContext();
  const a = await open(ctx, '?movie=JUNGLE', files);
  await loaded(a);
  await click(a, 'Save As…');
  await waitText(a, /Saved movie.3mm/, 10000);
  const c = await open(ctx, '?movie=JUNGLE', files);
  await loaded(c);
  await click(c, /^Open/);
  await waitText(c, /Opened movie.3mm/, 10000);
  const read = () => a.evaluate(() => window.__read('movie.3mm'));
  const save = async p => { await p.bringToFront(); await focus(p); await edit(p); await sleep(200); await key(p, 'Control+s'); };
  const saved = async (p, what) => {
    await sleep(1500);
    const t = await text(p);
    check(!/Replace it/.test(t) && !t.includes('unsaved'), what);
  };
  await save(a);
  await saved(a, 'one tab saves');
  await save(a);
  await saved(a, 'and again, without a question about its own saves');
  const ofA = await read();
  await save(c);
  check(await waitText(c, /movie.3mm was changed by another tab/, 8000).then(() => true, () => false), 'the other tab is asked');
  check(same(await read(), ofA), 'nothing is replaced yet');
  check((await text(c)).includes('unsaved'), 'its changes stay unsaved');
  await sleep(3000);
  check(mine(await records(c)).length === 1, 'and in the recovery record');
  if (await has(c, 'Cancel')) await click(c, 'Cancel');
  await sleep(300);
  check(!/Replace it/.test(await text(c)) && same(await read(), ofA), 'Cancel leaves the file');
  await key(c, 'Control+s');
  await waitText(c, /Replace it/, 8000).catch(() => {});
  if (await has(c, 'Replace it')) await click(c, 'Replace it');
  await saved(c, 'Replace it saves');
  check(!same(await read(), ofA), 'over the file');
  check(mine(await records(c)).length === 0, 'the record goes');
  await save(c);
  await saved(c, 'the next save asks nothing');
  // Saved with the same contents (copied back, synchronised): only the time differs.
  await c.evaluate(() => window.__copy('movie.3mm', 'movie.3mm'));
  await save(c);
  await saved(c, 'a file written again with the same contents is no change');
  // A save the question of New waits for: New waits for the answer too.
  await save(a);
  await waitText(a, /Replace it/, 8000).catch(() => {});
  await click(a, 'New');
  await sleep(300);
  if (await has(a, 'Replace it')) await click(a, 'Replace it');
  check(await waitText(a, /New movie: choose a set/, 10000).then(() => true, () => false), 'New waiting for the save goes ahead once replaced');
  await ctx.close();
}

// Item 5 (downloads): the record stays after a download (marked done); a later visit
// deletes it once the page is gone unchanged; a change after the download unmarks it.
if (want('download')) {
  console.log('== download');
  const ctx = await b.newContext({ acceptDownloads: true });
  const nofsa = () => { delete window.showSaveFilePicker; delete window.showOpenFilePicker; };
  const p = await open(ctx, '?movie=JUNGLE', nofsa);
  await loaded(p);
  await edit(p);
  await sleep(3000);
  let dl = p.waitForEvent('download', { timeout: 10000 });
  await click(p, 'Save…');
  await dl;
  await waitText(p, /Downloaded JUNGLE.3mm/, 5000);
  await sleep(3000);
  let r = mine(await records(p));
  check(r.length === 1 && r[0].done, 'the record stays after a download, marked done');
  check(!(await leaveWarning(p)), 'no leave warning after the download');
  await focus(p);
  await edit(p);
  await sleep(500);
  r = mine(await records(p));
  check(r.length === 1 && !r[0].done, 'a change unmarks it at once');
  await sleep(3000);
  dl = p.waitForEvent('download', { timeout: 10000 });
  await click(p, 'Save…');
  await dl;
  await sleep(1000);
  await p.goto(BASE);
  const q = await open(ctx, '', nofsa);
  await sleep(3000);
  check(mine(await records(q)).length === 0, 'a later visit deletes the record of the page closed unchanged');
  check(!(await has(q, 'Restore')), 'nothing offered');
  // Changed after the download and closed: offered.
  await q.goto(BASE + 'editor/?movie=JUNGLE');
  await loaded(q);
  await edit(q);
  await sleep(3000);
  dl = q.waitForEvent('download', { timeout: 10000 });
  await click(q, 'Save…');
  await dl;
  await sleep(500);
  await focus(q);
  await edit(q);
  await sleep(3000);
  await q.close();
  const w = await open(ctx, '?movie=JUNGLE', nofsa);
  await waitText(w, /Unsaved changes to JUNGLE.3mm were kept/, 20000);
  check(true, 'changed after the download and closed: offered');
  await ctx.close();
}

// Changes made while Restore reads the record are asked about again, not lost.
if (want('race')) {
  console.log('== race');
  const ctx = await b.newContext();
  const p = await open(ctx, '', () => {
    // Read-only transactions (the record's read) complete only when the test says so.
    const desc = Object.getOwnPropertyDescriptor(IDBTransaction.prototype, 'oncomplete');
    Object.defineProperty(IDBTransaction.prototype, 'oncomplete', {
      configurable: true, get: desc.get,
      set(f) {
        const tx = this;
        desc.set.call(this, f && window.__hold && tx.mode === 'readonly' ? e => { window.__held = () => f.call(tx, e); } : f);
      },
    });
  });
  await plant(p, [['editor-autosave:gone-race', 'KEPT.3mm', 5000]]);
  await p.goto(BASE + 'editor/?movie=JUNGLE');
  await loaded(p);
  await waitText(p, /Unsaved changes to KEPT.3mm were kept/, 10000);
  await p.evaluate(() => { window.__hold = true; window.__held = null; });
  await click(p, 'Restore');
  await sleep(500);
  check(await p.evaluate(() => !!window.__held), 'the record\'s read is held');
  check(await has(p, 'Restoring…'), 'the button says Restoring…');
  await focus(p);
  await edit(p);
  await sleep(300);
  await p.evaluate(() => { window.__hold = false; window.__held(); });
  let t = await waitText(p, /before restoring/, 5000);
  check(/changed meanwhile/.test(t) && /frame 2 \(1–2\)/.test(t), 'a change made while reading: asked again, the movie kept');
  await click(p, "Don't Save, Restore");
  t = await waitText(p, /Restored KEPT.3mm/, 10000);
  check(true, 'Don\'t Save, Restore restores it then');
  await sleep(3000);
  check(!mine(await records(p)).some(r => r.key === 'editor-autosave:gone-race'), 'its record went once kept');
  await ctx.close();
}

// A restored movie whose own record can't be written doesn't block Restore; its record
// goes when it is saved, and stays (for later) when it is replaced first.
if (want('restorefail')) {
  console.log('== restorefail');
  const ctx = await b.newContext();
  const failing = () => {
    const put = IDBObjectStore.prototype.put;
    IDBObjectStore.prototype.put = function (v, k) {
      if (window.__failPut && String(k).startsWith('editor-autosave')) throw new DOMException('full', 'QuotaExceededError');
      return put.call(this, v, k);
    };
  };
  const p = await open(ctx, '', `(${fsa})();(${failing})();`);
  await plant(p, [['editor-autosave:gone-a', 'AAA.3mm', 5000], ['editor-autosave:gone-b', 'BBB.3mm', 9000]]);
  await p.goto(BASE + 'editor/?movie=JUNGLE');
  await loaded(p);
  await waitText(p, /Unsaved changes to AAA.3mm were kept.*1 more/, 20000);
  await p.evaluate(() => { window.__failPut = true; });
  await click(p, 'Restore');
  await waitText(p, /Restored AAA.3mm/, 10000);
  await waitText(p, /autosave failed/, 5000);
  check(await has(p, 'Restore') && !(await has(p, 'Restoring…')), 'the next offer can be restored after the failed write');
  check(mine(await records(p)).some(r => r.key === 'editor-autosave:gone-a'), 'the restored record stays');
  check(await leaveWarning(p), 'leaving asks');
  // Saved: the record it came from goes.
  await click(p, 'Save As…');
  await waitText(p, /Saved AAA.3mm/, 10000);
  await sleep(1000);
  check(!mine(await records(p)).some(r => r.key === 'editor-autosave:gone-a'), 'the restored record goes once the movie is saved');
  // Restore the next, its write failing; then replaced: its record stays.
  await click(p, 'Restore');
  await waitText(p, /Restored BBB.3mm/, 10000);
  await waitText(p, /autosave failed/, 5000);
  await click(p, 'New');
  await waitText(p, /before starting a new movie/, 5000);
  await click(p, "Don't Save");
  await waitText(p, /New movie/, 5000);
  await sleep(1000);
  check(mine(await records(p)).some(r => r.key === 'editor-autosave:gone-b'), 'replaced before kept: the restored record stays');
  await p.evaluate(() => { window.__failPut = false; });
  const q = await open(ctx);
  await waitText(q, /Unsaved changes to BBB.3mm were kept/, 10000);
  check(true, 'and another tab offers it');
  await ctx.close();
}

// Without Web Locks (old browsers, http:// origins other than localhost): heartbeats tell
// live tabs; only records gone quiet are offered or deleted, and a live tab whose record
// went writes it again.
if (want('nolocks')) {
  console.log('== nolocks');
  const ctx = await b.newContext();
  const nolocks = () => { Object.defineProperty(Navigator.prototype, 'locks', { configurable: true, get: () => undefined }); };
  const a = await open(ctx, '?movie=JUNGLE', nolocks);
  check(await a.evaluate(() => navigator.locks === undefined), 'no Web Locks');
  await loaded(a);
  await edit(a); await edit(a);
  await sleep(3000);
  const recA = mine(await records(a));
  check(recA.length === 1, 'tab A has a record');
  const beatA = recA[0].key.replace('editor-autosave', 'editor-beat');
  // A's record old, its heartbeat recent; a quiet record and a quiet done one.
  await plant(a, [['editor-autosave:quiet', 'QUIET.3mm', 600000]], [['editor-beat:quiet', 600000]]);
  await a.evaluate(([key]) => new Promise(res => {
    const r = indexedDB.open('3dmm-rs', 1);
    r.onsuccess = () => {
      const tx = r.result.transaction('store', 'readwrite');
      const s = tx.objectStore('store');
      const g = s.get(key);
      g.onsuccess = () => { g.result.time = Date.now() - 600000; s.put(g.result, key); };
      const d = s.get('editor-autosave:quiet');
      d.onsuccess = () => { s.put({ ...d.result, done: true }, 'editor-autosave:quiet-done'); };
      tx.oncomplete = () => { r.result.close(); res(); };
    };
  }), [recA[0].key]);
  const all = await records(a);
  check(all.some(r => r.key === beatA), 'tab A has a heartbeat');
  const bp = await open(ctx, '?movie=JUNGLE', nolocks);
  await loaded(bp);
  let t = await waitText(bp, /Unsaved changes to QUIET.3mm were kept/, 10000);
  check(!/1 more/.test(t), 'tab B offers the quiet record only, not beating tab A\'s');
  await sleep(500);
  let keys = (await records(bp)).map(r => r.key);
  check(keys.includes(recA[0].key), 'tab B did not delete A\'s record');
  check(!keys.includes('editor-autosave:quiet-done'), 'tab B deleted the quiet done record');
  // Another tab took A's record (A looked gone): A writes it again.
  await dropRecord(a, recA[0].key);
  await a.evaluate(() => {
    Object.defineProperty(document, 'visibilityState', { configurable: true, get: () => 'visible' });
    document.dispatchEvent(new Event('visibilitychange'));
    delete document.visibilityState;
  });
  await sleep(500);
  check(await leaveWarning(a), 'tab A finds its record gone: leaving asks');
  await sleep(3000);
  check(mine(await records(a)).some(r => r.key === recA[0].key && r.size > 0), 'tab A wrote its record again');
  check(!(await leaveWarning(a)), 'and leaving does not ask once it is');
  // Restoring the quiet record deletes it (it is still quiet).
  await click(bp, 'Restore');
  await waitText(bp, /Restored QUIET.3mm/, 10000);
  await sleep(3000);
  keys = (await records(bp)).map(r => r.key);
  check(!keys.includes('editor-autosave:quiet') && keys.includes(recA[0].key), 'restored: the quiet record went, A\'s stayed');
  await ctx.close();
}

const nolocksInit = () => {
  Object.defineProperty(Navigator.prototype, 'locks', { configurable: true, get: () => undefined });
  // `window.failBeat`: heartbeats can't be written.
  const put = IDBObjectStore.prototype.put;
  IDBObjectStore.prototype.put = function (value, key) {
    if (window.failBeat && String(key).startsWith('editor-beat')) throw new DOMException('quota exceeded (test)', 'QuotaExceededError');
    return put.call(this, value, key);
  };
};
async function showAgain(p) {
  await p.evaluate(() => {
    Object.defineProperty(document, 'visibilityState', { configurable: true, get: () => 'visible' });
    document.dispatchEvent(new Event('visibilitychange'));
    delete document.visibilityState;
  });
}

// Without Web Locks a tab closed (pagehide) deletes its heartbeat and marks its record
// closed: a tab opened right after offers it.
if (want('closed')) {
  console.log('== closed');
  const ctx = await b.newContext();
  const a = await open(ctx, '?movie=JUNGLE', nolocksInit);
  await loaded(a);
  await edit(a); await edit(a);
  await sleep(3000);
  const recA = mine(await records(a));
  const mark = (p, key) => p.evaluate(key => localStorage.getItem('3dmm-rs:closed:' + key) !== null, key);
  check(recA.length === 1 && !(await mark(a, recA[0].key)), 'tab A has a record, not marked closed');
  await a.goto('about:blank');
  await sleep(500);
  const c = await open(ctx, '?movie=JUNGLE', nolocksInit);
  await loaded(c);
  check((await records(c)).some(r => r.key === recA[0].key) && await mark(c, recA[0].key), 'A\'s record is marked closed');
  await waitText(c, /Unsaved changes to JUNGLE.3MM were kept/i, 10000);
  check(true, 'a tab opened right after offers A\'s changes');
  await click(c, 'Discard');
  await sleep(1000);
  check(!(await records(c)).some(r => r.key === recA[0].key) && !(await mark(c, recA[0].key)), 'Discard deletes the closed record and its mark');
  await ctx.close();
}

// Without Web Locks a record from the future (the clock was put back) is offered, not
// kept as a live tab's, and discarding it deletes it.
if (want('future')) {
  console.log('== future');
  const ctx = await b.newContext();
  const a = await open(ctx, '', nolocksInit);
  await plant(a, [['editor-autosave:future', 'FUTURE.3mm', -3600000], ['editor-autosave:future-done', 'FUTDONE.3mm', -3600000]]);
  await a.evaluate(() => new Promise(res => {
    const r = indexedDB.open('3dmm-rs', 1);
    r.onsuccess = () => {
      const tx = r.result.transaction('store', 'readwrite');
      const s = tx.objectStore('store');
      const g = s.get('editor-autosave:future-done');
      g.onsuccess = () => { s.put({ ...g.result, done: true }, 'editor-autosave:future-done'); };
      tx.oncomplete = () => { r.result.close(); res(); };
    };
  }));
  const p = await open(ctx, '', nolocksInit);
  const t = await waitText(p, /Unsaved changes to (FUTURE|FUTDONE).3mm were kept/, 30000);
  check(/1 more/.test(t), 'both future records are offered (the done one too)');
  let keys = (await records(p)).map(r => r.key);
  check(keys.includes('editor-autosave:future-done'), 'the future done record is not deleted unasked');
  await click(p, 'Discard');
  await sleep(500);
  await click(p, 'Discard');
  await sleep(1000);
  keys = (await records(p)).map(r => r.key);
  check(!keys.some(k => k.startsWith('editor-autosave:fut')), 'Discard deletes them');
  await ctx.close();
}

// Without Web Locks a heartbeat that can't be written keeps leaving the page asking (other
// tabs may take this one for gone), with a notice; once one is written it stops.
if (want('beatfail')) {
  console.log('== beatfail');
  const ctx = await b.newContext();
  const a = await open(ctx, '?movie=JUNGLE', nolocksInit);
  await loaded(a);
  await edit(a);
  await sleep(3000);
  check(!(await leaveWarning(a)), 'autosaved: leaving does not ask');
  await a.evaluate(() => { window.failBeat = true; });
  await showAgain(a);
  await waitText(a, /heartbeat failed/, 5000);
  check(await leaveWarning(a), 'a heartbeat failed: leaving asks, with a notice');
  await a.evaluate(() => { window.failBeat = false; });
  await showAgain(a);
  await sleep(1000);
  check(!(await leaveWarning(a)) && !/heartbeat failed/.test(await text(a)), 'a heartbeat written again: leaving does not ask');
  await ctx.close();
}

// Without Web Locks a record skipped as a live tab's (it is recent, but its tab went
// without a pagehide) is offered by a look once it is old enough (LIVE_S, 3 minutes).
if (want('rescan')) {
  console.log('== rescan');
  const ctx = await b.newContext();
  const a = await open(ctx, '', nolocksInit);
  await plant(a, [['editor-autosave:vanished', 'VANISHED.3mm', 0]]);
  const p = await open(ctx, '', nolocksInit);
  await sleep(5000);
  check(!/VANISHED/.test(await text(p)), 'a recent record is not offered at first');
  await waitText(p, /Unsaved changes to VANISHED.3mm were kept/, 200000);
  check(true, 'it is offered by the second look');
  await ctx.close();
}
// Sounds played from the Sounds tab: heard (what reaches WebAudio is looked at: the
// browser itself is mute), once, one at a time, over by themselves; music fetches the
// SoundFont; the movie is neither changed nor played meanwhile.
// Nothing open yet: the buttons of the first card are inside it (440 wide, padding 24).
if (want('empty')) {
  console.log('== empty');
  const ctx = await b.newContext();
  const p = await open(ctx, '?movie=JUNGLE');
  await loaded(p);
  await click(p, 'New');
  await waitText(p, /Open a sample movie…/, 10000);
  const boxes = [];
  for (const n of ['Choose a set', 'Open a movie…', 'Open a sample movie…']) boxes.push(await roles(p, n).last().boundingBox());
  const left = Math.min(...boxes.map(r => r.x));
  check(boxes.every(r => r.width > 60 && r.x + r.width <= left + 392.5), `the card holds its buttons (${boxes.map(r => Math.round(r.x - left) + '+' + Math.round(r.width))})`);
  await ctx.close();
}
if (want('preview')) {
  console.log('== preview');
  const ctx = await b.newContext();
  const p = await open(ctx, '?movie=JUNGLE', () => {
    // Seconds of sound handed to WebAudio.
    window.__heard = 0;
    const start = AudioBufferSourceNode.prototype.start;
    AudioBufferSourceNode.prototype.start = function (...a) {
      const d = this.buffer?.getChannelData(0);
      if (d && d.some(x => Math.abs(x) > 1e-3)) window.__heard += this.buffer.duration;
      return start.apply(this, a);
    };
  });
  let fonts = 0;
  p.on('request', r => { if (/\.sf2/.test(r.url())) fonts++; });
  await waitText(p, /Opened JUNGLE/i, 120000);
  const heard = () => p.evaluate(() => { const h = window.__heard; window.__heard = 0; return h; });
  const before = await has(p, 'Stop “baby laugh”');
  await focus(p);
  await key(p, 'n');
  await waitText(p, /Play “baby laugh”/, 10000);
  check(!before && /baby laugh, 2\.5 s/.test(await text(p)), 'the rows have play buttons and lengths');
  check(await heard() === 0, 'opening the tab plays nothing');

  await click(p, 'Play “baby laugh”');
  await waitText(p, /Stop “baby laugh”/, 5000);
  await waitText(p, /Play “baby laugh”/, 10000);
  let h = await heard();
  check(h > 1.5 && h < 3.5, `the button plays it once, and comes back when it ends (${h.toFixed(1)} s heard)`);
  check(fonts === 0, 'no SoundFont is fetched for a wave');

  // The row: a press beside the button; then another row at once.
  const press = async name => {
    const r = await roles(p, `Play “${name}”`).first().boundingBox();
    await p.mouse.click(r.x + r.width + 40, r.y + r.height / 2);
  };
  await press('balloon blast 2');
  await waitText(p, /Stop “balloon blast 2”/, 5000);
  await press('balloon flyby');
  let t = await waitText(p, /Stop “balloon flyby”/, 5000);
  check(!/Stop “balloon blast 2”/.test(t), 'a row plays its sound; another replaces it');
  await sleep(800);
  check(await heard() > 0.3, 'and is heard');
  await click(p, 'Stop “balloon flyby”');
  await waitText(p, /Play “balloon flyby”/, 5000);
  await sleep(300);
  await heard();
  await sleep(700);
  check(await heard() === 0, 'the button stops it');
  // The keyboard, once a row was clicked: Enter plays and stops, held Down plays the last.
  await press('balloon blast 1');
  await waitText(p, /Stop “balloon blast 1”/, 5000);
  await key(p, 'Enter');
  await waitText(p, /Play “balloon blast 1”/, 1000);
  await key(p, 'Enter');
  await waitText(p, /Stop “balloon blast 1”/, 1000);
  for (let i = 0; i < 5; i++) await p.keyboard.down('ArrowDown');
  await p.keyboard.up('ArrowDown');
  t = await waitText(p, /Stop “balloon flyby”/, 2000);
  check((t.match(/Stop “/g) || []).length === 1, 'Enter plays and stops the row, a held arrow key plays where it stops');
  await click(p, 'Stop “balloon flyby”');

  await click(p, 'Music');
  await waitText(p, /Play “almost ready”/, 10000);
  await click(p, 'Play “almost ready”');
  await waitText(p, /Stop “almost ready”/, 5000);
  t = await waitText(p, /Play “almost ready”/, 120000);
  h = await heard();
  check(fonts === 1, 'music fetches the SoundFont');
  check(h > 1 && h < 5, `and is heard once it is there (${h.toFixed(1)} s)`);
  check(!/not played/.test(t) && !t.includes('unsaved'), 'nothing to complain about, nothing changed');

  // Left while it plays: it stops. The movie plays its own sound after.
  await click(p, 'Play “attack”');
  await waitText(p, /Stop “attack”/, 5000);
  await click(p, 'Speech');
  await waitText(p, /Play “Aaahhh!!”/, 5000);
  await sleep(300);
  await heard();
  await sleep(700);
  check(await heard() === 0, 'another tab stops it');
  const frame = async () => (await text(p)).match(/Frame \d+\/\d+ · Scene \d+/)?.[0];
  const f0 = await frame();
  await key(p, 'k');
  await sleep(2500);
  check(await frame() !== f0 && await heard() > 0.5, 'the movie plays with its sound after previews');
  await press('Each totem...');
  await waitText(p, /Stop “Each totem/, 5000);
  await sleep(300);
  const f1 = await frame();
  await sleep(700);
  check(f1 && await frame() === f1, 'a preview pauses the movie');
  check(!(await text(p)).includes('unsaved') && !(await leaveWarning(p)), 'the movie is unchanged');
  await ctx.close();
}

// An .mp3 chosen in the Sound panel, and one dropped on the page: a song of 10 minutes
// stops the page for as long as it takes to convert, and the status line says so before.
if (want('mp3')) {
  console.log('== mp3');
  const { readFileSync } = await import('node:fs');
  const read = n => readFileSync(new URL(`../crates/mm-audio/tests/fixtures/${n}`, import.meta.url));
  const ctx = await b.newContext();
  const p = await open(ctx, '?movie=JUNGLE');
  await loaded(p);
  await focus(p);
  await key(p, 'n');
  await waitText(p, /Import…/, 10000);
  const choose = async (name, buffer) => {
    const chooser = p.waitForEvent('filechooser');
    await click(p, 'Import…');
    await (await chooser).setFiles({ name, mimeType: 'audio/mpeg', buffer });
  };
  await choose('My tune.MP3', read('id3-gapless.mp3'));
  check(/My tune, 0\.4 s/.test(await waitText(p, /Play “My tune”/, 10000)), 'a chosen .mp3 is in the movie, with its length');
  // 22050 Hz, 17 whole frames of 104 bytes, for 590 s; or LONG, a file.
  const long = process.env.LONG ? readFileSync(process.env.LONG) : Buffer.concat(Array(1328).fill(read('plain.mp3').subarray(0, 104 * 17)));
  await p.evaluate(() => {
    window.__long = 0;
    window.__said = false;
    new PerformanceObserver(l => { for (const e of l.getEntries()) window.__long = Math.max(window.__long, e.duration); }).observe({ entryTypes: ['longtask'] });
    const look = () => { if (document.querySelector('[data-rune-a11y]')?.innerHTML.includes('Importing long.mp3')) window.__said = true; requestAnimationFrame(look); };
    look();
  });
  const b64 = long.toString('base64');
  await p.evaluate(d => {
    const bytes = Uint8Array.from(atob(d), c => c.charCodeAt(0));
    const t = new DataTransfer();
    t.items.add(new File([bytes], 'long.mp3', { type: 'audio/mpeg' }));
    for (const k of ['dragenter', 'dragover', 'drop']) document.body.dispatchEvent(new DragEvent(k, { dataTransfer: t, bubbles: true, cancelable: true }));
  }, b64);
  await waitText(p, /Play “long”/, 30000);
  await sleep(500);
  const [ms, said] = await p.evaluate(() => [window.__long, window.__said]);
  check(said, `a dropped one too; the status line said so first (longest task ${Math.round(ms)} ms)`);
  await choose('notes.mp3', Buffer.from('not music'));
  check(/not a WAVE, MP3 or MIDI file/.test(await waitText(p, /notes\.mp3 was not imported: /, 10000)), 'what is not one is refused');
  // Chosen for one movie, and read only after another was opened: it goes into neither.
  await p.evaluate(() => {
    const read = Blob.prototype.arrayBuffer;
    Blob.prototype.arrayBuffer = async function () {
      if (this.name === 'late.mp3') await new Promise(r => { window.__readLate = r; });
      return read.call(this);
    };
  });
  await choose('late.mp3', read('id3-gapless.mp3'));
  await p.waitForFunction(() => window.__readLate, null, { timeout: 10000 });
  await p.evaluate(async () => {
    const bytes = await (await fetch('../data/samples/JUNGLE.3MM')).arrayBuffer();
    const t = new DataTransfer();
    t.items.add(new File([bytes], 'other.3mm'));
    for (const k of ['dragenter', 'dragover', 'drop']) document.body.dispatchEvent(new DragEvent(k, { dataTransfer: t, bubbles: true, cancelable: true }));
  });
  await waitText(p, /Don't Save, Open/, 10000);
  await click(p, "Don't Save, Open");
  await waitText(p, /Opened other/, 20000);
  await p.evaluate(() => window.__readLate());
  const late = await waitText(p, /late\.mp3 was not imported/, 10000);
  check(/another movie was opened/.test(late) && !/Play “late”/.test(late), 'one read after another movie was opened is left out, and that is said');
  await ctx.close();
}

// A 3-D text actor changes on the stage as it is edited, the field keeping the keyboard,
// and a run of typing is one undo step. (The header's `NAME · frozen` label is of the
// picture on the stage, not of the document.)
if (want('text3d')) {
  console.log('== text3d');
  const ctx = await b.newContext();
  const p = await open(ctx, '?movie=JUNGLE');
  await loaded(p);
  const until = (re, ms = 10000) => waitText(p, re, ms).then(() => true, () => false);
  const picture = () => p.screenshot({ clip: { x: 310, y: 90, width: 650, height: 340 } });
  await p.getByRole('tab', { name: 'Text', exact: true }).or(p.getByRole('button', { name: 'Text', exact: true })).first().click({ force: true });
  await sleep(300);
  await click(p, 'Add 3-D text');
  await p.mouse.click(640, 380);
  check(await until(/3D Movie Maker · /), 'a 3-D text actor placed and selected');
  await p.getByRole('textbox', { name: '3-D text' }).last().click({ force: true });
  const before = await picture();
  await p.keyboard.press('Control+a');
  let live = true;
  for (const [i, c] of [...'Hi there'].entries()) {
    await p.keyboard.type(c);
    const shown = 'Hi there'.slice(0, i + 1).trim();
    live &&= await until(new RegExp(`(^|\\| )${shown} · `), 5000);
  }
  check(live, 'every key typed shows on the stage, with nothing pressed and the field focused');
  const typed = await picture();
  check(!typed.equals(before), 'the picture changed');
  const stage = await drawsLetters(p, { x: 310, y: 90, width: 650, height: 340 }, async t => {
    await p.keyboard.press('Control+a');
    await p.keyboard.type(t, { delay: 30 });
    await until(new RegExp(`(^|\\| )${t} · `));
  }, ['Hi there', 'So long']);
  check(stage.changes && stage.same, `the stage draws the letters typed (${JSON.stringify(stage)})`);
  // Typing that stops for a second is two steps, so a run held up by a busy machine is
  // typed again.
  await p.evaluate(() => {
    window.keyTimes = [];
    addEventListener('keydown', e => { if (e.key.length === 1) keyTimes.push(performance.now()); }, true);
  });
  let gap = Infinity;
  let was = '';
  let run = 'Hi there';
  for (let i = 0; i < 4 && gap > 600; i++) {
    await sleep(1500);
    was = run;
    run += ' and more';
    await p.evaluate(() => { keyTimes.length = 0; });
    await p.keyboard.type(' and more', { delay: 30 });
    gap = await p.evaluate(() => Math.max(...keyTimes.slice(1).map((t, i) => t - keyTimes[i])));
    check(await until(new RegExp(`(^|\\| )${run} · `)), 'fast typing loses nothing');
  }
  check(gap <= 600, `typed without a pause (${Math.round(gap)} ms at most between keys)`);
  await p.keyboard.press('Control+z');
  check(await until(new RegExp(`(^|\\| )${was} · `)), 'one undo takes the typing back');
  await p.keyboard.press('Control+y');
  check(await until(new RegExp(`(^|\\| )${run} · `)), 'redo brings it back');
  await p.keyboard.press('Control+a');
  await p.keyboard.press('Backspace');
  check(await until(/Not on the stage yet/), 'no text: the reason under the field');
  check((await text(p)).includes(`${run} · `), 'and the last good text stays on the stage');
  await p.keyboard.type('Ok');
  check(await until(/(^|\| )Ok · /), 'typed on from there');
  await ctx.close();
}
// The action preview (docs/edit.md, "Action"): choosing previews and changes nothing;
// Apply puts the action on from the frame stopped at; Undo takes it off.
if (want('action')) {
  console.log('== action');
  const ctx = await b.newContext();
  const p = await open(ctx, '?movie=JUNGLE');
  await loaded(p);
  await p.setViewportSize({ width: 1400, height: 900 });
  await sleep(700);
  // Scene 1's 3-D text, its text section folded so that the list shows.
  await click(p, 'Search through the Civilized Jungle');
  await sleep(500);
  await click(p, '3-D text');
  await sleep(700);
  const first = (await waitText(p, /Now: /, 5000)).match(/Now: ([^|]+?) \|/)?.[1];
  const options = p.getByRole('option');
  const names = (await options.evaluateAll(o => o.map(e => e.getAttribute('aria-label') || e.textContent))).filter(n => n);
  const other = names.find(n => !/\(now\)/.test(n));
  check(!!first && !!other, `the actor does ${first}; choosing ${other}`);
  await p.getByRole('option', { name: other, exact: true }).first().click({ force: true });
  await waitText(p, /Preview: .*Now: /, 5000);
  const seen = new Set();
  for (let i = 0; i < 20; i++) { seen.add((await text(p)).match(/Frame (\d+) of \d+\. Starts/)?.[1]); await sleep(100); }
  check(seen.size > 2 || /One frame/.test(await text(p)), `it plays (${[...seen]})`);
  check(!/unsaved/.test(await text(p)), 'the movie is unchanged');
  await click(p, 'Stop, one frame on');
  // (Playing, it reads the same at the frame it starts at.)
  await sleep(400);
  const at = (await waitText(p, /Frame (\d+) of \d+\. Starts at frame \1/, 5000)).match(/Starts at frame (\d+)/)[1];
  await sleep(600);
  check((await text(p)).includes(`Starts at frame ${at}`), `stopped at frame ${at}`);
  await click(p, 'Apply');
  const t = await waitText(p, /Now: /, 5000);
  check(/unsaved/.test(t) && t.includes(`Frame ${at} of `) && !/Preview: /.test(t), 'applied from that frame');
  await p.keyboard.press('Control+z');
  await sleep(500);
  check((await text(p)).includes(`Now: ${first}`) && !/unsaved/.test(await text(p)), 'undone');
  // Its text typed again while the preview plays: the choice stays, and goes on playing.
  // (A window high enough for the action's picture and the text's field at once.)
  await p.setViewportSize({ width: 1400, height: 1200 });
  await sleep(500);
  await p.getByRole('option', { name: other, exact: true }).first().click({ force: true });
  await waitText(p, /Preview: /, 5000);
  await click(p, '3-D text');
  await sleep(300);
  await p.getByRole('textbox', { name: '3-D text' }).last().click({ force: true });
  await p.keyboard.press('Control+a');
  await p.keyboard.type('Retyped', { delay: 60 });
  await waitText(p, /(^|\| )Retyped · /, 10000);
  const after = new Set();
  for (let i = 0; i < 20; i++) { after.add((await text(p)).match(/Frame (\d+) of \d+\. Starts/)?.[1]); await sleep(100); }
  check((await text(p)).includes(`Preview: ${other}`) && after.size > 2, `it plays on with new letters (${[...after]})`);
  // Stopped, so that only the letters can change the box's picture.
  await click(p, 'Stop, one frame on');
  const stopped = await waitText(p, /Frame (\d+) of \d+\. Starts at frame \1/, 5000);
  const r = await p.getByRole('img', { name: /, frame \d+$/ }).first().boundingBox();
  const box = { x: r.x + 4, y: r.y + 4, width: r.width - 8, height: r.height - 8 };
  const drawn = await drawsLetters(p, box, async t => {
    await p.getByRole('textbox', { name: '3-D text' }).last().click({ force: true });
    await p.keyboard.press('Control+a');
    await p.keyboard.type(t, { delay: 60 });
    await waitText(p, new RegExp(`(^|\\| )${t} · `), 10000);
  }, ['Retyped', 'WOW']);
  check(drawn.changes && drawn.same, `the box draws the new letters (${JSON.stringify(drawn)})`);
  const frame = /Frame \d+ of \d+\. Starts at frame \d+/;
  check((await text(p)).match(frame)?.[0] === stopped.match(frame)[0], 'at the frame stopped at');
  await click(p, 'Apply');
  await waitText(p, /Now: /, 5000);
  await p.keyboard.press('Control+z');
  await sleep(500);
  check(/(^|\| )Retyped · /.test(await text(p)) && (await text(p)).includes(`Now: ${first}`), 'undo takes back the action, not the typing');
  await ctx.close();
}

// The scene over its frames (docs/edit.md): the camera button and its changes, Trim and the
// scene's end dragged, and the counter that follows a recording.
if (want('time')) {
  console.log('== time');
  const ctx = await b.newContext();
  const p = await open(ctx, '?movie=JUNGLE');
  await loaded(p);
  const until = (re, ms = 10000) => waitText(p, re, ms).then(() => true, () => false);
  const at = async l => { const r = await l.first().boundingBox(); return [r.x + r.width / 2, r.y + r.height / 2]; };
  const end = p.getByRole('slider', { name: /scene's end/ });
  const pull = async (dx, held) => {
    await sleep(700); // (The lanes glide to where they are.)
    const [x, y] = await at(end);
    await p.mouse.move(x, y);
    await p.mouse.down();
    await p.mouse.move(x + dx, y, { steps: 10 });
    await sleep(300);
    const t = await text(p);
    if (held) await held();
    await p.mouse.up();
    await sleep(400);
    return t;
  };
  // Scene 1, its title selected, made 21 frames long.
  await click(p, 'Search through the Civilized Jungle');
  await sleep(500);
  for (let i = 0; i < 20; i++) { await edit(p); await sleep(50); }
  check(await until(/Frame 21\/21 · Scene 1/), '20 frames more');

  // The camera, from frame 5 on.
  await key(p, 'Home');
  for (let i = 0; i < 4; i++) await key(p, 'ArrowRight');
  check(await until(/Frame 5\/21 · Scene 1/), 'at frame 5');
  const view = async () => (await text(p)).match(/Camera view: Camera (\d+)/)?.[1];
  const v0 = await view();
  const v1 = v0 === '2' ? '1' : '2';
  await click(p, /^Camera view: /);
  check(await until(/actors stay where they are/), 'the camera button opens the views');
  await click(p, `Camera ${v1}`);
  check(await until(new RegExp(`Camera ${v1} from frame 5`)) && await view() === v1, `camera ${v1} from frame 5 on`);
  check(await until(/Done/, 2000), 'the actor is still selected');
  await key(p, 'Home');
  await sleep(400);
  check(await view() === v0, `camera ${v0} before it`);
  await click(p, `Camera ${v1} from frame 5`);
  check(await until(/Frame 5\/21/), 'its mark goes there');
  await p.mouse.click(...await at(roles(p, `Camera ${v1} from frame 5`)), { button: 'right' });
  await sleep(400);
  await click(p, 'Remove this camera change');
  check(await until(/Camera change at frame 5 removed/) && await view() === v0, 'removed');
  await key(p, 'Control+z');
  check(await until(/Undid/) && await view() === v1, 'and back');

  // The scene's end, dragged to the left and to the right.
  let t = await pull(-200);
  const cut = t.match(/Ends at frame (\d+) · (\d+) frames cut/);
  check(cut && +cut[1] + +cut[2] === 21 && /Frame 5\/21/.test(t), `the drag says what it cuts (${cut?.[0]})`);
  check(await until(new RegExp(`Frame 5/${cut?.[1]} ·`)), 'cut on the release');
  await key(p, 'Control+z');
  check(await until(/Frame 5\/21/), 'one undo brings it back');
  await pull(-200, () => key(p, 'Escape'));
  check(await until(/Cancelled/) && await until(/Frame 5\/21/), 'Escape gives a drag up');
  t = await pull(60);
  const more = t.match(/Ends at frame (\d+) · \d+ frames? added/)?.[1];
  check(+more > 21 && await until(new RegExp(`Frame 5/${more} ·`)), `dragged right, it ends at frame ${more}`);
  await key(p, 'Control+z');
  await until(/Frame 5\/21/);

  // Trim's menu.
  await key(p, 'ArrowRight');
  await click(p, 'End or start the scene at this frame');
  await sleep(400);
  await click(p, 'End scene here');
  check(await until(/Frame 6\/6 ·/), 'the scene ends at this frame');
  await key(p, 'Control+z');
  check(await until(/Frame 6\/21/), 'undone');

  // The counter while recording.
  await key(p, 'Home');
  await until(/Frame 1\/21/);
  await key(p, 'r');
  await sleep(300);
  const seen = [];
  await p.mouse.move(640, 380);
  await p.mouse.down();
  for (let i = 1; i <= 40; i++) {
    await p.mouse.move(640 + (i % 20) * 8, 380 + (i % 20) * 2);
    await sleep(60);
    const m = (await text(p)).match(/Frame (\d+)\/(\d+)(?= \|).*?(\d+ frames? left|Last frame|\+\d+ past the end)/);
    if (m && seen.at(-1)?.[1] !== m[1]) seen.push([...m].slice(0, 4));
  }
  const counts = seen.map(m => +m[1]);
  check(counts.length > 4 && counts.every((n, i) => !i || n > counts[i - 1]), `the counter follows the recording (${counts})`);
  check(seen.every(([, n, of, left]) => +of === 21 && (+n > 21 ? left === `+${n - 21} past the end` : +n === 21 ? left === 'Last frame' : left.startsWith(`${21 - n} frame`))), `with the frames left (${seen.map(m => m[3])})`);
  await p.mouse.up();
  check(await until(/Record Path: frames 1–(\d+).*/) && await until(/Frame (\d+)\/\d+ · Scene 1/), 'recorded');
  await ctx.close();
}

// The layout (docs/edit.md): a new movie from its first hint to two actors that stop
// together, the spans on the timeline, trimming, the scenes, and a narrow window.
if (want('tracks')) {
  console.log('== tracks');
  const ctx = await b.newContext();
  const p = await open(ctx, '?movie=JUNGLE');
  await loaded(p);
  await p.setViewportSize({ width: 1400, height: 860 });
  await sleep(700);
  const until = (re, ms = 10000) => waitText(p, re, ms).then(() => true, () => false);
  const span = name => p.getByRole('listitem', { name });
  const panel = name => p.getByRole('region', { name, exact: true });
  const gone = async l => { for (let i = 0; i < 25 && await l.count(); i++) await sleep(100); return !(await l.count()); };
  const shown = async l => { for (let i = 0; i < 25 && !(await l.count()); i++) await sleep(100); return (await l.count()) > 0; };

  // The rail: a panel opens, the open one closes.
  await click(p, 'Sets');
  check(await shown(panel('Sets')) && await gone(panel('Actors')), 'the rail opens another panel');
  await click(p, 'Sets');
  check(await gone(panel('Sets')), 'and closes the one that is open');

  // A new movie, by its hints.
  await click(p, 'New');
  check(await until(/Choose a set to start your first scene/), 'a new movie says where to start');
  await click(p, 'Choose a set');
  check(await until(/Choose a set for your first scene\./), 'the first hint is in the panel');
  await click(p, 'MY-Street');
  check(await until(/Now choose the view/), 'then the view');
  await click(p, 'Camera 1');
  check(await until(/Choose an actor to put on the stage/) && await shown(panel('Actors')), 'then an actor');
  const stage = [640, 440];
  const place = async (name, x, y) => {
    await click(p, name);
    check(await until(/Placing: click the floor/), `${name} is to be placed`);
    await p.mouse.click(x, y);
    await waitText(p, new RegExp(`(^|\\| )${name} · `), 10000);
    await sleep(400);
  };
  await place('Bella', ...stage);
  check(await until(/Choose what Bella does, then press Record/), 'then what it does');
  // Drags the actor about until `done`, the mouse held; returns the last text seen.
  const walk = async (x, y, done, ms = 15000) => {
    await p.mouse.move(x, y);
    await p.mouse.down();
    let t = '';
    const t0 = Date.now();
    for (let i = 1; Date.now() - t0 < ms; i++) {
      await p.mouse.move(x + (i % 20) * 6, y + (i % 20));
      await sleep(40);
      t = await text(p);
      if (done(t)) break;
    }
    return t;
  };
  const run = /^Run/;
  await p.getByRole('option', { name: run }).first().click({ force: true });
  await until(/Preview: Run/, 5000);
  await click(p, 'Record run');
  check(await until(/Hold the mouse on Bella and drag/), 'then the recording');
  await walk(...stage, t => /Frame (1[2-9]|[2-9]\d)\/\d+ \|/.test(t));
  await p.mouse.up();
  let t = await waitText(p, /Record Path with Run[^|]*: frames 1–\d+/, 10000);
  const stop = +t.match(/frames 1–(\d+)/)[1];
  check(!/Hold the mouse on|Choose what/.test(t), 'recorded: no more hints');
  await sleep(700);
  check(await span(new RegExp(`^Run, frames 1 to ${stop}$`)).count() === 1, `the run is a span of frames 1 to ${stop}`);

  // The next actor starts where this one did, and finishes with it.
  check(await until(new RegExp(`Frame ${stop}/${stop} `)), 'the cursor is at the last frame');
  await click(p, 'Back to 1');
  check(await until(new RegExp(`Frame 1/${stop} `)), 'one press goes back to the start');
  await click(p, '+ Frame');
  for (let i = 0; i < 11; i++) { await edit(p); await sleep(50); }
  const last = stop + 12;
  await key(p, 'Home');
  await until(new RegExp(`Frame 1/${last} `));
  await key(p, 'v');
  await place('Bongo', 800, 440);
  t = await text(p);
  check(t.includes(`Finish with: Bella · ${stop}`) && t.includes(`Bella stops at ${stop}`), 'Bella’s stop is what to finish with');
  await click(p, `Finish with: Bella · ${stop}`);
  await sleep(300);
  check(await has(p, `Scene’s end · ${last}`) || /Scene’s end/.test(await text(p)), 'the scene’s end is another choice');
  await p.keyboard.press('Escape');
  await sleep(300);
  await p.getByRole('switch', { name: 'Stop there' }).first().click({ force: true });
  await p.getByRole('option', { name: run }).first().click({ force: true });
  await until(/Preview: Run/, 5000);
  await click(p, 'Record run');
  await sleep(300);
  const left = [];
  t = await walk(800, 440, t => {
    const m = t.match(/Recording Bongo \| (\d+) frames? left/);
    if (m) left.push(+m[1]);
    return /Record Path with Run/.test(t);
  });
  check(left.length > 3 && left.every((n, i) => !i || n <= left[i - 1]) && left.at(-1) < 4, `the count is to Bella’s stop (${[...new Set(left)]})`);
  check(t.includes(`frames 1–${stop}. Bella stops at ${stop}`), `the recording stopped at frame ${stop} with the mouse held`);
  await p.mouse.move(700, 450);
  await sleep(600);
  await p.mouse.up();
  await sleep(600);
  check(await until(new RegExp(`Frame ${stop}/${last} `)) && await span(new RegExp(`^Run, frames 1 to ${stop}$`)).count() === 2, 'both stop together, and nothing moved after');
  await key(p, 'Control+z');
  await sleep(700);
  check(await span(new RegExp(`^Run, frames 1 to ${stop}$`)).count() === 1, 'one undo takes the recording back');
  await key(p, 'Control+y');
  await sleep(500);
  // A press on a span goes there, and selects.
  await key(p, 'v');
  const r = await span(new RegExp(`^Run, frames 1 to ${stop}$`)).first().boundingBox();
  await p.mouse.click(r.x + r.width / 2, r.y + r.height / 2);
  check(await until(/(^|\| )Bella · /), 'a press on a span selects its actor');
  const mid = +(await text(p)).match(/Frame (\d+)\//)[1];
  check(Math.abs(mid - stop / 2) <= 2, `and goes to the frame there (${mid})`);

  // Trim: the bar says what goes; Cancel and Apply.
  await key(p, 'End');
  await until(new RegExp(`Frame ${last}/${last} `));
  await click(p, 'Trim scene');
  check(await until(/Keep 1–\d+.*Cut 0 frames/), 'the bar for trimming');
  const bar = await p.getByRole('slider', { name: 'The last frame to keep' }).first().boundingBox();
  await p.mouse.click(bar.x + bar.width / 2, bar.y + bar.height / 2);
  t = await waitText(p, /Cut [1-9]\d* frames/, 5000);
  const keep = +t.match(/Keep 1–(\d+)/)[1];
  check(keep + +t.match(/Cut (\d+) frames/)[1] === last && t.includes(`${last} `), `it keeps ${keep} of ${last}`);
  await click(p, 'Cancel');
  check(await until(new RegExp(`Frame \\d+/${last} `)), 'Cancel leaves the scene');
  await key(p, 'End');
  await click(p, 'Trim scene');
  await sleep(300);
  await p.mouse.click(bar.x + bar.width / 2, bar.y + bar.height / 2);
  await sleep(300);
  await click(p, 'Apply trim');
  check(await until(new RegExp(`Frame \\d+/${keep} `)), 'Apply cuts it');
  await key(p, 'Control+z');
  check(await until(new RegExp(`Frame \\d+/${last} `)), 'one undo brings it back');

  // The scenes.
  await click(p, 'Scenes');
  check(await shown(panel('Scenes')), 'the scenes’ panel');
  await panel('Scenes').getByRole('button', { name: 'Duplicate' }).click({ force: true });
  check(await until(/Scene 2\/2/), 'a copy of the scene');
  await p.keyboard.press('Escape');
  check(await gone(panel('Scenes')), 'Escape closes the panel');
  await click(p, 'Scene 2 of 2: go to another');
  await sleep(300);
  await p.getByRole('menuitemradio', { name: /^1\. / }).first().click({ force: true });
  check(await until(/Scene 1\/2/), 'the picker goes to a scene');

  // A narrow window: the panel is over the stage, and all is inside.
  await p.setViewportSize({ width: 900, height: 600 });
  await sleep(900);
  check(await gone(panel('Sets')) && await gone(panel('Actors')), 'a narrow window begins without a panel');
  await click(p, 'Sets');
  check(await shown(panel('Sets')), 'the rail opens it over the stage');
  const inside = await p.evaluate(() => [...document.querySelectorAll('[data-rune-a11y] [role=button], [data-rune-a11y] button')].filter(e => /^(Scenes|Preview|Trim scene|Sets|Camera|Undo|Help|Play from here)$/.test(e.getAttribute('aria-label') || '')).map(e => e.getBoundingClientRect()).every(r => r.x >= 0 && r.y >= 0 && r.right <= 900 && r.bottom <= 600));
  check(inside, 'the buttons are in the window');
  await p.keyboard.press('Escape');
  check(await gone(panel('Sets')), 'Escape puts it away');
  await ctx.close();
}

if (want('transform')) {
  console.log('== transform');
  const ctx = await b.newContext();
  const p = await open(ctx, '?movie=JUNGLE');
  await loaded(p);
  await p.setViewportSize({ width: 1400, height: 860 });
  await sleep(700);
  await click(p, 'New');
  await waitText(p, /Choose a set to start your first scene/, 10000);
  await click(p, 'Choose a set');
  await waitText(p, /Choose a set for your first scene\./, 10000);
  await click(p, 'MY-Street');
  await waitText(p, /Now choose the view/, 10000);
  await click(p, 'Camera 1');
  await waitText(p, /Choose an actor to put on the stage/, 10000);
  const tool = async name => {
    const t = p.getByRole('radio', { name, exact: true }).or(p.getByRole('tab', { name, exact: true })).or(p.getByRole('button', { name, exact: true }));
    await t.first().click({ force: true });
    await sleep(300);
  };
  await tool('Spin');
  check(/Click an actor on the stage to spin it/.test(await text(p)), 'with no actor it says what to do');
  await click(p, 'Bella');
  await waitText(p, /Placing: click the floor/, 10000);
  const [x, y] = [640, 440];
  await p.mouse.click(x, y);
  await waitText(p, /(^|\| )Bella · /, 10000);
  await sleep(600);
  // The stage's pixels round the actor.
  const clip = { x: x - 90, y: y - 190, width: 180, height: 180 };
  const shot = () => p.screenshot({ clip });
  // Drags from the actor; returns the last amount read beside the pointer.
  const pull = async (dx, dy, re) => {
    await p.mouse.move(x, y - 50);
    await p.mouse.down();
    for (let i = 1; i <= 12; i++) { await p.mouse.move(x + dx * i / 12, y - 50 + dy * i / 12); await sleep(30); }
    return +(await waitText(p, re, 5000)).match(re)[1];
  };

  await tool('Spin');
  // (Not over a handle: it would be lit up.)
  await p.mouse.move(x, 100);
  await sleep(400);
  const before = await shot();
  const a = await pull(90, 0, /(?:^|\| )Spin (-?\d+)°/);
  check(a > 20, `a drag to the right spins the actor, with the amount beside it (${a}°)`);
  check(!before.equals(await shot()), 'the actor turns while the mouse is held');
  await p.keyboard.press('Escape');
  await sleep(200);
  await p.mouse.up();
  await sleep(400);
  await p.mouse.move(x, 100);
  await sleep(400);
  check(before.equals(await shot()), 'Escape puts it back');
  const a2 = await pull(90, 0, /(?:^|\| )Spin (-?\d+)°/);
  await p.mouse.up();
  check(a2 === a, 'the same drag is the same turn');
  await waitText(p, new RegExp(`Spin ${a}° from this frame on`), 5000);
  await p.mouse.move(x, 100);
  await sleep(400);
  const turned = await shot();
  check(!before.equals(turned), 'let go, it stays turned');
  await key(p, 'Control+z');
  await sleep(700);
  check(before.equals(await shot()), 'one undo takes the turn back');

  // Ctrl, pressed on the way: the turn goes on, and it says how long it holds.
  const free = await pull(60, 0, /(?:^|\| )Spin (-?\d+)°/);
  await p.keyboard.down('Control');
  await p.mouse.move(x + 61, y - 50);
  const held = +(await waitText(p, /(?:^|\| )Spin (-?\d+)° · until it next moves/, 5000)).match(/Spin (-?\d+)° · until/)[1];
  check(Math.abs(held - free) <= 3, `Ctrl on the way keeps the turn (${free}°, ${held}°)`);
  if (process.env.SHOT) await p.screenshot({ path: process.env.SHOT });
  await p.keyboard.up('Control');
  await p.keyboard.press('Escape');
  await p.mouse.up();
  await sleep(400);

  await key(p, '4');
  check(/Pull a corner out or in/.test(await waitText(p, /Pull a corner/, 5000)), 'its key chooses Size');
  await sleep(400);
  const small = await shot();
  const s1 = await pull(40, -30, /(?:^|\| )Size (\d+)%/);
  check(s1 > 120, `a drag out makes it bigger (${s1}%)`);
  check(!small.equals(await shot()), 'while the mouse is held');
  await p.mouse.up();
  await waitText(p, new RegExp(`Size ${s1}% from this frame on`), 5000);
  await p.mouse.move(x, 100);
  await sleep(400);
  const big = await shot();
  await key(p, 'Control+z');
  await sleep(700);
  check(small.equals(await shot()) && !small.equals(big), 'one undo makes it the old size');
  await ctx.close();
}

await b.close();
