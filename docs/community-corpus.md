# The community movie corpus

A local collection of about a thousand movies made by 3D Movie Maker users, used to test
our decoder and player on real files: files saved by every edition and language, with
add-on content, damaged ones, and movies far longer than the shipped samples. Nothing of
it is in the repository. This page covers where it comes from, how to fetch it, what the
index holds, and the regression harness.

## Source and rights

The Internet Archive items `3dmmA` to `3dmmZ` (I and J are `3dmmI1` and `3dmmJ1`) are a
2019–2020 mirror of the gallery of the defunct 3dmm Studio site: 962 zips, 2.83 GB, most
holding one movie. Each item's metadata (`https://archive.org/metadata/<item>`) lists its
zips with sizes, MD5 and SHA-1.

The movies are their authors' work, and the mirror states no licence. **Use them for local
testing only.** Never commit or redistribute a movie or anything derived from one:
frames, renders, audio, indexes, per-movie hashes or per-movie results. `target/` is
ignored by git, so the default store stays out of commits. Documentation (this page
included) gives only aggregate numbers and no titles or authors.

## Fetching

`scripts/community/community.py` (Python standard library only, plus Info-ZIP `unzip` for
a few old zips):

```sh
python3 scripts/community/community.py list --items B           # what an item holds
python3 scripts/community/community.py fetch --items A,B --count 20   # a subset
python3 scripts/community/community.py fetch --max-bytes 200M         # another subset
python3 scripts/community/community.py fetch                    # everything (~2.8 GB)
python3 scripts/community/community.py status
python3 scripts/community/community.py extract --again          # redo every extraction
```

- One request at a time, at least 2 s apart (`--delay`, not less than 2), with the
  User-Agent `3dmm-rs-research/0.1` and nothing else identifying. 429 and 5xx replies are
  retried with a growing pause (honouring `Retry-After`). The delay counts from the end
  of each response. Redirects are followed one at a time, each after the delay, and only
  to `archive.org` or its subdomains over HTTPS.
- Resumable: a zip downloads to `<name>.part` and resumes with a range request; a
  download cut off (a closed connection, an incomplete read) keeps its part for the next
  run. A finished zip is kept only when its size, MD5 and SHA-1 match the metadata (a
  part of the right size with the wrong sums is deleted), and a run skips the ones
  already there. The whole gallery took about 1 h 40 min.
- The store is `--store DIR`, else `$MM_COMMUNITY_DIR`, else `target/community`. A store
  inside a git checkout gets a `.gitignore` of `*` before anything is written into it
  (the Rust tools below do the same).

### Extraction

The zips are untrusted. Each is extracted into a new temporary directory beside its
destination, renamed into place only when complete:

- entry names are flattened to a safe base name (no directories, `..`, separators or
  leading `-`), shortened past 128 characters, and clashes get `~2`, `~3`…;
- only movies (`.3mm`; `.vmm`, saved by the v3DMM mod loader; `.nmm`, by Nickelodeon 3D
  Movie Maker) and sounds (`.wav`, `.mid`, `.midi`, `.rmi`) are taken; everything else is
  listed in `<zip>.skipped`;
- the entry count the end-of-central-directory record declares is checked (at most 256)
  before the directory is read;
- limits on the bytes actually read, not on what the zip declares: 256 entries, 256 MiB per
  file, 512 MiB per zip (over it the whole zip is refused), and no file over 1 MiB that
  expands more than 200 times; an entry yielding more than its declared size is dropped;
- zips inside a zip are read (one level, at most 64 MiB each, in memory) under the same
  limits, their movies named `<inner zip>_<name>`;
- entries compressed with PKZip 1's methods (Shrink and the like), which Python can't
  read, go through `unzip -p` with the same limits and must match the entry's CRC-32.
  Names with wildcard characters are refused there rather than passed to `unzip`, the
  `UNZIP` and `UNZIPOPT` variables are removed from its environment, and it is killed
  after 120 s;
- a damaged entry (bad CRC, a corrupt deflate stream) is listed and skipped, and a zip
  that can't be read at all leaves an empty directory and its reason in `.skipped`: one
  bad zip never stops the run.

`scripts/community/test_community.py` tests these guards with hostile zips; CI runs it.

## Store layout

```
target/community/
  meta/<item>.json          the archive's metadata for each item
  zips/<item>/<path>        the zips as downloaded
  x/<item>/<path>/          what each zip gave
  x/<item>/<path>.skipped   what extraction left out, and why
  fetch.log                 every fetch run
  index.json                one row per movie (below)
  baseline.json             per movie played, a hash of its output
  check.progress            movies started and finished by the last run
```

A movie's key is its path under `x/`: `<item>/<zip path>/<file>`.

## The index and the harness

The `community` example of `mm-movie-cli` (the library code is `mm_movie_cli::corpus`):

```sh
export MM_CONTENT_DIR=/path/to/3DMOVIE.iso     # the US retail disc, or its content
cargo run --release -p mm-movie-cli --example community -- index      # or: check
cargo run --release -p mm-movie-cli --example community -- baseline
cargo run --release -p mm-movie-cli --example community -- compare
cargo run --release -p mm-movie-cli --example community -- addons
# Options: --store DIR, --content PATH, --threads N, --timeout SECS, --only SUBSTRING,
#          --edition us|uk, --voices us|uk, --across-editions
```

The content is used as given: the settings file and `$MM_EDITION` / `$MM_VOICES`, which a
program may have changed (the movie player's *Edition* menu), are not read. With both
editions given (`--content US --content UK`), `--edition` and `--voices` choose whose
sounds and 3-D fonts to play with ([editions.md](editions.md)). The run records which
in `index.json`'s rows and in `baseline.json` (`_content`: `{"sounds": "us", "fonts":
"us"}`), and `compare` refuses a baseline made with other content unless given
`--across-editions` (to list what the other edition changes).

`index` decodes every movie and writes `index.json`, with one row per movie:

| Field | What |
|---|---|
| `key`, `ia_item`, `ia_path`, `file` | where it came from |
| `size`, `sha256` | the movie file |
| `title` | the `MVIE` chunk's name |
| `header` | version, byte order and `osk` of the file |
| `container` | `v3dmm` for a `.vmm`: the movie behind v3DMM's header and expansions ([formats/vmm.md](formats/vmm.md)) |
| `v3dmm` | for a `.vmm`: `framing` (`ok`, or `damaged` when the header does not fit and the movie was found by its own header), `packages` and `packages_read`, `files` and `ignored` (zip members taken and left out), `errors`, `external` (libraries named but not carried), `warnings` |
| `sources`, `saved_by`, `language` | the movie's source list; the title it gives the base product (sid 2), which names the edition that saved it; the language that title is in, when known (`3D Movie Maker`: `en`, `3D Creador de Películas`: `es`, `Mon Atelier de Cinéma en 3D`: `fr`) |
| `decode` | `ok`, or the error (`MovieFile`, no content needed) |
| `load` | `ok`, or the error, loading against the retail content |
| `missing` | content referred to that retail and the movie itself lack: per sid, per chunk tag (`BKGD`, `TMPL`, `MSND`, `MTRL`, `TDF`…), the chunk numbers. Backgrounds, actor templates, costume materials and sounds are checked, and what loading them needed in turn (a 3-D text's font) |
| `missing_products` | sids whose product the library lacks, with the movie's title for them |
| `retail_only` | it loads and nothing is missing but the movie's own chunks (for a `.vmm`, with the expansions it carries) (sid 0: a damaged file, which retail plays without the part) |
| `duration_ms`, `pictures`, `scenes`, `frames` | its length as played |
| `decode_warnings`, `load_warnings`, `play_warnings` | counts |
| `played` | pictures, duration, warnings and render errors of the full play |
| `failure` | a panic, a time-out or a runaway allocation, if any |
| `_content` | the edition the run's sounds and 3-D fonts came from |

Every movie that loads is then played from the first picture to the last with the
player (`mm_movie::Player`), each picture rendered faithfully at 544×306; what a movie
lacks is left out, as the player does. The run fails (exit 1) on:

- a panic while decoding, loading, timing or playing;
- a movie taking longer than `--timeout` (300 s) — a hang;
- a thread holding more than 1 GiB at once (the example's global allocator,
  `corpus::Budget`, counts per thread in 64 bits; one allocation that would take a
  thread past 6 GiB, 3 GiB on 32-bit targets, is refused, which aborts the process, and
  `check.progress` then names the movie);
- a retail-only movie that does not play.

Each movie runs on a thread of its own, so one failure does not stop the others. A
thread can't be stopped, so a timed-out movie's thread keeps running and keeps its place
among the `--threads` until it ends; if such threads hold every place for another
`--timeout`, the movies not started are reported as not run.

`baseline` also writes `baseline.json`: for each retail-only movie, a SHA-256 over every
picture's index, scene, frame, hold time, transition, pause, sound cues and pixels.
`compare` runs again and lists the movies whose hash changed, that are no longer played,
or that are played now but were not, and fails if there are any. Run `baseline` before a
change to the player or renderer and `compare` after it. `compare --only` compares just
those movies; `baseline --only` is refused, since it would replace the whole baseline
with a part of it.

The test `apps/movie/tests/community.rs` runs the same check under `cargo test`. It needs
`MM_COMMUNITY_DIR` (the store) and `MM_CONTENT_DIR`, and skips with a message when either
is unset or the store holds no movies, so it is skipped in CI. With a baseline in the
store it lists changed movies, but only robustness failures fail it. Run it optimised:

```sh
MM_COMMUNITY_DIR=$PWD/target/community MM_CONTENT_DIR=/path/to/3DMOVIE.iso \
  cargo test --release -p mm-movie-cli --test community -- --nocapture
```

`MM_COMMUNITY_ONLY=a,b` narrows it to keys containing `a` or `b`.

## Results

First full run, 2026-12-08, against the US retail disc (24 threads, about 9.5 minutes):

- 962 zips, 2,828,513,622 bytes, every one matching the archive's checksums. Extraction
  gave 1,370 movies (1,341 `.3mm` and 29 `.vmm`, 5.0 GB) and 64 `.wav` files; 33 of the
  movies came from zips inside 5 of the zips, and one was compressed with PKZip 1's
  Shrink. One zip holds a movie that fails its CRC. 12 files are byte-identical copies
  of others.
- 1,368 movies decode; the other 2 are damaged (not readable as chunky files). 1,368 load against the retail content, and all 1,368 play to the end
  with no panic, hang, runaway memory or render error: 150 hours of movie, 3.3 million
  pictures. The median movie lasts 3 minutes.
- 1,164 movies need only the retail disc (`retail_only`); 4 of them miss sounds of their
  own (sid 0), as a damaged save would.
- Saved by: 1,319 English, 43 Spanish (`3D Creador de Películas`) and 6 French (`Mon
  Atelier de Cinéma en 3D`) editions. Two files have `osk` 0x0505 rather than 0x0303
  and play the same.
- Against the UK disc: the same 1,368 load and play to the end; 739 render differently,
  all from the UK disc's 3-D letters of other widths (see
  [editions.md](editions.md#the-community-corpus-under-the-uk-disc)).

`.vmm` files, once read with their expansions (2026-12-08): of the 29, one is an 82-byte
macOS metadata stub, not a movie. The other 28 parse with the strict reader and carry
420 expansions (1 to 64 a movie); all read, with no member left out, and no movie misses
any expansion content (sid 6). All 28 load and play to the end with no render error, but
none plays complete: every one misses content of `Expansions/EXPANSIONS` (sid 5: word
textures and 3-D fonts, in some rooms or actors), 8 also of the Nickelodeon expansion and
5 of the Doraemon kit; none of those libraries is carried by the file. 13 need a room or
an actor from a product that is absent, so the player and `mmmovie` refuse them until its
pack is added; 15 open as they are. No `.vmm` is retail-only, so the baseline is
unchanged.

### What it found

| Problem | Fix | Test |
|---|---|---|
| 4 movies held over 1 GiB once loaded: each has thousands of 3-D text actors, mostly copies, and every 3-D text template was built on its own, with a matrix per character per cel of every action | `mm-movie: copies of a 3-D text actor share one built template` (about a third of the memory; every baseline hash unchanged) | `mm-movie` `load::tests::copies_of_a_3d_text_share_one_template` |
| `.vmm` files (28 of 29) are not chunky files: v3DMM writes a `v3dmm` header naming the mods the movie uses, the mods' own zips, then the movie as a whole chunky file at the end | `mm_movie::vmm` reads the header and the carried expansions, which load for that movie only; `mmmovie`, the corpus, the movie player and the movie editor open `.vmm` ([formats/vmm.md](formats/vmm.md)) | `mm-movie` `vmm::tests`, fuzz target `vmm` |

`Movie::load` still loads every scene's templates at once, where retail loads one scene
at a time, so the largest movies still hold hundreds of megabytes after loading.

## Add-on content

`addons` clusters the 204 movies that need more than the retail disc. The packs are named
by the movies' own source lists, and the chunk-number ranges match what the 3dmm wiki
(its Miraheze dump on the Internet Archive, `miraheze-wiki-3dmmwiki-20260501`) says each
expansion adds. Movies needing each (a movie can need several):

| Pack (source list title) | Movies | Missing content seen |
|---|---|---|
| A community-made expansion pack of fonts, textures and scenes, most likely (`Expansions/EXPANSIONS`) | 151 | 3-D fonts (4: `TDF` 0x10000–0x61a81) and word textures (`MTRL`) above all, rooms `BKGD` 0x40000–0x40003, a few props and sounds. The wiki lists 4 scenes, 4 fonts and 293 textures |
| Doraemon Character Kit (`Doraemon Character Kit/DORAEMON`), the one official expansion (Japan, 1996) | 95 | rooms `BKGD` 0x20000–0x20008, actors and props `TMPL` 0x21000–0x22004, sounds `MSND` 0x23201–0x2500b. 37 movies need it under its own title; the rest need the same chunk numbers under sid 2 (the kit copied into 3D Movie Maker's own files, apparently) |
| Nickelodeon Expansion (`N3DMM EXPANSION/N3DMMExp`), a port of Nickelodeon 3D Movie Maker's content | 32 | rooms `BKGD` 0x10003–0x10010, `TMPL` 0x11013–0x1200b, `MSND` 0x131a3–0x1508f |
| v3DMM mods (`Virtual3dmm/v3dmm`) | 28 | chunk numbers spread over the whole 32-bit range (each mod picks its own); all 28 are `.vmm` files, which carry the mods, and none misses any since they are read |

The remaining few need sid-2 content outside these ranges (23 movies need sid-2 sounds
in 0x2xxxx, most likely Doraemon's too). None of these packs was downloaded.
