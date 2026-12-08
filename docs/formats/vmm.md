# v3DMM movies (`.vmm`)

v3DMM (Virtual 3D Movie Maker, 2004) is a community mod loader for retail 3D Movie Maker.
It lets a movie use *expansions*: actors, props, rooms, textures and 3-D fonts made by
users. A movie saved through v3DMM is a `.vmm`: the ordinary movie (a `.3mm`, see
[movie.md](movie.md)) preceded by a header naming the expansions it needs and the zips of
the ones it carries. `crates/mm-movie` reads it (`mm_movie::vmm`); `mmmovie`, the movie
player and the movie editor open it.

## Sources

- **v3DMM itself** is closed source. It was distributed as a freeware Windows installer
  (`v3dmm_014.exe`, an NSIS installer holding `v3dmmManager.exe`, `VFS.dll`,
  `physfs.dll` and patches for the retail executable). Its author's GitHub account
  has three repositories for it (`foone/v3dmm`, `foone/v3dmmManager`,
  `foone/v3dmmDLL`), but as of 2026-12-08 all three are empty and declare no licence.
- **7gen** (`github.com/foone/7gen`), the same author's toolkit for making expansions
  (Python 2), is GPL-2.0 (its file headers say "version 2 or later"). Its
  `code/vmmwrap.py` writes the container described below, and its converters
  (`bmp2vxp`, `obj2vxp`, `md2_to_vxp`, `background2vxp`, …) write expansions. We read it
  to confirm the layout; **none of its code is copied here** (this project is MIT).
- **3dmm-research** (a sibling port of the Microsoft source, MIT) has static-analysis
  notes on the manager and `VFS.dll` (`docs/tools/v3dmm-research.md`): the
  `Type=Portable` defaults (mount `v3dmm`, registration 6 `Virtual3dmm/v3dmm`), the
  marker checks, and that the patched executable sees the movie as if it began at the
  end of the header.
- The layout was then checked on every `.vmm` of the
  [community corpus](../community-corpus.md) (below).

## Layout

Integers are little-endian.

| Bytes | What |
|---|---|
| 5 | `v3dmm` |
| 1 | version, `01` (the only one known) |
| 4 | *count*: the dependencies, the base `3dmm` included |
| *count* × (4 + 2 + *len*) | per dependency: the size of the zip it carries (0: not carried), the name's length *len*, the name |
| per dependency with a size, in order | `F0 0B`, the zip (exactly *size* bytes), `FE EB` |
| the rest | the movie: a whole chunky file (`CHN2` …), to the end of the file |

- Every dependency record comes before every zip; the markers are not counted in the
  size. There is no movie length: the movie is what is left.
- Names are the expansions' display names (their `.cfg`'s `Name=`), single-byte text in
  the Windows code page. `3dmm` with size 0 is the base product.
- Size 0 also names a *library*: content installed separately that the file does not
  carry. Those seen are `3DMM Expansion Pack`, `Nickelodeon` and `Doraemon`, most likely
  the products movies list as `Expansions/EXPANSIONS`, `N3DMM EXPANSION/N3DMMExp` and
  `Doraemon Character Kit/DORAEMON` (see the corpus page's add-on table).
- 7gen writes sizes as signed 32-bit values; a reader should do its arithmetic in 64
  bits and check every size against the bytes there are.

## Expansions (VXP)

A carried zip is a v3DMM *portable expansion* (a `.vxp`), three files at its top level:

| File | What |
|---|---|
| `NAME.cfg` | text, `Key=Value` per line (LF or CRLF): `Name`, `Author`, `Original Author`, `Type`, and often `Content`, `Date`, `Generator` |
| `NAME.3cn` | content: an ordinary chunky file of 3D Movie Maker chunks |
| `NAME.3th` | browser thumbnails: `TMTH`/`PRTH`/`MTTH`/`BKTH`/`TFTH` → `GOKD` → `MBMP` ([content-library.md](content-library.md)) |

`Type=Portable` (every expansion seen) means v3DMM mounts it with all the others under
one product, `Virtual3dmm/v3dmm` at sid 6, so a movie's tags to expansion content all
have sid 6 and every portable expansion's `.3cn` is searched as one pool. Each
expansion picks its own chunk numbers (7gen draws them at random between 1,000,000 and
2³²−1), so they rarely collide; the content uses only the chunk types retail content
uses (`TMPL`, `BMDL`, `ACTN`, `GGCL`, `GLXF`, `MTRL`, `CMTL`, `TMAP`, `TXXF`, `TDF `,
`BKGD`, `CAM `, `GLLT`, `ZBMP`, `GLPI`, `GLBS`, …).

## What we do

`mm_movie::vmm`:

- `Container::parse` reads the header and checks each zip's markers and size against
  the file; anything that does not fit is an error. `find_movie` (the last `CHN2` whose
  header's file size reaches exactly to the end) is the fallback when the framing is
  damaged: the movie then plays without its expansions, and says so.
- `portable_library` reads the carried zips in memory, never on disk, and runs nothing:
  - members are chosen from the zip's directory before anything is inflated: only
    top-level `.3cn`, `.3th` and `.cfg` members are taken; members in folders, paths
    leaving the archive (`..`), other files (programs included), zips inside the zip,
    a second `.cfg`, a `.cfg` over 64 KiB and names already taken are listed as left
    out and never read; stored and deflated entries only, CRC checked
    (`mm_content::archive`);
  - budgets (`vmm::Limits`): 256 entries per zip, 16 content files per expansion (a real
    one has 2) and 8,192 in all (4,096 in a browser), 256 MiB per file and 1 GiB for
    everything inflated from a movie's expansions, `.cfg` files and expansions that
    then fail (a bad checksum) included (128 MiB and 384 MiB in a browser), at most
    4,096 expansions; what is over is left out with a warning. A member's output is
    also held to its declared size while inflating, so one whose directory entry lies
    stops there. A browser opens a `.vmm` of at most 128 MB (a `.3mm`: 256 MB), since the
    expansions are inflated beside it and the bytes before the movie are kept while it
    is open;
  - a zip that can't be read, or a file that is not a chunky file, is reported and left
    out; the movie still opens.
  Their `.3cn` and `.3th` files become one in-memory product, `v3dmm` at sid 6,
  registered as `Virtual3dmm/v3dmm` (so the editor records that title for content
  taken from it). Where two expansions hold a file of the same name (ignoring case), the
  first one's is used: v3DMM's VFS mounts with PhysicsFS in append order, so the first
  mount wins. (Within one zip, v3DMM's PhysicsFS picks one of two same-named records by
  its sorted lookup; we take the first and list the other.)
- `split` / `open` add that product to a copy of the library for that movie only (the
  library itself is never changed, so other movies don't see it), then load the movie.
  The movie's source list binds sid 6 by its title as for any content pack; if the
  library already has a product at sid 6, the carried one takes a local sid and the
  title rebinds sid 6 to it.
  If the library has v3DMM's portable source itself (a `v3dmm` folder, an installed
  v3DMM's expansions, or a product registered as `Virtual3dmm/v3dmm`), the two become
  one product for that movie, as v3DMM mounts every portable expansion under that one
  source: the carried files first, so on a name both have the carried one is used, then
  the installed files the movie does not carry. Opening a `.vmm` in v3DMM activates
  exactly the expansions the movie declares, an installed copy of one standing in for
  it; the carried bytes are that declaration. A note says the two were combined.
- `VmmInfo` keeps the bytes before the movie: `wrap` puts a movie saved again behind
  them, so the expansions are kept byte for byte.

The programs:

- `mmmovie info|render|video|audio|diff|dump` take a `.vmm`. `info` lists the
  expansions, their files and what was left out, and the libraries the file names but
  does not carry. Content a movie needs from a library that is not there is reported as
  for a `.3mm` (`--content` adds the pack).
- The movie player opens `.vmm` from its Open dialog, by drop (window and web page) and
  from the movie lists; the status line says how many expansions were read and which
  libraries are not carried, and the problems list says what is missing.
- The movie editor opens a `.vmm` with its expansions in the library, combined with an
  installed `v3dmm` folder as the player does (their actors,
  props, rooms and materials appear in the browsers while it is open) and saves it as a
  `.vmm` with the same header and zips: Save As offers `.vmm`, a `.3mm` name becomes
  `.vmm`, and any other name gets `.vmm` added (`Episode 1.5` saves as
  `Episode 1.5.vmm`), never over an existing file it was not given (a v3DMM wrapper
  under `.3mm` would be a file 3D Movie Maker can't read). A `.vmm` with damaged framing
  is refused there rather than saved without its expansions. The expansions are in the
  library only while that movie is open: a content pack added meanwhile stays, they
  don't. In a browser, a movie whose expansions alone are over the autosave's 64 MB is
  not autosaved.
  `mmedit` and `mm_edit::MovieDoc::open` refuse a `.vmm` with that reason.

## Not supported

- Libraries are not carried by the file: a movie using `3DMM Expansion Pack`,
  `Nickelodeon` or `Doraemon` content plays with that content missing unless its pack
  is added (`--content`, `MM_EXTRA_CONTENT`).
- `Type=` other than `Portable` (v3DMM's library and testing expansions, which name a
  mount point and registration of their own) are read as portable, with a note; none is
  known in a movie.
- Expansions are not changed in the editor: no adding or removing one from a movie, and
  no installing them for other movies, as v3DMM's manager does.
- The patched v3DMM executable changes two code comparisons and a startup screen whose
  effect is not known; nothing in the corpus needs engine behaviour retail lacks (no new
  actions, events or scripting: expansions are content only).

## The corpus

The [community corpus](../community-corpus.md) holds 29 `.vmm` files: 28 v3DMM movies
and one 82-byte macOS AppleDouble metadata file (`._` resource-fork stub) with a `.vmm`
name, which is not a movie. All 28 parse with the strict reader (no fallback), carrying
420 expansions in all (1 to 64 a movie), every one a three-file `Type=Portable` zip;
every zip reads and every `.3cn`/`.3th` is a valid chunky file. Each names
`3DMM Expansion Pack` as a library, 10 also `Nickelodeon` and 9 `Doraemon`.

Against the US retail disc, with only what each file carries added, all 28 load and
play to the end with no render error, and no expansion content (sid 6) is missing. None
plays complete, as each also uses a library it does not carry: all 28 miss
`3DMM Expansion Pack` content (word textures and 3-D fonts above all), 8 Nickelodeon and
5 Doraemon content. 13 need a room or actor template from a missing library, so
`mmmovie` and the player ask for its pack (`--content`); 15 open as they are. See the
[corpus page](../community-corpus.md).
