# Fuzzing

Each parser crate has a standalone cargo-fuzz project in `crates/<crate>/fuzz`. These are
not workspace members. Each commits its own `Cargo.lock` (a new one starts as a copy of
the workspace's, so the fuzzed dependencies are the shipped ones); CI checks that a run
leaves it unchanged, since cargo-fuzz has no `--locked`. `corpus/` and `artifacts/` are
git-ignored. CI uses a pinned nightly (`NIGHTLY` in `.github/workflows/ci.yml`).

```sh
rustup toolchain install nightly-2026-11-28 --profile minimal
cargo install cargo-fuzz
cd crates/mm-movie
cargo +nightly-2026-11-28 fuzz run movie -- -max_total_time=300 -max_len=1048576
```

| Crate | Target | What it does with the input |
| --- | --- | --- |
| mm-chunky | `chunky_file` | parse a chunky file, read every chunk, rewrite it; the output must parse |
| mm-chunky | `codec_decode` | KCDC/KCD2 decompression |
| mm-chunky | `codec_roundtrip` | compress then decompress, bytes must match |
| mm-chunky | `groups` | every kind of group (GL, AL, GG, AG, GST, AST), forests and strings |
| mm-image | `decode` | MBMP/TMAP/ZBMP/GLCR; whatever parses must re-serialize to the same bytes |
| mm-image | `mbmp_roundtrip` | encode an image as MBMP and decode it again |
| mm-model | `records` | BMDL, MTRL, CMTL, TXXF, TMPL, ACTN, GGCL, GLXF, TDF record parsers; models into meshes |
| mm-model | `template_file` | a chunky file: every chunk as a template (posed for every action), material, font; bodies built and posed |
| mm-bkgd | `records` | BKGD, CAM, GLLT, BDS; each must write back byte for byte |
| mm-bkgd | `background_file` | a chunky file: list and load the backgrounds, decode every camera view |
| mm-movie | `movie` | a `.3mm`: decode, load against an empty in-memory 3DMM product, play 300 frames with posing, render 3, seek |
| mm-movie | `vmm` | a v3DMM `.vmm`: the container (parsed, then written again from what was read: the same bytes), its expansions' zips read within small budgets, the movie loaded against an empty product plus them and played 100 frames; seeded with synthesised files (`fuzz/seeds/vmm`) |
| mm-movie | `codec` | a `.3mm`: decode, rebuild every decoded chunk with `mm_movie::encode`, decode again: the same `MovieFile`; every stored rich text writes back unchanged |
| mm-audio | `wave_decode` | RIFF WAVE decoding (PCM, float, MS/IMA ADPCM, GSM 6.10, MP3): samples finite and in [-1, 1], and as many as `wave_info` says for the last two |
| mm-audio | `mp3_file` | `.mp3` files for the sound import: as many samples as told before decoding, finite and in [-1, 1] |
| mm-audio | `mids_parse` | Kauai MIDI streams: events in time order within the length; standard MIDI file conversion |
| mm-audio | `soundfont` | `soundfont::validate`, then, if it accepts, rustysynth's reader and a few rendered notes under `-malloc_limit_mb` (an allocation the size of a corrupt length would crash) |
| mm-gltf | `gltf_import` | a `.glb`/`.gltf` imported as a template (textures at most 64 px); whatever is accepted must write as a `TMPL` tree, load back and pose for every action |
| mm-iso | `iso_image` | an ISO 9660 image (`mm_iso::IsoImage`, at most 4,096 entries, files up to 1 MB): list it and read every file; every listed path is made of safe components (no `..`, `\`, control characters) and every extent lies in the image |
| mm-gltf | `room_import` | a `.glb`/`.gltf` imported as a room (no supersampling, textures up to 1024 px within 1 M texels, a raster budget of 1.2 M pixels, `--auto-cameras 1`); whatever is accepted must write as a `BKGD` that loads back with every 544×306 view decoding |
| mm-gltf | `fbx_import` | an FBX (binary or ASCII) converted to glTF with small limits (256 Ki records, 1 Mi array elements, 64 MiB decoded), then imported as a template (textures at most 64 px); whatever is accepted must write as a `TMPL` tree, load back and pose for every action |

A fuzz project may commit seeds in `fuzz/seeds/<target>/` (small files that are not
content, e.g. mm-gltf's `robot.glb` fixture and a minimal `.gltf`); CI copies them into
the corpus before running. Seeds make a large difference for the file-level targets. Good seeds are the sample movies
(for `chunky_file` and `movie`) and single templates or backgrounds cut out of the content
files: one chunky file per `TMPL`/`BKGD` subtree, and raw chunk payloads for the `records`
targets.

## Results

Run locally on 2026-11-29, 200 to 240 s per target, one core each, nightly
libFuzzer with ASan, seeded as above. No crashes, leaks or timeouts.

| Target | exec/s | Executions | Coverage (edges) | Features |
| --- | ---: | ---: | ---: | ---: |
| mm-chunky `chunky_file` | 1 357 | 272 835 | 2 264 | 8 363 |
| mm-chunky `codec_decode` | 37 952 | 7 628 457 | 288 | 1 083 |
| mm-chunky `codec_roundtrip` | 853 | 171 620 | 320 | 1 381 |
| mm-chunky `groups` | 106 435 | 21 393 571 | 714 | 1 836 |
| mm-image `decode` | 115 030 | 23 121 217 | 748 | 1 739 |
| mm-image `mbmp_roundtrip` | 33 025 | 6 638 094 | 374 | 1 113 |
| mm-model `records` | 1 442 | 347 633 | 1 186 | 4 202 |
| mm-model `template_file` | 3 810 | 918 244 | 2 655 | 9 608 |
| mm-bkgd `records` | 136 417 | 27 420 014 | 468 | 893 |
| mm-bkgd `background_file` | 43 | 8 754 | 1 105 | 2 596 |
| mm-movie `movie` | 211 | 42 463 | 4 955 | 16 666 |
| mm-movie `codec` | 527 | 158 873 | 5 225 | 24 495 |

`vmm` was run on 2026-12-08 for 120 s (nightly-2026-11-28, ASan,
`-malloc_limit_mb=1024`), seeded with the two synthesised `.vmm` files: 574 298
executions at 4 746 exec/s, 4 123 edges, 8 950 features, no failures.

`codec` was run on 2026-11-29 for 300 s (nightly, ASan), seeded with the 24 sample
movies: no failures. Its first runs found that rich-text sprms the decoder does not
understand have no values to write back; the target now leaves them out of the comparison.

The mm-audio targets were run on 2026-11-29 for 120 s each (nightly-2026-11-28,
`-malloc_limit_mb=512`), seeded with 40 of the library's and movies' waves and the
synthetic `soundfont::test_font`:

| Target | exec/s | Executions | Coverage (edges) | Features |
| --- | ---: | ---: | ---: | ---: |
| mm-audio `wave_decode` | 22 182 | 2 684 077 | 333 | 1 240 |
| mm-audio `mids_parse` | 32 457 | 3 927 397 | 259 | 884 |
| mm-audio `soundfont` | 13 297 | 1 609 003 | 1 766 | 3 480 |

`soundfont` found, in its first run, a font that loads but makes rustysynth panic while
rendering (an absurd sample rate); the mixer now catches that (see
[audio.md](audio.md#midi)) and the target no longer reports rustysynth's own panics. No
other crashes, leaks, timeouts or oversized allocations.

`wave_decode` was run again on 2026-12-19, with GSM 6.10 and MP3 decoding, seeded with
synthetic and real sounds of both: 14.0 million executions, and 7.5 million more after the
last change to the MP3 frame search. No decoder panics, timeouts or oversized allocations; it
found one file whose length `wave_info` gave differently from the decoder (two `fact`
chunks, the second empty), now fixed. The target then also took both formats in
`WAVE_FORMAT_EXTENSIBLE` headers, and checked `most_samples` and that what can't be decoded
has no length: 2.4 million executions, nothing found. `mp3_file`, seeded with the fixtures and
pieces of synthetic files of other rates, ran 1.5 million times on the same day: nothing found.

The slow targets do real work on every input: `background_file` decodes 3 MB backgrounds,
and `movie` plays and renders frames. CI runs every target for 60 s, weekly or on demand
(see [platforms.md](platforms.md#ci)).

`room_import` was run on 2026-12-03 for 300 s (nightly-2026-11-28, ASan), seeded with
the room fixture and a `.gltf` with every light type: 274,562 runs at about 910 exec/s,
peak RSS 405 MB, no crashes, leaks or timeouts. Its first runs showed slow inputs (10–15 s):
not the importer, which takes about 0.1 s on them under ASan, but KCD2-packing smooth
544×306 pictures; the target stores them unpacked (the codec has its own targets).

After the phase 4b reviews it runs with full-size textures (1024 px) under a 1 M texel
budget, so its malloc limit sees texture memory (200 image entries aliasing one buffer
view had reached 3.2 GB). Its first run that way found a panic in the `gltf` crate:
`Image::source` trusts the buffer view index, so the importer now reads images from the
JSON (`image_with_a_missing_buffer_view_is_an_error`). Then 300 s: 279,551 runs at about
930 exec/s, peak RSS 411 MB, no crashes, leaks or timeouts.

`gltf_import` was run on 2026-12-02 for 600 s (nightly-2026-11-28, ASan), seeded with
the two committed seeds: 1,348,943 runs at about 2,240 exec/s, peak RSS 635 MB, and a
corpus of 6,084 inputs. Its first runs found four panics inside the `gltf` crate (1.4.1),
which the importer now avoids by checking first and parsing without the crate's own
validation:
- an unchecked accessor index in its POSITION validation;
- unvalidated animation channel targets;
- unvalidated variant mapping materials;
- an overflow in its GLB header length check.

It also found an overflow in our cel count, which is now capped. After the fixes there
were no crashes, leaks or timeouts.

The phase 4a reviews then found allocations a small file could blow up, which libFuzzer
had not reached:
- sampling every node for every cel (20,000 empty nodes × 3,600 cels);
- a huge sparse accessor decoded again by each of hundreds of channels;
- a variant name giving costume choice 10⁹, which made one choice per number up to it.

These are now bounded (see [import.md](import.md#mapping), "Resource limits").
`crates/mm-gltf/tests/hostile.rs` builds each case and checks for a clean error, and the
files are committed as seeds (`many-nodes`, `many-parts`, `shared-samplers`,
`huge-variant`). CI runs the target with `-rss_limit_mb=2048` as well as
`-malloc_limit_mb=1024`. A 90 s run with the new seeds peaked at 466 MB RSS.

`iso_image` was run on 2026-12-04 for 300 s (nightly-2026-11-28, ASan), seeded with two
images made by `mm_iso::write::build` (one plain, one with a Joliet tree, both read
back by `bsdtar`): 8,330,320 runs at about 27,700 exec/s, 793 edges, 2,639 features,
peak RSS 499 MB, no crashes, leaks or timeouts. ISO images are untrusted input (users
point the apps at any `.iso`); the reader's limits are in `crates/mm-iso/src/lib.rs`.

`fbx_import` was run on 2026-12-04 for 300 s (nightly-2026-11-28, ASan), seeded with the
five committed Blender-made seeds (binary and ASCII) on top of a corpus of 3,641 inputs from
earlier runs: 149,458 runs at about 500 exec/s, peak RSS 774 MB, no crashes, leaks or
timeouts. Its first runs found two panics:
- slicing a non-ASCII node name at a byte that is not a character boundary while looking
  for Unreal's helper prefixes (`UCX_`, `SOCKET_`, ...), now a byte comparison;
- a NUL in a node name, which made the template unwritable; names now lose control
  characters (`names_with_control_characters_are_cleaned`).

The phase 4c reviews then found what libFuzzer had not reached, because no seed had a
skin: a 55 KB file whose one skin cluster, linked to its skin 129 times, made the skin
take gigabytes; scalar properties taking 16 times their size in memory, outside the
decoded-data budget; and work quadratic in the file (the bind pose read for every skin,
a shared `Video` for every texture, a shared curve node for every model). These are now
bounded or read once ([formats/fbx.md](formats/fbx.md)), `crates/mm-gltf/tests/fbx.rs`
checks each, and a skinned seed (`skin.fbx`) and the hostile one (`skin-links.fbx`) are
committed. The target's `-malloc_limit_mb=1024` turns such an allocation into a crash.
A 300 s run on 2026-12-04 with the seven seeds, on top of the earlier corpus: 108,516
runs at about 360 exec/s, peak RSS 962 MB, no crashes, leaks or timeouts.
