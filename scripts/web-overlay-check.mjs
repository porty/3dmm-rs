// Checks the web stage overlay's scaling (docs/performance.md): at each device pixel
// ratio, the player paused on a movie's first picture, once on Rune's CPU canvas (the
// overlay shows the stage) and once through WebGL2 on this machine's GPU (Rune draws it).
// Reports, for the overlay, pixels whose colour is not in the frame (must be 0: nearest
// neighbour makes no new colours), and how many device pixels of the stage differ between
// the two screenshots.
//
//   BASE=http://localhost:8000/ node scripts/web-overlay-check.mjs [MOVIE] [--dpr 1,1.5,2]
//   BASE=http://localhost:8000/ node scripts/web-overlay-check.mjs [MOVIE] --holes [--dpr 1,1.5]
//
// --holes checks instead that what Rune draws over the stage shows through the overlay
// (`ViewOptions::covers`), on the CPU canvas only: with the speed menu open, in full screen
// (the controls over the stage's bottom edge), and in full screen with the speed menu open
// over the controls (their rectangles overlap). In each, the page is shot with the overlay
// and with the overlay hidden: inside the menu's and the controls' rectangles the two must
// be the same (nothing covered there), and outside them on the stage they must differ
// (the overlay does show the picture).
//
// BASE is a site built by scripts/web-site.sh with --content and --samples (as for
// scripts/web-perf.mjs; PLAYWRIGHT and CHROMIUM likewise). The window is 1280×800; the
// stage is compared where the overlay canvas is. The GPU run needs a GPU Chromium can use
// headless through ANGLE's OpenGL backend; pixels whose centre falls exactly on a texel
// edge may differ (the GPU rounds those either way).

const BASE = process.env.BASE || 'http://localhost:8000/';
const argv = process.argv.slice(2);
let movie = 'HOSPITAL', dprs = [1, 1.25, 1.5, 2, 3], holes = false;
for (let i = 0; i < argv.length; i++) {
  if (argv[i] === '--dpr') dprs = argv[++i].split(',').map(Number);
  else if (argv[i] === '--holes') holes = true;
  else if (argv[i].startsWith('--')) throw new Error(`unknown option ${argv[i]}`);
  else movie = argv[i];
}
const pw = await import(process.env.PLAYWRIGHT || 'playwright-core');
const chromium = pw.chromium ?? pw.default.chromium;
const exe = process.env.CHROMIUM || '/usr/bin/chromium';
// The window (CSS pixels). The stage is compared where the CPU run's overlay canvas is
// (the layout is the same in both runs).
const SIZE = { width: 1280, height: 800 };

async function shot(dpr, gpu, stage) {
  const b = await chromium.launch({ executablePath: exe, headless: true,
    args: gpu ? ['--use-angle=gl', '--ignore-gpu-blocklist', '--enable-gpu'] : [] });
  const ctx = await b.newContext({ viewport: SIZE, deviceScaleFactor: dpr });
  const p = await ctx.newPage();
  // The frame the overlay was given: the frame-sized ImageData it copies it into.
  await p.addInitScript(() => {
    const Img = globalThis.ImageData;
    globalThis.ImageData = class extends Img {
      constructor(...a) { super(...a); if (this.width === 544) globalThis.__frame = this; }
    };
  });
  await p.goto(`${BASE}player/?movie=${movie}`);
  await p.waitForTimeout(12000);
  const state = await p.evaluate(() => {
    const c = document.querySelector('canvas[data-mm-stage]');
    const cpu = !!document.querySelector('canvas[data-rune-cpu]');
    const f = globalThis.__frame;
    if (!c || c.style.display === 'none' || !f) return { cpu, overlay: false };
    const r = c.getBoundingClientRect();
    const stage = { x: r.x, y: r.y, width: r.width, height: r.height };
    const got = c.getContext('2d').getImageData(0, 0, c.width, c.height).data;
    const colours = new Set();
    for (let i = 0; i < f.data.length; i += 4) colours.add((f.data[i] << 16) | (f.data[i + 1] << 8) | f.data[i + 2]);
    let foreign = 0;
    for (let i = 0; i < got.length; i += 4) {
      if (got[i + 3] === 0) continue;
      if (got[i + 3] !== 255 || !colours.has((got[i] << 16) | (got[i + 1] << 8) | got[i + 2])) foreign++;
    }
    return { cpu, overlay: true, foreign, stage };
  });
  const png = await p.screenshot({ clip: stage ?? state.stage ?? { x: 0, y: 0, ...SIZE } });
  await b.close();
  return { state, png };
}

async function differing(a, b) {
  const br = await chromium.launch({ executablePath: exe, headless: true });
  const p = await br.newPage();
  const r = await p.evaluate(async ([a, b]) => {
    const load = async s => {
      const im = new Image();
      im.src = 'data:image/png;base64,' + s;
      await im.decode();
      const c = new OffscreenCanvas(im.width, im.height);
      const x = c.getContext('2d');
      x.drawImage(im, 0, 0);
      return x.getImageData(0, 0, im.width, im.height);
    };
    const [A, B] = [await load(a), await load(b)];
    if (A.width !== B.width || A.height !== B.height) return null;
    let n = 0;
    for (let i = 0; i < A.data.length; i += 4) {
      if (A.data[i] !== B.data[i] || A.data[i + 1] !== B.data[i + 1] || A.data[i + 2] !== B.data[i + 2]) n++;
    }
    return [n, A.width * A.height];
  }, [a.toString('base64'), b.toString('base64')]);
  await br.close();
  return r;
}

// The a11y mirror's element for a role (and name): Rune places mirror nodes where it draws.
async function box(p, role, name) {
  return p.evaluate(([role, name]) => {
    const e = [...document.querySelectorAll(`[data-rune-a11y] [role="${role}"], [data-rune-a11y] ${role}`)]
      .find(e => name === undefined || (e.getAttribute('aria-label') || e.textContent || '').trim().startsWith(name));
    if (!e) return null;
    const r = e.getBoundingClientRect();
    return r.width > 0 ? { x: r.x, y: r.y, width: r.width, height: r.height } : null;
  }, [role, name]);
}

// Device pixels inside `inside` rectangles (and outside all of them, within `stage`) that
// differ between two screenshots of the whole page.
async function compareRegions(a, b, dpr, stage, inside) {
  const br = await chromium.launch({ executablePath: exe, headless: true });
  const p = await br.newPage();
  const r = await p.evaluate(async ([a, b, dpr, stage, inside]) => {
    const load = async s => {
      const im = new Image();
      im.src = 'data:image/png;base64,' + s;
      await im.decode();
      const c = new OffscreenCanvas(im.width, im.height);
      const x = c.getContext('2d');
      x.drawImage(im, 0, 0);
      return x.getImageData(0, 0, im.width, im.height);
    };
    const [A, B] = [await load(a), await load(b)];
    // Whole device pixels of a CSS rectangle, a pixel in from each edge (edges are shared
    // with what is around them, and antialiased).
    const dev = r => [Math.ceil(r.x * dpr) + 1, Math.ceil(r.y * dpr) + 1,
      Math.floor((r.x + r.width) * dpr) - 1, Math.floor((r.y + r.height) * dpr) - 1];
    const ins = inside.map(dev);
    const [sx0, sy0, sx1, sy1] = dev(stage);
    let inDiff = 0, inAll = 0, outDiff = 0, outAll = 0;
    for (let y = sy0; y < sy1; y++) {
      for (let x = sx0; x < sx1; x++) {
        const i = (y * A.width + x) * 4;
        const d = A.data[i] !== B.data[i] || A.data[i + 1] !== B.data[i + 1] || A.data[i + 2] !== B.data[i + 2];
        const isIn = ins.some(([x0, y0, x1, y1]) => x >= x0 && x < x1 && y >= y0 && y < y1);
        // A pixel just outside a rectangle may be its edge or shadow: not counted outside.
        const near = ins.some(([x0, y0, x1, y1]) => x >= x0 - 24 && x < x1 + 24 && y >= y0 - 24 && y < y1 + 24);
        if (isIn) { inAll++; if (d) inDiff++; } else if (!near) { outAll++; if (d) outDiff++; }
      }
    }
    return { inDiff, inAll, outDiff, outAll };
  }, [a.toString('base64'), b.toString('base64'), dpr, stage, inside]);
  await br.close();
  return r;
}

async function checkHoles(dpr) {
  const b = await chromium.launch({ executablePath: exe, headless: true });
  const ctx = await b.newContext({ viewport: SIZE, deviceScaleFactor: dpr });
  const p = await ctx.newPage();
  await p.goto(`${BASE}player/?movie=${movie}`);
  await p.waitForTimeout(12000);
  const overlayBox = () => p.evaluate(() => {
    const c = document.querySelector('canvas[data-mm-stage]');
    if (!c || c.style.display === 'none') return null;
    const r = c.getBoundingClientRect();
    return { x: r.x, y: r.y, width: r.width, height: r.height };
  });
  const click = async r => p.mouse.click(r.x + r.width / 2, r.y + r.height / 2);
  let bad = false;
  // The controls' rectangles as last found (an open menu is modal: the a11y mirror leaves
  // out what is behind it).
  let controls = [];
  const run = async name => {
    await p.waitForTimeout(1200);
    const stage = await overlayBox();
    if (!stage) {
      console.log(`dpr ${dpr} ${name}: no overlay (not on the CPU canvas?)`);
      bad = true;
      return;
    }
    const menu = await box(p, 'menu');
    const found = [await box(p, 'toolbar', 'Playback'),
      await box(p, 'slider', 'Position in the movie')].filter(Boolean);
    if (!menu || found.length) controls = found;
    const covers = [menu, ...controls].filter(Boolean);
    // The controls lie over the stage only in full screen.
    const over = covers.filter(c => c.y < stage.y + stage.height && c.y + c.height > stage.y);
    const withOverlay = await p.screenshot();
    await p.evaluate(() => { document.querySelector('canvas[data-mm-stage]').style.visibility = 'hidden'; });
    await p.waitForTimeout(100);
    const without = await p.screenshot();
    await p.evaluate(() => { document.querySelector('canvas[data-mm-stage]').style.visibility = ''; });
    const r = await compareRegions(withOverlay, without, dpr, stage, over);
    const ok = r.inDiff === 0 && r.outDiff > 0 && over.length > 0;
    bad ||= !ok;
    console.log(`dpr ${dpr} ${name}: ${over.length} rectangles over the stage; ` +
      `${r.inDiff} of ${r.inAll} pixels in them covered by the overlay (must be 0); ` +
      `${r.outDiff} of ${r.outAll} stage pixels outside them show the overlay (must be > 0)` +
      (ok ? '' : '  FAIL'));
  };
  const speed = async () => {
    const r = await p.evaluate(() => {
      const e = [...document.querySelectorAll('[data-rune-a11y] button')]
        .find(e => (e.getAttribute('aria-label') || e.textContent || '').trim().startsWith('Playback speed'));
      const r = e?.getBoundingClientRect();
      return r ? { x: r.x, y: r.y, width: r.width, height: r.height } : null;
    });
    if (!r) throw new Error('no speed button');
    await click(r);
  };
  await speed();
  await run('speed menu');
  await p.keyboard.press('Escape');
  await p.waitForTimeout(500);
  await p.keyboard.press('f');
  await run('full screen');
  await speed();
  await run('full screen, speed menu (over the controls)');
  await b.close();
  return bad;
}

if (holes) {
  let bad = false;
  for (const dpr of dprs) bad = (await checkHoles(dpr)) || bad;
  process.exit(bad ? 1 : 0);
}

let bad = false;
for (const dpr of dprs) {
  const cpu = await shot(dpr, false);
  const gpu = await shot(dpr, true, cpu.state.stage);
  if (!cpu.state.overlay) {
    console.log(`dpr ${dpr}: no overlay on the CPU canvas`);
    bad = true;
    continue;
  }
  const d = gpu.state.cpu ? null : await differing(cpu.png, gpu.png);
  bad ||= cpu.state.foreign > 0;
  console.log(`dpr ${dpr}: ${cpu.state.foreign} overlay pixels in colours not in the frame; ` +
    (d ? `${d[0]} of ${d[1]} stage pixels differ from Rune's drawing on the GPU`
      : 'no GPU drawing to compare with (Rune stayed on its CPU canvas)'));
}
process.exit(bad ? 1 : 0);
