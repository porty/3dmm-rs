# Movie editor design (phase 3)

Status: design. M0 (encoders and fixed point), M1 (`mm-edit`: `MovieDoc`, retail-order
saving, semantic diff), M2 (commands and undo, scene operations, thumbnails, `mmedit`),
M3 (actor editing), M4 (paths), M5 (sounds), M6 (text boxes), M7a–M7c (the editor app with
its actor, path, text and sound tools) and M8 (the editor in the browser) are done (§11; see
[edit.md](edit.md)); the rest is not implemented yet. Phase 4a (actors and props imported
from glTF into content packs, placed and played like the shipped ones, the movie naming
the pack) is done ([import.md](import.md)).

Phase 3 is a minimal movie editor whose saved `.3mm` files open, play and keep editing in the
retail 3D Movie Maker 1.0. The **hard rule**, the same one the 3DMMForever fork keeps
(`3dmm-research/plan.md`, "Hard constraints"), is that retail is the reference. We write only
the structures, sizes, event types and version numbers retail writes. New event types
(`sevt`, `aet`) are not allowed, and neither is struct growth (the loaders check exact sizes)
or any version bump: `MFP.dver` stays at 2/2, and `MVIE::FVerifyVersion` rejects anything
retail can't read. Anything retail can't load belongs in a later, separate format.

Source references are to `Microsoft-3D-Movie-Maker/` (`SRC/ENGINE`, `SRC/STUDIO`, `INC`,
`kauai/SRC`). The movie view (`MVU`) is in `SRC/ENGINE/MOVIE.CPP`, not in a file of its own.
Most actor editing is in `ACTOR.CPP`; `ACTREDIT.CPP` has the undo and clipboard code. The
format is documented in [formats/movie.md](formats/movie.md) and playback in
[playback.md](playback.md).

## 1. Scope

### MVP

| Area | In scope |
|---|---|
| Movie | New movie; open any `.3mm`; Save / Save As; title (the `MVIE` chunk name). |
| Scenes | Add a scene from a background (`MVIE::FAddScen`), delete (`FRemScen`), reorder (`_MoveChids`, the scene sorter `SCRT`); camera view at a frame (`SCEN::FChangeCamCore`); transition (`FSetTransition`); pause (`FPauseCore`); extend the scene by stepping past its last frame (`SCEN::FGotoFrm`); chop forward and back (`FChopCore`, `FChopBackCore`). |
| Actors and props | Add from the library at the background's placement point (`MVIE::FInsActr`, `ACTR::FAddOnStageCore`, `_GetNewOrigin`); move the whole subroute (`ACTR::FMoveRoute`, `fmafEntireSubrte`); record a walk path from clicked points with the template's step size (`FBeginRecord`/`FRecordMove`/`FEndRecord`); choose an action (`FSetActionCore`); costume (`FSetCostumeCore`); rotate (`FRotate`); size (`FScale`); squash and stretch (`FPull`); normalize (`FNormalizeCore`); freeze (`_FFreeze`/`_FUnfreeze`); leave the stage / delete forward (`FRemFromStageCore`, `DeleteFwdCore`); delete the actor; rename it in the roll call (`MVIE::FNameActr`). |
| Text boxes | Add a story or credits box (`MVIE::FInsTbox`); move and resize (`TBOX::SetRc`); edit the text; font, size, style, colours (`TBOX::FSetOnnText`, `FSetDypFontText`, `FSetStyleText`, `FSetAcrText`, `FSetAcrBack`); lifetime (`SetStartFrame`, `FHide`); story/credits type (`FSetType`, which decides scrolling). |
| Sounds | Scene sounds from the library (`SCEN::FAddSndCore`: replace or queue, loop, volume); actor sounds (`MVIE::FAddActrSnd`, motion-matched `celn`); the background's default sound on a new scene (`FSetBkgdCore`); user WAV import (`MVIE::FCopySndFileToMvie`, `MSND::FCopyWave`). |
| Timeline | Frame scrubbing in the current scene; the events in each frame per actor and per scene; play from the current frame with sound. |
| Undo | Multi-level undo and redo. Retail has one level (`SetCundbMax(1)`, `MOVIE.CPP:195`). |

### Out of scope for phase 3, with a planned place later

- 3-D text actors (`MVIE::FInsTdt`, `TDT::FWrite`, the `ESLT` easel). The decoder already
  handles them and the save path must preserve them. Authoring them is milestone M10
  (done: [edit.md](edit.md#actor-operations)).
- Sooner/later (`FSoonerLater`). (Tweak, `FTweakRoute`, came with M4; the clipboard
  (`ACLP`, `TCLP`), motion fill, re-recording with rejoin, the place tool's `fmafOrient`
  and chopping back across actors came with M10: [edit.md](edit.md#cut-copy-and-paste).)
- Microphone recording (`ESLR`). (MIDI import, `MSND::FCopyMidi`, and importing scenes
  from another movie, `MVIE::FAddToCmvi` + `FSetCmvi` as a scene paste, came with M10.)
- Custom actors, props, backgrounds or textures stored in the movie. Retail can't load an
  embedded background (3dmm-research `docs/file-formats/3mm-movie.md`, "Embedded content").
  Embedded templates other than 3-D text were never written by retail and are unvalidated. They
  need a separate format, like 3DMMForever's `.vmm`.
- Kidspace and help (McZee, the splot machine, the tours), prerendering, and the Mac byte order
  for writing (we read it, we write little endian).

## 2. How retail edits and saves

### The working document

`MVIE::PmvieNew` opens the user's file as a CFL. On the first change, `_FUseTempFile` copies it
to a temporary chunky file, and from then on that file is the working document
(`_pcrfAutoSave`). Only **one scene is in memory at a time**, as live objects (`SCEN`, `ACTR`,
`TBOX`). Every other scene exists only as chunks in the working file. `MVIE::FSwitchScen`
autosaves the open scene (`_FCloseCurrentScene` → `FAutoSave`) and then loads the next one with
`SCEN::PscenRead`.

`MVIE::FAutoSave` (MOVIE.CPP:2506) does the following, in this order:

1. Creates the `MVIE` chunk (an `MFP`: `bo`, `osk`, `dver 2/2`) if there is none.
2. `SCEN::FWrite` writes the open scene into a **new** `SCEN` chunk with a new subtree, and the
   movie adopts it at chid `_iscen`. The old chunk is still in place during this step.
3. If cleaning (Save, not autosave), drops roll-call entries with `cactRef == 0`.
4. Writes a new roll-call `GST` (chid 0) and a new source-list `GST` (chid 1, `kchidGstSource`)
   from `vptagm->PgstSource()`, the session's source list, which was merged from every movie
   opened (`TAGM::FMergeGstSource`).
5. Sets the `MVIE` name to the title.
6. Deletes the old `SCEN` and both old `GST`s (`DeleteChild`, which removes orphaned subtrees).
7. On Save to a file: `_FDoGarbageCollection`. That removes `MTRL` and `TMPL` chunks no sid-0
   tag references (`_FDoMtrlTmplGC`) and, when the document closes, unused user sounds
   (`_DoSndGarbageCollection`). Then `CFL::FSave(kctgSoc, pfni)`.

`CFL::FSave` to another file (always the case, since the working file is a temporary) copies
every chunk **in index order** into a fresh file: the heap is contiguous, there is no free map,
and the header is `CHN2` version 5/4 with the creator `SOC `. All 23 retail-written sample
movies have exactly this layout: heap in index order, empty free map (21 were last written by
the Studio; `3DMOVIE.3MM` and `CITYTOUR.3MM` have the creator `CHED`, Kauai's chunk editor).
The one file written by 3DMMForever (`3dmm-research/tests/fixtures/textbox-acid.3mm`) has a
free map and an out-of-order heap. Retail reads both.

The index itself is the CFL's live GG, written as it is (`GG::FWrite`), so its data area is
in **creation order**, across sessions (`GG::FInsert` appends): the tail of every retail
file's index is the chunks its last save created, in `SCEN::FWrite`/`FAutoSave` order. The
padding of the index entries' variable parts is not cleared either (18 of the 24 samples
have garbage there).

### What `SCEN::FWrite` writes (SCENE.CPP:4260)

Its order fixes which chunk numbers new chunks get:

1. `FAdd(SCEN)`. Chunk numbers come from `CFL::_GetUniqueCno` (CHUNK.CPP:2377): the lowest
   unused number for that tag. While the old scene still exists, the new one gets a different
   number. That is why the sample movies have gaps in their numbering.
2. Frame events (`GGFR`): copied as they are. For user sounds (`sid == ksidUseCrf`), the scene
   adopts the `MSND` at the chid the event names.
3. Start events (`GGST`), in their stored order:
   - `sevtAddActr`: `FAddChild(ACTR, chidActr++)`, then `ACTR::FWrite`. If the template has
     sid 0, that writes the template (3-D text, kept at the same chunk number with `CFL::Move`)
     and adopts it, then `PATH` (chid 0), `GGAE` (chid 0), and adopts the actor's user sounds
     into the scene.
   - `sevtSetBkgd`: the `TAG` (`TAGM::FSaveTag` does nothing for a library tag).
   - `sevtAddTbox`: `FAddChild(TBOX, chidTbox++)`, then `TBOX::FWrite`, which writes `RTXT`
     through `TXRD::FSaveToChunk`: `RTXT` (`RDOP` + font name), `TEXT`, `GLMP`, and `AGPA` only
     if the text has font arguments.
   - `sevtChngCamera`: a `long`.
4. `GGFR` (chid 0) and `GGST` (chid 1), each cleared of the loner flag.
5. The thumbnail `THUM` (chid 0), if the scene has one. `_UpdateThumbnail` redraws the scene's
   first frame at 544×306 when the movie is dirty, reduces it to 144×81 with
   `GNV::CopyPixels`, and stores it as an `MBMP` with transparent index 250. If a scene was
   never redrawn, it keeps the thumbnail read from the file.
6. The `SCENH` (16 bytes) and the scene name. A new scene is named after its background
   (`BKGD::GetName`, in `FSetBkgdCore`).

Consequences we depend on:

- Actor and text-box chids are **renumbered** 0, 1, 2… in start-event order every time a scene
  is written. Every chunk of a rewritten scene gets a new number.
- Start-event order: `SCEN::FAddActrCore` inserts each new actor at index 0 (SCENE.CPP:2616),
  `FSetBkgdCore` inserts the background at 0 when the scene is created, and text boxes are
  appended (2943). So the samples have the actors newest first, then the background, then the
  text boxes. Retail never writes a start-event camera: cameras are frame events.
- `SEV.nfrm` of start events is uninitialised memory. `TAG.pcrf` is a run-time pointer.
  Neither means anything on disk.
- Scenes retail never opened in a session keep their chunks unchanged.
- Retail never compresses anything. The packed `THUM`s in four samples come from elsewhere,
  and copying keeps them packed.

### Editing actors

Every actor edit is a method on the live `ACTR` and depends on its **playback state** at the
current frame: `_rtelCur`, `_iaevCur`, `_iaevFrmMin`, `_iaevAddCur`, `_iaevActnCur`, `_xfrm`,
`_anidCur`/`_celnCur`, `_dwrStep`, `_fFrozen`, `_fOnStage`. The core is `ACTR::_FAddDoAev`
(ACTOR.CPP:1208). It inserts the event at the current route location, merges it with the
events of the same frame (`_MergeAev`), runs it, and extends `_nfrmFirst`/`_nfrmLast`. The
merging rules depend on the event type: moves add up, a costume replaces the costume of the
same body-part set, a forward rotation removes the held rotations of the same frame, a
non-queued sound replaces sounds of the same channel, and `Add` is never merged. Fill-forward
helpers (`_PrepActnFill`, `_PrepCostFill`, `_PrepXfrmFill`) rewrite later events, so that an
action or costume change lasts until the next explicit change.

| Operation | Original | Events produced (summary) |
|---|---|---|
| Add actor at a frame | `FAddOnStageCore` | Route node `{0,0,0,0}`, then `Add`(offset = place point − `dxyzFullRte`; `ya = BKGD::BraRotYCamera()`), costume/transform events copied from the previous or next subroute (`_FAddAevFromPrev`/`_FAddAevFromLater`), `Step 0`, `Freeze 1`. |
| Set action | `FSetActionCore` | `Actn{anid, celn}`, removes the old motion-matched sounds and adds the template's defaults (`_FRemoveAevMm`, `_FAddAevDefMm`), `Freeze 0/1`, `Step kdwrNil` when the action isn't static and the subroute isn't finished. |
| Record path | `FBeginRecord`, `FRecordMove` ×n, `FEndRecord` | A node every time the input point is at least the recording step away: the cel's `dwr` × size (`_FGetDwrRecord`). The scene advances one frame per node (`FGotoFrm(+1)`). The input is smoothed (`(raw + 2·d)/3`). `fmafGround` clamps at y = 0. Ends with `Freeze 1` + `Step 0` (replace), or rejoins the old path. |
| Move whole actor | `FMoveRoute` with `fmafEntireSubrte`/`fmafEntireScene` | Changes the `Add` offset (or `dxyzFullRte`), with no new events. |
| Rotate | `FRotate` | `RotF` (from here on, path orientation backed out of `_xfrm.bmat34Cur`) or `RotH` (until the actor next moves; while it walks, this frame). |
| Size / squash | `FScale` (clamped 0.25–10, at most a factor of 10 per call), `FPull` | `Size` (also scales the step, so tweaks are dropped and the lifetime is recomputed) / `Pull`. |
| Costume | `FSetCostumeCore` | `Cost{ibset, cmid, fCmtl, tag}`, filled forward. |
| Freeze | `_FFreeze`/`_FUnfreeze` | `Freeze`. |
| Leave stage | `FRemFromStageCore` | `Rem`; the rest of the subroute is truncated (`_DeleteFwdCore`). |

`ACTR::FWrite` stores `nfrmLast` from `FGetLifetime`, which runs `_FComputeLifetime` when
`_fLifeDirty`. That also **rewrites every event's `nfrm`** (ACTOR.CPP:4120). Only the `Add`
events' `nfrm` matters for playback, but the saved values are the simulated ones.

The mouse goes through `MVU::MouseToWorld`, which works on **relative** motion: screen axes
(`_rgrAxis`: x → x and y → z by default, and up/down mode through `STUDIO.CPP` `SetAxis`),
0.02 world units per pixel (0.2 while recording), then the background's mouse matrix
(`BKGD::GetMouseMatrix`: camera yaw and translation). Placement points come from the `CAM`
(`BKGD::GetActorPlacePoint` hands them out in turn; `ReuseActorPlacePoint`).

### Undo in retail

`DOCB` keeps a list of `UNDB`s with `FUndo`/`FDo`. `MVIE::FAddUndo` stamps each one with the
scene and frame (`MUNB`), and undoing goes back there first. Most undo records are **snapshots
that get swapped back in**: `AUND` keeps a copy of the whole actor (`ACTR::FDup` before the
edit; `AUND::FUndo` swaps it back with `SCEN::FAddActrCore`), `SUNC` saves the whole scene to a
chunk, `MUNS` records inserting or removing a scene. The smaller ones (`SUNT` transition, `SUNS`
sound, `SUNP` pause, `SUNK` chop, `SUNX` text box, `SUNA` actor add/remove) store the old value.
`MVIE::FSaveToFni` clears the undo list.

### Lessons from 3DMMForever and Marcus (`3dmm-research`)

- They **ported** the engine's editing primitives into a shared C library
  (`libraries/engine/src/actor_record.c`, `actor_route_edit.c`, `actor_stage_edit.c`, …) and
  required native saves to be byte-identical to the Studio's before and after each refactor.
  They did not reimplement them. Marcus got working actor editing from those ports, not from a
  separate model.
- Every save feature was checked by reopening the file in **retail** and comparing the scene
  state and pixels at chosen frames (`docs/tools/marcus.md`, "C89 engine … Retail reopened all
  five saves"). They accept container differences such as chunk numbers and heap layout, not
  semantic ones.
- Comparing by chunk number is misleading: "a save that allocates new chunk IDs can produce a
  different dump even when the movie plays identically" (`docs/tools/3mm.md`). Comparisons must
  follow the graph by `(ctg, chid)` paths.
- Caption text is normalised to CRLF and stored as ANSI only when the code page round-trips it.
  Referenced fonts are not embedded. Templates may have costume chids with gaps.
- Their movie format is a separate `.vmm` for anything retail can't load; `.3mm` stays plain.

## 3. Architecture

```
mm-chunky (ChunkyDoc) ── mm-movie (decode + NEW encode, Player, NEW actor_edit)
                               │
                          mm-edit (NEW): MovieDoc, commands/undo, save, validation
                               │
                    apps/editor (movie-editor: Rune via mm-gui), apps/edit (mmedit: CLI, scripted)
```

- **`mm-movie` gains encoders** (`file::encode`) for every structure it decodes: `MFP`, `SCENH`,
  `SEV` + variable parts, `ACTF`, `RPT`, `AEV` + all 13 variable parts, `TBOXH`, `RDOP`, `TEXT`,
  `GLMP`, `AGPA`, `MSNDF`, `MACTR` and the source-list GST. The decoder and the encoder live
  together, are tested against each other, and are shared with the fuzz targets.
- **`mm-movie` gains `actor_edit`** (feature `edit`), a line-by-line port of the ACTR editing
  primitives on top of the existing `play::actor::ActorPlay` state machine. Editing needs that
  machine's private state, the same fields as in retail, so it belongs in the same crate as
  `ActorPlay`. This avoids making the state public, and it means edit and playback can't drift
  apart.
- **`mm-edit`** (new, wasm-clean, no GUI): the document, the commands, saving and the round-trip
  tooling.
- The editor app depends on `mm-edit`, `mm-render`, `mm-audio` and `mm-gui`.

## 4. Data model: `MovieDoc`

`MovieDoc` mirrors retail's split between a working chunky file and the scene open in memory,
except that **every scene can be decoded on demand**.

```rust
pub struct MovieDoc {
    chunks: ChunkyDoc,               // the working graph: everything not decoded lives here
    mvie: ChunkId,                   // first MVIE (MVIE::PmvieNew)
    title: String,                   // MVIE name
    roll_call: Vec<RollCallEntry>,   // GST chid 0 (MACTR), in file order
    sources: Vec<(i32, String)>,     // GST chid 1, merged names "Long/Short"
    arid_lim: i32,                   // max arid + 1 (FReadRollCall)
    scenes: Vec<SceneSlot>,          // index = SCEN chid
    sounds: Vec<UserSound>,          // MSND children of MVIE (chid, cno, MSNDF, name)
}
pub enum SceneSlot {
    Stored(ChunkId),                 // untouched: chunks stay as they are
    Open(Box<SceneDoc>),             // decoded, maybe dirty
}
pub struct SceneDoc {
    origin: Option<ChunkId>,         // the SCEN it was decoded from
    header: SceneHeader,             // first/last frame, transition, name
    start: Vec<StartEvent>,          // ordered as on file (actors, bkgd, tboxes)
    frame: Vec<FrameEvent>,          // sorted by nfrm, stable
    actors: Vec<ActorDoc>,           // ACTF + route + events (+ embedded TMPL ref)
    tboxes: Vec<TboxDoc>,            // TBOXH + RichText
    thumbnail: Thumb,                // Kept(ChunkId) | Fresh(Mbmp) | None
    extra_kids: Vec<(ChildId, ChunkId)>, // children of SCEN we don't decode
    dirty: bool,
}
```

Events use the existing `mm_movie::file` types (`ActorEventKind`, `SceneEventKind`, `Rtel`,
`Xyz`, `FixedMatrix`), which map 1:1 to `AEV`/`SEV`. Start events reference actors and text
boxes by index into `actors`/`tboxes`, as `PACTR`/`PTBOX` do in memory. Chids are assigned when
the scene is written.

**Invariants** (checked by `MovieDoc::validate`, debug-asserted after each command):

- Scenes are SCEN chids `0..n` with no gaps (`MVIE::_cscen`). Each scene has exactly one
  `SetBkgd`, and every `AddActr`/`AddTbox` references one actor or text box, exactly once.
- Frame events are sorted by `nfrm` within `[first, last]`, and contain only `PlaySnd`,
  `ChngCamera` and `Pause`. At most one camera change per frame. A camera change equal to the
  view already in effect is not stored (`FChangeCamCore`).
- Actor: events sorted by `Rtel`; the first event is `Add`; every subroute begins with
  `Add, …` and ends at a node with `dwr == 0`, `Step 0`, `Freeze 1`; no `dwr` inside a subroute
  is ≤ 0 (`rEps` rule in `_FInsertGgRpt`); `arid` is in the roll call.
- Roll call: `cactRef` equals the number of scenes that contain the `arid`; arids are unique.
- Every sid-0 sound tag names an `MSND` that is a child of the scene at the event's chid and of
  `MVIE`. Every sid used by a tag is in `sources` (see §7).
- Text: `TEXT` is encodable as Windows-1252 (retail is an ANSI build), paragraphs end in CR LF,
  and `GLMP` entries are sorted by `spcp`.

**Lossless round trip.** Opening decodes only what is needed for display (roll call, sources,
scene headers and thumbnails) and leaves every scene `Stored`. A scene is decoded into `Open`
when it is first shown, and is written back only if a command made it dirty, at the same
granularity as `SCEN::FWrite`. Chunks we don't understand (unknown tags, extra children of
`MVIE`, `SCEN`, `ACTR` or `TBOX` at unused chids, the 3DMMForever-style additions) stay in the
`ChunkyDoc`. When a scene is rewritten, its `extra_kids` are adopted by the new `SCEN` at the
same chids. Retail would drop them, which is harmless, but keeping them is what we promise.

## 5. Commands and undo

```rust
trait Command {
    fn label(&self) -> &str;
    fn apply(&mut self, doc: &mut MovieDoc, cur: &mut Cursor) -> Result<Effect>;
}
struct Cursor { scene: usize, frame: i32, selection: Selection }
enum Effect { Actor(usize, usize), Scene(usize), SceneList, Movie }  // what to re-simulate
```

The undo design follows retail's: **mementos of the affected unit**, swapped in and out.

| Unit | Retail precedent | Memento |
|---|---|---|
| One actor (all actor ops) | `AUND` | `ActorDoc` before (or `None` for an add) + roll-call entry |
| One text box | `SUNX` / `TUND` | `TboxDoc` |
| Scene events / header (camera, sound, pause, transition, chop, background) | `SUNC`, `SUNS`, `SUNP`, `SUNT`, `SUNK` | `SceneDoc` without actors and text boxes, or the whole `SceneDoc` for a chop |
| Scene list (insert, delete, move) | `MUNS` | removed `SceneSlot` + index, or the permutation |
| Imported sound | (none; retail garbage-collects on close) | the `UserSound`; the chunk is kept until save-time GC |

Each entry records the `Cursor` (`MUNB::_iscen`/`_nfrm`), so undo jumps back to where the edit
happened. The history is bounded (default 100 entries, or 64 MB of mementos) and survives Save
(saving serialises the document without changing it). That differs from retail, which clears
it, but it is harmless. As built (M2), a command takes its snapshots through an `Edit` handle
and undo swaps them back, so `apply` returns only the `Effect`; see [edit.md](edit.md). Live
gestures (dragging, recording) change a scratch copy and commit **one** command when the mouse
is released, as `AUND` does for the recording tools.

Actor commands run `actor_edit` as retail does. `ActorEdit::at(&actor, frame, &template)` runs
the actor to the frame (`ACTR::FGotoFrame`), the port of the `ACTR` method changes events and
route, and `into_doc()` returns the new `ActorDoc` with a recomputed lifetime and event `nfrm`s
(`_FComputeLifetime`).

## 6. Live preview and incremental re-simulation

Two levels, both using the playback code:

1. **The stage while editing (paused).** `mm-edit` keeps a `SceneSim` for the open scene: the
   background, the camera, each actor's `ActorPlay` and the visible text boxes at
   `cursor.frame`, built with the same `goto_frame` that `Player` uses (the port of
   `SCEN::FGotoFrm`). An `Effect::Actor` rebuilds only that actor's `ActorPlay` and runs it from
   the scene's start to the frame. That is O(frames) for one actor, with no rendering. Other
   actors don't move: retail actors don't interact. Scrubbing forward advances everything by one
   frame. Scrubbing backward re-runs from the start, as `ACTR::_FQuickBackupToFrm` does when it
   can't step back. While a gesture is in progress the stage shows the scratch `ActorEdit`
   directly, without a commit.
2. **Play from frame.** Build an `Arc<Movie>` and use `Player::seek(scene, frame)`, then the
   existing `movie-player` loop (audio through `mm-audio`). The `Movie` is built from **the
   serialised document** (`MovieDoc::to_bytes` → `ChunkyFile` → `Movie::load`), so what plays is
   exactly what would be saved. To keep that cheap, `mm-movie` gets
   `Movie::load_with(lib, file, &mut AssetCache)`, which reuses resolved bodies, backgrounds,
   materials and decoded sounds by tag across rebuilds (additive API; coordinate with the
   concurrent `mm-movie` playback work). The timeline (`play::timeline`) is rebuilt in the
   background after each commit.

Event markers on the timeline come from the lifetime pass: after `_FComputeLifetime`, every
`AEV.nfrm` is the frame the event fires in. Scene events carry their own `nfrm`.

## 7. Serialisation rules (byte compatible with retail)

**Container.** Header `CHN2`, version 5/4, creator `SOC `, little endian, `osk 0x0303`, index
`CRPSM`, the heap in index order, an empty free map (`CFL::FSave`). New chunks are never packed.
Chunks kept unchanged keep their stored bytes and packed flag. Only `MVIE` is a loner
(`FAdoptChild` clears the loner flag). Chunk names are STNs in `koskSbWin`.

**Save modes.**

- *No changes*: the file exactly as loaded. (`ChunkyDoc::to_bytes` would also give the
  retail samples' layout, but not the garbage in the index padding.) This is a test (§8).
- *Changes* (the default): rewrite in the **retail order** of §2. For each dirty scene, allocate
  the new `SCEN` and its subtree in `SCEN::FWrite` order while the old one still exists, adopt
  it, write the new roll call and source list, delete the old chunks, collect garbage, then
  write the canonical layout. Chunk numbers then match what retail would allocate in the same
  situation, and our output can be compared with a 3DMMForever save of the same edit.

**Structures** (sizes checked by `MovieFile::parse` must be written exactly):

| Structure | Rule |
|---|---|
| `MFP` | `bo 1, osk 0x0303, dver 2, 2`. |
| `SCENH` | 16 bytes; a new scene is frames 1..1 (`SCEN::PscenNew`, SCENE.CPP:440); the default transition is `transDissolve`. |
| `GGST` | GG with an 8-byte `SEV` fixed part; `nfrm = 0` (retail: garbage); variable parts: `CHID` / `TAG` / `long`. Order: actors (newest first), background, text boxes. |
| `GGFR` | Sorted by `nfrm`; `SSE` + `TAGC[]`; `SEVP {wit, dts}`; `long icam`. |
| GG layout | Entries in index order, each 4-byte aligned with zero padding (`GG::FInsert`). Retail's live `GGAE` keeps the data-area order of its edit history, so a fresh layout is semantically equal and byte-different. Readers don't care. |
| `TAG` on file | 16 bytes; `pcrf = 0`. |
| `ACTF` | Always 44 bytes (`nfrmLast` from `_FComputeLifetime`); `arid` from `arid_lim++` for new actors (`FAddToRollCall`). |
| `PATH` | GL of 16-byte `RPT`; `dwr` exactly as the ported fixed-point code produces it. |
| `GGAE` | GG of 20-byte `AEV`, with `nfrm` recomputed; `AEVADD` 20 bytes with 2 zero pad bytes; `AEVSND` 44 bytes (`chid` for user sounds, `celn = -1` unless motion-matched). |
| `TBOX` | 36-byte `TBOXH`, `chid 0`, `nfrmMax = klwMax` for "to the end". |
| `RTXT` | `RDOP` + STN font name; `TEXT` = `osk` + characters without a NUL; `GLMP` GL of `MPE`; `AGPA` only if a font is not the default. |
| Roll call | GST, `cbEntry` = 4 + 28 (`MACTR`); name = template name, numbered as Studio does for duplicates; `grfbrws` prop/3-D text flags (`FAddToRollCall`); unreferenced entries are dropped on save. |
| Sources | Keep the file's list in order. Add `"<long>/<short>"` with the sid for each product referenced and not yet listed. A new movie starts with `"3D Movie Maker/3DMovie"` sid 2, as the CD's movies do. Bound by `mm_content::SourceOverlay` on reload. |
| `MSND` | 16-byte `MSNDF`; the name is the file name; the child `WAVE` (chid 0) holds the RIFF data. A child of `MVIE` at the first free `MSND` chid (`_ChidMvieNewSnd`) and of each scene that uses it, at the chid its events name. Retail lets the caller pick that chid (`MVIE::FChidFromUserSndCno`); our choice is the lowest `MSND` chid not yet used in the scene. |
| `THUM` | A dirty scene gets a fresh 144×81 `MBMP` of its first frame (`mm-render` faithful 8-bit, studio palette with the background's GLCR, nearest reduction like `CopyPixels`, transparent 250). A clean scene keeps its chunk. |

**WAV import** (`MSND::FCopyWave`). Retail converts to 11 025 Hz, 8-bit mono through ACM,
compresses to MS ADPCM, and keeps whichever is smaller. The MVP converted to 11 025 Hz 8-bit
mono PCM; since M10 the import compresses to MS ADPCM in retail's format (`acmFormatSuggest`:
256-byte blocks of 500 samples at 11 kHz, the 7 standard coefficients; `mm_audio::adpcm`),
with 8-bit PCM as an option. Imported sounds use `sty` 2 (effects) or 3 (speech), chosen by
the user; MIDI files (`MSND::FCopyMidi`) are music.

**Garbage collection on save**: remove `MSND` with no events referencing them, the sid-0 `TMPL`
and `MTRL` no tag uses (`_FDoMtrlTmplGC`), and roll-call entries with `cactRef == 0`.

## 8. Validation and round-trip tests

Automated (`cargo test -p mm-edit`, with sample tests gated on `MM_MOVIES_DIR`/`MM_CONTENT_DIR`,
like `mm-movie/tests/movies.rs`):

1. **Codec symmetry**: for every structure in all 24 sample movies, decode → encode equals the
   stored bytes, except the listed meaningless fields (`TAG.pcrf`, start-event `SEV.nfrm`,
   `AEVADD` padding, GG padding and data order). Decode(encode(x)) == x always. Fuzz target:
   decode → encode → decode is stable.
2. **Untouched save**: open → save gives byte-identical files for all retail samples, and a
   chunk graph equal to the original for the 3DMMForever fixture.
3. **Forced rewrite**: mark every scene dirty → save → reopen. Compare semantically: walk from
   `MVIE` by `(ctg, chid)` paths and compare decoded structures, and play both through `Player`
   to compare every `FrameState` (times, poses, text boxes, sound cues). Only chunk numbers,
   chids and `nfrm` garbage may differ. A `semantic_diff` helper in `mm-edit` reports the
   differences, and `mmmovie diff a b` exposes it.
4. **Operation goldens**: scripted op sequences (an `mmedit` script: `add-scene bkgd=… cam=2`,
   `add-actor tmpl=… frame=1`, `record 0,0 4,0 4,6`, `action 3`, `size 1.5`, …) on a synthetic
   movie built from the content, with golden event lists and routes (JSON) checked in. Goldens
   are first created and checked against the original engine (below), then frozen.
5. **Invariants** after every command in a randomized command sequence (property test), and
   undo → redo returns a document that is equal at the byte level.
6. **Reopen in our Player**: every op test saves, reopens with `Movie::load` and plays to the
   end with no warnings.

Against the original engine:

- **3DMMForever / McZee's Cut CI** (sibling `3DMM-McZees-Cut`): its Windows CI plays movies in
  the real engine headless and records per-frame actor captures (`MM_CI_DIR`, see
  [playback.md](playback.md#verification)). Add our edited fixtures to its `test-movies` and
  compare its captures of *our* saves with our `Player`. Its renders also show its scene
  thumbnails. This is automated and runs the original engine code, but it is not the retail
  binary.
- **Retail 1.0 under Wine** (the user's own disc image; nothing from it is in the
  repository). `scripts/retail/retail.py` installs it in a private 64-bit Wine prefix,
  opens each movie in the Studio, plays it to the end, compares stepped frames with our
  renderer and has retail save it; see [retail-testing.md](retail-testing.md) for the
  harness and the results of milestone M9.

## 9. UI plan (Rune, `apps/editor`)

```
┌ toolbar: New Open Save SaveAs │ Undo Redo │ ▶ Play-from-frame ■ │ tool modes ────────┐
├ scenes ┬──────────── stage 544×306 (integer-scaled) ────────────┬ inspector ─────────┤
│ thumbs │  background + actors (mm-render), overlay: selection,   │ contextual: scene /│
│ drag to│  path polyline, place ghost, text box frames             │ actor / text box / │
│ reorder│                                                          │ sound panels       │
├────────┴─────────── timeline: frame ruler + playhead ───────────┴────────────────────┤
│ scene lane (camera, sounds, pauses) · one lane per actor (lifetime bar, event marks) │
│ · one lane per text box                                                              │
└──────────────────────────────────────────────────────────────────────────────────────┘
```

- **Browsers** (retail `BRWD` family in `SRC/STUDIO/BROWSER.CPP`): backgrounds (`BRWB`, from
  `bkgds.3th` `BKTH`) and camera views (`BRWC`, `CATH`); actors and props (`BRWP`, `TMTH`,
  `PRTH`); actions (`BRWA`, the template's named actions, previewed in a small `mm-render`
  view); costumes (`mtrl.3th` `MTTH` plus the template's custom materials); sounds (`BRWM`/`BRWN`,
  `SFTH`/`SMTH`/`SVTH`); roll call (`BRWR`, to bring an actor back on stage). Thumbnails come
  from `mm_content::Library::thumbnails()` (`GOKD` → `MBMP`) in a `virtual_rows` grid, decoded
  lazily and cached.
- **Tools** (retail `MVU::SetTool`): Select/Compose (drag moves the whole subroute; Shift moves
  the whole scene path, `fmafEntireScene`), Record (click route points, Enter or double-click
  ends; a toggle for "replace remaining path"), Rotate (drag around an axis; Ctrl for a held
  rotation), Size, Squash, Costume (click a body part, `ACTR::FPtIn` → `ibset`), Sound
  (click an actor or the background), Text (drag a rectangle).
- **3-D placement.** We use absolute picking rather than retail's relative mouse mapping.
  - Cast a ray from the pixel through `mm_render::Camera` (a new `Camera::ray(px, py)`: the
    inverse of `world_to_view` and the projection) and intersect it with the plane
    y = actor height (0 for the floor, as `_GetNewOrigin` places; 1.0 for 3-D text).
  - With "surface" snapping on, read the background's `ZBMP` at the pixel,
    `Camera::distance_of_zbuffer`, to get the world point. That lets props sit on furniture
    and shows occlusion while dragging.
  - Alt-drag moves along y (retail's up/down axis). "Respect ground" clamps y ≥ 0
    (`fmafGround`).
  - New actors start at the camera's next placement point (`GetActorPlacePoint` cycle), as in
    retail, so a click with no drag gives the retail result.
  - For a recorded path, the clicked points become a polyline. A synthetic driver feeds the
    ported `FRecordMove` one input per frame, with time thresholds satisfied and the target
    always at least a step ahead. The nodes are then spaced exactly by the cel step, smoothed as
    retail's are, and the lifetime grows by one frame per node.
- **Picking actors**: `mm-render` gains an optional per-pixel actor-index buffer written during
  rasterisation, the equivalent of the BRender pick `PactrFromPt` uses.
- **Timeline**: click or drag to scrub (`SceneSim` goto); Ctrl+→ past the end adds a frame
  (retail's Ctrl-click, `STDIOSCB.CPP` `_fBtnAddsFrames`); markers are clickable to select
  the actor at that frame.
- The text box editor is an in-place Rune text field over the box's rectangle. It is
  previewed with the playback layout (`mm_movie::layout`, Windows metrics), which also predicts
  whether a credits box scrolls.

## 10. Web

`mm-edit` has no IO and builds for wasm32. The editor shares the browser shell of
`movie-player` ([web.md](web.md)): the content comes from the same cached downloads,
`.3mm` and `.wav` files open through `mm_gui::files` (async reads, no JSPI), and saving offers
the bytes as a download, or writes the file in place through the File System Access API where
the browser has it (`mm_gui::web::pick_save_file`, `save_to`, `download`). An autosave of the
serialised document goes to IndexedDB after commits, debounced, and when the page is hidden, for
crash recovery, and is offered on the next start. This is a per-browser convenience, not
storage. Resampling WAVs is pure Rust, with no Web Audio dependency. The memory budget is the
movie plus the shared `AssetCache`, about tens of MB, within the existing limits. As built
(M8): [edit.md](edit.md#in-a-browser-m8).

## 11. Milestones

Each one is sized for one agent, testable on its own, and merged with its tests and docs.

| # | Milestone | Done when |
|---|---|---|
| M0 ✓ | `mm-movie` encoders for every movie structure, plus a fixed-point `BR_LENGTH3`/`BrsDiv` port as needed | Codec symmetry tests (§8.1) pass on all 24 samples; the fuzz target is added. **Done 2026-11-29**: `mm_movie::encode` (every decoded chunk byte-identical except `TAG.pcrf`, `AEVADD` padding, GG padding and one stale 3-D text `cno`; `RichTextRecord` for exact rich text), `mm_math::brfixed`, `tests/codec_symmetry.rs`, fuzz target `codec`; see [formats/movie.md](formats/movie.md#encoding). |
| M1 ✓ | `mm-edit` skeleton: `MovieDoc` open/save, lazy scenes, retail-order rewrite, GC, `semantic_diff`, `mmmovie diff` | §8.2 byte-identical untouched saves; §8.3 forced-rewrite saves equal in `semantic_diff` and `Player` output. **Done 2026-11-30**: all 24 samples save untouched byte for byte; with every scene rewritten they decode the same and all 16 926 pictures play identically; rewriting the scene each of the 21 Studio-saved samples wrote last reproduces retail's chunk numbers, graph and index creation order exactly. Stale user-sound tags are resolved on open (`MVIE::FResolveSndTag`; 4 in `THEBOOK.3MM`). See [edit.md](edit.md). |
| M2 ✓ | Commands + undo framework; scene ops (new movie, add/delete/reorder scene, background with default sound, camera change, transition, pause, extend/chop); THUM generation; `mmedit` script CLI | Scripted movies reopen and play; undo/redo property test; the McZee's Cut CI plays a 3-scene fixture. **Done 2026-11-30**: `Editor`/`Command`/`SceneCommand` with snapshot undo that restores the saved bytes exactly (property test with random sequences; every sample edited, undone and redone); the scene operations ported from the `Core` functions, plus copying a scene; `MovieDoc::new`; thumbnails drawn as `_UpdateThumbnail` + GDI's `StretchBlt` (13 of the samples' 132 identical byte for byte, 71.5% of pixels); `mmedit` (`apps/edit`) with one-shot commands and scripts. Chopping actors waits for M3; the McZee's Cut CI run is still to do. See [edit.md](edit.md). |
| M3 ✓ | `actor_edit` port: insert/merge/fill helpers, `FAddOnStageCore`, action, costume, rotate, size, pull, normalize, freeze, remove, delete; roll call | Operation goldens (§8.4), first checked against the original engine in McZee's Cut; invariants hold. **Done 2026-11-30**: `play/actor_edit.rs` ports the `ACTR` editing functions on `ActorPlay`'s state (with its rotations also kept in BRender's fixed point, `mm_math::brmatrix`); `mm_edit::ActorOp`/`ActorCommand` (add from the library or the roll call, enter again, action, costume, rotate, size, squash, normalize, freeze, leave the stage, delete forward, delete, rename, chop with actors); `mmedit actor`. Placed sample actors rebuilt from their operations match byte for byte (7 of 12; the rest used tools of M4), camera yaws match the samples' placements exactly, and 209 edits on the samples undo exactly and play without new warnings. The goldens are the samples themselves rather than checked-in JSON; the McZee's Cut check is still to do. Also: pauses keep their stored `dts`. See [edit.md](edit.md#actor-operations). |
| M4 ✓ | Path recording: `FBeginRecord`/`FRecordMove`/`FEndRecord` (replace mode), the click-point driver, `FMoveRoute` | A recorded actor walks in our Player and in the original engine with matching captures. **Done 2026-11-30**: the port in `play/actor_edit.rs` (with `_fModeRecord` in playback), and `FTweakRoute`; `mm_edit::PathOp`/`PathCommand` run the record tool from `FRecordMove`'s motions, timed mouse positions or clicked points, re-record from any frame, move (from a frame, the subroute, everything) and tweak; `mmedit actor path`. Recorded sample actors rebuilt from input worked out of their nodes: 99 of 135 paths byte for byte, and 26 of the 44 whose other events are ported come out with the same `GGAE` too (14 of them recordings that stood on one point, which is where M3's single-point `Freeze 0` comes from); 112 path edits on the samples undo exactly and play without new warnings. The capture comparison with the original engine is still to do; `DeleteBackCore` stays for later. See [edit.md](edit.md#paths). |
| M5 ✓ | Sounds: scene `SSE`, actor `AEVSND` incl. motion-matched, WAV import (resample → PCM `WAVE`), `MSND` chids, sound GC | Imported sounds play in our Player; a fixture plays in the original engine. **Done 2026-11-30**: `mm_edit::sound` (`SoundOp`/`SoundCommand`: scene sounds from `FAddSndCore`, `RemSndCore`, `SetSndVlmCore`; actor sounds from the ports of `FSetSndCore`, `FDeleteSndCore`, `FSetVlmSnd`, `FQuerySnd` in `play/actor_edit.rs`; WAVE import as `FCopySndFileToMvie` with the `MSND` written at save time and undoable), `mmedit sound`. All 118 sample scenes with sounds rebuild byte for byte; 117 of 143 actors with sounds rebuild exactly and 23 more up to the order of same-place events and user chids; 183 sound edits on the samples undo exactly and play without new warnings; imported sounds play in `mm-audio` exactly as converted. Imports are 8-bit PCM (MS ADPCM and MIDI import came with M10); the original-engine run is still to do. See [edit.md](edit.md#sounds). |
| M6 ✓ | Text boxes: `TboxDoc`, rich-text editing model, `RTXT` encoder, styles, lifetime, story/credits | Edited boxes reopen with the same layout and scroll timing (`Player` text states). **Done 2026-11-30**: `mm_edit::text` (`TextOp`/`TextCommand`: `FInsTbox` with the Studio's rect, font and size, `SetRc` within the mouse tracking's limits, typing, `FApplyChp` font/size/style/colour, `FApplyPap` alignment, `FSetAcrBack`, `FSetType`, `FShow`/`FHide`, `FRemTbox`), saved through `RichTextRecord::from_rich_text`; `mmedit text`. All 45 sample scenes whose boxes are in the fresh form (138 boxes) rebuild from the operations byte for byte; 176 text edits on the samples undo exactly, read back as edited and play without new warnings. See [edit.md](edit.md#text-boxes). |
| M7a ✓ | Editor app shell: layout, open/save, scene strip with thumbnails, background/camera browsers, stage, timeline scrub, play-from-frame | Headless `--snap` screenshots; scripted UI run (Rune `--script`) creates and saves a scene. **Done 2026-11-30**: `apps/editor` (`movie-editor`): New/Open/Save/Save As (atomic), named undo/redo, unsaved-changes prompt, scene strip (stored or redrawn thumbnails; add, duplicate, delete, move), background and camera browsers from the `.3th` pictures, the stage drawn from the saved form, play/step/scrub, + Frame, transition. Play has no sound yet. `tests/headless.rs` runs `scripts/new-movie.json` headless and checks the saved movie. See [edit.md](edit.md#the-editor-app-movie-editor). |
| M7b ✓ | Actor tools in the UI: browsers, placement via ray/ZBMP, pick buffer, record, rotate/size/costume/action, timeline lanes | A scripted UI session produces the same document as the equivalent `mmedit` script. **Done 2026-11-30**: actor and prop browser and the cast (roll call), placement by a click (`Camera::ray` to the floor, the `ZBMP` surface where scenery is in front), picking by the posed triangles (no ID buffer needed), action, custom and generic (`mtrl.3th`) costumes, rotate, size, squash and stretch, normalize, freeze, exit, delete, actor lanes; recording a walk by dragging (timed mouse samples on the floor plane at the actor's height, a sample a frame while resting, the result shown live), clicked points, re-recording from a frame, moving and tweaking a path by dragging; keyboard shortcuts and a status line on the tool. Every tool's session equals the same `mm-edit` commands byte for byte (`apps/editor` tests); headless scripts record a walk. Not done: rotate and size by dragging, the place tool's drag. |
| M7c ✓ | Text and sound UI: in-place text editing, style panel, sound browser, import, volume/loop/queue | As M7b. **Done 2026-11-30**: text boxes dragged on the stage, typed in place (a Rune text field over the box, committed as `TextOp::Text` of the changed range), the style panel (font, size, bold, italic, underline, colour, alignment, background, story or credits, show and hide, delete), moving and resizing by the handles; the sound panel (library sounds by class with their names, the movie's sounds, WAVE import, scene or actor, loop, queue, motion match, the listener's volume and delete) and sound during Play (`mm-audio`, as the player). Session tests byte for byte against `TextCommand`s and `SoundCommand`s; headless scripts add sounds and type a text box. See [edit.md](edit.md#the-editor-app-movie-editor). |
| M8 ✓ | Web build of the editor: download save, OPFS autosave, WAV pick | A Playwright run creates, saves, reloads and plays a movie in Chromium. **Done 2026-11-30**: `editor/` on the Pages site (`apps/editor/src/web.rs`, `mm_gui::web`): the content panel and the site's samples, Open… and Save in place with the File System Access API where there is one and a download otherwise, autosave to IndexedDB rather than OPFS (after changes, periodically and when the page is hidden; restore offered on the next visit; 64 MB cap), WAV import through the file input, sound from the first Play with the SoundFont fetched for MIDI, long jobs run a frame after their status. Playwright with headless Chromium on a local build and the deployed site: new movie, scene, actor, a path recorded with pointer events, text typed in place, saved as a download that plays in the web player and passes `mmedit check`; autosave restored after a reload. See [edit.md](edit.md#in-a-browser-m8). |
| M9 ✓ | Retail validation campaign (Wine checklist on every fixture) + `docs/retail-testing.md` | Every fixture passes the checklist; failures become issues and goldens. **Done 2026-12-03**: a harness (`scripts/retail/`) runs retail 1.0 (US and UK discs) under Wine on its own display and silent sound server. A movie per editor feature, every sample rewritten by us, content packs and rooms all open, play to the end and save in retail; retail's saves differ from ours only in the title; stepped frames are compared with our renderer. Four bugs found and fixed, each with a test that needs no retail: rooms without a `BDS` (retail gave up on the movie silently), text box backgrounds over the border, deleted sounds dropped from pasted actors (retail keeps them), and `--at` with a negative X. See [retail-testing.md](retail-testing.md). |
| M10 | Later: 3-D text authoring, copy/paste, sooner/later, re-record with rejoin, MS ADPCM encoder, MIDI import | Each item gets its own goldens and a retail check. **MS ADPCM encoder and MIDI import done 2026-12-01**: `mm_audio::adpcm` writes the fmt, `fact` and block layout of all 39 retail imports, following `msadpcm.acm`'s block rules as the stored blocks show them (first delta, trial-encoded predictor choice; nibbles rounded to nearest, 23.7 dB mean SNR on 453 real sounds against 21.6 dB for ffmpeg's `adpcm_ms`); WAVE imports use it (`--pcm` keeps 8-bit PCM). `mm_audio::mids::from_smf` ports `MIDS::PmidsReadNative` (merge, tempo, running status, sysex and meta dropped); all 299 library songs go MIDS → SMF → MIDS byte for byte; `.mid` imports are music `MSND`s with a `MIDS`, in `mmedit sound import` and the editor's sound panel; sample-movie edits with both undo exactly and play. Fuzz targets `smf_import`, `adpcm_encode`. Imported sounds checked in retail in M9 ([retail-testing.md](retail-testing.md)). See [audio.md](audio.md#encoding-the-sound-import), [edit.md](edit.md#sounds). **3-D text done 2026-12-01**: `ActorOp::AddText` (`MVIE::FInsTdt`: a `TMPL` + `TDT ` written as `TDT::FWrite` writes them at the lowest free numbers, then the easel's material by `FSetCostumeCore` on set 0) and `ActorOp::EditText` (`FChangeActrTdt`: a new template, arid and roll-call entry named by the text, the old entry one reference less; only spaces delete), with the easel's limits (50 Windows-1252 characters, each in the font; ten shapes; library fonts); `mmedit actor text3d`; the editor's actor browser and actor panel. All 61 sample 3-D text templates rebuild from their text, shape and font (`TDT ` byte for byte up to retail's `TAG.pcrf` pointer, `TMPL` 59 of 61, the others' uninitialised `swPad`); 5 of the 7 sample text actors edited only at their first frame rebuild byte for byte through `AddText` (the 2 others stood on one point while recorded); 51 text changes on the samples undo exactly and play without new warnings. `_ApplyShape` and `_ApplyAction` checked against `TDT.CPP` (no differences); all ten shapes looked at in renders, and `Space.3mm`'s "Big Al Presents:" matches McZee's Cut's CI frame. Checked in retail in M9 ([retail-testing.md](retail-testing.md)); see [edit.md](edit.md#actor-operations). **Clipboard, re-recording, motion fill, orientation and chop back done 2026-12-01**: `mm_edit::clip` (`ACTR::FCopy`/`FPaste` with "Copy of", `FCopyRte`/`FPasteRte` onto another actor, `TCLP` text boxes, scenes as `FSetCmvi`'s import with arids moved up by `_aridLim`; clips carry their user sounds, 3-D text templates (`BUG1888`) and source titles into another movie; cut as `_ClearSel`), `PasteCommand`/`CutCommand`; `FBeginRecord`/`FEndRecord` with `fReplace` false (`_fRejoin`, `BUG1961`, `BUG1973`), the record tool's motion fill and Ctrl cel cycling, `FMoveRoute` with `fmafOrient` (`SetAddOrient`, `_BraAvgAngle`, the speed bound) and `PathOp::Place`, `DeleteBackCore` (`ActorOp::ChopBack`, `scene chop-back` with actors); `mmedit` `copy`/`cut`/`paste` in scripts and `mmedit paste --from`, `path record --rejoin`, `path fill`, `path move --orient`; the editor's Ctrl+X/C/V (an app clipboard, on the web too), Copy path, the place drag after a paste, Ctrl+Shift re-recording, Ctrl cel cycling and Up/Down while recording. Every paste, cut and path edit undoes and redoes by bytes and plays without warnings; all 24 samples' first scenes and 17 of their actors paste into a new movie; the M4 rebuild now covers cut-back actors (12; 4 paths byte for byte; 120 of 131 paths in all, 26 actors whole). Re-recorded (rejoined) sample paths can't be rebuilt (the deleted nodes aren't in the file); sooner/later and the retail check are still to do. See [edit.md](edit.md#cut-copy-and-paste). |

M0–M2 come first and in order. M3–M6 can run in parallel after M2, and M7a can start after M2.

## 12. Risks and open questions

- **Exactness of ported edit maths.** Routes and lifetimes depend on 16.16 rounding
  (`BrsMul`, `BrsDiv`, `BR_LENGTH3`, which uses BRender's fixed square root). An approximation
  gives different node positions than retail would. They are still valid files, but goldens
  can't be checked against the original. Port the BRender fixed-point routines, not `f32`.
- **Retail edit semantics are stateful and have known bugs** (`BUG1870`, `BUG1961`, `BUG1973`
  `#ifdef`s in `ACTOR.CPP`). Follow the shipped build's defines. Which of them were enabled in
  1.0 needs checking against the makefiles.
- **No retail binary in the workspace.** The automated oracle is the 3DMMForever engine (McZee's
  Cut), which is close to retail but fixes some bugs. Retail checks run locally with the user's
  own disc image (`scripts/retail/`, [retail-testing.md](retail-testing.md)), not in CI. Open
  question: can a retail-equivalent build (the original makefiles' release flags) run headless
  in CI under Wine?
- **Source list contents.** Retail writes the session's merged list, including its own oddities
  ("This movie document" sid 0, "Copy of" sid 4). We keep what we read and add what we use.
  Whether a missing product entry ever matters to retail beyond the "insert CD" prompt is
  unverified.
- **Thumbnails.** Our faithful renderer is close to BRender but not identical, so thumbnails
  differ slightly. They are cosmetic, but the scene sorter and portfolio show them.
- **Text encoding.** Retail is ANSI. Characters outside Windows-1252 must be refused or
  replaced at entry, never written as UTF-16: retail would read a Unicode `osk` as foreign.
- **Interplay with concurrent `mm-movie` work** (interpolation, video export): `actor_edit`,
  `AssetCache` and the encoders are additive modules. Changes to `ActorPlay` internals need to be
  coordinated.
- **Undo memory**: snapshotting a whole actor per edit is cheap (a few KB) but snapshotting a
  scene for chops is larger, hence the byte budget on the history.
- **Absolute placement vs retail's relative drag** changes how the tools feel, not the data.
  Retail-style relative drags could be offered as an option if users want them.
