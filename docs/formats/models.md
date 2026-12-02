# Models, materials, templates and actions

Actors and props are built from BRender models (`BMDL`), materials (`MTRL`), costume pieces
(`CMTL`) and animation data (`ACTN`), all grouped under a template chunk (`TMPL`). This
document covers those chunks as implemented by `crates/mm-model`. References are to the
original source in `Microsoft-3D-Movie-Maker`: `SRC/ENGINE/{MODL,MTRL,TMPL,BODY,ACTOR,TDF}.CPP`,
`INC/{MODL,MTRL,TMPL,BODY}.H` and `BREN/INC/*.H`. The container, groups (GL, GG) and the
`bo`/`osk` header are described in [chunky.md](chunky.md). `TMAP` textures are described in
[images.md](images.md).

![mmactor render](../img/mmactor-alexander-kick.png)

*`mmactor render Alexander --rest --action "Karate Kick" --cel 14 --costume 1`: front, side,
top and three-quarter views of a posed actor drawn by mm-render (near-orthographic by default,
`--projection perspective` otherwise). Costume 1 puts on the hat from an accessory body part
set. `mmactor export` writes the same pose as OBJ or glTF with indexed vertices and the
prepared (smoothing-group) vertex normals.*

All numbers are little endian in the shipped data, but every structure starts with `bo`, and
the decoders honour big-endian data as well. BRender in 3DMM is built with `BASED_FIXED`
(`BREN/INC/SCALAR.H`). That gives the following types:

| Type | Size | Meaning |
|------|------|---------|
| `br_scalar` (`BRS`) | i32 | 16.16 fixed point |
| `br_fraction` (`BRFR`) | i16 | 1.15 fixed point (`br_fixed_lsf`) |
| `br_ufraction` | u16 | 0.16 fixed point (`br_fixed_luf`) |
| `br_angle` (`BRA`) | u16 | a full turn is 0x10000 |
| `br_matrix34` (`BMAT34`) | 48 | `m[4][3]` of `br_scalar`. Rows 0–2 are the linear part and row 3 is the translation. Points are row vectors, so `p' = [x y z 1] · M`. |
| `br_matrix23` | 24 | `m[3][2]`. Row 2 is the translation. |

## The template tree (`TMPL.CPP` header comment)

```
TMPL  (TMPLF; chunk name = actor/prop name)
 +--GLPI (chid 0)       GL of i16: parent body part of each part (-1 = the body's root)
 +--GLBS (chid 0)       GL of i16: body part set of each part
 +--GGCM (chid 0)       GG, one entry per body part set: fixed i32 count, var i32[count] cmids
 +--CMTL* (chid cmid)   costume piece for one body part set (CMTLF)
 |   +--MTRL* (chid k)  material of the k-th part of the set
 |   |   +--TMAP (chid 0)  texture
 |   |   +--TXXF (chid 0)  texture transform
 |   +--BMDL* (chid k)  accessory model of the k-th part (hats, glasses, ...)
 +--BMDL* (chid c)      models; c is the chidModl that cels refer to
 +--ACTN* (chid anid)   actions; anids are 0..n-1 without gaps (ACTNF; chunk name = action name)
     +--GGCL (chid 0)   GG of cels: fixed CEL, var CPS[]
     +--GLXF (chid 0)   GL of br_matrix34
     +--GLMS (chid 0)   optional GL of TAG: motion-match sounds
```

All children are found with `FGetKidChidCtg`. This returns the first kid with the given chid
and tag, so chids only have to be unique per tag. `TMPL::_FInit` counts actions as the
longest run of chids 0, 1, 2, … that exist (`_cactn`). It counts custom costumes the same
way (`_ccmid`). A `TMPL` with a `TDT ` child is 3-D text (`TDT`) and has no body data.

### `TMPLF` (16 bytes, `kbomTmplf = 0x554c0000`)

| Off | Type | Field | Notes |
|-----|------|-------|-------|
| 0 | i16 | bo | |
| 2 | i16 | osk | |
| 4 | 3 × BRA | xaRest, yaRest, zaRest | rest orientation |
| 10 | i16 | swPad | padding. Not zeroed in the shipped data, so readers must ignore it. |
| 12 | u32 | grftmpl | `1` ftmplOnlyCustomCostumes, `2` ftmplTdt, `4` ftmplProp |

`ACTR::_MatrixRotUpdate` (`ACTOR.CPP`) builds the rest orientation with
`BrMatrix34PostRotateX(xa)`, then `PostRotateY(ya)`, then `PostRotateZ(za)`. With row vectors
that means "rotate about X first". All 45 shipped actors have flags `1` and `yaRest = 0x4000`
(90°): models are authored facing −X, and the rest rotation (`BrMatrix34RotateY(90°)` maps
−X to +Z) turns them to face the camera. `_MatrixRotUpdate` always applies it, before
stretching and path rotation (the comment on `TMPL::GetRestOrien` says "when actor has no
path", but the code does not check that). The 21 props have
flags `4`. See `TemplateHeader::rest_matrix`.

### `ACTNF` (8 bytes, `kbomActnf`)

`bo, osk, grfactn: u32`: `1/2/4` rotate around X/Y/Z when following a path, `8` factnStatic
(the actor stays in place).

### Cels: `GGCL`

A GG with an 8-byte fixed part `CEL` (`kbomCel = 0xf0000000`) and a variable part `CPS[]`.

| CEL | Type | Meaning |
|-----|------|---------|
| chidSnd | CHID (u32) | index into the action's `GLMS`. `ACTN::GetSnd` ignores it only when there is no GLMS; its `chidSnd >= 0` test is always true for the unsigned type. |
| dwr | BRS | distance moved since the previous cel |

| CPS (4 bytes) | Type | Meaning |
|-----|------|---------|
| chidModl | i16 | chid of a `BMDL` under the `TMPL`, or `chidNil` (-1): keep the current model |
| imat34 | i16 | index into the action's `GLXF` |

A cel has one CPS per body part, in body part order. 24 shipped cels have more CPS than the
template has parts, and the extras are ignored. `FSetActnCel` wraps the cel number
(`celn % ccel`, made non-negative).

### `GLPI`, `GLBS`, `GGCM`

`GLPI[i]` is the parent of body part i (`ivNil` = -1 for parts hanging off the root).
`GLBS[i]` is the body part set of part i. The two lists have the same length.
`_cbset` = highest `GLBS` entry + 1. In every shipped template the parents come before
their children, but the format does not require it.

`GGCM` lists the costume choices of each body part set. Its fixed part is the count, and the
variable part holds the cmids (chids of `CMTL` children). The first cmid is the default
(`FSetDefaultCost`). If `GGCM` is missing, `_FInit` rebuilds it from the CMTLs' `ibset`
fields, in kid order. No shipped template needs this fallback.

## Assembling a body (`BODY.CPP`)

`BODY::_FInitShape` builds a BRender actor tree: a root actor, a highlight actor and one
model actor per entry of `GLPI`. A part with parent -1 is attached to the root, otherwise to
the given part. Each part's matrix is relative to its parent, so

    world(part) = local(part) · world(parent)        world(root) = the body's placement

`FSetActnCel(anid, celn)` sets every part i from `cel.CPS[i]`:

* matrix = `GLXF[imat34]`;
* model = the `BMDL` with chid `chidModl`, *unless* `chidModl == chidNil`. In that case the
  part keeps its current model. Accessory parts depend on this: their model comes from the
  costume (13,369 shipped CPS are `chidNil`).

`SetPartSetCmtl(cmtl)` applies a costume piece to the set named in the CMTL itself
(`CMTLF.ibset`, not the GGCM slot it was listed under). It walks the body parts in ascending
order. The k-th part that belongs to that set gets `MTRL` chid k, and also the `BMDL` chid k
if the CMTL has one. That model replaces the part's model, which makes it an accessory.
`FBsetIsAccessory` calls a set an accessory set when its default CMTL has a `BMDL` with
chid 0. There are 21 such sets in the shipped data.

`SetPartSetMtrl(ibset, mtrl)` (an `AEVCOST` with `fCmtl == false`, a generic material from
the material browser) puts one `MTRL` on every part of the set and leaves the models alone.
Either call first removes whatever CMTL or MTRL the set had (`_RemoveMaterial`). A part that
ends up with no material, or no model, is drawn with its parent's: BRender's renderer passes
`ap->material ? ap->material : material` (and the same for `model`) down the actor tree
(`zb/zbrendr.c`), ending at its default material (white, `ka` 0.1, `kd` 0.7, palette range
0..63) at the top.

The original body is stateful. A `chidNil` part keeps whatever model an earlier cel, action
or costume left on it. `mm_model::Body` models exactly that state: `Body::new` (=
`TMPL::PbodyCreate`, default costume), `set_action_cel` (`FSetActnCel`, all-or-nothing),
`set_part_set_cmtl`, `set_part_set_mtrl`, `remove_material`, `set_default_costume`, `wear`
(an `Outfit`: per set `PartSetMaterial::{None, Cmtl(cmid), Mtrl(M)}`, `M` being the
caller's handle for a generic material) and `locate` (`LocateOrient`). `Body::parts` yields
the posed parts with world matrices and BRender's model/material inheritance resolved. After
creation nothing allocates. `ActorTemplate::pose` / `pose_with` pose a *fresh* body (default
or given costume, then the cel): a `chidNil` part there has only the costume's accessory
model, or no model at all. `pose_into` is the same into reusable buffers. In the shipped
templates no `chidNil` part ever differs between the two, because only accessory parts are
`chidNil`, but movies change costumes and actions in any order.

## `BMDL`: models (`MODL.CPP`, `BREN/INC/MODEL.H`)

`MODLF` (48 bytes, `kbomModlf = 0x55fffff0`) is followed by `cver` `br_vertex` records and
`cfac` `br_face` records. These are BRender's in-memory structures written out verbatim.

| MODLF | Type | | br_vertex (32) | Type | | br_face (32) | Type |
|---|---|---|---|---|---|---|---|
| 0 bo | i16 | | 0 p | 3 × BRS | | 0 vertices | 3 × u16 |
| 2 osk | i16 | | 12 map (u, v) | 2 × BRS | | 6 edges | 3 × u16 |
| 4 cver | i16 | | 20 index | u8 | | 12 material | ptr (0) |
| 6 cfac | i16 | | 21 red, grn, blu | 3 × u8 | | 16 smoothing | u16 |
| 8 rRadius | BRS | | 24 r (private) | u16 | | 18 flags | u8 (+1 pad) |
| 12 bounds min | 3 × BRS | | 26 n | 3 × BRFR | | 20 n | 3 × BRFR (+2 pad) |
| 24 bounds max | 3 × BRS | | | | | 28 d | BRS |
| 36 pivot | 3 × BRS | | | | | | |

`kbomBrv = 0xffd50000` and `kbomBrf = 0x555c15c0` describe how to swap these records. Both
are imprecise. `kbomBrv` swaps the four colour bytes as two shorts and leaves the normal
alone. `kbomBrf` leaves `smoothing` unswapped and places `d` at offset 26. The sizes above
are confirmed by the data: every model is exactly `48 + 32 · (cver + cfac)` bytes. Our
decoder reads each field in the chunk's byte order.

`MODL::_FInit` treats `rRadius == 0` as an unprepared model. Those vertices and faces go to
`BrModelAdd`, which computes normals, bounds and radius itself. The stored bounds are zero.
Otherwise the model is pre-prepared (`BR_MODF_PREPREPARED`), and radius, bounds and pivot
are used as stored. Neither path applies the pivot to the vertices at render time. Only 3-D
font glyphs have a non-zero pivot (all 1,110 prepared glyphs), and `MODL::AdjustTdfCharacter`
re-centres them (`Model::adjust_tdf_character`). In the shipped data `tmpls.3cn` has 1,746
prepared and 1,846 unprepared models, 44 of them empty (invisible placeholder parts).
`tdfs.3cn` has 1,110 prepared and 5 unprepared models.

Texture coordinates are 16.16 and may go outside [0, 1] (BRender tiles textures). The texture
row 0 is the top of the image, as in glTF.

## Materials (`MTRL.CPP`, `INC/MTRL.H`)

### `MTRLF` (20 bytes, `kbomMtrlf = 0x5D530000`)

| Off | Type | Field |
|-----|------|-------|
| 0 | i16 | bo |
| 2 | i16 | osk |
| 4 | u32 | brc: `0x00RRGGBB` |
| 8, 10, 12 | 3 × ufraction | ka, kd, ks (ks is 0 in 3DMM) |
| 14 | u8 | bIndexBase: first palette index of the colour ramp |
| 15 | u8 | cIndexRange: number of shades |
| 16 | BRS | rPower |

8-bit rendering uses the palette, not `brc`. A solid material is drawn with palette entries
`bIndexBase .. bIndexBase + cIndexRange`, chosen by lighting intensity. Every shipped `MTRL`
(4,141 in `tmpls.3cn`, 3,753 of them textured; 48 in `mtrls.3cn`) has `brc = 0`. A `TMAP` child with chid 0 makes the material textured. `_FInit`
then sets `BR_MATF_MAP_COLOUR`, uses the global shade table (`MTRL::FSetShadeTable`) as
`index_shade`, and sets `index_base = 0`, `index_range = shade table height − 1`. The
texture's pixels are palette indices into the studio palette.

`TXXF` (child chid 0 of a textured MTRL, 28 bytes, `kbomTxxff = 0x5FFF0000`) is
`bo, osk, br_matrix23`. It becomes the material's `map_transform`, which BRender applies to
(u, v) as a row vector. There are 2,281 of these in `tmpls.3cn`. None is the identity and none rotates: they all
scale and offset (u, v), e.g. 0.987 × 1 with a v offset of 0.005.

### `CMTLF` (8 bytes, `kbomCmtlf`)

`bo, osk, ibset: i32`. `CMTL::_FInit` rejects any other size. The CMTL has
`_cbprt = 1 + highest child chid` slots, counting kids of any tag. Slot k holds the `MTRL`
and the optional `BMDL` with chid k. `mtrls.3cn` holds the 48 generic root `MTRL`s offered
by the material browser. Templates with `ftmplOnlyCustomCostumes` (all actors) refuse them.

## `TDF `: 3-D fonts (`TDF.CPP`)

`TDFF {bo, osk, cch: i32, dyrMax: BRS}` is followed by `rgdxr[cch]` and `rgdyr[cch]`
(character widths and heights, BRS). The chunk must be exactly `12 + 8 · cch` bytes. Child
`BMDL` chid c is the glyph for character code c. `tdfs.3cn` holds 5 fonts with 224 glyph
models each.

## Writing templates (`mm_model::write`, `mm_model::build`)

`write` encodes every record above as the original's chunk compiler (`CHCM`) and
`TMPL::_FWriteTmplf` write it: little endian, `koskSbWin` (`0x0303`), with groups laid out
as Kauai's `GL`/`GG` write them. `build::NewTemplate` is a template built from scratch,
written as a `TMPL` subtree laid out like the shipped ones. Materials and textures shared
by several costume pieces are written once (chunky files are DAGs, and `CRF` caches chunks
by id). Chunk numbers are the lowest free ones of each tag (`CFL::_GetUniqueCno`), except
the `TMPL`'s, which the caller chooses.

`Model::prepared` writes a pre-prepared model (`BR_MODF_PREPREPARED`, as 1,746 shipped
models are). It takes vertices with their own normals, computes face planes from the
16.16 vertices, and adds bounds and radius. BRender uses such a model as it is: no
welding and no smoothing groups, so the normals given are the ones lit. A model with no
faces is written unprepared, like the shipped empty placeholders. The glTF importer
([import.md](../import.md)) writes only prepared models, so it controls the lighting
normals.

`GLXF` matrices are not all TRS. Squash and stretch scales after rotating, which is a
shear in the part's frame. The exporter splits such a matrix into two glTF nodes (a
rotation, then scale, rotation and translation, by a singular value decomposition:
`mm_gltf::xf::Xf::split_shear`). The importer multiplies them back. 20,246 of the 294,528
matrices in `tmpls.3cn` need the split.

## Verification

`crates/mm-model/tests/real_data.rs` (run with `MM_CONTENT_DIR`) decodes every chunk of
these kinds in all `.3cn` files and in `3dmovie.ms`. That is 66 TMPL headers in the content
plus 63 3-D text TMPLs in `3dmovie.ms`, 1,560 ACTN, GGCL and GLXF chunks, 4,707 BMDL, 4,189
MTRL, 760 CMTL, 66 each of GLPI, GLBS and GGCM, 2,281 TXXF and 5 TDF. It loads all 66 actor
and prop templates. It poses every one of the 29,244 cels with the default costume and with
every costume variant, 115,463 poses in all, and every pose succeeds with finite matrices.
No action has a `GLMS`, so no cel plays a motion-match sound.

`every_template_chunk_reencodes` re-encodes every `BMDL`, `GGCL`, `GLXF`, `GLPI`, `GLBS`,
`GGCM`, `MTRL` and `ACTN` in the content with `mm_model::write`: 13,774 of 13,774 come
out byte for byte, and each parses back to the same value.

## Corrections to `3DMMVibes/docs/actors-and-props.md`

* `GGCM` is not a "GOK command group". It is the costume table: for each body part set, a
  count followed by the cmids of the CMTLs that can be worn, with the default first.
* `CEL.chidSnd` is an index into the action's `GLMS` list of TAGs, not a CHID under
  `ACTN`, and "no sound" means a missing `GLMS`, not 0. The shipped data
  stores 0 everywhere and has no `GLMS`.
* `GLPI` (after commit 8c2b147) is correctly the body part parent list. A part's matrix is
  relative to its parent. The Go renderer walked the chain applying each ancestor's matrix,
  which is the same composition. It still used the *action* model for `chidNil` parts. Those
  parts take their model from the costume (accessories), or have none.
* The CMTL a costume slot names applies to the set in its own `CMTLF.ibset`. The k-th part
  of that set (in body part order) gets the MTRL and BMDL with chid k.
* The `MTRL` colour `brc` is not what 8-bit rendering shows (it is 0 in every shipped
  material). Solid materials are drawn from the palette ramp `bIndexBase .. +cIndexRange`.
* `br_vertex` normals are 1.15 fractions (3 × i16 at offset 26), not floats. Models with
  `rRadius == 0` are unprepared: their bounds are zero and must be computed from the
  vertices.
