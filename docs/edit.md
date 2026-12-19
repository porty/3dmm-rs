# Movie editing: `mm-edit`

`mm-edit` holds a movie being edited and saves it the way 3D Movie Maker 1.0 saves. It is
milestones M1 to M3 of the [editor design](editor-design.md): the working document, the
retail-order rewrite and the semantic diff (M1); commands with multi-level undo, the scene
operations, thumbnails drawn as retail draws them, and the `mmedit` command line (M2);
actors and props: placing, actions, costumes, rotation, size, squash and stretch,
freezing, leaving the stage, deleting, and the roll call (M3); path recording,
moving and tweaking (M4); scene and actor sounds and WAVE import (M5); text boxes (M6). The GUI
editor, `movie-editor`, is [below](#the-editor-app-movie-editor) (M7a, part of M7b). The crate does no I/O and builds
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
the same chids. Retail would drop them. A scene's actors and text boxes are renumbered
from 0 when it is written, so an extra `ACTR` or `TBOX` of a `SCEN` (one the start events
don't name) at a chid that is now taken moves to the lowest free chid of its tag: no chid
names two of them. A scene's `MSND` children are never extra: as in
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
| `chop` / `chop_back(i, frame)` | `FChopCore`, `FChopBackCore` | The scene ends (starts) at `frame`; frame events after (before) it go, except that chopping back keeps the latest camera change, moved to `frame`; text boxes that start after (end before) the cut go, the others last to the end (start at the cut). These scene-level functions refuse while an actor lives across the cut; `ActorOp::Chop` and `ActorOp::ChopBack` (below) chop actors too. |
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
the edit. A failing command is rolled back and records nothing. So is a command that
changes nothing (the same title, the camera already in effect, removing a pause that
isn't there): its snapshots equal the document (opening a scene or marking it dirty is not
a change), so they are put back, no step is recorded, and the movie isn't modified. The
history keeps 100
steps and at most 64 MB of snapshots (`set_limits`); the limits hold for what can be
undone, after a redo too, while steps waiting to be redone are only dropped by the next
change. Saving doesn't change the document
(`to_bytes`), so the history survives it; `mark_saved` and `is_modified` track the saved
state. Retail keeps one level and clears it on Save.

`Editor::follow` tells what the last command, undo or redo did to the scene at the cursor
(its number now, or that it is gone) and which actor got another arid,
which only a 3-D text change does. The editor keeps a selection, clicked points, a chosen
action and an armed recording by it, and drops them when the scene at the cursor is
another one; nothing is guessed from which arids are there.

`Editor::amend` runs a command as the next of a run of changes that are one step (3-D text
typed on the stage, say): it takes the step back, if one is open, and runs the command on
the document as it was before it, so the step and the saved bytes are those of the last
command alone. Values back at the first ones leave no step, and bring back the redo, the
saved state and any old steps the history's limits dropped for it. A failing command leaves the step as it was. `end_step`, any other
command, undo, redo, a save and another scene or frame close the step; undoing a step
that was saved while open makes the movie unsaved, as after any save.

`SceneCommand` has the M2 operations: `Add` (with the starting camera, as the splot
machine does `FAddScen` + `FChangeCam`), `Remove`, `Duplicate`, `Move`,
`SetBackground`, `Camera`, `Transition`, `Pause`, `Extend`, `Chop`, `ChopBack`, `Rename`
and `Title`. `check_camera` refuses a camera the background doesn't have (`FChangeCam`
builds the `CAM` child's tag).

## Actor operations

`actor.rs` runs the actor operations of the Studio. Each one is the port of the retail
`ACTR` method in `mm-movie` (`play::actor`, the editing half in `play/actor_edit.rs`),
working on the same state machine that plays the actor. Every edit in 3DMM is relative
to where the actor is at the current frame (`_rtelCur`, `_iaevCur`, `_iaevFrmMin`,
`_xfrm`, ...), so an operation plays the actor to the frame (`ACTR::FGotoFrame`), runs
the method, and writes the actor back as `ACTR::FWrite` does: the lifetime is recomputed
by `_FComputeLifetime` when the edit made it dirty, which also rewrites every event's
`nfrm`. The defines of the shipped build (`INC/SOCDEF.H`: `BUG1870`, `BUG1899`, `BUG1932`,
...) are followed. `ActorEnv` holds what the operations read from the content: templates
(`TMPL`, cached), the backgrounds' cameras, and the sounds' default volume and type.

| `ActorOp` | Original | Events it makes |
|---|---|---|
| `Add { template, place }` | `MVIE::FInsActr`, `SCEN::FAddActrCore`, `ACTR::FAddOnStageCore`, `_GetNewOrigin`, `_FAddAevFromLater` | A new `ACTR` (arid `_aridLim++`) whose start event goes first; a route node, `Add` (offset = the placement point, on the floor, or 1 meter up for 3-D text; `ya` = `BKGD::BraRotYCamera`), `Actn 0/0`, `Freeze 1`, `Step 0`. |
| `AddFromRollCall { arid, place }` | `SCEN::FAddActr` with a roll-call actor | The same with that arid; `cactRef` + 1. 3-D text takes the `TMPL` embedded in an `ACTR` of that arid (the roll call's tag can be stale, as in `VENUS31.3MM`), which the new actor then keeps when the old one is deleted. |
| `AddOnStage { arid, place }` | `ACTR::FAddOnStage` | A new subroute at the frame: the rest of the old one is deleted (`_DeleteFwdCore`), a node is inserted (`_FInsertGgRpt`, `_AdjustAevForRteIns`), and the latest action, costumes, size, squash and forward rotation of the previous subroute are copied (`_FAddAevFromPrev`), pruning same-frame events of it. |
| `Action { anid, cel, freeze }` | `FSetActionCore`, `_PrepActnFill`, `_FRemoveAevMm`, `_FAddAevDefMm` | `Actn`, then `Freeze 0` or `1`, and `Step kdwrNil` for a moving action in the middle of a static segment; the old action's motion-matched sounds go and the template's go in. |
| `Costume { Custom(cmid) \| Generic { set, material } }` | `FSetCostumeCore`, `_PrepCostFill` | `Cost`; later costume events of the set that repeat the replaced one, then the new one, are removed. A `CMTL` names its own set. |
| `Rotate { x, y, z, forward }` | `FRotate`, `_PrepXfrmFill` | `RotF` (the path orientation backed out of the current matrix when the actor stands) or `RotH` (held until the actor next moves over the floor; a walking one is turned at this frame only). |
| `Size { factor }` / `Stretch { x, y, z }` | `FScale` / `FPull` | `Size` (at most a factor of 10 per call, 0.25..10; changes the step, so tweaks go and the lifetime is recomputed) / `Pull` (0.25..4). |
| `Normalize { size, rotate }` | `FNormalizeCore` | `RotF` identity; `Pull 1,1,1` and `Size 1`. |
| `Freeze { frozen }` | `_FFreeze`, `_FUnfreeze` | `Freeze`. |
| `RemoveFromStage` | `FRemFromStageCore`, `_FDeleteEntireSubrte` | `Rem`; if the actor entered at this frame, that whole subroute goes instead. |
| `DeleteForward { all }` | `ACTR::FDelete`, `DeleteFwdCore`, `_DeleteFwdCore`, `_TruncateSubRte`, `_DelAddFrame` | The path and events from the frame on (this subroute, or all of them); the previous frame ends with `Freeze 1` + `Step 0`. An actor with nothing left leaves the scene. |
| `Delete` | `SCEN::FRemActr`, `RemActrCore` | The actor leaves the scene; `cactRef` − 1 (entries at 0 are dropped on save). |
| `Rename { name }` | `MVIE::FNameActr` | The roll-call name. |
| `AddText { text, material, place }` | `MVIE::FInsTdt`, `TDT::PtdtNew`, `TDT::FWrite`, then `FSetCostumeCore` | A 3-D text template in the movie (below) and an actor of it, placed as `Add` places one (a meter up); with a material, a `Cost` on body part set 0. |
| `EditText { arid, text, shape, font, material }` | `ESLT::_FAcceptChanges`, `MVIE::FChangeActrTdt`, `ACTR::FChangeTagTmpl` | When the text, shape or font changed: a new template; the actor takes it and a new arid with a new roll-call entry named by the text, and the old entry loses a reference (`RemFromRollCall` without deleting; dropped on save at 0). Costume events on sets above 0 go. Text of only spaces deletes the actor instead. Then the material, as `AddText`. Other scenes' actors of the old arid keep the old template. |
| `Chop` | `SCEN::FChopCore` | Every actor gets `DeleteFwdCore(fTrue)` at the frame (one left with nothing is removed), then the scene is chopped as above. |
| `ChopBack` | `SCEN::FChopBackCore`, `ACTR::DeleteBackCore`, `_SaveCurPathOrien` | Every actor loses what comes before the frame: where it is becomes its first node (the distance left to the next node; the `Add` takes the path's orientation there), the earlier events of this subroute move to it and merge (tweaks and sounds of earlier frames go, `RotH` takes the current rotation (`BUG1870`), `Actn` the current cel), earlier subroutes go; one off stage there loses everything before (`BUG1866`), one left with nothing is removed. No shift in time. Then the scene is chopped back as above. |

New roll-call entries are named after the template (`TMPL::GetName`, the `TMPL` chunk
name; retail does not number duplicates) with `grfbrws` prop and 3-D text flags, and
`cactRef` counts the scenes that use the actor (saturating, for corrupt counts). Actors
are named by arid; when a corrupt roll call leaves no free arid (`_aridLim` at
`i32::MAX`), adding fails rather than reuse one. An actor whose events are off its route
is refused by every edit. A failing operation changes nothing, also outside the history.

**3-D text** (`text3d.rs`). A 3-D text template is a `TMPL` whose data is only the
`TMPLF` (rest angles 0, `grftmpl = ftmplTdt`; `swPad`, which `_FWriteTmplf` leaves
uninitialised, is 0x4D as the shipped Studio's stack leaves it in 59 of the samples' 61)
named by the text, with a `TDT ` child (chid 0): `TDTF {bo, osk, tdts, TAG tagTdf}`
(`TAG.pcrf` written as 0). Retail writes it into the working file when the easel's OK is
pressed, at the lowest free `TMPL` and `TDT ` numbers; the actor's `ACTR` adopts it when
the scene is written (`ACTR::FWrite`), and `_FDoMtrlTmplGC` deletes it when nothing uses
it. Here a template made in the session (`NewTextTemplate`) keeps the numbers chosen
then, is part of the movie-level undo state, and is written when the movie is saved,
before the scenes, as a loner. `ActorEnv::body` builds it with `mm_movie::load::text_body`.
`TextTemplate` is what the easel lets the user choose: up to 50 characters
(`kcchMaxTdt`) of Windows-1252, not only spaces, each with a model in the font
(`TDF::PmodlFetch`), one of the ten shapes (`tdts*`: normal, arch, circle (Y), large
middle, arch (negative), arch (Z), circle (Z), vertical, grow right, grow left), and a 3-D
font of the library (`tdfs.3cn`: Arial MT, Arial Round, Comic, Gill Sans, Placard; the
first is the default, `STDIO::FCmdNewSpletter`, as the product name is the default text).
The material is a generic `MTRL` on body part set 0, as the easel's colour browser sets
it; without one the text has `MTRL::PmtrlNew`'s solid default. `MovieDoc::text_template_info`
reads a template's text, shape and font back (`TDT::GetInfo`).

**Placement.** `Place::Point(i)` is the camera's placement point `i` (0 is `apos`, which
`BKGD::GetActorPlacePoint` hands out first; retail cycles through them as actors are
added in a session), `Place::At { x, z }` a point on the floor. The camera is the one in
effect at the frame. A background without placement points (retail: a placement point at
the origin) puts actors in front of the camera (`_GetNewOrigin`'s fallback);
`Place::At { x: 0, z: 0 }` is the origin itself.

**Exact arithmetic.** Distances, positions and steps are 16.16 as in playback. Matrices
are computed as BRender computes them: `mm_math::brmatrix` ports `BrFixedSin`/`Cos` and
`BrFixedATan2` (the `fixed386.asm` tables and their 8-bit interpolation), `BrFixedMac3`,
the `BrMatrix34` multiply, rotate and scale functions and `BrMatrix34ToEuler`. Playback
keeps the actor's rotation state in that arithmetic too (`bmat34Fwd`, `bmat34Cur`, the
path angles, with `_CalcRteOrient`/`_ApplyRotFromVec` in fixed point), next to the `f32`
matrices it draws with, so a `RotF` or `RotH` stores what 3DMM would store. The camera's
yaw (`BKGD::_FSetCamera`: `a + c` of the `BR_EULER_YXY_R` angles) equals the stored `ya`
of 109 of the samples' 210 single-point `Add` events exactly, and none of the others is
within 3 units of a camera's yaw (they were turned after placement).

**Event order.** Kauai's `GG` appends each new entry's data, so an actor's `GGAE` keeps the
insertion order of its events in the data area. Each event carries its insertion number,
and merges that replace a variable part in place (`_pggaev->Put`) keep it, so the saved
group has retail's layout, not only its index.

`ActorCommand { env, scene, frame, op }` runs an operation as an undoable `Command`
(the scene and the movie-level parts are snapshotted, like retail's `AUND`), sets the
cursor to the scene and frame, and returns `Effect::Actor { scene, arid }`.

## Paths

`path.rs` records, moves and tweaks paths (milestone M4; re-recording, motion fill, cel
cycling and the place tool came with M10) with the port of the `ACTR` functions in
`play/actor_edit.rs`: `FIsRecordValid`, `FBeginRecord`, `FRecordMove` and `FEndRecord`
(both modes), `_FGetDwrRecord`, `FMoveRoute` (with `fmafOrient`) and `FTweakRoute`. While recording, playback runs no events, doesn't move the actor back to
`Step`/`Actn` events inside a step, and leaves the lifetime for the end (`_fModeRecord`).

`PathOp::Record { arid, input, freeze, ground }` is the Studio's record tool
(`toolRecordSameAction` in `MVU::_MouseDown`/`_MouseDrag`/`_MouseUp`):

1. The press: `FSetAction` with the actor's current action and cel (`freeze` is Shift),
   and the clock starts (`SetTsInsert`).
2. Each mouse motion: once `FIsRecordValid` (2 units from the press or 750 ms after it)
   the recording starts at the current location (`FBeginRecord`: a node is inserted if
   the actor is between two), and the rest of the subroute goes (`DeleteFwdCore(fFalse)`).
   `FRecordMove` gets the motion at most once a frame (166 ms, `kdtsFrame`). It smooths
   it with the motion of the last node (`(raw + 2·d) / 3`, truncated), and if that
   reaches the step (the cel's distance times the size) it puts a node one step along
   it (`BrsDiv(step, |d|)`, `_GetXyzOnLine`), gives the previous node that step as its
   `dwr`, and goes on a frame; if the mouse rests 750 ms it stands a frame (`Step 0`).
   Shift toggles `Freeze`; `ground` stops the path at the floor (`fmafGround`).
3. The release: `FEndRecord` ends the subroute there (`Freeze 1`, `Step 0`); a press that
   never became a recording puts back the end-of-path `Freeze`.

The press's modifiers are retail's (`MVU::_MouseDown`/`_MouseDrag`): `freeze` is Shift.
With `cycle` (Ctrl at the press, `_fCyclingCels`) no recording starts while Ctrl stays
held (`Drag::cycle`, `MouseSample::cycle`): every `kdtsCycleCels` (500 ms) the actor goes
to its action's next cel (`FSetActionCore(anid, celn + 1)`, unfrozen); when Ctrl is let
go the clock restarts and the drag can record. With `rejoin` (Ctrl+Shift, which makes
`FRecordDefault` false for the press) it **re-records**: `FBeginRecord(fReplace =
fFalse)` keeps the rest of the subroute (a one-node stub that leaves the stage next
loses that node and its `Rem`, and there is nothing to join from a subroute's last
node), the new nodes go in before the old ones, and on the release `FEndRecord` joins
them: the old node nearest to where the actor is (later in the subroute) is the join,
the last recorded node gets the distance to it (`rEps` if 0), the old events from where
the recording started up to the join move onto it and merge (`Actn`, `Tweak`, `Freeze`,
`Step` and `Rem` there are deleted), the old nodes in between go, and the action is
filled forward (`_PrepActnFill`); the actor walks on along the old path. With nothing to
join (`BUG1961`) the displaced events up to the next subroute move to the frame after the
recording, which ends the subroute (`Freeze 1`, `Step 0`). An input that never starts a
recording is a **motion fill**: the press's `FSetAction` (the current action and cel
from here on, `_PrepActnFill`) and the release putting back the end-of-path freeze;
`path::fill_input(n)` is a press held `n` cel steps with Ctrl.

Mouse sample times are measured from the first sample (the press) and must not go back
(nor may drag times). Clicked points that never start a recording (all within a step of
the actor) are an error, not a press. Positions, points and mouse positions stay within
±4096 world units (`WORLD_MAX`) and motions within twice that, and a recording, move or
tweak that would take the path outside is refused: 3DMM's sets are a few tens of units
across, and the bound keeps the 16.16 differences and distances (`BrVector3Length`) of
recording from wrapping, which the ±32767 a 16.16 number holds would not.

The scene grows to the last recorded frame (`SCEN::FGotoFrm`), and the cursor goes there.
Recording from a frame in the middle of a path re-records the rest of it. Retail's
mouse is relative (`MVU::MouseToWorld`: screen axes, 0.2 units a pixel while recording,
the camera's mouse matrix, a factor for the actor's distance); the input here is already
in the world:

| `PathInput` | What it is |
|---|---|
| `Drags(Vec<Drag { time, delta, freeze }>)` | The motions `FRecordMove` gets: world motion since the cursor was last reset (`AdjustCursor` after each node). |
| `Mouse(Vec<MouseSample { time, point, freeze }>)` | Timed mouse positions; the first is the press. The motion is measured from where the mouse was at the last node, as the relative cursor does. |
| `Points(Vec<PathPoint { at, hold }>)` | Clicked points. A synthetic mouse moves each frame from the actor's last node to the next point, so there is a node a frame, one step apart, smoothed as retail smooths; a point less than a step away is reached, and the actor stands `hold` frames there (the mouse resting). |

A recording that stays on one point is what the samples' single-point actors with
`Freeze 0` are: the press's `FSetAction` replaced the first `Actn` and the stand left
`Freeze 0` and `Step 0` in the first frame and `Freeze 1`, `Step 0` frames later.

`PathOp::Move { arid, delta, scope, ground }` is `FMoveRoute`: `MoveScope::FromHere`
adds a `Move` event (the rest of this subroute moves), `Subroute` changes the `Add`
offset (`fmafEntireSubrte`, Shift), `Scene` the actor's origin (`fmafEntireScene`).
With `orient` it is the place tool (`fmafOrient`, at the frame the actor entered, as the
original asserts): the path orientation is backed out of the current matrix, the
motion's yaw (`_ApplyRotFromVec`; its pitch is lost, as the original stores `aZero`
through `pxa` where it meant `pza`) is averaged into the `Add` angles weighted by the
motion's length over `kdwrFast` (3 units; at least 0.1, `SetAddOrient`,
`_BraAvgAngle`), the motion shrinks in proportion to the angular change (bounded by
`krAngleMin` and `krAngleMax`: × 0.25..1), and this frame's `RotH` events take the new
matrix (a `RotF` adds one). `za`, uninitialised in `FMoveRoute`, is taken as the `Add`
event's. 3-D text moves without turning. `PathOp::Place { moves, scope }` is a whole
place-tool drag, an oriented move per mouse motion (`MVU::_PositionActr`: the whole
subroute, or every subroute after a paste). `PathOp::Tweak` is `FTweakRoute` (Compose
with Ctrl): a `Tweak` event that shows the actor moved at this route location only. `PathCommand { env, scene, frame, op }` runs
them as undoable commands, and `MovieDoc::actor_position` tells where an actor is and
its recording step at a frame.

## Cut, copy and paste

`clip.rs` (M10) ports the Studio's clipboard objects. A `Clip` is self-contained: what it
needs from its movie travels with it (`Carry`): the user sounds its events play (the
`MSND` and its `WAVE` or `MIDS`; `ACTR::FPaste` saves them in the new movie,
`MVIE::FSaveTagSnd`), the 3-D text templates (`BUG1888`: `TAGM::FSaveTag` into the
movie; here the text, shape and font, made again as a new template), and the titles of
the products its content comes from (retail merges every opened movie's source list into
the session's, `TAGM::FMergeGstSource`). Pasted into the movie it came from (the same
`MovieDoc` or a copy of it, an undo snapshot), a clip uses that movie's sounds and
templates while they are still what it carried (the same name, type, volume and data; the
same text, shape and font): an undo and a new import can put another sound or template at
the same chunk number, and then the clip's comes as a new one. Anything else stored in a
movie is refused (retail writes none). A deleted sound (an `MSND` without data) never
blocks a copy or a cut: a pasted scene or actor brings it as it is, with its events.
`ACTR::FPaste` drops an event (`ercSocNoSndOnPaste`) only when the `MSND` chunk itself is
gone, which a copy can't leave; retail, given an actor with a deleted sound, kept the
event when pasting it into the same movie and into another
([retail-testing.md](retail-testing.md)).

| Clip | Copy | Paste |
|---|---|---|
| `Actor` | `MovieDoc::copy_actor` = `ACLP::PaclpNew` → `ACTR::FCopy`: from the frame to the end of the subroute (Shift: the scene). The events of the subroute before the frame are gathered at the start and merged (`Actn` on the current cel; this frame's sounds and the current action's motion-matched ones; this frame's tweaks and held rotations, `BUG1950` undefined; no `Rem`); the later ones stay where they are relative to the current point, which becomes the first node with the distance left (at the node's position: `FCopy` takes the node, not the point between nodes). The name is "Copy of" and the actor's, unless it starts with "Copy of" (`idsEngineCopyOf`). | `FDup` + `MVIE::FPasteActr` → `SCEN::FPasteActrCore` → `ACTR::FPaste`: a new arid (`_aridLim`), the whole path moved so its first node is at the placement point (`_GetNewOrigin`), the lifetime from the frame, 3-D text facing the camera; user sounds get this scene's chids (`FChidFromUserSndCno`: the one the scene uses for the sound, else the lowest neither the scene nor the actor's other sounds use); a roll-call entry with the name. Retail then starts the place tool (`StartPlaceActor(fTrue)`): `PathOp::Place` with `MoveScope::Scene`. |
| `Path` | `copy_actor(.., path = true)` = `ACTR::FCopyRte` (the Copy Path tool): from the current point (a node there, its distance to the next) to the end of the subroute (or of the route). | `MVIE::FPasteActrPath` → `ACTR::FPasteRte` onto the selected actor (`PasteCommand::onto`): the rest of its subroute from the frame is replaced by the copy moved to start where it is (a node inserted between two), the replaced part's events go, the actor walks on (`Step kdwrNil`) and the new end gets `Freeze 1`, `Step 0`. A path of fewer than two points is refused (`ercSocNothingToPaste`). |
| `TextBox` | `copy_text_box` = `TBOX::FDup`: text, rectangle, background, type (not the lifetime). | `TCLP::FPaste`: moved to the Studio's place for new boxes (`kxpDefaultTbox`, `kypDefaultTbox`) and cut to the stage, shown from the frame to the end (`SCEN::FAddTbox`). |
| `Scene` | `copy_scene`: the scene with its thumbnail's data, the roll-call entries of its cast, the movie's `_aridLim`. Unknown children are dropped (retail would). | Inserted at a position. From the same movie it is a duplicate (the cast counted again), while the roll call still has its cast as they were (no entry, or one with the same template); otherwise, as from another it is the scene sorter's import (`MVIE::FAddToCmvi` + `FSetCmvi`): its actors' arids move up by this movie's `_aridLim`, which grows by the other's (`_FAddMvieToRollCall`), the cast joins the roll call, and the sounds (`_FAdoptMsndInMvie`) and 3-D text come along. |

`PasteCommand` runs a paste as one undoable step (`Pasted` says what it made). The cut is
`CutCommand`, which takes the clip when it runs: an actor as `MVU::_ClearSel` (`ACTR::FDelete`
from the frame, the subroute or with `all` everything after, then off stage there,
`FRemFromStageCore`, or out of the scene when nothing is left), a text box hidden from
the frame (`MVIE::FHideTbox`), a scene removed.

## Sounds

`sound.rs` (milestone M5) adds, changes and deletes sounds as the Studio's sound tools
and listener do, and imports WAVE files. A sound is its `MSND` tag: a library sound by
its product's sid, a user sound (stored in the movie) by `sid` 0 and the `MSND`'s chunk
number.

| `SoundOp` | Original | What it does |
|---|---|---|
| `Add { target: Scene, .. }` | `MVIE::FAddBkgdSnd`, `SCEN::FAddSnd`, `FAddSndCore` | The Sounder (`looping` false) and Looper tools on the background. Volume and type default to the `MSND`'s (`vlmNil`, `styNil`). Unless `queue`d (Ctrl) after the sound of its type at the frame (which keeps its volume and looping), a new `SSE` goes after the frame's events (`_FAddSev` at `_isevFrmLim`) and the old one of that type goes. Loop and queue together do what the ship build does (the debug build asserts): queued after the sound of the type at the frame, which keeps its looping, or, with none there, a new looping sound; actor sounds take both flags too. The type (`--type`) can't cross between music (MIDI) and speech or effects (waves): retail plays a sound by its `MSND`'s type. |
| `Add { target: Actor { arid, motion_match }, .. }` | `MVIE::FAddActrSnd`, `ACTR::FSetSnd`, `FSetSndCore` | An `AEVSND` at the actor's current place (`_FAddDoAev`: a non-queued sound replaces this frame's sounds of its type), motion matched to the current cel with the Matcher tool (`celn = _celnCur % ccel`), then the "no sound" events of its queue that follow, up to the next real one, go. MIDI is refused (`ercSocNoActrMidi`), as is a type other than speech or effect, and an actor not on stage. |
| `Remove { target, sty }` | `SCEN::RemSndCore`, `ACTR::FDeleteSndCore` | The listener's delete: this frame's sound of the type (for a motion-matched one, those of the current cel back to the action's start). |
| `Volume { target, sty, volume }` | `SCEN::SetSndVlmCore`, `ACTR::FSetVlmSnd` | The listener's volume (0..=0x10000). |
| `Import { name, sty, file, pcm }` | `MVIE::FCopySndFileToMvie`, `MSND::FCopyWave`, `FWriteWave`, `FCopyMidi`, `FWriteMidi` | A new user sound: a WAVE or MP3 as effect or speech (MS ADPCM, or 8-bit PCM with `pcm`), a MIDI file as music. |

`MovieDoc::sounds_at(env, scene, frame)` lists what the listener shows (`SCEN::FQuerySnd`,
`ACTR::FQuerySnd`). `SoundCommand { env, scene, frame, op }` runs an operation as an
undoable command; the content (`env`) is needed for library and actor sounds. "Wait
for the sounds to end" pauses are `SceneCommand::Pause` with `Wait::SOUND` (M2).

**User sounds.** A user sound's events store the chid of the `MSND` under the scene
(`MVIE::FChidFromUserSndCno`): the chid the scene's events already use for it, or the
lowest one none of them uses (`_ChidScenNewSnd`); saving adopts it there
(`SCEN::FWrite`). Retail picks the lowest chid free in the working file's scene, which
can still hold sounds no event uses any more, so its choice can depend on the session.
Library sounds store chid 0 (garbage in retail for queued scene sounds and actor
sounds).

**Import.** Retail converts the file to 11 025 Hz 8-bit mono through the ACM,
compresses that to MS ADPCM, and keeps the original file instead when the compressed
file's RIFF length is larger than the original file. `convert_wave` does the same: 11 025 Hz
8-bit mono (the `mm-audio` decoder and its band-limited resampler, stereo mixed down,
rounded; AudioMan's converter is closed source), then `mm_audio::adpcm` in the format of
every retail import (256-byte blocks of 500 samples, the standard coefficients, `fact`,
no pad; see [audio.md](audio.md#encoding-the-sound-import)), keeping the original when it is
in a format retail plays (PCM 8 or 16-bit or MS ADPCM, mono or stereo). `pcm` (`--pcm`,
`convert_wave_pcm`) stores 8-bit PCM instead, as M5 did.
Anything the decoder reads can be imported (PCM 8 to 32-bit, IEEE float, MS and IMA
ADPCM, GSM 6.10 and MP3 in a WAVE file, 1 000 to 192 000 Hz, up to 10 minutes; the rate and
length are checked, and whether the original is kept is decided, before anything the size of
the sound is allocated); other formats are refused with a message. So can
[`.mp3` files](audio.md#mp3-files), told by their content, whatever their name. A standard MIDI
file (`MThd`; retail goes by the `.mid` extension) is converted as `MSND::FCopyMidi` does
(`MIDS::PmidsReadNative`, `mm_audio::mids::from_smf`: tracks merged, tempo applied, system
exclusive and meta events dropped) into a `MIDS` and stored as music whatever type was
asked (retail passes the type only to the WAVE import); malformed files, files over 8 MiB
and songs over 30 minutes are refused. The `MSND` (16-byte `MSNDF`, full default
volume, named after the file as `FNI::GetLeaf` names it, or the name given) gets the
lowest free chunk number, its `WAVE` or `MIDS` child (chid 0) too, and it becomes a child of
`MVIE` at the lowest free `MSND` chid (`_ChidMvieNewSnd`). The chunks are written
when the movie is saved, first, as retail wrote them at import time; until then they
are part of the movie-level state, so undo removes them. A plain Save keeps unused
imports, as retail does until the movie is closed (`SaveOptions::purge_unused_sounds`).

## Text boxes

`text.rs` (milestone M6) creates and edits text boxes as the Studio does. A box's rich
text is edited in its display form (`RichText`: characters, runs of character
properties, paragraphs; a paragraph mark is CR LF, typed `\n` is turned into it), and an
edited box is saved in the form Kauai gives freshly typed text
(`RichTextRecord::from_rich_text`: an MPE wherever a property changes, font arguments
in order of use); an untouched box keeps its stored form. Text must be
Windows-1252 (retail is an ANSI build), with no control characters but tabs and paragraph
marks, and a box holds at most `MAX_TEXT` (2^20) characters, checked on the length the
edit would leave (Kauai's character positions are 24-bit). Boxes are named by their index
in the scene, character ranges by stored characters; a range never splits a CR LF (its
ends move out to the whole mark; an insertion point goes before it).

| `TextOp` | Original | What it does |
|---|---|---|
| `Add { rect, story }` | `STDIO::FCmdCreateTbox`, `MVIE::FInsTbox`, `TBOX::PtboxNew`, `SetScen`, `SCEN::FAddTboxCore` | A new empty box (the Studio's rect is 177,78–317,178), shown from the frame to the end of the scene (`nfrmMax = klwMax`), its start event appended; its text area's width is the box's less the border (`dxpDef`, kept when the box is resized); the Studio's font and size (Comic Sans MS 14, `idsDefaultFont`, `SMCC::DypTboxDef`), no background. A credits box (`story` false) scrolls. |
| `SetRect` | `TBOX::SetRc` (`TBXB::FCmdTrackMouse`) | Move or resize: at least 44 × 22 pixels and inside the 544 × 306 stage, as the mouse tracking allows (each coordinate is checked against the stage before sizes are worked out). |
| `Text { range, text }` | typing (`TXRD::FReplaceRgch`) | Replace characters (all by default); new characters take the formatting `TXRG::_FetchChpSel` picks (a non-empty range's first character's; at an insertion point, the following character's at the start of a non-empty paragraph, otherwise the preceding one's; in an empty box, the insertion formatting below), and their paragraph's properties. |
| `Format { range, change }` | `TBOX::FSetOnnText`, `FSetDypFontText`, `FSetStyleText`, `FSetAcrText` → `TXRD::FApplyChp` | Font (by name), size (4–255 px: `FIn(dypFont, 4, 256)`), style bits (bold, italic, underline; replacing the old), colour (studio palette index; black is the default, drawn yellow). An insertion point (an empty range) changes no characters: as `TXRG::FApplyChp` does, it sets the insertion formatting (`TXRG::_chpIns`, `TboxDoc::insert_props`, kept with its position) that text typed there next takes. In an empty box its font and size also become the document's defaults, so they are saved, while style and colour last for the session (an empty Kauai document has nowhere to store them; retail loses them too). A box emptied by typing keeps the formatting of what was deleted as its insertion formatting. Several typing edits are one step with `TypingCommand` (non-overlapping ranges of the text before the step; the characters between keep their formatting). |
| `Align { range, justify }` | `TXRD::FApplyPap` | Left, centre or right, on the paragraphs the range touches. |
| `Background { color }` | `TBOX::FSetAcrBack` | The box's background (`lwAcrBack`; clear is none). |
| `Story { story }` | `TBOX::FSetType` | Story (still) or credits (scrolls). |
| `Show` / `Hide` | `TBOX::FShowCore`, `FHide`, `HideCore` | At the frame: shown again (the end moves to after the frame, or the start back to it; showing at the first hidden frame changes nothing in retail, so it is refused with "already hidden from frame N"), or not shown from it on; hiding at or before the first frame deletes the box (`SCEN::FRemTbox`). |
| `Delete` | `SCEN::FRemTbox`, `FRemTboxCore` | |

`TextCommand { scene, frame, op }` runs an operation as an undoable command (the scene
is snapshotted, where retail keeps `TUND`, `SUNX`, `TUNT`, `TUNH`, `TUNC` records) and
reports the box it left. Chopping keeps the M2 rules for text boxes.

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
thumbnails; clean scenes keep theirs. A dirty scene also keeps its thumbnail when its
content can't be fully resolved (the background, an actor's template or a material is
missing, or playing its first frame warns about anything but sounds) or the frame can't
be drawn; the reasons are returned, and `mmedit` prints them as warnings.

**Every scene has a `THUM`.** `MVIE::FAddToCmvi`, which builds the scene sorter and the
scene list of the browser, reads every scene's thumbnail and fails without one. A
rewritten scene that has no thumbnail (a new scene saved without the content, or one
that had none) is written with a blank one: 144 × 81, black (studio index 0), in
retail's `MBMP` form (`blank_thumbnail`). `validate()` reports a scene without one.
3DMMForever's `textbox-acid.3mm` has four such scenes. Comparing with the 132 thumbnails stored in the 24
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
mmedit actor street.3mm add 0 Charlie --frame 1 [--at X,Z | --point N]   # prints the arid
mmedit actor street.3mm action 0 0 "Walk Slowly" [--cel N] [--freeze]   # name or number
mmedit actor street.3mm costume 0 0 --cmid 8       # or --material NAME|CNO --set N
mmedit actor street.3mm rotate 0 0 --y 45 [--hold] # degrees; --hold: until it next moves
mmedit actor street.3mm size 0 0 1.5               # also: stretch X Y Z, normalize
mmedit actor street.3mm freeze 0 0 --frame 10      # also: unfreeze, exit, cut [--all], del
mmedit actor street.3mm enter 0 0 --frame 20       # on stage again; roll: from the roll call
mmedit actor street.3mm rename 0 "Charles"
mmedit actor street.3mm text3d add 0 "Hello" [--shape arch] [--font Comic] [--material CNO] [--at X,Z]
mmedit actor street.3mm text3d edit 0 1 [--text T] [--shape S] [--font F] [--material M]  # prints the new arid
mmedit actor street.3mm path record 0 0 --to 0,20 --to 15,20@3 [--relative] [--frame N] [--rejoin]
mmedit actor street.3mm path mouse 0 0 --at 0:0,0,0 --at 200:4,0,0 ...   # MS:X,Y,Z
mmedit actor street.3mm path fill 0 0 [--cels N] [--freeze] --frame 5   # motion fill, Ctrl cel steps
mmedit actor street.3mm path move 0 0 1,0,2 [--subroute | --all] [--ground] [--orient]
mmedit actor street.3mm path tweak 0 0 0,2,0 --frame 5
mmedit sound street.3mm add 0 "funny moment 1" --loop  # library sound, by name or cno
mmedit sound street.3mm add 0 "baby laugh" --frame 5 [--queue] [--volume 40]
mmedit sound street.3mm add 0 --wav hello.wav [--name "Hi"] --frame 8   # import + add
mmedit sound street.3mm add 0 "balloon creak" --actor 0 [--match] --frame 3
mmedit sound street.3mm import hello.wav [--name N] [--type effect] [--pcm]  # prints user:CNO
mmedit sound street.3mm import song.mp3   # the same; also with add --wav
mmedit sound street.3mm import song.mid [--name N]   # MIDI: stored as music
mmedit sound street.3mm volume 0 effect 40 --frame 5 [--actor 0 [--match]]
mmedit sound street.3mm del 0 effect --frame 5 [--actor 0 [--match]]
mmedit sound street.3mm list 0 --frame 5            # what the listener shows
mmedit text street.3mm add 0 "Once upon a time\nin a street" [--rect L,T,R,B] [--credits] [--frame N]
mmedit text street.3mm set 0 0 "new text" [--range A..B]   # typing; prints the box
mmedit text street.3mm format 0 0 --bold --italic --size 24 --font Arial --color 35 [--range A..B]
mmedit text street.3mm align 0 0 center [--range A..B]
mmedit text street.3mm move 0 0 20,20,300,150         # also: background 0 0 15|none,
mmedit text street.3mm hide 0 0 20                    #   kind 0 0 story|credits, show, del
mmedit paste to.3mm --from from.3mm actor 0 2 [--from-frame F] [--all] --scene 1 --frame 4 [--place X,Z]
mmedit paste to.3mm --from from.3mm path 0 2 --scene 0 --frame 3 --onto 1
mmedit paste to.3mm --from from.3mm text 0 0 --scene 0     # also: scene 3 [--scene POS]
```

`--scene`, `--frame`, `--onto` and `--place` say where to paste, before or after what is
copied; the frame copied from is `--from-frame`.

In a script, `copy WHAT ...` and `cut WHAT ...` (`actor`, `path`, `text`, `scene`, as for
`paste`) fill the session's clipboard, which stays across `open` and `new`, and `paste
[--scene S] [--frame F] [--onto ARID] [--place X,Z]` pastes it (a scene goes after the
last one by default).

Actor commands need the content. `--frame` defaults to the actor's first frame (the
scene's for `add`); `info` lists each scene's actors. Path positions are world units
(`X,Z` on the floor or `X,Y,Z`; `@N` stands N frames at a point); with `--relative`
they are offsets from where the actor is at the frame. Sounds are library sounds (by
`MSND` name or chunk number) or sounds of the movie (`user:CNO`, or their name; `info`
lists them); volumes are percent; text boxes are numbered from 0 in each scene (`info`
lists them), `\n` in their text starts a paragraph, and `--frame` defaults to the box's
first frame; `--frame` defaults to the scene's first frame, or the
actor's with `--actor`. `--freeze` keeps the cel and
`--ground` keeps the path above the floor. With the content, `scene chop` and `scene
chop-back` also cut the actors' paths.

Backgrounds are found by their `BKGD` name in the content or by chunk number. `cam` checks
the view against the scene's background in the content and is refused when the
background can't be found (or there is no content) unless `--force` is given; the player
warns about a camera the background has no `CAM` for. Each save
redraws the thumbnails of the changed scenes when the content is available, checks that
the file reads back, and writes through a temporary file. A script has one command per
line; errors name the line. Words are separated by spaces and may be quoted: inside
`"double quotes"` a backslash escapes only a following `"` or `\`, so Windows paths are
written as they are (`open "C:\Movies\My Movie.3mm"`); `'single quotes'` take everything
literally (use them for a path that ends with `\`). `#` starts a comment at the start of
a word (`a#b` is one word). Frame numbers may be negative (`scene extend 0 -5`). A script
that ends with unsaved changes, or runs `new` or `open` over them, fails unless
`--discard` is given.

## The editor app (`movie-editor`)

`apps/editor` (binary `movie-editor`) is the GUI on `mm-edit`: milestones M7a (the app shell),
M7b (actor and path tools) and M7c (text and sound). It is a Rune app through `mm-gui`
([rune.md](rune.md)).

![movie-editor](img/editor.png)

*A new movie made by `apps/editor/scripts/new-movie.json`: a scene from the Sets
panel (street level camera), Bella placed by a click on the pavement, then Crawl. Rendered
headless with `movie-editor --script apps/editor/scripts/new-movie.json --snap
docs/img/editor.png --at mark:end --size 1400x860 --scale 1`; the marks `backgrounds` and
`actors` give [editor-backgrounds.png](img/editor-backgrounds.png) and
[editor-actors.png](img/editor-actors.png). An opened sample (`movie-editor VENUS31.3MM
--seek 3:30`, scene 4): [editor-venus.png](img/editor-venus.png).*

| Part | What it does |
|---|---|
| Layout | A narrow rail at the left (`src/rail.rs`) with a labelled button for each panel of the library: Actors, Sets, Sound, Text, Camera. Its panel opens beside it, and the open panel's button closes it. In the middle the stage, with the tools and the camera view above it and the transport under it; on the right the inspector; across the bottom the timeline. The colours and sizes are in `src/look.rs` (the editor's own theme, `App::theme`: the other apps keep the shared one). Both side panels resize by dragging their inner edge (a double-click or View ▸ Reset layout restores them); the inspector hides with the button at the top right or `]`, the library with its rail button, its × or `[`; View has both. Windows up to 1100 points wide show the library over the stage, closed at first, until something is chosen in it or Escape; they shrink the inspector so the stage keeps at least 480 points. In a window up to 740 points high, or a narrow one, the rows and buttons are smaller. The panels' state is remembered: `editor.library`, `editor.inspector`, `editor.library_width` and `editor.inspector_width` in the settings file (`mm_gui::Settings`, written a second after the last change and on quit), `3dmm-rs.editor.*` in the browser's `localStorage`; `--no-prefs` (and headless runs) neither read nor write them. Every button has a tooltip with its shortcut; ? or H shows all the keys. A right-click opens a menu on an actor or the stage (Cut, Copy, Paste, Delete, Freeze, Exit stage, Record from here, or Edit text on a text box), a scene's picture (Duplicate, Move left/right, Delete) or a sound at this frame (Louder, Quieter, Delete). With no content or no scene the stage says what to do first (load the content, choose a set, open a movie). A file dropped on the window opens: a movie (asking about unsaved changes first), a WAVE, MP3 or MIDI sound (imported into the movie's sounds) or a content pack's `.zip`. |
| Hints | (`src/guide.rs`.) A new movie shows one line on what to do next, where that is done: choose a set, then its view (in the Sets panel), an actor (Actors), click where it stands (on the stage), choose what it does and press Record (by that button), drag it (on the stage). If its panel is closed, the line is on the stage with a button that opens it. It goes for good once a walk is recorded, or with its ×; an opened movie has none. |
| Top bar | The movie's name, with • while it has unsaved changes (also the window title) and whether it is saved under it; **File** (New, Open…, Samples… in a browser, Save, Save As…, Add content pack… or Content…), **Edit** (Undo and Redo named after the step (`Editor::undo_label`), Cut, Copy, Paste, Delete), **View** (the panels, Reset layout, Keyboard shortcuts); undo, redo and save; help (the keys), the inspector, **Scenes** (below) and **Preview**, which plays the movie from its first scene, or stops it. A save says *Saved NAME* (and the browser's autosave *Autosaved*) in a note over the stage. Saving redraws the changed scenes' thumbnails (`thumb::redraw_thumbnails`), checks that the bytes read back, and writes atomically (`mm_chunky::save_atomic`: a uniquely named temporary file, synced, renamed; through a symbolic link to its target, a dangling link refused; the replaced file's permissions kept, the temporary file private (0600) until it gets them, and the directory synced on Unix; a read-only file refused; long names fit the 255-byte limit; the result is a new file, so the saving user owns it and other hard links keep the old contents). Save As… adds `.3mm` to a bare name unless that file exists. A v3DMM movie (`.vmm`) opens with the expansions it carries added to the library for as long as it is open, and saves as a `.vmm` with the same header and zips, a `.3mm` name becoming `.vmm`; one whose header is damaged is refused rather than saved without them ([formats/vmm.md](formats/vmm.md)). New, Open… and closing the window ask first when there are unsaved changes (`Editor::is_modified`): Save (As…), Don't Save, Cancel; Ctrl+S answers the prompt too, and a file chosen in Open… after edits made while the dialog was up waits for the answer. |
| Transport | Under the stage: first frame, a frame back, play/pause, a frame on, last frame, the scrubber over the scene's frames, and *37 / 120* (frames are counted from the scene's first, here and on the timeline). After a recording, *Back to 1*: see *Finish with*. The camera view of this frame (*Camera 2*) is above the stage at the right; its button opens the background's views, also with an actor selected. Choosing one changes the view from this frame to the next change (`SceneCommand::Camera`, one undoable step; the view there is already is no step). The actors stay where they are: a view is only where the scene is seen from. With a background of one view the button is off and says so. While recording, the scrubber and the number are the recording's, and a red badge on the picture says who is recorded and how far that is from the frame to finish with, or the scene's end: *12 frames left*, *Last frame*, then *+3 past the end*. The first walk of a new scene, of one frame, has no end to keep to: *Now 12 frames*. The selected actor has its name over its box. |
| Scenes | (`src/scenes.rs`.) *Scene 1 / 3* by the timeline opens a list of the scenes to go to one, add one or see them all. The **Scenes** button opens their panel over the stage: their pictures (the stored `THUM` of an unchanged scene, otherwise the first frame reduced as `_UpdateThumbnail` does (`thumb::reduce`), redrawn one scene a frame after an edit; an undo redraws only the scene it touched), a click on one goes there, and for the scene at the cursor Duplicate, Move left, Move right, Background…, the transition and Delete; a right-click on a picture has Duplicate, Move and Delete too. Add scene opens the Sets panel (`bkgds.3th` `BKTH` pictures, with a filter), then that set's camera views (`CATH`); a click adds the scene after the current one (`SceneCommand::Add`). Page Up and Page Down go to the scene before and after. |
| Stage | The frame at the cursor: the document serialised (`MovieDoc::to_bytes`), loaded (`Movie::load_bytes`), played to the frame (`Player::seek`) and drawn by the player's `FrameRenderer`, so the stage shows what would be saved. The movie is rebuilt only when the document changes (a generation counter, unique across the movies opened, so nothing made for one movie, such as its sound, is taken for the next). Over it: the selected actor's box (below) and its walk (where it is each frame, a pose-less pass of the scene), clicked points, a recording's mouse trail, text box frames and handles. Play runs from the cursor to the end of the movie at the pictures' own durations, with sound (below). |
| Selection | The selected actor, prop or 3-D text has a 3-D box round it (`src/select_box.rs`), along the actor's own axes: those of `ActorFrame::root` without the template's rest orientation, so it turns, tilts and faces along the path with the actor. It is fitted to the posed triangles of every picture shown, so it grows and shrinks with the pose (an arm raised, a kick), with squash and size, while scrubbing, playing and dragging. The edges of the sides facing the camera are solid, the hidden ones thin and dashed (with the camera inside the box, all are solid); edges that run past the camera are cut at its near plane. An actor squashed flat to nothing along an axis gets a box along the world's axes. Text boxes keep their flat frame. Clicks still pick by the actor's triangles, not the box. |
| Stage tools | A segmented control above the stage (retail `MVU::SetTool`, `_MouseDown`/`_MouseDrag`/`_MouseUp`). **Select** (`toolCompose`): a press picks an actor (its posed triangles) or a text box; dragging the actor moves its path (`PathOp::Move`: from this frame, or the subroute or the whole scene as the actor panel sets; Shift the subroute), Ctrl tweaks this frame only (`PathOp::Tweak`), Alt moves up and down; the drag point follows the floor plane at the actor's height under the mouse. Near the horizon, where a pixel is a huge distance (the plane point more than 6× as far from the camera as the press), motion is mapped as retail maps all of it (`MVU::MouseToWorld`: the pixel motion along the camera's right and towards it, flattened onto the floor, × 0.02, or 0.2 while recording, × 1.1 × max(1, actor depth / 100)), and points stay within half of `WORLD_MAX`, so a drag over the horizon is kept rather than refused. **Record** (`toolRecordSameAction`): dragging records the selected actor's walk from the cursor's frame (re-recording the rest of a path from the middle): each mouse position on that plane, timed by the window clock, is a `PathInput::Mouse` sample, and while the mouse rests the tick adds a sample a frame (`kdtsFrame`, 166 ms), as retail's mouse keeps reporting, so the actor stands; the number, the scrubber and the timeline follow it. On the release the cursor is on the last frame recorded, as in the Studio: `ACTR::FRecordMove` takes the scene a frame on with each node (`FGotoFrm(Nfrm() + 1)`) and neither `FEndRecord` nor `MVU::_MouseUp` takes it back, so for the next actor go back to the frame it starts at (*Back to 1* under the stage, or B). Shift (without Ctrl) keeps the pose (`freeze`). Ctrl at the press cycles the cels while it is held (a cel every 500 ms, also with the mouse still) and Ctrl+Shift re-records, joining the old path where the drag ends (`rejoin`); Up and Down while recording raise and lower the walk (the "mouse Z" the Studio's default XZ mode maps to height: `kdwrMousePerSecond`, 100 pixels a second of the key, at the recording's scale). A click or a jitter of a pixel or two records nothing (no step, the movie stays unchanged). While dragging, the operation runs on a copy of the document at most once a frame and the stage shows the result (the actor where the recording has taken it, ~40 ms a picture in a debug build). **Points**: clicks add the points of a walk (`PathInput::Points`), "Stand 1 s" holds at the last one, Finish or Enter records. **Story Text** / **Credits**: dragging a rectangle makes a text box (`TextOp::Add`; a click makes one of the Studio's 140 × 100 size), and typing goes into it. "Respect ground" is `fmafGround`. Each gesture is one command when the mouse is released. |
| Transform tools | (`src/transform.rs`, `src/gizmo.rs`.) **Spin**, **Tip**, **Roll** (`toolRotateY`, `X`, `Z`), **Size** (`toolResize`) and **Stretch** (`toolSquashStretch`), in a row under the stage tools (in a small window, beside them) and in the actor panel's Transform section. Over the selected actor is what a drag will do. A rotation has the line the actor turns about and a ring round it with an arrow each way, the far half dimmer; the other two rings are there faintly and can be pulled as well. The line and the ring are where the actor really turns: its own axes through the point it stands on, after what it was turned before and the way its path faces (`ActorTrial::rotation_axes`). Size has a frame with a square at each corner, Stretch a knob beyond the actor's head. Handles keep a least and a largest size on the stage and stay inside the picture. Pulling a ring turns the actor with the pointer's angle round it; seen nearly edge on (less than about 14°), the point held stays under the pointer along the ring, and past its ends it goes on evenly. A corner goes with the pointer, out for larger and in for smaller; the knob out for taller and thinner (`FPull(b, 1/b, b)`), in for flatter. A drag that starts on the actor itself works as in retail (`MVU::_MouseDrag`, horizontal and vertical motion added): right and up one way, left and down the other. A press on another actor only selects it, the tool staying; the next one turns it. Amounts are whole degrees and whole percents of the actor's usual size; Shift goes by 15° and 10%. Changes are from this frame on, as retail's (`FRotateActr` with `fFromHereFwd`); Ctrl while rotating holds the turn only until the actor next moves over the floor (`aetRotH`): one that stands stays turned as long as it stands, one that walks is turned at this frame. The actor on the stage follows every move, with the amount by the pointer ("Spin 45°", "Size 120%"), and *as big as it goes* where the size (0.25 to 10) or stretch (0.25 to 4) ends: the operation so far is run on the actor as it was at the press and the picture's actor gets the root matrix that makes, so nothing is written until the release, which is one `ActorCommand` and one undo. Escape, a click's jitter, or ending where it began changes nothing, and so does a drag whose movie, scene, frame or selected actor became another one. Where an actor whose action follows the slope of its path stands on one, retail's rotation from there on puts the slope's pitch on once more, so the actor jumps; the tools and the panel's turn buttons take it off the rotation's x (`ActorTrial::rotation`, still one `Rotate`), while `mmedit actor rotate` is retail's as it is. While the movie plays the handles are away. *Reset* beside the tools (except in a small window) undoes the turns, or the size and stretch, whichever tool is out (`Normalize`). |
| Clipboard | Ctrl+C and Ctrl+X take the selected text box, else the selected actor (from this frame; Shift: everything after it, not only this entrance), else the current scene; "Copy path" in the actor panel takes only the path. Ctrl+V pastes an actor or text box at this frame, a path onto the selected actor, a scene after the current one. The clipboard is the app's own, in the browser too, and outlives Open… and New, so it pastes into another movie. A pasted actor stands at the camera's placement point; dragging it there with Select is retail's place tool (`PathOp::Place`: the whole path moves and the actor turns towards the drag). While typing in a box the keys are the text field's. |
| Timeline | (`src/timeline.rs`, `src/tracks.rs`.) A ruler with the frames' numbers, at steps that fit the zoom (whole seconds, 6 frames, where they can), over a row for the camera, one for each actor, and those of the text boxes and sounds. An actor's row says what it does (`mm_movie::scene_tracks`): the scene is played through without drawing, and each stretch of frames with one action is a span with that action's name and its frames (*Run · 1–36*): violet where the actor moves (mint for the selected one), darker where it does the action in place, quiet and hatched where it stands still or is frozen, and nothing where it is off the stage. The camera's row has a span for each view; sounds have their name and real length (a loop goes on to the scene's end or the sound that replaces it), an actor's sounds with the actor's name, and a wave its loudness; music in notes (MIDI) has none to show. Those that overlap take up to four rows. Spans are worked out once for each state of the document, so neither playing nor a redraw does it again. With many rows they get lower, then scroll under the ruler. Pressing or dragging on the rows seeks, and a press selects that row's actor or text box (a sound: goes to its start); a press on an actor's name selects it (and goes to its first frame if it isn't on the stage at the cursor), and on the name ← and → go to the next thing it does. Ctrl+wheel or − / + zoom (up to 32×; a bar under the rows moves along, as Shift+wheel does, and the view follows the playhead), Fit shows the scene again. + Frame adds one (`SceneCommand::Extend`). While recording, the playhead and the recorded actor's row (red from the frame it started at) go on with the recording, with a note of the frames left. All the rows are those the release would leave now: the scene's, the camera's, text and sounds grow with a walk past the end, and after the recording come, quieter, the rest of the old walk it goes on with (Ctrl+Shift) and the actor's later entrances; the rows have room for an eighth more than the scene (12 frames at least), and past that grow by a quarter at a time. Points shows the walk through the points clicked so far, and where it ends in the movie as it is now, the same way. Both come from the copy of the document the live picture is made of, so the movie and its history don't change before the release. |
| Finish with | (`src/finish.rs`.) What a recording of the selected actor is to finish with: where another actor stops after this frame (the end of a stretch it moves in), the scene's end, or nothing. At first it is the next stop of another actor, if there is one. It is a guide: a dashed line with a flag on the timeline, *Alexander stops at 36*, the count while recording (*15 frames left*, then *+2 past Alexander's stop*) and that actor's name with the frame over it on the stage; it changes nothing in the movie and its timing. With **Stop there** on (off at first) the recording ends at that frame by itself, though the mouse is still down: the mouse's samples up to there are recorded as one step, the same as let go at that frame; what the mouse does after is not. The choice is the editor's, not the movie's: it is kept for that actor in that scene, wherever the scene is moved. A chosen actor's stop is followed when it changes (with the cursor past it, it is that actor's next one); if the actor has none ahead any more there is nothing to finish with, and the status line says so: it never becomes another actor's. Clicked points are counted the same way but never stopped. **Back to 1** (B) goes to the frame the last recording began at, for the next actor; it is there as long as that recording is in the movie (undone, it is the one before; redone, it is back) and among the steps that can be undone, in its scene. |
| Camera changes | Where the camera's view changes its span has the view's number: a click goes to that frame; a right-click has *Change the view…* and *Remove this camera change* (also in the camera button's views at that frame, and in the Camera panel, which lists them). Removing it is choosing the view before it at its frame, for which `FChangeCamCore` stores nothing: that view goes on to the next change, and a next change to that same view goes too, being none any more. The view the scene starts with is no change, and has no mark. |
| Trim | (`src/scene_time.rs`.) **Trim scene** by the timeline shows a bar in place of its head: *Keep 1–42*, a slider, *Cut 6 frames*, Cancel and Apply trim, with what would go hatched over all the rows. The slider and the scene's end on the timeline move where, and the stage shows the last frame kept; Apply is one step, Esc or Cancel leaves the scene, as does any change of the movie meanwhile (Esc while the end is dragged only gives up the drag). The arrow beside it, and the Edit menu, act at once. **End scene here** makes this frame the scene's last (`ActorOp::Chop`): what comes after goes, the actors' paths, sounds, text boxes and camera changes, and an actor that only enters later leaves the scene. **Start scene here** makes it the first (`ActorOp::ChopBack`), with everything on it as it was. Each is one step that Undo takes back whole; at the last (first) frame the item is off, as both are without the content, which cutting the actors' paths takes. Opening Trim's menu or the Edit menu stops the movie, so the cut is at the frame seen. The handle at the scene's end on the timeline does the same by dragging: to the left the part that goes is hatched, to the right frames are added, with the frame it ends at and how many that is; nothing changes before the release, and Esc, or playing the movie, gives it up. With the keyboard (Tab to it) the arrows move it a frame at a time. Typing not committed yet is kept as a step of its own before, and the movie stops. |
| Scene inspector | With nothing selected: Duplicate, ◀ ▶ move, Delete, Background… (`SetBackground`), the transition (cycled), and collapsible sections: the camera views of the background (a click changes the view from the current frame on, as the button over the stage) and the sounds at this frame. |
| Library | Panels of the rail, the long ones with a filter: **Actors** (and props), **Sets** (backgrounds), **Sound**, **Text** (the text tools and 3-D text), **Camera** (the background's views, and the scene's camera changes: go to one, remove it). The Actors panel: |
| Actor browser | `actor.3th` (`TMTH`) and `prop.3th` (`PRTH`) pictures, and the cast: the roll call's actors not in this scene (`BRWR`). Choose one, then click the floor: the ray through the pixel (`mm_render::Camera::ray`, the inverse of `project`) meets the floor plane y = 0, where every placement point of the shipped backgrounds lies. Where the background's depth buffer (`ZBMP`) shows scenery in front of that floor point, or the ray never reaches the floor, the point below the visible surface is used instead. The result is `ActorOp::Add { place: Place::At { x, z } }` (`AddFromRollCall` for the cast). "Place at the camera's spot" uses the placement points in turn (`Place::Point`). |
| 3-D text | In the Text panel: the text (the product name to start with), ◀ ▶ font and shape, and Add 3-D text, then a click on the floor (`ActorOp::AddText`). In the actor panel of a selected 3-D text actor: the same three, shown on the stage as they change. A run of changes of one of them is one undo step, the one that a single `ActorOp::EditText` with the last values makes (`Editor::amend`); the selection follows the actor's new arid, through undo and redo too. The run ends after 1 s without a change, with another control, command, selection, scene or frame, a save, undo or redo, and when the movie plays. Text that can't be 3-D text (only spaces, over 50 characters, characters outside Windows-1252 or not in the font) stays in the field with the reason under it, the stage keeping the last good text, which the field shows again when it is left; Ctrl+Z puts that good text back first, and the next one undoes the run. The font's ◀ ▶ pass over fonts without one of the text's characters. Ctrl+Z, Ctrl+Shift+Z and Ctrl+Y in the field are the movie's undo and redo. The material is the Materials… browser's on body part set 0. `scripts/text3d.json` places one, types, undoes and redoes in the field, changes the font and shape and gives it an action. |
| Actor inspector | At the top, always there, the actor's face and name, Delete and Done; at the bottom *Finish with* and the button that records, named for the action (*Record walk*). Between them collapsible sections (the collapsed ones stay so): **Action** (next row), then Freeze/Unfreeze, Exit stage, Cut, Copy and Paste; **Transform**: the transform tools as buttons, and by one step: Turn left/right 45° about y and tilt (`Rotate`, forward), Smaller/Bigger (`Size` ×0.8, ×1.25), Reset (`Normalize`), Squash/Stretch (`MVIE::FSquashStretchActr`: `Stretch` by `brs`, `1/brs`, `brs` with `brs` 1.25 or 0.8); **Path**: the path tools, what a drag moves and Copy path; **Costume**: each body-part set's costumes (the template's `GGCM`, cycled with ◀ ▶: `Costume::Custom`); **Material**: Materials…, the generic materials of `mtrl.3th` (`MTTH`) on a chosen body part set (`Costume::Generic`); **Sounds**: the actor's sounds at this frame and Add a sound…. Exit stage is `RemoveFromStage`. Every edit is one `ActorCommand` at the cursor's frame. |
| Action | The template's actions, with a preview of the one chosen (`src/action_preview.rs`, `mm_movie::action`), as the Studio's action browser (`BRWA`). **Choosing** a row (a click; Up, Down, Home and End in the list) only previews: the movie, the undo history, the cursor and the unsaved mark don't change. The box shows the actor's own body as it is at this frame (costume, materials, 3-D letters), seen as `BRWA` shows it (the template's rest orientation turned −30°, 3-D text head on, `APE`'s light), on the panel's plain background, a cel every sixth of a second (`kdtimFrame`), silently. The camera frames all the action's cels at once, so nothing jumps or is cut off (the Studio frames only the first). Under it: a frame back, play/pause, a frame on (both around the loop), a scrubber and *Frame 3 of 12*; they are greyed for an action of one frame. **The start frame** follows the Studio's rule (`_celnStart`): paused, stepped or scrubbed, the action starts at the frame shown; while it plays, at frame 1. The line under the controls always says which (*Starts at frame 3*). **Apply**, a double-click on the row or Enter in the list puts the action on at the current frame from that cel (`ActorOp::Action`, not frozen, as `_ApplySelection`): one undoable step. The button at the panel's bottom, **Record** with the action's name, takes out the record tool for the selected actor; the press on the stage that starts the recording puts the action on first and the walk is recorded with it, one step (*Record Path*) with the same result as the two commands; until then, and after a click that records nothing, the movie is unchanged. Its button stays pressed while that tool is out, and puts it away again; with nothing chosen it records with the action the actor has, until one is chosen. Either uses the choice only for what it was made for: it is compared with the movie again at the press. The stage's own Record (R) stays `toolRecordSameAction`: the action the actor has. The action the actor has at this frame is marked *now* in the list, the header says *Now* or *Preview*, and while another is previewed the box says what the actor does now; Back lets the choice go. The choice also goes when another actor is selected (a 3-D text actor being retyped stays the same one: the box shows the new letters, through undo and redo too, and typing not yet over becomes an undo step of its own before Apply or a recording), or the cursor, an undo or another edit gives the actor another action, not with other edits and redraws. With nothing chosen the box follows the actor's action and cel. The list shows as many rows as the panel has room for (5 to 12); in a low panel the box is smaller, with Apply beside it, and in a very low one the list, of three rows, comes first. It is the Sound panel's list: one Tab stop, the same keys. While the movie plays the section stays as it is, undrawn; choosing, stepping or scrubbing pauses the movie. If an action shows nothing (no frames, or a damaged one) the box says so. With the system's reduced-motion preference a chosen action doesn't start playing by itself. A picture is drawn only when the cel, the size or the actor's looks change and the box is on screen (1 to 5 ms natively; looping takes about 70 ms of each second in headless Chromium): not for another frame or an edit that leaves the actor looking the same, and nothing is drawn or woken for when nothing plays. |
| Text panel | For the selected box: Edit text (a Rune text field over the box on the stage; Shift+Enter or Enter makes a new paragraph), the font (the four the text metrics know), size (A− A+ through the Studio's sizes), bold, italic, underline, alignment, colour (the default, drawn yellow, and studio palette colours), background, Story or Credits, Hide/Show from this frame, Delete. While typing, the style tools change the selected characters, and with only a caret the formatting of what is typed there next (`TXRG::FApplyChp`); otherwise the whole box. After a style button the field gets the keyboard back, and keys that would edit the movie (Delete, Backspace, Enter, letter shortcuts) go to the field instead while typing. Typing is committed as one "Typing" step when it ends (Esc, Done, a click outside the box, another command), after a 1.5 s pause, and before Save, Save As…, New, Open… and closing (which stop if it can't be stored; uncommitted typing counts as unsaved): the regions that changed (a Myers character diff; regions under 3 characters apart are one) are replaced by one `TypingCommand`, so the rest keeps its formatting. Characters a box can't store (outside Windows-1252, control characters) are left out of the field with a message; the rest is kept. Lone CR or LF paragraph marks from other programs are one typed line break. Hiding a box at its first frame deletes it and ends the typing. A box stored off the stage or larger than it (another program's) is fitted onto the stage when dragged. Drag a box to move it and its corners to resize it (`SetRect`). |
| Sound panel | The library's sounds by class (Effects `SFTH`, Music `SMTH`, Speech `SVTH`, named as in `sound.3th`) with a filter, and the movie's own sounds; Import… (`SoundOp::Import`: a WAVE or MP3 is a speech sound on the Speech tab, else an effect; a MIDI file is music). Each sound has a play button and its length (from its headers: `0.8 s`, `12 s`, `2:05`; a dash if unknown). Choosing a sound (click, Up/Down, Home/End) plays it, Enter plays or stops the chosen one; see *Sound*. The list is one Tab stop. Add the chosen sound at this frame to the scene (Loop: the Looper) or to the selected actor (Match motion: the Matcher), Queue (Ctrl). The listener lists the sounds at this frame (`MovieDoc::sounds_at`), as the movie's source list binds them (a pack may have another number here than in the movie), with the play button and length, Vol −/+ (eighths) and Delete. |
| Unplayable sounds | When the movie has sounds of its own that can't be played ([audio.md](audio.md#sounds-that-cant-be-played)), used or not, a row under the toolbar names them, as in the player, until it is dismissed. Edits, undo and saving don't bring it back; a sound pasted from another movie that can't be played either does. Saving keeps the sounds' data as it is. |
| Sound | Play makes the movie's sound timeline (a pose-less pass of the player, `mm_audio::TimelineBuilder`), mixes it (`Mixer`; MIDI with a SoundFont found as the player finds one) and feeds the default output through `mm_audio::Controller` following the picture's clock, as `movie-player` does; an edit made during Play remakes the timeline from the new preview. A sound played from a list (`sound_preview.rs`) uses the same output: from its start, once, at full volume (queued sounds at a frame one after another), instead of the preview before; clicking the chosen row again plays it again. The button that started it (or the list's Enter) stops it. A held arrow key plays only the sound it stops at (after 0.2 s), and decodes no other; decoding the slowest of the library's 711 sounds takes 6 ms (*clock chime hour*, 19 s; release build, desktop). Starting one pauses the movie, and playing the movie stops it. It stops when its row goes: another tab or panel, filtered away, another frame, deleted or undone, another movie or content. It changes nothing in the movie. It waits for the output and, for music, the SoundFont; its clock starts once its mixer is made, so a slow load cuts nothing off. The status line says why a sound is not played (no SoundFont, sound off), once per reason while choosing and at every press of a button. An import is chosen but not played. The output is opened on the first Play or preview, on a worker thread; `--no-audio` turns it off, `--null-audio` runs the clock only, opening no device and mixing nothing (for headless runs), and a build without the default `sound` feature (no `cpal`; CI type-checks 32-bit Linux so) has none. |

Keys: V select, R record, P points (Enter finishes), T story text, C credits text, 1 spin, 2
tip, 3 roll, 4 size, 5 stretch, A the
library's actors, N its sounds, G respect ground, Space or K play/pause, Left/Right or J/L a
frame back or on, Home/End first/last frame, B back to where the last recording began, + add a frame, PageUp/PageDown scene, Delete
deletes the selected text box or actor, Enter types in the selected box, Escape cancels a
gesture, typing, points or a tool, Ctrl+X, Ctrl+C and Ctrl+V cut, copy and paste, Up/Down
raise and lower a recording, Ctrl+Z undo, Ctrl+Y or Ctrl+Shift+Z redo, Ctrl+N new, Ctrl+O
open, Ctrl+S save, Ctrl+Shift+S save as, `[` and `]` the library and the inspector, H or ?
shows the keys. As in the player, a held key repeats the steps (frames, scenes, raising a
recording, + and undo/redo) but not the toggles (play, tools, panels, dialogs) or Delete.
In the action list Up, Down, Home and End choose an action and Enter applies it (once, however
long it is held); the other keys keep their meaning there.
The status line says what the current tool does. Command line: `movie-editor [MOVIE.3mm]
[--content DIR] [--seek SCENE:FRAME] [--no-audio | --null-audio]
[--no-prefs]`; the content comes from `--content` or `MM_CONTENT_DIR`.

![recording](img/editor-record.png)

*Recording by dragging (`scripts/record-path.json`, mark `recording`): the yellow mouse
trail and Bella running where the recording has taken her so far, with the count and the
timeline following it; after it,
[editor-path.png](img/editor-path.png) shows her walk, a dot a frame, and the actor
inspector's sections. An action previewed, stopped at its third frame, while the actor on the
stage is still at rest: [editor-action.png](img/editor-action.png) (`action-preview.json`,
mark `paused`). Bella rolled over with the mouse:
[editor-transform.png](img/editor-transform.png) (`transform.json`, mark `rolling`). The Sound panel:
[editor-sound.png](img/editor-sound.png) (`add-sound.json`); a text box being typed in and
styled: [editor-text.png](img/editor-text.png),
[editor-text-styled.png](img/editor-text-styled.png) (`type-text.json`).*

**Tests.** `cargo test -p movie-editor` (with `MM_CONTENT_DIR`) runs the editor's actions
without the GUI. `src/tests.rs`: a new movie, a scene with camera 2, two frames added, an
actor placed by a click on the floor, selected again by a click on it, its action changed,
undone and redone, saved; the file decodes with no invariant problems, plays its 3
pictures without warnings, and is byte for byte the file the same `SceneCommand`s and
`ActorCommand`s make directly (M7b's "same document as the equivalent `mmedit` script").
Others cover scene operations, play to the end, the unsaved-changes prompt, Save As…
names, undo moving between scenes, the context menus' commands (on an actor, a scene
thumbnail, the sky), and the selection box (tight round every drawn vertex at each frame
of a jump, changing size with the pose, the same size after a turn and a tilt).
`src/action_preview/tests.rs`: the action preview loops, pauses, steps and wraps, changes
nothing (the document's bytes, history, cursor and unsaved mark), draws and wakes only when
it must, lets the choice go when it should; Apply and Record from a chosen cel save
the file of the `mm-edit` commands; every cel of every action of an actor, a prop and 3-D text
is inside the picture. In a headless window ticked as the app is: it stops when it is
scrolled away, folded or hidden and goes on when it is back, the panel stays where it is
scrolled, the list's keys, no button cut off in the narrowest panel. Also a 3-D text retyped
under it, a choice gone stale, and a sound playing meanwhile. `mm-movie`'s `tests/action.rs` compares its poses and materials with
playback's in the sample movies and gives it damaged templates.
`src/select_box.rs` tests the box's geometry without content. `src/ux_tests.rs` needs no
content: the panels and their remembered layout, the library's tabs, the unsaved marker
and the notes, the inspector's sections, which held keys repeat, the timeline's zoom and
what a dropped file is. `src/scene_time/tests.rs`: trimming the end and the start
saves the bytes of the same `ActorCommand`s and undoes to the bytes before, with an actor, a
sound, a text box and a camera change in the part that goes, while playing and with typing
not committed; camera changes made and removed; the counter during a recording, a
re-recording and clicked points, the document unchanged; and in a headless window the end
dragged, given up and undone meanwhile, the camera button, the marks and the playhead.
`src/timeline/tests.rs`: the ruler's numbers at any length and zoom, the rows and their
spans, that they are kept while nothing changes, Trim scene's bar, the zoom, many rows and
the scenes' picker and panel. `src/finish/tests.rs`: what there is to finish with, the count
to it and past it, and that a recording stopped by *Stop there* is the same movie, in one
step, as one let go at that frame; the chosen stop followed or gone, and the way back through undo, redo and moved scenes. `src/rail.rs` and `src/guide.rs` test the rail in wide,
narrow and low windows and the hints up to the first walk. The spans themselves are tested
in `mm-movie` (`play/tracks.rs`, `tests/movies.rs`), on made-up scenes and the sample movies.
`src/preview_tests.rs` plays sounds from the lists into a virtual
device the test opens and pumps (no test opens a real one): once, replaced, stopped, over
by itself, waiting for the output and the SoundFont, taking turns with the movie, gone
with its row, an undone import's number used again, sound off, a slow load, a held arrow
key, the presses, the keys (Tab, Enter, Space) and the layout in a headless window, and a sound of each class of the content, with every library sound's
length against its decoded data. `src/tool_tests.rs` does the same for each new tool, through the
stage's mouse handler with timed events: recording by dragging (with the resting samples
and a re-recording from the middle), clicked points with a stand, moving and tweaking by
dragging (and a click that changes nothing), squash, stretch, a generic material and the
cast, the sound panel (filter, a looping scene effect, a motion-matched actor sound, an
import added to the scene, the listener's volume and delete), and a text box dragged,
typed in three commits, styled on the whole box and on a selection, aligned, coloured,
made credits, moved and resized by its handles and hidden, and dropped files (a sound
imported, a movie waiting for the unsaved-changes answer): each saves byte for byte the
file of the equivalent `PathCommand`s, `ActorCommand`s, `SoundCommand`s and
`TextCommand`s, which plays without warnings. `tests/headless.rs` runs the real binary
with `--script … --snap …` on `scripts/new-movie.json`, `record-path.json`,
`action-preview.json`, `add-sound.json`, `type-text.json` and `text3d.json` and checks the
movies they save (an actor with action 1; a recorded walk of more than 8 nodes; a walk
recorded with an action from its second cel; a looping scene effect and an actor sound; the
typed text, bold, 18 px, centred; the 3-D text, font and shape set in the inspector); it is
skipped when Rune finds no GPU adapter.

**Not yet** (later milestones): picking a body part on the
stage for the costume tools, sooner/later, the place drag for actors added from the
browser (it follows a paste only), an action's own sounds in its preview, recording a sound,
the scene sorter as drag and drop, and the volume as a slider.

### In a browser (M8)

The same app runs in the browser, built for `wasm32-unknown-unknown` and deployed with the
player at **<https://porty.github.io/3dmm-rs/editor/>** ([web.md](web.md)). The browser
side is `apps/editor/src/web.rs` and `mm_gui::web`; no threads (Pages sends no COOP/COEP
headers), no JSPI.

![movie-editor in headless Chromium](img/web-editor.png)

*The deployed editor in headless Chromium (CPU canvas): a new movie with a story text box
typed in place, Billy placed by a click and his walk recorded by dragging (scripted pointer
events), the actor selected at frame 5, the autosave's note over the stage. The restore
offer after a reload: [web-editor-restore.png](img/web-editor-restore.png); File ▸ Sample
movies…:
[web-editor-samples.png](img/web-editor-samples.png).*

| Part | In a browser |
|---|---|
| Content | The *Content* panel of `mm-web` (File ▸ Content…, or the stage's empty state before any is loaded): the site's original content (downloaded once, then from Cache Storage), a zip or a folder. `editor/?movie=NAME` loads the original content and opens that sample. |
| Open… | Where the browser has the File System Access API (Chromium), its open dialog, keeping the file's handle so Save writes it in place (the browser asks for permission at the first save); elsewhere `<input type="file">`. **File ▸ Samples…** lists the site's sample movies (and movies found in a loaded zip or folder). Both ask first when there are unsaved changes. |
| Save, Save As… | Save writes in place when the movie came from (or was last saved to) such a file; otherwise it is Save As. A file chosen in Open… is saved to only if it opened: one that fails to open, or whose open is cancelled at the unsaved-changes prompt, is forgotten. Save As shows the system's save dialog where there is one (`showSaveFilePicker`; the write replaces the file whole when it closes) and otherwise offers the movie as a download (`<a download>`). The movie stays unsaved (autosave record kept, leaving the page asking first) until the write is done; then the state it wrote counts as saved (`Editor::save_point`/`mark_saved_at`), so changes made during the write stay unsaved, and a New or Open waiting for the save goes ahead only if there were none. While it is being written no state counts as saved, not even the one saved before (undone to, say), as the file is about to hold another; after a failed write none does until the next save, as the file may hold anything. A file chosen in Open… during a write is not opened (the status line says to open it again); one waiting for the answer about unsaved changes opens after the write, and is read again first, so the movie's own file opens as it is then, not as it was when chosen. If the movie is replaced (New, Open) while Save As's dialog is up or before its file is made, nothing is written. Before Save replaces a file, its contents are compared (SHA-256) with what this tab last read from it or wrote to it: if another tab or program has written something else, a bar asks (Replace it, Save As…, Cancel), and until then the movie stays unsaved and its autosave record stays. Without a SHA-256 (the browser failed to make one) only the size is compared, and the file is saved all the same. The bytes are the same as on the desktop: changed scenes' thumbnails redrawn, checked to read back. Ctrl+S saves (and doesn't reach the browser's own "save page"). |
| Autosave | Each tab keeps its own record in IndexedDB (database `3dmm-rs`, key `editor-autosave:<session id>`: the movie as Save would write it, its name and the time) while there are unsaved changes: 2 s after the last change; at most 30 s after the first change the record lacks, typing included (typing that never pauses is committed for it); never mid-gesture or while playing; and at once when the page is hidden. Movies over 64 MB are not autosaved. A save (in place) deletes the tab's record. **Download:** the page can't tell whether the file was kept, so the record stays, marked *done*; a later visit deletes it once the tab is gone, unless the movie changed after the download (which unmarks it). **Tabs:** each tab holds a Web Lock named after its record, so another tab never offers or deletes it (without Web Locks, heartbeats and a closed mark tell, see [web.md](web.md)); a tab starting up offers the records of tabs that are gone (newest first, one bar at a time, each locked by the tab offering it), **Restore** (asking first if the current movie has unsaved changes; the movie opens as unsaved, goes into this tab's record, and only then is the old record deleted) or **Discard**. Records that aren't readable or are over 64 MB are offered for Discard only. Autosaving goes on while the offer is up. While there are changes the record doesn't have (or typing, or a save being written), leaving the page asks first (`beforeunload`). |
| Import… | The file input (WAVE, MP3 or MIDI), or a sound dropped on the page; the import is the same as on the desktop. A file of 256 KB or more is imported once the status line says *Importing …*; a 10-minute MP3 then stops the page for about 1.5 s. A movie or a content pack's `.zip` dropped on the page opens too. |
| Sound | The output opens on the first Play or sound preview, which is a click or key press, so the browser allows it; `mm-gui`'s `web.js` resumes it on later gestures if the browser suspends it, and the status line says *click anywhere to turn the sound on* while it waits. The site's SoundFont (32 MB, cached) is downloaded only when a movie with MIDI music or a music preview plays, and parsed on a tick of its own with playback held. |
| Layout | As on the desktop; the panels' state is kept in `localStorage` (`3dmm-rs.editor.library`, `…inspector`, `…library_width`, `…inspector_width`). |
| Keys | As on the desktop. Rune leaves browser shortcuts the app doesn't use to the browser, and while a text box is being typed in, letters go into the text, not to the tool shortcuts; when the field has lost the keyboard (a style button took it), Backspace, Delete, Enter and letters (AltGr ones too) edit the text and give the field the keyboard back. |
| Long jobs | Opening a movie, saving and parsing the SoundFont run one frame after the status line says what is happening; thumbnails are redrawn one scene a frame. Saving THEBOOK (17 scenes, 444 KB) shows no long task over 50 ms in headless Chromium; opening it ~50 ms after start-up's wasm instantiation (~150 ms). |

Verified in headless Chromium (Playwright, system Chromium) against a local site build and
the deployed site: a new movie, a scene, a story text box typed in place, an actor placed
and its walk recorded with scripted pointer events, saved as a download; the downloaded
file plays in the web player (`Open…`) with the text and the walk, and `mmedit check`
plays it natively without warnings; after one more change the page is hidden and
reloaded, and Restore brings the change back. With a stand-in for the File System Access
API: Save As writes through the handle and Ctrl+S writes the same file again. Also: a
sample from `?movie=`, Play with sound and the SoundFont, a WAV imported through the file
input, Samples… with unsaved changes (the prompt, then Don't Save). No console errors.

`scripts/web-editor-test.mjs` checks the autosave and saving in headless Chromium against a
site (local or deployed): the 30 s cap from the first change, the page-hidden autosave
starting within the event's task, two tabs (a live tab's record neither offered nor
deleted, a closed tab's offered once, Restore asking first and deleting the old record only
after the restored movie is kept), unreadable and oversized records, a file that failed to
open (or whose open was cancelled) never saved to, an in-place save keeping the record and
the leave warning until written, the state saved before not counting as saved meanwhile nor
any after a failed write, and a movie replaced while its file is being written (`saverace`),
a movie replaced before that, whose file then isn't given to the new one (`replaced`), the
movie's own file opened while a save is asked about or written, or after another program
wrote it, and an unrelated file of the same name (`reopen`), two tabs saving one file
(`conflict`), the file chosen in Open… read once, let go when that fails, and the changes
made meanwhile asked about (`reading`), a browser that can't make a SHA-256 (`digest`;
these five with real files, of the browser's private file system), and downloads (record
kept, marked done, deleted by a later visit). Without Web Locks: heartbeats telling live tabs, a tab closed (marked
closed) offered by a tab opened right after, records from the future offered and deleted
only on Discard, a heartbeat that can't be written keeping the leave warning on, and a
recent record of a tab gone without `pagehide` offered by the second look 3 minutes later. Its `preview` check plays sounds from the
Sound panel and looks at what reaches WebAudio: the button and the row, replaced, stopped,
over by themselves, music fetching the SoundFont, and the movie unchanged and playing its
own sound after. `mp3` chooses an `.mp3` in the Sound panel and drops a song of 10 minutes on
the page.
`text3d`: a 3-D text actor typed in the inspector changes on the stage with every key, the
field keeping the keyboard, one undo and redo for the run, and blank text refused. That the
stage draws the letters, and not only names them, is told by its picture: the same text
typed again gives the same picture, another text another one. `action`: an action previewed,
applied and undone, and its box drawing new letters (told the same way). `time`: the
camera button, its mark gone to and removed, the scene's end dragged both ways and given up
with Esc, *End scene here* with its undo, and the counter and frames left following a
recording. `tracks`: the rail; a new movie by its hints up to a recorded run; a second actor
recorded with *Stop there*, the mouse held past that frame, and undone; spans pressed; Trim
scene cancelled and applied; the scenes' panel and list; and a window of 900×600.
`transform`: an actor spun and made larger with the mouse, the picture changing while it is
held, given up with Esc, and each undone in one step.
`empty`: the first card holds its buttons. The site has one edition's content and the editor no choice
of edition, so a change of content under an open movie is tested natively
(`another_content_is_heard_at_once`, `another_content_is_drawn_at_once`).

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

M3 adds these tests (they need `MM_CONTENT_DIR`; the sample ones also `MM_MOVIES_DIR`):

| Test | Checks |
|---|---|
| `tests/actors.rs` | A new movie with an actor and a prop: every operation (add, action, both costume kinds, both rotations, size, squash, freeze, unfreeze, normalize, leaving and entering the stage, deleting forward, renaming, deleting, bringing in from the roll call, chopping) undoes and redoes to the same bytes and keeps the invariants; the result decodes and plays without warnings, reopens to the same bytes, and rewrites to the same movie; failing operations change nothing. |
| `tests/actor_samples.rs` | Placement yaws against the samples (above). Rebuilding placed sample actors from the operations their events record: 7 of the 12 single-node actors whose events these operations can express come out byte for byte, data order included (placing, action, costumes, size, squash, leaving the stage, the terminating events `FDelete` leaves); the others were made by tools not ported yet (a recording that stayed on one point leaves `Freeze 0` where the port's `FSetActionCore` leaves `Freeze 1`). Edits on the first two actors of a scene of every sample (209 edits): each undoes and redoes by bytes, adds no invariant problems, and the movie decodes, reopens unchanged, plays with no new warnings, and undoes back to the original file. |
| `apps/edit/tests/cli.rs` | A script making a movie with two actors and most operations: it decodes, plays 35 pictures without warnings, and equals the movie made by the same one-shot `mmedit actor` commands. Bad actor edits leave the file alone. |

`BONGO.3MM` itself breaks an invariant: its actor has one `Freeze` out of route order
(retail wrote it so). Edits are checked for new problems only.

M4 adds these tests:

| Test | Checks |
|---|---|
| `tests/path_samples.rs` | Recorded sample actors (one subroute; 95 with several nodes and 48 that stood on one point) rebuilt by recording, with the input worked out from their stored nodes: for each node a smoothed motion that `BrsDiv`/`BrsMul` take exactly to the next node, the raw motion that smooths to it, resting motions for the frames stood, and a press wherever an `Actn` shows the user pressed again (going on from the end, or re-recording over a path when the `Actn` comes before the frame's `Freeze`). Since M10, the 12 that were cut back (a first node away from the origin: `DeleteBackCore`) are rebuilt from a made-up beginning (from the origin, a node a frame with the cels' steps, as many frames as the cel the cut left counts, the last three straight along the orientation the cut left in the `Add`) and chopped back where they start. An input is found for 131 of the 143, and 120 paths come out byte for byte (`PATH`; 4 of them cut back; before M10, 99 of 135, the rebuild then keeping the first variant tried rather than the one whose path matches); of the 43 whose other events only use ported operations, 26 have the same `GGAE` too, data order included (14 standing on one point). The others were recorded with another action than the one they have now, re-recorded with rejoining (the old nodes the join deleted can't be told from the file), or have events of tools not ported. Path edits on two actors of a scene of every sample (187: re-recording from a frame through two points, moving from a frame, moving the subroute, tweaking, re-recording with rejoin, placing with orientation, and chopping the scene back): each undoes and redoes by bytes and adds no invariant problems; the movies decode, reopen unchanged, play with no new warnings and undo back to the original files. |
| `tests/paths.rs` | A new movie: recording through clicked points (a node a frame, each `dwr` the step, the stand, the end events, the scene and cursor at the end), deterministically; re-recording from a frame at a node and between two nodes (a node inserted where the actor is); moving in the three scopes with the ground; tweaking; a recording in place from mouse samples (`Freeze 0`, `Step 0`, and the end after as many frames as it rested); failures change nothing. Every edit undoes and redoes by bytes, and the movie plays without warnings. |
| `tests/edit_robustness.rs` | 3-D text from the roll call (`GRAVEYRD.3MM` saves after the original is deleted; `VENUS31.3MM`'s stale tags), corrupt reference counts and arids, events off the route, placing at the origin, dense and late-timed mouse input, points within a step, a failed costume change outside the history. |
| `apps/edit/tests/cli.rs` | A script recording, moving, tweaking, re-recording and recording from mouse samples plays without warnings and equals the same one-shot `mmedit actor path` commands; bad path edits leave the file alone. |

M6 adds these tests:

| Test | Checks |
|---|---|
| `tests/texts.rs` (no files) | Every operation on a new movie: a new box as `FInsTbox` makes it, typing, each kind of formatting, alignment, typing at the end taking the last character's formatting, background, move, type, hide and show, delete and hiding at the first frame; each undoes and redoes by bytes; the saved text reads back as edited and in the fresh form; refused edits (too small, off the stage, outside Windows-1252, a range past the end, a size out of range, no such box) and edits that change nothing record nothing. |
| `tests/text_samples.rs` | 142 of the samples' 175 text boxes are stored in the fresh form (the font arguments' `onn` aside: the saving machine's font number, written as 0). All 45 scenes whose boxes all are (138 boxes) rebuilt by the operations, each box made new with the width it was made with, moved, typed, formatted, aligned, coloured and hidden at its end: every saved file is byte for byte the original's with the scene rewritten (start events' `nfrm`, uninitialised in retail, as 0). Text edits on a scene of every sample with text boxes (176) undo and redo by bytes; the movies decode, reopen unchanged, read back the edited text, lay out, play with no new warnings and undo back to the original files. |
| `apps/edit/tests/cli.rs` | A script making a story box and a credits box with formatting, alignment, a move, a background, retyping, hiding and a deleted box plays without warnings and equals the same one-shot `mmedit text` commands; bad text edits leave the file alone. |

M5 adds these tests (the sample ones need `MM_MOVIES_DIR` and `MM_CONTENT_DIR`):

| Test | Checks |
|---|---|
| `tests/sounds.rs` | The conversion (22 kHz 16-bit stereo to 11 kHz 8-bit mono, 11 kHz 8-bit mono unchanged, smaller playable files kept, refusals with reasons); imports saved as `MSND`/`WAVE` with retail's numbers, chids and names, reopened unchanged, purged when unused, undone. With the content: scene music, effects, queueing, replacing, volume and delete; actor sounds plain, queued and motion-matched, volume and delete; imported sounds on the scene and the actor. Every step undoes and redoes by bytes; the movie plays without warnings, and the imported sound's cues decode in `mm-audio` to exactly the converted samples. |
| `tests/sound_samples.rs` | Every scene sound event of the samples (281 in 118 scenes, with queued sounds and user sounds) rebuilt by `SoundOp::Add` among the scene's other frame events: all 118 files byte for byte the same as the original's with the scene rewritten (library chids as the encoder writes them). Every actor sound event (376 on 143 actors) rebuilt on the actor without its sounds: 117 actors come out the same, 23 more up to the order of events at one route location and user sounds' chids (history: the sound was added before the frame's other events, or the chid was taken in the working file), and 3 were added to paths changed afterwards. Sound edits on a scene of every sample (183) undo and redo by bytes, add no invariant problems, and the movies decode, reopen unchanged, play with no new warnings and undo back to the original files. |
| `apps/edit/tests/cli.rs` | A script with library and imported scene and actor sounds, queueing, volume, a motion-matched sound deleted and a wait-for-sound pause plays 30 pictures without warnings and equals the same one-shot `mmedit sound` commands; bad sound edits (MIDI on an actor, unknown sound, nothing to delete, volume over 100%, an effect added as music, a MIDI file) leave the file alone. |

M10 adds these 3-D text tests (`MM_CONTENT_DIR`; the sample ones also `MM_MOVIES_DIR`):

| Test | Checks |
|---|---|
| `tests/text3d.rs` | A new actor in each of the ten shapes, with and without a material: the events `Add` makes (a meter up), the lowest free `TMPL` numbers, the roll call (name, `cactRef` 1, prop and 3-D text flags); the saved `TMPL` and `TDT ` bytes; reopened unchanged and rewritten to the same movie; changing text and font (a new arid and entry, the old entry at 0 dropped on save, the old template collected), a material only (same arid), only spaces (deleted); a copied scene sharing the template. Every step undoes and redoes by bytes and keeps the invariants; the movies play without warnings. Refused: only spaces, 51 characters, shape 10, a character outside Windows-1252, a missing font, a non-font, a non-material. On the samples: all 61 3-D text templates made again from their text, shape and font: the `TDT ` chunks byte for byte (23 also in `TAG.pcrf`, retail's pointer), the `TMPL`s for 59 (the other two have `swPad` 0x4C), every one accepted as the easel would; 51 text changes (the first 3-D text actor of every scene that has one) undo and redo by bytes, play with no new warnings and undo back to the original files; the 7 sample text actors placed and edited only at their first frame, made again by `AddText` (moved up or down as the place tool's drag leaves them) and the same operations: 5 byte for byte (the other two were recordings that stayed on one point, M3's `Freeze 0`). |
| `apps/edit/tests/text3d_cli.rs` | A script adding, changing and moving 3-D text plays without warnings, has the roll call `FChangeActrTdt` leaves, and equals the same one-shot `mmedit actor text3d` commands; bad edits leave the file alone; blank text deletes. |
| `apps/editor` `text3d_panel` | A session through the panel's handlers (place, material, change text and shape) saves the same bytes as the `mm-edit` commands. Every key typed is on the stage, and the run is one step with the bytes of one `EditText`; pauses, other controls, selection, frame, scene, playing, saving, undo and deleting end it; back at the first text there is no step and nothing unsaved; blank, too long and unsupported text; the caret; undo of a save made in the middle; events, sounds and the material kept; a slow movie's picture waits for the typing to stop. `live_timing` (ignored; `MM_LIVE_MOVIES`) measures a change. |
| `crates/mm-edit/tests/ops.rs` | `amend`: any run of commands amended equals its last command, by bytes and by history; when a step closes; saves while one is open; the history's limit. |
| `crates/mm-edit/tests/packs.rs` | Packs made of copies of the retail content under one product number: every way to bring the wrong one in is refused with both names and no byte changed, the movie's own pack under another number, retail content and same-movie copies are taken; titles a movie can't hold; a movie with a Unicode source list; numbers the source list doesn't give; names that differ in the case of accented letters; one `ActorEnv` for two movies that bind a number differently or have backgrounds of their own; and, for random edits with all of these, that after every accepted edit the movie can be written. |
| `crates/mm-edit/tests/baseline.rs` | Every sample movie and a new one, edited by a fixed script of 60 steps (about 1,000 edits in all) with retail content, saves to the bytes commit 109b509 saved (hashes in `baseline.txt`, made by the same test there). With `MM_MOVIES_DIR` set, a movie of the list that is missing or doesn't open fails it. |
| `crates/mm-movie/tests/movies.rs` | `Movie::load_after` gives the movie `load_bytes` gives, after the same movie and after any other, and (`MM_TEST_ISOS`, both discs) after the same movie with the other edition's sounds and fonts. `tests/synthetic.rs` checks that nothing is shared between two libraries, or across a `layer_product`, with made-up content. |

M10 adds these path and clipboard tests (`MM_CONTENT_DIR`; the sample ones also
`MM_MOVIES_DIR`):

| Test | Checks |
|---|---|
| `tests/rerecord.rs` | On a recorded walk: re-recording from frame 2 with rejoin (the old start and end kept, one end node, the detour sideways, fewer nodes than old plus new, the actor walking on after the recording); re-recording from the end (`BUG1961`: the subroute ends there); a motion fill (the path unchanged) and Ctrl held three cel steps (the cel three on); the place tool's orientation (the yaw turning towards the drag, the move shortened, refused after the entry frame); chopping back in the middle of the walk (the scene, the actor's first frame and its position there) and at its end (one node). Every step undoes and redoes by bytes, keeps the invariants and plays without warnings. |
| `tests/clipboard.rs` | In a movie: an actor copied from frame 3 and pasted at frame 5 (the name "Copy of", the same steps, as long as the rest of the walk), copied whole and pasted again ("Copy of" once), its path pasted onto the copy (the same shape from there, the end freeze), refused without an actor, a text box (at 177,78, from the frame, the text), cuts of an actor (off stage), a text box (hidden), a scene, and a scene pasted as a duplicate. Into another movie: an actor with an imported sound (the sound comes along, the event names it), a 3-D text actor (a new template with the text), a whole scene (arids above the movie's `_aridLim`, which grows, the cast in the roll call, the sound again). Every sample's first scene and its first actor pasted into a new movie (23 scenes, 17 actors on the 24 samples). An actor with two user sounds pasted into another movie and its own (a chid each, both there once reopened); paths of fewer than two points refused; SPACE.3MM's scene 3 (music of a deleted sound) cut and pasted into another movie with that `MSND`, and an actor whose sound was deleted pasted with it (the event and the `MSND` without data, as retail does) and with its other sound; pastes into the same movie after undo and a new import, 3-D text or actor at the same numbers (a new sound, template, arid). Every paste and cut undoes and redoes by bytes, keeps the invariants, reopens to the same bytes and plays without warnings. |
| `tests/path_samples.rs` | The cut-back rebuild and the sample edits above. |
| `apps/edit/tests/cli.rs` | A script re-recording with `--rejoin`, a motion fill, copying and pasting an actor, a path and a text box, cutting, copying a scene into a new movie, placing with `--orient` and chopping back across actors; both files play without warnings; `mmedit paste` from one file into another (the "Copy of" entry), and a path with nothing to go onto refused; `mmedit paste` with where to paste after what is copied (`--from-frame`, `--place`, `--onto`), and SPACE.3MM's scene 3 into a new movie. |
| `apps/editor` `tool_tests` | Ctrl+Shift re-recording, Ctrl cel cycling with the mouse still, Up raising a recording; Ctrl+C/Ctrl+V of an actor, its place drag, Copy path pasted onto it, Ctrl+X, a scene copied and pasted: each session saves the same bytes as the `mm-edit` commands. |

## Limits

- Retail's real numbering depends on the order in which the user visited the scenes.
  Retail also rewrites the scene open at Save even when it is unchanged. The model here is
  one cycle per dirty scene, in index order.
- `ACTF.nfrmLast` of an actor no command changed comes from the decoded actor; edited
  actors get it from `_FComputeLifetime` when the edit made the lifetime dirty. An old
  40-byte `ACTF` would be written with `knfrmInvalid`. None of the samples has one.
- Retail updates events' `nfrm` whenever it plays an actor, so the stored values of
  events after the last frame the user visited can be stale. An operation here plays the
  actor only to its frame, so the same holds.
- Not ported yet: sooner/later (`FSoonerLater`). The clipboard is the app's: other
  programs don't see it, and retail's clipboard formats (`ACLP`, `TCLP` are in-memory
  objects, never written) have no file form to match.
- A clip pasted into the movie it came from uses its sounds and templates while they are
  unchanged; one pasted after that movie was saved and reopened brings copies (a reopened file is another
  `MovieDoc`). Pasted sounds and 3-D text are written as new chunks, as imports are.
- 3-D text: the easel's preview, its rotate button and Transmogrify (a random shape, font
  and material) are not offered; the material of a new 3-D text actor is chosen once it
  is on stage (the same `Cost` event). `AEVCOST.cmid` of a material, uninitialised in
  retail, is written as 0. Retail places a new 3-D text actor by dragging it
  (`StartPlaceActor`); here a click places it and a drag of the Select tool moves it.
- Text: an edited box is saved in the fresh form, while retail keeps the MPEs its edit
  history left (two retail boxes in the samples have such leftovers); sub- and
  superscript and character background colours (not in the Studio's UI) are kept but
  can't be set.
- Sounds: WAVE and MP3 imports are MS ADPCM as retail's (8-bit PCM with `--pcm`) and MIDI files
  import as `MIDS` (M10); both play in retail ([retail-testing.md](retail-testing.md)).
  A pause for a click never ends in retail's Studio (the stage is covered while playing;
  only Stop ends it), and no shipped movie has one. `_FAddAevDefMm` passes `FSetSndCore` its arguments shifted
  (`fQueue = vlm`, `vlm = sty`, `sty = 1`); the port passes them as meant. No shipped
  action has motion-match sounds (`GLMS`), so neither ever adds an event.
- A recording's input is world motion; turning mouse pixels into it
  (`MVU::MouseToWorld`) is the UI's business.
- The placement point cycle (`GetActorPlacePoint`) is session state in retail; here the
  caller chooses the point. Library sounds' `AEVSND.chid` (uninitialised stack in retail)
  is written as 0.
- Thumbnails are redrawn only by `thumb::redraw_thumbnails` (with the content); without
  it a dirty scene keeps its stored thumbnail, and a new scene gets a blank one.
- Retail writes a new scene at once (`FInsScenCore` calls `SCEN::FWrite`) and again when
  the user leaves it, so its chunk numbers depend on the session; here it is written once,
  in its save cycle.
- `MVIE::FAddScen` reuses the current scene instead of adding one when it is empty
  (`FIsEmpty`); `add_scene` always adds.
- The source list is the file's own. Retail writes the session's merged list
  (`TAGM::PgstSource`).
- A movie can't use two packs with the same product number (`sources.rs`). Tags are not
  renumbered yet: adding, choosing or pasting content (actors, props, sounds, backgrounds
  and their default sounds, materials, 3-D fonts, whole scenes) whose number the movie's
  source list gives to another pack is refused with both names, and nothing changes. That
  is so even when the movie's own pack is not in the library. The way round it is to give
  one pack another number in its `products.tsv`; movies find a pack by its name, so the
  ones made with it still work. Two titles are the same pack when they share a long or
  short name, or when one product of the library goes by both, names compared without
  regard to case as Windows compares them (`mm_content::same_name`: `ÉTÉ` is `été`);
  3D Movie Maker's own number 2 is the same in every edition. A movie can also use a
  number its source list doesn't give, which means the library's pack of that number: a
  pasted scene or actor that names another pack under it is refused too, as its name would
  change what the movie's own content is.
- Content of a pack whose title a movie can't hold (Windows-1252, at most 255 characters)
  is refused in the same way, also when only the text or shape of a 3-D text in its font is
  changed. `SourceList::register` is the one way into the list, and checks. A movie title,
  scene name or actor name of more than 255 characters is refused as well. A movie that came with a Unicode source list keeps it: the
  list is written in Unicode again (`encode::sources`), which retail translates when it
  reads a `GST`.
- A sound an action brings with it (`_FAddAevDefMm`) from a product the movie can't list
  is left out, as retail leaves out one it can't read.
- Only little-endian (Windows) output, as everywhere in the editor.
- Retail opens, plays and saves what `mmedit` writes (milestone M9,
  [retail-testing.md](retail-testing.md)); what it saves back differs only in the title
  (retail names a movie after its file) and the session's source list.
