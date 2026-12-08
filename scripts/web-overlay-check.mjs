// Checks the web stage overlay's scaling (docs/performance.md): at each device pixel
// ratio, the player paused on a movie's first picture, once on Rune's CPU canvas (the
// overlay shows the stage) and once through WebGL2 on this machine's GPU (Rune draws it).
// Reports, for the overlay, pixels whose colour is not in the frame (must be 0: nearest
// neighbour makes no new colours), and how many device pixels of the stage differ between
// the two screenshots.
//
//   BASE=http://localhost:8000/ node scripts/web-overlay-check.mjs [MOVIE] [--dpr 1,1.5,2]
//
// BASE is a site built by scripts/web-site.sh with --content and --samples (as for
// scripts/web-perf.mjs; PLAYWRIGHT and CHROMIUM likewise). The stage is the player's at
// a 1280×800 window. The GPU run needs a GPU Chromium can use headless through ANGLE's
// OpenGL backend; pixels whose centre falls exactly on a texel edge may differ (the GPU
// rounds those either way).

const BASE = process.env.BASE || 'http://localhost:8000/';
const argv = process.argv.slice(2);
let movie = 'HOSPITAL', dprs = [1, 1.25, 1.5, 2, 3];
for (let i = 0; i < argv.length; i++) {
  if (argv[i] === '--dpr') dprs = argv[++i].split(',').map(Number);
  else if (argv[i].startsWith('--')) throw new Error(`unknown option ${argv[i]}`);
  else movie = argv[i];
}
const pw = await import(process.env.PLAYWRIGHT || 'playwright-core');
const chromium = pw.chromium ?? pw.default.chromium;
const exe = process.env.CHROMIUM || '/usr/bin/chromium';
// The player's stage at 1280×800 (CSS pixels).
const STAGE = { x: 300, y: 140, width: 980, height: 552 };

async function shot(dpr, gpu) {
  const b = await chromium.launch({ executablePath: exe, headless: true,
    args: gpu ? ['--use-angle=gl', '--ignore-gpu-blocklist', '--enable-gpu'] : [] });
  const ctx = await b.newContext({ viewport: { width: 1280, height: 800 }, deviceScaleFactor: dpr });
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
    const got = c.getContext('2d').getImageData(0, 0, c.width, c.height).data;
    const colours = new Set();
    for (let i = 0; i < f.data.length; i += 4) colours.add((f.data[i] << 16) | (f.data[i + 1] << 8) | f.data[i + 2]);
    let foreign = 0;
    for (let i = 0; i < got.length; i += 4) {
      if (got[i + 3] === 0) continue;
      if (got[i + 3] !== 255 || !colours.has((got[i] << 16) | (got[i + 1] << 8) | got[i + 2])) foreign++;
    }
    return { cpu, overlay: true, foreign };
  });
  const png = await p.screenshot({ clip: STAGE });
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

let bad = false;
for (const dpr of dprs) {
  const cpu = await shot(dpr, false);
  const gpu = await shot(dpr, true);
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
