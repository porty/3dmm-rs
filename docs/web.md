# The web apps

The movie player, the movie editor, the actor viewer and the background viewer run in the
browser, built for `wasm32-unknown-unknown` with Rune's web target. They are deployed to
GitHub Pages:

**<https://porty.github.io/3dmm-rs/>**: landing page, with `player/`, `editor/`,
`actors/`, `backgrounds/` and the `data/` they load.

![movie player in headless Chromium](img/web-player.png)

*The deployed player in headless Chromium (`player/?movie=HOSPITAL&play`), playing with
its sound (WebAudio) and MIDI music (GeneralUser GS). CPU canvas: the headless browser has no
usable GPU adapter. Before the first click the player looks like
[web-start.png](img/web-start.png) (“Turn sound on”); the viewers:
[web-actors.png](img/web-actors.png), [web-backgrounds.png](img/web-backgrounds.png); the
landing page: [web-landing.png](img/web-landing.png); the editor:
[web-editor.png](img/web-editor.png) (see [The editor](#the-editor)).*

## Layout of the site

```
index.html, favicon.svg     landing page (web/index.html): links, how to use, browsers, credits
player/ editor/ actors/ backgrounds/
  index.html                web/app.html (title filled in)
  app.js, app_bg.wasm       wasm-bindgen output (Rune's web-build.sh), loaded as ?v=<hash>
  snippets/                 JS modules of Rune and mm-gui (web.js), imported as ?v=<hash>
  Inter-*.ttf               Rune's full UI font faces
data/
  README.txt                where the data comes from (web/data-README.txt)
  content/   *.3cn *.3th    original content, 80.3 MB, files.tsv, LICENSE.txt
  samples/   *.3MM          the CD's 16 sample movies, 2.9 MB, files.tsv, LICENSE.txt
  soundfont/ *.sf2          GeneralUser GS v2.0.3, 32.3 MB, files.tsv, LICENSE.txt
```

Each data set's `files.tsv` lists `name<TAB>size<TAB>sha256`. Sizes give the progress bar
its total; every download is checked against size and hash (`crypto.subtle`) before it is
used or cached, a cached copy that fails the check is deleted and fetched again, and all
requests revalidate with the server (`cache: "no-cache"`). The cache's name holds a hash of
`files.tsv`, so of every file's hash. `?v=<hash>` (of the app's build output, filled in by
`scripts/web-site.sh`) on `app.js`, `app_bg.wasm` and the snippet imports keeps a new
deployment from being mixed with modules from the HTTP cache. The license texts of the
content and the samples (MIT, from the pinned checkouts) are served beside them and linked
from the landing page's credits.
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
- **Zip or ISO…:** a `.zip` of a content folder, read with `mm_content::archive::ZipFiles`
  (pure Rust: `zip` for the directory, `miniz_oxide` inflating 2 MB per step with a yield
  to the browser in between). Only content files and movies are inflated. 73 MB zip → 0.5 s
  here. Or an `.iso` image of the CD (recognised by its `CD001` signature, whatever its
  name): `mm_content::iso::extract` copies the content files and the sample movies out of
  it (`mm-iso`, the same reader as the desktop apps). The image is read into memory whole,
  so it counts against the tab's limits below; the files taken out of it have the zip
  limits (several names for one file's data count once).
- **Both editions:** loading a zip, ISO or folder of the other edition of the CD (US or
  UK) after one is loaded keeps the first one's three differing files (`sound.3th`,
  `snds.3cn`, `tdfs.3cn`, about 18 MB; `Library::edition_part`) and drops the rest; the
  player's View options then choose between them ([editions.md](editions.md)). A third
  load of either edition replaces that edition.
- **Folder…:** `<input type="file" webkitdirectory>` (every current desktop browser; the
  File System Access directory picker is Chromium-only and not needed for reading). Only
  wanted files (`*.3cn *.3th *.chk products.tsv *.3mm *.vmm`) are read, one at a time straight
  into wasm memory, so an install folder with its videos is fine. Where the browser has the
  input's `cancel` event a cancelled pick ends there; elsewhere the pick stays open (a late
  choice still counts) until the next one, and nothing shows as busy until files arrive.

Limits for a tab, checked before anything is read or allocated (file sizes from `File.size`,
entry counts from the zip's end record, declared sizes from its directory) and again while
inflating, since declared sizes can lie: zips up to 512 MB, at most 20 000 entries, 512 MB
of wanted files in all and 256 MB in one; folder picks at most 20 000 wanted files, 512 MB
in all, 256 MB each; *Open…* 512 MB; paths at most 16 folders deep (`MAX_PATH_DEPTH`; real
trees are 2–4). Zip bombs (1 GB of zeros in a 1 MB zip, or one whose headers claim 100
bytes), a zip of 100 000 empty content files, a path 30 000 folders deep and folders of
25 000 files or 1 000 levels each end in an error in the content panel within 0.3–2.5 s
(headless Chromium, longest main-thread stall 25 ms for the zips); a good zip loads after.

`Library::from_files` finds product directories like `open_dir` does, after skipping wrapper
folders (the zip's or picked folder's own top folder), and keeps the bytes in a
`OnceSource` that hands each file over on its first open, so they aren't held twice. Movies
found in a zip or folder are listed with the site's samples.

The background viewer only needs `bkgds.3cn` (30 MB): *Load original backgrounds* downloads
that one file (`mm_web::fetch_content_file`, same cache as *Load original content*); at
start it is loaded only when it is cached already or the page has `?content=original`.

Links: `player/?movie=VENUS31&play` loads the original content if needed (once: a load
that is running or done is not repeated), opens the sample and plays it;
`?content=original` loads the content at start. Picking a movie supersedes a download for
an earlier pick still running.

A page can give the player more movies than the samples:

- `globalThis.MM_MOVIES_URL`: a movie list, one `path<TAB>size[<TAB>note[<TAB>url]]` a line
  (`mm_web::parse_movie_list`; UTF-8, `#` comments). The path's folders become folders of
  the player's list, the first naming the set. The note shows beside the name (*won't
  open*). Without a URL the movie is at its path beside the list (percent-encoded by the
  player); with one, at that URL relative to the list. Only the player reads it. The public
  site sets no list, and nothing is asked for then.
- `globalThis.MM_CONTENT = "original"`: load the original content at start, as
  `?content=original` does.

A listed movie is downloaded when it is picked, checked against its size, and not put in
Cache Storage (the browser's own HTTP cache may keep it). The title and status line show the
progress; picking another movie stops the download (the same one again doesn't). One picked
before the content is there opens once it is.

### The movie list's folders

`apps/movie-player/src/folders.rs`, the same on the desktop (the folders under
`MM_MOVIES_DIR` or the settings file's `movies`). With one folder of movies, as on the public
site, the list is plain. With more (or 100 movies) it shows a folder at a time, with the way
back up above it and a search over every movie: each word in the movie's name or those of its
folders, with the hits by name first. A folder holding one movie is listed as that movie, and one holding only a folder is
left out, so `archive/A/one.zip/One.3mm` is *One* in *A*. Names sort with numbers by value.

Up and Down move in the list without opening anything; Enter opens a folder or movie,
Backspace goes up. In the search, Enter opens the first hit, Down goes to the list, Esc
clears. The open folder is remembered (`3dmm-rs.player.folder` in `localStorage`). On a page
with a movie list the address follows the open movie, `player/?movie=Club/A/one.zip/One.3mm`,
so it can be reloaded or sent to someone. `?movie=` is a path first, exactly, then but for
case; then a name, the samples' first.

### Content packs

Imported actors and props come as content packs ([import.md](import.md)): a folder with
a `.3cn`, a `.3th` and `products.tsv`. The content panel (player, editor, actor viewer)
adds one with **Pack…** (a `.zip` of the folder, any wrapper folders skipped) or
**Pack folder…**. `mm_web::pack_files` keeps only the content files. The pack is named
after its registration's short name (the product directory's name in a retail install),
else its folder, else its `.3cn`; the library reads the registration from the pack's
`products.tsv`, whatever the folder was called. It is stored in
IndexedDB (`3dmm-rs`/`store`, key `pack:<name>`, one blob of at most 256 MB,
`encode_pack`). Every library loaded afterwards gets the stored packs added
(`Library::add_files`), at start-up too, so a pack added in the actor viewer is in the
editor and the player on the next visit. Adding a pack of the same name replaces it, and
**Forget packs** deletes them all. Movies that use a pack's actors name the pack when it
is missing (see [import.md](import.md#in-our-apps)).

A headless Chromium check (a local build) added `Robots.zip` in the actor viewer after
loading the original content. The robot was listed and drawn, then listed again in a new
tab (from IndexedDB) and in the editor's panel.

Packs carry imported rooms too ([import.md](import.md#rooms)). A second check (2026-12-03,
local build) added a `Rooms.zip` holding the imported `room.glb` and the robot: the
editor's background browser (then **+ Scene**, now the Sets panel) listed *Test Room* after the 12 shipped backgrounds, with
both camera thumbnails, and made a scene in its second view; the player opened a movie
made in it with `mmedit` (the robot walking behind the cube) and drew the robot hidden
behind the cube.

## Sound

Browsers keep an `AudioContext` suspended until the page has had a user gesture.

- The player opens its output (cpal's WebAudio backend) only once the user has clicked,
  tapped or pressed a key (`mm_gui::web::user_activated`). Until then the playback
  controls show **Turn sound on** and the status line says *sound off: click anywhere to
  turn it on*. The volume and mute remembered from an earlier visit apply once it opens,
  and stay remembered meanwhile (changing the speed or the list before then doesn't forget
  them).
- `mm-gui`'s `web.js` also remembers every `AudioContext` the page creates and resumes
  any that is neither running nor closed (`suspended`, iOS's `interrupted`) on each click
  or key press (capture-phase listeners, for browsers that only allow `resume()` inside
  the gesture itself) and when the tab becomes visible again. The *Turn sound on* prompt
  shows for every such state.
- The site's SoundFont (32.3 MB) downloads only once the sound really plays and a movie
  with MIDI music is open (in the editor, plays, or a music sound is previewed), not at the first click (which may be *Load original content*).
  Parsing it blocks the page for a moment, so the movie is paused for that tick and plays
  on after, instead of jumping and stuttering mid-playback. *SoundFont…* takes the user's
  own `.sf2` instead.

The mixer and the MIDI synthesizer run on the main thread in cpal's buffer callbacks
(2048-frame buffers, ~43 ms at 48 kHz).

## The player's window

The layout is the desktop player's (`apps/movie-player/src/ui.rs`): a top bar (movie list
toggle, title, **View options** menu, **Open…**), the stage, a seek bar with the time
and the movie's length, and the playback controls below the stage (start, frame back,
play/pause, frame on, end, a speed menu, mute and volume, full screen). What the browser
changes:

- **Full screen** (F, double-click the stage, the button) is the Fullscreen API on the
  whole page (`document.documentElement`), not on Rune's canvas as winit would do it: the
  stage overlay canvas (below) is the canvas's sibling and would not show otherwise. Esc is
  the browser's own way out; `mm_gui::web` counts `fullscreenchange` events and the shell
  rebuilds the view when one comes. Browsers allow it only shortly after a click or key
  press. Where the page can't go full screen (iPhone Safari), or the browser turns the
  request down (`requestFullscreen`'s promise rejects: a frame without `allowfullscreen`, a
  policy), the player uses the full-screen layout inside the window. In full screen the
  controls lie over the stage's bottom edge and hide after 2.5 s without pointer movement
  or a key while the movie plays (Tab, or any other key the player uses, shows them
  again); they stay while a control in them has the keyboard, a
  menu is open, the pointer rests on them (not on touch screens, where nothing hovers), or a
  wait-for-click pause waits (they say so). Paused, nothing wakes the page to check.
- **Remembered** in `localStorage` (`3dmm-rs.player.sidebar`, `.speed`, `.volume`,
  `.muted`, `.folder`), every access in `try`/`catch`: a private window or blocked site data just
  starts with the defaults. Each change is written at once (storage is quick, and a tab can
  be closed at any moment), and only the values this tab changed, so two tabs don't undo
  each other's choices. (The desktop player keeps the same in its settings file, a second
  after the last change and when it closes.)
- **Narrow windows** (under 720 points, phones) start with the movie list closed; opened,
  it takes the whole window and closes again when a movie or scene is picked. The seek bar
  and controls shrink (no start/end buttons under 460 points, no volume slider under 560).
- **Dropping a `.3mm` or `.vmm` file** anywhere on the page opens it (`mm_gui::web::on_drop_file`:
  capture-phase `dragover`/`drop` listeners on the window, since Rune's canvas refuses drops
  outside a focused text field). Only the first file of a drop counts. A file whose name
  doesn't end in `.3mm` or `.vmm` ([formats/vmm.md](formats/vmm.md)) is refused in the status line without being read; a movie is read
  (up to 256 MB) one at a time: a drop while another is being read waits, and only the
  last one waiting is kept (a read still going after 30 s no longer holds the next one
  up, and picking or opening a movie forgets the queue). Every open that finishes later
  — a movie picked in the list (downloaded), a file chosen with **Open…** (read once
  chosen), a drop, the page's `?movie=` waiting for the content — takes a number when it
  starts; one that lands after a newer one started is not opened, and a `?movie=` still
  waiting is given up.
- **Keys** with Ctrl, Alt or ⌘ are never the player's, so Ctrl+F, Ctrl+R and the like stay
  the browser's (except `<` and `>` typed with AltGr, which Windows reports as Ctrl+Alt).
  A held key repeats steps (frames, seeking, the volume) but not toggles (play, mute, full
  screen). Buttons take keyboard focus from Tab, not from a click
  (`El::keyboard_focus_only`), so Space after clicking a button still plays and pauses; a
  click in the movie list leaves the keys to the player too (Up and Down are the volume,
  not the next movie), while Tab to the list moves in it with Up and Down. Page Up and Down
  stay with a focused control.
- **Menus over the stage.** On Rune's CPU canvas the stage is a canvas of its own above
  Rune's (`ViewOptions::overlay`), which would hide a menu or the full-screen controls drawn
  over it. `ViewOptions::covers` names those elements; `overlayPlace` cuts their
  rectangles out of the overlay with a `clip-path` (even-odd path), so Rune's drawing shows
  there. Rune draws the stage empty under them, so they are opaque. The rectangles are made
  disjoint first (`view.rs`'s `disjoint_holes`), as a menu over the full-screen controls
  overlaps them and even-odd would cover the overlap again. Tooltips aren't keyed elements
  the overlay can know about: those of the bars above and below the stage open beside their
  control, inside the bar, rather than over the stage.

Checked in headless Chromium (2026-12-08, local build): 1280×800 with the list shown,
hidden (remembered across a reload) and with each menu open; 390×844 at 3× as a phone, with
the list open and with nothing loaded; F, Esc, double-click and the controls hiding and
coming back in full screen (headless Chromium does enter page full screen). The overlay
against Rune's own WebGL2 drawing of the same frame (HOSPITAL's first picture), at device
pixel ratios 1, 1.5 and 2: identical with the list hidden, and at 1.5 with it shown; with
it shown at 1 and 2, 0.12–0.13 % of the stage's pixels differ, the texel-edge columns
described in [performance.md](performance.md); with a menu open, only the menu's
rectangle differs besides those. `scripts/web-overlay-check.mjs --holes` (same day, device
pixel ratios 1, 1.5 and 2) found none of the overlay over the speed menu, over the
full-screen controls, or over both with the menu open across the controls, and the
overlay showing everywhere else on the stage; built with the holes passed as they were
(overlapping), it fails that last case (3,930 covered pixels at 1×). Tooltips of the
controls open beside them, in the bar, in both layouts; a full-screen request the browser
rejects (a stubbed `requestFullscreen`) gives the in-page full-screen layout; drops: a
`.txt` is refused unread, of three movies dropped at once the last opens, and a movie
picked from the list after a drop wins over the drop.

## The editor

`editor/` is `movie-editor` ([edit.md](edit.md#in-a-browser-m8)): the same content panel
(*File ▸ Content…*, or the stage before any content is loaded), and the site's samples
under *File ▸ Samples…* (`editor/?movie=JUNGLE` opens one). The layout is the desktop's
(rail and library, inspector, timeline and scenes, menus, tooltips, the shortcuts list); the
side panels' state and widths are kept in `localStorage` (`3dmm-rs.editor.*`). A movie,
WAVE, MP3 or MIDI sound, or content pack `.zip` dropped anywhere on the page opens (the
first file of a drop). What the browser adds, all in `mm_gui::web` (`web.js`):

- **Saving.** Where the File System Access API exists (Chromium-based browsers),
  Save As… shows the system's save dialog (`showSaveFilePicker`) and the page keeps the
  file's handle, so Save (Ctrl+S) writes the same file in place (`createWritable`: the file
  is replaced whole when the write closes). Open… uses `showOpenFilePicker` there, so an
  opened movie saves in place too, after the browser's permission prompt. Elsewhere
  (Firefox, Safari) Save As… offers the movie as a download and Open… is the file input.
- **Autosave** (`apps/editor/src/autosave.rs` decides, `web.rs` stores). Unsaved changes
  go to IndexedDB (database `3dmm-rs`, store `store`, one record per tab, key
  `editor-autosave:<session id>`: the movie's bytes, its name and the time) 2 s after the
  last change, at most 30 s after the first change the record lacks, and when the page is
  hidden; up to 64 MB. Each tab holds a Web Lock named after its record (`navigator.locks`,
  `mm_gui::web::lock_hold`); at start a tab lists the records (`store_list`, bytes not
  copied) and offers those whose lock nobody holds, locking each while it offers it, so a
  live tab's record is never offered to or deleted by another. Restore asks about unsaved
  changes first (and again if the movie changed while the record was being read) and
  deletes the old record only once the restored movie is in the tab's own record or
  saved; a restored movie replaced before that leaves the record to be offered again. A save in place deletes the tab's record once the write is done; after a
  download the record stays marked *done* and a later visit deletes it (unless the movie
  changed since). Records are size-checked before their bytes are copied out of
  IndexedDB (`store_get` refuses non-records and records over the limit). Until a change
  is in the store (typing not committed yet, a save still being written), leaving the
  page asks first (`beforeunload`, `mm_gui::web::set_leave_warning`). It is a per-browser
  safety net, not storage: private windows and cleared site data lose it. Without Web
  Locks (browsers before 2022, and plain-HTTP origins other than `localhost`, such as the
  site served on a LAN at `http://192.168.x.y:8000/`: Web Locks need a secure context)
  each tab writes a heartbeat (`editor-beat:<session id>`, every 20 s and when shown
  again), and only records whose record and heartbeat are both older than 3 minutes are
  offered (several tabs may offer the same one) or deleted (checked again in the deleting
  transaction, `storeDeleteStale`). A tab being closed (`pagehide`) marks its record
  closed in `localStorage` (written at once; IndexedDB work started then is aborted) and
  tries to delete its heartbeat, so a tab opened right after offers its changes; one
  shown again from the back-forward cache unmarks it on its heartbeat. A tab that left
  records alone as possibly alive looks once more 3 minutes later. Times more than 3
  minutes ahead of the clock (it was put back) are not trusted: such records are offered
  and deleted only when asked (Discard, or once restored). A tab whose record went anyway
  (frozen meanwhile) finds out on its next heartbeat and writes it again, leaving asking
  first until it has; one whose heartbeat can't be written says so in the status line and
  keeps leaving asking first while it has unsaved changes.
- **Page hidden.** `mm_gui::web::on_page_hidden` listens on the window in the capture
  phase; what it lands in the app runs in the same task (Rune drains updates from a
  microtask), so switching tabs or minimising stores the changes at once even though the
  page draws no frames while hidden (checked in headless Chromium: the IndexedDB `put`
  starts before any timer or frame). Closing the page is different: winit ends the app's
  event loop in its own `pagehide` handler and browsers abort IndexedDB work of a page
  being unloaded, so changes not stored by then rely on the leave warning.
- **Responsiveness.** No threads (Pages has no COOP/COEP, so no SharedArrayBuffer):
  opening, saving and parsing the SoundFont run one frame after the status line says so,
  thumbnails are redrawn one scene a frame, and async work (downloads, file reads and
  writes, IndexedDB) lands in the app through `mm_gui::web::spawn`.

## File dialogs: no JSPI

Rune's `Tx::pick_file` shows `<input type="file">` in a browser, but its blocking
`FileHandle::read_bytes` needs JSPI (Chromium 137+ only). `mm_gui::files::open_file_button`
now reads browser handles with the async `FileHandle::read` and lands the bytes in app state
through the app's `rune::AppHandle` (`mm_gui::web::spawn`; closures over app state aren't
`Send`, so only an id crosses `AppHandle::update`). That works in every browser. The same
mechanism carries downloads and folder picks.

| Browser | Opens files / folders | Draws with | Notes |
| --- | --- | --- | --- |
| Chromium 14x headless (Playwright), **tested** | yes / yes | CPU canvas (no GPU adapter headless); WebGL2 with the GPU enabled (`--use-angle=gl --enable-gpu`, see [performance.md](performance.md)) | deployed site and local builds: content all three ways, samples, `?movie`, sound + MIDI, both viewers; the editor (download saves, a stand-in File System Access API, autosave and restore); no console errors |
| Chrome, Edge (desktop) | expected yes / yes | WebGPU; WebGL2 where WebGPU is off (Linux) | not tested by hand |
| Firefox | expected yes / yes | WebGPU on Windows (141+); WebGL2 elsewhere | not tested (Playwright's Firefox didn't download here) |
| Safari | expected yes / yes | WebGPU (26+) | not tested |

## Performance

- **Build:** release, `opt-level = 3` (Rune's script defaults to `s`; the renderer runs
  every frame), thin LTO, one codegen unit, name section removed. `wasm-opt -Oz` (run by
  `scripts/web-site.sh` when installed) saves only ~1 % gzipped (4.10 → 4.05 MB on
  bkgd-viewer), so CI doesn't install binaryen.
- **Sizes** (raw / gzip): player 14.8 / 5.7 MB, editor 15.6 / 6.1 MB, actor viewer
  13.7 / 5.3 MB, background viewer 13.2 / 5.1 MB, plus 0.9 MB of fonts (fetched after the
  first frame). Rune's WebGL2 fallback adds about 2.9 / 1.0 MB to each.
- **Frame time** (headless Chromium, 1920×1080, playing Venus31 faithful 1×; details and
  method in [performance.md](performance.md)): 60 frames/s with the main thread busy
  ~104 ms/s on the CPU canvas (the stage in its overlay canvas), ~206 ms/s at 2× DPI, and
  ~64 ms/s through WebGL2. Before the overlay and WebGL2, the CPU canvas repainted the
  whole scaled stage for every new picture: 517 ms/s at 1× and a saturated 7 frames/s at
  2×. Start-up long tasks: wasm instantiation ~150 ms, opening a movie (timeline
  precompute, sound decoding) 50–100 ms. The actor viewer indexes the library (opens every
  content file) in ~60 ms.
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
WebGPU need a secure context: `localhost` or HTTPS (see below for what that means on a
network).

`scripts/web-folders-test.mjs` checks the movie list's folders, search and links, with
`scripts/serve-local.py` serving made-up movies; run it with `BIND=` an address of this
computer other than 127.0.0.1 to check a page that is not a secure context.

Headless checks used Playwright with the system Chromium: wait for
`canvas[data-rune-canvas]`, read the accessibility mirror (`[data-rune-a11y]`) for the
status lines, click to start the sound, answer file choosers with `fileChooser.setFiles`
(a directory for *Folder…*), and take screenshots.

## Your own movies on your network

`scripts/serve-local.py` serves the player with folders of your own movies, to watch them
from another computer, tablet or phone at home:

```sh
scripts/serve-local.py --movies Club=/data/movies --lan
```

It prints the addresses to open (`http://192.168.1.20:8080/player/`). `--movies NAME=DIR` can
be repeated; without `--lan` (or `--bind ADDRESS`) only this computer can connect. The first
run builds the player in `target/site-local` (`--build` builds it again, after an update);
the movies are served from where they are. It needs only Python 3, and for the build what
[Building and testing locally](#building-and-testing-locally) needs.

What it answers: GET and HEAD for the site's files and for the `.3mm` and `.vmm` files found
under each DIR when it started. Links, hidden files, other files, folder listings and
anything else on the disk are a 404. `--lan` refuses addresses outside private networks, and
requests for another host's name are refused, so that a web page can't reach it through the
browser: it answers to its addresses, `localhost`, and this computer's own names
(`box`, `box.local`, and its full name if the system knows one). Add others, such as one the
router gives it, with `--host box.lan` (repeatable). There is no password: anyone on the
network can watch. A firewall must let the port in.

It keeps at most 128 connections at a time, 32 from one address (a browser opens up to 6),
and ends those that are idle for 20 s, take over 10 s to send a request, or accept less than
256 KB of an answer in a minute.

If DIR, or the folder around it, has the `index.json` of the
[community corpus](community-corpus.md) (paths from DIR, or from the folder it is in), movies that didn't load there are marked *won't
open*, and those that need another product's content *needs add-on*. The player refuses the
latter until their content pack is added.

**Plain HTTP.** Browsers treat `http://` pages of another computer as not secure and leave
out Cache Storage, `crypto.subtle`, WebGPU, Web Locks and the clipboard. The player works
without them, checked in headless Chromium on a LAN address: drawing (WebGL2 and the CPU
canvas), sound (cpal's WebAudio backend needs no AudioWorklet), full screen, downloads
(checked by size only, not hash). The difference: the 80 MB of original content is kept only
by the browser's HTTP cache, so some visits download it again. For HTTPS give `--cert` and
`--key` (PEM), from a local authority your devices trust, such as `mkcert`'s. With a
self-signed certificate each browser warns first.

## Deployment

`.github/workflows/pages.yml` runs on pushes to `main` and by hand: builds the site
(toolchain from `rust-toolchain.toml`, wasm-bindgen CLI through `taiki-e/install-action`,
content through `.github/actions/content`, the SoundFont through `get-soundfont.sh`),
uploads it with `actions/upload-pages-artifact` and deploys it with `actions/deploy-pages`.
Actions are SHA-pinned; only the deploy job has `pages: write` and `id-token: write`.

## Limitations

- Everything runs on the main thread; a long movie's first open can pause the page briefly.
- The content stays in memory (~80 MB of files plus what is parsed from them).
- The player exports nothing (video, WAVE) on the web yet; the editor saves movies.
- Firefox and Safari have no File System Access API: the editor's Save As… downloads
  (each save is a new file in the downloads folder).
- Mobile layouts aren't designed for, except the player's (above): the other apps assume a
  desktop window. Touch works as a mouse; there are no gestures.
