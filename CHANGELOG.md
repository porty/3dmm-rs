# Changelog

All notable changes to 3dmm-rs. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and versions follow [Semantic Versioning](https://semver.org/) (before 1.0, minor versions
may break things).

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
