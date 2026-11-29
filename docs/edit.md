# Movie editing: `mm-edit`

`mm-edit` holds a movie being edited and saves it the way 3D Movie Maker 1.0 saves. It is
milestones M1 and M2 of the [editor design](editor-design.md): the working document, the
retail-order rewrite and the semantic diff (M1); commands with multi-level undo, the scene
operations, thumbnails drawn as retail draws them, and the `mmedit` command line (M2).
Actor, sound and text-box editing come with M3 and later. The crate does no I/O and builds
for wasm32 (the thumbnails need its `render` feature). Source references are to
`Microsoft-3D-Movie-Maker/` (`SRC/ENGINE`, `SRC/STUDIO`, `kauai/SRC`).

## The document

`MovieDoc::open(bytes)` reads the movie-level parts only: the first `MVIE` and its `MFP`,
the title (the `MVIE` name), the roll call (`GST` chid 0), the source list (`GST` chid 1),
`arid_lim` (the highest arid + 1, as `FReadRollCall` computes it), the user sounds (`MSND`
children of `MVIE`), and the scene list: `SCEN` children at chids 0, 1, 2, … up to the first
missing chid (`MVIE::PmvieNew`). Each scene is a `SceneSlot::Stored(ChunkId)`.
`scene_info(i)` reads its `SCENH`, name and thumbnail without decoding it.

`open_scene(i)` decodes a scene into a `SceneDoc` (`SCEN::PscenRead`), using
`mm_movie::SceneFile::parse`. The result has:

- the header, the start events (`StartKind::Actor(i)`, `TextBox(i)`, `Background`,
  `Camera`, `Unknown`, each with its stored `nfrm`) and the frame events;
- `ActorDoc`s: the decoded actor, the data order of its stored `GGAE` (retail's live group
  keeps the order of its edit history and writes it back that way), the embedded `TMPL` of a
  3-D text actor, and any other children;
- `TboxDoc`s: the decoded text box and its rich text exactly as stored
  (`RichTextRecord`), which is written back while the text is unchanged;
- the thumbnail, and the `SCEN`'s children that the scene's structures don't account for
  (`extra_kids`).

A scene that decodes with warnings (something skipped or repaired) is refused and stays
stored, because rewriting it would lose data. Opening a scene does not make it dirty.
`mark_scene_dirty(i)` opens a scene and marks it, and `SceneDoc::set_dirty` marks it after
an edit. `validate()` checks the invariants of design §4 on the open scenes: one
background, every actor and text box started exactly once, frame events sorted and in range
with only sounds, cameras and pauses, at most one camera change a frame, actors starting
with `Add`, events sorted by route location, arids in the roll call, and user sounds that
exist. Every sample movie passes before and after a rewrite.

**User sound tags.** A user sound (`sid` 0) is named twice: by its tag's `cno` and by the
scene's `MSND` child at the event's chid. Retail plays the child, and
`MVIE::FResolveSndTag` corrects the tag in memory whenever the sound is used. Opening a
scene does the same. Without that, `SCEN::FWrite` would adopt the `MSND` the stale tag names.
`THEBOOK.3MM` has 4 stale tags out of 15, left by sound imports. The other samples have none.

## Saving

`to_bytes(&SaveOptions)` returns the file the document saves as. `save` also continues from
it: every scene becomes stored again, and the new file's chunk history becomes the
document's.

**No changes.** The result is the loaded file, byte for byte. Serialising the chunk graph
again would not give that. 18 of the 24 samples keep garbage in the padding of the index's
variable parts (BONGO.3MM has an `R` after a chunk name, for example), and the 3DMMForever
fixture has a free map.

**Changes.** The save replays what retail does in a session that changed those scenes. Each
dirty scene, in index order, gets one `MVIE::FAutoSave` cycle, which is what happens when
the user leaves the scene (`FSwitchScen`). The last cycle is the Save itself. A cycle runs
these steps in order, because the order decides the chunk numbers:

1. `SCEN::FWrite` writes the scene into new chunks while the old scene still exists. Every
   new chunk gets the lowest free number for its tag (`CFL::_GetUniqueCno`). The chunks are
   created in this order:
   - the `SCEN` itself. Frame events with user sounds adopt their `MSND` at the event's chid
     if the scene has none there yet.
   - then, for each start event in order:
     - an actor: `ACTR` at chid 0, 1, 2, … (`ACTR::FWrite`: adopt the embedded `TMPL`, then
       `ACTF`, `PATH`, `GGAE`, and the actor's user sounds into the scene);
     - a text box: `TBOX` at chid 0, 1, 2, … (`TBOX::FWrite` → `TXRD::FSaveToChunk`:
       `RTXT`, `TEXT`, `GLMP`, and `AGPA` only if there are font arguments).
   - then `GGFR` (chid 0), `GGST` (chid 1) and `THUM` (chid 0). Last come the `SCENH` and
     the name.
2. The new `SCEN` is adopted at the scene's chid.
3. A new roll call `GST` is written, then a new source list `GST`. The last cycle drops
   roll-call entries with `cactRef == 0` (`fCleanRollCall`).
4. The `MVIE` is renamed to the title.
5. `DeleteChild` removes the old `SCEN` with the subtree only it kept alive, then the old
   `GST`s.

After the last cycle, `_FDoMtrlTmplGC` runs: `CFL::Delete` on every `MTRL` and `TMPL` that no
`sid` 0 tag of a scene names. That removes the ones without parents and clears the loner
flag of the others. With `SaveOptions::purge_unused_sounds`, the save also runs
`_DoSndGarbageCollection(fPurgeAll)`: user sounds that only `MVIE` refers to are removed, as
retail does when the document closes and the user agrees. A plain Save keeps them.

Finally, the file gets `CFL::FSave`'s layout for a new file
(`ChunkyDoc::set_compact_layout`):

- the data heap in index order with no gaps, so there is no free map;
- the index's data area in creation order: the chunks kept from the loaded file first, in
  their order, then the new ones in the order this save created them;
- the header `CHN2` 5/4, creator `SOC `, little endian.

Kauai's index is a GG, and `GG::FInsert` appends each new entry's data. So every retail
file records the order in which its chunks were created, across sessions. The tail of a
retail file's index is exactly the chunks of its last save, in the order above. This is
what the samples are checked against (below).

A scene that was opened but is not dirty keeps its chunks. Retail always rewrites the scene
that is open at Save. In this model the last dirty scene is the open one.

Unknown children (`extra_kids` of a `SCEN`, `ACTR`, `TBOX` or `RTXT`) are adopted again at
the same chids. Retail would drop them. A scene's `MSND` children are never extra: as in
retail, they come from the events. The data of a kept thumbnail is copied unpacked into the
new `THUM`, as retail writes back the `MBMP` it read (`MBMP::FWrite`). Retail never packs,
so the 15 packed thumbnails in four samples (CITYTOUR, MESSAGE, THETHIEF, VENUS31) grow
when their scenes are rewritten. Their unpacked bytes are the same.

The structures are written by the `mm_movie::encode` functions (milestone M0), which write
zero in the bytes that hold garbage in retail: `TAG.pcrf`, the `AEVADD` padding, and the GG
and index padding.

## Semantic diff

`semantic_diff(a, b)` compares two movie files and lists the differences, so an empty list
means the same movie. It works in two steps:

1. **Decoded structures.** Both files go through `MovieFile::parse`. Before comparing, it
   clears chunk numbers, the chids of actors and text boxes, the `cno` of `sid` 0 tags
   (which name chunks of the movie itself), the thumbnail ids and the start events' `nfrm`.
   Then it compares field by field: title, header, roll call, sources, user sounds, and per
   scene the header, start and frame events, the user-sound chids, the actors (arid, origin,
   lifetime, template, every route node and event) and the text boxes. Each difference gets
   a path such as `scene 3 / actor 1 / event 7`.
2. **Chunks the decoder does not interpret** (thumbnails, sound data, embedded templates,
   unknown chunks). They are found by their path from `MVIE`, one `(ctg, chid)` step at a
   time, such as `MVIE/SCEN#2/ACTR[0]/TMPL#0/…`. Actors and text boxes are numbered by their
   index in the scene, and the `RTXT` of a text box is matched whatever its chid. Each chunk
   is compared by name and unpacked bytes. A chunk with several parents is checked under
   every path. Chunks that can't be reached from `MVIE` are compared as a multiset of
   `(ctg, bytes)`.

`playback_diff(a, b)` plays two loaded movies with `Player` and compares a digest of every
`FrameState`: times, transitions, pauses, the background and camera, each actor's body,
action, cel, root matrix, step, posed parts with models, matrices and materials, the
drawing order, text boxes, and the sounds started and stopped.

To compare two files from the command line:

```
mmmovie diff a.3mm b.3mm          # one line per difference; exit status 1 if any
mmmovie diff a.3mm b.3mm --play   # also play both (needs content) and compare every picture
```


## Scene operations

The operations are ports of the `Core` functions of `MOVIE.CPP` and `SCENE.CPP`, as
methods of `MovieDoc` and `SceneDoc` (`ops.rs`). Frame operations take the frame the user
is at, retail's `_nfrmCur`: new frame events go after the events already at that frame
(`SCEN::_FAddSev` inserts at `_isevFrmLim`).

| Operation | Original | What it does |
|---|---|---|
| `MovieDoc::new(title)` | `MVIE::_FMakeCrfValid` | The working file of a new movie: `MVIE` (an `MFP` 2/2, the only loner), an empty roll call `GST` (chid 0), the source list `GST` (chid 1) with `"3D Movie Maker/3DMovie"` sid 2. Dirty, so the first save writes new `GST`s (2 and 3), as retail's does. |
| `add_scene(at, bkgd)` | `FAddScen`, `FNewScenInsCore`, `FInsScenCore`, `SCEN::FSetBkgdCore` | A new scene (`PscenNew`: frames 1..=1, dissolve) at `at`, named after the background, with the background as its only start event and the background's default sound (`BDS`: volume, loop, the `MSND`'s `sty`) at frame 1. |
| `change_camera(i, frame, icam)` | `SCEN::FChangeCamCore` | Stores nothing when `icam` is already in effect; replaces a change at the same frame, or removes it when it goes back to the previous view; a later change to the same view becomes redundant and is removed. A new scene starts with camera 0 and no event. |
| `set_background(i, bkgd, frame)` | `FSetBkgdCore` | Replaces the background, takes its name, **drops every frame event** and adds the default sound at `frame`. |
| `set_transition`, `set_scene_name` | `SetTransitionCore`, `SetNameCore` | |
| `set_pause(i, frame, wait)` | `FPauseCore` | Sets, replaces or (`Wait::None`) removes the pause at `frame`. The Studio offers "until click" and "until the sounds end". |
| `extend_scene(i, frame)` | `SCEN::FGotoFrm` | Past the last frame: the scene ends there. Before the first: the first frame moves back and takes its camera change with it (`_MoveBackFirstFrame`). |
| `chop` / `chop_back(i, frame)` | `FChopCore`, `FChopBackCore` | The scene ends (starts) at `frame`; frame events after (before) it go, except that chopping back keeps the latest camera change, moved to `frame`; text boxes that start after (end before) the cut go, the others last to the end (start at the cut). Refused while an actor lives across the cut: `ACTR::DeleteFwdCore` comes with the actor port (M3). |
| `insert_scene`, `remove_scene(at)` | `FInsScenCore`, `FRemScenCore` | Later scenes move; the scene's actors are counted in (out of) the roll call (`FAddActrsToRollCall`, `RemActrsFromRollCall`). Entries left at `cactRef` 0 are dropped when saving. |
| `duplicate_scene(i, at)` | | A copy (`origin` none), its actors counted again. Retail has no such command. |
| `move_scene(from, to)` | the scene sorter, `FSetCmvi` | Only the chids change: the scenes stay stored. |

`BackgroundInfo::from_library` / `find` (by name or chunk number) read a background's
name, camera count and default sound from the content.

**Saving a changed scene list.** The loaded `SCEN`s get the chids of their new positions
(`_MoveChids`, `ChangeChid`), and removed scenes are deleted (`DeleteChild`) before any
scene is written, as retail does at the time of the edit, so their chunk numbers are free
for the scenes written next. New and copied scenes are written in their `FAutoSave`
cycle like any dirty scene. Chunks an open scene uses from outside its own `SCEN` (a
copy's kept thumbnail, embedded template or unknown children) are held as loners until
every scene is written, then get their own flags back.

## Commands and undo

`history.rs` adds retail's undo design with more levels. `Editor` holds the document, a
`Cursor` (scene and frame, `MUNB::_iscen`/`_nfrm`) and the history. A `Command` changes the
document through an `Edit`, which snapshots what is touched first:

- a scene: its whole `SceneSlot`, once per command (`AUND`/`SUNC`-style: a stored scene
  is only a chunk reference, an open one a `SceneDoc`);
- the scene list: the position and slot of an insert or removal, or the move (`MUNS`);
- the movie-level parts: title, roll call, sources, `arid_lim`.

Undo applies the snapshots in reverse order and keeps what they replaced, which is the
redo; so undo and redo are exact, down to the saved bytes. Undo goes back to the cursor of
the edit. A failing command is rolled back and records nothing. The history keeps 100
steps and at most 64 MB of snapshots (`set_limits`). Saving doesn't change the document
(`to_bytes`), so the history survives it; `mark_saved` and `is_modified` track the saved
state. Retail keeps one level and clears it on Save.

`SceneCommand` has the M2 operations: `Add` (with the starting camera, as the splot
machine does `FAddScen` + `FChangeCam`), `Remove`, `Duplicate`, `Move`,
`SetBackground`, `Camera`, `Transition`, `Pause`, `Extend`, `Chop`, `ChopBack`, `Rename`
and `Title`. `check_camera` refuses a camera the background doesn't have (`FChangeCam`
builds the `CAM` child's tag).

## Thumbnails

`thumb.rs` (feature `render`) draws a scene's thumbnail as `SCEN::_UpdateThumbnail` does
whenever it writes a scene of a changed movie: the scene's first frame at 544 × 306 in the
screen palette (the studio palette with the background's `GLCR`), reduced to 144 × 81 by
`GNV::CopyPixels` into an offscreen whose colours are the studio palette
(`MVIE::PglclrThumbPalette`). That is a GDI `StretchBlt` in `COLORONCOLOR` mode between two
8-bit DIBs with different colour tables: it keeps the source pixel under the centre of
each thumbnail pixel and matches its colour to the nearest studio colour (an exact colour
to its first index). The `MBMP` has 250 as its transparent index (`kbTransparent`).

The frame is drawn by `mm_movie::render::FrameRenderer` (faithful) from the saved form of
the document. `redraw_thumbnails(doc, lib)` returns a copy whose dirty scenes have fresh
thumbnails; clean scenes keep theirs. Comparing with the 132 thumbnails stored in the 24
samples: the centre sampling scores best of all phases, and squared RGB distance best of
the metrics tried; 13 thumbnails are identical, `MBMP` byte for byte, and 71.5% of all
pixels are. The others differ where our frame differs from BRender's or GDI's text, or
where the stored thumbnail is older than the scene.

## `mmedit`

```
mmedit new street.3mm --title Street --bkgd "MY-Street Background" --cam 2
mmedit scene street.3mm add --bkgd "HH-Interior Background" --at 0
mmedit scene street.3mm extend 1 30          # scenes are numbered from 0
mmedit scene street.3mm cam 1 3 --frame 10
mmedit scene street.3mm pause 1 20 click     # click | sound | none
mmedit scene street.3mm transition 0 fade-black
mmedit scene street.3mm dup 0 -o copy.3mm    # also: del, move, set-bkgd, chop, chop-back, rename
mmedit title street.3mm "A Street"
mmedit run script.txt                        # new/open, scene ..., title, undo/redo [N], save, info
mmedit info street.3mm [--json]
mmedit check street.3mm                      # play to the end: pictures, warnings, digest
mmedit thumbs street.3mm thumbs/ [--redraw]  # the thumbnails as PNG
```

Backgrounds are found by their `BKGD` name in the content or by chunk number. Each save
redraws the thumbnails of the changed scenes when the content is available, checks that
the file reads back, and writes through a temporary file. A script has one command per
line, `#` comments and `"quoted words"`; errors name the line.

## Verification

`cargo test -p mm-edit` runs the tests below. The sample tests need `MM_MOVIES_DIR`,
searched recursively with duplicates skipped, and playback also needs `MM_CONTENT_DIR`. With
`MM_MOVIES_DIR` set to the whole reference tree, they cover all 24 distinct samples. CI has
the 16 CD samples.

| Test | Result on the 24 samples |
|---|---|
| Untouched save | Byte-identical for all 24, even with every scene opened. |
| Every scene dirty: decode | `semantic_diff` against the original finds nothing for any of them. The rewrite is in retail's layout with no packed chunks. Its unpacked data has exactly the original size. Reopened, it saves unchanged, and rewriting it again gives the same movie. |
| Every scene dirty: playback | All 16 926 pictures of the 24 movies are identical in `Player` (`playback_diff`). |
| Retail's numbering | A retail file's last save rewrote at least the scene whose `SCEN` was created last. Rewriting that scene twice puts it back at the lowest free numbers with the other copy present, which are the numbers retail chose. For all 21 Studio-saved samples (creator `SOC `, retail layout), the result has the same chunk ids, graph, names and index creation order as the original, with no chunk resized. |
| Robustness | proptest on random bytes and damaged synthetic movies, every single-byte change of the synthetic movie, and byte flips in samples. Open, decode, rewrite, reopen and diff never panic, and every save parses. |

Three samples are left out of the retail-numbering check:

- `3DMOVIE.3MM` and `CITYTOUR.3MM` were last written by Kauai's chunk editor (creator
  `CHED`), not by the Studio.
- 3DMMForever's `textbox-acid.3mm` has a free map and an out-of-order heap.

In the matching files, the only bytes that differ are the garbage the encoders write as
zero (`TAG.pcrf` in `ACTF`, `MACTR`, `AEVCOST`, `AEVSND` and `SSE` tags, and the `AEVADD`
padding). That puts them in the `ACTR`, `GGAE`, `GGFR` and roll-call `GST` chunks.

M2 adds these tests:

| Test | Checks |
|---|---|
| `tests/ops.rs` (no files) | Each operation against the retail logic it ports (camera, pause, extend, chop with text boxes, roll call). Every command undone and redone gives the same saved bytes and cursor; a failing command changes nothing; new movies and scenes have retail's chunk graph. A property test runs random command sequences with undos and redos on the synthetic movie: the invariants hold after every step, every save decodes without warnings and reopens to the same bytes, and undoing everything gives back the file as loaded. |
| `tests/scene_samples.rs` | On all 24 samples: a sequence of scene edits (transition, camera, pause, extend, copy, move, rename, title, delete), each undone and redone by bytes; the result decodes, reopens and saves unchanged, plays with no new warnings, and plays identically after every scene is rewritten again; undoing everything gives back the original file. For the 136 sample scenes with a background in the content, a new scene from the same background has the same name (132; the others were renamed), the same `SCEN` children, and the same default sound event where the scene still has it. |
| `tests/thumbnails.rs` | The thumbnail comparison above, and thumbnails drawn on save. |
| `apps/edit/tests/cli.rs` | A script making a three-scene movie: the file decodes, plays without warnings, is the same when made again, and equals (`semantic_diff`) the movie made by the same edits as one-shot commands. Bad edits leave the file alone. |

A synthetic movie built with the encoders (`tests/common`) checks the details without
sample files: the cno of each new chunk, the creation-order tail of the index, kept unknown
children, `GGAE` data order and stored rich text, MTRL garbage collection, roll-call
cleaning, the sound purge, title-only saves, and that rewriting the last scene twice is a
fixed point.

## Limits

- Retail's real numbering depends on the order in which the user visited the scenes.
  Retail also rewrites the scene open at Save even when it is unchanged. The model here is
  one cycle per dirty scene, in index order.
- `ACTF.nfrmLast` comes from the decoded actor. Retail recomputes it when the lifetime is
  dirty (`_FComputeLifetime`, which also rewrites every event's `nfrm`). That arrives with
  the actor edits in M3. An old 40-byte `ACTF` would be written with `knfrmInvalid`. None of
  the samples has one.
- Thumbnails are redrawn only by `thumb::redraw_thumbnails` (with the content); without
  it a dirty scene keeps its stored thumbnail, and a new scene has none.
- Retail writes a new scene at once (`FInsScenCore` calls `SCEN::FWrite`) and again when
  the user leaves it, so its chunk numbers depend on the session; here it is written once,
  in its save cycle.
- `MVIE::FAddScen` reuses the current scene instead of adding one when it is empty
  (`FIsEmpty`); `add_scene` always adds.
- Chopping a scene with actors across the cut, actors' `nfrm`s and roll-call names wait for
  the actor port (M3).
- The source list is the file's own. Retail writes the session's merged list
  (`TAGM::PgstSource`).
- Only little-endian (Windows) output, as everywhere in the editor.
