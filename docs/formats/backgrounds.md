# Backgrounds: BKGD, CAM, GLLT, BDS

A 3D Movie Maker background ("scene setting") is a set of pre-rendered camera views. Each
view is an 8-bit picture plus a 16-bit Z buffer. Live actors are rendered by BRender on top
of the picture and depth-tested against the Z buffer. Each background also carries the
lights used for actors, a default sound, and part of the screen palette. The format is
implemented by `crates/mm-bkgd`. Sources: `SRC/ENGINE/BKGD.CPP`, `INC/BKGD.H`,
`BREN/BWLD.CPP`, and `BREN/INC/*.H` for BRender types. All shipped backgrounds are in
`bkgds.3cn` (12 backgrounds, 188 views). Their browser thumbnails are in `bkgds.3th`.

## Chunk graph (`BKGD.CPP` header comment, `BKGD::_FInit`, `BKGD::FSetCamera`)

```
BKGD  (loner, named e.g. "MY-Street Background")
 ├── BDS  chid 0   default sound (required in practice, see below)
 ├── GLLT chid 0   GL of LITE (required)
 ├── GLCR chid 0   palette entries from bIndexBase (required in practice)
 ├── CAM  chid 0   camera view 0
 │    ├── MBMP chid 0   picture
 │    └── ZBMP chid 0   Z buffer
 ├── CAM  chid 1
 └── …
```

`BKGD::_Ccam` counts CAM children with chids 0, 1, 2, … and stops at the first gap, so
views must have contiguous chids. The four chid-0 children differ only by tag (Kauai looks
children up by `(chid, ctg)`). `BKGD::FAddTagsToTagl` / `FCacheToHD` cache the BKGD, its
BDS, GLLT, GLCR and **only camera 0**. The other views stay on CD until used.
`BKGD::_FInit` can do without the BDS and the GLCR, but `FAddTagsToTagl` fails without
any of the four, and retail 1.0 then gives up on a movie using that background with **no
message** (seen under Wine, [retail-testing.md](../retail-testing.md)). So a background
needs a BDS even with no default sound: one whose tag has `ksidInvalid`, which
`SCEN::FSetBkgdCore` skips (what `mm-bkgd` writes).

## Records

All fixed-point values are BRender `br_scalar`s in 16.16 (`BRS`). Angles are `br_angle`
(`BRA`): an unsigned 16-bit fraction of a turn. See `crates/mm-math`.

### `BKGDF` (the BKGD chunk, exactly 8 bytes)

| Off | Type | Field |
|---|---|---|
| 0 | i16 | bo |
| 2 | i16 | osk |
| 4 | u8 | `bIndexBase`: first palette index the GLCR replaces (10 in all shipped data) |
| 5 | u8 | `bPad` (garbage: 0x5C in all shipped data) |
| 6 | i16 | `swPad` (garbage: 0x77F8 in all shipped data) |

### `BDS` default sound (exactly 28 bytes)

`bo, osk, vlm: i32, fLoop: i32, tagSnd: TAG`. A `TAG` (`INC/TAGMAN.H`) is
`sid: i32, pcrf: 4 bytes (a stale pointer), ctg, cno`. Shipped backgrounds point at `MSND`
chunks in content source 2 (`snds.3cn`) with full volume (0x10000) and looping on.
Without a BDS, `_bds.tagSnd.sid = ksidInvalid`; a BDS with `sid = ksidInvalid` (−1)
means the same and keeps `FAddTagsToTagl` working (see above).

### `GLLT` lights: a GL of `LITE` (56 bytes each)

| Off | Type | Field |
|---|---|---|
| 0 | `br_matrix34` | `bmat34`: the light actor's transform (`BR_TRANSFORM_MATRIX34`) |
| 48 | BRS | `rIntensity`: becomes `br_light.attenuation_c` |
| 52 | i32 | `lt`: `br_light.type` (`BR_LIGHT_POINT` 0, `DIRECT` 1, `SPOT` 2, plus `BR_LIGHT_VIEW` 4) |

`BKGD::_SetupLights` makes every light white (`kbrcLight = BR_COLOUR_RGB(255,255,255)`).
The lights are turned on with the first `FSetCamera` and shared by every view. BRender
lights shine down their local −Z axis, so the direction is `-row 2` of the matrix
(`Light::direction`). The shipped backgrounds have one or two direct lights each (22 in
total), all with intensity 1.0.

### `CAM` camera view (76 bytes + 12 per extra placement point)

| Off | Type | Field |
|---|---|---|
| 0 | i16 | bo |
| 2 | i16 | osk |
| 4 | BRS | `zrHither` (near plane; 1.0 in all but one shipped view, which uses ≈0.1) |
| 8 | BRS | `zrYon` (far plane; 5000.0) |
| 12 | BRA | `aFov`: BRender `field_of_view` (16°–89° in shipped data) |
| 14 | i16 | `swPad` (garbage: 0x4E5F in all shipped views) |
| 16 | 3 × BRS | `apos`: default actor placement point |
| 28 | `br_matrix34` | `bmat34Cam`: camera model-to-world matrix |
| 76 | n × 3 × BRS | `rgapos`: further placement points |

`FSetCamera` rejects chunks shorter than 76 bytes and chunks whose extra size is not a
multiple of 12. For a big-endian file it swaps the shorts and longs with `kbomCam`, then
the matrix and the APOS array as longs. (`kbomCam` cannot describe the whole struct.)
It then:

- finds the CAM's `MBMP` and `ZBMP` (chid 0) and hands them to `BWLD::FSetBackground`;
- sets the camera with `BWLD::SetCamera(&bmat34Cam, zrHither, zrYon, aFov)`. BWLD's camera
  is `BR_CAMERA_PERSPECTIVE` with `aspect = 544 / 306` (the `_rcView` size,
  `kdxpWorkspace × kdypWorkspace`);
- records the camera position (`bmat34Cam.m[3]`). It also builds a "mouse matrix" for
  dragging actors: a Y rotation by the yaw from `BrMatrix34ToEuler(BR_EULER_YXY_R)`
  (`a + c`), then the camera translation;
- loads the placement points. `GetActorPlacePoint` hands out `apos`, then each `rgapos` in
  turn, then wraps around.

Of the 188 shipped CAM chunks, 184 have one extra placement point and 4 have two. Every
shipped placement point is on the floor plane y = 0, which is where the editor drags
actors. The first one projects near the bottom middle of the picture (x ≈ 272, y ≈
250–300 of 306); the second is to one side.

## Pictures and depth

The picture is an `MBMP` and the depth an `ZBMP` ([images.md](images.md)). In every
shipped view both are 544×306. The MBMP's rectangle is `(-544, -306, 0, 0)`, i.e. its
reference point is the bottom-right corner. `BWLD::FSetBackground` draws it with
`GNV::DrawMbmp(pmbmp, 0, 0)`, which aligns the rectangle's top-left with the buffer's
top-left. In the "half" display modes the picture is drawn full size and reduced, and the
ZBMP is squeezed column- and/or row-wise.

The pictures use only indices 10..=245, the range the GLCR covers (see below). Each depth
word is BRender's Z-buffer value `floor(32768·(A − B/d))` for the distance `d` along the
view axis, with `A` and `B` from the camera's hither and yon planes, and 0xFFFF where the
pre-render drew nothing; `crates/mm-bkgd/tests/real_data.rs` checks all 20,236 distinct
shipped words against it. In `bkgds.3cn` the `MBMP`, `ZBMP` and `GLLT` are KCD2-packed;
the `BKGD`, `CAM`, `BDS` and `GLCR` are stored raw.

## Palette

The screen palette while a background is shown is the studio palette (`SOCPAL.BMP`,
`GLCR` 0x20001) with the background's GLCR copied in at `bIndexBase`. The copy happens in
`MVIE::DoTrans`. All shipped GLCRs have 236 entries, so they replace indices 10..=245.
Indices 10..=155 are the range shared with actors, props, materials and thumbnails. They
match the studio palette in every background except index 12. The per-background colours
are in 156..=245. See [images.md](images.md#where-the-palette-comes-from) for the evidence.
Some shipped GLCR entries have a nonzero fourth (unused) byte, e.g. 0x77 in
MY-Street's entry 190: stale bytes of the tool that wrote them, kept by our decoder so the
chunk writes back unchanged.

## Thumbnails (`bkgds.3th`)

The scene browser and the camera strip read these (`BCL::_FAddGokdToThd`):

```
BKTH cno  (loner)   TFC {bo, osk, ctg 'BKGD', cno}: the background
 ├── GOKD chid 0     the first view's GOKD (shared with CATH chid 0)
 ├── CATH chid i     TFC {bo, osk, ctg 'CAM ', chid i}: view i
 │    └── GOKD chid 0     52 bytes, the same in every actor, prop and view thumbnail
 │         └── MBMP chid 0x10000   128×72, indices 10..=155 only
 └── …
```

## Tools

- `mmbkgd list | info NAME | render NAME [--cam N] [--depth] -o out.png | export-all -o dir |
  palette [NAME] -o swatch.png`. `NAME` is a case-insensitive substring of the chunk name,
  or a chunk number. The file defaults to `$MM_CONTENT_DIR/bkgds.3cn`.
- `mmbkgd import ROOM.glb --pack DIR` makes a background from a glTF scene and
  `mmbkgd pack DIR [--remove NAME]` lists or removes them ([import.md](../import.md#rooms)).
- `bkgd-viewer`: a GUI with all backgrounds in a sidebar, camera stepping (◀ ▶ /
  Left/Right), a depth toggle (D) and a palette swatch (P).

![bkgd-viewer](../img/bkgd-viewer.png)

*`bkgd-viewer --snap docs/img/bkgd-viewer.png --size 1400x760 --scale 1 --scene interior`*

## Writing

`mm_bkgd::build` writes backgrounds: a `NewBackground` holds every record in decoded form
(header, default sound, lights, palette, and per view its `CAM` record, `MBMP` and
`ZBMP`), and `NewBackground::write` lays out the chunk graph above (children take the
next free numbers of their tags, `CAM` chids are contiguous). `CameraRecord::from_fields` builds
a `CAM` from BRender's fields (camera matrix, hither, yon, vertical field of view,
placement points), rounding to the nearest 16.16 and `br_angle`; new records get the
shipped padding bytes. The room importer ([import.md](../import.md#rooms)) uses it.

## Verification

`crates/mm-bkgd/tests/real_data.rs` loads all 12 backgrounds. Every BKGD, BDS, GLLT and
CAM record re-serializes byte-exactly. All 188 views decode, and each picture's size
matches its depth buffer. `backgrounds_rebuild_byte_for_byte` decodes each background
into a `NewBackground` and writes it again: all 612 chunks are identical to the shipped
ones (each `CAM` rebuilt from its float fields, each `MBMP` re-encoded from its pixels,
each `ZBMP` from its words), packed as shipped.
