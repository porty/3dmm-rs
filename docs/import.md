# Importing actors and props (glTF → content pack)

Status: phase 4a done (2026-12-02). `mmactor import` turns a glTF 2.0 file (`.glb`, or
`.gltf` with its files), for example Blender's export, into an actor or prop template in a
*content pack*. A content pack is an add-on product directory laid out like retail's.
Our actor browser, editor, players and web apps load packs. Retail 3D Movie Maker should
load them as an add-on product, but that has not been tried (see
[Retail compatibility](#retail-compatibility)).

![An imported robot walking down MY-Street](img/import-robot.png)

*`crates/mm-gltf/tests/fixtures/robot.glb` imported, placed with `mmedit` and recorded
walking, as `mmmovie render` draws it (scene 0, frame 7, camera 3).*

Code: `crates/mm-gltf` (`import.rs`, `pack.rs`, `render.rs`, `quant.rs`), the template
writer in `crates/mm-model` (`build.rs`, `write.rs`), the library in `crates/mm-content`,
`apps/actors` (`mmactor import`, `mmactor pack`).

## Worked example

```sh
export MM_CONTENT_DIR=../3DMM-McZees-Cut/content-files
G=crates/mm-gltf/tests/fixtures/robot.glb     # made by crates/mm-gltf/tests/fixture.rs

mmactor import $G --pack Robots --long-name "Robot Pack" --sid 345
#  added actor "Robot" as TMPL 0x55900000 in Robots/Robots.3cn (product "Robot Pack/Robots", sid 345)
#    6 body parts, 4 models, 4 materials, 1 textures, 2 costumes
#    action "Wave": 6 cels  stationary
#    action "Walk": 6 cels  moves 10.0 units

mmedit new robot.3mm --title "Robot walk" --bkgd "MY-Street Background" --cam 3
mmedit --content $MM_CONTENT_DIR --content Robots actor robot.3mm add 0 Robot
mmedit --content $MM_CONTENT_DIR --content Robots actor robot.3mm action 0 0 Walk
mmedit --content $MM_CONTENT_DIR --content Robots actor robot.3mm path record 0 0 --relative --to 25,0
mmedit --content $MM_CONTENT_DIR --content Robots check robot.3mm   # 16 pictures, 0 warnings
mmmovie --content $MM_CONTENT_DIR --content Robots render robot.3mm --scene 0 --from 6 --to 6 -o out

mmactor pack Robots --reg robots.reg       # list the pack; write the registry snippet
```

The movie's source list now holds `345 = "Robot Pack/Robots"` beside `2 = "3D Movie
Maker/3DMovie"`. Without the pack, `mmmovie render` fails with this message:

```
not found: the movie needs content from "Robot Pack/Robots" (sid 345) not in the library:
add the content pack (--content DIR or MM_EXTRA_CONTENT)
```

`mmedit check` gives the same message as a playback warning. `apps/edit/tests/cli.rs`
(`content_pack_actor_records_its_product`) runs these steps as a test.

## `mmactor import`

```
mmactor import <in.glb|in.gltf> --pack <DIR> [--name NAME] [--kind actor|prop]
               [--sid N] [--long-name NAME] [--scale U | --height U] [--step U]
               [--fps F] [--dither] [--max-texture PX] [--scene I]
```

- **A `.gltf`'s other files** (buffers, images) are read from its own directory only
  (`mm_gltf::import::read_relative`): URIs with `..`, an absolute path or a drive are
  refused, so an imported file cannot read anything else.
- **`--pack DIR`** is the product directory. It is created if missing, and its folder
  name is the product's short name.
- **`--sid N`** (1–1023) and **`--long-name`** apply only to a new pack. They are kept
  in its `products.tsv`. An existing pack keeps its registration: giving it a different
  sid or long name is refused (its templates are numbered from its sid, and movies bind
  it by its title), so start a new pack directory instead. Without `--sid`, the sid is a hash of the short name in 100–899.
  Retail's own sids are 0–2, and known add-ons use 3–12.
- **Re-importing.** Importing a template with a name the pack already has replaces it
  and keeps its numbers, so movies that use it keep working. Any other name is added.
  `mmactor pack DIR --remove NAME` removes a template.
- **The template's name** is `--name`, else the root node's `3dmm_name`, else the name
  of the scene's single root node, else the file name.
- **The kind** is `--kind`, else the root node's `3dmm_kind`, else actor. Actors get
  `ftmplOnlyCustomCostumes`, as every shipped actor has; props get `ftmplProp`.
- **Scale.** `--scale` gives 3DMM units per metre. The default is 10 (a shipped actor
  is 15–19 units tall, a person 1.5–1.9 m). `--height H` instead scales the first pose
  to H units tall.
- **`--step U`** makes every animation move U units per cel, like a walk.
- **`--fps`** is the sampling rate (default 6, 3D Movie Maker's cel rate).
  **`--max-texture`** scales larger textures down (default 512). **`--dither`** dithers
  textures, Floyd–Steinberg.

The importer prints warnings for what it had to approximate (see
[Limitations](#limitations)).

## Mapping

3D Movie Maker actors are rigid hierarchies: each body part has one model per cel, a
matrix relative to its parent per cel, and a material per costume
([formats/models.md](formats/models.md)). The importer builds a `NewTemplate`, and
`mm-model`'s writer turns it into the chunks retail reads (`TMPL::FReadTmpl`,
`ACTN::FReadActn`, `CMTL::_FInit`, `MODL::_FInit`, `MTRL::_FInit`).

| glTF | Template |
|---|---|
| Node with a mesh | A body part (`GLPI` entry). Its parent is the nearest ancestor with a mesh; nodes in between are folded into the matrices. Parts are numbered in preorder, or by `3dmm_part`. |
| Mesh primitive | A `BMDL` (prepared: `MODL::_FInit`'s pre-prepared path, with bounds, radius and normals). A mesh with several materials becomes one part per material; the extra parts are children of the first at the identity matrix, because a `BMDL` has one material. A model over 32,767 vertices or faces is split into sub-parts. |
| Skinned mesh | Cut into rigid pieces. Each triangle goes to the joint with the largest total weight over its corners (weights are read per vertex index, so coincident vertices keep their own). Each joint that gets triangles becomes a part, with its vertices brought into the joint's space by the inverse bind matrix. |
| Node TRS and animation | `GLXF` matrices: every distinct matrix once, `CEL` entries indexing them. Template space is glTF space turned by the inverse of the rest orientation (`TMPLF` `xa, ya, za`; by default `ya = 90°`, as on every shipped actor, which turns glTF's front, +Z, to the template's −X) and scaled. |
| Animation | An `ACTN` with its `GGCL` cels, named after the animation and sampled at 6 cels a second. Linear keys are slerped and cubic splines evaluated. A part scaled to 0 shows an empty model in that cel. Cels are capped at 3,600. A last cel that repeats the first is dropped, because 3DMM loops actions. |
| No animation | A single one-cel stationary action, "At Rest", which is the name the shipped templates use for their first action. |
| Root motion | `dwr` (distance per cel). It comes from the animation's `3dmm_dwr`, else `--step`, else the root part's steady horizontal progress: the net displacement from the first frame to the last, when it is at least 0.5 units and at least half the distance travelled frame by frame (a sway or a step back and forth is not). Only that linear part is removed, spread evenly over the cels, because 3DMM moves the actor along its path itself; a sway or bob stays in the animation. Without motion the action is stationary (`factnStatic`, `dwr` 2.5, as on the shipped ones). |
| Material, base colour | A solid `MTRL` on the nearest palette ramp (below). |
| Material, base colour texture | A textured `MTRL` with a `TMAP` quantised to the studio palette. `KHR_texture_transform` becomes the `TXXF`. |
| `KHR_materials_variants` | Costumes (`GGCM`, `CMTL`). Variants named `set S costume C` are the choices of body part set S. Any other variant adds one more choice to every set it changes. Without variants each set has one costume. Every `CMTL` has one slot per part of its set, each with an `MTRL`: a part with no material of its own for a choice gets its recorded one (`3dmm_costume_materials`), else its default choice's, else glTF's default material. |
| Node name | Ignored, except for the template's name (above). |

**Body part sets.** A part is in the set its `3dmm_set` names, else in its parent
part's set, so without the key the whole actor is set 0. Set numbers are then renumbered
without gaps (a set without parts would be a `CMTL` without slots). Costumes change a set at a time,
as on the shipped actors.

**Colours.** A texture is mapped into the palette's *shared range*, indices 10–155:
the colours every background leaves as the studio's (`MVIE::DoTrans` copies a
background's palette over 10–245). Texel 0 is a hole in 3D Movie Maker, because no
material sets `BR_MATF_MAP_OPAQUE`. So alpha below one half (`MASK`, or `BLEND`
approximated) becomes 0. A solid colour picks one of the 17 ramps of 8 shades (bases 15,
23, …, 143, `cIndexRange` 7) that every shipped solid actor material uses. BRender picks
the shade by lighting (`base + ½ + range · l`). The ramp chosen is the one whose lit
shades (the upper six) come nearest to the colour by the redmean distance. Plain colours
therefore keep their hue but come out in 3DMM's palette: a fully saturated colour may
become the closest of its 17 ramps.

**BRender limits.** The importer stays within what retail's structures allow:
- at most 32,767 vertices and faces per model (`i16` counts in `MODLF`);
- at most 1,024 body parts;
- textures at most 4096² pixels in the file;
- 16.16 fixed point everywhere: a part that moves beyond ±32,767 units is an error;
- at most 32,767 distinct matrices per action (`i16` indices in the cels).

**Resource limits.** A hostile file must not make the importer allocate without bound,
so it checks these before allocating:
- each accessor is decoded once and cached (many channels may share one), and all
  accessors together hold at most 24 Mi components;
- at most 4 Mi vertices of geometry in all (a mesh is copied into each node using it,
  and flat shading gives each triangle its own corners);
- only body part nodes, their model variants and their ancestors are sampled, and the
  sampled nodes (or body parts, if more) times the cels of every action stay within
  2 Mi transforms;
- at most 256 costume choices per body part set (`3dmm_costume`, variant names) and 256
  material variants.

**16.16 range.** Models, matrices and BRender's arithmetic are 16.16 fixed point, so
nothing may lie 32,768 units or more from its origin. A body part whose geometry reaches
that far from its own origin is refused (`Model::prepared` refuses such vertices too,
rather than saturating them), as is a part moved that far by a cel's matrix. An action
whose posed parts reach beyond the range (their bounding boxes in template space) imports
with a warning. Import with a smaller `--scale` or `--height` in either case.

### Extras: `3dmm_*`

Our exporter (`mmactor export --template`) writes flat `extras` keys. They make
the round trip exact, and Blender keeps them as custom properties, so a user can set them
too. `crates/mm-gltf/src/lib.rs` (`keys`) lists them:

| Key | On | Meaning |
|---|---|---|
| `3dmm_units_per_meter` | `asset` | Units per metre (overrides the default 10) |
| `3dmm_name`, `3dmm_kind` | root node | Template name; `"actor"` or `"prop"` |
| `3dmm_rest` | root node | Rest angles `[xa, ya, za]` (`br_angle`, a turn is 65536) |
| `3dmm_template_flags` | root node | `grftmpl` |
| `3dmm_part`, `3dmm_set` | part node | Part index (also marks a part without a mesh); body part set |
| `3dmm_model` | child of a part | One of the part's models (`chidModl`), shown while its scale is not 0 |
| `3dmm_costume` | child of a part | The accessory model of costume choice N of the part's set (an empty model when the node has no mesh) |
| `3dmm_costume_materials` | part without a mesh | Its material in each choice of its set (`[choice 0, choice 1, …]`, glTF material indices): what its `CMTL` slots hold |
| `3dmm_mtrl`, `3dmm_txxf` | material | The exact `MTRLF`, a rotating `TXXF` |
| `3dmm_default_material` | material | BRender's default material; imported as a plain `MTRL` of its colour, since every `CMTL` slot needs one |
| `3dmm_flags`, `3dmm_dwr`, `3dmm_cels` | animation | `grfactn`, every cel's `dwr` (16.16), the cel count |

## Content packs

`mmactor import --pack Robots` writes a directory laid out as retail add-ons are:

```
Robots/              the product directory; its name is the short name
  Robots.3cn         TMPL chunks with their children, named (creator CHMR, like tmpls.3cn)
  Robots.3th         a TMTH (actor) or PRTH (prop) per template: TFC → GOKD → 72×72 MBMP
  products.tsv       "345<TAB>Robot Pack/Robots": the registration, read by our library
```

- **`.3cn`.** Each template is stored with all its children: `GLPI`, `GLBS`, `GGCM`,
  `ACTN` (`GGCL`, `GLXF`), `BMDL`, `CMTL`, `MTRL` (`TMAP`, `TXXF`). The writer uses
  KCD2 compression, as the shipped files do.
- **`.3th`.** Each entry is what `BCL::_FAddGokdToThd` collects for the actor and prop
  browsers. A 12-byte `TFC` `{bo, osk, ctg = 'TMPL', cno}` sits on a `TMTH` or `PRTH`
  loner. Its child is a `GOKD` at chid 0, byte for byte the 52 bytes every shipped
  thumbnail has. The `GOKD`'s child is an `MBMP` at chid `0x10000`: a 72×72 picture of
  the template's first pose, drawn by our BRender renderer in the shipped thumbnails'
  three-quarter view, on the studio grey and using only indices 10–155.
- **Numbering.**
  - Retail opens every `.3cn` of a product into one `CRM` (`TAGM::_PcrmSourceNew`), and
    the browsers fetch `GOKD`s by number through one cache over every product's `.3th`
    files (`BCL::_FBuildThd`). So a pack's numbers must not collide with any other
    product's.
  - Every chunk of a pack's template `k` is numbered in the block
    `0x4000_0000 | sid << 20 | k << 12` (`pack::template_block`), far above the shipped
    numbers (below `0x10000`).
  - The `TMPL`, `TMTH`/`PRTH`, `GOKD` and `MBMP` take the block's first number, as the
    shipped `TMTH 0x2010` has its template's number.
  - This allows 1,023 sids, 256 templates per pack, and 4,096 chunks per tag per template.
  - The blocks also keep a pack safe when it is copied into the `3D Movie Maker` folder
    itself (below).
- **`mmactor pack DIR`** lists the templates. `--remove NAME` removes one, and
  `--reg FILE` writes the registry snippet.

### Installing in retail 3D Movie Maker

Retail reads its products from the registry (`APP::_FReadTitlesFromReg`, `kszProductsKey`
in `INC/UTEST.H`): each value is `sid = "Long Name/Short"`. It looks for each product's
directory under `Microsoft Kids` by either name (`TAGM::_FBuildFniHD`). To install a pack:

1. Copy the pack folder next to `3D Movie Maker` in the `Microsoft Kids` folder (for
   example `C:\Program Files\Microsoft Kids\Robots`).
2. Import the snippet from `mmactor pack Robots --reg robots.reg`:

   ```
   Windows Registry Editor Version 5.00

   [HKEY_LOCAL_MACHINE\SOFTWARE\Microsoft\Microsoft Kids\3D Movie Maker\Products]
   "345"="Robot Pack/Robots"

   [HKEY_LOCAL_MACHINE\SOFTWARE\WOW6432Node\Microsoft\Microsoft Kids\3D Movie Maker\Products]
   "345"="Robot Pack/Robots"
   ```

   On 64-bit Windows the 32-bit program reads the `WOW6432Node` key. The snippet writes
   both keys, and the unused one is harmless.

There is an alternative, which is how McZee's Cut installs add-ons: copy the `.3cn` and
`.3th` into the `3D Movie Maker` folder itself, with no registry step. The templates then
belong to sid 2, and movies made in retail refer to them as 3D Movie Maker's own. The
block numbering keeps them from colliding with the shipped chunks, but such movies no
longer name the pack, so a library without it reports a missing template rather than a
missing product.

### In our apps

- **Command line.** `--content DIR` can be repeated in every app, and `MM_EXTRA_CONTENT`
  holds a list of extra product directories, separated as `PATH` is. Each directory is
  added as a product (`Library::open_dirs`, `add_env_extras`, `add_dir`). A pack's own
  `products.tsv` gives its sid and registered title, whatever its folder is called and
  also inside a `Microsoft Kids` tree opened as a whole.
  - If the sid is already taken in the library, the pack gets a local sid (1024 and up,
    out of the 1–1023 a pack can have) and keeps its registration, so movies still bind
    it by name.
  - `SourceOverlay::bind` does this, as `TAGM::FAddStnSource` does. Unlike retail, it
    also rebinds a sid the library has when that product is not the movie's title and
    another product is, so a movie made with either of two packs sharing a sid gets its
    own.
- **Movie sources.** Adding an actor from a pack records the product's sid and title in
  the movie's source list (`GST` `kchidGstSource`), as retail does through
  `TAGM::FMergeGstSource`; `mm_edit::ops::ensure_source_in` writes the entry. An actor
  from a product without a registration (a folder without `products.tsv`, under a
  local sid) is refused (`MovieDoc::check_source`): the saved movie could not find it
  again.
- **Missing packs.** When a movie needs a product the library lacks,
  `Movie::require_products` names the product, and so does a failed lookup through
  `SourceOverlay::missing_message`. Retail asks for the product's CD by its long name
  instead (`TAGM::_FRetry` → `APP::FInsertCD`).
- **Editor.** The content panel has **Add content pack…**, which picks a pack folder and
  adds it to the open library (`Library::add_files`).
- **Web.** The content panel of the player, editor and actor viewer has **Pack…** (a
  `.zip` of a pack folder) and **Pack folder…**.
  - A pack added this way is kept in IndexedDB (`pack:<name>`, at most 256 MB) and
    added to every library loaded afterwards, in that tab and in later visits.
  - **Forget packs** removes them.
  - See [web.md](web.md#content-packs).

![The robot pack in the web actor viewer](img/web-pack-robot.png)

## Oracle and tests

- **Round trip** (`crates/mm-gltf/tests/round_trip.rs`, needs `MM_CONTENT_DIR`).
  - Each shipped template goes through `export_template` → glTF → `import` → a pack
    (sid 900) → `Library::open_dir`, and is compared with the original.
  - Compared exactly: flags, rest, action names, flags, cel counts and every `dwr`, body
    part sets and costume counts.
  - Compared CMTL by CMTL: every costume has one slot per part of its set, and every slot
    has an `MTRL` (retail's `BODY::SetPartSetCmtl` and `CMTL::Pbmtl` read each one
    unchecked). Each slot's `MTRLF`, texture, `TXXF` and accessory match the original's.
    Texels inside the shared range 10–155 match exactly. Shipped texels outside it are
    remapped into it by design, which a few textures (Airplane's) have.
  - Every body part's world matrix at every cel of every action is compared.
  - Renders are compared: 160×120 indexed BRender-faithful frames of the first, middle
    and last actions, at their first, middle and last cels, in the first and last
    costumes, from two sides.
  - **Tolerance:** at most 0.2% of a frame's pixels may differ, to allow for edge pixels
    that flip between two faces if a vertex moves by a 16.16 rounding step (glTF stores
    `f32`).
  - **Result for all 66 shipped templates** (`MM_ROUND_TRIP_ALL=1`, 24 s in release):
    all 1,462 frames are pixel-identical, the world matrices are equal everywhere, and
    every CMTL slot matches. The default run checks 9 templates (182 frames). An earlier
    version left `CMTL` slots of parts without a mesh empty (39 of the 66 templates); our
    renderer fell back to another material there, which showed as a few differing edge
    pixels, and retail would have crashed.
  - The pack holding all 66 is 33.1 MB, against `tmpls.3cn`'s 32.0 MB.
- **Writer** (`crates/mm-model/tests/real_data.rs`). Every template chunk in the content
  is decoded and re-encoded byte for byte: 13,774 of 13,774.
- **Fixture** (`crates/mm-gltf/tests/fixture.rs`).
  - A script-made `robot.glb` (9,296 bytes) has six parts, a textured face with a cut-out
    mask, a "Blue suit" variant, and "Wave" and "Walk" animations. Walk moves the root
    1 m.
  - The test checks the parts' parents, 2 costumes, 6 cels per action, flags, `dwr` (10/6
    units for Walk), the height, `--height` and `--step`, and that it renders.
  - `MM_REGEN_FIXTURES=1` rewrites the file. The test fails if the generator and the
    committed file differ.
- **Packs** (`crates/mm-gltf/tests/pack.rs`).
  - The template blocks hold every chunk, and replacing a template keeps its number.
  - Library side: the sid and registration are read back, the `TMTH`'s `TFC`, the exact
    `GOKD` bytes and the 72×72 `MBMP` with indices in 10–155 are checked, a merge with a
    sid collision gives a local sid, and removing a template works.
- **End to end** (`apps/edit/tests/cli.rs`): the worked example above.
- **Web**: headless Chromium. A pack zip is added in the actor viewer, its actor is
  listed and drawn, and it comes back from IndexedDB in a new tab and in the editor.
- **Fuzzing** (`crates/mm-gltf/fuzz`, target `gltf_import`, seeded with the fixture and
  a minimal `.gltf`). Every accepted file must write, load back and pose. 600 s locally
  (1.35 million runs) found four panics in the `gltf` crate (1.4.1), all now worked
  around before it sees the data:
  - an unchecked accessor index in its POSITION validation;
  - unvalidated animation channel targets and variant mapping materials;
  - an overflow in its GLB header check.

  One overflow in our cel count was also fixed. See [fuzzing.md](fuzzing.md).

## Retail compatibility

**Verified** against the shipped files and the source:
- The pack's chunk layout and tags match the shipped files: the template tree, `TMTH`/
  `PRTH` → `GOKD` → `MBMP`, `TFC` and `GOKD` bytes, the 72×72 size, the chids and
  creator tags.
- Our writer reproduces every shipped template chunk byte for byte.
- The registry key and value format come from `UTEST.CPP` (`_FReadTitlesFromReg`).
- The directory lookup comes from `TAGMAN.CPP` (`_FBuildFniHD`, `_PcrmSourceNew`), and
  the browser enumeration from `BROWSER.CPP` (`_FBuildThd`, `_FAddGokdToThd`).
- Movies record sources as `MOVIE.CPP` does.

**Assumed, not yet tried in retail.** No retail installation was available (Wine
without 3DMM), so these are unconfirmed:
- that retail lists and loads a pack;
- that it shows the thumbnails;
- that it opens movies using a pack.

The likely risks:
- block numbers above `0x40000000` (valid `CNO`s, but no shipped file uses them);
- prepared models with our computed normals and radius;
- the textures' index range.

## Limitations

- **Skinning** is rigid: a triangle follows its most weighted joint, so skin stretches
  into gaps at bends. A mesh to be imported is best split at the joints in Blender
  already.
- These are dropped or reduced, each with a warning:
  - morph targets (shape keys) are left out;
  - points and lines are left out;
  - `BLEND` transparency becomes a cut-out;
  - a `KHR_texture_transform` `texCoord` override is ignored;
  - only the base colour factor and texture are used (no metallic, normal or emissive
    maps).
- Colours are limited to the studio palette's 146 shared colours for textures and 17
  ramps for solid colours.
- A pack holds at most 256 templates, and its sid must be 1–1023.
- An animation becomes one action. 3DMM's per-action flags (e.g. moving only while the
  path moves) come from `3dmm_flags` or the defaults above.

## Next steps

- Backgrounds and rooms (`BKGD`, cameras, pre-rendered views and Z buffers) from glTF.
- Import from Unreal Engine (FBX or glTF from its exporter).
- Skinning beyond the dominant joint: blending at joints by extra bridging parts, or
  baking per-cel models (costly in `BMDL`s).
- Trying packs in retail 3D Movie Maker under Windows or Wine.
