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
4. Run the frame's pause: until a click, until no non-looping sound is playing (checked
   every clock pass), or for a number of ticks.
5. Set the next frame command 10 ticks later, then advance: either `FGotoFrm(n + 1)` or, on
   the scene's last frame, switch to the next scene (or stop at the end of the movie).
6. Render. The advanced frame goes on screen right away: the application loop flushes
   invalidated views before the next command (`APPB::TopOfLoop`).

So the 3-D picture of frame *n + 1* is on screen one frame period **before** its sounds
start and its text boxes change. `Player` reproduces that: a `FrameState` of kind `Frame` is
the new 3-D picture, and a `Text` state follows 1/6 s later if the text boxes changed;
sound cues carry their exact start times. Pauses and scrolling extend the hold of the
picture they happen on.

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
play starts, so it is replaced as soon as the first command has run (0 s unless it has a
pause). At the end, the last picture stays one more frame period; if sounds are still
playing, the master volume then fades out in 12 or 13 steps of a quarter second
(`kdtimVlmFade`) and everything stops (`FadeOut` on the last state).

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
- Costumes: each subroute starts with the template's default costume; `Costume` events apply
  a custom material (to the set the CMTL names, including accessory models) or a generic
  material (materials only). Parts without a material inherit their parent part's, as
  BRender does.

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
sound" pauses need. Nothing is played; each `FrameState` lists `SoundCue`s (start, offset,
volume, loop, expected end) and `SoundStop`s.

## Faithful and approximate

| Part | Status |
|------|--------|
| Frame timing, scene switches, transitions, pauses (time, sound), end fade | Same rules as the engine. Checked against McZee's Cut, which runs the real engine headless: transition times of all six of its test movies within 60 ms (its clock advances in 5 ms ticks) and the movie end within 70 ms, except movies with long credits (below). |
| Actor positions, orientations, cels, costumes, camera changes | Ported line by line. All 3654 actor captures (every body part's world matrix) of Venus31 and the 3-D text of City Tour match the real engine's, as do all camera changes. |
| 3-D text templates | Generated as `TDT.CPP` does, in `f32` instead of fixed point (< 0.01 units off). |
| Wait-for-click pauses | Nobody clicks: they last `PlayerOptions::click_pause_ms` (3 s, as McZee's Cut). |
| Credits scrolling | Approximate: its length depends on Windows' font metrics. Line heights use the real fonts' metrics (Comic Sans MS, Arial, Times New Roman, Courier New); widths, and so line breaks, are estimated. The first credits of Venus31 end within 20 ms of the real engine; long credits differ by up to ~1.6 s. |
| Text box drawing | Approximate: drawn with the bundled Inter font, at the original size and line heights, colours from the palette. 3DMM uses Windows fonts. |
| Transition pictures | `render::transition_frame` dissolves in a fixed pseudo-random pixel order; the original's order depends on a random seed and the real time elapsed. |
| Prerendering | 3DMM bakes still actors into the background between camera cuts (an optimisation); not needed here and not visible. |
| Sound output | Not produced (cues only). |

## Verification

`cargo test -p mm-movie --test movies` with `MM_CONTENT_DIR` and `MM_MOVIES_DIR` set plays all
24 distinct sample movies found in the reference trees to the end: no decode, load or
playback warnings, every scene frame shown exactly once, finite poses, stored lifetimes
mostly equal to recomputed ones. With `MM_CI_DIR` pointing at an extracted McZee's Cut CI
run (`git archive origin/ci-results runs/<rev>/render`), it also compares poses, cameras and
transition times with the real engine as described above.

Movie lengths (s) as played: Bongo 28.0, Booooo 32.0, City Tour 68.3, Graveyard 49.3,
Haunted 83.2, Hospital 136.5, Jungle 129.3, Message 140.0, Space 203.7, Sprog 336.3,
Terror 642.1, The Book 248.2, The Lodge 44.0, The Thief 150.9, Venus31 210.2, Where 135.7.
