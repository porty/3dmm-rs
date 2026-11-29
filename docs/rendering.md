# Rendering: how 3DMM draws actors, and how `mm-render` reproduces it

3D Movie Maker never renders its scenery live. Each background camera view is a picture
(`MBMP`) and a 16-bit Z buffer (`ZBMP`) rendered offline. At run time BRender 1.1 draws only
the actors and props, into an 8-bit indexed buffer and a 16-bit Z buffer that start out as
copies of the pre-rendered view. `crates/mm-render` reimplements that pipeline in plain Rust.
It is deterministic and has no `unsafe` code. It builds for wasm32.

Sources: the MIT 3DMM release (`Microsoft-3D-Movie-Maker`: `BREN/BWLD.CPP`,
`SRC/ENGINE/{MTRL,MODL,BKGD,BODY,ACTOR}.CPP`, `SRC/STUDIO/UTEST.{CPP,CHT}`). For BRender's
own code we used the Argonaut BRender 1.1.x sources in `3dmm-research/bren/lib` (`fw/*.c`,
`zb/*.c`), which the MIT dump only has as headers. Paths below are relative to those trees.

![actor in scene](img/actor-in-scene.png)

*`actor-viewer --scene scene`: Alexander greeting in the dining room. He is drawn with
the background's lights and palette, and the pre-rendered chairs in front of him hide his
legs through the ZBMP depth test.*

## The world (`BREN/BWLD.CPP`)

* `BWLD::_FInit` calls `BrZbBegin(BR_PMT_INDEX_8, BR_PMT_DEPTH_16)`. The camera is
  `BR_CAMERA_PERSPECTIVE` with `aspect = 544/306`. That is the view rectangle's aspect, even
  in the half-resolution modes.
* `BWLD::SetCamera(&CAM.bmat34Cam, zrHither, zrYon, aFov)` sets the camera from the
  background's `CAM` chunk (`BKGD::FSetCamera`). See `Camera::from_record`.
* `BWLD::FSetBackground` draws the `MBMP` into the background colour buffer. It uses the
  `ZBMP` **as the background Z buffer without any conversion**. It only drops every other
  column or row in the half modes. `BWLD::Render` then copies both into the working buffers
  (`_CleanWorkingBuffers`) and calls `BrZbSceneRender`. Actors are therefore depth-tested
  against the scenery in BRender's own depth space.

## Projection and the depth space

`BrCameraToScreenMatrix4` (`fw/actsupt.c`) calls `BrMatrix4Perspective` (`fw/matrix4.c`)
with `-hither`, `-yon`. For a view-space point `(x, y, z)` with the camera looking down −Z
and `d = −z`:

```text
scale = cos(fov/2) / sin(fov/2)          fov = CAM.aFov, the full vertical angle
sx = x·scale/aspect   sy = y·scale   sw = d
sz/sw = −(A − B/d)    A = (yon+hither)/(yon−hither)   B = 2·yon·hither/(yon−hither)
```

The projected Z is `PERSP_DIV_Z(sz, sw) = BrFixedDivF(−sz, sw)` (`fw/fw.h`), a 1.31
fraction. The rasteriser stores its top 16 bits (`zb/*`, `cur_z >> 16`), so

> **Z-buffer word = 32768 · (A − B/d)**: −32768 at hither, 0 at d = 2·yon·hither/(yon+hither)
> (≈ 2 units for 3DMM's 1 / 5000 planes), +32768 at yon. The clear value is 0xFFFF.

All 188 shipped views have their valid depths in 14775..=32660. Nothing lies in
0x8000..=0xFFFE, so the scenery is everywhere farther than 2 units. The McZee's Cut fork
measured the same mapping (`bren/bwld.cpp` `DzrFromZ`, commit cd7da5e). An independent check
in this repo confirmed it: projecting each camera's placement point lands on the expected
depth.
`mm-render` stores `A − B/d` as `f32` per pixel and converts ZBMP words with `w/32768`
(≥ 0x8000 → +∞). In faithful mode it quantises actor depth to the same 16 bits before the
test. The test is `z <= zbuffer`, so a later write wins a tie, as in BRender's PIZ2 inner
loops.

Because ties go to the later write, the draw order matters (coplanar decals, touching
parts). BRender keeps it in its actor tree: `BrActorAdd` links a child at the *head* of its
parent's list (`BR_SIMPLEADDHEAD`, `fw/actsupt.c`) and `ZbActorRender` draws an actor's
model before its children. So a body's parts are drawn pre-order with siblings in reverse
part order (`Body::draw_order`), and the world's actors from the most recently shown
(`BODY::Show` re-adds the body) to the earliest (`ActorFrame::shown`). On McZee's Cut's
captures of the real engine this order is closer than part/actor order on most frames
whose pixels it changes (typically a dozen pixels per frame).

No actor depth is ever negative: BRender's near clip is at the word-0 distance, not at
hither (next section), so geometry nearer than ~2 units is clipped away, in both modes.

Screen mapping (`zb/zbrendr.c`): `x = W/2 + 0.5 + W/2·sx/sw`, `y = H/2 + 0.5 − H/2·sy/sw`.
We sample pixel centres at `i + ½` instead. That can shift edges by up to half a pixel
against the original. The resolution is free: the projection uses the camera's aspect, not
the buffer's.

## Clipping and culling

* Back faces are culled in model space before lighting. A face is drawn when
  `n · eye_model ≥ d` (`zb/zbmesh.c` `ZbFindVisibleFaces`), unless the material is
  `BR_MATF_TWO_SIDED`, which 3DMM never sets. Front faces wind counter-clockwise. We
  recompute `d` from the vertices because it is stale in 3-D font glyphs.
* Polygons are clipped in homogeneous space (`zb/zbclip.c`). The near plane is **not**
  hither: `OUTCODE_POINT` (`fw/fw.h`) flags a vertex when its screen z (the negation of
  ours) is `> 0`, and `ZbClipFaceToZero` clips there, i.e. at `z' = A − B/d = 0`, distance
  `d = 2·yon·hither/(yon+hither)` (≈ 2 units for 3DMM's 1 / 5000 planes). We clip at
  `z' ≥ 0` too, in faithful *and* smooth mode, so both modes keep the same geometry (smooth
  mode only changes shading). The far plane is yon (`z' ≤ 1`). We also clip against a ×2
  guard band in x/y; BRender clips against the viewport. The visible result is the same.

## Models (`fw/prepmesh.c`)

`MODL::_FInit` treats a `BMDL` with `rRadius == 0` as *unprepared*. 1,846 of the 3,592 models
in `tmpls.3cn` are unprepared, and their stored normals are zero. These go through
`BrModelAdd` → `BrModelUpdate`:

* face plane `n = normalise((v1−v0)×(v2−v0))`, `d = n·v0` (`PlaneEqn`; zero area gives
  `(0,0,1)`);
* vertex normal for each face corner: the sum of the normals of every face that touches the
  **same position** and shares a smoothing-group bit (`PrepareVertices` +
  `AccumulateSmoothing`), normalised. Vertices are split where normal or UV differ.

Prepared models keep their stored vertex and face normals (1.15 fractions). See
`Mesh::from_model`.

## Materials (`SRC/ENGINE/MTRL.CPP`, `fw/surface.c`, `zb/zbsetup.c`)

Every 3DMM `MTRL` is `BR_MATF_LIGHT | BR_MATF_SMOOTH` (lit, Gouraud). It takes `ka`, `kd`,
`ks`, `power`, `index_base` and `index_range` from the `MTRLF`. `ks` is 0 in the shipped
data. New solid materials (`MTRL::PmtrlNew`) use ka 0.1, kd 0.6, ks 0.6 and power 50, so the
specular code is implemented too.

* **Untextured:** the pixel is palette index `floor(i)`, with
  `i = index_base + ½ + index_range · l`. Lit parts sweep the ramp
  `index_base ..= index_base + index_range`.
* **Textured** (`TMAP` child): `index_base = 0` and `index_range = shade rows − 1`, and the
  pixel is `shade_table[floor(i)][texel]`. `TXXF` becomes `map_transform`, applied to (u, v)
  and scaled by the map size per vertex. No material sets `BR_MATF_PERSPECTIVE`, so BRender
  uses its **affine** ("linear") mappers (`TriangleRenderPIZ2TIA`). No material sets
  `BR_MATF_MAP_OPAQUE`, so **texel 0 is a hole**: `ZbMaterialUpdate` sees the zero texels
  and picks the transparent mapper. Holes write neither colour nor depth.
* A body part without a material inherits its parent actor's material. With none at all it
  gets `_BrDefaultMaterial` (flat, ka 0.1, kd 0.7, indices 0..=63).

### The shade table

`MTRL::FSetShadeTable` is called once by the studio (`APP::_FInit` in `UTEST.CPP`:
`FSetShadeTable(_pcfl, kctgTmap, 0)`). It reads `TMAP` chunk 0 of the studio's own chunky
file. `SRC/STUDIO/UTEST.CHT` defines that chunk inline as a "256x16 shade table generated by
Nvarma 9/16/95". We embed it byte for byte (`crates/mm-render/data/shade_table.tmap`). The
copy in `cd12/` and the copies in the forks are identical.

**All 16 rows are the identity.** In shipped 3DMM, lighting is computed for textured faces
but changes nothing: textures show their authored colours, and only untextured
(palette-ramp) parts are shaded. `ShadeTable::generate` builds a real table from the palette in
the style of `mkshades` (darker below the middle row, towards white above it, nearest
entries in the shared 10..=155 range). `RenderOptions::lit_textures` turns it on. That
option is an enhancement and was never in 3DMM.

## Lighting (`BKGD::_SetupLights`, `fw/surface.c`, `fw/light8.c`, `fw/light8o.c`)

* Each `GLLT` entry becomes a white light with `type = lt`, `attenuation_c = rIntensity`,
  and the entry's matrix as its transform. BRender uses `intensity = 1/attenuation_c`. All
  shipped lights have 1.0 and are directional. A light shines down its −Z axis.
* For each model (`SurfacePerModel`), a direct light's view direction is the light's +Z axis
  (column 2 of view→light). It is brought into model space with the transpose of the
  model→view matrix, normalised, and scaled by the intensity. We do the same, so stretched
  actors light as in BRender.
* The indexed lighting function is `l = ka + Σ lights`. A direct light adds
  `kd·max(0, n·L)` plus a Graphics Gems IV specular term when `ks ≠ 0`. Point and spot
  lights use the same formulas, with optional attenuation, and their spot cone quirks are
  kept. `l` is clamped to [0, 1) and `i = base + ½ + range·l`. `BR_LIGHT_VIEW` lights are
  evaluated in view space, and their intensity is ignored, as in `SurfacePerScene`.
* `BR_MATF_SMOOTH` lights each vertex and interpolates `i` linearly in screen space. Flat
  materials light once per face with the first vertex and the face normal
  (`LightingFaceIndex`, truncated to an integer).

## Palette

The output indices go through the screen palette: the studio palette (`SOCPAL.BMP`) with
the background's `GLCR` copied over indices 10..=245 (`Background::screen_palette`). Actor
textures and ramps use the shared range 10..=155, which every background leaves unchanged
except index 12.

## Output modes and enhancements

| Option | Faithful (`RenderOptions::faithful`) | Smooth (`RenderOptions::smooth`) |
|---|---|---|
| Colour | 8-bit index per pixel | RGBA; ramp and shade-row steps blended (`i` is not truncated) |
| Textures | affine, nearest | perspective-correct, bilinear (holes respected) |
| Depth | 16-bit quantised | float |
| Resolution | any; `Target::resolve(n)` box-filters n×n supersamples | same |

Both modes run the same geometry, culling, clipping and lighting, so a smooth frame lines up
with the faithful one pixel for pixel. Smooth mode only removes the 8-bit banding. The
background is resampled to the target with nearest neighbour, unless a truecolor target is
given an upscaled picture (`Backdrop::color`, e.g. from `mm_image::scale`'s bilinear,
Lanczos-3 or xBRZ-style filters); its coverage and depth are still sampled nearest from the
544×306 picture and ZBMP, so occlusion does not change. See [Video export](export.md).

## Determinism

The renderer does no I/O and uses no threads, platform maths (`sin`/`cos` are our own
polynomials in `mm_render::math`) or FMA contraction. Rasterisation uses 8-bit sub-pixel
fixed point with a top-left fill rule, so shared edges have no gaps or double hits.
`tests/synthetic.rs` pins frame hashes for the faithful, smooth and lit-texture modes.

## What is approximated or missing

* Sub-pixel placement can differ by up to ½ pixel (see above). BRender's fixed-point
  arithmetic rounds differently from our `f32`, so individual edge pixels and ramp steps can
  differ.
* Half-resolution modes (`_fHalfX/Y`), the highlight material, `BR_MATF_FORCE_Z_0`, and
  prerendered actors (`BWLD::Prerender`) are not modelled. Prerendering would just reuse the
  output as a new backdrop.
* Actor paths, path rotation and stretching (`ACTR::_MatrixRotUpdate`) belong to the movie
  engine. Callers pass the body's root matrix, rest orientation included.

## Tools

* `mmscene --bkgd NAME --cam N --actor NAME[@x,y,z] --action N --frames K -o dir`: renders
  PNG frame sequences (`--smooth`, `--scale`, `--ss`, `--lit-textures`).
* `actor-viewer`: browses actors and props, plays actions at 6 fps, switches costumes,
  orbits and zooms, toggles indexed/truecolor, and places the actor in any background view.
* `cargo bench -p mm-render`: frame timings.

![actor viewer](img/actor-viewer.png)
