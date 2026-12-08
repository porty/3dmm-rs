# GUI: Rune

Our GUI apps use [Rune](https://github.com/anomalyco/rune), a GPU-rendered Rust UI
framework (MIT, pre-release). It draws through wgpu (Vulkan, Metal, D3D12, GLES, or WebGPU on
the web). It does its own text and layout, with an Elm-like `view(&State, &mut Cx) -> El`
model. Apps don't use Rune directly. They go through `crates/mm-gui`, a thin layer that keeps
the Rune-specific surface small.

![gui-demo](img/gui-demo.png)

*`apps/gui-demo`: a virtualized 50-item list, playback controls, and a 320×200 CPU-rasterized
cube scaled 2× (integer, nearest-neighbour). Rendered headless with
`gui-demo --snap docs/img/gui-demo.png --at 1.5 --size 1100x700 --scale 1`.*

## How we depend on it

- `crates/mm-gui/Cargo.toml` uses
  `rune = { git = "https://github.com/anomalyco/rune", rev = "79a187d0e481d638f6a61864063f94492e02ff04" }`.
  That is the head of Rune's `dev` branch on 2026-11-28. Rune says `dev` is never rewritten, so
  a pinned rev stays fetchable. On non-wasm targets the `native-file-dialog` feature is also
  enabled.
- The workspace root `Cargo.toml` has a `[patch.crates-io]` block that points these crates at
  the same URL and rev: `winit`, `sctk-adwaita`, `parley_engine`, `wgpu-hal`, `naga`,
  `accesskit_windows`, `accesskit_macos`, `accesskit_atspi_common`. This list matches Rune's own
  root `Cargo.toml` at that rev.
  - **Why the patches:** Rune vendors patched forks of these crates. Examples are winit fixes,
    a Wayland CSD frame that winit calls into (`AdwaitaFrame::content_corner_radius`; without
    the `sctk-adwaita` patch the build fails), wgpu-hal additions (DX12 adapter picking,
    partial presents), naga fixes and accessibility fixes. Cargo never applies a
    dependency's `[patch]`, so the workspace that builds the app has to repeat them.
  - **Every Rune line must use the same URL and the same rev.** If they differ, you get two
    copies of Rune whose types don't match, or a "Patch `x` was not used" warning.
- **Bumping:** pick a new `dev` rev and read `git show <rev>:Cargo.toml` in a Rune clone. Update
  the rev in `crates/mm-gui/Cargo.toml` (two lines) and in every patch line, and add or remove
  patch entries to match Rune's list. Then run `cargo check` and look for "Patch … was not used"
  warnings. Rune ships `scripts/check_rune_pins.py` to check this automatically.
- Rune pins Rust 1.99.1 in its own repo. It builds without problems on our 1.100.1.
- Build-time requirements on Linux: `libxkbcommon` and `wayland` development files. These are
  present on Arch/Omarchy.
- Cost: the first build of Rune and its dependencies takes about 1.5 minutes in debug on this
  machine. Rune pulls in wgpu, zbus, accesskit, parley, resvg and others.

## Mechanisms chosen

| Need | Mechanism | Where in Rune (rev above) |
| --- | --- | --- |
| CPU framebuffer that changes every frame | `rune::Pixels` handle + `El::pixels`; frames are handed over with `Pixels::replace(w, h, Vec<u8>)`, which returns the previous frame's `Vec` | `crates/rune-image/src/pixels.rs` (`replace` ~L237, `with_rgba` ~L311); `crates/rune/src/el/visuals.rs` (`pixels` ~L233) |
| Nearest-neighbour scaling | `El::image_filter(ImageFilter::Nearest)` (samples mip 0 with point filtering) | `visuals.rs` ~L340; demo in `examples/shapes` |
| Integer scaling | mm-gui works out the size itself. `Cx::layout_size(key)` returns the size the view had last frame and `Cx::env().scale` the device scale; mm-gui picks the largest whole device-pixel factor and sizes the image element to it (`mm_gui::image_size`) | `crates/rune/src/runtime/layout_read.rs` ~L324 |
| Mouse drag (any button) | `El::on_drag` + `El::pointer_buttons([Primary, Secondary, Middle])`; `tx.button()` tells which button | `crates/rune/src/el/handlers.rs` (`on_drag` ~L89, `Drag` ~L247); `crates/rune/src/input/canvas_input.rs` (`pointer_buttons` ~L383) |
| Wheel / trackpad | `El::on_wheel` (`WheelEvent { dx, dy, x, y, mods, notch, precise }`) | `canvas_input.rs` (`on_wheel` ~L238, `WheelEvent` ~L23) |
| Keyboard | `AppSpec::on_key` for keys no focused control took (wrapped as `App::key`); `El::on_key` on focused elements (used by the list for Up/Down) | `crates/rune/src/tooling.rs` (`AppSpec` ~L17); `crates/rune/src/el/focus.rs` ~L132 |
| Animation tick / timer | `AppSpec::poll(state, clock, tx)` runs at the start of each frame. `tx.wake_after(Duration::ZERO)` asks for the next vsync-paced frame; `wake_at(t)` / `wake_after(d)` set coarser timers. No timer thread is created. Wrapped as `App::tick` + `Ticker` | `crates/rune/src/el/tx.rs` (`wake_after` ~L446, `wake_at` ~L528) |
| Long lists with selection | `El::virtual_rows(count, row_h, key_fn, build_fn)` inside a `.scroll(ScrollSpec)` viewport, which builds only the rows in view; `tx.scroll_into_view(row_key)` for keyboard navigation | `crates/rune/src/el/virtual_rows.rs` ~L99 |
| Opening files | `Tx::open_file` / `save_file` / `open_files` / `open_folder` (feature `native-file-dialog`). Uses rfd on macOS/Windows and Rune's own XDG portal client (zbus) on Linux, so there is no GTK dependency and **no need for a separate `rfd` dependency** | `crates/rune/src/file_dialog.rs` ~L491 |
| Full screen | `Tx::set_full_screen` (borderless over the display) and `Cx::is_full_screen`, wrapped as `Ticker::set_fullscreen` / `mm_gui::is_fullscreen`. On the web mm-gui uses the Fullscreen API on the page instead of winit's canvas full screen, so the stage overlay stays visible; `Ticker::request_fullscreen` also hands the app a callback when the browser refuses | `crates/rune/src/el/tx.rs` (`set_full_screen` ~L604); `crates/rune/src/runtime/cx.rs` (`is_full_screen` ~L435) |
| Menus, tooltips | Rune has native pop-up menus only on macOS and Windows, so `widgets::menu` draws its own: `El::anchored` next to its button, `El::modal(true, ..)` (click outside or Escape closes), `focus_group` (Up/Down). Choices are `widgets::menu_choice` (role `menuitemradio`). Tooltips are `El::help` (+ `help_keys` keycaps); `El::help_side` puts them beside a control (the player's bars, so none lands on the stage overlay) | `crates/rune/src/el/anchor.rs`; `crates/rune/src/el/focus.rs` (`modal` ~L591, `focus_group` ~L234); `crates/rune/src/el/help.rs` |
| Buttons that don't keep focus after a click | `El::keyboard_focus_only` (Tab focuses them, a click doesn't, so Space after a click goes to the app); `widgets::list_with(.., click_lets_go)` also `Tx::blur`s after a row click | `crates/rune/src/el/focus.rs` ~L218 |
| Key auto-repeat, focus | `App::key_input` gets `KeyInfo { repeat, focused }` from `Tx::key_repeat` and `Tx::focused`, so toggles can ignore a held key | `crates/rune/src/el/tx/keys.rs` |
| Sliders for assistive technology | `widgets::slider_with`: `El::on_step` (arrows, Page Up/Down, AccessKit increment/decrement), `on_step_limit` (Home/End) and `on_set_value` (AccessKit set-value), all through one clamped callback | `crates/rune/src/el/focus.rs` ~L433 |
| Saving on close | `App::closing` runs from Rune's `on_close` and `on_quit` (native), whatever closes the window | `crates/rune/src/app.rs` ~L948 |
| Headless proof | Debug builds accept `--snap`, `--tree`, `--script`, `--video`, `--size`, `--scale`, `--scene`, `--at`. Release builds need the `tooling` feature | `crates/rune/README.md`, "Agent tooling" |

### Options we didn't use

- **`NativeSurface` + `ByteFrame`** (`crates/rune-media/src/native_surface/`). This is a
  latest-wins video frame slot built for decoders. It accepts BGRA or NV12 planes, and on macOS
  it can import CoreVideo buffers with no copy. It only offers `SurfaceFit::{Fit, Fill}` and has
  no nearest-neighbour or integer-scale option. Off macOS it uploads byte planes, just as
  `Pixels` does. If profiling ever shows the `Pixels` atlas path is a bottleneck, it is worth
  another look, for example for 4K video export previews.
- **`App::compositor` / `Compositor`** (`crates/rune/src/compose.rs`). This hooks custom GPU
  passes (wgpu) over the frame. It would be the right tool if we ever move rendering to the GPU
  (wgpu shaders drawing the scene directly). It is unnecessary for a CPU renderer.
- **`canvas` / `Shape` / `Path`** vector drawing. Good for timeline UIs and gizmos, not
  for pixel buffers.
- **`Live` values** (`live_offset`, `live_opacity`, …). These drive per-frame UI motion
  without re-running the view. They could animate a timeline playhead cheaply.

## The framebuffer view (`mm_gui::FramebufferView`)

```rust
// state
fb: Framebuffer,          // width × height straight-alpha sRGB RGBA; size-checked, private fields
view: FramebufferView,    // owns the rune::Pixels handle

// App::tick (Rune poll), when something changed:
renderer.draw(&mut self.fb);
changed |= self.view.present(&mut self.fb);  // zero-copy hand-off; true if the size changed
ticker.next_frame();              // keep ticking while playing

// App::view
self.view.element(cx, "stage", ViewOptions { scaling: Scaling::Integer, filter: Filter::Nearest },
                  theme.stage, |s: &mut MyApp, e: ViewEvent| s.on_view(e))
```

- `present` moves the framebuffer's pixels into the `Pixels` handle and puts the previously
  shown `Vec` back (or a new black one on the first two frames). In steady state, two buffers
  alternate with no allocation. **After `present`, `fb` holds an older frame.** A renderer
  that redraws only dirty regions should call `present_copy`, which costs one extra memcpy.
  `Framebuffer` keeps `rgba().len() == width * height * 4` by construction (`try_new`,
  `from_rgba`, `try_resize` check sizes, at most 16384 per side), which is what
  `Pixels::replace` asserts. `present` returns true when the size changed: return that from
  `tick`, because the element's layout (aspect, scale) is computed when the view is built.
  Event positions are computed when the event arrives, from the shown frame's size and the
  image element's laid-out size (`"{key}-image"`), so they are right even before that rebuild.
- `ViewEvent::{DragStart, DragMove { dx, dy, .. }, DragEnd, Wheel { dy, .. }}`. Positions are in
  framebuffer pixels (usable for picking). Deltas are in UI points and incremental. The
  "already reported" drag travel (one slot per mouse button) lives in the `FramebufferView` and not in the handler closure,
  because the view, and with it the closure, is rebuilt after every drag event. An early
  version got this wrong and reported cumulative deltas.
- **Per-frame cost:** our side is a `Vec` swap, with no copy. Rune's side: setting `Pixels`
  wakes only the windows showing it, without re-running the view. At draw time a same-size
  stream reuses its slot in a 1024² RGBA atlas page and does one row copy into the page plus a
  texture upload (no mips, no reallocation). For 640×480 that is about 1.2 MB memcpy plus about
  1.2 MB upload per frame, which is negligible. Images over 1024 px on a side get their own
  standalone texture (up to 8192). Headless at 1100×700 @2×, the whole demo frame (UI build +
  encode, excluding our rasterizer) measured p50 1.7 ms CPU.
- Integer scaling needs the view's size from the *previous* layout. On the very first frame
  (nothing has been laid out yet) the image falls back to `aspect_fit`. It snaps one frame later.
  `pixel_snap` (on by default) keeps the image on whole device pixels.
- **Web, CPU canvas** (`ViewOptions::overlay`, on in the player and the actor viewer): when
  the browser has neither WebGPU nor WebGL2 on a GPU, Rune paints the page on its CPU canvas,
  every pixel of a scaled image in wasm (a stage of ~1.5 Mpx costs ~37 ms per new frame, 6 Mpx
  at 2× DPI ~145 ms). A view with `overlay` then shows its frames in a `<canvas>` of its own
  (`canvas[data-mm-stage]`, `web.js`), one pixel per device pixel, placed over the image's
  `Cx::window_layout`, with `pointer-events: none` so input still reaches Rune. Rune draws the
  image element empty meanwhile. `present` hands each frame to `web.js`, which scales it as
  Rune draws an image: over the device pixels between the image's rounded edges,
  nearest neighbour at pixel centres for `Filter::Nearest` (column and row maps, one
  `putImageData`), `drawImage` with smoothing for `Filter::Linear`. Overlay and Rune's own
  drawing were compared at device pixel ratios 1–3 (`scripts/web-overlay-check.mjs`). The view
  is rebuilt when Rune goes to or from the CPU canvas (the GPU taking over after start-up, a
  lost GPU), also while nothing is presented (checked each poll); overlays a view build
  doesn't place are hidden (`view_tramp`), and dropped views remove theirs. Anything Rune draws over the image would be hidden, except elements the
  view names in `ViewOptions::covers` (the player's menus and full-screen controls): the
  overlay leaves their rectangles uncovered (`clip-path`, after making them disjoint, as
  even-odd would cover an overlap again), and they should be opaque since
  the image under them is empty. Views with UI on the stage itself (the editor's text tool)
  leave the overlay off. See [performance.md](performance.md).
- The view has no minimum size: the image is sized from last frame's space, and would
  otherwise hold the view at that size when the space shrinks.
- Palettized 8-bit frames (3DMM's native format): `Framebuffer::blit_indexed(w, h, indices,
  palette)` expands to RGBA on the CPU. Rune has no indexed texture format.

## Platform status

| Platform | Status |
| --- | --- |
| Linux, Wayland (Hyprland) | **Works.** Native Wayland window (not XWayland); headless snapshots and scripts work; Vulkan on an NVIDIA RTX 3090. Rune falls back to a CPU painter if there is no Vulkan driver. `mm_gui::App::APP_ID` sets the Wayland app-id / X11 class through `rune::set_app_id` (without it the class is empty, so window rules can't match). |
| Linux, X11 | Supported by Rune (needs `libxkbcommon-x11` at runtime). Not tested here. |
| Windows | Supported by Rune (D3D12, with a CPU first-frame path); MSVC toolchain recommended (GNU needs MinGW binutils). Not tested here. |
| macOS | Supported by Rune (Metal). Not tested here. |
| wasm32 web | **Builds and renders.** See below. |
| amd64 / arm64 | Pure Rust plus system libraries; nothing architecture-specific in our code. arm64 Linux is built and tested natively in CI (`ubuntu-24.04-arm`); see [platforms.md](platforms.md). |
| i386 | Linux: type-checks (linking needs 32-bit xkbcommon/wayland). Windows (`i686-pc-windows-msvc`): Rune does not compile, because its win32 code passes `isize` to `SetWindowLongPtrW`, which is `SetWindowLongW(i32)` on 32-bit. |

### Web build (tested)

`gui-demo` builds for `wasm32-unknown-unknown` unchanged (Rune's web build accepts a plain
binary target and runs `main`):

```sh
cargo install wasm-bindgen-cli --version 0.2.130 --locked   # must equal wasm-bindgen in Cargo.lock
CARGO=$(command -v cargo) path/to/rune/scripts/web-build.sh gui-demo --out target/web
python3 -m http.server 8000 -d target/web                  # http://localhost:8000
```

- `web-build.sh` normally calls `rustup which cargo`. We use mise, so set `CARGO`. It checks
  that the wasm-bindgen CLI version matches our `Cargo.lock` (0.2.130 at this rev; Rune's
  `WEB.md` mentions 0.2.129).
- Output: `app_bg.wasm` is 9.0 MB raw / 3.3 MB gzip (release, no `wasm-opt`), plus about 0.9
  MB of Inter fonts.
- It renders and animates in headless Chromium with WebGPU
  (`docs/img/gui-demo-web.png`). Without WebGPU, `mm-gui` enables Rune's opt-in `webgl`
  feature on wasm32, so browsers without WebGPU (Linux) draw through WebGL2 instead of the
  much slower CPU canvas ([performance.md](performance.md)). Real-browser input and frame rate are not yet
  verified.
- On the web, path dialogs (`open_button`, `save_button`) return `Err`; `open_file_button`
  (Rune's `pick_file`, an `<input type=file>`) and `open_folder_button` work in every browser,
  reading asynchronously without JSPI. The player, actor viewer and background viewer are
  deployed to GitHub Pages; see [web.md](web.md).
- `std::time::Instant` and threads aren't available on wasm32. Use `rune::time::Instant` for
  deadlines. Keep the renderer single-threaded, or feature-gate threads.

## Gotchas

- **Handlers are rebuilt every view.** Per-gesture scratch state must live in app state (or in
  a persistent `Rc<Cell<_>>` stored in state), never in a fresh `Rc` created inside `view`.
- Rune hooks (`poll`, `on_key`, `view`) are plain `fn` pointers. `mm_gui::App` gets around this
  with generic trampolines (`poll_tramp::<A>`), so there are no globals or closures.
- `El::on_press` sets `focusable(false)`; call `.focusable(true)` *after* it for keyboard
  access (mm-gui's buttons do).
- `on_drag` hears only the buttons listed in `pointer_buttons`. Adding `Secondary` suppresses
  the context menu on that element.
- The headless flags are debug-only unless Rune's `tooling` feature is on. Enable it in release
  if CI needs snapshots from release builds.
- Pre-release API: expect renames between revs. Bump deliberately, one rev at a time.
- Rune doesn't accept pull requests; bugs go to its issue tracker.

## Keeping the backend swappable

`mm-gui` keeps these Rune-free or Rune-hidden:

- `Framebuffer` (no Rune types)
- `ViewEvent` / `ViewOptions` / `Scaling` / `Filter` / `MouseButton` / `Modifiers`
- the `App` trait's `tick` / `key` / `close_requested` (Rune's `Tx` is wrapped in `Ticker`;
  `close_requested` returning false defers the close, `Ticker::close_window` closes later)
- `widgets::*` and `files::*`, which take plain closures over app state

Views still return Rune `El` trees, built with re-exported `col`/`row`/`text`/`el`. Swapping
backends would mean reimplementing mm-gui and rewriting each app's `view` function. App
logic, rendering and input handling would carry over.

## Fallbacks if Rune can't do something

- **egui/eframe**: mature, immediate mode, runs on Linux/Windows/macOS/web; shows a CPU
  buffer via `TextureHandle::set` with `TextureOptions::NEAREST`; has a docking ecosystem
  (`egui_dock`) and lots of tooling widgets. A good fallback for a dense editor-style tool
  (actor/room editor with property grids), if building our own widgets on Rune's primitives
  becomes a cost. I found no table or property grid in Rune core. `rune-kit` (tree, markdown,
  scroll bars, zoom/pan, controls) lives in the same repo and could be added as a second git
  dependency at the same rev.
- **winit + softbuffer/pixels**: the minimal path for a bare player window (blit our
  framebuffer, no widgets). It is a good fit for a "just play the movie" binary or for
  platforms Rune doesn't cover.
- **Video export** shouldn't depend on any GUI. Render frames with our renderer and pipe them
  to ffmpeg. Rune's `--video` records the *UI*, not the movie.

## Files

- `crates/mm-gui/src/view.rs`: `FramebufferView`, scaling maths and tests.
- `crates/mm-gui/src/shell.rs`: `App` trait, `Ticker`, `run`.
- `crates/mm-gui/src/widgets.rs`: button, toggle, icon button, menus, sliders, virtual
  list, picture tile, sidebar/toolbar layout. `icons.rs`: their SVG icons.
- `crates/mm-gui/src/image.rs`: `Image`, a still picture (thumbnails) from RGBA pixels: one
  `rune::Pixels` set once, drawn with nearest filtering.
- `crates/mm-gui/src/files.rs`: Open/Save buttons.
- `apps/gui-demo/`: the demo. `scripts/interact.json` taps Pause, selects row 10, drags
  with the left and right buttons and zooms. Run it with
  `gui-demo --script apps/gui-demo/scripts/interact.json --snap out.png --at mark:end --size 1100x700`.
  After the script, the status bar should read `yaw 1.30 pitch 0.95 dist 12.6`.
