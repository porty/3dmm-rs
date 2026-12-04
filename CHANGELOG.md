# Changelog

All notable changes to 3dmm-rs. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and versions follow [Semantic Versioning](https://semver.org/) (before 1.0, minor versions
may break things).

## [Unreleased]

### Fixed

- Hostile ISO images: the paths listed have a budget (16 MiB), and a directory overlapping
  one already read is not read again (a 4 MB image could take 1.4 GB to open); the web
  apps' *Zip or ISO…* leaves out files whose bytes overlap another's, so what comes out
  is never more than the image.
- Settings: on Windows, `content = C:foo` (relative to the current folder on drive C:)
  is refused with a message instead of resolved against whatever that folder is; `D:`
  alone means the drive's root.
- Linux `install-desktop-entries.sh`: folders whose names contain `@DIR@`, a tab, a
  carriage return or a leading space, and a `CDPATH` in the environment, gave broken
  menu entries; a name with a line break is refused rather than mis-installed.
- `THIRD-PARTY-NOTICES.txt`: a crate with only a NOTICE, AUTHORS or COPYRIGHT file also
  gets its licence's text.
- FBX import, from the reviews:
  - small hostile files can no longer take gigabytes or minutes: a skin cluster linked
    many times counts once (16 Mi entries at most), scalar properties count against the
    decoded-data budget, and bind poses, shared videos, shared curves and duplicate
    connections are read once;
  - `InheritType` 0 (`RrSs`, Unreal's and the default) and 2 (`Rrs`) place children as
    the FBX SDK does, also when the parent's scale is animated;
  - `RotationOrder`, `PreRotation` and `PostRotation` count only with `RotationActive`;
  - a geometry used by several models keeps each model's materials;
  - concave polygons up to 1,024 corners are ear clipped (keyholes filled), and larger
    concave ones are left out with a warning rather than fanned;
  - texture rotation turns the way Blender reads it, in radians in Blender's files, with
    the exact matrix kept when `KHR_texture_transform` cannot hold it;
  - checked arithmetic for layer indices, key attribute counts and the ASCII version;
  - an orthographic camera's size, ASCII files told by their content, normals indexed
    −1, a warning for layered textures, and an image that fails to decode tried once;
  - collision and socket names are left out of FBX only, not glTF.

## [0.1.0] - 2026-12-04

The first release: portable zips for Windows, macOS and Linux, and the web apps on
<https://porty.github.io/3dmm-rs/>.

### Programs

- **movie-player**: plays 3D Movie Maker movies in real time, with sound, MIDI music
  (SoundFont), scenes, scrubbing, smooth motion and video export.
- **movie-editor**: makes and edits movies (scenes, backgrounds, cameras, actors and
  props, actions, costumes, sounds, 3-D text, undo), saved as 3D Movie Maker 1.0 files.
- **actor-viewer** and **bkgd-viewer**: look at the actors, props and backgrounds.
- Command-line tools: `mmchunk` (chunky files), `mmbkgd` (backgrounds), `mmactor`
  (actors and props, glTF/OBJ export, glTF import into content packs), `mmscene`
  (scenes to PNG), `mmmovie` (movie info, PNG frames, video through ffmpeg, WAVE audio,
  diff), `mmedit` (scripted movie editing).

### Import

- **Import from Unreal Engine (FBX).** `mmactor import` and `mmbkgd import` read FBX
  (binary 7.x with 32- or 64-bit offsets and zlib arrays, and ASCII), told by the file's
  contents. Static meshes become props, skeletal meshes actors (with their LODs reduced
  to `LOD0`), animation sequences actions (`--anim FILE`, one sequence per file, named
  after the file), and levels rooms (their cameras as views, by the camera actors'
  names). Unreal's collision hulls and sockets (`UCX_`, `UBX_`, `USP_`, `UCP_`,
  `SOCKET_`) are left out unless `--keep-helpers` is given; root motion becomes the
  action's travel. Checked against Unreal Engine 5.8.4's exports and Blender's; see
  [docs/import.md](docs/import.md#unreal-engine) and [docs/formats/fbx.md](docs/formats/fbx.md).
- glTF import reads every `JOINTS_n`/`WEIGHTS_n` set (Unreal's glTF has eight
  influences).
- `scripts/unreal/export_samples.sh`: re-exports Unreal sample assets headless for
  checking the importer against a new engine version (the exports stay in `target/`).
- `scripts/blender/unreal_fixtures.py` and `gltf_to_fbx.py`: the FBX test fixtures and
  the Blender round trip of shipped templates.
- An `fbx_import` fuzz target.
- Imported names drop control characters (a NUL made the template unwritable).

### Getting started

- Unzip and run: nothing to install. The programs find the 3D Movie Maker content by
  themselves: given with `--content` or `MM_CONTENT_DIR`, remembered in a settings file,
  next to the programs (an `.iso`, a `content` folder, an installed `3DMOVIE` folder), or
  a 3D Movie Maker CD in a drive.
- The GUI apps ask for the content the first time ("Locate your 3D Movie Maker CD, ISO or
  installed folder"), offering any CD or installed copy they find, and remember it. The
  settings file stays next to the programs in the portable folder (one with
  `PORTABLE.txt`), otherwise in the OS's config folder; in it, `~` is the home folder and
  relative paths are relative to the file, so the portable folder can be moved.
- The CD is read directly, as a drive or as an `.iso` image (ISO 9660 and Joliet, pure
  Rust, fuzzed): the US and UK discs, installed copies and McZee's Cut's content-files.
  The movie player lists the CD's sample movies. The web apps take an `.iso` too.
- The command-line tools say how to point them at the content when they can't find it.

### Packaging

- Zips for windows-x64, windows-arm64, windows-x86 (command-line tools only), a universal
  macOS zip (Apple silicon and Intel) and linux-x64/arm64 (glibc 2.35+).
- MIDI music works out of the box: the GeneralUser GS SoundFont (by S. Christian Collins,
  under its own licence) is in `soundfonts/` (on macOS inside the movie player and editor
  apps, where it is found even when macOS runs them from a random path).
- Windows: icons and version information in the GUI programs, no console window, no
  Visual C++ runtime needed. macOS: `.app` bundles with icons, ad-hoc signed, not
  notarized: remove the download quarantine first (`xattr -dr com.apple.quarantine`, see
  `PORTABLE.txt`). Linux:
  `.desktop` files and an optional script adding them to the application menu.
- `PORTABLE.txt` in each zip explains how to start; `THIRD-PARTY-NOTICES.txt` lists every
  bundled library and its licence, and the licences of the built-in fonts.
- The GUI movie editor's program is now called `movie-editor` (was `mmeditor`).
