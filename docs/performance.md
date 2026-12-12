# Playback performance

Why the web player lagged, how playback cost is measured, and what each optimisation
bought. All figures come from one machine (below). Every optimisation leaves the rendered
pictures pixel-identical: the benchmark hashes every picture the session presents (the
framebuffer handed to the GUI), and the hashes before and after match for every movie
and every mode. What the browser then shows is a separate question: how the stage is
scaled to the screen. The overlay canvas (below) was checked against Rune's own drawing
with screenshots.

## Machine

- AMD Ryzen 9 9950X3D (16 cores, 32 threads), 62 GB, NVIDIA GeForce RTX 3090, Linux 7.2.
- rustc 1.100.1, release profile of the workspace (`opt-level = 3`, thin LTO, one codegen
  unit). Node 26.12, wasmtime 51.0, Chromium 155 (headless, through `playwright-core`).
- `perf` and samply could not be used (`perf_event_paranoid = 2`, no root). Profiles came
  from node's `--cpu-prof` on the wasm32-wasip1 benchmark, from Chromium's DevTools
  profiler on a `--names` build, and from temporary timers in the stage render.

## Root cause of the lag in the browser

The movie itself is cheap: 3DMM plays at 6 frames per second, and rendering one stage
picture took about 0.6 ms natively and 0.7 ms as wasm. That is under 1 % of a CPU core.

The lag came from how the page was drawn. Rune, the GUI framework, draws with WebGPU.
When the browser has no WebGPU adapter, Rune falls back to its CPU canvas. This is the case
in Firefox and in Chromium on Linux by default, and Rune also turns down software adapters.

On the CPU canvas, Rune paints the whole window in wasm by emulating its shader for every
device pixel, at about 25 ns per pixel. Each new movie picture means repainting the
scaled-up stage. In a 1920×1080 window at 1× DPI the stage covers about 1.5 million
device pixels, so a repaint costs about 37 ms. At 2× DPI it covers about 5.9 million,
which costs about 145 ms. During transitions
(dissolves, fades) the picture changes on every 60 Hz display frame, so this happens on
every frame.

The main thread was therefore 50 % busy at 1×. At 2× it was saturated: 7 frames per
second, with the movie's 6 fps pictures and the sound clock drifting apart.

There were three fixes, in order of effect:

1. **WebGL2 instead of the CPU canvas.** Rune's opt-in `webgl` feature uses the GPU through
   WebGL2 when WebGPU is missing. Linux browsers have WebGL2 almost everywhere.
2. **The stage in a canvas of its own.** This covers the case where Rune still paints on the
   CPU, for example with no GPU or WebGL blocklisted. `FramebufferView` with
   `ViewOptions::overlay` puts the picture into a DOM `<canvas>` laid over the stage's
   place. Rune then repaints only what changes in its own UI, such as the clock text, so
   a movie picture no longer costs a full-window software paint.

   The canvas has one pixel per device pixel. JavaScript scales the picture into it the
   way Rune draws an image, then puts it with one `putImageData`:
   - the image covers the device pixels between its rounded edges;
   - each pixel shows the texel under its centre (nearest neighbour), using column and
     row maps computed once per size, with repeated rows copied;
   - a view that filters linearly is drawn with `drawImage` and smoothing instead.

   The canvas's edges sit on pixels that are whole in both CSS and device units, because
   Chrome otherwise moves a fractional CSS edge by a device pixel, or stretches the canvas
   by one. The first version let the browser scale a frame-sized canvas with CSS
   `image-rendering: pixelated`. That is not exact at fractional scales (544 texels onto
   816 device pixels): browsers may scale by a whole factor and then smooth the rest,
   which creates colours that are not in the picture.

   `scripts/web-overlay-check.mjs` compares, at device pixel ratios 1 to 3, the overlay
   on the CPU canvas with Rune's own drawing through WebGL2 on the same frame:
   - no overlay pixel has a colour outside the frame;
   - at 1.25, 1.5, 1.75, 2.5 and 3 the two are identical;
   - at 1 and 2, 0.12 % and 0.13 % of the stage's pixels differ, all in the columns where
     a pixel centre falls exactly on a texel edge (x = 122, 367, 612, 857… at 1×), which
     the GPU's float rounding resolves either way. Once Rune switches to a GPU
   surface, the overlay hides and the picture goes back into Rune's scene. Every poll
   checks for this switch, so it also happens while a movie is paused.

   The overlay has some limits:
   - It sits above Rune's canvas. Anything Rune draws over the stage is hidden under it,
     unless the view names it in `ViewOptions::covers`: the player's menus and its
     full-screen controls are cut out of the overlay (`clip-path`). The player and the
     actor viewer use it, but not the editor, whose text tool works on the stage itself.
   - It is placed where the stage was laid out in the previous frame. After a layout
     change it can lag one frame behind, and after a change of device pixel ratio with no
     layout change it keeps its old size until the next one.
   - Exact scaling costs: the scaled picture is put whole, 8.6 MB per new picture at 2×
     DPI. Letting the browser scale cost about a third less main-thread time at 2× (see
     below), but it was not exact.
   - Its canvas is removed when the view is dropped.
3. **Less work per picture in our own code.** See the native tables below. This matters
   most in the GPU and overlay cases, where our renderer is now the largest remaining cost.

## Results: browser

Measured with `scripts/web-perf.mjs`: headless Chromium, the player playing a sample
movie with `?play`, measured for 15 s starting about 1 s into playback. *Main thread* is
Chrome's `TaskDuration` per wall-clock second. *Before* is commit 45fc3b7, before this
work. *After* is the final tree.

| Movie, window | Drawn by | Before: main thread, frames/s | After: main thread, frames/s | After: drawn by |
|---|---|---|---|---|
| VENUS31, 1920×1080 @1× | CPU canvas | 516.6 ms/s, 48.8/s (p95 39.6 ms) | 104.1 ms/s, 60/s (p95 2.9 ms) | CPU canvas + overlay |
| VENUS31, 1920×1080 @2× | CPU canvas | 993.5 ms/s, **7.1/s** (p95 151 ms) | 206.2 ms/s, 60/s (p95 5.3 ms) | CPU canvas + overlay |
| VENUS31, 1920×1080 @1×, GPU enabled | CPU canvas (WebGPU adapter is software → declined) | 539.9 ms/s, 48.1/s | 63.9 ms/s, 60/s | WebGL2 |
| HOSPITAL, 1920×1080 @1× | CPU canvas | 292.4 ms/s, 54.6/s (p95 40.8 ms) | 120.7 ms/s, 60/s (p95 2.9 ms) | CPU canvas + overlay |
| HOSPITAL, 1920×1080 @2× | CPU canvas | 721.8 ms/s, 26.3/s (p95 154 ms) | 278.9 ms/s, 60/s (p95 5.5 ms) | CPU canvas + overlay |
| HOSPITAL, 1920×1080 @1×, GPU enabled | CPU canvas | 443.0 ms/s, 48.4/s | 70.9 ms/s, 60/s | WebGL2 |

So the main thread does 2.4–8.4× less work, and the frame rate holds at 60/s in every
case. The overlay's exact scaling is most of the difference between the CPU-canvas and
WebGL2 rows. With the browser scaling the overlay instead (not exact), the CPU-canvas rows
were 83, 130, 86 and 142 ms/s. Most of the remaining 50–55 ms/s of script time in the
WebGL2 rows is Rune running its own 60 Hz frame loop. The stage render is about 2.4 ms/s
of it (see below).

The player's new layout (controls below the stage, menus, full screen; 2026-12-08) costs
nothing measurable. Same method, VENUS31 at 1920×1080, the commit before it against the
one after, on the same day: CPU canvas 117.7 → 117.9 ms/s at 1× and 223.3 → 221.5 ms/s at
2×, WebGL2 88.9 → 88.7 ms/s, 60 frames/s in each. (These runs are slower than the table's
on both sides; the machine was busier.) The benchmark hashes below are unchanged.

Wasm sizes (raw / gzip) grow because of WebGL. For the player, measured on release
builds of commit 45fc3b7 and of this tree, 11.9 / 4.7 MB becomes 14.8 / 5.7 MB. Earlier
builds listed in web.md were 11.7 / 4.6 MB. See [web.md](web.md#performance) for all the apps.

## Results: native and wasm, per tick

`cargo bench -p mm-playback` plays movies headlessly through the player's `Session`,
the same way the movie player's `App::tick` does. Each 60 Hz tick does four things:

- advances the movie clock;
- plans smooth motion;
- asks what is shown;
- if that changed, gets the picture and copies it into a framebuffer.

A counting global allocator records allocations (count and bytes) per tick.

The bench reports two kinds of figure:

- *tick*: every display tick.
- *pic*: only the ticks that presented a new picture.

`cpu` is the summed tick time per second of movie. All 16 sample movies on the 3DMM CD
were played to the end (2647 s of movie, 158 848 ticks, 35 167 pictures), faithful
rendering at 1×.

| All 16 movies, faithful 1× | tick mean | p50 | p95 | max | allocs/tick | KiB/tick | pic mean | allocs/pic | cpu |
|---|---|---|---|---|---|---|---|---|---|
| native, before | 0.133 ms | 0.000 | 0.734 | 10.5 | 93.5 | 387.4 | 0.600 ms | 422.5 | 7.97 ms/s |
| native, after | **0.040 ms** | 0.000 | 0.244 | 11.1 | **18.2** | **16.3** | 0.179 ms | 82.3 | 2.38 ms/s |
| wasm (node), before | 0.149 ms | 0.000 | 0.791 | 13.1 | 93.5 | 387.0 | 0.674 ms | 422.5 | 8.96 ms/s |
| wasm (node), after | **0.040 ms** | 0.000 | 0.269 | 15.2 | **18.2** | **16.1** | 0.179 ms | 82.3 | 2.38 ms/s |
| wasm (wasmtime), before | 0.170 ms | 0.000 | 0.918 | 14.1 | 93.5 | 387.0 | 0.769 ms | 422.5 | 10.22 ms/s |
| wasm (wasmtime), after | **0.042 ms** | 0.000 | 0.282 | 15.0 | **18.2** | **16.1** | 0.188 ms | 82.3 | 2.51 ms/s |

The wasm runs are the same benchmark built for `wasm32-wasip1`. Node uses V8, the engine
in Chromium. The max is a movie's first picture, which includes loading its background.

Other modes, on four or two movies capped at 60 s or 30 s (see the commands below):

| Mode | tick mean before → after | allocs/tick | KiB/tick | cpu |
|---|---|---|---|---|
| smooth (truecolor, 2× supersampled), 4 movies | 0.630 → 0.386 ms | 95.4 → 34.6 | 893.9 → 43.3 | 37.8 → 23.2 ms/s |
| smooth motion, 4 movies | 0.567 → 0.277 ms | 446.4 → 46.1 | 1603 → 46.4 | 34.0 → 16.7 ms/s |
| smooth + smooth motion, 2 movies | 2.475 → 1.624 ms | 461.6 → 68.6 | 3367 → 63.8 | 148.6 → 97.5 ms/s |
| wasm (node), smooth motion, 4 movies | 0.627 → 0.228 ms | 446.4 → 46.1 | 1601 → 45.1 | 37.6 → 13.7 ms/s |

Per movie, native, faithful 1× (wasm under node is within about 20 %):

| Movie | length | pictures | tick mean (ms) | pic p95 (ms) | allocs/tick | KiB/tick |
|---|---|---|---|---|---|---|
| BONGO | 28 s | 384 | 0.116 → 0.023 | 0.802 → 0.270 | 40.7 → 2.9 | 354.6 → 9.7 |
| BOOOOOO | 32 s | 625 | 0.175 → 0.031 | 0.796 → 0.315 | 99.7 → 3.1 | 401.5 → 10.1 |
| CITYTOUR | 68 s | 1042 | 0.132 → 0.025 | 0.799 → 0.076 | 4.3 → 3.4 | 357.7 → 22.1 |
| GRAVEYRD | 49 s | 711 | 0.148 → 0.039 | 1.334 → 0.828 | 103.6 → 3.3 | 354.6 → 9.8 |
| HAUNTED | 83 s | 1131 | 0.120 → 0.027 | 0.803 → 0.060 | 1.5 → 0.4 | 348.4 → 22.1 |
| HOSPITAL | 136 s | 1879 | 0.180 → 0.069 | 1.611 → 1.032 | 160.5 → 4.5 | 368.4 → 11.2 |
| JUNGLE | 129 s | 2271 | 0.158 → 0.031 | 0.800 → 0.273 | 46.5 → 1.8 | 382.6 → 19.0 |
| MESSAGE | 140 s | 2551 | 0.185 → 0.045 | 1.906 → 1.313 | 48.9 → 7.4 | 382.3 → 9.0 |
| SPACE | 202 s | 2588 | 0.150 → 0.053 | 1.790 → 1.240 | 76.1 → 9.1 | 370.9 → 8.1 |
| SPROG | 340 s | 4991 | 0.141 → 0.036 | 0.974 → 0.566 | 85.7 → 12.1 | 389.7 → 12.1 |
| TERROR | 644 s | 5356 | 0.091 → 0.039 | 1.343 → 0.838 | 139.6 → 22.2 | 366.8 → 15.8 |
| THEBOOK | 248 s | 3198 | 0.120 → 0.031 | 1.046 → 0.606 | 65.2 → 10.3 | 352.1 → 11.1 |
| THELODGE | 44 s | 462 | 0.097 → 0.027 | 0.806 → 0.400 | 86.0 → 10.0 | 325.5 → 14.5 |
| THETHIEF | 154 s | 4088 | 0.228 → 0.027 | 0.800 → 0.308 | 55.1 → 14.5 | 486.3 → 11.8 |
| VENUS31 | 212 s | 2574 | 0.132 → 0.061 | 1.766 → 1.240 | 122.2 → 85.9 | 516.4 → 50.5 |
| WHERE | 137 s | 1316 | 0.087 → 0.028 | 0.564 → 0.228 | 104.5 → 14.9 | 358.3 → 12.4 |

### What each step bought (native, all 16 movies, faithful 1×)

| Step | tick mean | allocs/tick | KiB/tick | pic mean |
|---|---|---|---|---|
| before | 0.133 ms | 93.5 | 387.4 | 0.600 ms |
| `Session::image` returns a reference; transitions blend into a reused buffer | 0.119 ms | 93.3 | 243.5 | 0.536 ms |
| the stage render reuses its target, picture and draw lists; no allocations per face | 0.093 ms | 18.2 | 16.1 | 0.422 ms |
| transitions stepped incrementally (`Dissolver`); the background drawn once per view | 0.049 ms | 18.2 | 16.3 | 0.223 ms |
| exact span per raster row; palette expansion through a `u32` table; no black fill under a covered stage | 0.042 ms | 18.2 | 16.3 | 0.187 ms |
| texel lookup without integer division in the usual cases | 0.040 ms | 18.2 | 16.3 | 0.179 ms |

What each change does:

- **Picture buffers.** Before, every presented picture was cloned out of the session.
  Every transition tick allocated a new blended image, and every stage render allocated a
  new BRender target (colour, coverage and depth: about 1.0 MB at 544×306 indexed,
  6 bytes per pixel, or 1.3 MB truecolour, 8 bytes per pixel), a new RGBA
  picture, and the per-object and per-face vertex lists.

  Now `Session` keeps its pictures and a small pool of spares. `Session::image` returns a
  reference to the picture. `FrameRenderer::render_into` renders into a picture the caller
  owns. `Frame` keeps its light and vertex scratch space, and the projected vertices of a
  clipped face go into a fixed array on the stack instead of a new `Vec`.

- **Background once.** Every picture used to start by compositing the background
  (picture plus depth) into the target pixel by pixel. Now the cleared target is kept for
  as long as the view, size and mode stay the same. The view is identified by a `Weak`
  reference, so it does not keep a view the view cache dropped alive. Each picture copies it
  with `copy_from`, which is a `memcpy`, and then draws the actors with
  `Renderer::draw`, which does not clear.

- **Transitions.** A dissolve compares each pixel's fixed random rank with the progress,
  so between two ticks only the pixels whose rank lies between the old and new progress
  change. `Dissolver` orders the pixels by rank and updates only those. The order is
  computed again only when the pixel count changes, with a linear radix sort on the
  24-bit ranks. At 1920×1080 the first step of a transition takes 15 ms natively,
  including drawing the whole picture once; with a comparison sort it took 33 ms. Each
  later step takes under 0.1 ms. The floating-point test `r < p` is replaced by the equivalent integer test
  `k < ceil(p · 2²⁴)`, where `k` is the rank's top 24 bits. The tests compare every kind
  of transition against the old code over 1001 steps and at the edge values.

- **Rasteriser.**
  - Each row's span inside the triangle is now computed exactly from the edge functions,
    instead of testing every pixel of the bounding box. The spans hold the same pixels
    with the same edge values.
  - `Texture::texel` avoids `rem_euclid` when the coordinate is already inside the
    texture or the size is a power of two.
  - Indexed-to-RGBA expansion is one table lookup and one OR per pixel.

### Memory kept for speed

The buffers that are now reused stay allocated between pictures:

- `FrameRenderer` keeps a second target holding the drawn background, as well as the
  target it draws into. Video export counts both in its per-thread memory estimate.
- `Session` keeps up to seven pictures of the output size: the current and previous
  pictures, the blend scratch, a black picture, two spares and the transition output.
  That is about 4.6 MB at 544×306, but about 230 MB at 4K (3840×2160).
- `Dissolver` keeps the pixel order for transitions: two `Vec<u32>` (the pixels sorted by
  rank, and their ranks), 8 bytes per output pixel. That is 1.3 MB at 544×306 and about
  66 MB at 4K. It builds them only when the output size changes. While sorting, at most
  two such arrays exist at once (8 bytes per pixel again, plus 16 KiB of counts), and
  arrays of an old size are freed first.

Changing the render settings frees all of these.

### Targets

| Target | Native | wasm (node / wasmtime) | Browser (main thread, CPU canvas, 1920×1080) |
|---|---|---|---|
| CPU per played frame ≤ 20 % of before (5×) | 30 % (3.3×): not reached | 27 % / 25 % (3.7× / 4.0×): not reached | WebGL2: 12 % and 16 % (8.4×, 6.2×), reached. CPU canvas with the exact overlay: VENUS31 20 % at 1× and 21 % at 2× (5.0×, 4.8×), HOSPITAL 41 % and 39 % (2.4×, 2.6×), not reached for HOSPITAL |
| Allocations per frame −50 % | −81 % count, −96 % bytes: reached | −81 %, −96 %: reached | — |
| Pixel-identical output | identical hashes, every movie and mode | identical | — |

**Why the native and wasm 5× was not reached.** After these changes, rendering the
6 fps stage pictures is about 94 % of tick time. Timers in the stage render, over 3501
pictures of five movies, split the render like this:

- drawing the actors (transforming, lighting and rasterising about 37 objects, 1528 faces
  and 725 triangles per picture): about 69 % (324 µs per picture);
- resolving to RGBA: about 8 %;
- copying the cleared background: about 3 %;
- text: about 3 %;
- the rest (building the scene from the movie state): about 17 %.

Drawing visits about 23 600 pixels per picture and writes about 18 900. Each pixel costs
about 14 ns, setup included. For each pixel, the rasteriser:

- computes barycentric weights in `f64` from the exact integer edge functions;
- interpolates depth, shade and texture coordinates in `f32`;
- does a depth test, a texel fetch and a shade-table lookup.

Those floating-point steps fix the output bits. Getting another 1.5× out of this loop
would mean stepping the interpolants incrementally along a row, or vectorising across
pixels with a different evaluation order. Both round differently from the current code,
so some pixels would change, which the pixel-identical requirement rules out. The next
safe gains are smaller: specialising the inner loop per shading kind, and caching text
layout.

The *per picture* figure (pic mean, 0.600 → 0.179 ms, 3.4×) tells the same story.

In the browser, which is where the lag was, the target is met by a wide margin through
WebGL2, because the cost there was Rune's software paint and not our renderer.

On the CPU canvas it is met for VENUS31, but not for HOSPITAL. HOSPITAL's measured window
includes a fade, which presents a new picture on every 60 Hz frame. Each one is scaled
and put whole. Against the browser-scaled overlay, that adds 35 ms/s at 1× and 137 ms/s
at 2×, which is at most about 0.6 ms and 2.3 ms per picture at 60 pictures per second. Without the exact scaling, the
overlay was at 29 % and 20 % of before. Either way the lag is gone: 60 frames/s, with a
p95 frame under 6 ms against 40–154 ms before.

The remaining allocations (82 per picture on average) were not traced to their sources.
VENUS31 still makes about 86 allocations per tick, more than any other movie. That was not
investigated.

### Native and wasm hashes

For some movies the native and wasm benchmarks hash differently, both before and after
these changes. This comes from floating-point differences between the targets (for
example `f32` functions from the platform's libm). Hashes are compared native to native
and wasm to wasm.

## Editing 3-D text live

Every change of a selected 3-D text actor in the editor makes the movie, its library
content and the frame again, at most once per tick. `Movie::load_after` shares the content
the movie used before the change (only from the same library, unchanged since:
`Library::revision`). Median milliseconds per key typed (release build, the
machine busy with other work), *preview* being the saving and loading of the movie, with
the time before `load_after` in brackets:

| Movie | Command | Preview | Frame | Track and drawing |
|---|---:|---:|---:|---:|
| `JUNGLE` (124 KB) | 1.8 | 1.8 (14) | 0.4 | 10 |
| `VENUS31` (318 KB) | 1.9 | 2.9 (21) | 1.2 | 15 |
| `HOSPITAL` (456 KB) | 1.5 | 2.2 (60) | 1.0 | 21 |
| a community movie, 10 MB, 50 scenes | 2.3 | 29 (392) | 41 | 30 |
| 17 MB, 211 scenes | 2.7 | 88 (450) | 35 | 12 |
| 40 MB, 175 scenes | 3.8 | 166 (1133) | 343 | 19 |
| 49 MB, 724 scenes | 3.8 | 187 (1024) | 111 | 22 |

Where a picture takes over 100 ms, it waits until the typing stops for 0.25 s (at most
1.5 s), so the field never lags by more than one picture. In headless Chromium (wasm,
drawn on the CPU) typing in `JUNGLE` and `VENUS31` gives no task over 50 ms and no frame
over 35 ms. Measured with the ignored test `live_timing` of `movie-editor`
(`MM_LIVE_MOVIES`, a colon-separated list of movies).

## How to reproduce

Content: the open content files and the CD's sample movies (any 3DMM content directory
and `.3mm` files work). Use absolute paths.

```sh
export MM_CONTENT_DIR=/abs/path/to/content-files      # *.3cn, *.3th, *.chk
export MM_MOVIES_DIR=/abs/path/to/SAMPLES             # *.3mm

# Native: every movie, faithful 1×, 60 Hz
cargo bench -p mm-playback
# Other modes
cargo bench -p mm-playback -- --smooth --secs 60 VENUS31.3MM HOSPITAL.3MM JUNGLE.3MM SPACE.3MM
cargo bench -p mm-playback -- --motion --secs 60 VENUS31.3MM HOSPITAL.3MM JUNGLE.3MM SPACE.3MM
cargo bench -p mm-playback -- --smooth --motion --secs 30 VENUS31.3MM HOSPITAL.3MM
cargo bench -p mm-playback -- --audio HOSPITAL.3MM      # also the sound mixer's cost

# wasm: build, then run under wasmtime (or node's WASI)
cargo bench -p mm-playback --target wasm32-wasip1 --no-run
wasmtime run --dir=/ --env MM_CONTENT_DIR --env MM_MOVIES_DIR \
  target/wasm32-wasip1/release/build/mm-playback/*/out/playback-*.wasm
```

The first line of each movie's output ends with a hash of all its presented pictures.
An optimisation must leave it unchanged.

Browser:

```sh
scripts/web-site.sh /tmp/site --apps movie-player --content "$MM_CONTENT_DIR" --samples "$MM_MOVIES_DIR"
(cd /tmp/site && python3 -m http.server 8000) &
npm install playwright-core      # or point PLAYWRIGHT at an existing copy
BASE=http://localhost:8000/ node scripts/web-perf.mjs VENUS31 --secs 15 --size 1920x1080 --scale 1
BASE=http://localhost:8000/ node scripts/web-perf.mjs VENUS31 --secs 15 --size 1920x1080 --scale 2
BASE=http://localhost:8000/ node scripts/web-perf.mjs VENUS31 --secs 15 --size 1920x1080 --gpu
# The overlay's scaling against Rune's own drawing (needs the GPU run to work)
BASE=http://localhost:8000/ node scripts/web-overlay-check.mjs HOSPITAL --dpr 1,1.25,1.5,2,3
# Menus and full-screen controls show through the overlay (CPU canvas only)
BASE=http://localhost:8000/ node scripts/web-overlay-check.mjs HOSPITAL --holes --dpr 1,1.5,2
```

`--gpu` launches Chromium with `--use-angle=gl --ignore-gpu-blocklist --enable-gpu`, so
the machine's GPU is available through WebGL2. Headless Chromium's WebGPU adapter is
SwiftShader, which Rune declines. To see Rust names in `--profile OUT.cpuprofile`, build
with `scripts/web-site.sh … --names`. To compare against an older commit, build its site
from a `git worktree` and serve it on another port.
