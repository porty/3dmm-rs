# The web apps

The movie player, actor viewer and background viewer run in the browser, built for
`wasm32-unknown-unknown` with Rune's web target. They are deployed to GitHub Pages:

**<https://porty.github.io/3dmm-rs/>**: landing page, with `player/`, `actors/`,
`backgrounds/` and the `data/` they load.

![movie player in headless Chromium](img/web-player.png)

*The deployed player in headless Chromium (`player/?movie=HOSPITAL&play`), playing with
its sound (WebAudio) and MIDI music (GeneralUser GS). CPU canvas: the headless browser has no
usable GPU adapter. Before the first click the player looks like
[web-start.png](img/web-start.png) (“Turn sound on”); the viewers:
[web-actors.png](img/web-actors.png), [web-backgrounds.png](img/web-backgrounds.png); the
landing page: [web-landing.png](img/web-landing.png).*

## Layout of the site

```
index.html, favicon.svg     landing page (web/index.html): links, how to use, browsers, credits
player/ actors/ backgrounds/
  index.html                web/app.html (title filled in)
  app.js, app_bg.wasm       wasm-bindgen output (Rune's web-build.sh)
  snippets/                 JS modules of Rune and mm-gui (web.js)
  Inter-*.ttf               Rune's full UI font faces
data/
  README.txt                where the data comes from (web/data-README.txt)
  content/   *.3cn *.3th    original content, 80.3 MB, files.tsv
  samples/   *.3MM          the CD's 16 sample movies, 2.9 MB, files.tsv
  soundfont/ *.sf2          GeneralUser GS v2.0.3, 32.3 MB, files.tsv, LICENSE.txt
```

Each data set's `files.tsv` lists `name<TAB>size` (sizes give the progress bar its total).
The apps find `data/` at `../data/`; a page can set `globalThis.MM_DATA_URL` to put it
elsewhere (any CORS-enabled URL).

**Why bundle the data instead of fetching from GitHub at run time:** the content is MIT
(Microsoft's release; 3DMMForever's `content-files`), the SoundFont's license allows
redistribution and its author asks for a local copy rather than links to his downloads.
Serving them from the same origin needs no CORS, no GitHub API rate limits, and gets Pages'
CDN and compression. The workflow takes them from the same pinned commits as CI
(`.github/actions/content`, `scripts/get-soundfont.sh` with its SHA-256).

## Getting content into a tab (`crates/mm-web`)

There is no content directory in a browser. `mm_web::Content` (the *Content* panel of the
player and actor viewer) fills an in-memory `mm_content::Library` three ways:

- **Load original content:** downloads `data/content/*` (80.3 MB) with progress, then
  `Library::from_files`. Responses are kept in Cache Storage (`3dmm-content-<hash of
  files.tsv>`; older versions are deleted), so the next visit loads from the cache
  (and does so automatically at start-up). Sample movies and the SoundFont are cached
  the same way.
- **Zip…:** a `.zip` of a content folder, read with `mm_content::archive::ZipFiles` (pure
  Rust: `zip` + `flate2`/`miniz_oxide`), one entry per step with a yield to the browser in
  between. Only content files and movies are inflated. 73 MB zip → 0.5 s here.
- **Folder…:** `<input type="file" webkitdirectory>` (every current desktop browser; the
  File System Access directory picker is Chromium-only and not needed for reading). Only
  wanted files (`*.3cn *.3th *.chk products.tsv *.3mm`) are read, so an install folder
  with its videos is fine.

`Library::from_files` finds product directories like `open_dir` does, after skipping wrapper
folders (the zip's or picked folder's own top folder), and keeps the bytes in a
`OnceSource` that hands each file over on its first open, so they aren't held twice. Movies
found in a zip or folder are listed with the site's samples.

The background viewer only needs `bkgds.3cn`: it downloads that one file at start
(`mm_web::fetch_content_file`, same cache as *Load original content*).

Links: `player/?movie=VENUS31&play` loads the original content if needed, opens the sample
and plays it; `?content=original` loads the content at start.

## Sound

Browsers keep an `AudioContext` suspended until the page has had a user gesture.

- The player opens its output (cpal's WebAudio backend) only once the user has clicked,
  tapped or pressed a key (`mm_gui::web::user_activated`). Until then the toolbar shows
  **🔇 Turn sound on** and the status line says *click anywhere to turn the sound on*.
- `mm-gui`'s `web.js` also remembers every `AudioContext` the page creates and resumes
  suspended ones on each click or key press (capture-phase listeners), which covers
  browsers that only allow `resume()` inside the gesture itself.
- With sound on, the site's SoundFont (32.3 MB) downloads in the background (progress in
  the status line), is parsed and the movie's mixer is remade with MIDI. *SoundFont…*
  takes the user's own `.sf2` instead.

The mixer and the MIDI synthesizer run on the main thread in cpal's buffer callbacks
(2048-frame buffers, ~43 ms at 48 kHz).

## File dialogs: no JSPI

Rune's `Tx::pick_file` shows `<input type="file">` in a browser, but its blocking
`FileHandle::read_bytes` needs JSPI (Chromium 137+ only). `mm_gui::files::open_file_button`
now reads browser handles with the async `FileHandle::read` and lands the bytes in app state
through the app's `rune::AppHandle` (`mm_gui::web::spawn`; closures over app state aren't
`Send`, so only an id crosses `AppHandle::update`). That works in every browser. The same
mechanism carries downloads and folder picks.

| Browser | Opens files / folders | Draws with | Notes |
| --- | --- | --- | --- |
| Chromium 14x headless (Playwright), **tested** | yes / yes | CPU canvas (no GPU adapter headless) | deployed site and local builds: content all three ways, samples, `?movie`, sound + MIDI, both viewers; no console errors |
| Chrome, Edge (desktop) | expected yes / yes | WebGPU | not tested by hand |
| Firefox | expected yes / yes | WebGPU on Windows (141+); CPU canvas elsewhere | not tested (Playwright's Firefox didn't download here) |
| Safari | expected yes / yes | WebGPU (26+) | not tested |

## Performance

- **Build:** release, `opt-level = 3` (Rune's script defaults to `s`; the renderer runs
  every frame), thin LTO, one codegen unit, name section removed. `wasm-opt -Oz` (run by
  `scripts/web-site.sh` when installed) saves only ~1 % gzipped (4.10 → 4.05 MB on
  bkgd-viewer), so CI doesn't install binaryen.
- **Sizes** (raw / gzip): player 11.7 / 4.6 MB, actor viewer 10.7 / 4.2 MB, background
  viewer 10.3 / 4.1 MB, plus 0.9 MB of fonts (fetched after the first frame).
- **Frame time** (headless Chromium, CPU canvas, 1280×800, playing Venus31 faithful 1×):
  600 frames in 10 s, p50/p90/p99 16.7 ms, no long tasks while playing. Start-up long
  tasks: wasm instantiation ~150 ms, opening a movie (timeline precompute, sound decoding)
  50–100 ms. The actor viewer indexes the library (opens every content file) in ~60 ms.
- **Load times** (deployed site, headless Chromium, this machine's connection): first visit
  to `player/?movie=HOSPITAL&play`: page and wasm ~2 s, original content (80.3 MB) ~9 s
  (2–9 s depending on the connection), movie open 0.5 s later; the SoundFont (32.3 MB) is
  ready ~1 s after the click. Second visit (Cache Storage, wasm in the HTTP cache):
  `?movie=VENUS31` open 0.3 s after navigation.
- **Threads:** none (no COOP/COEP on Pages, so no SharedArrayBuffer). Movie loading runs
  on the main thread one tick after "Loading…" is shown; zip unpacking yields between
  entries; downloads are async.

## Building and testing locally

```sh
eval "$(mise env -s bash)"
cargo install wasm-bindgen-cli --version 0.2.130 --locked   # = wasm-bindgen in Cargo.lock
sh scripts/get-soundfont.sh /tmp/sf
scripts/web-site.sh target/site \
  --content ../3DMM-McZees-Cut/content-files \
  --samples ../Microsoft-3D-Movie-Maker/cd3/SAMPLES \
  --soundfont /tmp/sf/GeneralUser-GS.sf2 --notes web/data-README.txt
python3 -m http.server 8000 -d target/site     # http://localhost:8000/player/?movie=VENUS31&play
```

`--apps movie-player` builds one app; `--dev` builds fast, unoptimized. Cache Storage and
WebGPU need a secure context: `localhost` or HTTPS.

Headless checks used Playwright with the system Chromium: wait for
`canvas[data-rune-canvas]`, read the accessibility mirror (`[data-rune-a11y]`) for the
status lines, click to start the sound, answer file choosers with `fileChooser.setFiles`
(a directory for *Folder…*), and take screenshots.

## Deployment

`.github/workflows/pages.yml` runs on pushes to `main` and by hand: builds the site
(toolchain from `rust-toolchain.toml`, wasm-bindgen CLI through `taiki-e/install-action`,
content through `.github/actions/content`, the SoundFont through `get-soundfont.sh`),
uploads it with `actions/upload-pages-artifact` and deploys it with `actions/deploy-pages`.
Actions are SHA-pinned; only the deploy job has `pages: write` and `id-token: write`.

## Limitations

- Everything runs on the main thread; a long movie's first open can pause the page briefly.
- The content stays in memory (~80 MB of files plus what is parsed from them).
- No saving or exporting (video, WAVE) on the web yet.
- Mobile layouts aren't designed for: the apps assume a desktop window.
