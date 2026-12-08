# Checking our files in retail 3D Movie Maker

Status: milestone M9, done 2026-12-03. The movies, packs and rooms our tools write were
opened, played, edited and saved by the retail 3D Movie Maker 1.0 (US and UK discs) under
Wine 11.20. This page covers the harness that does it (`scripts/retail/`) and what was
seen. Retail found four bugs of ours, now fixed (see [Fixed](#what-failed-and-was-fixed)).

![A content pack's robot in retail's actor browser, and a movie in an imported room](img/retail-pack.png)

*Retail 3D Movie Maker under Wine. Left: the actor browser listing an imported robot from
a content pack, with its thumbnail. Right: the Studio's stage showing a movie made by
`mmedit` in an imported room (`mmbkgd import`): the robot walks behind the cube, which
hides its legs.*

## The harness

`scripts/retail/retail.py` runs the game on its own X display and its own silent sound
server, in a Wine prefix of its own. It reads screenshots straight from the display's
memory and sends input through XTEST, so it needs no window manager, and nothing shows on
the desktop. Only the Python standard library is used, plus `wine`, `Xvfb`, `bsdtar` and
libX11/libXtst (the cookie file is written by the harness itself; `xauth` isn't needed);
`pipewire` and `wireplumber` for sound; `aseqdump` and
`aconnect` (alsa-utils) for MIDI (required when the host has an ALSA sequencer: see
[isolation](#isolation-and-wine-settings)).

```sh
# Once per disc: extract the image and install what SETUP.STF would.
python3 scripts/retail/retail.py setup /path/to/3DMOVIE.ISO
# Make the movies of the check (one per editor feature, broken copies, rewritten samples).
cargo build --release --bins
python3 scripts/retail/fixtures.py target/retail/fixtures \
    --content target/retail/us/disc/3DMOVIE --samples target/retail/us/disc/SAMPLES
# Open, play to the end and save each one in retail.
python3 scripts/retail/retail.py check --save target/retail/fixtures/actors.3mm
# Step the Studio to frames and compare the stage with mmmovie's picture.
python3 scripts/retail/retail.py compare target/retail/fixtures/actors.3mm 1:1-35/5
python3 scripts/retail/retail.py stop
```

Every command takes `--work DIR` (default `target/retail/us`; one per disc, for example
`target/retail/uk`), which holds the extracted disc, the prefix, a private home directory
and the running state. `target/` is ignored by git; nothing from the disc goes into the
repository.

| Command | Does |
|---|---|
| `setup ISO` | Extracts the image with `bsdtar`, makes a prefix (`wineboot`), copies the files SETUP.STF installs to `C:\Program Files (x86)\Microsoft Kids\3D Movie Maker`, the sample users' movies and the Comic Sans fonts, and writes SETUP.STF's registry values (under `WOW6432Node`). The disc is drive D:. |
| `pack DIR REG` | Installs a content pack as [import.md](import.md#installing-in-retail) says: the directory beside 3D Movie Maker's, the `.reg` imported. |
| `start [MOVIE]` | Starts the display, the sound server, the MIDI recorder and `3DMOVIE.EXE /M` in a 640×480 Wine desktop. A movie given is copied to `C:\m` and opened in the Studio. |
| `status` | `idle` (a movie open in the Studio, with the scene and frame read off its counters), `playing`, `balloon` (a message), or `other` (anything else, such as an empty Studio). |
| `check [--save] [--no-play] [--expect-refused] MOVIE…` | For each movie: start, wait until it is open, play it from the first scene until it stops, for at most 4 minutes (clicking the stage after 4 s without change), recording a picture a second, the stage's distinct pictures per frame, the sound (`.wav`, loudness per second) and the MIDI notes; with `--save`, save it with the Studio's portfolio and keep the file. Writes `OUT/NAME.json` (with `problems`, and the file's SHA-256 before and after a save) and prints it. It fails (exit 1) unless the movie opened, playing ended with the Studio idle on the last scene's last frame as `mmmovie dump` gives it, and a save changed the file; with `--expect-refused`, unless retail refused to open it with a message (a balloon; the game quitting or anything else fails). `exited` in the JSON means the game had gone. |
| `compare MOVIE SCENE:FRAMES…` | Steps the Studio to each frame with the frame controls and compares the 544×306 stage with `mmmovie render`'s frame: the share of pixels differing by more than 1 and by more than 32, and a diff picture. |
| `save OUT` | Saves the open movie (portfolio, Save) and copies it out; prints the hashes before and after and fails if retail left the file unchanged. |
| `timing N` | Plays scene 1 of the open movie and prints, for N frames, when the 3-D picture and the text box change against the frame counter (for `text-timing.3mm`; [Text timing](#text-timing)). |
| `paste-actor X Y DX DY` | The Studio's Copy Actor on the actor at (X, Y), then Paste dropped at (DX, DY). |
| `theater MOVIE OUT` | Opens MOVIE in the Theater (the map, the Theater, "Yes, see a movie", the Open dialog) and writes a picture every 2.5 s, clicking the picture once on the way. |
| `shot`, `click`, `drag`, `key`, `type`, `windows [midi]` | Screenshots, input, and the Win32 windows with their text, or the MIDI devices Wine offers (`winlist.exe`, built with mingw on first use). |
| `env` | The environment the harness gives Wine, as shell `export`s. |
| `stop` | `wineserver -k` for this prefix, then the processes this work directory started, by PID, each only if it is still the same process (below). |

`fixtures.py` writes, with `mmedit run` scripts: one movie per editor feature (`scenes`,
`actors`, `paths`, `sounds`, `import-adpcm`, `import-pcm`, `import-actor`, `import-midi`,
`text`, `text-timing`, `text3d`, `clip` and `clip2`, `pause-click` and its control
`pause-none`); with `--samples`, each
shipped sample with every scene written again by us (`re-NAME.3mm`: each scene's
transition changed and set back, so only the thumbnails, redrawn by us, differ from the
original); and broken copies of `paths` (`bad-*.3mm`).

### Isolation and Wine settings

- `WINEPREFIX`, `HOME`, `XDG_*` and `XDG_RUNTIME_DIR` point inside the work directory, so
  the prefix's "My Documents" links land in the private home. Only `PATH`, `LANG` and
  `LC_ALL` are kept from the caller's environment.
- Drives: only C: and the disc as D:. Wine's mount manager learns the host's disks from
  UDisks over the system D-Bus and gives them letters (an `e::` link to a loop device came
  back that way); `DBUS_SYSTEM_BUS_ADDRESS` and `DBUS_SESSION_BUS_ADDRESS` point at no
  socket. Every `start` first brings the prefix up to date (`wineboot -u`, so an update
  for a newer Wine can't add links afterwards), then removes every link in `dosdevices`
  but `c:` and `d:`: other drives, and the `com1` to `com32` serial port links Wine
  re-adds for the host's ports. Wine's shell
  also lists the host's root as "/" in file dialogs; its namespace keys are deleted at
  setup (and again at `start` if a prefix update restored them), so the game's Open and
  Save dialogs show only C: and D:.
- `WINEDLLOVERRIDES=winemenubuilder.exe=d;mscoree=d;mshtml=d`: no desktop entries or file
  associations, no Mono or Gecko prompts.
- Display: `Xvfb :N -nolisten tcp -auth run/xauth`, with a fresh MIT-MAGIC-COOKIE in
  `run/xauth` (no `-ac`, so other local clients can't connect to it). N is the first free
  number from 64 on: no lock file, no socket file and no abstract socket of that number.
  (Not `-displayfd`: an X server takes another server's socket file for a stale one and
  replaces it, which on a first try took over `:0`'s socket path.) `-fbdir` maps the
  screen to a file the harness reads. `DISPLAY` and `XAUTHORITY` are set only for that
  server and `WAYLAND_DISPLAY` is not passed on.
- Processes: `run/state.json` records each process started with the boot ID and its
  start time (`/proc/PID/stat` field 22). A PID is signalled or its display reused only
  if both still match, so a stale file never makes the harness stop someone else's
  process or draw on someone else's display.
- Sound: a PipeWire with its own config, socket and a `null-audio-sink` (which keeps
  time, so waits for sounds end as they should), and `wireplumber -p policy` to link the
  game's stream to it; the prefix's Wine uses `winepulse` with `PULSE_SERVER` set to that
  socket. Nothing reaches the user's sound server. The sink's monitor is recorded with
  `pw-record` into the `.wav`.
- MIDI: the ALSA sequencer is the host's, not private: Wine offers each writable port
  on it as a MIDI device, the user's synthesizers included. `aseqdump` (started before
  the game) is a port that only writes the notes down, and the prefix's MIDI mapper is
  pinned to it (`MIDIMap`: `UseScheme` 0, `CurrentInstrument` "aseqdump - aseqdump"), at
  setup and again at every `start`. `check` (before and after playing), `timing` and
  `theater` (after playing) read `aconnect -l` and stop the game and fail unless our `aseqdump` is still
  running (the process started, by PID and start time) and no Wine client of this prefix
  is connected to any other port; failing to run `aconnect` fails too (seen working by
  pinning the mapper to "Midi Through Port-0": "Wine's MIDI went to sequencer client 14,
  not our recorder: stopped"). Without `aseqdump` or `aconnect` on a host with a
  sequencer, `start` refuses.
- The registry answers the start-up questions beforehand (`WaveOutMsg`, `MidiOutMsg`,
  `GreaterThan8bppMsg`, `SwitchResolution` 0), and `/M` keeps the game from minimising
  when another window is activated. Retail runs in 24-bit colour under Wine with no
  change. The executable is not patched; no CD check had to be worked around (with the
  disc as D: the game finds its content there).
- Wine's msadpcm and MIDI are Wine's own, not Microsoft's: what was heard says the files
  play, not how Windows would round them.

## Results

US disc (`3DMOVIE.EXE` of 9 October 1995) unless marked; the UK disc is compared
[below](#us-and-uk-discs). "Verified" means seen in retail as stated; "fixed" means it
failed first, was fixed on our side and then seen working.

| What | Result | How | Evidence |
|---|---|---|---|
| Retail starts, opens and plays a shipped sample with sound and MIDI | verified | all 16 US samples open and are saved; BONGO, THELODGE, GRAVEYRD and CITYTOUR played to the end with sound and MIDI | `out/GRAVEYRD.json` |
| Damaged movies | verified | Truncated, header zeroed: "Due to technical difficulties we can't open this file". Unknown template number, unknown product (sid), unknown background: "We're having trouble copying some information from the CD-ROM". An actor's `GGAE` or `PATH` filled with junk: an empty Studio and **no message** | `out/bad-*.json`, [screens](#how-failure-shows) |
| Damaged or missing packs | verified | A movie using a pack that is not installed: "Hey! I can't find this CD! Robot Pack. Do you want me to look again?". The pack's `.3cn` truncated: "Due to technical difficulties we can't open this file" | |
| New movie, scenes, backgrounds, camera changes, transitions, a pause for sounds, moving and duplicating scenes (`scenes`) | verified | Opens, plays through its 5 scenes, saves | `out/scenes.json` |
| Actors and props: add, action, costume, size, stretch, rotate, freeze, exit and enter, normalize, cut, rename (`actors`) | verified | Opens, plays to frame 35, saves; stepped frames compared (table below) | `out/actors-compare/` |
| Recorded and edited paths, rejoin, fill (`paths`) | verified | Same | `out/paths-compare/` |
| Scene and actor sounds, queue, loop, volume, motion match, pause for sounds (`sounds`) | verified | Plays to frame 40 in 12.6 s (the pause waits for the sound); sound heard | `out/sounds.wav` |
| Imported WAV as MS ADPCM and as 8-bit PCM | verified | The tone heard for 2 s from frame 4: 440 Hz is the strongest frequency of the recording, peak about 62% | `out/import-adpcm.wav`, `out/import-pcm.wav` |
| Imported sound on an actor | verified | Heard at the actor's frame | `out/import-actor.wav` |
| Imported MIDI | verified | Exactly the notes 60 62 64 65 67 69 71 72 were sent, in order | `out/import-midi.json` |
| Text boxes: story and credits, fonts, sizes, styles, colours, alignment, background, hiding, deleting (`text`) | fixed | The background was drawn over the box's border; now inside it, as retail | `out/text-compare/` |
| When a text box shows | verified | See [Text timing](#text-timing) | `retail.py timing 20` on `text-timing.3mm` |
| 3-D text: add, shape, font, material, action, edit (`text3d`) | verified | Opens, plays, saves; 0.1% of pixels differ by more than 32 | `out/text3d-compare/` |
| Copy and paste of actors, paths, text boxes and a scene, across movies; cut (`clip`, `clip2`) | verified | Both open, play and save | `out/clip*.json` |
| Thumbnails | verified | Retail's Open dialog previews our movies with their first scene's thumbnail (drawn by us). The scene sorter was not opened | `docs/img/retail-open.png` |
| Retail saves our movies | verified | All fixtures that open and the 16 rewritten samples saved by retail (not `pause-click`, whose play never ends, nor the `bad-*` ones retail refuses); `mmmovie diff --play` finds only the title and the `MVIE` name (retail names a movie after its file) and, in CITYTOUR and SPACE, the order of the source list (retail writes the session's merged list). The same as for the shipped samples saved by retail, the control | `out/*-retail.3mm` |
| Retail edits our movie and our tools read it | verified | An actor pasted into `text3d.3mm` (ours) in retail (`paste-actor`, then `save`); `mmedit check` gives 0 warnings on it and on every retail save | `target/retail/snd/cross.3mm` |
| Rewritten samples (`re-*`: every scene written by us, thumbnails redrawn by us) | verified | All 16 open and are saved by retail (on the UK disc; on the US disc the 11 that stopped by themselves); Played: 11 (BONGO, BOOOOOO, CITYTOUR, GRAVEYRD, HAUNTED, HOSPITAL, JUNGLE, MESSAGE, THELODGE, THETHIEF, WHERE) to the end; SPROG, TERROR and THEBOOK until the 4-minute limit, still playing; SPACE and VENUS31 until the harness mistook a frame for a message (the white astronaut of SPACE scene 11, VENUS31 scene 2 frame 81), at exactly the frames where the original samples stop it too, the control. Stepped frames of `re-graveyrd` (18) and `re-bongo` (9) are pixel for pixel what retail shows for the originals (by hand: `compare` run on both, then `magick compare -metric AE` on each pair of `*-retail.png`) | `out/G-*`, `out/B-*` |
| Actor and prop packs | verified | Listed in the browsers with thumbnails; placed; actions listed by name and previewed; recorded; costume changed; a movie saved with them names the pack's product, and `mmedit check` reads it | `docs/img/retail-pack.png` |
| Room packs | fixed | Retail refused a movie in an imported room without a message: our rooms had no `BDS`. Now listed in the scene browser with camera thumbnails; both views work; the robot is hidden behind the cube where it should be | same |
| Pack chunk numbers above `0x40000000`, precomputed normals and bounds, sid registration | verified | All of the above works with them; stepped frames differ from ours in 0.02–0.17% of pixels | `pk/out/pack/` |
| Pack on the hard disk or only at a drive root | verified | In `Microsoft Kids\Robots` everything works. At `C:\Robots` only, a movie using it opens, but the actor browser doesn't list the robot (3 pages instead of 4): the browsers read thumbnails only from product directories under `Microsoft Kids` | |
| Pause for a click (`pause-click`) | retail limitation | See [open questions](#open-questions): retail's Studio can't make this pause, and under Wine a click resumes it neither in the Studio nor in the Theater | `theater` pictures |
| Pasting an actor with a deleted sound | fixed | See [open questions](#open-questions) | `target/retail/snd/` |
| UK disc | verified | See [below](#us-and-uk-discs) | `uk/out/` |
| Theater playback | partly | `theater` plays a movie there: `pause-none` (the control) plays its two scenes to the end | |
| The building, Help | not tested | The harness opens movies straight into the Studio | |

`out/` is `target/retail/us/out/` and `pk/` is `target/retail/pk/` (a second US prefix
with the pack installed).

### How failure shows

Retail reports a file it can't read with a red-framed balloon (`status` says `balloon`).
Two cases give **no message**: an actor whose events or path are junk, and (before the
fix) a background without a `BDS`. Both leave an empty Studio with no movie: `status`
says `other`. So a check must look for the movie being open, not only for a message. The harness tells a balloon by its colours, which a few frames of the samples
also have (SPACE, VENUS31): a `balloon` while playing needs a look at the screenshot.

### Frame comparison

Stepped Studio frames against `mmmovie render`, 544×306 stage. Wine draws a few palette
reds one step off (127 for 128, 191 for 192), so differences of 1 are not counted.

| Movie | Frames | Pixels differing by more than 1 | by more than 32 |
|---|---|---|---|
| Frames with only the background (`re-graveyrd` scene 2 before its actors enter, BONGO scene 2 frames 106 and 121) | 7 | 0.000% | 0.000% |
| GRAVEYRD scene 1 (3-D text) | 6 | 0.51–0.67% | 0.49–0.65% |
| GRAVEYRD scene 2 (three large textured actors) | 5 | 9.97–10.03% | 6.24–6.26% |
| GRAVEYRD scene 3 | 7 | 0.25–3.20% | 0.21–2.09% |
| BONGO scene 2 | 9 | 0.00–6.57% | 0.00–3.68% |
| `actors` | 7 | 1.48–2.67% | 0.78–1.68% |
| `paths` | 9 | 1.10–1.47% | 0.61–0.75% |
| `text` (boxes over the street) | 5 | 0.61–1.29% | 0.44–0.91% |
| `text3d` | 5 | 0.39% | 0.11% |
| Pack actor and room | 8 | 0.02–0.17% | |

The large differences are inside textured actors: retail's BRender maps textures with its
own perspective steps and dithering, which `mm-render` doesn't copy (see
[rendering.md](rendering.md)); their outlines, positions and poses match. Text boxes
differ in glyphs, since Wine substitutes its own font for Arial and ours is Inter.

### Text timing

While playing, a text box shown from frame 10 appears when the frame counter shows 10,
while the 3-D picture is already frame 11; a box hidden at frame 15 goes when the counter
shows 15. Retail's 3-D picture runs a frame ahead of text boxes and sounds, which is what
our player does ([playback.md](playback.md)). When stepping in the Studio, the box shows
from its first frame.

### Open questions

- **The pause until a click.** Retail's shipped Studio has no tool for it: the Sounds
  room's pause tools are Wait For Sound to End only (the others are Play Once, Loop,
  Listener and Action Matcher), and in the source no gadget enqueues `cidPauseUntilClick`
  (`kidPausesMouse` appears only in the help tour and tooltips). So retail can't make one
  and there is nothing of retail's to compare our event with; ours matches what
  `SCEN::FPauseCore` writes. Played: in the Studio the movie stops at the pause and 59
  clicks over 4 minutes don't resume it, only Stop ends it (while playing the Studio
  covers the stage with a "glass" GOB, `kidGenericGlass`). In the Theater, `pause-click`
  (a click pause at frame 4 of scene 1, then a second scene) stays on scene 1 after a
  click, a slow click, Space, Return and a right-click, while `pause-none` (the same
  without the pause) goes on to scene 2 and ends. So under Wine a click ends it nowhere;
  whether Windows behaves otherwise is not known. No shipped sample uses this pause.
- **An actor pasted with a deleted sound** (an `MSND` whose data was deleted): retail
  **keeps** the sound event and the `MSND` (without data), both in the same movie and
  pasted into another one. We dropped it, with a warning; now we keep it (fixed). The
  source agrees: `ACTR::FPaste` drops an event (`ercSocNoSndOnPaste`) only when the
  `MSND` chunk itself is missing, which a copy can't leave. Pasting the same actor with
  `mmedit` gives the same events as retail's paste (`mmmovie diff`: only the place it was
  dropped at, the source list and the thumbnail differ).
- **Does a text box show from its first frame?** Yes when stepping; when playing, from the
  first frame by the counter, with the 3-D picture a frame ahead (above).
- **The MS ADPCM rounding** Microsoft's encoder used is not settled by this: Wine's
  msadpcm codec is Wine's own.

## What failed and was fixed

| Bug | Commit | Test (needs no retail) |
|---|---|---|
| A movie in an imported room didn't open, with no message: `BKGD::FAddTagsToTagl` needs `BDS`, `GLLT`, `GLCR` and `CAM` 0, and our rooms had no `BDS`. Every built background now has a `BDS` (with an invalid tag when there is no default sound) and a palette. **Room packs made before this must be imported again.** | `mm-bkgd: every built background has a BDS and a palette` | `mm-gltf` `tests/room.rs` `reimport_replaces_in_place` |
| A text box's background covered its 5-pixel border | `mm-movie: a text box's background fills only inside its border` | `mm-movie` `tests/synthetic.rs` `text_box_background_stays_inside_the_border` |
| A pasted actor lost the events of a deleted sound | `mm-edit: a pasted actor keeps the events of a deleted sound` | `mm-edit` `tests/clipboard.rs` `deleted_sounds_do_not_block_the_clipboard` |
| `mmedit … --at -12,-5` was taken as an option | `mmedit: --at takes a negative X` | `mmedit` `tests/cli.rs` `scripted_actors_save_reopen_and_play` |
| A deleted sound no scene used any more stayed in our saves; retail's `MVIE::_DoSndGarbageCollection` drops it whenever the movie closes | `mm-edit: saving drops deleted sounds nothing uses` | `mm-edit` `tests/clipboard.rs` `save_drops_unused_deleted_sounds` |
| Room packs made before the `BDS` fix weren't flagged: `mmbkgd pack` now warns, and `mmedit check` fails on a movie using such a room | `mm-bkgd, mmedit: warn about rooms retail won't open` | `mmbkgd` `tests/cli.rs` `pack_warns_about_rooms_without_a_bds`; `mmedit` `tests/cli.rs` `imported_room_hosts_a_movie` |

## US and UK discs

The UK disc has a different `3DMOVIE.EXE` (27 October 1995, the same size), different
`3DMOVIE.CHK`, `STUDIO.CHK`, `SHARED.CHK`, `BUILDING.CHK`, `HELP.CHK`, `HELPAUD.CHK`,
videos and help file, `SNDS.3CN` (the same 1,425 chunks, 12.7 MB against 10.8 MB),
`SOUND.3TH` and `TDFS.3CN`; the backgrounds and templates are the same files. Its samples
differ: DREAM, GENIE, HEADER, HISTORY, VISITORS and BOOOOOOO are UK-only, BONGO,
BOOOOOO, GRAVEYRD, JUNGLE, SPROG and WHERE US-only, and the shared names were saved
again (other titles, source lists, roll calls).

With the UK disc in its own prefix (`--work target/retail/uk`), everything above that was
run again behaved the same: its 16 samples open and are saved by retail (only the title
differs, or nothing where the title is the file name); the 12 feature movies open, play
to the same last frames with the same sound peaks and MIDI notes (the scale exactly),
and are saved; `scenes`, the 16 US and 16 UK rewritten samples open and are saved; the
broken movies give the same messages (and the same two silent failures); the Robot Pack,
installed the same way, plays with its actor and its room, and `mmedit check` reads
retail's saves of those movies without warnings. Once the pack was installed, every movie
retail saved, the rewritten samples too, gained the pack in its source list: retail
writes the session's merged list (`TAGM::PgstSource`), not the movie's. Nothing of ours depends on
which disc it was made with: the backgrounds and templates are the same files. The two
discs are compared file by file and chunk by chunk in [editions.md](editions.md), which
also covers choosing between their sounds and 3-D fonts.
