// Headless Chromium checks of the movie player's folders, search and movie list
// (docs/web.md, "Your own movies on your network"), with scripts/serve-local.py serving a
// folder of made-up names (copies of the samples, in a temporary folder). Usage:
//
//   SITE=target/site-local node scripts/web-folders-test.mjs [SHOTS_DIR]
//
// SITE is a site built by scripts/web-site.sh (the player, with --content, --samples and
// --soundfont). BIND is the address to serve on (default 127.0.0.1): with another address
// of this computer (say 192.168.1.20) the page is not a secure context, as on another
// computer, and that is checked too. PLAYWRIGHT and CHROMIUM as for web-editor-test.mjs.
// With SHOTS_DIR, screenshots are written there. Exits non-zero if a check fails.

import { spawn } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const SITE = process.env.SITE || 'target/site-local';
const BIND = process.env.BIND || '127.0.0.1';
const SHOTS = process.argv[2];
const MANY = 1500;
const ODD = 'What\'s #1? 50% "off" & é';

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'web-folders-'));
const club = path.join(tmp, 'club');
const samples = path.join(SITE, 'data/samples');
function put(rel, from) {
  const to = path.join(club, rel);
  fs.mkdirSync(path.dirname(to), { recursive: true });
  if (from.endsWith('.3MM')) fs.copyFileSync(path.join(samples, from), to);
  else fs.writeFileSync(to, from);
}
put('boxA/A/robot2.zip/Robot 2.3mm', 'VENUS31.3MM');
put('boxA/A/robot10.zip/robot 10.3mm', 'JUNGLE.3MM');
put('boxA/A/pack.zip/Apple.3mm', 'SPACE.3MM');
put('boxA/A/pack.zip/Pear.3mm', 'SPROG.3MM');
put(`boxB/B/odd #1?.zip/${ODD}.3mm`, 'HOSPITAL.3MM');
put('boxB/B/bee.zip/Bee.3mm', 'BONGO.3MM');
put('boxB/B/bee-again.zip/Bee.3mm', 'TERROR.3MM');
put('boxB/B/broken.zip/Broken.3mm', 'this is no movie');
put('boxB/B/unlisted-broken.zip/Surprise.3mm', 'nor is this');
put('boxC/C/m0/Meadow 0.3mm', 'WHERE.3MM');
for (let i = 1; i < MANY; i++) {
  fs.mkdirSync(path.join(club, `boxC/C/m${i}`));
  fs.linkSync(path.join(club, 'boxC/C/m0/Meadow 0.3mm'), path.join(club, `boxC/C/m${i}/Meadow ${i}.3mm`));
}
// Paths alike but for case, and alike once shown (bytes that are no UTF-8).
put('boxD/D/Tour.3mm', 'SPACE.3MM');
put('boxD/D/tour.3mm', 'SPROG.3MM');
for (const byte of [0xfe, 0xff]) {
  fs.copyFileSync(path.join(samples, 'SPACE.3MM'), Buffer.concat([Buffer.from(path.join(club, 'boxD/D/')), Buffer.from([byte]), Buffer.from('.3mm')]));
}
fs.writeFileSync(path.join(club, 'index.json'),
  JSON.stringify([{ key: 'boxB/B/broken.zip/Broken.3mm', decode: 'invalid' }]));

const script = path.join(path.dirname(fileURLToPath(import.meta.url)), 'serve-local.py');
async function start(args, url) {
  const p = spawn('python3', args, { stdio: ['ignore', 'pipe', 'ignore'] });
  let out = '';
  const base = await new Promise((res, rej) => {
    p.stdout.on('data', d => { out += d; const m = url.exec(out); if (m) res(m[1]); });
    p.on('exit', c => rej(new Error(`${args.join(' ')} ended (${c})`)));
  });
  return { base, stop: () => p.kill() };
}
const serve = (...args) => start([script, '--site', SITE, '--bind', BIND, '--port', '0', ...args], /(https?:\S+)player\//);

let failed = 0;
function check(cond, msg) {
  if (!cond) failed++;
  console.log(cond ? 'ok:' : 'FAIL:', msg);
}
const { chromium } = await import(process.env.PLAYWRIGHT || 'playwright-core').then(m => m.default ?? m);
const browser = await chromium.launch({
  executablePath: process.env.CHROMIUM || '/usr/bin/chromium', headless: true,
  args: ['--mute-audio', '--disable-audio-output'],
});
async function open(base, query = '', opts = {}) {
  const ctx = opts.ctx ?? await browser.newContext({ viewport: { width: 1440, height: 900 }, ...opts });
  const page = await ctx.newPage();
  page.asked = [];
  page.errors = [];
  page.on('request', r => page.asked.push(r.url()));
  page.on('response', r => { if (r.status() >= 400) page.errors.push(`${r.status()} ${r.url()}`); });
  page.on('console', m => { if (m.type() === 'error') page.errors.push(m.text()); });
  page.on('pageerror', e => page.errors.push(String(e)));
  await page.goto(`${base}player/${query}`);
  await page.waitForSelector('canvas[data-rune-canvas]', { timeout: 60000 });
  return page;
}
// The names in the accessibility mirror: the rows of the list, or everything.
const names = (page, sel = '*') => page.evaluate(sel => [...document.querySelectorAll(`[data-rune-a11y] ${sel}`)]
  .map(e => (e.getAttribute('aria-label') || '').trim() || (e.children.length ? '' : (e.textContent || '').trim())).filter(Boolean), sel);
const rows = async page => (await names(page, '[role="option"]')).filter(r => !/· \d+ fr ·/.test(r)); // (not the scenes)
async function until(page, what, f, ms = 60000) {
  const t0 = Date.now();
  for (;;) {
    const v = await f();
    if (v) return v;
    if (Date.now() - t0 > ms) throw new Error(`timeout: ${what}: ${(await names(page)).join(' | ').slice(0, 2000)}`);
    await page.waitForTimeout(100);
  }
}
const waitRow = (page, name) => until(page, `row ${name}`, async () => (await rows(page)).some(r => r === name));
const waitText = (page, re, ms) => until(page, String(re), async () => re.test((await names(page)).join(' | ')), ms);
async function box(page, role, name) {
  return until(page, `${role} ${name}`, () => page.evaluate(([role, name]) => {
    const e = [...document.querySelectorAll(`[data-rune-a11y] [role="${role}"], [data-rune-a11y] ${role === 'textbox' ? 'input' : role}`)]
      .find(e => ((e.getAttribute('aria-label') || e.textContent || '').trim()) === name);
    const r = e?.getBoundingClientRect();
    return r && r.width > 0 ? { x: r.x, y: r.y, w: r.width, h: r.height } : null;
  }, [role, name]));
}
async function press(page, role, name) {
  const b = await box(page, role, name);
  await page.mouse.click(b.x + Math.min(b.w / 2, 60), b.y + b.h / 2);
}
async function folder(page, name) {
  await until(page, name, async () => (await rows(page)).some(r => r.startsWith(`${name}, folder`)));
  await press(page, 'option', (await rows(page)).find(r => r.startsWith(`${name}, folder`)));
  await page.waitForTimeout(600);
}
async function shot(page, name) {
  if (!SHOTS) return;
  fs.mkdirSync(SHOTS, { recursive: true });
  await page.waitForTimeout(400);
  await page.screenshot({ path: path.join(SHOTS, `${name}.png`) });
}
const CONTENT = /Content: the original/;

const own = await serve('--movies', `Club=${club}`);
const plain = await serve();
const host = await start(['-u', '-m', 'http.server', '--bind', BIND, '--directory', SITE, '0'], /(http:\S+\/)\)/);
try {
  // --- Folders, with the mouse.
  let p = await open(own.base);
  await waitText(p, CONTENT);
  await until(p, 'two sets', async () => (await rows(p)).length === 2);
  check((await rows(p)).join() === `Club, folder, ${MANY + 13} movies,Samples, folder, 16 movies`, `the sets and their counts: ${await rows(p)}`);
  const secure = BIND.startsWith('127.') || BIND === 'localhost';
  check(await p.evaluate(() => isSecureContext) === secure, `isSecureContext is ${secure} on ${BIND}`);
  check(!p.asked.some(u => /3mm$/i.test(u)), 'no movie is fetched before one is chosen');
  await shot(p, 'sets');
  await folder(p, 'Club');
  check((await rows(p)).map(r => r.split(',')[0]).join() === 'A,B,C,D', 'folders that only hold a folder are left out');
  await folder(p, 'A');
  check((await rows(p)).join() === 'pack, folder, 2 movies,Robot 2,robot 10', `archives of one movie are the movie, in natural order: ${await rows(p)}`);
  await shot(p, 'folder');
  await press(p, 'option', 'Robot 2');
  await waitText(p, /Robot 2\.3mm: \d+ scenes/);
  check(p.asked.filter(u => /3mm$/i.test(u)).length === 1, 'choosing a movie fetches that one');
  check((await rows(p)).includes('Robot 2, open'), 'the open movie is marked');
  check(new URL(p.url()).searchParams.get('movie') === 'Club/boxA/A/robot2.zip/Robot 2.3mm', 'the address names the movie');
  // It plays, with sound.
  await p.keyboard.press('Space');
  const clock = async () => (/ (\d+):([\d.]+) \/ /.exec((await names(p)).join(' | ')) ?? []).slice(1).reduce((a, b) => a * 60 + +b, 0);
  await until(p, 'playing', async () => (await clock()) > 1.5, 30000);
  check(true, 'it plays');
  await shot(p, 'playing');
  const full = async () => p.evaluate(() => !!document.fullscreenElement);
  await p.keyboard.press('f');
  await until(p, 'full screen', full, 10000).catch(() => {});
  check(await full(), 'full screen');
  await p.waitForTimeout(1000);
  await p.keyboard.press('Escape');
  await until(p, 'window again', async () => !(await full()), 10000);
  check(!(await names(p)).some(t => /no sound \(/.test(t)), 'the sound opened');
  await p.keyboard.press('Space');
  await press(p, 'button', 'Club');
  await until(p, 'back at Club', async () => (await rows(p)).length === 4);
  check(true, 'the way back up works');

  // --- A name with everything in it, two of one name, and movies that don't open.
  await folder(p, 'B');
  const b = await rows(p);
  check(b.includes('Bee, in bee') && b.includes('Bee, in bee-again'), `movies of one name say where they are from: ${b}`);
  check(b.includes("Broken, won't open"), 'a movie known not to open says so');
  await press(p, 'option', ODD);
  await until(p, 'the odd name opens', async () => (await names(p)).some(t => t.includes(`${ODD}.3mm: `) && /scenes/.test(t)));
  check(true, `a name with #, ?, %, quotes and é opens`);
  const link = p.url();
  await press(p, 'option', "Broken, won't open");
  await waitText(p, /Broken\.3mm didn't open: /);
  await press(p, 'option', 'Surprise');
  await waitText(p, /Surprise\.3mm didn't open: /);
  check(!(await rows(p)).some(r => r.endsWith(', open')), 'a movie that does not open says why, and is not marked open');
  await shot(p, 'failed');

  // --- Search.
  await press(p, 'textbox', 'Search all movies');
  await p.keyboard.type('meadow 77');
  await waitText(p, /1[01] movies? found|\d+ movies found/);
  const hits = await rows(p);
  check(hits[0] === 'Meadow 77, in Club › C', `hits show their folder: ${hits.slice(0, 2)}`);
  check(!(await names(p)).includes('Pause'), 'typing is not the player\'s keys');
  await shot(p, 'search');
  await p.keyboard.press('Enter');
  await waitText(p, /Meadow 77\.3mm: \d+ scenes/);
  await p.keyboard.press('Escape');
  await waitRow(p, 'Meadow 77, open');
  check((await rows(p)).length < 120, `only the rows in view are made (${(await rows(p)).length} of ${MANY})`);

  await press(p, 'textbox', 'Search all movies');
  await p.keyboard.type('pack');
  await waitText(p, /2 movies found/);
  check((await rows(p)).map(r => r.split(',')[0]).join() === 'Apple,Pear', 'the search finds movies by their folder');
  await p.keyboard.press('Escape');

  // --- Keyboard.
  await press(p, 'textbox', 'Search all movies');
  await p.keyboard.type('robot');
  await waitText(p, /2 movies found/);
  const before = p.asked.length;
  await p.keyboard.press('ArrowDown');
  await p.waitForTimeout(300);
  await p.keyboard.press('ArrowDown');
  await p.waitForTimeout(300);
  check(p.asked.length === before, 'moving in the list opens nothing');
  await p.keyboard.press('Enter');
  await waitText(p, /robot 10\.3mm: \d+ scenes/);
  check(true, 'search, Down, Enter opens the row');
  await press(p, 'button', 'Clear the search');
  await waitRow(p, 'robot 10, open');
  check(true, 'clearing the search shows the open movie in its folder');
  // Tab from the search: the way up, All, Club, the list.
  await press(p, 'textbox', 'Search all movies');
  for (let i = 0; i < 4; i++) { await p.keyboard.press('Tab'); await p.waitForTimeout(100); }
  await p.keyboard.press('Backspace');
  await until(p, 'Club', async () => (await rows(p))[0]?.startsWith('A, folder'));
  await p.keyboard.press('ArrowDown');
  await p.waitForTimeout(200);
  await p.keyboard.press('Enter');
  await until(p, 'B', async () => (await rows(p)).some(r => r.startsWith('Bee')));
  check(true, 'Tab reaches the list, Backspace goes up, Enter opens a folder');

  // --- The next visit, and a link.
  const errors = p.errors;
  check(errors.length === 0, `no errors in the console: ${errors}`);
  const again = await open(own.base, '', { ctx: p.context() });
  await until(again, 'B again', async () => (await rows(again)).some(r => r.startsWith('Bee')));
  check(true, 'the folder is remembered');
  await again.context().close();
  const linked = await open(own.base, new URL(link).search);
  await until(linked, 'the link opens', async () => (await names(linked)).some(t => t.includes(`${ODD}.3mm: `) && /scenes/.test(t)));
  await waitRow(linked, `${ODD}, open`);
  check(true, 'a link to a movie opens it, in its folder');
  await linked.context().close();
  const sample = await open(own.base, '?movie=hospital&play');
  await waitText(sample, /HOSPITAL\.3MM: \d+ scenes/);
  check(true, '?movie= finds a sample by its name');
  await sample.context().close();

  for (const [want, of] of [['Club/boxD/D/Tour.3mm', 'Tour.3mm'], ['Club/boxD/D/tour.3mm', 'tour.3mm'], ['Club/boxD/D/\ufffd.3mm', '%FE.3mm'], ['Club/boxD/D/\ufffd (2).3mm', '%FF.3mm']]) {
    const c = await open(own.base, `?movie=${encodeURIComponent(want)}`);
    await waitText(c, /\.3mm: \d+ scenes/);
    const got = c.asked.filter(u => /\/data\/.*3mm$/i.test(u)).map(u => u.split('/').pop());
    check(got.join() === of && new URL(c.url()).searchParams.get('movie') === want, `?movie=${want} is that one: ${got}`);
    await c.context().close();
  }

  // --- Slow answers, held until let go.
  const hold = async (page, what) => {
    let go;
    const gate = new Promise(f => { go = f; });
    await page.route(what, async r => { await gate; await r.continue(); });
    return go;
  };
  const w = await (await browser.newContext({ viewport: { width: 1440, height: 900 } })).newPage();
  w.asked = [];
  w.on('request', r => w.asked.push(r.url()));
  const goSamples = await hold(w, '**/data/samples/files.tsv');
  const goMovie = await hold(w, /\/data\/.*\.3mm$/);
  await w.goto(`${own.base}player/`);
  // (The samples are not listed yet: Club is all there is.)
  await folder(w, 'A');
  await press(w, 'option', 'Robot 2');
  await waitText(w, /Robot 2\.3mm opens once the content is loaded/);
  check(!w.asked.some(u => /data\/content\/.*3cn/i.test(u)), 'a movie chosen before the content is asked for waits for it');
  const fetched = () => w.asked.filter(u => /\/data\/.*3mm$/i.test(u)).length;
  const click = async () => press(w, 'option', (await rows(w)).find(r => r.startsWith('Robot 2')));
  await click();
  goSamples();
  await until(w, 'the download', async () => fetched() > 0);
  for (let i = 0; i < 3; i++) {
    await click();
    await w.waitForTimeout(300);
  }
  goMovie();
  await waitText(w, /Robot 2\.3mm: \d+ scenes/);
  const times = fetched();
  check(times === 1, `and opens then; clicking it again while it downloads does not start over (${times} requests)`);
  await w.context().close();

  // --- A cached read given up leaves the cache as it was.
  if (secure) {
    const g = await open(own.base);
    const js = g.asked.find(u => /\/snippets\/.*web\.js/.test(u));
    const r = await g.evaluate(async ([js, url]) => {
      const { fetchBytes } = await import(js);
      const asked = () => performance.getEntriesByName(url).length;
      const out = [];
      const get = on => fetchBytes(url, 'cancel-test', -1, '', on).then(r => r.cached, e => String(e));
      out.push(await get(() => true), asked(), await get(() => false), asked(), await get(() => true), asked());
      const cache = await caches.open('cancel-test');
      await cache.put(url, new Response(new Uint8Array(3)));
      out.push(await fetchBytes(url, 'cancel-test', 4, '', () => true).then(r => r.cached, e => /4 bytes expected/.test(e)), !!await cache.match(url));
      await caches.delete('cancel-test');
      return out;
    }, [js, `${own.base}data/samples/files.tsv`]);
    check(r[0] === false && r[1] === r[3] && /cancelled/.test(r[2]) && r[4] === true && r[5] === r[1], `a cached read given up: no new download, still cached: ${r}`);
    check(r[6] === true && r[7] === false, 'a wrong cached answer is still dropped and fetched again');
    await g.context().close();
  }

  // --- Scrolling a long folder: frames keep coming.
  const s = await open(own.base);
  await waitText(s, CONTENT);
  await folder(s, 'Club');
  await folder(s, 'C');
  const at = await box(s, 'option', 'Meadow 5');
  await s.mouse.move(at.x + 50, at.y);
  const timing = s.evaluate(() => new Promise(res => {
    const t = []; let last = performance.now();
    const f = now => { t.push(now - last); last = now; if (t.length < 120) requestAnimationFrame(f); else res(t.sort((a, b) => a - b)); };
    requestAnimationFrame(f);
  }));
  for (let i = 0; i < 40; i++) { await s.mouse.wheel(0, 400); await s.waitForTimeout(16); }
  const t = await timing;
  console.log(`  scrolling: frame interval median ${t[60].toFixed(1)} ms, 95 % ${t[114].toFixed(1)} ms, worst ${t[119].toFixed(1)} ms`);
  check(t[114] < 60 && !(await rows(s)).includes('Meadow 0'), 'a long folder scrolls');
  await s.context().close();

  // --- A phone.
  const m = await open(own.base, '', { viewport: { width: 390, height: 844 }, deviceScaleFactor: 2, hasTouch: true, isMobile: true });
  await until(m, 'the content', async () => !(await names(m)).some(t => /No content loaded/.test(t)));
  await press(m, 'button', 'Show the movie list');
  await folder(m, 'Club');
  await folder(m, 'A');
  await shot(m, 'phone-folder');
  const row = await box(m, 'option', 'Robot 2');
  check(row.h >= 36, `rows are high enough for fingers (${row.h})`);
  await press(m, 'option', 'Robot 2');
  await until(m, 'it opens', async () => (await names(m)).some(t => /scene 1\/\d/.test(t)));
  check(!(await rows(m)).includes('Robot 2, open'), 'choosing a movie closes the list');
  await shot(m, 'phone-movie');
  await m.context().close();

  // --- Only samples: the plain list, and nothing more is asked for.
  const q = await open(plain.base);
  await waitText(q, CONTENT);
  check((await rows(q)).length === 16 && !(await names(q)).includes('Search all movies'), 'one folder is a plain list');
  await shot(q, 'samples-only');
  await q.context().close();
  // The site on a plain host: no list, so no request for one.
  const n = await open(host.base);
  await until(n, 'the samples', async () => (await rows(n)).length === 16);
  check(!n.asked.some(u => /data\/movies/.test(u)) && n.errors.length === 0, 'without a movie list nothing is asked for');
} catch (e) {
  failed++;
  console.log('FAIL:', e.message);
} finally {
  await browser.close();
  own.stop();
  plain.stop();
  host.stop();
  fs.rmSync(tmp, { recursive: true, force: true });
}
process.exit(failed ? 1 : 0);
