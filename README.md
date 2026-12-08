# 3dmm-rs

A from-scratch Rust implementation of Microsoft 3D Movie Maker (1995) file formats,
rendering and playback, with small cross-platform tools built on top.

Reference material lives in sibling directories (the original MIT source dump and forks);
none of the original content is checked in here.

## Getting started

1. Download the zip for your system from the
   [releases page](https://github.com/porty/3dmm-rs/releases): `windows-x64`,
   `windows-arm64`, `macos-universal` (Apple silicon and Intel), `linux-x64` or
   `linux-arm64` (`windows-x86` has the command-line tools only).
2. Unzip it anywhere (a USB stick works too). Nothing is installed. On macOS, then remove
   the download quarantine once, in Terminal: `xattr -dr com.apple.quarantine FOLDER`
   (the apps are not notarized; `PORTABLE.txt` says why this matters).
3. Start **movie-player** (`3DMM Movie Player.app` on macOS). The first time, it asks you
   to *locate your 3D Movie Maker CD, ISO or installed folder*: choose the CD drive, an
   `.iso` image of the CD, or an installed `3D Movie Maker` folder. The choice is
   remembered by every program in the folder.
4. Pick one of the CD's sample movies and press Play; **movie-editor** makes your own.

The original 3D Movie Maker content is not included: you need the CD (US or UK), an ISO
of it, or an installed copy (McZee's Cut's `content-files` works too). Music plays with
the bundled GeneralUser GS SoundFont. `PORTABLE.txt` in the zip has the details: the
command-line tools, where content is looked for, the settings file, and per-system notes
(unsigned programs, Linux libraries). No CD at hand? The web apps below come with content.

## Crates (`crates/`)

- `mm-core` — shared basics: errors, byte-order aware reading, chunk tags, Kauai strings.
- `mm-chunky` — Kauai chunky files (`.chk`/`.3cn`/`.3th`/`.3mm`): reader, writer, editable
  `ChunkyDoc`, KCDC/KCD2 codecs.
- `mm-math` — BRender fixed-point scalars, angles, vectors and matrices.
- `mm-image` — GLCR palettes, MBMP masked bitmaps, TMAP textures, ZBMP depth buffers (+ PNG).
- `mm-bkgd` — backgrounds: BKGD, CAM, GLLT lights, palettes and pre-rendered views.
- `mm-model` — models, materials, actor/prop templates, actions, bodies and 3-D fonts.
- `mm-content` — the content library: lazily opened products, indexes, TAG resolution,
  add-on products and content packs.
- `mm-gltf` — actors and props to and from glTF 2.0: export, import (Blender's .glb, and
  FBX from Unreal Engine or Blender, read into the same importer), rooms, and
  content packs (add-on product directories laid out as retail's) that our apps load.
- `mm-render` — deterministic CPU renderer reproducing BRender: 8-bit faithful or truecolor.
- `mm-movie` — `.3mm` movies: decoding, frame-exact playback engine, frame renderer.
- `mm-edit` — movie editing: the working document, scene commands with multi-level undo,
  thumbnails drawn as retail draws them, saving as retail saves, semantic diffs.
- `mm-audio` — sound: WAVE decoding, a deterministic mixer with the engine's rules,
  SoundFont MIDI (pure Rust), real-time output (`cpal`).
- `mm-playback` — the movie player's core without GUI (one open movie: player, renderer,
  timeline, the picture at a movie time) and its frame benchmark
  ([`docs/performance.md`](docs/performance.md)).
- `mm-gui` — thin GUI helpers over the Rune framework for the viewer apps.
- `mm-web` — the apps' browser front: content and sample movies into memory (download,
  zip, folder), cached.

All but `mm-gui` build for `wasm32-unknown-unknown`.

## Apps (`apps/`)

- `mmchunk` (`apps/chunky`) — inspect, extract and rebuild chunky files.
- `mmbkgd` (`apps/bkgd`) — list, render and export backgrounds and image chunks.
- `mmactor` (`apps/actors`) — list, inspect, pose, render and export actors/props (OBJ, glTF);
  import glTF and FBX actors and props into a content pack (see [`docs/import.md`](docs/import.md)).
- `mmscene` (`apps/scene-render`) — render actors over a background view to PNG frames.
- `mmmovie` (`apps/movie`) — inspect and dump movies, render them to PNG frames, video
  (ffmpeg; presets up to 4K with smooth motion, see [`docs/export.md`](docs/export.md))
  or WAVE audio, and compare two movies (`diff`).
- `mmedit` (`apps/edit`) — create and edit movies from the command line or a script (new
  movie, add/delete/copy/move scenes, background, camera, transition, pause, undo), saved
  as 3DMM 1.0 saves; see [`docs/edit.md`](docs/edit.md).
- `movie-editor` (`apps/editor`) — GUI movie editor: scenes from the background and camera
  browsers, actors placed by clicking the floor, actions, costumes, rotation, size, undo,
  saved as 3DMM 1.0 saves; also in the browser; see
  [`docs/edit.md`](docs/edit.md#the-editor-app-movie-editor).
- `actor-viewer` — GUI viewer for actors and props, optionally in a background.
- `bkgd-viewer` — GUI viewer for backgrounds: camera views, depth buffers, palettes.
- `movie-player` — GUI movie player: real-time playback with sound, scenes, a seek bar
  and controls below the stage, full screen (F or double-click), a hideable movie list,
  keyboard shortcuts (Space, arrows, Home/End, M, F, 1–4), smooth motion, and video
  export. It remembers the list, speed and volume; drop a `.3mm` on it to open it.
- `gui-demo` — demo of `mm-gui`.

## Smooth motion and HD export

`mmmovie video --preset smooth-1080p` (or `smooth-4k`, or the player's Export…) blends the
actors' motion between 3DMM's 6 frames a second into 24 fps, renders at 1080p or 4K with
supersampling and edge-aware background upscaling, and keeps every 4th frame exactly
3DMM's. See [`docs/export.md`](docs/export.md).

![6 fps and smooth motion](docs/img/smooth-compare.png)

## Your own actors

`mmactor import robot.glb --pack Robots` turns a glTF 2.0 file (for example from Blender)
or an FBX file (for example from Unreal Engine: meshes, skeletal meshes with their
animation sequences, levels as rooms with `mmbkgd import`) into an actor or prop in a
*content pack*, an add-on product directory: parts from the
node tree, animations as actions, material variants as costumes, colours in 3DMM's
palette. Add the pack with `--content Robots` (repeatable) or `MM_EXTRA_CONTENT`, in the
editor's content panel, or in the web apps' (kept in the browser). Movies name the pack
they use. See [`docs/import.md`](docs/import.md).

![An imported robot in MY-Street](docs/img/import-robot.png)

## Try it in your browser

**<https://porty.github.io/3dmm-rs/>**: the movie player (with the CD's 16 sample movies,
sound and music), the movie editor (saves as a download or in place, autosaves in the
browser), the actor viewer and the background viewer, as WebAssembly. The original content
loads from the site (or from your own zip or folder) and is cached for next time. See
[`docs/web.md`](docs/web.md).

## Try it

The tools read the original content (`*.3cn`, `*.3th`, `*.chk`) from `MM_CONTENT_DIR` (or
`--content DIR`; repeat `--content`, or list directories in `MM_EXTRA_CONTENT`, to add
content packs and add-on products); a copy is in `../3DMM-McZees-Cut/content-files`, sample movies in
`../3DMM-McZees-Cut/test-movies`.

```sh
export MM_CONTENT_DIR=../3DMM-McZees-Cut/content-files
export MM_MOVIES_DIR=../3DMM-McZees-Cut/test-movies

cargo run --release --bin mmbkgd -- list
cargo run --release --bin mmactor -- list
cargo run --release --bin mmmovie -- info "$MM_MOVIES_DIR/Venus31.3mm"
cargo run --release --bin mmmovie -- video "$MM_MOVIES_DIR/Venus31.3mm" -o venus.mp4
cargo run --release --bin mmmovie -- video "$MM_MOVIES_DIR/Venus31.3mm" --preset smooth-1080p -o venus-hd.mp4
cargo run --release --bin mmmovie -- audio "$MM_MOVIES_DIR/Venus31.3mm" -o venus.wav
cargo run --release --bin mmedit -- new street.3mm --title Street --bkgd "MY-Street Background" --cam 2
cargo run --release --bin movie-player        # lists the movies under MM_MOVIES_DIR
cargo run --release --bin actor-viewer
```

Instead of `MM_CONTENT_DIR`, `--content` and the settings file can point at a folder or
an `.iso`; see `PORTABLE.txt` (written by `xtask/src/portable.rs`) for the search order.

MIDI music needs a General MIDI SoundFont (`.sf2`): one in a `soundfonts` folder next to
the programs (where the release zips have GeneralUser GS), one installed in the usual
places (e.g. FluidR3_GM), `MM_SOUNDFONT=path`, or `scripts/get-soundfont.sh` (an opt-in
download of GeneralUser GS); without one the music is left out and the reason shown. See
[`docs/audio.md`](docs/audio.md).

`cargo xtask dist` builds a portable zip of every app for the host (or `--target`) in
`target/zips/`; see [`docs/platforms.md`](docs/platforms.md) for the platform matrix,
what's in the zips, and CI. Changes are listed in [`CHANGELOG.md`](CHANGELOG.md).

`cargo test --workspace` runs everywhere; with `MM_CONTENT_DIR` and `MM_MOVIES_DIR` set,
the tests also check every content file and sample movie (see `docs/playback.md`).

## Documentation

See [`docs/README.md`](docs/README.md).

## License

MIT, like the original source release.
