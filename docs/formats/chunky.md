# Kauai chunky files and the KCDC/KCD2 codecs

Every 3D Movie Maker data file (`.chk`, `.3cn`, `.3th`, `.3mm`, `.3tp`, ...) is a Kauai
*chunky file*: a heap of typed chunks plus an index that names them and links them into a
directed acyclic graph. This document describes the on-disk format as implemented by
`crates/mm-chunky`; references are to the original source in
`Microsoft-3D-Movie-Maker/kauai/SRC`.

Conventions: all multi-byte integers are stored in the byte order of the machine that
wrote the structure, recorded in a 16-bit `bo` field (`kboCur = 0x0001`, so little-endian
files contain `01 00`, big-endian Mac files `00 01`). Every structure carrying a `bo` may
in principle differ; readers must honour each one. All original 3DMM files are little
endian. Sizes and counts are signed 32-bit (`long`) unless stated otherwise.

## Identifiers (`CHUNK.H`)

| Name | Type | Meaning |
|------|------|---------|
| `CTG` | u32 | chunk tag, a C multi-char literal such as `'MVIE'`: the *first* character is the most significant byte, so a little-endian file stores `EIVM`. Tags shorter than 4 chars are space padded (`'GST '`). |
| `CNO` | u32 | chunk number; `(CTG, CNO)` is unique within a file (`CKI`). |
| `CHID` | u32 | child id, a client-defined label on a parent→child edge. |

## File layout (`CHUNK.CPP`)

```
0      CFP header (128 bytes)
128    chunk data heap (arbitrary order; FSave writes it in index order)
fpIndex  index: a GG whose entries are CRPs
fpMap    optional free map: a GL of FSM {fp, cb}
fpMac    logical end of file
```

### Header `CFP`

| Off | Type | Field | Notes |
|-----|------|-------|-------|
| 0 | 4 bytes | `lwMagic` | ASCII `CHN2` in both byte orders (`BigLittle('CHN2','2NHC')`) |
| 4 | CTG | `ctgCreator` | e.g. `CHMP` (3DMM), `SOC ` (movies), `CHED`, `CHMR` |
| 8 | i16 | `dver._swCur` | version that wrote the file (current: 5) |
| 10 | i16 | `dver._swBack` | oldest version able to read it (4) |
| 12 | i16 | `bo` | byte order |
| 14 | i16 | `osk` | writer's OS/charset kind |
| 16 | i32 | `fpMac` | logical EOF |
| 20 | i32 | `fpIndex` | |
| 24 | i32 | `cbIndex` | |
| 28 | i32 | `fpMap` | |
| 32 | i32 | `cbMap` | may be 0 |
| 36 | 23×i32 | reserved | zero |

`_FReadIndex` accepts the file when `swCur >= 1 && swBack <= 5` (`DVER::FReadable`),
`128 <= fpMac <= file size`, `128 <= fpIndex <= fpMac`, `1 <= cbIndex <= fpMac - fpIndex`,
`fpMap == fpIndex + cbIndex` and `fpMap + cbMap == fpMac`.

Version history (comment at the top of `CHUNK.CPP`): 1 initial; 2 compression;
3 chunk names stored as serialized STNs; 4 compact index (`CRPSM`) and `grfcrp` flags;
5 `fcrpForest`.

### Index entries (`CRP`)

The index is a GG (see below); the *fixed* part of each entry is a CRP, the *variable*
part is `ckid` KIDs followed by the chunk name. `cbFixed` tells which CRP is used: 32 means
`CRPBG`, 20 means `CRPSM` (only allowed for version >= 4).

`CRPSM` (20 bytes; what the shipping, non-`CHUNK_BIG_INDEX` Kauai writes):

| Off | Type | Field |
|-----|------|-------|
| 0 | CTG | ctg |
| 4 | CNO | cno |
| 8 | i32 | fp (0 when cb = 0) |
| 12 | u32 | `luGrfcrpCb`: low 8 bits flags, high 24 bits data size |
| 16 | u16 | ckid (number of children) |
| 18 | u16 | ccrpRef (number of parent references) |

`CRPBG` (32 bytes): ctg, cno, fp, cb, ckid, ccrpRef, rti (run-time id, ignored on disk),
then either `grfcrp` (u32, version >= 4) or four bytes `fOnExtra, fLoner, fPacked, bT`
(version < 4; not byte swapped).

Flags (`grfcrp`): `0x01 fcrpOnExtra` (scratch-file only, cleared on read), `0x02 fcrpLoner`
(may exist without a parent), `0x04 fcrpPacked` (data compressed, see codec), `0x08
fcrpMarkT` (scratch bit for consistency checks), `0x10 fcrpForest` (data is an embedded
chunk forest).

KID (12 bytes): child ctg, child cno, chid — in the index's byte order.

Name: the remaining variable bytes. Version >= 3: a serialized STN (below) that must fill
the remainder exactly, else Kauai drops the name. Version < 3: raw single-byte characters
up to the first NUL; names of 256 bytes or more are dropped. `kcbMaxDataStn` bounds the
name size.

The shipped (non-`CHUNK_BIG_INDEX`) reader also refuses a `CRPBG` entry with `cb >
0xFFFFFF` or more than 65 535 kids or parents, so `ChunkyWriter` / `ChunkyDoc` refuse to
write such chunks unless `set_big_index_fallback(true)`.

Invariants Kauai relies on (binary searches in `_FFindCtgCno`, `_FFindChild`) and checks
(`_TValidIndex`): entries sorted by (ctg, cno) and unique; each chunk's KIDs sorted by
(chid, ctg, cno) and unique; total `ccrpRef` == total `ckid`; no cycles; a chunk with
`ccrpRef == 0` must be a loner (`CRPSM` files are rejected otherwise; for `CRPBG` the loner
flag is set on read). `ChunkyFile::validate` reports violations of all of these.

### Free map

A GL of `FSM {fp: i32, cb: i32}` describing unused heap ranges. Kauai ignores a free map
that fails to parse.

### Embedded forests (`fcrpForest`)

`CFL::FWriteChunkTree` serializes a chunk subtree in pre-order as `ECDF` headers each
followed by data: `bo i16, osk i16, ctg u32, chid u32, cb i32, ckid i32, grfcrp u32`
(24 bytes), where `ckid` child trees follow the node's data. Chunk numbers are not stored.
None of the original data files uses forests.

## Groups (`GROUPS.H`, `GROUPS.CPP`, `GROUPS2.CPP`)

All groups begin with `bo i16, osk i16`. Kauai byte-swaps headers, GG location tables and
GST string offsets, but never the client data inside entries; clients swap those using the
returned `bo`.

| Kind | Header after bo/osk | Body |
|------|---------------------|------|
| GL | cbEntry (>0), ivMac | ivMac × cbEntry |
| AL | cbEntry, ivMac, cvFree (< max(1, ivMac)) | ivMac × cbEntry, then ⌈ivMac/8⌉ bytes of in-use bits (bit set = in use, LSB first) |
| GG | ilocMac, bvMac, clocFree (= −1), cbFixed | bvMac data bytes, then ilocMac × LOC {bv i32, cb i32} |
| AG | as GG, clocFree in [0, ilocMac) (so never empty) | as GG; free entries have bv = −1, cb = 0 |
| GST | cbEntry (≥4, multiple of 4), ibstMac, bstMac, cbstFree (= −1) | bstMac string bytes, then ibstMac × cbEntry |
| AST | as GST, cbstFree in [0, max(1, ibstMac)) | as GST; free entries have bst = −1 |

The total size must match the header exactly. A GG LOC's `cb` includes the fixed part.
`GG::FInsert` gives each entry `CbRoundToLong(cb)` bytes of the data area (so entries
start 4-aligned and the area is followed by up to 3 bytes of uninitialized padding) while
`LOC.cb` keeps the exact size; an empty entry gets `bv = 0`. The data area is in
insertion order, not index order. `mm_chunky::group::write_gg` pads the same way (with
zeros) and `ChunkyWriter::from_file` / `ChunkyDoc` keep the original data-area and heap
order, so the original files rewrite byte-identically or differ only in those padding
bytes (and the version field of v4 files). Kauai's reader does not check LOCs; its debug
`AssertValid` requires the rounded entries to tile `bvMac`. We refuse overlapping entries,
which would let a small group describe quadratic amounts of data. A
GST entry is `bst` (offset into the string bytes) followed by `cbEntry − 4` bytes of
"extra" data; strings are `ST`s: a length (u8 for single-byte osks, u16 for Unicode)
followed by the characters, no terminator. `GSTB::FWrite` stores the osk as `koskWin`/
`koskMac`.

## Strings (`UTILSTR.H`, `UTILSTR.CPP`)

osk values: `koskSbMac 0x0202`, `koskSbWin 0x0303`, `koskUniMac 0x0404` (UTF-16 BE),
`koskUniWin 0x0505` (UTF-16 LE). They are palindromic, so the osk itself needs no
swapping. A serialized STN (`STN::GetData`) is `osk u16, cch, cch chars, NUL`, with `cch`
and characters 1 byte (single-byte osks) or 2 bytes in the osk's byte order (Unicode).
`cch <= 255`; `FSetData` rejects a missing NUL and embedded NULs. 3DMM (an ANSI build)
writes `koskSbWin`, i.e. Windows-1252; `mm-core` decodes Mac Roman for `koskSbMac`.

## Compression (`CODEC.CPP`, `CODKAUAI.CPP`, `CODKPRI.H`, `KCDC_386.C`, `KCD2_386.C`)

A packed chunk starts with an 8-byte header added by the codec manager (`CODM::_FCode`):
`cfmt` (u32 **big endian**: `'KCDC'` or `'KCD2'`) and the decompressed size (u32 big
endian, must be ≥ 1 and must match the decoded length exactly). Kauai only stores the
packed form if it is smaller than the original (`cbDst = cbSrc - 1`).

The stream after the header is a flags byte (must be 0), an LSB-first bit stream, and
padding: the last partial byte is filled with 1 bits and then 6 bytes of `0xFF` are
appended (`kcbTailKcdc`). Decoders verify the last 6 bytes are `0xFF` before starting,
which guarantees termination.

Shared pieces:

* **Length code** for v in 1..=4095: k = ⌊log2 v⌋ one bits, a zero bit, then the low k
  bits of v (LSB first). Twelve consecutive one bits are invalid (KCDC) or end the stream
  (KCD2).
* **Offset code** (starts with the 1 bit that marks a match):
  `1 0`+6 bits → raw+0x1 (1..64); `1 1 0`+9 bits → raw+0x41; `1 1 1 0`+12 bits →
  raw+0x241; `1 1 1 1`+20 bits → raw+0x1241. A 20-bit offset adds 1 to the match length.

**KCDC** tokens: `0` + 8 bits → literal byte. Otherwise an offset code; in KCDC a 20-bit
raw value of `0xFFFFF` ends the stream (this is what the padding decodes to). Then a length
code v; the match length is `1 + v` (+1 for 20-bit offsets), copied byte by byte from
`out[pos - offset]` (overlap allowed). Minimum match 2 (3 with a 20-bit offset).

**KCD2** tokens begin with a length code v, then a type bit:

* `0` → a literal run of v bytes. If the bit position p after the type bit is 0 (byte
  aligned) the v bytes follow verbatim. Otherwise the low 8−p bits of the run's **last**
  byte fill the rest of the current byte, the first v−1 bytes follow byte-aligned, and the
  next byte's low p bits hold the high p bits of the last byte; decoding continues at bit p
  of that byte. Either way the stream advances by exactly 8·v bits. The x86 decoder rejects
  runs whose bytes reach into the 6-byte tail.
* `1` → the type bit doubles as the offset code's leading 1; the offset follows and the
  match length is `v + 1` (+1 for 20-bit offsets). No terminator value exists.

The encoder (`KCDC::_FEncode`, `_FEncode2`) is greedy: 2-byte hash chains, the longest
match within 0x10123F bytes (4096 max), and a 20-bit offset is only taken if it beats the
current candidate by 2 bytes (or the current candidate already needs a 12-bit offset).
`mm_chunky::codec::encode` ports it exactly and reproduces the original compressed bytes
for all 51,935 packed chunks in the 115 original files tested.

## Discrepancies with `3DMMVibes/docs` and the C sources

* `koskSbMac` is `0x0202`, not `0x0101` (`UTILSTR.H`).
* The Go docs say `CRPBG` is "used by original 3DMM files" and `CRPSM` by 3DMMForever.
  Every original file examined (115, versions 4 and 5) uses `CRPSM`; `CRPBG` is used
  only by `CHUNK_BIG_INDEX` builds and is mandatory for versions < 4.
* The tail is *at least* 6 `0xFF` bytes (the final partial byte is also 1-padded).
* Besides the two KCD2 C-fallback bugs the Go docs list (last literal byte
  reconstruction; `+`/`&` precedence on 20-bit offsets), **both** C fallback decoders
  read the length bits as `luCur >> (cbit + 1)`, omitting `ibit`. The fallbacks were never
  compiled for x86 (`IN_80386` selects the generated asm), so the asm generators are the
  authoritative description.
* The original KCD2 encoder never splits literal runs; a run of 4096+ incompressible
  bytes is written with a 12-one length prefix, which decoders read as end-of-stream, so
  such data would fail to round-trip. Our encoder splits runs at 4095 bytes (only affects
  data the original would have corrupted).
* `PcflReadForestFromFlo` checks `fpSrc > fpLimSrc + size(ecdf)` (should be
  `fpSrc + size(ecdf) > fpLimSrc`); the subsequent read fails anyway.

## Hardening notes

`mm-chunky` treats all input as hostile: every read is bounds checked, sizes and counts
are validated against the bytes actually present before allocating, the decompressed size
is capped (ratio ≤ 1058:1 implied by the bit costs, and 256 MiB by default), overlapping
GG entries are refused, GST text is budgeted against the string area, chunk and child
counts are capped (`ParseLimits`), overlapping chunk data is reported, graph walks are
iterative, and `mmchunk extract` caps its total output (`--max-output`), refuses to write
through symlinks, and derives file names only from sanitized tags (`[A-Za-z0-9_%-]`,
Windows device names and case collisions avoided) while `pack` refuses manifest paths that
leave the directory. Fuzz targets live in `crates/mm-chunky/fuzz` (`cargo +nightly fuzz run
chunky_file`; also `codec_decode`, `codec_roundtrip`, `groups`).
