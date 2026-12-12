# Importing actors, props and rooms (glTF → content pack)

Status: phase 4a (actors and props) done 2026-12-02; phase 4b (rooms as backgrounds, see
[Rooms](#rooms)) done 2026-12-03; phase 4c (FBX and Unreal Engine, see
[Unreal Engine](#unreal-engine)) done 2026-12-04. `mmactor import` turns a glTF 2.0 file
(`.glb`, or `.gltf` with its files), for example Blender's export, or an FBX file, for
example Unreal Engine's, into an actor or prop template in a *content pack*. A content pack is an add-on product directory laid out like retail's.
Our actor browser, editor, players and web apps load packs, and so does retail 3D Movie
Maker 1.0, as an add-on product (tried under Wine; see
[Retail compatibility](#retail-compatibility)).

![An imported robot walking down MY-Street](img/import-robot.png)

*`crates/mm-gltf/tests/fixtures/robot.glb` imported, placed with `mmedit` and recorded
walking, as `mmmovie render` draws it (scene 0, frame 7, camera 3).*

Code: `crates/mm-gltf` (`import.rs`, `pack.rs`, `render.rs`, `quant.rs`, `fbx/`), the template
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
mmactor import <in.glb|in.gltf|in.fbx> --pack <DIR> [--name NAME] [--kind actor|prop]
               [--sid N] [--long-name NAME] [--scale U | --height U] [--step U]
               [--fps F] [--dither] [--max-texture PX] [--scene I]
               [--anim FBX]... [--keep-helpers]
```

- **The format** is told by the file's contents, not its name: binary or ASCII FBX, a
  `.glb`, or `.gltf` JSON. An FBX is converted to glTF in memory and imported the same
  way ([formats/fbx.md](formats/fbx.md)).
- **`--anim FBX`** (repeatable) adds the animations of another FBX file holding the same
  skeleton, as Unreal exports one animation sequence per file. Each file's animation is
  named after the file when Unreal called it "Unreal Take".
- **`--keep-helpers`** keeps nodes named as Unreal's collision hulls and sockets (`UCX_`,
  `UBX_`, `USP_`, `UCP_`, `SOCKET_`), which are left out of an FBX by default. (A
  glTF's nodes are all kept, whatever their names.)

- **A `.gltf`'s other files** (buffers, images) are read from its own directory only
  (`mm_gltf::import::read_relative`): URIs with `..`, an absolute path or a drive are
  refused, so an imported file cannot read anything else.
- **`--pack DIR`** is the product directory. It is created if missing, and its folder
  name is the product's short name.
- **`--sid N`** (1–1023) and **`--long-name`** apply only to a new pack. They are kept
  in its `products.tsv`. An existing pack keeps its registration: giving it a different
  sid or long name is refused (its templates are numbered from its sid, and movies bind
  it by its title), so start a new pack directory instead. Without `--sid`, the sid is a hash of the short name in 100–899.
  Retail's own sids are 0–2, and known add-ons use 3–12. The editor can't put content of
  two packs with one sid in the same movie ([edit.md](edit.md)).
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
| Skinned mesh | Cut into rigid pieces. Each triangle goes to the joint with the largest total weight over its corners, over every `JOINTS_n`/`WEIGHTS_n` set (Unreal writes two). Weights are read per vertex index, so coincident vertices keep their own. Each joint that gets triangles becomes a part, with its vertices brought into the joint's space by the inverse bind matrix. |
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
- **Renamed packs.** A pack directory renamed after it was made (a browser saves a
  second download as `Robots (1)`) keeps its registered short name, its
  `Robots.3cn`/`.3th` and its `products.tsv`: `Pack::open_or_create` opens the
  registered name's files, and new blocks avoid every number used by any `.3cn` or
  `.3th` in the directory.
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

This is what `scripts/retail/retail.py pack` does, and retail then lists the pack's actors
and props (under Wine, [retail-testing.md](retail-testing.md)). With the folder anywhere
else (say `C:\Robots`), movies using the pack still open, but the browsers don't list it.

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
- **Editor.** **File ▸ Add content pack…** picks a pack folder and adds it to the open
  library (`Library::add_files`); a `.zip` of a pack folder dropped on the window does the
  same.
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

**Seen in retail** (3D Movie Maker 1.0 under Wine, US disc, the robot fixture installed
with the generated `.reg`; [retail-testing.md](retail-testing.md)):
- the actor and the prop are listed in the actor and prop browsers with their thumbnails;
- the actor is placed, its actions are listed by name and previewed, a path is recorded
  and its costume changed; it animates and is shaded as our renderer draws it (stepped
  frames differ in 0.02–0.17% of pixels);
- a movie saved by retail with it names the pack (`345 "Robot Pack/Robots"`), and
  `mmedit check` reads it without warnings; a movie made by `mmedit` with it opens and
  plays;
- chunk numbers above `0x40000000`, our precomputed normals and bounds, and the sid
  registration all work;
- without the pack installed, opening such a movie asks for the pack's "CD" by its long
  name ("Robot Pack"); with its `.3cn` damaged, retail says it can't open the file.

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

## Rooms

`mmbkgd import` turns a glTF scene (a room modelled in Blender and exported as `.glb`),
or an FBX scene (an Unreal level, see [Unreal Engine](#unreal-engine)), into a
**background** (`BKGD`) in a content pack. Each camera in the file becomes one of
its camera views. The scene browser lists it, the editor switches between its views,
actors stand in it and are hidden behind its objects, and the players play movies made
in it. Code: `crates/mm-gltf/src/room.rs` (`import_room`), `pack.rs`
(`Pack::add_background`), the background writer `crates/mm-bkgd/src/build.rs`
(`NewBackground`), `apps/bkgd` (`mmbkgd import`, `mmbkgd pack`).

![The robot behind the imported room's cube](img/imported-room.png)

*`crates/mm-gltf/tests/fixtures/room.glb` imported, the robot added behind the cube with
`mmedit`, as `mmmovie render` draws it (camera "Front"). The cube's depth in the room's
`ZBMP` hides the robot's lower body.*

### Worked example

```sh
R=crates/mm-gltf/tests/fixtures/room.glb      # made by crates/mm-gltf/tests/room.rs
mmbkgd import $R --pack Rooms --name "Test Room" --long-name "Room Pack" --sid 346 --preview prev
#  added "Test Room Background" as BKGD 0x55A00000 in Rooms/Rooms.3cn (product "Room Pack/Rooms", sid 346)
#    floor at 0.000 m, 1 light(s), 236 palette colours
#    view 0 "Front": at (0.0, 16.0, 36.0), fov 45.8°, 2 placement points
#    view 1 "Corner": at (32.0, 22.0, 32.0), fov 45.8°, 2 placement points
mmactor import crates/mm-gltf/tests/fixtures/robot.glb --pack Rooms   # actors can share the pack

C="--content $MM_CONTENT_DIR --content Rooms"
mmedit $C new room.3mm --title Room --bkgd "Test Room Background" --cam 0
mmedit $C actor room.3mm add 0 Robot --at 0,-15        # behind the cube
mmedit $C check room.3mm                               # 1 pictures, 0 warnings
mmmovie $C render room.3mm -o out                      # docs/img/imported-room.png
mmbkgd pack Rooms                                      # list; --remove NAME removes
```

The import takes 0.15 s (release build, two views, 3× supersampling). `--preview DIR`
writes each view's picture, depth buffer and thumbnail as PNGs.

### `mmbkgd import`

`mmbkgd import FILE --pack DIR [options]` adds the room, or replaces the background of
the same name in place (it keeps its chunk number, so movies made with it see the new
one). It lives in `mmbkgd`, beside the tools that read backgrounds, rather than as a
third `--kind` of `mmactor import`: a room shares nothing with a template but the glTF
reader and the pack. Options:

| Option | Default | Meaning |
|---|---|---|
| `--name` | the file's name | background name; " Background" is appended as on every shipped one, and the browser shows the part before it |
| `--ss N` | 3 | supersampling per axis (1–8) for anti-aliasing |
| `--dither` | off | Floyd–Steinberg dithering into the palette |
| `--auto-cameras N` | — | a file without cameras is refused; with this, N cameras are placed in a ring at eye height looking at the middle of the room |
| `--floor M` | found | the floor's height in glTF metres |
| `--scale U` | 10 | 3DMM units per metre (the actor importer's, so imported actors fit) |
| `--sky RRGGBB` | 000000 | colour where no geometry is |
| `--ambient F` | 0.25 | how dark a fully unlit surface gets, relative to its lit colour |
| `--max-texture N` | 1024 | larger textures are scaled down |
| `--scene N`, `--sid`, `--long-name` | | as for `mmactor import` |
| `--preview DIR` | | also write PNGs of every view, depth buffer and thumbnail |
| `--keep-helpers` | off | keep Unreal's collision hulls and sockets (`UCX_`…, `SOCKET_`), which are left out of an FBX |

### Mapping

- **Cameras → `CAM`.** Every perspective camera node of the scene is a view, named after
  the node (shown by `--preview` and the import summary; retail stores no view names).
  - The matrix is the node's world transform made rigid (Gram–Schmidt, scale dropped;
    glTF and BRender both look down −Z with +Y up), translated so the floor is y = 0,
    in 16.16.
  - `aFov` is the glTF `yfov`. BRender's `field_of_view` is the vertical angle: the
    shipped views and `BWLD::SetCamera` use it with `aspect = 544/306`. A camera whose
    `aspectRatio` is not 16:9 keeps its vertical angle and gets a warning.
  - Hither 1 and yon 5000, as in all but one shipped view. They fix `A` and `B` of the
    depth formula below. A glTF `znear`/`zfar` is not used: actors are clipped with the
    background's planes, so they must stay retail's.
  - Orthographic cameras are skipped with a warning.
- **Pictures → `MBMP`.** Each view is rendered by our own rasteriser at 544×306 (the
  size of every shipped picture, `kdxpWorkspace × kdypWorkspace`), `--ss`² samples per
  pixel, box-filtered, in linear light. The `MBMP` has the shipped rectangle
  `(-544, -306, 0, 0)` and fill 0, and is KCD2-packed as in `bkgds.3cn`.
  - Materials: base colour factor and texture (bilinear, repeating), alpha mask and
    blend as cut-outs, double-sided, `KHR_materials_unlit`, emissive factor.
- **Palette → `GLCR`.** The pictures use indices 10–245, as all shipped ones do.
  - 10–155 are the shared colours, as all 12 shipped `GLCR`s have them: `SOCPAL`'s,
    except index 12, which is (239, 239, 239) in every shipped background where `SOCPAL`
    has (254, 255, 255) (`mm_bkgd::build::shipped_shared_colours`, checked by
    `shipped_palettes_share_indices_10_to_155`). Actors, props and thumbnails keep their
    colours in the room exactly as in a shipped one.
  - The 90 colours of 156–245 are the background's own: median cut over a 5-bit
    histogram of all its views, weighted by how badly the shared colours serve each
    bin, then eight rounds of k-means with the shared colours fixed.
  - The `GLCR` holds 236 entries from `bIndexBase` 10, like every shipped one.
- **Depth → `ZBMP`.** The same triangles are drawn by `mm-render`, our BRender
  renderer, with the view's camera as `Camera::from_record` makes it from the stored
  `CAM`. Each pixel gets `floor(32768·(A − B/d))` (`A`, `B` from hither and yon, `d` the
  distance along the view axis), and 0xFFFF where nothing is. That is exactly what an
  actor's pixel is compared with, so an actor is hidden exactly where the `ZBMP` says
  the room is nearer.
  - The meshes are built once (one per material) and drawn for every view.
  - The picture and the depth buffer cover the same pixels: the colour pass clips at
    the planes `mm-render` clips at (BRender's z′ = 0, about 2 units, and yon), and a
    cut-out material whose colour alone is below its cutoff (glass) writes no depth.
    They can differ only at anti-aliased edges (`--ss` > 1) and at the edges of
    textured cut-outs (bilinear in the picture, nearest texel in the depth).
- **Lights → `GLLT`.** `KHR_lights_punctual` directional lights become direct lights
  (`BR_LIGHT_DIRECT`), point lights point lights. Spot lights become point lights with a
  warning: `BKGD::_SetupLights` sets no cone angles, so a spot would light nothing.
  Every light is white with `rIntensity` 1.0, as every shipped one is (`_SetupLights`
  makes them `kbrcLight`; glTF colours and intensities are dropped with a warning).
  Without lights, two direct lights are placed relative to the first camera, from the
  upper right front and upper left front, like the shipped backgrounds' pairs.
  - What the lights change in retail: only actors with solid-colour materials, which
    BRender shades along their palette ramps. Textured actors are unlit (their shade
    table rows are identity). The room render uses the same lights with the same
    Lambert terms, and maps the light level at which a ramp shows its "true" colour (two
    thirds up the ramp) to the material's own colour, so solid actors and the room look
    alike under the lights.
- **Floor and placement.** 3DMM places and drags actors on y = 0. The floor is
  `--floor` if given, else the largest upward-facing horizontal surface of the first
  floor node that has one (a node with a word of its name starting with `floor` or
  `ground`, such as `Floor.001` or `GroundPlane`, not `Background wall`), else of the
  whole scene. Surfaces are grouped in 1 cm height bands, and the floor is the winning
  band's area-weighted mean height. The scene is moved so it is at y = 0. Each view gets two placement points (`apos` and one `rgapos`, as 184 of the
  188 shipped views have): visible floor near the bottom middle of the picture, where
  the shipped first points are, then to one side. A point counts as visible when the
  `ZBMP` shows the floor there, not something in front of it. When the scan finds too
  little floor, points ahead of the camera or beside the first are tried for one that
  nothing hides, and the import warns that they are guesses.
- **Thumbnails → `.3th`.** A `BKTH` (`TFC` → the `BKGD`) with a `CATH` per view (`TFC` →
  `CAM` chid *i*) → `GOKD` (the 52 shipped bytes) → 128×72 `MBMP` at chid 0x10000, in
  the shared colours 10–155. The `BKTH`'s own `GOKD` (chid 0) is the first view's, as in
  `bkgds.3th`. The editor's scene browser and camera strip read these.
- **Numbering.** A background takes a pack block like a template (`BKGD` and `BKTH` at
  the block's first number, its `CAM`/`MBMP`/`ZBMP`/`GLLT`/`GLCR` in the block, the
  view thumbnails at first number + *i*), so rooms and templates share one pack without
  collisions (256 of them together).
- **Budgets** for hostile files: 512 MB input, 64 cameras, 64 lights, 4,096 materials,
  2 M triangles, `--ss` at most 8.
  - Textures: each image source (buffer view or file) is decoded once and scaled to
    `--max-texture`, and all of them together hold at most 16 M texels (4 bytes each,
    `RoomOptions::max_texels`).
  - Rasterising: a budget of 2·10⁹ units (`RoomOptions::max_raster`). A pixel tested
    costs 1, a pixel shaded 1 per light, and each view's buffers count in full. A
    23 KB file of 300 full-screen layers and 64 lights is refused after about 9 s.

### Tests

A retail background is pre-rendered pictures without geometry, so it cannot be
exported to glTF and imported back. The checks are instead:

- **Writer, byte for byte** (`crates/mm-bkgd/tests/real_data.rs`,
  `backgrounds_rebuild_byte_for_byte`). All 12 shipped backgrounds are decoded into
  `NewBackground`s and written again: 612 of 612 chunks (`BKGD`, `BDS`, `GLLT`, `GLCR`, 188 `CAM`
  rebuilt from their float fields with `CameraRecord::from_fields`, 188 `MBMP`
  re-encoded from their pixels, 188 `ZBMP` from their words) are identical, packed or not
  as shipped.
- **The depth formula on the shipped data** (`shipped_depth_words_follow_the_formula`):
  for 506,126 (view, word) pairs, 20,236 distinct words, the word at the middle of its
  depth bucket maps back to itself.
- **A known room** (`crates/mm-gltf/tests/room.rs`, fixture `room.glb`, 8,144 bytes,
  regenerated with `MM_REGEN_FIXTURES=1`): an 8×3×8 m room, checkered textured floor,
  a red 1 m cube, two pillars, cameras "Front" and "Corner", one directional light.
  - The views, palette (studio colours at 10–155), index range, lights, planes, field
    of view and placement points on the floor.
  - Camera mapping and depth: the cameras are where the file put them, and 13 known
    surface points (cube faces, walls, floor) project to pixels whose `ZBMP` word is
    within 1 of the depth of the ray through that pixel to that surface.
  - An actor-renderer quad laid on the cube's front face has the `ZBMP`'s depth at all
    7,454 pixels it covers, 0 words off.
  - The robot 1.5 m behind the cube, drawn over the view by the actor renderer: 1,530
    pixels are hidden by the room exactly where the room is nearer, 2,563 show, none
    hidden above the cube.
  - The lights seed (spot, point, directional; a floor node with an upright triangle):
    light types, the floor height, the no-camera error and `--auto-cameras 3`.
  - Re-import keeps the number and the file sizes; removing takes the thumbnails too.
  - Hostile and awkward files: 200 image entries aliasing one buffer view are one
    texture, distinct big images stop at the texel budget
    (`texture_memory_is_bounded`); more than 4,096 materials are refused; glass panes
    write no depth (`invisible_glass_writes_no_depth`); a wall nearer than the hither
    clip and a floor past yon leave no pixel with colour but no depth
    (`colour_and_depth_clip_alike`, 74,228 such pixels before the fix); the floor
    height is exact (`floor_height_is_exact`); floor names match by word
    (`floor_node_names`); placement fallbacks warn and avoid occluders; the raster
    budget counts lights (`raster_budget_counts_lights`).
- **End to end** (`apps/edit/tests/cli.rs`, `imported_room_hosts_a_movie`): a new movie
  in the imported room, the robot behind the cube, `check` passing, and the product
  named when the pack is missing.
- **Scene browser** (`apps/editor/src/browse.rs`, `imported_room_in_the_browser`): the
  room is listed under its short name with a thumbnail and two camera thumbnails.
- **Web** (headless Chromium, local build): the pack zip added in the editor lists the
  room in the scene browser, a scene is made in it, and the player plays a movie made in
  it with the robot behind the cube ([web.md](web.md#content-packs)).
- **Fuzzing** (`room_import`, seeded with `room.glb` and a lights `.gltf`): every
  accepted file must write as a `BKGD` that loads back with every view decoding. 300 s
  locally: 274,562 runs, no crashes, slowest input under 1 s.

### Retail compatibility

**Verified** against the shipped files and the source: the chunk graph `BKGD::_FInit`
and `FSetCamera` read; every record and image chunk, which our writer reproduces byte for
byte for all 12 shipped backgrounds; the padding bytes of the shipped records
(`BKGDF` 0x5C/0x77F8, `CAM` 0x4E5F), which new backgrounds copy; the 544×306 size, the
picture rectangle, KCD2 packing; the palette layout; the depth formula (on every shipped
word); the `BKTH`/`CATH`/`GOKD`/`MBMP` thumbnail tree (`bkgds.3th`).

**Seen in retail** (under Wine, [retail-testing.md](retail-testing.md)): the room is
listed in the scene browser with its scene and camera thumbnails, both views work, the
robot is hidden behind the cube where the room's depth says so, and a movie made in it
by `mmedit` opens, plays and is saved by retail. This needed a fix: rooms were written without
a `BDS`, and retail then refused every movie using them **without any message**
(`BKGD::FAddTagsToTagl` asks for `BDS`, `GLLT`, `GLCR` and `CAM` 0). Rooms now always
have a `BDS` (with an invalid sound tag). **Packs with rooms imported before 2026-12-03
must be imported again.**

### Limitations

- No default sound (the `BDS` has none): `--sound` would need the pack to carry an `MSND` with its
  own numbering and browser entry; left for later.
- glTF light colours, intensities, ranges and spot cones are dropped (retail's lights are
  white, unattenuated, without cones). No shadows.
- Only base colour, alpha, emissive and unlit are used from materials (no metallic,
  roughness or normal maps), and lighting is Lambert only.
- The thumbnails use the studio's 146 shared colours, as retail's do, so they are
  less faithful than the views.
- A view's picture is 544×306 whatever the output: higher-resolution video export
  upscales it.

## Unreal Engine

Actors, props and rooms made in Unreal Engine come in as FBX, the format Unreal exports
and imports itself. Unreal's glTF exporter plugin works too, through the glTF path. The
FBX reader is described in [formats/fbx.md](formats/fbx.md). This section covers what to
export from Unreal and what comes across.

![The Unreal-style robot walking in the Unreal-style room](img/unreal-import.png)

*`crates/mm-gltf/tests/fixtures/ue_robot.fbx` (a rigged robot that waves and walks)
placed with `mmedit` and recorded walking in `ue_room.fbx` (two cameras, a light, a
`UCX_` hull, left out), as `mmmovie render` draws it (camera "Front"). Both were made in
Blender with Unreal's FBX settings (`scripts/blender/unreal_fixtures.py`).*

### Exporting from Unreal

| What | In Unreal | Import |
|---|---|---|
| Prop | Static mesh: Asset Actions → Export → FBX | `mmactor import SM_Crate.fbx --pack P --kind prop` |
| Actor | Skeletal mesh: Export → FBX (the mesh, its skeleton, LODs) | `mmactor import SKM_Hero.fbx --pack P` |
| Its actions | Each animation sequence: Export → FBX (one file each, the skeleton and the motion) | `mmactor import SKM_Hero.fbx --anim Walk.fbx --anim Idle.fbx --pack P` |
| Actor in one file | An animation sequence with "Export Preview Mesh" | `mmactor import Walk.fbx --pack P` |
| Room | A level: File → Export All (or Export Selected) → FBX | `mmbkgd import Level.fbx --pack P` |
| Any of these | File → Export → glTF (the glTF Exporter plugin) | as for glTF |

Name the camera actors: the views take their names. Unreal's FBX options can stay at
their defaults; collision may stay on, because the hulls are left out. Material baking
needs a renderer and is not needed.

`scripts/unreal/export_samples.sh` does all of this headless (no window), for
re-checking against a new Unreal version ([below](#checked-against-unreal-engine-58)).

### Mapping

Unreal's conventions are read as Unreal means them:
- **Axes and units.** Z up, centimetres, from `GlobalSettings`. A 180 cm mannequin
  becomes 18 units, like a shipped actor.
- **Collision and sockets.** `UCX_`, `UBX_`, `USP_`, `UCP_` and `SOCKET_` nodes are left
  out, with a warning, unless `--keep-helpers` is given. This is for FBX only: in a glTF
  such names are ordinary nodes.
- **Levels of detail.** `LOD0` is kept and the other levels are left out.
- **The skeleton.** Bones are parts: each triangle goes to its most weighted bone, over
  all eight influences. A mesh beside its skeleton is attached to it.
- **Root motion.** The `root` bone's travel becomes the action's distance per cel (the
  glTF rule, [Mapping](#mapping)): a walk walks along the path.
- **Sequence names.** Unreal calls every exported sequence "Unreal Take", so the action
  takes the file's name.
- **Material slots** become materials. A slot's material is a costume only through
  `KHR_materials_variants` (glTF), which FBX cannot carry, so an FBX actor has one
  costume.
- **Materials.** Unreal writes each material's constant base colour; a procedural
  material (Unreal's grid) comes out as FBX's default 0.8 grey. Textures are its baked
  or source PNG, JPEG, TGA or BMP files, embedded or beside the FBX.
- **Cameras.** Unreal's cameras keep their horizontal field of view: Unreal writes the
  focal length for it against the film's height, and the reader allows for that.

From Blender, the export Unreal expects is FBX, Forward X, Up Z, Apply Unit, no leaf
bones, "All Actions" (`scripts/blender/unreal_fixtures.py` shows the settings in full).
Three things are worth knowing:
- **Unit scale.** With the scene's unit scale at 0.01 (centimetres, as for Unreal),
  Blender's FBX is right, but its glTF exporter ignores the unit scale, so the same
  scene's `.glb` is 100 times too large; import it with `--scale 0.1`.
- **Several animated objects.** Blender 4.4 and later keep an animation that moves
  several objects (not bones) as one action with a slot per object. Its FBX "All
  Actions" export gives every object the first slot whose curves fit it, so every
  object moves like the first. Export an armature instead, or one file per action as
  `scripts/blender/gltf_to_fbx.py` does.
- **Texture rotation.** Blender writes a texture's rotation in radians where FBX means
  degrees. The reader knows Blender's files by their creator and reads radians there,
  as Blender's own importer does.

### Checked against Unreal Engine 5.8

The importer was checked against real exports from Unreal Engine 5.8.4 for Linux. The
exported files are Epic's content, under the Unreal Engine EULA: they are not in the
repository. `scripts/unreal/export_samples.sh` makes them again under `target/unreal/`.
It works on a throwaway project holding the templates' mannequins and LevelPrototyping
meshes. It runs `UnrealEditor-Cmd` with `-RenderOffScreen` and no display:
`-run=pythonscript` and `-nullrhi` crash on skeletal mesh export. It points `HOME` under
`target/unreal/` and turns crash reports and usage data off. Running it writes:
- the asset files;
- `~/.zen/History` and `~/.zen/States`, which Unreal's Zen server keeps in the real home
  whatever `HOME` says;
- `Engine/Intermediate` inside the engine;
- `/tmp/Zen_<pid>_Startup` and `/tmp/UnrealEditor-Cmd`, which the script deletes
  afterwards, and `/tmp/UnrealBuildTool`, which it leaves for Unreal's other users.

The editor may crash while shutting down after the script has finished, so the script
judges the run by its log. It turns core dumps off (`ulimit -c 0`) for the editor:
otherwise each run leaves a 150–650 MB core with systemd-coredump, which only root can
delete. `crates/mm-gltf/tests/unreal_exports.rs` (`MM_UE_EXPORTS=
target/unreal/out`) imports each FBX and compares it with Unreal's glTF export of the
same asset.

**Verified** (UE 5.8.4, FBX 2020.2, binary 7.7):

| Export | Result |
|---|---|
| Static meshes (LevelPrototyping cube, chamfered cube, cylinder, ramp, plane) | The same as Unreal's glTF, pixel for pixel. Each `UCX_` hull is left out, and the prop is named after the mesh. |
| Skeletal meshes (SKM_Manny_Simple, SKM_Quinn_Simple) | 79 and 81 parts, as in the glTF. At rest, within 0.016% of the glTF's pixels. `LOD1` and `LOD2` are left out. |
| A mesh file plus a sequence file, and the sequence exported with its preview mesh | Identical. The action is named after the file. |
| MF_Unarmed_Walk_Fwd (Quinn's) | Within 0.07% of the glTF at every cel compared. Its root motion (4.5 m forward on `root`) becomes the action's travel, about 50 units; Unreal's glTF has the root locked, and its 25 units come from the rest of the skeleton. |
| MF_Unarmed_Jog_Fwd | Its root motion (10.6 m forward on `root`) becomes the action's travel, 115.6 units over 12 cels. Unreal's glTF has the root locked, so poses away from the start differ by that offset. |
| MM_Idle (Manny's, previewed on Quinn) | The FBX keeps the track as authored. Unreal's glTF evaluates it on Quinn, with the pelvis translation retargeted ×1.029 (Quinn's pelvis height over Manny's), so they differ by 3–4% of pixels. |
| A level: floor, two walls, a crate, two cameras, a point light | The views are named after the camera actors ("Front", "Corner"; Unreal's glTF calls both "CameraComponent"). Camera matrices and fields of view are the same as the glTF's, the light is in the same place, and the four hulls of the placed meshes are left out. The pictures differ by 14–20%, because Unreal writes its procedural grid material as 0.8 grey in FBX and white in glTF. |

Unreal's FBX keys every 1/30 s with cubic, auto-tangent keys, and its glTF samples are at
the same times with the same values.

**Assumed, not checked against Unreal:**
- ASCII FBX (Unreal writes binary);
- FBX before 7.7 from older Unreal versions;
- morph targets and vertex colours (left out either way);
- sockets (`SOCKET_`, which content creation tools write for Unreal);
- textured Unreal materials (the samples' materials are procedural);
- spot and directional lights from a level;
- "Map Skeletal Motion To Root" and "Export Local Time" set otherwise.

The FBX semantics for these come from the FBX SDK's documentation and Blender's files.
Blender's FBX was checked separately:
- the fixtures below, against Blender's own glTF of the same scene;
- shipped templates through Blender, against Blender's glTF of the same scene and the
  original (the round trip in `round_trip.rs`, Blender 5.2, 2026-12-04):

| Template | Frames | Worst vs Blender's glTF | Mean vs original | Blender's glTF mean vs original |
| --- | ---: | ---: | ---: | ---: |
| Cube | 50 | 0.083% | 0.036% | 0.009% |
| Airplane | 50 | 0.052% | 0.016% | 0.000% |
| Gabriel | 196 | 0.474% | 1.044% | 0.864% |
| Wanda | 194 | 0.302% | 0.781% | 0.621% |
| Sasha the Dog | 62 | 0.385% | 3.425% | 3.343% |

  Figures are differing pixels per frame. The loss against the original is mostly
  Blender's own (its glTF round trip loses nearly as much); the FBX adds at most 0.2%.

### Tests

- **`crates/mm-gltf/tests/fbx.rs`** — the cross-format oracle. It uses Blender-generated
  fixtures (`tests/fixtures/ue_robot.fbx`, `.glb`, `ue_room.fbx`, `.glb`, made by
  `scripts/blender/unreal_fixtures.py` with Unreal's FBX settings):
  - the robot from FBX against its glTF twin: the same parts, actions, cels and step
    distances; posed parts within 6·10⁻⁸ units; 0 pixels differ over 18 frames;
  - the room: the same views, camera matrices, fields of view and light; at most 0.001%
    of picture and depth pixels differ;
  - the same robot as ASCII and as binary 7.5 with 64-bit offsets;
  - its animations as separate files;
  - axes and units, LOD groups, helpers, pivots and pre-rotation, the curve
    interpolation modes, stacks merged by name, "Unreal Take", texture transforms and
    names with control characters;
  - hostile files (zip bombs, deep nesting, huge counts, bad offsets, cyclic
    connections, budgets, paths outside the folder), each refused with an error.
- **`round_trip.rs`, `shipped_templates_survive_blender_fbx`** (needs `MM_CONTENT_DIR`
  and `MM_BLENDER`) takes shipped templates through glTF and Blender into FBX
  (`scripts/blender/gltf_to_fbx.py`, Unreal's layout: a mesh file and a file per action)
  and imports them back. It checks the template's name, flags, part sets, action names
  and cel counts. Pictures must match Blender's own glTF export of the same scene within
  0.5% per frame, and the original within 2% on average.
- **`unreal_exports.rs`** (`MM_UE_EXPORTS`) compares real Unreal exports, as above.
- **`apps/edit/tests/cli.rs`** places the FBX robot in the FBX room with `mmedit`,
  records it walking, and `mmedit check` passes.
- **Fuzzing.** The `fbx_import` fuzz target is in [fuzzing.md](fuzzing.md).

## Next steps

- A default sound for imported rooms (`--sound`), and per-view lighting.
- Skinning beyond the dominant joint: blending at joints by extra bridging parts, or
  baking per-cel models (costly in `BMDL`s).
