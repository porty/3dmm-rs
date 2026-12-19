# Changelog

All notable changes to 3dmm-rs. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and versions follow [Semantic Versioning](https://semver.org/) (before 1.0, minor versions
may break things).

## [Unreleased]

### Added

- Movie player and editor: a movie with sounds that can't be played (in TrueSpeech, say, or
  damaged) says so when it opens, with their names and why, in a row above the picture that
  can be dismissed. Before, only the player's status line did. `mmmovie` names the formats
  too.

- Movie editor and `mmedit`: `.mp3` files can be imported as sounds, chosen or dropped on the
  window, in a browser too. Tags and cover pictures are skipped, and the silence the encoder
  added is cut off where the file says how long it is. They are stored in the format 3D Movie
  Maker itself uses.

- Sounds in GSM 6.10 and MP3, which many movies made by 3D Movie Maker users have, play:
  in the movie player and editor, on the desktop and in a browser, and in `mmmovie audio`
  and `video`. They were silent, with a message. Their lengths are exact, so sounds waiting
  for them, and pauses until they end, come at the right time. WAVE files in both formats
  can be imported in the movie editor and with `mmedit`. See docs/audio.md, "GSM 6.10 and
  MP3".

- Movie player: movies in several folders are listed folder by folder, with counts, the way
  back up, and a search over all of them; on the desktop too, for the folders under
  `MM_MOVIES_DIR`. The search looks at the folders' names too. A single folder, as on the web site, stays a plain list. A movie that
  doesn't open says why above the stage.

- `scripts/serve-local.py`: the movie player with your own folders of movies, for this
  computer or the home network (`--movies NAME=DIR --lan`). See docs/web.md, "Your own
  movies on your network".

- Movie editor: turn, size and stretch an actor with the mouse. *Spin*, *Tip*, *Roll*, *Size*
  and *Stretch* above the stage (keys 1 to 5) draw over the selected actor the line it
  turns about and a ring to pull round, or the corners and the knob to pull. The actor
  follows the mouse, with the amount beside it ("45°", "120%"); Shift goes by 15° or 10%,
  Ctrl turns it only until it next moves, and Esc gives up. One drag is one undo.

- Movie editor: a new layout around the timeline. A rail at the left opens the library's
  panels (Actors, Sets, Sound, Text, Camera), over the stage in a narrow window. The stage
  is larger, with the tools above it and a large play button and the scrubber below; the
  selected actor has its name over it. *Preview* plays the whole movie. The scenes are in a
  panel with their pictures (*Scenes*) and a list by the timeline. A new movie says what
  to do next until its first walk is recorded.

- Movie editor: the timeline says what happens. Each actor's row has its actions and rests
  by name and frames ("Run · 1–36"), the camera's its views, and text boxes and sounds have
  rows with their real length, waves with their loudness. `mm_movie::scene_tracks` works
  that out from the movie as it plays.

- Movie editor: *Finish with*. Choose another actor's stop, or the scene's end, and a line
  on the timeline and the count while recording go by it ("15 frames left", "+2 past
  Alexander's stop"). With *Stop there* the recording ends at that frame by itself. *Back
  to 1* (B) returns to the frame the last recording began at, for the next actor.

- Movie editor: *Trim scene* shows what is kept and what is cut over the whole timeline
  before it is applied.

- Movie editor: the camera view of the current frame is a button above the stage, there
  with an actor selected too. It opens the background's views; choosing one changes the
  view from that frame on, the actors staying where they are. The timeline marks each
  change: click a mark to go there, right-click it to change or remove it.

- Movie editor: in the arrow beside *Trim scene* and in the Edit menu: *End scene here* and
  *Start scene here*. The scene's end is also a handle on the timeline: drag it left to cut, with
  what goes hatched, or right to add frames. Each is one step to undo.

- Movie editor: while you record a walk, the frame counter, the scrubber and the timeline
  follow it, next to the other actors' rows, and say how many frames are left until the
  scene's end, or how far past it the recording is. Points shows where its walk ends.

- Movie editor: an action preview. Choosing an action in the inspector (which used to apply
  it at once) now plays it in a box, on the selected actor or prop in its costume or on the
  3-D text, and leaves the movie alone. Pause, step or scrub to choose the frame the action
  starts at; then Apply (or a double-click, or Enter) puts it on at the current frame, or
  *Record* (named for the action) records a walk with it, each as one undoable step. The list marks the
  action the actor has now. The Action section is now the inspector's first (after 3-D
  text's), with as many actions as fit; the actor's name stays above the sections and the
  button that records below them. The inspector's buttons wrap in a narrow panel
  instead of being cut off. `mm_movie::action` makes the pictures.

- v3DMM movies (`.vmm`): `mmmovie` (`info`, `render`, `video`, `audio`, `diff`, `dump`),
  the movie player (Open, drops on the window or web page, movie lists) and the movie
  editor open them. The expansions a `.vmm` carries (actors, props, rooms, textures and
  3-D fonts made by users) are read from the file, in memory and within size limits, and
  are content for that movie only; libraries it names but does not carry (the 3DMM
  Expansion Pack, Nickelodeon, Doraemon) are reported, and are added as any content pack
  is. The editor saves a `.vmm` as a `.vmm` with the same expansions. The format is in
  `docs/formats/vmm.md`; `mm_movie::vmm` reads it, with a fuzz target.

- The UK disc as well as the US one, and a choice between them when both are there. The
  two hold the same content with the same chunk numbers; the UK disc has 25 speech sounds
  recorded again with British voices, 7 sound names in British wording and a few 3-D
  letters a little wider or narrower (see `docs/editions.md` for everything that differs). The sounds and
  the 3-D fonts can come from either edition: `edition = us|uk` and `voices = us|uk` in
  the settings file, `--edition` and `--voices` for `mmmovie`, `mmedit` and the movie
  player, `$MM_EDITION` and `$MM_VOICES`. The other edition is a second `--content`,
  `content.us` / `content.uk` in the settings file, or another CD, ISO or installed copy
  found next to the programs or on the computer. The movie player's View options have an
  *Edition* part (US, UK, or one with the other's voices; with one disc, a way to add the
  other), on the desktop and in a browser, where a zip or ISO of the other edition loaded
  after the first keeps both. Movies don't record their edition: either plays with
  either.

- Movie player (desktop and web): full screen with F, a double-click on the stage or a
  button (Esc leaves); in full screen the controls lie over the stage and hide while the
  movie plays and nothing moves (not while a control in them has the keyboard, or a
  wait-for-click pause waits). The movie list hides and shows, and the player remembers
  that, the speed, the volume and mute (in the browser's storage, or in the settings file,
  where only its own `player.*` lines change; `--no-prefs` turns that off). A `.3mm`
  dropped on the window or page opens. More keys: K, Shift+arrows (5 s), End, Up/Down
  (volume), F, `<` and `>`; a held key repeats steps but not toggles. Tooltips with the
  keys on the controls, and a note on the stage saying what to do before a movie is open.

- Movie editor (desktop and web): filters in the library, and an inspector on the right
  with the selection's properties in collapsible sections (Action, Transform, Path,
  Costume, Material, Sounds). Both side panels hide, show (`[`, `]`) and resize, and the
  editor remembers that (`editor.*` in the settings file, the browser's storage;
  `--no-prefs` turns that off). File, Edit and View menus, undo/redo/save buttons, the
  tools as a segmented control, a transport bar under the stage (first, back, play, on,
  last, *37 / 120*), tooltips with the keys on every button, and a list of all the keys (?
  or H). Unsaved changes
  show as • after the name (and in the window title); saving says *Saved*. Right-click
  menus on actors, the stage, scene thumbnails and sounds. The stage says what to do
  first when there is no content, scene or movie. Click or drag on the timeline to seek,
  Ctrl+wheel to zoom it. Movies, sounds and content
  pack zips dropped on the window or page open. More keys: J/K/L, Ctrl+N, Ctrl+O,
  Ctrl+Shift+S; a held key repeats steps but not toggles. Saved movies are unchanged.

- Movie editor: sounds can be heard before they are added. Choosing one in the Sound panel
  (effects, music, speech or the movie's own) plays it, and every sound there and under
  *Sounds at this frame* has a play button, which stops it while it plays, and shows how
  long it is. Up and Down go through the list, Enter plays and stops. Playing a sound pauses the movie and changes nothing in it. `--null-audio`
  runs the editor's sound on the clock only, without a device.

### Changed

- Movie editor: *+ Frame* is by the timeline, next to Trim scene. The status line counts
  frames from the scene's first, as the number under the stage does.

- Movie editor (desktop and web): a selected 3-D text actor's text, font and shape show on
  the stage as you change them; the *Change text* and *Revert* buttons are gone. A run of
  typing, or of steps through the fonts or shapes, is one undo step, which Ctrl+Z in the
  text field takes back too. Text that can't be 3-D text (blank, too long, or with
  characters the font lacks) says why under the field, and the stage keeps the last good
  text. The editor keeps the content it has read between edits, so every edit of a movie shows
  sooner, most of all in large ones.

- Movie editor: the selected actor, prop or 3-D text has a 3-D box round it instead of a
  flat rectangle. The box turns and tilts with the actor and fits its pose at every
  frame, so it grows and shrinks as the actor moves its arms or is squashed. Its near
  edges are solid, the hidden ones dashed.

- Content given twice (`--content US --content UK`, or the same edition twice) no longer
  lists every template, sound and thumbnail twice: further copies of 3D Movie Maker's
  content only supply the edition's files.

- Movie player: the playback controls and a seek bar with the time and length are below
  the stage; the four speed buttons are one speed menu; the picture options and
  SoundFont… are in a View options menu. On narrow windows (phones) the movie list starts
  closed and opens over the whole window. Keys with Ctrl, Alt or ⌘ are left to the browser
  or system, and buttons and the movie list no longer keep keyboard focus after a click,
  so Space after clicking one plays or pauses (and Up and Down are the volume, not the
  next movie).

- Web apps: playback no longer lags in browsers without WebGPU (such as Firefox and
  Chromium on Linux). Rune draws through WebGL2 there, and where it still paints on the
  CPU, the player and the actor viewer show the stage in a canvas of their own, scaled
  as Rune scales it (nearest neighbour). Movie pictures render with less work and far
  fewer allocations; see [docs/performance.md](docs/performance.md). The wasm files are
  about 1 MB larger (gzip) for WebGL.

### Fixed

- Movies whose MIDI music sets an extreme pitch bend range or tuning play with all of their
  music, where a SoundFont (GeneralUser GS too) was refused as unusable for them. Only a note
  that would really take the synthesizer out of its samples is left out, and that is said.

- Web player: a sample given up while it was read from the browser's cache is no longer
  dropped from it and downloaded again.

- The settings file can no longer be replaced by a nearly empty one, losing the remembered
  content, movies and SoundFont, when a program looks for it just as another is saving it
  (seen once on Windows, in a test). Remembering the content or a SoundFont now changes only
  that line of the file, so it can't undo what another program saved meanwhile.

- Movie editor: *Tilt* in the actor panel tilts the actor forward, as its tip says; it
  tilted it back.

- Movie editor and `mmedit`: content of a pack whose number the movie already uses for
  another pack is refused, naming both (add it, paste it, or choose it as a costume, font
  or background). Before, it went in under the other pack's number and the movie played
  the wrong pack. The same for a pack whose title a movie can't hold (not Windows-1252, or
  longer than 255 characters): the movie could no longer be saved. A movie that already
  has a Unicode title in its source list, or a Unicode actor name, can be saved now.
- Movie editor and `mmedit`: a movie, scene or actor name of more than 255 characters is
  refused when it is given, not when the movie is saved.
- The names of content packs are compared as Windows compares them, so one called `ÉTÉ`
  is found under `été`.
- Movie editor in a browser: a movie replaced (New, Open) while Save As's dialog was open no
  longer leads to the new one being written to the chosen file and counted as saved.
- Movie editor in a browser: two tabs (or another program) saving the same file no longer
  replace each other's changes silently: Save asks when the file isn't what this tab last
  read or wrote.
- Movie editor: opening a file that was chosen before the movie was saved to it (from the
  unsaved-changes question) opens what the file holds then; in a browser *Don't Save, Open*
  and a save still being written could open the old contents, and the next save put them
  back. An unrelated file of the same name is not marked as changed.
- Movie editor: changes made while the file of *Don't Save, Open…* is chosen or read are
  asked about; they were dropped with the ones before.
- Movie editor: moving the current scene (and undoing or redoing that) keeps the action
  chosen for the selected actor or armed for a recording, and the points clicked for a walk.
- A background whose default sound is from another pack puts both packs in the movie's
  source list.
- Movie editor: a movie opened after another that used the same number for another pack no
  longer gets that pack's actors.
- Movie editor in a browser: while a save is being written nothing counts as saved. Undoing
  to the state saved before during the write made the movie look saved, so leaving or New
  didn't ask and the recovery record was deleted, and the write then put the other state in
  the file. After a failed write the movie stays unsaved until the next save.
- Movie editor: undoing the deletion of a scene no longer moves the selection, an action
  preview or an armed recording to an actor of the scene brought back.
- Movie editor: after a change of content (another folder or disc, a content pack, a v3DMM
  movie's expansions) the stage, the selected actor's path and the sound heard on Play are
  made from the new content at once. `Movie::load_after` shares nothing between libraries,
  or with one that changed (`Library::revision`).
- Movie editor: the sounds at a frame are named, measured and played from the pack the
  movie means when packs share a number, as the movie plays them, and a preview started at
  a frame stops at the next one, also when the same sound starts there.
- Sounds, backgrounds, materials and 3-D fonts of a content pack put the pack's name in the
  movie's source list, as its actors did, so the movie finds them where the pack has
  another number.
- `mm-edit`: a redo keeps to history limits lowered after the undo.
- Movie editor: the selection box's lines end in the right place when a corner is very far
  behind the camera, and *Open a sample movie…* is inside its card.
- Movie editor: the inspector shows the text, font and shape of a 3-D text actor in a
  movie just opened; before, only once something in its scene had been changed.

- An empty bitmap (`MBMP`) is written as retail writes it, its rectangle moved by the
  reference point: the three empty bitmaps of the CD's `SHARED.CHK` now re-encode byte
  for byte.
- Movies with many 3-D text actors load with far less memory: copies of a text actor
  share one built template (about a third of the memory for the largest such movies).
  Found by playing about 1,400 movies from the community gallery; see
  [docs/community-corpus.md](docs/community-corpus.md).
- The settings file is written whole or not at all (a new file, renamed over the old
  one; a symbolic link stays a link), under a lock so programs saving at once don't lose
  each other's changes, and a settings file that is there but can't be read is no longer
  replaced by a new one. A byte-order mark no longer hides its first line.

- Framebuffer views (player, viewers) shrink with their space: the picture, sized from
  the previous frame, could hold a shrinking view at its old size (found leaving full
  screen, which left the stage too big and the controls off the window).

- FBX import: a geometry whose polygon index array is over the corner budget is refused
  before its corners are expanded (a file of a few tens of KB made the converter allocate hundreds of
  MiB first); a mesh shared by several instances counts its corners for each; a
  geometry connected twice to a model is one mesh, not the mesh again on a child node.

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
  - Transforms as the FBX SDK computes them: every `InheritType` (0 `RrSs`, Unreal's
    and the default; 1 `RSrs`; 2 `Rrs`), also under animated scale; `RotationOrder`,
    `PreRotation` and `PostRotation` when `RotationActive` is set.
  - Geometry: every layer mapping, indices of −1 as "no data", and polygons ear clipped
    in their own plane up to 1,024 corners (keyholes filled, spikes and repeated
    corners dropped, the triangles checked to cover the polygon); a self-intersecting
    polygon is fanned, and a larger concave one left out, each with a warning.
  - Materials: a geometry shared by several models keeps each model's materials, and a
    material linked more than once fills separate slots; texture placement (including
    rotation) as Blender reads it, the exact matrix kept when `KHR_texture_transform`
    can't hold it.
  - Skins: each cluster's `Indexes` and `Weights` must match; skins, animations (sampled
    at most 3,601 times each), cameras (orthographic size too) and lights.
  - Bounded work: the reader and converter check documented budgets before allocating
    (decoded data, including ASCII names and words; records; models; polygon corners;
    skin entries, weights and matrices per instance; connections walked; keys and
    sampled transforms), and read shared data (geometry arrays, bind poses, videos,
    curves, connections) once. See
    [Converter budgets](docs/formats/fbx.md#converter-budgets).
  - Collision and socket names are left out of FBX imports only, not glTF.
- glTF import reads every `JOINTS_n`/`WEIGHTS_n` set (Unreal's glTF has eight
  influences).
- `scripts/unreal/export_samples.sh`: re-exports Unreal sample assets headless for
  checking the importer against a new engine version (the exports stay in `target/`).
- `scripts/blender/unreal_fixtures.py` and `gltf_to_fbx.py`: the FBX test fixtures and
  the Blender round trip of shipped templates.
- An `fbx_import` fuzz target.
- Imported names drop control characters, so the templates written are always valid.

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
  Reading an image is bounded by documented budgets (directory bytes, records and path
  bytes, each directory byte read once; extraction within the zip limits, never more
  than the image): see [content-library.md](docs/formats/content-library.md).
- On Windows a drive letter alone in the settings file (`content = D:`) means the
  drive's root; a drive-relative path (`C:foo`) is refused with a message saying what
  to write instead.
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
  `PORTABLE.txt`). Linux: `.desktop` files and an optional script adding them to the
  application menu, from a folder of any name (one with a line break is refused).
- `PORTABLE.txt` in each zip explains how to start; `THIRD-PARTY-NOTICES.txt` lists every
  bundled library with its licence text (a NOTICE or AUTHORS file alone doesn't count
  as one), and the licences of the built-in fonts.
- The GUI movie editor's program is now called `movie-editor` (was `mmeditor`).
