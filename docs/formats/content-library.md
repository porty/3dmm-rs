# The content library: products, tags and thumbnails

3D Movie Maker does not load content files one at a time. It treats every content file of a
*product* as one big pool of chunks. Movies and studio browsers refer to chunks in that pool
through tags. This document describes how the original does it and how `crates/mm-content`
models it. References are to `Microsoft-3D-Movie-Maker`: `SRC/ENGINE/TAGMAN.CPP`,
`INC/TAGMAN.H`, `SRC/STUDIO/BROWSER.CPP`, `INC/BROWSER.H`, `SRC/STUDIO/UTEST.CPP` and
`SETUP/U/SETUP.STF`.

## Products and sids

A *source* (product) is a directory of content, identified by a numeric `sid`. Setup
registers products under
`HKLM\Software\Microsoft\Microsoft Kids\3D Movie Maker\Products`: each value is
`sid = "Long Name/SHORTNAME"`. 3D Movie Maker registers `2 = "3D Movie Maker/3DMovie"`
(`SETUP.STF` line 158). `APP::_FReadTitlesFromReg` loads these entries, and
`TAGM::FMergeGstSource` merges them (movies also carry their own list, `MOVIE.CPP`). The
product directory is found under the `Microsoft Kids` (or `MSKIDS`) directory by either
name (`TAGM::_FBuildFniHD`, `APP::_FFindMsKidsDir`). A CD uses the short name.

The installed layout is therefore:

```
Microsoft Kids/                 (or MSKIDS)
  3D Movie Maker/  or 3DMOVIE/  sid 2: *.3CN content, *.3TH thumbnails, *.CHK app files
  <other product>/              add-ons with their own sid
```

`TAGM::_PcrmSourceNew` opens *every* `*.3cn` file (`kftgContent`) in the product directory
into one `CRM` (chunky resource manager). `CRM::PcrfFindChunk` returns the first file, in
enumeration order, that contains a requested `(ctg, cno)`. Chunk numbers are allocated so
that the shipped files do not collide.

**Search order.** The original's order is whatever `FNE` (`FindFirstFile`/`FindNextFile`)
returns: name order on NTFS, directory (creation) order on FAT and on the CD. `mm-content`
always searches in case-insensitive name order, which is deterministic on every platform.
The two only differ when two content files of one product hold the same `(ctg, cno)`, which
the shipped content never does; third-party add-ons that collide can resolve differently
than on a FAT-installed original.

**Sids are registrations, not directory order.** The sid of an add-on is whatever its
installer wrote into the `Products` key, so it is installation specific. The sample movies
show this: their own source lists (`GST` `kchidGstSource` under the `MVIE`, merged by
`MOVIE.CPP` through `TAGM::FMergeGstSource`, which only adds unknown sids) record
`3 = Playdo/Playdo` in one movie and `5 = playdo1/playdo1`, `12 = The Playdo1/Playdo1` in
others, beside the fixed `2 = 3D Movie Maker/3DMovie`, `0 = This movie document` and
`1 = Your User Rolls`. A reference installation (3dmm-research) has `3 = N3DMM
EXPANSION/N3DMMExp`, `4 = Doraemon Character Kit/DORAEMON`, `5 = Expansions/EXPANSIONS`,
and v3dmm portable expansions share `6 = Virtual3dmm/v3dmm`.

| File | Holds |
|------|-------|
| `tmpls.3cn` | 66 `TMPL` (45 actors, 21 props) with their models, materials, actions |
| `mtrls.3cn` | 48 generic `MTRL` (+ `TMAP`) for the material browser |
| `bkgds.3cn` | 12 `BKGD` with cameras, palettes, lights, pictures, Z buffers |
| `snds.3cn`  | 714 `MSND` (+ `WAVE`/`MIDS`) |
| `tdfs.3cn`  | 5 `TDF ` 3-D fonts |
| `*.3th`     | browser thumbnails (below) |
| `3dmovie.ms`| the sample movie; its 63 `TMPL`s are 3-D text (`TDT `) |

## Tags (`TAG`, `INC/TAGMAN.H`)

```
struct TAG { long sid; PCRF pcrf; CTG ctg; CNO cno; }   // 16 bytes on file
```

`sid = ksidUseCrf (0)` means the chunk lives in `pcrf`, the file that holds the reference.
That is how a movie embeds its own 3-D text and imported sounds. `ksidInvalid (-1)` marks an
empty tag. On disk the `pcrf` field is meaningless. `TAGM::PbacoFetch` resolves a tag by
searching the source's CRM for `(ctg, cno)`. `TAGM::FBuildChildTag` resolves child
`(chid, ctg)` of a tag's chunk within the same source.

## Thumbnail files (`*.3th`, `kftgThumbDesc`)

The studio browsers (`BCL::_FBuildThd`) enumerate `*.3th` files in the product directory
(`FNET`), then in every sibling product directory. Each browsable item is a loner chunk whose
tag ends in `TH`. Its data is a `TFC` (12 bytes, `kbomTfc = 0x5f000000`):

```
struct TFC { short bo; short osk; union {
    struct { CTG ctg; CNO cno; };            // the content shown
    struct { ulong grfontMask, grfont; };    // text style toggles (TYTH)
    struct { CTG ctg; CHID chid; };          // child of the parent item's content
}; };
```

`BCL::_FAddGokdToThd` reads the TFC and turns it into a tag (sid of the directory, ctg,
cno). The item's `GOKD` child with chid 0 is the browser frame, and the `GOKD`'s `MBMP`
child (chid 0x10000) is the picture. If an item has no `GOKD`, the browser falls back to
the named parent chunk.

| File | Item tag | TFC refers to |
|------|----------|---------------|
| `actor.3th` | `TMTH` | `TMPL` (actors) |
| `prop.3th` | `PRTH` | `TMPL` (props) |
| `mtrl.3th` | `MTTH` | `MTRL` in `mtrls.3cn` |
| `bkgds.3th` | `BKTH` | `BKGD` |
| `bkgds.3th` | `CATH` (child of `BKTH`) | `{'CAM ', chid}`: a camera under the background |
| `sound.3th` | `SFTH`, `SMTH`, `SVTH` | `MSND` (sound effects, music, speech). The items are named. |
| `tbox.3th`, `actresl.3th` | `TBTH`, `TCTH`, `TZTH`, `TSTH` | `ctg = '....'` and a value (text box options) |
| `tbox.3th` | `TYTH` | `{grfontMask, grfont}` |
| `actresl.3th` | `TFTH` | `TDF ` fonts |

The thumbnail CNO usually equals the content CNO (`TMTH 0x2010` → `TMPL 0x2010`), but only
the TFC is authoritative.

Every shipped actor and prop thumbnail has the same 52-byte `GOKD` (a browser frame
without its own picture, cursor `0xC361`; `mm_gltf::pack::THUMB_GOKD`) and a 72×72 opaque
`MBMP`. `tmpls.3cn` has creator `CHMR`, `actor.3th` `CHMP`.

## Content packs

A content pack (`mmactor import`, [import.md](../import.md#content-packs)) is an add-on
product directory: `<short>.3cn` with the templates, `<short>.3th` with a `TMTH`/`PRTH`
→ `GOKD` → `MBMP` per template, and `products.tsv` with its registration. Its product
directory is named after its short name, as `TAGM::_FBuildFniHD` expects.

A product's content files share one pool of chunk numbers (`CRM::PcrfFindChunk` takes the
first file that has a `(ctg, cno)`). The browsers read `GOKD`s by number from one `CRM`
over every product's `.3th` files that hold the wanted item tag (`BCL::_FBuildThd`). So a
pack numbers every chunk of its template `k` in the block
`0x4000_0000 | (sid & 0x3FF) << 20 | (k & 0xFF) << 12`. The shipped numbers are below
`0x10000`. The same blocks
make a pack safe to copy into the `3D Movie Maker` folder itself (McZee's Cut's way of
installing add-ons, where they become part of sid 2).

Retail 1.0 under Wine ([retail-testing.md](../retail-testing.md)) lists a pack installed in
`Microsoft Kids` with its thumbnails, and plays and saves movies with its actors, props
and rooms, numbers above `0x40000000` included. With the pack's directory only at a
drive's root, movies using it open (content is found on any drive) but the browsers don't
list it: thumbnails come only from the product directory under `Microsoft Kids`.

## Editions

The US and UK discs hold the same content with the same chunk numbers; three of the files
above differ: `snds.3cn` (25 speech recordings), `sound.3th` (7 sound names) and
`tdfs.3cn` (a few 3-D letters). `mm_content::edition` recognises a copy's edition from
`sound.3th`'s and `tdfs.3cn`'s creator (`CHMP` US, `CHED` UK), checked against
`tdfs.3cn`'s chunk count, and `Library::with_edition` takes those files from either
edition's copy. See [editions.md](../editions.md).

## `mm-content`

* `ContentSource` is a trait (`describe`, `list`, `read`) with three implementations:
  `MemorySource` (any target, including wasm), `OnceSource` (in memory, each file handed
  over on its first read so the library doesn't hold it twice) and `DirSource` (not on
  wasm). `find_product_dirs` accepts a product directory, a directory containing `3D Movie
  Maker`/`3DMOVIE`, or a `Microsoft Kids`/`MSKIDS` tree.
* `Library::from_files` opens a tree held in memory, `(relative path, bytes)` pairs as a
  zip archive or a browser's folder pick delivers them (`memory::group_products`). Product
  directories are found as on disk after skipping wrapper directories: a top level holding
  only one directory (`content-files/…`, or the picked folder's own name) is looked at from
  inside it, unless that directory is `Microsoft Kids`/`MSKIDS`. Only content, thumbnail
  and application files are kept; a `products.tsv` at the top applies as for `open_dir`.
  The optional `zip` feature (`archive::ZipFiles`, pure Rust: `zip` + `flate2`'s
  `miniz_oxide`) reads an archive entry by entry, at most 2 GiB in all. The web apps use
  both (`docs/web.md`).
* `iso::IsoSource` reads content straight from an ISO 9660 image of the CD (`mm-iso`: a
  pure-Rust ISO 9660 + Joliet reader, no `unsafe`, limits on directory size, entry count,
  depth and file size, loops refused, and an overall budget for opening: 64 MiB of
  directory bytes read, a million records parsed, skipped ones included, and 16 MiB of
  paths, shared by the Joliet tree and the primary tree it falls back to; a directory
  overlapping one already read is listed but not read again; lookups by path and by directory are
  indexed; fuzzed by `iso_image`, see `docs/fuzzing.md`).
  `Library::open_iso(path)` / `from_iso` find the product directories inside the image as
  `find_product_dirs` does on disk (the US and UK discs: `3DMOVIE/`), sharing one open
  image between them. `Library::open_path` opens a directory or an `.iso`, and is what
  `from_env`, `--content` and `open_dirs` use. `iso::extract` pulls the wanted files out of
  an image held in memory (the web apps' *Zip or ISO…*), within the zip archives' limits
  (`iso::ExtractLimits`: wanted files, total and per-file bytes); records naming a wanted
  file's bytes again (the same extent, or one shifted into it) are left out, so what comes
  out is never more than the image.
* `locate` (not on `wasm32-unknown-unknown`) is how the programs find the content without
  being told, in this order: `--content` and `MM_CONTENT_DIR` (used as given: a wrong path
  is an error, not a reason to look elsewhere); `content = PATH` in the settings file
  (skipped when the path is gone); next to the programs (an `.iso`, `content/`, `3DMOVIE`,
  `3D Movie Maker`, `Microsoft Kids`, `content-files`; the first holding content); then a
  CD in a drive or an installed copy (drives D: to Z:, Program Files, then `C:\3DMOVIE` on
  Windows; `/Volumes` on macOS; `/media`, `/run/media`, `/mnt`, `/cdrom` on Linux), each
  drive or mount probed on its own thread within 1.5 s in all, so a dead network mount
  is passed over. The GUI apps use `locate_known`, without that last step: what it finds
  is offered in `mm_gui::content::content_picker`, not taken silently, and the choice is
  remembered (`Settings::remember_content`). The other places found next to the programs
  or on the computer, and the settings file's `content.us` and `content.uk`, are
  `Located::alternates`: looked at only when an edition asked for (`edition =`, `voices
  =`, `--edition`, `--voices`, `$MM_EDITION`, `$MM_VOICES`) is missing, or the movie
  player's View options menu opens ([editions.md](../editions.md)); nothing looks at them
  before. When nothing is found, the message names
  `--content`, `MM_CONTENT_DIR` and the settings file (writing nothing to find out where
  that is). `sample_movies` lists the CD's `SAMPLES` (inside an image, or next to an
  installed or copied content folder).
* The settings file is `3dmm-rs-settings.txt` next to the programs in a portable install
  (a folder that has that file or the zip's `PORTABLE.txt`; any writable folder, such as
  `~/.cargo/bin`, is not one), else, or when that can't be written, `settings.txt` in
  `%APPDATA%\3dmm-rs`, `~/Library/Application Support/3dmm-rs` or `$XDG_CONFIG_HOME/3dmm-rs`
  (`~/.config/3dmm-rs`); `MM_SETTINGS` overrides. Once written it stays there: it is read
  from there first, even if the programs' folder becomes writable later. In it `~` is the
  home folder, relative paths are relative to the file's folder (not the current
  directory), and paths inside that folder are written relative, so a portable folder
  can be moved with its content. On Windows a drive letter alone (`D:`) means that
  drive's root, and a drive-relative path (`C:foo`, which Windows takes from the current
  folder on that drive) is left out, with the reason in the not-found message.
* The apps write the settings file themselves: `content =` when the content is chosen in
  the picker, `soundfont =` when the player is given one (paths relative as above), and the
  movie player's preferences as it runs (`Settings::update_values`). Each write changes only
  its own keys' lines in place and leaves every other line byte for byte: comments, blank
  lines, `~` paths, lines left out as errors, their order and line endings. The player's
  keys are `player.sidebar` (`shown`/`hidden`, the movie list on wide windows),
  `player.speed` (`0.5`, `1`, `2` or `4`), `player.volume` (`0.00`–`1.00`) and
  `player.muted` (`yes`/`no`); an unknown or out-of-range value is ignored. The player
  writes only the keys it changed in that run, into the file as it is then (so two
  players open at once keep each other's choices), not at all in headless runs, with
  `--no-prefs` or `--audio-capture`. Every write goes to a new file beside it (readable
  only by its owner until it takes the old file's permissions; a new settings file keeps
  owner-only, 0600 on Unix) that is then renamed over it, so the file is never half
  written; temporary files a crash left behind are removed after an hour. A symbolic link
  is followed: its target is written and the link stays. Reading, changing and writing
  happen under an advisory lock on a `.NAME.lock` file beside the settings file, so two
  programs saving at once each keep their change. A program that can't get it within ten
  seconds says the settings are busy and writes nothing (reading goes on without it after
  two); one that can't make the lock file, or where locks aren't supported, does without.
  A file that isn't there is looked for again for a moment when its lock file is, and a new
  one is never written over a file found there after all: that is changed, or left alone if
  it can't be read. A settings file deleted with its lock file left is taken as deleted:
  the next place in the order is used. Where the folder can't be
  written to but the file can (a single file mounted into a container), the file is
  rewritten in place instead. On Windows a rename that another program's open handle
  blocks is tried again for half a second. A file that is there but can't be read, or
  isn't UTF-8 text, is never written over (the apps say so once), nor is a read-only one.
  A byte-order mark at the start of the file is ignored (and kept).
* `SourceTable` holds `sid = "Long/Short"` registrations. `SourceTable::builtin()` has the
  ones listed above (2 is authoritative; 3–6 apply only when a directory of that name
  exists). `Library::open_dir` uses it, overridden by a `products.tsv` in the opened
  directory (`sid<TAB>Long/Short` per line, `#` comments; the 3dmm-research SDL port's
  format, so an installation's registry can be copied). `open_dir_with` takes an explicit
  table. Each product directory's registration comes first from its own `products.tsv`
  (a content pack's): the entry naming the directory, or its only entry whatever the
  directory is called, so a renamed pack, or packs side by side in a tree, keep theirs.
  Otherwise it is the registration whose long or short name matches the directory's
  name. A directory opened directly that nothing names is taken to be 3D Movie Maker
  (sid 2); other unnamed directories get local sids that no movie uses. A registration
  whose sid is already taken keeps its title under a local sid.
  `SourceOverlay::bind(lib, sid, title)` is `TAGM::FAddStnSource`: it binds a movie's
  source-list entry to the directory with that name, unless the sid is already known.
  Unlike retail, a known sid whose product is not the title's (its directory, name or
  registration) is rebound when another product is: two packs may share a sid, and the
  movie's title says which one it was made with. Sid 2 is never rebound. The
  overlay belongs to the movie (`Crf::sources`, `Movie::sources`); the `Library` is never
  changed, so movies loaded from one shared library cannot affect each other.
* `Library::open_dirs` opens several directories: the first as above, each further one
  (a content pack or an add-on product directory) added with `add_dir`. Packs named in
  `MM_EXTRA_CONTENT` (a `PATH`-style list) are added by `from_env`, `open_dirs` and
  `add_env_extras`. `add_files` does the same for a pack held in memory (the web apps,
  the editor's *Add content pack…*). `merge` adds another library's products:
  - a product already present (the same directory name and sid) is skipped;
  - a product whose sid is taken gets a local sid from 1024 up (above every sid a pack can have), and keeps its
    registration so movies still bind it by name;
  - a directory taken for 3D Movie Maker only because it was opened directly (sid 2, no
    registration) gets a local sid too.

  Products are cheap to clone: they share their sources and opened files (`Arc`).
* `SourceOverlay` records the movie's sources that no directory matches (`missing`).
  `missing_message(sid)` names such a product, and `mm_movie::Movie::require_products`
  fails with it before playback.
* Files are listed once and opened lazily on first use (`OnceLock`). Lookups by file name
  are case-insensitive, so the uppercase CD layout (`TMPLS.3CN`) works. Content files are
  searched in case-insensitive name order.
* `Library::resolve(&Tag)` follows `TAGM::PbacoFetch` for product tags. A sid-0
  (`ksidUseCrf`) tag is an error there: it can only be resolved in the referencing file,
  `Library::resolve_in(&tag, &Crf)` (`Crf` = a name and an `Arc<ChunkyFile>`, e.g. the
  movie). `child_tag` / `child_tag_in` correspond to `FBuildChildTag`: the child of a sid-0
  parent is a sid-0 tag in the same file, the child of a product tag keeps its sid.
  `resolve_child_with` finds the child in the very file holding the parent.
* `Library::entries()` indexes, across all products: templates (actor, prop or 3-D text,
  from `grftmpl` and a `TDT ` child), `BKGD`, `MSND`, root `MTRL`s and `TDF `s. Each entry
  has its name, tag and file. `find_template` and `find_by_name` match names
  case-insensitively, and `find_template` also accepts a chunk number.
* `Library::thumbnails()` indexes every `*TH` item with its decoded `TFC`, `GOKD` and
  picture. `resolve_thumbnail` follows content and child references.

The real-data test (`crates/mm-content/tests/library.rs`) indexes 45 actors, 21 props,
12 backgrounds, 714 sounds, 48 materials and 5 fonts. It finds 1,085 thumbnail items, and
all 1,033 that reference content resolve.
