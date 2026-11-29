# Movie editing: `mm-edit`

`mm-edit` holds a movie being edited and saves it the way 3D Movie Maker 1.0 saves. It is
milestone M1 of the [editor design](editor-design.md): the working document, the
retail-order rewrite and the semantic diff. Commands, undo and the editing operations come
with M2 and later. The crate does no I/O and builds for wasm32. Source references are to
`Microsoft-3D-Movie-Maker/` (`SRC/ENGINE`, `kauai/SRC`).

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

A synthetic movie built with the encoders (`tests/common`) checks the details without
sample files: the cno of each new chunk, the creation-order tail of the index, kept unknown
children, `GGAE` data order and stored rich text, MTRL garbage collection, roll-call
cleaning, the sound purge, title-only saves, and that rewriting the last scene twice is a
fixed point.

## Limits of M1

- Retail's real numbering depends on the order in which the user visited the scenes.
  Retail also rewrites the scene open at Save even when it is unchanged. The model here is
  one cycle per dirty scene, in index order.
- `ACTF.nfrmLast` comes from the decoded actor. Retail recomputes it when the lifetime is
  dirty (`_FComputeLifetime`, which also rewrites every event's `nfrm`). That arrives with
  the actor edits in M3. An old 40-byte `ACTF` would be written with `knfrmInvalid`. None of
  the samples has one.
- A dirty scene's thumbnail is the stored one. Redrawing it (`_UpdateThumbnail`) is M2.
- The source list is the file's own. Retail writes the session's merged list
  (`TAGM::PgstSource`).
- Only little-endian (Windows) output, as everywhere in the editor.
