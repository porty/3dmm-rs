# Movie playback

`mm_movie::Player` plays a movie the way 3D Movie Maker 1.0 does and yields one
`FrameState` for every picture 3DMM puts on screen, with its exact time, duration,
transition, posed actors (part matrices and materials), text boxes and sound cues. It has no
GUI or audio dependency: `mmmovie render`/`video` and `movie-player` are both drivers of the
same states. The formats are in [formats/movie.md](formats/movie.md).

References are to `Microsoft-3D-Movie-Maker/SRC/ENGINE`: `MOVIE.CPP` (`MVIE::Play`,
`FCmdRender`, `FSwitchScen`, `DoTrans`), `SCENE.CPP` (`SCEN::FGotoFrm`, `_FPlaySev`,
`FReplayFrm`, `PlayBkgdSnd`), `ACTOR.CPP` (`ACTR::FGotoFrame`, `_FDoFrm`, `_FDoAevCore`,
`_AdvanceRtel`, `_MatrixRotUpdate`, `_FComputeLifetime`), `ACTRSND.CPP`, `MSND.CPP` (`MSQ`),
`TBOX.CPP`, and `kauai/SRC/GFX.CPP` (`GNV::Dissolve`).

## Clock and frame loop

3DMM plays at 6 frames per second (`kfps`): the movie clock ticks 60 times a second
(`kdtimSecond`) and a frame is 10 ticks (`kdtimFrame`, 166.67 ms). Each *frame command*
(`MVIE::FCmdRender`) does, in order:

1. Bring the text boxes to the current frame (`SCEN::FGotoFrm` with actors disabled).
2. Start the sounds queued while advancing to this frame (`MSQ::PlayMsq`).
3. If a credits text box is at its first frame and its text doesn't fit, scroll it one pixel
   every 5 ticks (83.3 ms) until it fits (`TBOX::FNeedToScroll`, `kdtsScrolling`).
4. Run the frame's pause: until a click, until no non-looping sound is playing (polled by
   a 1-tick alarm, so it ends on the first tick after the sounds), or for a number of
   ticks (at least one: `CLOK::FSetAlarm` never waits less).
5. Set the next frame command 10 ticks later, then advance: either `FGotoFrm(n + 1)` or, on
   the scene's last frame, switch to the next scene (or stop at the end of the movie).
6. Render. The advanced frame goes on screen right away: the application loop flushes
   invalidated views before the next command (`APPB::TopOfLoop`).

So the 3-D picture of frame *n + 1* is on screen one frame period **before** its sounds
start and its text boxes change. `Player` reproduces that: a `FrameState` of kind `Frame` is
the new 3-D picture, and a `Text` state follows 1/6 s later if the text boxes changed;
sound cues carry their exact start times. Pauses and scrolling extend the hold of the
picture they happen on.

Seen in retail 3D Movie Maker under Wine ([retail-testing.md](retail-testing.md#text-timing)):
a text box shown from frame 10 appears when the Studio's frame counter shows 10, while the
3-D picture is already frame 11, and a box hidden at frame 15 goes at counter 15.

When a scene ends, the next one is opened (`MVIE::FSwitchScen`: start events, then
`FGotoFrm(first)` with pauses disabled; then `FReplayFrm` replays the first frame's sounds
and pauses), looping wave sounds are stopped, and the old scene's transition runs at once,
from the old picture to the new scene's first frame:

| Transition | What is shown | Duration |
|------------|---------------|----------|
| cut (and none) | the new picture | 0 |
| dissolve | pixels switch to the new picture in random order (`GNV::Dissolve`) | 4 s (`kdtsTrans`) |
| fade to black / white | dissolve to the colour (2 s), then to the new picture (2 s) | 4 s |
| black | black, until the next frame command draws the new picture | 1/6 s |

The new scene's first frame command runs when the transition is over, or 10 ticks after the
switch if that is later. At the very beginning, the first frame is already on screen when
play starts; `MVIE::Play` sets the first alarm to 0, which the clock makes one tick, so the
first frame command runs 1/60 s later (a one-frame opening scene lasts 17 ms). At the end,
the movie checks whether any sound is playing as it advances past the last frame; the
last picture stays one more frame period, then, if something was playing, the master
volume fades out in 12 or 13 steps of a quarter second (`kdtimVlmFade`) and everything
stops (`FadeOut` on the last state).

Movie time is kept in milliseconds as `f64`; durations are exact multiples of 1/60 s
except sound waits.

## Actors

Each actor is a port of `ACTR`'s playing state machine, with routes in 16.16 fixed point as
in the original, so they reach each place in the same frame:

- An actor has a route of nodes split into subroutes, and an event list sorted by route
  location (`RTEL`: node, distance past it, frames spent there). `Add` events start a
  subroute and run when their **frame** comes (`_FIsAddNow`); every other event runs when
  the actor's route location reaches the event's location.
- Every frame (`_FDoFrm`) the actor moves along the route by the step size: the current
  cel's `dwr` from the template (or the forced `Step`; `Step 0` stands still and counts
  frames in `dnfrm`), times the `Size` scale (`_FGetDwrPlay`). Moving stops at the end of a
  subroute. If an `Action` or `Step` event lies within the step, the actor is shown at the
  event's location instead (`_AdvanceRtel`).
- Events up to the new location run. Then the cel advances by one, unless the actor is
  frozen, an `Action` or `Add` happened this frame, or the subroute and its events are over.
  The template wraps the cel number (`TMPL::FSetActnCel`).
- Orientation (`_MatrixRotUpdate`): rest orientation, then `Pull` stretch and `Size` scale,
  then either the held rotation (`RotateHold`, or whenever the actor didn't move in x/z), or
  the forward rotation (`RotateForward`) followed by the path orientation: the yaw (and, for
  actions with `factnRotateX`, pitch) of a weighted average of the last three route segments
  (`_CalcRteOrient`, `_UpdateXyzTan`, `_ApplyRotFromVec`), or the `Add` event's angles on a
  single-point subroute and for 3-D text. The body's root is that matrix translated to the
  route origin + subroute translation (`Add` + `Move`s) + the point (or the `Tweak`).
- Body: each actor keeps an `mm_model::Body` (`BODY`), driven as `ACTR` drives it: the
  default costume on each `Add` (and on rewinds), the cel installed (`TMPL::FSetActnCel`)
  on `Add` and `Action` events and on every frame shown, `Costume` events applying a
  custom material (to the set the CMTL names, accessory models included) or a generic
  material (materials only). A part whose cel has no model (`chidNil`) keeps the model it
  had; parts without a model or material use their parent's, as BRender does.

The actor's last frame can be recomputed from its events (`play::computed_last_frame`,
`_FComputeLifetime`) and compared with the value stored in the file: 345 of the 351 actors
in the samples agree; the others were extended by editing (`_FAddDoAev` raises `nfrmLast`
without recomputing) and playback does not depend on it.

## Sounds

Scene and actor sound events are *enqueued* in the movie sound queue during the advance
(`MSQ::FEnqueue`): a non-queued sound replaces a waiting one of the same channel (actor or
scene, sound type, actor id), a motion-matched sound (played whenever the action reaches its
cel) is low priority. When the frame command plays the queue (`MSND::Play`), a sound stops
everything its channel plays unless it is queued (then it starts when the channel's last
sound ends); a looping sound plays until stopped; the same MIDI sound is not restarted while
it is still playing; a "no sound" stops the channel. Scene changes stop looping waves; the end
stops everything. `Player` keeps this timing with the sounds' real lengths (RIFF WAVE header;
for MIDI, the time stamp of the last event of the Kauai stream), which is what "wait for
sound" pauses need. Nothing is played here; each `FrameState` lists `SoundCue`s (start,
offset, volume, loop, expected end) and `SoundStop`s, which `mm-audio` mixes (see
[Audio](audio.md)).

## Faithful and approximate

| Part | Status |
|------|--------|
| Frame timing, scene switches, transitions, pauses (time, sound), end fade | Same rules as the engine. Checked against McZee's Cut, which runs the real engine headless: every scene start and every movie end of its six test movies within 55 ms (its clock advances in 5 ms ticks; table below). |
| Actor positions, orientations, cels, costumes, camera changes | Ported line by line. All 3654 actor captures (every body part's world matrix) of Venus31 and the 3-D text of City Tour match the real engine's, as do all camera changes. |
| 3-D text templates | Generated as `TDT.CPP` does, in `f32` instead of fixed point (< 0.01 units off). |
| Wait-for-click pauses | Nobody clicks: they last `PlayerOptions::click_pause_ms` (3 s, as McZee's Cut). |
| Credits scrolling | Laid out by a port of Kauai's line breaking (`CHR`, `TXTG::_CalcLine`) with the GDI metrics of the fonts 3DMM used (Comic Sans MS, Arial, Times New Roman, Courier New: hinted widths from their `hdmx` tables, heights from `VDMX`; only the metrics are bundled, `crates/mm-movie/data`). Exact where the fonts list hinted widths for the size; otherwise widths are rounded linear ones (within a pixel per character). Venus31's opening credits scroll 596 px, as in the real engine; its closing credits and Space's are within one pixel (83 ms). |
| Text box drawing | Each character is drawn with the bundled Inter font in the cell GDI gives it (same lines, positions, size), colours from the palette. Black text is drawn yellow, as 3DMM does (`TBXG::_FetchChp`). |
| Transition pictures | `render::transition_frame` dissolves in a fixed pseudo-random pixel order; the original's order depends on a random seed and the real time elapsed. |
| Prerendering | 3DMM bakes still actors into the background between camera cuts (an optimisation); not needed here and not visible. |
| Sound output | `mm-audio` (see [Audio](audio.md)): waves decoded as Windows did, mixed in mono with the engine's volumes, loops and end fade; MIDI streams arbitrated as Kauai's MIDI device does, synthesized with a General MIDI SoundFont (the Windows synthesizer's sound is approximated). |

## Verification

`cargo test -p mm-movie --test movies` with `MM_CONTENT_DIR` and `MM_MOVIES_DIR` set plays all
24 distinct sample movies found in the reference trees to the end: no decode, load or
playback warnings, every scene frame shown exactly once, finite poses, stored lifetimes
mostly equal to recomputed ones. With `MM_CI_DIR` pointing at an extracted McZee's Cut CI
run (`git archive origin/ci-results runs/<rev>/render`), it also compares poses, cameras and
transition times with the real engine as described above.

Retail 3D Movie Maker under Wine, timed by `scripts/retail/retail.py check` from the
click on Play until the Studio is idle again (so up to about a second more), played Bongo
in 28.0 s, The Lodge in 45.0, Graveyard in 50.3 and City Tour in 70.1
([retail-testing.md](retail-testing.md)).

Movie lengths (s) as played: Bongo 28.0, Booooo 32.0, City Tour 68.4, Graveyard 49.4,
Haunted 83.2, Hospital 136.5, Jungle 129.4, Message 140.0, Space 202.4, Sprog 339.8,
Terror 643.7, The Book 248.2, The Lodge 44.0, The Thief 153.7, Venus31 211.8, Where 136.8.

Against McZee's Cut's capture of the real engine (end of the movie, s):

| Movie | Real engine | Here | Difference |
|-------|-------------|------|------------|
| City Tour | 68.370 | 68.350 | -0.020 |
| Hospital | 136.555 | 136.517 | -0.038 |
| Jungle | 129.395 | 129.350 | -0.045 |
| Space | 202.390 | 202.350 | -0.040 |
| The Book | 248.235 | 248.183 | -0.052 |
| Venus31 | 211.790 | 211.767 | -0.023 |

The remaining differences grow by a few ms per transition: the capture's clock rounds
to 5 ms.

`cargo test -p mm-movie --test synthetic` checks the timing rules on small movies built in
the test, without content or sample movies.

## Seeking

`Player::seek_picture(k)` plays (without posing) up to picture `k` and returns it posed,
whatever its kind (text and scroll pictures included); `Player::seek(scene, frame)` does
the same for the first movie-frame picture at or after a frame. Both rewind only if the
picture was already returned or made unposed, and pictures after it are posed
(`FrameState::posed`).
