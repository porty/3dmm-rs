# Video export

`mmmovie video` (and movie-player's **Export…** panel, which runs the same code) plays a
movie with `mm_movie::Player`, samples the exact timeline at a constant frame rate, renders
the frames on every core at any size, and encodes them with ffmpeg together with the
movie's sound. With smooth motion, the actors' motion is blended between 3DMM's 6 frames a
second.

![6 fps and smooth motion at 24 fps](img/smooth-compare.png)

*Hospital, scene 3, four output frames at 24 fps and the next. Top: without smooth motion
(each 3DMM frame held for four output frames). Bottom: with it. The first and last columns
are the same exact 3DMM frames, bit for bit; the three between are blended. The doctor's
hands stay on the sheet, and Bo on the table moves too.*

## Quick start

```sh
mmmovie video Hospital.3mm --preset smooth-1080p -o hospital.mp4
mmmovie video Venus31.3mm --preset smooth-4k -o venus.mp4            # H.265
mmmovie video Venus31.3mm --preset faithful -o venus-faithful.mp4    # as 3DMM shows it
mmmovie video Venus31.3mm --preset smooth-1080p --codec ffv1 -o venus.mkv   # lossless
mmmovie video Venus31.3mm --preset smooth-1080p --png-sequence -o frames/  # PNGs + audio.wav
```

## Options

A preset sets everything at once; any option given explicitly wins.

| Option | `faithful` (and no preset) | `smooth-1080p` | `smooth-4k` |
|---|---|---|---|
| `--mode faithful\|smooth` | faithful (8-bit) | smooth (truecolor) | smooth |
| `--size WxH\|720p\|1080p\|1440p\|4k` | 544×306 (`--scale N`: × N) | 1920×1080 | 3840×2160 |
| `--fit letterbox\|crop\|stretch` | letterbox | letterbox | letterbox |
| `--upscale nearest\|bilinear\|xbrz\|lanczos` | nearest | xbrz | xbrz |
| `--ss N` (supersampling, 1–4) | 1 | 2 | 2 |
| `--fps` | 30 | 24 | 24 |
| `--smooth` / `--no-smooth` | off | on | on |
| `--codec h264\|h265\|vp9\|av1\|prores\|ffv1` | h264 | h264 | h265 (h264 if ffmpeg has no libx265) |

Other options: `--crf N` (quality, lower is better: default 18 for H.264, 20 for H.265,
31 for VP9, 30 for AV1; ProRes and FFV1 ignore it), `--pix-fmt FMT` (default yuv420p;
yuv422p10le for ProRes, yuv444p for FFV1; `bgr0` makes FFV1 truly lossless),
`--png-sequence` (OUTPUT is a directory: `frame_000000.png`… and `audio.wav`),
`--threads N`, and the selection (`--scene`, `--from`, `--to`), audio (`--no-audio`,
`--soundfont`, `--audio-engine`) and `--work` options of before (`mmmovie video --help`).

The export is written to `OUTPUT.part` beside OUTPUT (a directory `OUTPUT.part/` for a
PNG sequence) and moved over OUTPUT only when it is complete: a failed or cancelled
export (Ctrl-C, the panel's Cancel, also while the sound is mixed) removes it and leaves
an existing OUTPUT as it was. The `.part` name is reserved by creating it exclusively;
if it already exists (another export of the same file, or something left behind),
`OUTPUT.part-1`, `OUTPUT.part-2`, ... is used instead, and only what this export created
is ever removed. With 4:2:0 (the default `yuv420p`) or 4:2:2 the output's
width and height must be even (4:2:2: the width); an odd size is refused before anything
is done, with the nearest size that works (`--size 1919x1080` → use `1920x1080`, or
`--pix-fmt yuv444p`).

**Colour.** The frames are sRGB pictures. For YUV formats they are converted with the
BT.709 matrix to limited range (`scale=out_color_matrix=bt709:out_range=limited`, full
range for `yuvj*`) and the stream is tagged BT.709 (`colorspace`, `color_primaries`,
`color_trc`, `color_range tv`), at every size, 4K included: these are SDR pictures, and
BT.2020 is for wide-gamut HDR. The transfer is tagged `bt709` rather than `iec61966-2-1`
(sRGB) because players treat `bt709` as ordinary SDR video while several ignore or
mishandle the sRGB tag; decoded, the pictures come back within rounding (checked with
FFV1 `yuv444p`: mean error 0.04 per channel). Untagged BT.601, as ffmpeg makes by
default, is shown with shifted colours by players that assume BT.709 for HD. RGB formats
(`bgr0`, `gbrp`) are stored as they are.

Codecs map to the encoders `ffmpeg -encoders` lists, the first found: H.264 `libx264`,
H.265 `libx265` (tagged `hvc1` in MP4/MOV), VP9 `libvpx-vp9` (constant quality,
`-b:v 0`), AV1 `libsvtav1`, `libaom-av1` or `librav1e`, ProRes `prores_ks` (422 HQ), FFV1
(level 3, intra). The container comes from the file name; the audio codec follows it
(AAC; Opus in WebM, FLAC with FFV1 in MKV, PCM with ProRes in MOV).

## Timing: variable pictures, constant frames

3DMM's pictures do not all last 1/6 s: pauses, credits scrolling (one pixel per 1/12 s),
transitions (4 s dissolves and fades), the 1/60 s opening picture and the end fade all
change their lengths. `mm_movie::smooth::Sampler` maps them to a constant rate without
drift: a picture that comes in at *s* ms and ends at *e* ms (from the start of the
selection) covers output frames `round(s·fps/1000)` up to `round(e·fps/1000)`. Rounding
happens at exact times, never accumulates, and every picture starts within half an output
frame of its true time. The video therefore has `round(total·fps/1000)` frames, and the
audio track (mixed by the same rules as before, exactly as long as the timeline) differs
from it by less than one frame. Output frame *k* samples the movie at `k·1000/fps` ms:

- during a dissolve or fade, the transition's progress at the frame's end (so its last
  frame is the complete new picture); during a `black` transition, black;
- during a blended step, the fraction *u* of the step (below);
- otherwise the picture itself.

At 24 fps (4 × 6) a step of 1/6 s is exactly 4 output frames; at 30 fps 5, at 60 fps 10.
Rates that are not multiples of 6 (25, 50) give steps of alternating lengths, as any
constant-rate conversion must.

## Smooth motion

Between two consecutive pictures *A* and *B*, an output frame at fraction *u* of the step
(0 < *u* < 1) draws *A*'s scene with every actor posed in between (`StepBlend::at`). At
*u* = 0 (to 10⁻⁶) it is *A* itself, the same `FrameState` the unsmoothed export renders,
so **the exact 3DMM frames are bit-identical** at their own times: every fourth frame at
24 fps.

**What is interpolated.** For each actor, the body's root matrix and each body part's
*local* matrix (relative to its parent part) are split into translation, rotation (a unit
quaternion), per-axis scale and the residual those leave (the shear of a scale between
rotations, as squash-and-stretch cels have). Translation and residual are interpolated
linearly, rotation by slerp on the shorter arc, scale geometrically (`exp(lerp(ln a,
ln b))`, linearly if a sign flips or a scale is 0). The interpolated locals are composed
down the hierarchy, `world = local · parent world`, as `BODY` does.

*Why locals and not world matrices:* a part's world matrix is its parent's motion plus its
own. Interpolating world matrices independently moves each part's origin in a straight
line while its parent turns about a joint, so a forearm would leave the elbow in the
middle of a swing (`composed_locals_keep_joints` in `smooth.rs` shows a 0.1-unit gap on a
1-unit arm). Composing interpolated locals keeps every child at the end of its parent,
and the result is exact at both ends (checked on every blended step of the six test
movies: at *u* = 1 the composition reproduces *B*'s world matrices).

**What is not interpolated** (the step is held: *A* stays up until *B*, as 3DMM shows it):

| Between *A* and *B* | Why |
|---|---|
| a camera change, a scene change, a transition | a cut must stay a cut; transitions keep their own timing |
| a pause on *A* (time, sound, click), or *A* up for anything but 1/6 s | the hold is part of the movie |
| every actor entering, leaving or changing body | nothing to blend from or to |

A step in which nothing moves is *still*, not held: the pictures of one frame while its
credits scroll (3DMM scrolls them one pixel per 1/12 s before going on to the next frame,
so the actors stand still) or its text boxes change. **Text is not blended**: each output
frame shows the text boxes of the picture up at its time, so a text box appears,
disappears or scrolls exactly when it does in 3DMM while the actors around it move. A
picture that is up for no time (a text change at the end of a frame, with no scrolling
or pause after it) gets no output frames and is skipped: the actors blend from the frame
before it to the frame after it.

Within a blended step, actors are matched by `arid`, per actor and part:

- **Entering, leaving, changing body**: an actor of *A* without a match in *B* (same
  arid, body and parts) is held, drawn as in *A* until *B*; one that enters appears at *B*.
  The others still blend.

- **Teleports**: an actor whose root moves further than `1.5 ×` its route step (the cel's
  step times its size, or the forced `Step`), half its size, and three times its previous
  step's movement (for actors moved by per-frame `Move` events, which have no route step)
  is held. This catches new subroutes and large `Move`s, and leaves walks and recorded
  paths smooth. A teleport does not count as the previous step's movement for the next
  one (the limit stays what it was before the jump).
- **Flips**: a root or part turning more than 115° in one step keeps *A*'s matrix (a flip
  is not a motion; McZee's Cut uses the same limit): its local matrix under the blended
  parent, or its world matrix when the parent part is not drawn (no model, so no
  in-between transform to compose under).
- **Model or material swaps** (a new hand shape or mouth, a costume change): the part
  keeps *A*'s model and material until *B*; its matrix is still blended so it stays
  attached.

`mmmovie video` reports how many steps were blended, how many were still and why the
others were held (`cargo run --release -p mm-movie-cli --example smooth_stats -- *.3mm`
counts them for whole movies without rendering). At 24 fps, held steps (all reasons) before
and after matching actors by arid, still steps and skipping zero-length pictures:

| Movie | Steps | Held before | Held now | Still | Blended now | Actors held (teleport / cast) |
|---|---|---|---|---|---|---|
| HOSPITAL | 684 | 25 | 17 | 38 | 629 | 3 / 2 |
| JUNGLE | 595 | 58 | 56 | 44 | 495 | 9 / 1 |
| SPACE | 1153 | 230 (162 text/scroll, 49 cast) | 24 | 260 | 869 | 22 / 18 |
| VENUS31 | 1854 | 1425 (1347 text/scroll) | 37 | 1450 | 367 | 121 / 2 |
| SPROG | 1880 | 568 | 46 | 591 | 1243 | 3 / 4 |
| TERROR | 4158 | 976 | 30 | 1018 | 3110 | 35 / 1 |
| THEBOOK | 1285 | 69 | 31 | 160 | 1094 | 76 / 14 |
| THETHIEF | 738 | 349 | 24 | 378 | 336 | 8 / 1 |
| WHERE | 836 | 196 | 11 | 187 | 638 | 1 / 0 |

"Blended" before also counted the steps in which nothing moves (now still: they are
rendered once, not as identical in-betweens). What is held now is camera cuts,
transitions, pauses and odd lengths, and steps where every actor changes.

movie-player's **Smooth motion** button (B) does the same at the display's rate during
playback.

## Resolution

The stage (3DMM's 544×306, exactly 16:9) is rendered at its output size: `--fit
letterbox` scales it to fit and fills the rest with black (bars above and below for 4:3,
at the sides for 21:9), `crop` fills the output and cuts off the overflow, `stretch`
distorts. 720p, 1080p, 1440p and 4K are all 16:9, so the stage fills them.

- **Actors** are rendered at the output size times `--ss` and box-filtered down, so edges
  are antialiased (smooth mode; faithful mode is 8-bit and also supersampled).
- **Backgrounds** are 544×306 pictures. `--upscale` chooses how they are resampled to the
  stage's size (smooth mode only; faithful pictures are palette indices and always
  nearest): `nearest` (blocky, exact), `bilinear` (soft), `lanczos` (Lanczos-3, sharp,
  slight ringing), `xbrz` (edge-aware: `mm_image::scale::xbrz`, xBRZ's corner analysis
  and line rules with blend weights computed as the area each output sub-pixel's line
  covers, at the next integer factor up to 6×, then Lanczos-3 to the exact size). The
  background's holes (where nothing is pre-rendered) are first filled with the colours
  next to them, so no filter darkens their edges with the hole's black. The
  backgrounds' depth (ZBMP) is always sampled nearest at the render resolution, so the
  scenery hides actors exactly where it does at 544×306. A colour edge of a smoothed
  background can therefore sit up to half a source pixel from its depth edge.
- **Text boxes** are laid out by Kauai's rules with the Windows fonts' metrics in 3DMM's
  pixels, then rasterised at the output size (positions and font sizes scaled, glyphs
  drawn at full resolution).

## Rendering in parallel

`mm_movie_cli::export::render_frames` plays the selection on the calling thread
(posing is cheap), turns it into runs of identical output frames, and renders each run on
a rayon pool, one `FrameRenderer` per worker (forked from one renderer, sharing its camera
views: the first worker to need a view upscales it, the others wait for it, so each
background is upscaled once). A picture needed by a held run and by the transitions on
either side is rendered once. At most `threads + 2` runs are submitted and not yet
written: a slow run holds back new ones instead of letting finished frames pile up
behind it, so the reorder buffer is bounded too. PNG sequences are encoded on the
workers (fast `fdeflate` compression; opaque frames as RGB) and written in order. The
default thread count is the machine's, limited so the export fits in 8 GiB: per thread
its render target (a 4K, 2× supersampled target is 7680×4320, 10 bytes a pixel), the
frames it holds and an upscaling in progress (xBRZ's intermediate picture and Lanczos'
buffer: 170 MB at 4K); for all, the 8 cached views (`--threads N` overrides it).

Measured on an AMD Ryzen 9 9950X3D (16 cores, 32 threads), release build, with x264/x265
encoding included:

| Export | Frames | Threads | Wall time | Frames/s |
|---|---|---|---|---|
| Hospital (136.5 s), smooth-1080p, H.264 | 3276 | 32 | 30.2 s | 108 |
| Venus31 (211.8 s), smooth-1080p, H.264 | 5082 | 32 | 38.9 s | 131 |
| Hospital, faithful 1080p, FFV1 (lossless) | 3276 | 32 | 16.4 s | 200 |
| Hospital scene 4 (`--scene 3`, 44.2 s), smooth-4k (2× SS), H.265 | 1060 | 19 | 61.5 s | 17 |
| same, H.264, `--threads 32` | 1060 | 32 | 58.1 s | 18 |
| same, H.264, `--ss 1` | 1060 | 32 | 24.3 s | 44 |
| same, smooth-4k H.264, default threads (now 13), peak RSS 5.8 GB | 1060 | 13 | 62.7 s | 17 |
| same, `--threads 32`: peak RSS 11.5 GB (11.8 GB before views were made once) | 1060 | 32 | 52.5 s | 20 |
| Hospital scene 4, smooth-1080p, `--png-sequence` (was 344 s, 3.1 frames/s) | 1060 | 32 | 11.4 s | 94 |

At 4K with 2× supersampling each frame is a 33-megapixel render; that is memory-bandwidth
bound and scales little past ~20 threads.

## Verification

- **Durations** (`ffprobe`): Hospital smooth-1080p, video 136.500 s (3276 frames at 24
  fps), audio 136.517 s, timeline 136.517 s; Venus31, video 211.750 s (5082 frames), audio
  211.767 s, timeline 211.767 s. Each within one frame.
- **Exact frames**: Hospital at 1920×1080, faithful mode, `--upscale nearest --ss 1`,
  exported losslessly (FFV1, `bgr0`) with and without `--smooth` and compared with
  `ffmpeg -f framemd5`: all 1026 frames where a picture starts are identical; the frames
  that differ are in-betweens. `cli.rs` (`smooth_png_sequence_keeps_exact_frames`) checks
  the same on PNG sequences.
- **In-betweens** looked at mid-motion (Hospital scene 3, Venus31 scene 8, in the
  player and in exports): no detached limbs, no popping.

## Limitations

- Only actors are blended. The camera never moves between frames in 3DMM, so there is
  nothing to blend there; text, sound and transitions keep 3DMM's timing.
- Held steps stay at 6 fps: camera cuts are as abrupt as in 3DMM, and so is the step
  into and out of a pause. An actor that enters appears at its first frame.
- The player's smooth motion plans one picture ahead, so it holds the step before a
  zero-length text picture that the export blends across.
- A part that swaps model halfway through a gesture keeps the old model until the next
  exact frame (a mouth shape changes on 3DMM's frame, not between).
- Teleport and flip detection are heuristics; an actor moved by very large per-frame
  `Move` events (Venus31's laser bolts) is blended as a fast motion.
- Background upscaling recovers no detail: the scenery is still a 544×306 picture.
- The Export panel exists only in native builds (it needs ffmpeg and threads).
