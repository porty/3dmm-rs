// Headless Chromium checks of the web editor's autosave and saving (docs/edit.md, "In a
// browser"). Usage:
//
//   BASE=http://localhost:8000/ node scripts/web-editor-test.mjs [cap hidden tabs invalid open save download]
//
// BASE is the site's root (a local `scripts/web-site.sh` build served over HTTP, or the
// deployed site); with no names every check runs (about two minutes). Needs
// `playwright-core` (PLAYWRIGHT: its module path or name) and a Chromium (CHROMIUM: its
// executable, default /usr/bin/chromium). Exits non-zero if a check fails.

const BASE = process.env.BASE || 'http://localhost:8000/';

async function launch() {
  const { chromium } = await import(process.env.PLAYWRIGHT || 'playwright-core');
  return chromium.launch({ executablePath: process.env.CHROMIUM || '/usr/bin/chromium', headless: true });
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
async function click(page, name) {
  const opts = typeof name === 'string' ? { name, exact: true } : { name };
  await page.getByRole('button', opts).first().click({ force: true });
}
async function has(page, name) {
  const opts = typeof name === 'string' ? { name, exact: true } : { name };
  return (await page.getByRole('button', opts).count()) > 0;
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

async function loaded(p) { await waitText(p, /Opened JUNGLE/i, 120000); await p.mouse.click(700, 707); }
async function edit(p) { await p.keyboard.press('+'); }
const mine = recs => recs.filter(r => String(r.key).startsWith('editor-autosave'));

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
  await c.mouse.click(700, 707);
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
    createWritable: async () => ({
      write: async () => {},
      close: async () => {
        if (window.__slow) await new Promise(r => { window.__release = r; });
        window.__writes.push(name);
      },
      abort: async () => {},
    }),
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
  await p.mouse.click(700, 707);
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
  await p.mouse.click(700, 707);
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
  await p.mouse.click(700, 707);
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
  await p.mouse.click(700, 707);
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
  await q.mouse.click(700, 707);
  await edit(q);
  await sleep(3000);
  await q.close();
  const w = await open(ctx, '?movie=JUNGLE', nofsa);
  await waitText(w, /Unsaved changes to JUNGLE.3mm were kept/, 20000);
  check(true, 'changed after the download and closed: offered');
  await ctx.close();
}
await b.close();
