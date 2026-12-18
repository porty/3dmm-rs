# Movies (`.3mm`)

A movie is a Kauai chunky file ([chunky.md](chunky.md)) written by the movie engine
(`SRC/ENGINE/MOVIE.CPP`, `SCENE.CPP`, `ACTRSAVE.CPP`, `TBOX.CPP`, `MSND.CPP`, `TDT.CPP`;
structures in `INC/ACTOR.H`, `INC/SCENE.H`, `INC/MOVIE.H`, `INC/TBOX.H`, `INC/MSND.H`,
`INC/TDT.H`; rich text in `kauai/SRC/RTXT.CPP`/`RTXT.H`). `crates/mm-movie` decodes all of it
(`MovieFile`), resolves what it refers to (`Movie`) and plays it (`Player`, see
[../playback.md](../playback.md)). `mmmovie info` / `dump --json` print it. A v3DMM
movie (`.vmm`) is such a file behind a header and the zips of the expansions it carries:
see [vmm.md](vmm.md).

Every structure starts with `bo`/`osk` and is read in its own byte order. Types are as in
[models.md](models.md): `BRS` is 16.16 fixed point, `BRA` a 16-bit angle (0x10000 = a full
turn), `BMAT34` twelve `BRS`. `bool` is a 4-byte Kauai `bool` (`typedef int`), `long` and
`CHID` 4 bytes. A `TAG` on file is 16 bytes: `sid` (i32), `pcrf` (4 bytes, a run-time
pointer, garbage on file), `ctg`, `cno`.

## The chunk tree

```
MVIE (MFP)                       chunk name = movie title
 +--GST  chid 0                  roll call: actor name + MACTR
 +--GST  chid 1                  source titles: product name + sid (kchidGstSource)
 +--SCEN chid 0, 1, 2, ...       scenes in order (SCENH); chunk name = scene name
 |   +--THUM chid 0              thumbnail, an MBMP (144x81, see images.md)
 |   +--GGFR chid 0              frame events: GG of SEV + variable part
 |   +--GGST chid 1              start events: GG of SEV + variable part
 |   +--ACTR chid n              actor (ACTF); n is what the AddActr start event names
 |   |   +--PATH chid 0          route: GL of RPT
 |   |   +--GGAE chid 0          events: GG of AEV + variable part
 |   |   +--TMPL chid 0          3-D text only: TMPLF; chunk name = the text
 |   |       +--TDT  chid 0      TDTF
 |   +--TBOX chid n              text box (TBOXH)
 |   |   +--RTXT chid 0          rich text (RDOP + font name)
 |   |       +--TEXT chid 0      osk + characters
 |   |       +--GLMP chid 0      GL of MPE (formatting)
 |   |       +--AGPA chid 0      AG of formatting arguments (font names), if any
 |   +--MSND chid c              user sounds used in this scene, by the chid the
 |                               sound events name (the same chunks as below)
 +--MSND chid c                  user sounds (imported or recorded): MSNDF
     +--WAVE / MIDS chid 0       the data
```

`MVIE::PmvieNew` uses the first `MVIE` chunk. Scenes are the `SCEN` children with chids
0, 1, 2, … up to the first missing chid (that count is `_cscen`); reordering scenes changes
chids (`MVIE::_MoveChids`). The background is **not** a child: it is a tag in the start
events and lives in the content library (`bkgds.3cn`).

### `MFP` (`MVIE`, 8 bytes, `kbomMfp = 0x55000000`)

| Off | Type | Field | Notes |
|-----|------|-------|-------|
| 0 | i16 | bo | |
| 2 | i16 | osk | |
| 4 | i16 | dver.swCur | `kcvnCur` = 2 |
| 6 | i16 | dver.swBack | `kcvnBack` = 2; files with swCur < `kcvnMin` (1) are refused |

### Roll call (`GST` chid 0): extra data `MACTR` (28 bytes, `kbomMactr`)

| Off | Type | Field | Notes |
|-----|------|-------|-------|
| 0 | i32 | arid | actor id, unique in the movie |
| 4 | i32 | cactRef | number of scenes the actor appears in |
| 8 | u32 | grfbrws | browser flags (prop, 3-D text) |
| 12 | TAG | tagTmpl | the template |

The string is the actor's name (shown in the roll call browser).

### Source titles (`GST` chid 1)

Extra data is the `sid` (i32) of the product named by the string
(`TAGM::FMergeGstSource`), used for "please insert the CD" prompts.

## Scenes

### `SCENH` (`SCEN`, exactly 16 bytes, `kbomScenh = 0x5FC00000`)

| Off | Type | Field | Notes |
|-----|------|-------|-------|
| 0 | i16 | bo | |
| 2 | i16 | osk | |
| 4 | i32 | nfrmLast | last frame |
| 8 | i32 | nfrmFirst | first frame. Frame numbers are arbitrary integers (scenes start at 0, 1, 11, ...); a scene has `nfrmLast - nfrmFirst + 1` frames |
| 12 | i32 | trans | transition played when this scene **ends** (`TRANS`, below); new scenes get `transDissolve` |

`TRANS` (`INC/SOCUTIL.H`): -1 `transNil`, 0 `transCut`, 1 `transFadeToBlack`,
2 `transFadeToWhite`, 3 `transDissolve`, 4 `transBlack`.

### Scene events: `SEV` (GG fixed part, 8 bytes, `kbomSev = 0xF0000000`)

| Off | Type | Field | Notes |
|-----|------|-------|-------|
| 0 | i32 | nfrm | frame of the event (frame events, in ascending order); garbage in start events |
| 4 | i32 | sevt | type |

| sevt | Name | List | Variable part |
|------|------|------|---------------|
| 0 | `sevtAddActr` | start | `CHID` of the `ACTR` child |
| 1 | `sevtPlaySnd` | frame | `SSE` + `TAGC[ctagc]` |
| 2 | `sevtAddTbox` | start | `CHID` of the `TBOX` child |
| 3 | `sevtChngCamera` | both | `long icam`: camera view index (start events give the initial view, which is otherwise 0) |
| 4 | `sevtSetBkgd` | start | `TAG` of the `BKGD` |
| 5 | `sevtPause` | frame | `SEVP {long wit; long dts}` |

`SSE` (`kbomSse = 0xFF000000`): `vlm` (i32, 0x10000 = full volume), `sty` (i32, sound type),
`fLoop` (bool), `ctagc` (i32), followed by `ctagc` × `TAGC {CHID chid; TAG tag}` (20 bytes).
The first sound replaces what the scene's channel plays; the others are queued after it
(`SSE::PlayAllSounds`). A tag with `sid` 0 is a user sound: the MSND is the scene's child
with that chid (`MVIE::FResolveSndTag`), not the tag's `cno`.

`WIT` (`INC/SCENE.H`): 0 none, 1 until click, 2 until the sounds end, 3 for `dts` clock
ticks (1/60 s; not offered by the studio's UI).

Start events run when the scene is opened (`SCEN::FPlayStartEvents`), in order: actors and
text boxes are added in this order, which is also their draw/z order for text boxes.

## Actors

### `ACTF` (`ACTR`, 44 bytes; 40 in old files without `nfrmLast`; `kbomActf = 0x5FFC0000 | kbomTag`)

| Off | Type | Field | Notes |
|-----|------|-------|-------|
| 0 | i16 | bo | |
| 2 | i16 | osk | |
| 4 | XYZ | dxyzFullRte | translation of the whole route |
| 16 | i32 | arid | |
| 20 | i32 | nfrmFirst | first frame on stage |
| 24 | i32 | nfrmLast | last frame (`knfrmInvalid` = `klwMax` if not computed). Editing raises it without recomputing (`ACTR::_FAddDoAev`), so it can be later than what the events give |
| 28 | TAG | tagTmpl | the template; `sid` 0 = 3-D text, whose template is the `TMPL` child (its `cno` in the tag may be stale after an import, `ACTR::_FReadActor`) |

### Route: `PATH`, GL of `RPT` (16 bytes, `kbomRpt = 0xFF000000`)

| Off | Type | Field | Notes |
|-----|------|-------|-------|
| 0 | XYZ | xyz | node position (actor space; add `dxyzFullRte` and the subroute translation) |
| 12 | BRS | dwr | distance to the next node; 0 on the last node of each subroute |

A route is a concatenation of subroutes, each started by an `Add` event. Nodes are where
the actor was in each frame while its path was recorded, so a recorded walk has one node per
cel step.

### Events: `GGAE`, GG of `AEV` (20 bytes, `kbomAev = 0xFF000000`) + variable part

| Off | Type | Field | Notes |
|-----|------|-------|-------|
| 0 | i32 | aet | event type |
| 4 | i32 | nfrm | frame number when last played. Recomputed during playback, except that `Add` events are executed **by frame** |
| 8 | i32 | rtel.irpt | route location: preceding node |
| 12 | BRS | rtel.dwrOffset | distance past the node |
| 16 | i32 | rtel.dnfrm | frames spent at this location (stationary segments) |

Events are sorted by route location (`RTEL` compares `irpt`, then `dwrOffset`, then `dnfrm`).

| aet | Name | Variable part | Effect |
|-----|------|---------------|--------|
| 0 | `aetAdd` | `AEVADD` (20): `dxr, dyr, dzr` (BRS) subroute translation; `xa, ya, za` (BRA) orientation of a single-point subroute; 2 bytes padding | enter the stage, default costume, start a subroute |
| 1 | `aetActn` | `AEVACTN` (8): `anid`, `celn` | change action, starting at cel `celn`; the actor is shown at this event's location |
| 2 | `aetCost` | `AEVCOST` (28): `ibset`, `cmid`, `fCmtl` (bool), `TAG tag` | costume: custom material `cmid` of the template (applied to the set the CMTL names), or the generic `MTRL` `tag` on set `ibset` (accessory models stay) |
| 3 | `aetRotF` | `BMAT34` | rotation from here on; path orientation is applied on top |
| 4 | `aetPull` | `AEVPULL` (12): x, y, z scale | squash/stretch (does not change the step) |
| 5 | `aetSize` | BRS | uniform size; also scales the step size |
| 6 | `aetSnd` | `AEVSND` (44): `fLoop`, `fQueue` (bools), `vlm`, `celn` (-1 = not motion matched, else the cel the sound plays on), `sty`, `fNoSound` (bool), `chid` (user sounds), `TAG tag` | sound |
| 7 | `aetMove` | XYZ | translate the rest of the subroute (cumulative) |
| 8 | `aetFreeze` | i32 | stop (1) / resume (0) cel advancement |
| 9 | `aetTweak` | XYZ | display position for this route location (absolute) |
| 10 | `aetStep` | BRS | step size per frame; `kdwrNil` (-1.0) = the template cels' own step, 0 = stand still |
| 11 | `aetRem` | none | leave the stage |
| 12 | `aetRotH` | `BMAT34` | rotation held until the actor next moves over the floor (its x or z changes), no path orientation |

Every subroute is created as `Add`, `Actn`, `Freeze`, `Step` at its first node and ends with
`Step 0` and `Freeze 1` at its last.

### 3-D text: `TMPL` + `TDT `

The `TMPL` child holds a `TMPLF` ([models.md](models.md): rest orientation and flags) and
its chunk name is the text (Windows-1252; an empty text is a space). `TDTF` (`TDT `,
`kbomTdtf`): `bo`, `osk`, `tdts` (i32 shape), `TAG tagTdf` (the 3-D font, `tdfs.3cn`).
Everything else is generated (`TDT::_FInitLists`, `_PactnBuild`): one body part per
character, all children of the root and in body part set 0; the model of part `ich` is the
font's `BMDL` with chid = the character code; the default costume is a solid material
(palette 15, 15 shades); 16 actions (`tda*`: rest, letters rotate X/Y/Z, swing X/Y/Z, pulse,
word rotate X/Y/Z, wave, reveal, walk, hop, stretch) of 1, 12 or 24 cels, all static with Y
path rotation, step 5.0 (walk: 1.0), whose matrices come from the shape (`tdts*`: normal,
arch, circle Y, large middle, arch negative, arch Z, circle Z, vertical, grow right, grow
left) and character widths (`TDT::_Pglbmat34Build`, `_ApplyShape`, `_ApplyAction`).
`crates/mm-movie/src/tdt.rs` builds an `mm_model::ActorTemplate` from that; its shapes and
actions match `TDT.CPP` case by case (compared for M10), computed in `f32` rather than
BRender's fixed point and sine table. New and changed 3-D text templates are written by
`mm_edit::text3d` ([edit.md](../edit.md#actor-operations)).

## Text boxes

### `TBOXH` (`TBOX`, 36 bytes, `kbomTboxh`)

| Off | Type | Field | Notes |
|-----|------|-------|-------|
| 0 | i16 | bo | |
| 2 | i16 | osk | |
| 4 | i32 | nfrmFirst | first frame shown |
| 8 | i32 | nfrmMax | first frame **not** shown; `klwMax` = to the end of the scene |
| 12 | i32 | xpLeft | stage pixels (544x306) |
| 16 | i32 | xpRight | |
| 20 | i32 | ypTop | |
| 24 | i32 | ypBottom | |
| 28 | CHID | chid | of the `RTXT` child (always 0) |
| 32 | bool | fStory | story box; otherwise a *credits* box, which scrolls on its first frame until its text fits (`TBOX::FNeedToScroll`) |

The border is 5 px (`kdzpBorderTbox`); text is indented 9 px (`kdxpIndentTxtg`,
`kdzpInch / 8`) left and right.

### Rich text (`RTXT`, `kauai/SRC/RTXT.CPP` `TXRD::_FReadChunk`)

`RDOP` (`kbomRdop = 0x5FC00000`): `bo`, `oskFont` (i16), `dxpDef` (i32), `dypFont` (i32,
default size, 4..256), `lwAcrBack` (document background `ACR`), then an `STN` (osk + `ST`)
with the default font name (usually "Comic Sans MS").

`TEXT`: an `osk` (i16) then the characters, one byte each (Windows-1252 / Mac Roman) or two
(UTF-16), by osk. Paragraphs end with `\r` (CR LF in practice).

`GLMP`: GL of `MPE {u32 spcp; i32 lw}` sorted by `spcp = sprm << 24 | cp`. A property
applies from its cp until the next `MPE` of the same sprm. The value is relative to the
default (0 is always the default):

| sprm | Property | `lw` |
|------|----------|------|
| 1 `sprmStyle` | style, offset, size | byte 0: `grfont` (1 bold, 2 italic, 4 underline, 8 boxed); byte 1: signed baseline offset; high word: size added to `dypFont` |
| 2 `sprmFont` | font | 1-based index into `AGPA`, whose entries are `onn` (i32), `osk` (i16), `STN` font name |
| 3 `sprmForeColor` | text colour | `ACR` minus `kacrBlack` |
| 4 `sprmBackColor` | background | `ACR` minus `kacrClear` |
| 128 `sprmHorz` | paragraph | byte 3 `jc` (0 left, 1 right, 2 centre), byte 2 `nd` (indent kind), low word `dxpTab` delta |
| 129 `sprmVert` | line spacing | high word: `numLine` delta (/256), low word: `dypExtraLine` |
| 130 `sprmAfter` | spacing after | high word: `numAfter` delta, low word: `dypExtraAfter` |
| ≥ 192 | objects | (not used by 3DMM) |

`ACR` (`kauai/SRC/GFX.H`): high byte 0x01 = RGB in the low 3 bytes, 0xFE = palette index in
the low byte (3DMM's text colours), `0xFFFFFFFF` clear, `0xFF000000` invert. A text box
*shows* black text (the default, no sprm 3) in yellow: `TBXG::_FetchChp` replaces
`kacrBlack` with `kacrYellow` when drawing, so the decoded colour stays black and
`CharProps::shown_fore` gives the drawn one (City Tour's captions are yellow in the real
engine).

Fonts are created with `lfHeight = -dypFont` (`kauai/SRC/GFXWIN.CPP`), so the size is the em
height in pixels, and a line is `tmHeight + tmExternalLeading` tall.

## Sounds

### `MSNDF` (`MSND`, 16 bytes; `kbomMsndf = 0x5FC00000`)

| Off | Type | Field | Notes |
|-----|------|-------|-------|
| 0 | i16 | bo | |
| 2 | i16 | osk | |
| 4 | i32 | sty | 2 sound effect, 3 speech, 4 music (MIDI) |
| 8 | i32 | vlmDefault | |
| 12 | bool | fInvalid | deleted; has no child |

The chunk name is the sound's name. The child with chid 0 is the data: `WAVE`, a RIFF WAVE
file (PCM, or MS ADPCM at 11 or 22 kHz in the library; GSM 6.10 or MP3 in some users' movies), or `MIDS`, a Kauai MIDI stream. An
`MSND` without a child is "no sound" (silence that stops the channel). Library sounds are in
`snds.3cn`; user sounds are stored in the movie, as children of `MVIE` and of every scene
that uses them.

A `MIDS` stream (`kauai/SRC/MIDI.CPP`, `MSTP::FGetEvent`) is a sequence of (delta time in
**milliseconds** as a MIDI variable-length number, event) with running status: tempo was
applied when it was compiled from a standard MIDI file (`MIDS::PmidsReadNative`). Channel
messages have their usual 1 or 2 data bytes; `F0`/`F7` sysex and `FF` meta events carry a
variable-length size and are skipped.

## Content references

| Tag | Resolved in |
|-----|-------------|
| background (`sevtSetBkgd`) | the product with that sid (`bkgds.3cn`); a background stored in the movie is not loadable, by 3DMM either |
| actor template (`ACTF`, roll call) | the product, or for sid 0 the actor's `TMPL` child (3-D text) |
| 3-D font (`TDTF`) | the product (`tdfs.3cn`) |
| costume `MTRL` (`AEVCOST` with `fCmtl` false) | the product (`mtrls.3cn`) or, for sid 0, the movie |
| sounds (`SSE`, `AEVSND`) | the product (`snds.3cn`), or for sid 0 the scene's `MSND` child with the event's chid |

## Encoding

`mm_movie::encode` writes every structure the decoder reads, laid out the way 3DMM 1.0
writes it (`SCEN::FWrite`, `ACTR::FWrite`, `TBOX::FWrite`, `TXRD::FSaveToChunk`,
`MVIE::FAutoSave`, `TDT::FWrite`). Each function takes the decoded type and returns a chunk
payload; `Format::RETAIL` (little endian, `osk 0x0303`) is what retail writes.

| Function | Chunk | Notes |
|---|---|---|
| `movie_header` | `MVIE` (`MFP`) | `MovieHeader::RETAIL` is `dver 2/2`. |
| `roll_call`, `sources` | `GST` chid 0 / 1 of `MVIE` | Extra data `MACTR` (28 bytes) / `sid` (4 bytes). |
| `scene_header`, `scene_events`, `scene` | `SCEN`, `GGFR`, `GGST` | `Wait::raw` writes the `dts` each pause was read with (the Studio stores 0 except for `witForTime`). |
| `actor_header`, `route`, `actor_events`, `actor` | `ACTR`, `PATH`, `GGAE` | Always the 44-byte `ACTF`; a missing `nfrmLast` is `knfrmInvalid`. `AEVADD` is 20 bytes with 2 zero padding bytes. |
| `template_header`, `tdt_header` | `TMPL` (3-D text), `TDT ` | `TMPLF.swPad` is written as decoded. |
| `text_box_header`, `text_box`, `RichTextRecord` | `TBOX`, `RTXT`, `TEXT`, `GLMP`, `AGPA` | `TBOXH.chid` is 0. See below for the rich text. |
| `sound_header` | `MSND` (`MSNDF`, 16 bytes) | |
| `tag` | any `TAG` | `pcrf = 0`. |

Booleans are written as 1 and 0, as `fTrue`/`fFalse`. Group helpers in `mm_chunky::group`
do the GL/GG/GST framing. A GG's data area is in insertion order (`GG::FInsert`): freshly
built groups (`Layout::Index`) have it in index order, as `SCEN::FWrite`'s temporary GGs do,
but an actor's `GGAE` is the live group and keeps the order of its edit history (154 of the
336 `GGAE`s in the samples; every `GGFR`/`GGST` is in index order). Readers don't care; `stored_layout` recovers a stored
group's order so that it can be written back byte for byte.

**Rich text.** The decoded `RichText` resolves properties into runs. Kauai stores a
*property map*: `MPE {sprm << 24 | cp, lw}` entries sorted by `spcp`, each giving a value
from a character on, plus an `AGPA` of font arguments with reference counts. Different edit
histories store the same display differently, so `RichTextRecord` keeps the stored form
exactly (`load`/`parse`/`encode`), and `RichTextRecord::from_rich_text` builds what Kauai
stores for a freshly typed document: an MPE wherever a property changes, none for default
values at cp 0, the character properties set back to their defaults at the text length
(the document's final paragraph mark, which is not saved, keeps the default properties),
paragraph properties at each paragraph's first character, and one font argument per
non-default font with `cact = sprmFont << 24 | uses`. 142 of the 175 text boxes in the
samples are stored exactly in that form; 31 of the others are in the 3DMMForever fixture
(`textbox-acid.3mm`, which writes its own MPEs) and two retail ones keep MPEs left over from
editing (an `lw = 0` MPE that changes nothing).

**Bytes that carry no meaning.** The codec test (`tests/codec_symmetry.rs`, all 24 distinct
sample movies) encodes every decoded chunk again and compares it with the stored bytes. It
skips exactly these bytes, which the encoder writes as zero:

| Bytes | Why they differ | In the samples |
|---|---|---|
| `TAG.pcrf` (in `ACTF`, `MACTR`, `AEVCOST`, `AEVSND`, `SSE`'s `TAGC`s, `sevtSetBkgd`, `TDTF`) | A run-time `PCRF` pointer, copied to disk with the rest of the tag. | 1 382 of 7 776 bytes non-zero |
| The last 2 bytes of `AEVADD` | Struct padding after `za`, never initialised. | 413 of 826 non-zero |
| Padding of GG entries to 4 bytes | `GG::FInsert` does not clear it. | 6 bytes, all zero |
| `ACTF.tagTmpl.cno` of a 3-D text actor | Stale after an import; `ACTR::_FReadActor` reads the `TMPL` child instead and retail writes the child's number back, as the encoder does. | 1 actor (`SPACE.3MM`) |

Start events' `SEV.nfrm` is uninitialised in retail too, but `SceneEvent::frame` keeps the
stored value, so those bytes compare equal; new start events use 0. The rich-text font
argument's `onn` (a run-time font number, remapped by name on load) is kept by
`RichTextRecord` and written as 0 by `from_rich_text`. Everything else, including every
boolean, `sty`, `SEVP.dts`, `TBOXH.chid`, the GST string areas and the `AGPA`s, matches byte
for byte. Then the test rebuilds each movie entirely from the encoders
(`encode::rebuild_from_decoded`: fresh group layouts, canonical rich text) and decodes it
again; the result equals the original decode. Thumbnails (`THUM`, 132) and sound data
(`WAVE`, 42) are not interpreted by `mm-movie` and are copied as they are.

Proptest round trips (`encode::tests`) cover every event variant in both byte orders, groups
in any data order, routes, stored rich text with free font slots and shuffled layouts, and
whole synthetic movies written with the encoders. The `codec` fuzz target checks that any
input that decodes rebuilds to the same decode and that its stored rich text writes back
unchanged.

**Fixed point.** Editing (milestone M3/M4) recomputes route distances with `BR_LENGTH3`
and divides with `BrsDiv`. `mm_math::brfixed` ports BRender's x86 routines bit for bit:
`BrFixedMul`/`Div`/`DivR`/`MulDiv`/`Rcp`/`Sqr*`, `_Sqrt64` and `BrFixedLength2/3/4` (the
64-bit sum of squares and the shift-and-subtract root in 32-bit registers, which stops being
the true root only above a length of about 8 192 units), and 3DMM's `BrsDiv`. Where x86
would fault on `idiv` the result saturates. `mm_movie::fixed` (playback) agrees with it.

## What the decoder reports

`MovieFile::parse` checks every size the engine checks (`SCENH` 16, `ACTF` 44/40, `TBOXH`
36, `MSNDF` ≤ 16, GG fixed parts 8/20, `RPT` 16, `MPE` 8). A malformed actor, text box or
event is skipped with a `Warning`; a malformed scene is skipped. Unknown event types are
kept as `Unknown` with their bytes. All 24 distinct sample movies in the reference trees
decode without warnings (`cargo test -p mm-movie --test movies`).

Not decoded: the scene thumbnail is located (`SceneFile::thumbnail`) but drawing it is left
to `mm_image::Mbmp`; `MIDS` is measured, not converted (`mmmovie` writes it out as a
standard MIDI file); custom textures imported into a movie (an `MTRL`/`TMAP` stored with
sid 0) are resolved but none of the samples has one; whole custom actor templates stored in
a movie (not produced by 3DMM) load through `ActorTemplate::load` if present.

## Corrections to 3DMMVibes `docs/movie.md`

The Go notes in `3DMMVibes/docs/movie.md` have these errors:

- `RPT.dwr` is the distance from the node to the next node, not a "distance weight", and
  `kdwrNil` has nothing to do with it (it is the "use the cel's step" value of `aetStep`).
- `TRANS` has no `transFade`; the values are `transNil` -1, `transCut` 0,
  `transFadeToBlack` 1, `transFadeToWhite` 2, `transDissolve` 3, `transBlack` 4, and the
  transition belongs to the scene it *ends*.
- A `BKGD` is never a child of `SCEN`; the background is a tag in the `GGST` start events
  (`sevtSetBkgd`). `GGST` also holds `sevtAddActr` / `sevtAddTbox` (by child chid) and the
  initial camera; `GGFR` holds sounds, camera changes and pauses (not background switches).
- The `SEV` fixed part is 8 bytes (`nfrm`, `sevt`), and the `AEV.nfrm` of non-`Add` events
  is recomputed during playback; only `Add` events execute by frame number.
- `MSND` chunks are user sounds; a scene uses them as its own children by chid. They are not
  "movie-level sounds" played by the movie.
- `TBOX` → `RTXT` uses `TBOXH.chid` (0); `RTXT` also has an `AGPA` child (font names), and
  `RTXT` itself holds an `RDOP` header and the default font name. `fStory` false means a
  credits (scrolling) box.
- In the supporting chunk table, `GLPI` is the body part parent list and `GLBS` the body
  part set list (not "palette info" and "billboard"); `BDS ` is a background's default
  sound, not a skeleton.
- `TAG.pcrf` is not 0 on disk; it is whatever pointer was in memory and must be ignored.
- `AEVADD` is 20 bytes: three `BRS` and three 16-bit `BRA` plus 2 bytes of padding.
- Playback (not part of that document, but of the Go player next to it, `go/actor.go`
  `ActorStateAtFrame`, `go/render_movie.go`): 3DMM plays at 6 frames a second (`kfps`,
  `INC/SOCDEF.H`), not 12 (the Go default `--framerate`), which is why actions looked twice
  as fast. Actors also do not jump to the location of their last event: they move along the
  route by the cel's step size every frame, events run when the actor reaches them, and
  Action/Step events pull the displayed location back to theirs. See
  [../playback.md](../playback.md).
