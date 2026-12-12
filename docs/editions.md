# The US and UK editions

3D Movie Maker 1.0 shipped on a US disc (`3DMOVIE100`) and a UK English one
(`3DMOVIEMAKER`). This page says what differs between them, what that means for movies,
and how our tools let you use either, or both. Everything here was found by comparing the
two images with our own readers (`mm-iso`, `mm-chunky`, `mm-model`); the numbers are
aggregates, and nothing from either disc is in the repository.

## What differs

Each disc holds 168 files. 113 are byte for byte the same, 49 differ, and each disc has 6
sample movies the other lacks.

| Category | Files | What differs |
|---|---|---|
| Content the tools read: `*.3cn`, `*.3th` | 12 | 9 identical (templates, rooms, materials and six of the seven thumbnail files). 3 differ: `SNDS.3CN`, `SOUND.3TH`, `TDFS.3CN` (below) |
| Sounds, `SNDS.3CN` | 1 | The same 1,425 chunks with the same numbers and names: 714 `MSND`, 299 `MIDS` (music, all identical), 412 `WAVE`. 25 `WAVE`s differ, every one speech (25 of the 29 speech items): new recordings with British voices. 20 of them are stored as 16-bit PCM at 22,050 Hz instead of MS ADPCM, so the file is 2 MB larger |
| Sound names, `SOUND.3TH` | 1 | The same 707 browser items (379 effects, 299 music, 29 speech). 7 are named differently (British wording). Written by the chunky file editor (creator `CHED`) instead of the build tools (`CHMP`) |
| 3-D fonts, `TDFS.3CN` | 1 | The same 5 fonts, 224 characters each, same chunk numbers for the fonts. 74 character models differ across the fonts (9–23 per font), all only in the bounding box, whose width spaces the text (for example one capital letter 0.25% wider), not in their vertices or faces; among them the underscore's in every font. The character models are numbered in another order (`BMDL` numbers differ), but each font finds them by character code, so nothing outside the file sees that |
| Application files, `*.CHK` | 6 of 9 | Not read by our tools. `HELP.CHK`: 437 of 1,429 help topics, in British spelling (colour, centre, favourite, theatre, organise). `HELPAUD.CHK`: all 746 spoken help clips. `BUILDING.CHK`: 29 of 41 sounds (McZee and the building's voices), `SHARED.CHK`: 4 sounds and a picture, `3DMOVIE.CHK`: one string and the splash screen. `STUDIO.CHK` holds the same chunks, laid out differently |
| Videos, `*.AVI` | 24 | All re-encoded (the UK ones larger), presumably with the British voices |
| Program and installer | 4 | `3DMOVIE.EXE` is build 1.0.0.1010 (US: 1.0.0.1009), language en-GB (US: en-US), the same size; the code was rebuilt and moved about, about 95% of it in the same 16-byte blocks. The installer's DLL, `SETUP.INF` and `SETUP.INI` differ |
| Help for support, `PSS/3DMM.HLP` and `.CNT` | 2 | Rewritten |
| Sample movies, `SAMPLES/` | 16 each | 10 names on both, each saved again (other titles, source lists, roll calls); 6 on one disc only. The 6 movies setup installs for the sample users are identical |
| Fonts (`COMIC*.TTF`), the catalogue (`MMCAT`), the other installer files | | Identical |

So the US and UK content files are drop-in replacements for each other: every chunk a movie
or the studio refers to has the same tag and number on both, and only the speech, a few
sound names and the widths of a few 3-D letters change.

## Movies and the edition

The movie file does not record the edition that saved it: its header (`MFP`: byte order,
system, chunky file version) and its source list (sid 2 is `3D Movie Maker/3DMovie` on
both) are the same. A movie refers to shipped sounds and fonts by tag (`TAGM`), and both
discs resolve every tag. All 32 sample movies of the two discs load against either
edition's content with nothing missing. A movie saved by one edition plays with the other
edition's content in its voices and with its 3-D letters, in retail as in our player.
Retail on the UK disc, under Wine, opened and saved the samples of both discs
([retail-testing.md](retail-testing.md#us-and-uk-discs)).

Where the changed letters appear in a movie's 3-D text, the pictures differ by a few
pixels. Where a pause waits for a changed speech sound, the pause lasts as long as that
recording. Nothing else changes.

## Choosing the edition

With one disc, that disc is used: nothing to choose. With both, the sounds (and their
names) and the 3-D fonts can come from either:

| Setting (settings file) | Command line | Meaning |
|---|---|---|
| `edition = us`, `uk` or `auto` | `--edition us` or `uk` | The sounds and the 3-D fonts. Unset or `auto`: the content found first |
| `voices = us` or `uk` | `--voices us` or `uk` | The sounds alone, over `edition`: `edition = us` with `voices = uk` is British voices with everything else as on the US disc (so pictures stay exactly the US ones) |
| `content.us = PATH`, `content.uk = PATH` | a second `--content PATH` | Where the other edition is: a CD, an installed copy or an ISO image. With no `content` line (or when it is gone), the first of them that is there is the content |

`$MM_EDITION` and `$MM_VOICES` do the same as the settings, under the command line. The
command line wins over the environment, which wins over the settings file, a layer at a
time: a layer that names the edition decides the voices too (what it doesn't say about
them means "the edition's own"). So with `edition = us` and `voices = uk` in the settings
file, `--edition us` is the US voices, and `--voices us` alone keeps the US edition from
the file. A value that isn't an edition (`edition = fr`, `MM_VOICES=welsh`) is ignored
and said: the command-line tools print it with their other notes, the movie player lists
it in its *Edition* menu, and it is among the settings file's problems (as a `content.uk` with a
drive-relative path on Windows is). `mmmovie` and `mmedit` take the flags. The movie
player takes them too, and has an *Edition* part in its View options menu. The other
programs read the settings and the environment: the backgrounds, actors and props they
show are the same on both discs.

How the other edition is found: a second `--content`; else `content.us` / `content.uk` in
the settings file; else, when the content was found next to the programs (two ISOs in a
portable folder) or on the computer (a CD in a drive and an installed copy), the other
places found there. Nothing is read from those places, not even whether they are there
(a sleeping CD drive or a lost network share would hold up every program), until an
edition asked for is missing; the movie player also looks at them, on a thread, when its
View options menu is opened. Only the three differing files are taken from them
(`Library::edition_part`), not any content packs installed beside them.

### In the movie player

View options → *Edition*:

- with both editions: **US**, **UK**, and the current edition with the other's voices
  ("US, UK voices"). The open movie (`.3mm`, or `.vmm` with the expansions it carries)
  opens again on the loading thread, then goes to where it is when the new one is ready,
  playing or paused as it is then (a pause or seek during the reopen is kept). If it
  doesn't open with the other edition's files, the choice from before the change comes
  back (with several changes in a row, the first one's). A movie still loading when the
  edition changes is loaded again with the new files when it is done, whether it opened
  or failed, and then, if it was opened with older files, reopened as above. The choice is
  remembered (`edition` and `voices` in the settings file, only those lines changed; in a
  browser, its storage).
- with one: which one it is, and on the desktop **Add the UK CD or folder…** and **Add the
  UK ISO image…** (or US), which remember where it is (`content.uk`; relative to the
  settings file's folder when inside it, as `content`). While the other places found are
  looked at, it says so.

In a browser, the content panel loads one zip, ISO or folder at a time. Loading the other
edition after the first keeps the first one's three differing files (about 18 MB) and lets
the rest of it go, so the two can be chosen between in the menu as on the desktop. The
status line names both. The site's bundled "original content" is one edition; a zip or
ISO of the other added after it works the same way.

## How it works (`mm_content::edition`)

- An edition is recognised from the two small files the UK disc rewrote: `SOUND.3TH`'s
  and `TDFS.3CN`'s creator, `CHMP` on the US disc (as on every other shipped content
  file, and McZee's Cut's copy), `CHED` on the UK disc, must name the same edition.
  `TDFS.3CN`'s chunk count, 1,120 on the US disc and 1,125 on the UK disc (5 more models no
  font uses), can only rule an edition out: the other disc's count makes it unknown, and
  any other count is accepted (a copy rebuilt by other tools may have one). When the
  creators disagree or the count contradicts them, the edition is unknown: the content is
  used as found, with no edition to choose. A copy of the content must also have `SNDS.3CN`. Other localised
  editions were not available to check.
- `Library::with_edition(choice)` keeps 3D Movie Maker's product (sid 2) and its place,
  and swaps the file slots of `SNDS.3CN` and `SOUND.3TH` (sounds) and `TDFS.3CN` (fonts)
  for those of the copy of the edition asked for, read from that copy's source. Further
  copies of a recognised edition are left out of the result, so nothing is listed twice
  (before this, `--content US --content UK` listed every template twice). It shares every
  opened file, so switching is cheap, and keeps the item index and thumbnails when
  nothing changes. What was read from a library belongs to its `Library::revision`, which
  every change of its products renews.
- `Library::edition_part(preload)` is a copy's three differing files as a library of their
  own, to `merge` into another. With `preload` (the browser) they are read at once and the
  rest of the copy is dropped.
- `locate::Located::open_as(choice)` and `open_content_as` apply the choice over the
  environment's and the settings file's; `Located::open` and `open_content` use theirs.
  `Located::open_exact(choice)` uses `choice` alone, for runs whose output must not depend
  on what someone chose in a program (the corpus harness). `Located::open_for(choice)` is
  the library before the choice, with the alternates' files only if it needs them (what
  the player switches between); `Located::open_all` opens every alternate.

Tests: `crates/mm-content/tests/edition.rs` makes two small "discs" that differ as the
real ones do (the same chunk numbers, other speech, other sound names, another font,
`SOUND.3TH` by `CHMP` or `CHED`), in memory, as folders and as ISO images, and checks
recognition, every combination of choice, the browser's preloaded part and the settings
keys. With `MM_TEST_ISOS` listing both real images, `retail_discs` checks the real thing
(both recognised, the same items either way, 25 sounds differing).

The workspace's retail tests (`MM_CONTENT_DIR`, `MM_MOVIES_DIR`) are written against the
US disc. With `MM_CONTENT_DIR` set to the UK disc's folder and the US samples, they give
the same results as with the US disc's folder. With the UK samples as `MM_MOVIES_DIR`,
tests that check particular US samples (their titles, actors, a deleted sound) fail, as
expected: the UK samples were saved again. `MM_CONTENT_DIR` must be a folder for the tests that walk
it (`mm-audio`'s `content`, for example), not an ISO image.

## The community corpus under the UK disc

The [community corpus](community-corpus.md) harness was run against the UK disc, and
with each half of it over the US disc, and compared with the US baseline (`compare
--across-editions`; its output hash covers every picture, how long each is held, and the
sounds started). The harness doesn't read the settings file or `$MM_EDITION`: the
edition is the content's own unless `--edition` / `--voices` say otherwise, and
`index.json` and `baseline.json` record it (`_content`); `compare` refuses a baseline of
other content without `--across-editions`.

| Content | Movies played | Output changed |
|---|---|---|
| UK disc | 1,368 of 1,368 that decode | 739 |
| US disc, UK voices (`voices = uk`) | 1,368 | 2 |
| US disc, UK 3-D fonts (`edition = uk`, `voices = us`) | 1,368 | the same 739 |

Every movie that loads with the US disc loads with the UK one, with nothing missing, and
plays to the end with the same number of pictures. All 739 changes come from the 3-D
fonts: community movies use 3-D titles a lot, and a letter a pixel wider changes the
picture. The voices alone change 2 movies (pauses that wait for a re-recorded speech
sound last as long as the new recording); both also have changed letters. With the voices
alone, the pictures are exactly the US disc's. (A few of the largest movies needed a
longer `--timeout` with the machine busy; rerun with `--only`, they played as before.)
