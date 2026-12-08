// Frame cost of the web movie player in headless Chromium (docs/performance.md).
//
//   BASE=http://localhost:8000/ node scripts/web-perf.mjs [MOVIE] [--secs N] [--size WxH]
//        [--scale DPR] [--sound] [--smooth] [--motion] [--gpu] [--profile OUT.cpuprofile]
//
// BASE is a site built by scripts/web-site.sh (with --samples, and --soundfont for
// --sound). Opens `player/?movie=MOVIE&play` (default VENUS31), waits until it plays, then
// measures N seconds (default 20) of playback: the main thread's busy time (Chrome's
// TaskDuration), every requestAnimationFrame callback's duration (Rune draws a frame in
// one), and Rune's own CPU-canvas paint and put costs (`globalThis.__runeCpuFrames`).
// --sound clicks the stage first so the sound (and MIDI) plays too. --profile writes a
// DevTools CPU profile of the measured seconds (build with Rune's --names to see Rust
// function names). Needs `playwright-core` (PLAYWRIGHT: its module path or name) and a
// Chromium (CHROMIUM, default /usr/bin/chromium). Headless Chromium has no GPU adapter, so
// Rune paints on its CPU canvas, as it does in browsers without WebGPU (e.g. Firefox on
// Linux).

import { writeFileSync } from 'node:fs';

const BASE = process.env.BASE || 'http://localhost:8000/';
const argv = process.argv.slice(2);
let movie = 'VENUS31', secs = 20, size = [1280, 800], dpr = 1, sound = false, profile = null;
let keys = [], gpu = false;
for (let i = 0; i < argv.length; i++) {
  const a = argv[i];
  if (a === '--secs') secs = Number(argv[++i]);
  else if (a === '--size') size = argv[++i].split('x').map(Number);
  else if (a === '--scale') dpr = Number(argv[++i]);
  else if (a === '--sound') sound = true;
  else if (a === '--gpu') gpu = true;
  else if (a === '--smooth') keys.push('s');
  else if (a === '--motion') keys.push('b');
  else if (a === '--profile') profile = argv[++i];
  else if (a.startsWith('--')) throw new Error(`unknown option ${a}`);
  else movie = a;
}

const pw = await import(process.env.PLAYWRIGHT || 'playwright-core');
const chromium = pw.chromium ?? pw.default.chromium;
const browser = await chromium.launch({
  executablePath: process.env.CHROMIUM || '/usr/bin/chromium',
  headless: true,
  // --gpu: this machine's GPU through ANGLE's OpenGL backend, WebGPU allowed (headless
  // Chromium otherwise has only SwiftShader, which Rune declines).
  args: ['--autoplay-policy=no-user-gesture-required',
    ...(gpu ? ['--use-angle=gl', '--ignore-gpu-blocklist', '--enable-gpu', '--enable-unsafe-webgpu'] : [])],
});
const ctx = await browser.newContext({ viewport: { width: size[0], height: size[1] }, deviceScaleFactor: dpr });
const page = await ctx.newPage();
page.on('pageerror', e => console.log('PAGEERROR', String(e).slice(0, 300)));
page.on('console', m => { if (process.env.VERBOSE && m.type() !== 'log') console.log('CONSOLE', m.type(), m.text().slice(0, 300)); });
await page.addInitScript(() => {
  globalThis.__runeCpuFrames = [];
  globalThis.__raf = [];
  const raf = globalThis.requestAnimationFrame.bind(globalThis);
  globalThis.requestAnimationFrame = cb => raf(t => {
    const t0 = performance.now();
    try { cb(t); } finally { globalThis.__raf.push([t0, performance.now() - t0]); }
  });
});
const text = () => page.evaluate(() => [...document.querySelectorAll('[data-rune-a11y] *')]
  .map(e => (e.getAttribute('aria-label') || '').trim() || (e.children.length ? '' : (e.textContent || '').trim()))
  .filter(Boolean).join(' | '));
async function waitText(re, ms = 120000) {
  const t0 = Date.now();
  for (;;) {
    const t = await text();
    if (re.test(t)) return t;
    if (Date.now() - t0 > ms) throw new Error(`timeout waiting for ${re}: ${t.slice(0, 800)}`);
    await page.waitForTimeout(250);
  }
}

await page.goto(`${BASE}player/?movie=${movie}&play`);
await page.waitForSelector('canvas[data-rune-canvas]', { timeout: 60000 });
// Playing: the clock shows a time past 0:01.
await waitText(/· 0:0[1-9]\.\d \//);
const canvas = page.locator('canvas[data-rune-canvas]');
if (sound) {
  await canvas.click({ position: { x: 5, y: size[1] - 5 } });
}
for (const k of keys) await page.keyboard.press(k);
// Let the sound start (and the SoundFont load) before measuring, and the GPU take over
// from the CPU canvas where it will (up to 15 s).
await page.waitForTimeout(sound ? 6000 : 1000);
for (let i = 0; i < 60 && await page.evaluate(() => !!document.querySelector('canvas[data-rune-cpu]')) && gpu; i++) {
  await page.waitForTimeout(250);
}
const cdp = await ctx.newCDPSession(page);
await cdp.send('Performance.enable');
if (profile) {
  await cdp.send('Profiler.enable');
  await cdp.send('Profiler.setSamplingInterval', { interval: 200 });
  await cdp.send('Profiler.start');
}
const metric = async () => Object.fromEntries((await cdp.send('Performance.getMetrics')).metrics.map(m => [m.name, m.value]));
await page.evaluate(() => { globalThis.__runeCpuFrames.length = 0; globalThis.__raf.length = 0; });
const m0 = await metric();
const w0 = Date.now();
await page.waitForTimeout(secs * 1000);
const m1 = await metric();
const wall = (Date.now() - w0) / 1000;
const { raf, cpu } = await page.evaluate(() => ({ raf: globalThis.__raf.slice(), cpu: globalThis.__runeCpuFrames.slice() }));
if (profile) {
  const { profile: p } = await cdp.send('Profiler.stop');
  writeFileSync(profile, JSON.stringify(p));
}
const status = await text();

const stats = v => {
  if (!v.length) return '-';
  const s = [...v].sort((a, b) => a - b);
  const q = p => s[Math.round((s.length - 1) * p)];
  return `mean ${(v.reduce((a, b) => a + b, 0) / v.length).toFixed(2)} p50 ${q(0.5).toFixed(2)} p95 ${q(0.95).toFixed(2)} max ${s[s.length - 1].toFixed(2)} ms`;
};
const busy = (m1.TaskDuration - m0.TaskDuration) * 1000;
const script = (m1.ScriptDuration - m0.ScriptDuration) * 1000;
const drawer = await page.evaluate(() => document.querySelector('canvas[data-rune-cpu]') ? 'cpu canvas' : 'gpu');
console.log(`${movie} ${size.join('x')}@${dpr} ${drawer}${sound ? ' sound' : ''}${keys.length ? ' keys ' + keys.join('') : ''}: ${wall.toFixed(1)} s`);
console.log(`  main thread busy ${(busy / wall).toFixed(1)} ms/s (${(busy / wall / 10).toFixed(1)} %), script ${(script / wall).toFixed(1)} ms/s`);
console.log(`  rAF callbacks ${(raf.length / wall).toFixed(1)}/s: ${stats(raf.map(r => r[1]))}`);
if (cpu.length) {
  // Rows: [fill_us, paint_us, raster_us, put_us, swizzle_us, put_px].
  const col = i => cpu.map(c => c[i] / 1000);
  console.log(`  rune cpu-canvas frames ${(cpu.length / wall).toFixed(1)}/s, ${(cpu.reduce((a, c) => a + c[5], 0) / cpu.length / 1e3).toFixed(0)} kpx put per frame`);
  console.log(`    paint: ${stats(col(1))}`);
  console.log(`    put:   ${stats(col(3))}`);
}
console.log(`  status: ${status.split(' | ').filter(s => /· frame /.test(s)).slice(0, 2).join(' / ').slice(0, 200)}`);
await browser.close();
