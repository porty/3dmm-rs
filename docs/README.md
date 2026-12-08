# Documentation

Engine:

- [Rendering](rendering.md) — how 3DMM draws actors (BRender) and how `mm-render`
  reproduces it: projection, depth, clipping, draw order, lighting, output modes.
- [Movie playback](playback.md) — the frame-exact playback engine (`mm-movie`), its timing
  checks against the real engine, sound cues, seeking.
- [Video export](export.md) — `mmmovie video` and the player's Export…: presets, smooth
  motion (in-betweens blended between 3DMM's 6 fps frames), sizes, background upscaling,
  codecs, parallel rendering, timing and A/V sync.
- [Audio](audio.md) — sound formats, the mixer and MIDI device semantics (`mm-audio`),
  SoundFonts and their licensing, real-time playback.
- [GUI: Rune](rune.md) — the GUI framework the viewer apps use, and platform status.
- [Web apps](web.md) — the browser build on GitHub Pages: content loading, sound, file
  dialogs without JSPI, performance, deployment.
- [Playback performance](performance.md) — why the web player lagged (Rune's CPU canvas),
  the playback benchmark (`mm-playback`) and browser measurements, before/after numbers.

- [Movie editor design](editor-design.md) — phase 3 plan: a minimal editor (`mm-edit`) whose
  `.3mm` saves retail 3DMM opens. Covers how retail edits and saves, the `MovieDoc` model,
  commands and undo, preview, serialisation rules, tests, UI and milestones.
- [Movie editing](edit.md) — `mm-edit` (milestone M1): the `MovieDoc` working document, saving
  in retail's order and layout, the semantic diff (`mmmovie diff`), and how saves are checked
  against retail's.
- [Importing actors and props](import.md) — phase 4a–c: glTF 2.0 (Blender) and FBX
  (Unreal Engine) to a template or room in a content pack (an add-on product): the
  mapping, packs and their numbering, installing in retail, loading in our apps and on
  the web, Unreal's conventions and what was checked against Unreal 5.8, the oracles,
  limitations.
- [US and UK editions](editions.md) — what differs between the two discs (speech, sound
  names, a few 3-D letters, help, videos), movies across editions, and choosing which
  edition's sounds and fonts to use when both are there.
- [Checking in retail](retail-testing.md) — milestone M9: the Wine harness
  (`scripts/retail/`) that runs the retail 3D Movie Maker on its own display, and what
  retail does with our movies, packs and rooms.

Project:

- [Platforms](platforms.md) — the target × check/build/test matrix, how to reproduce it
  locally (qemu, Wine, wasmtime, cross), CI and release packaging.
- [Fuzzing](fuzzing.md) — the cargo-fuzz targets, seeding, and results.
- [Community movie corpus](community-corpus.md) — fetching the community gallery's
  movies from the Internet Archive for local testing only, the index of what each needs,
  and the harness that decodes and plays them all and compares their output with a
  baseline.

File formats (`formats/`):

- [Chunky files](formats/chunky.md) — Kauai chunky files and the KCDC/KCD2 codecs.
- [Content library](formats/content-library.md) — products, sids, tags and thumbnails.
- [Images](formats/images.md) — palettes, MBMP, TMAP and ZBMP.
- [Backgrounds](formats/backgrounds.md) — BKGD, CAM, GLLT, BDS.
- [Models](formats/models.md) — models, materials, templates and actions.
- [FBX](formats/fbx.md) — FBX as the importer reads it: records, space, transforms,
  geometry, skins, cameras, animation curves, budgets.
- [Movies](formats/movie.md) — the `.3mm` movie file.
- [v3DMM movies](formats/vmm.md) — the `.vmm` file: a movie behind v3DMM's header and the
  expansions (mods) it carries; sources, what we read and what we don't.
