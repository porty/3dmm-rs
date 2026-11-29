# Images: palettes, MBMP, TMAP and ZBMP

3D Movie Maker draws everything in 8-bit colour. Pictures are palette indices, and one
256-colour palette is active on screen at a time. This document covers the image chunks as
implemented by `crates/mm-image`. References are to the original source in
`Microsoft-3D-Movie-Maker` (`kauai/SRC`, `BREN`, `SRC`, `INC`). The container format and the
`bo`/`osk` conventions are described in [chunky.md](chunky.md).

| Tag | Used for | Rust type |
|-----|----------|-----------|
| `GLCR` | colour tables (studio palette, background palettes) | `ColorTable`, `Palette` |
| `MBMP` | masked RLE bitmaps: background pictures, thumbnails, UI art | `Mbmp` |
| `MASK` | the same format, normally with `fMask` set (hit-test shapes) | `Mbmp` |
| `TMAP` | BRender pixel maps used as textures | `Tmap` |
| `ZBMP` | 16-bit Z buffers of pre-rendered backgrounds | `Zbmp` |

## Where the palette comes from

The palette is the part the earlier Go reimplementation got wrong. Its own comments say the
palette it used was "probably not the right one". It used a grey ramp or the first `GLCR` it
found. The original code works like this:

1. **Studio palette.** `STDIO::_FOpenStudio` (`SRC/STUDIO/STUDIO.CPP` ~L227) searches every
   open content file for `GLCR` `kidPalette` (0x20001, `INC/STDIODEF.H`) and keeps it as
   `_pglclr`. The studio script switches the screen to it with a palette transition:
   `Transition(kgftDissolve, 0, kTransitionTime, Transparent, kidPalette)`
   (`SRC/STUDIO/STUDIO.CHT:117`). The chunk is compiled by
   `PALETTECHUNK("Palette", kidPalette, "studio\bmp\socpal.bmp")` (`STUDIO.CHT:125`, macro
   in `INC/KIDGS.CHH`). `CHCM::_ParseBodyPalette` reads the BMP's 256 `RGBQUAD`s into a GL of
   `CLR`. `SRC/STUDIO/BMP/SOCPAL.BMP` ships in the MIT source dump, and we embed its colour
   table as `Palette::studio()`. The compiled studio `.chk` files are not part of our content
   copy. Other palettes exist but don't apply to studio content:
   - `SOCPAL2.BMP` (`kidResPal`, `HELPCTRL.CHT`).
   - The splash palette `homelogo.bmp` (`kcnoGlcrInit`, `UTEST.CHT`, set by
     `APP::_FDisplayHomeLogo`).
   - The "building" (lobby, ticket booth) palettes in `SRC/BUILDING/PALETTE.CHT`, selected
     by `SETPALETTE` in those scripts. UI art in those `.chk` files needs its own palette.
2. **Background palettes.** A `BKGD` may have a `GLCR` child (chid 0). `BKGD::_FInit`
   reads it, with `bIndexBase` from `BKGDF`. `BKGD::FGetPalette` returns both.
   `MVIE::DoTrans` (`SRC/ENGINE/MOVIE.CPP` ~L5640) takes the current system palette, copies
   the background's colours over it starting at `iclrMin = bIndexBase`, and installs the
   result (`SetActiveColors`, or the `Dissolve` palette fades). So the screen palette while
   a scene plays is **studio palette ⊕ background GLCR at `bIndexBase`**. In mm-bkgd this
   is `Background::screen_palette(&Palette::studio())`.

Measured on the shipped `bkgds.3cn`:

- All 12 backgrounds have `bIndexBase = 10` and a 236-entry GLCR, so they replace
  indices 10..=245. Indices 0..=9 and 246..=255 stay as in the studio palette, which there
  equal the Windows static colours except entries 8, 9 and 246.
- In every background GLCR, entries for indices 10..=155 equal SOCPAL, except index 12.
  This is the **shared range**. Indices 156..=245 are per-background (90 colours).
- The thumbnails in `*.3th` files and the textures in `mtrls.3cn` use only indices in
  10..=155. That is why one palette serves the browsers and every background.
- The background pictures (`MBMP` under `CAM`) use 10..=245.
- Actor textures in `tmpls.3cn`: 821 of 1,604 TMAPs contain a few texels outside 10..=155,
  usually well under 1% of their pixels. In the original these show whatever the current
  background has at that index. This is a quirk of the original data, not a decoding error.

### `GLCR` / `CLR` layout

A GLCR is a `GL` ([chunky.md](chunky.md#groups-groupsh-groupscpp-groups2cpp)) with 4-byte
entries. Each entry is a Kauai `CLR` (`kauai/SRC/GFX.H`): `bBlue, bGreen, bRed, bZero`,
which is the Windows `RGBQUAD` layout. A big-endian file stores each CLR as a byte-swapped
long, i.e. `zero, red, green, blue` (`BKGD::_FInit` calls `SwapBytesRglw`). The fourth byte
is not always zero in shipped data. Values 1 and 119 occur, so `Clr::zero` is kept for exact
round trips.

## MBMP: masked bitmaps (`kauai/SRC/MBMP.H`, `MBMP.CPP`, `MBMPGUI.CPP`)

```
MBMPH (28 bytes)
  0  i16  bo
  2  i16  osk
  4  u8   fMask      non-zero: opaque pixels are not stored; they all draw as bFill
  5  u8   bFill
  6  i16  swReserved must be 0
  8  RC   rc         i32 xpLeft, ypTop, xpRight, ypBottom, relative to the reference point
 24  i32  cb         total chunk size; must equal the chunk length
28   i16  rgcb[rc.Dyp()]   byte length of each row's data (swapped by bo)
...  rows
```

Each row is a sequence of groups: a transparent-run count byte, then an opaque-run count
byte, then (unless `fMask`) that many pixel bytes. A row may end after a transparent count
(decoders stop when the row's bytes run out), but the encoder never writes one. Empty rows
have length 0. An empty `rc` (`RC::FEmpty`) means a 28-byte chunk with no rows.

**Reference point.** `rc` is relative to the reference point given at build time
(`_FInit` ends with `rc.Offset(-xpRef, -ypRef)`). `MBMP::Draw(…, xpRef, ypRef)` places the
reference point. `GNV::DrawMbmp(pmbmp, xp, yp)` (`GFX.CPP`) instead places the
*top-left* of `rc` at `(xp, yp)`. All background pictures have `rc = (-544, -306, 0, 0)`,
so their reference point is the bottom-right corner. `BWLD::FSetBackground` draws them
with `DrawMbmp(pmbmp, 0, 0)`, top-left aligned.

**Validation.** `PmbmpRead` checks `bo`, `swReserved == 0`, `cb ==` chunk size, and that
the row table fits. Debug builds also walk every row: the row lengths must sum to the
remaining bytes, no run may overrun its row, and the summed run widths must not exceed
`rc.Dxp()`. `Mbmp::parse` always performs all of these checks. It also caps the size
(`image::MAX_PIXELS`, 16,384 per side) before allocating.

**Encoding** (`MBMP::_FInit`, ported literally in `Mbmp::from_image`):

- Crop to the bounding box of the opaque pixels.
- Scan each row left to right, emitting alternating transparent/opaque run counts. A run
  is cut at 255 (`kbMax`), which can produce zero-length runs: for example 300 opaque
  pixels encode as `0, 255, <255 px>, 0, 45, <45 px>`.
- A row never ends with a transparent run.
- Rows without opaque pixels get length 0. Leading and trailing empty rows are cropped
  away.

The source of `bTransparent` is a key colour (`PmbmpReadNative`). We take per-pixel opacity
from `IndexedImage::opaque`, which `with_color_key` builds.

## TMAP: textures (`BREN/INC/TMAP.H`, `BREN/TMAP.CPP`)

```
TMAPF (20 bytes)
  0  i16 bo           4  i16 cbRow (row_bytes)   6  u8 type (BR_PMT_*)   7  u8 grftmap (BR_PMF_*)
  8  i16 xpLeft (base_x)   10 i16 ypTop (base_y)   12 i16 dxp (width)   14 i16 dyp (height)
 16  i16 xpOrigin   18 i16 ypOrigin
 20  cbRow × dyp pixel bytes
```

`kbomTmapf = 0x54555000` swaps every field except the two bytes `type`/`grftmap`. The
fields copy straight into a BRender `br_pixelmap` (`BREN/INC/PIXELMAP.H`). `PtmapRead`
swaps whenever `bo != kboCur` and reads exactly `cbRow × dyp` bytes without checking for
more. We require a valid `bo` marker and keep any trailing bytes. All 1,635 shipped TMAPs
are `BR_PMT_INDEX_8` (3) and have no trailing bytes. `TMAP::PtmapNew` (authoring) writes
`row_bytes = width` and `BR_PMF_LINEAR`, as `Tmap::from_image` does. Texture transforms
(`TXXF`, a `br_matrix23`) belong to materials (mm-model). `mm_math::FixedMat23` reads
them.

## ZBMP: depth buffers (`BREN/INC/ZBMP.H`, `BREN/ZBMP.CPP`)

```
ZBMPF (12 bytes): i16 bo, osk, xpLeft, ypTop, dxp, dyp
then dxp × dyp u16 depths, row-major
```

`PzbmpRead` requires the chunk to be exactly `12 + 2·dxp·dyp` bytes. It never byte-swaps
the header or the pixels (`kbomZbmpf` exists but is unused). We honour `bo` for both.
Values are BRender Z-buffer words, **non-linear in distance**: for a point `d` units in
front of the camera, `word = floor(32768 · ndc_z)` with `ndc_z = A − B/d`,
`A = (yon+hither)/(yon−hither)`, `B = 2·yon·hither/(yon−hither)` (the fixed-point
`PERSP_DIV_Z` 1.31 fraction's top 16 bits; BRender's float build would use 32767). That is
−32768 at hither, 0 at ≈ 2 units, 0x7FFF at yon; smaller is nearer (compared unsigned).
`0xFFFF` (`Zbmp::EMPTY`, what `PzbmpNew` clears to) is an *empty* sentinel, not the far
plane. All shipped values lie in 14775..=32660. `Zbmp::depth_for(d, hither, yon)`,
`Zbmp::distance_for(word, hither, yon)` and `zbmp::depth_constants` convert; mm-render's
`Camera` uses the same functions (see `docs/rendering.md`). Backgrounds are 544×306, the size of the stage view.
`BWLD` copies them into the working Z buffer before rendering actors, so actors are hidden
behind scenery. In "half" modes, `BWLD::FSetBackground` squeezes them with `SqueezePb`.
`Zbmp::to_gray` maps near to bright and far to black.

## Verification

`crates/mm-image/tests/real_data.rs` covers every file in `MM_CONTENT_DIR` (and
`MM_MOVIES_DIR`). It decodes all 547 MBMPs, 1,635 TMAPs, 188 ZBMPs and 12 GLCRs and
re-serializes them byte for byte. All 547 MBMPs (backgrounds and every thumbnail) are also
**re-encoded from their decoded pixels to the identical bytes**, which confirms the
`_FInit` port. None of the shipped MBMPs is a mask. `tests/robustness.rs` holds property
tests (arbitrary and mutated input, encode/decode in both byte orders). Fuzz targets are in
`crates/mm-image/fuzz` (`cargo +nightly fuzz run decode`, `mbmp_roundtrip`).

## Tools

`mmbkgd mbmp <file> <ctg> <cno> -o out.png` decodes any image chunk of any chunky file.
`--bkgd NAME` applies a background's palette; `--palette gray` shows raw indices.
`mmbkgd images <file> -o dir` exports every image chunk. `mmbkgd palette [NAME] -o swatch.png`
writes a 16×16 palette swatch.
