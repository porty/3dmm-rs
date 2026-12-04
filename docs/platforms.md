# Platforms

What has been checked, built and tested on which target, and how. "Locally" means on the
development machine (Arch Linux x86_64, Rust 1.100.1). CI is `.github/workflows/ci.yml`
(see [CI](#ci)); releases are `.github/workflows/release.yml` (see [Releases](#releases)).

## Matrix

| Target | `cargo check` | Build / link | Tests run | GUI apps |
| --- | --- | --- | --- | --- |
| `x86_64-unknown-linux-gnu` | workspace | workspace | everything, with content and the 16 CD sample movies | build and run (Wayland, Vulkan) |
| `aarch64-unknown-linux-gnu` | workspace (GUI needs arm64 ALSA, see below) | non-GUI, with `aarch64-linux-gnu-gcc` | non-GUI crates and CLIs with content, under `qemu-aarch64` | not linked locally (no arm64 xkbcommon/ALSA); CI builds and tests natively on `ubuntu-24.04-arm` |
| `i686-unknown-linux-gnu` (32-bit `usize`) | workspace except `movie-player` (32-bit ALSA) | non-GUI, `gcc -m32` | non-GUI crates and CLIs with content, natively | type-checked; linking needs 32-bit xkbcommon/wayland |
| `x86_64-pc-windows-gnu` | workspace | non-GUI, MinGW | non-GUI crates and CLIs with content, under Wine 11 | type-checked |
| `x86_64-pc-windows-msvc` | workspace (`cargo xwin check`) | – | CI (`windows-latest`) | CI builds them |
| `aarch64-pc-windows-msvc` | non-GUI; GUI fails locally only in `psm`'s assembly (clang-cl, no `armasm64`) | – | – | release workflow cross-builds on `windows-latest` (not yet verified) |
| `i686-pc-windows-msvc` | non-GUI | – | – | **does not compile**: Rune's win32 code passes `isize` to `SetWindowLongPtrW`, which is `SetWindowLongW(i32)` on 32-bit Windows (10 errors). Upstream issue |
| `aarch64-apple-darwin` | non-GUI | – | CI (`macos-latest`) | CI builds them; needs the macOS SDK |
| `x86_64-apple-darwin` | non-GUI | – | – | release workflow cross-builds on `macos-latest` |
| `wasm32-unknown-unknown` | libraries, `mm-gui`, `mm-web`, all GUI apps (clippy clean) | same | – (no runner); headless Chromium by hand | `movie-player`, `actor-viewer`, `bkgd-viewer` on GitHub Pages (see [web.md](web.md)); `gui-demo` |
| `wasm32-wasip1` | libraries, all targets | same | all library test suites **including the golden render and mix hashes** and the content tests, under wasmtime 51 | n/a |
| `s390x-unknown-linux-gnu` (big-endian) | libraries | same, via `cross` | all library test suites, golden hashes and content tests, under qemu | n/a |

"Non-GUI" is every package except `mm-gui`, `gui-demo`, `actor-viewer`, `bkgd-viewer` and
`movie-player`. The CLIs (`mmchunk`, `mmbkgd`, `mmactor`, `mmscene`, `mmmovie`) are included.

The golden render hashes (`crates/mm-render/tests/synthetic.rs`) and every content-driven
test give the same results on x86_64, aarch64, i686, wasm32 and big-endian s390x.

### Known issues

- With real-time audio, `movie-player` (through cpal) needs ALSA headers for the target to
  build on Linux. For cross builds that means a multiarch `libasound2-dev:<arch>`.
- 32-bit Windows GUI is blocked on Rune (see the table). 32-bit Linux GUI should work with
  32-bit system libraries, but that is untested.

### Fixed while doing this

- proptest is a workspace dev-dependency without its `fork`/`timeout` features. rusty-fork
  does not build for wasm32, so the test suites could not compile for WASI.
- `mm-content`'s `DirSource` and `Library::open_dir` were gated on `target_arch = "wasm32"`;
  they are now available on WASI, where `std::fs` works. Only `wasm32-unknown-unknown`
  lacks them.
- Two tests used `std::env::temp_dir`/`process::id`, which panic on WASI.
- `mm-audio`'s `golden_mix` hash differed on `wasm32-wasip1`: its test tones were made
  with `f32::sin`, whose last bits depend on the platform's libm. The tones now use basic
  arithmetic only, and the resampler's filter table the pure-Rust `libm` crate (checked by
  a hash of the table). The mix hash is the same on x86_64, i686 and wasm32; it covers
  waves only, since `rustysynth` (MIDI) uses the platform's libm.
- An `mmmovie` test expected `./-b.wav`; on Windows the argument is `.\-b.wav`.
- Windows MSVC builds link the C runtime statically (`+crt-static` in
  `.cargo/config.toml`), so the portable zips do not need the Visual C++
  redistributable: a `cargo xwin` build of `mmchunk.exe` imports only `KERNEL32`,
  `ntdll`, `bcryptprimitives` and `api-ms-win-core-synch-l1-2-0` (no `VCRUNTIME140`,
  no `api-ms-win-crt-*`).
- clippy on wasm32: `drop(File)` before a rename (needed on Windows) is a no-op type there.

`mmchunk extract`/`pack` were already portable: tag directory names are made safe for
Windows (reserved names like `COM1`, `%XX` escapes) and case-insensitive file systems
(tags with lower-case letters get a hex suffix). Manifest paths use `/`, which Windows
accepts, and `..`, absolute paths and drive prefixes are refused. Their tests pass under
Wine.

## Reproducing locally

```sh
eval "$(mise env -s bash)"
rustup target add aarch64-unknown-linux-gnu i686-unknown-linux-gnu x86_64-pc-windows-gnu \
  wasm32-wasip1 wasm32-unknown-unknown
export MM_CONTENT_DIR=$(realpath ../3DMM-McZees-Cut/content-files)
export MM_MOVIES_DIR=$(realpath ../3DMM-McZees-Cut/test-movies)
NOGUI="--workspace --exclude mm-gui --exclude gui-demo --exclude actor-viewer \
  --exclude bkgd-viewer --exclude movie-player"
LIBS="-p mm-core -p mm-chunky -p mm-math -p mm-image -p mm-bkgd -p mm-model \
  -p mm-content -p mm-render -p mm-movie"

# 32-bit (needs gcc multilib)
cargo test $NOGUI --target i686-unknown-linux-gnu

# arm64 under qemu-user (needs aarch64-linux-gnu-gcc and its sysroot). QEMU_LD_PREFIX
# also covers the CLI tests, which start the binaries themselves through binfmt_misc.
CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER=aarch64-linux-gnu-gcc \
CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_RUNNER=qemu-aarch64-static \
QEMU_LD_PREFIX=/usr/aarch64-linux-gnu \
  cargo test $NOGUI --target aarch64-unknown-linux-gnu

# Windows under Wine (needs mingw-w64)
CARGO_TARGET_X86_64_PC_WINDOWS_GNU_RUNNER=wine WINEDEBUG=-all \
  cargo test $NOGUI --target x86_64-pc-windows-gnu

# WASI under wasmtime; --dir=/ maps the host file system, --env passes the content paths
CARGO_TARGET_WASM32_WASIP1_RUNNER="wasmtime run --dir=/ --env MM_CONTENT_DIR --env MM_MOVIES_DIR" \
  cargo test $LIBS -p mm-audio --target wasm32-wasip1

# Big-endian, with cross (Docker). Mount the content at the same path.
CROSS_CONTAINER_OPTS="-v $MM_CONTENT_DIR:$MM_CONTENT_DIR:ro -v $MM_MOVIES_DIR:$MM_MOVIES_DIR:ro" \
  cross test $LIBS --target s390x-unknown-linux-gnu   # with a Cross.toml passing MM_* through

# MSVC type-check without Windows (downloads the CRT and SDK headers)
XWIN_ACCEPT_LICENSE=1 cargo xwin check --workspace --all-targets --target x86_64-pc-windows-msvc
```

## CI

`.github/workflows/ci.yml` runs on pushes to `main`, pull requests, by hand, and weekly:

| Job | Runner | What |
| --- | --- | --- |
| fmt + clippy | ubuntu-latest | `cargo fmt --check`; clippy `-D warnings` on the workspace, and on wasm32 for the libraries and web apps |
| test (linux-x64, linux-arm64, windows-x64, macos-arm64) | ubuntu-latest, ubuntu-24.04-arm, windows-latest, macos-latest | build everything (GUI apps too), `cargo test --workspace` with content; linux-x64 also has ffmpeg for the video tests and makes a `cargo xtask dist` zip |
| test (linux-i686) | ubuntu-latest + gcc-multilib | non-GUI tests with content; GUI crates type-checked |
| wasm32 | ubuntu-latest | libraries and web apps for `wasm32-unknown-unknown`; library tests on `wasm32-wasip1` under wasmtime, with content |
| Pages (`pages.yml`) | ubuntu-latest | builds the web apps and the site with the content, samples and SoundFont, deploys to GitHub Pages ([web.md](web.md)) |
| cargo deny | ubuntu-latest | advisories, bans, licenses (allow-list in `deny.toml`), sources (only Rune's git repo) |
| fuzz | ubuntu-latest, nightly | every fuzz target for 60 s; weekly, or by hand with the `fuzz` input |

The **content** comes from public, MIT-licensed repositories at pinned commits, through a
sparse checkout in the composite action `.github/actions/content`, cached by commit:

- content files: `foone/3DMMForever` at `0dc9f73f0ef6ce94babb5fe359ab01f8fdd9fd6a`,
  `content-files/` (the same files as `3DMM-McZees-Cut/content-files`);
- sample movies: `microsoft/Microsoft-3D-Movie-Maker` at
  `104b2653e68046c2f6373186169f281006db35b1`, `cd3/SAMPLES/` (the 16 movies of the 3DMM
  CD; McZee's Cut's `test-movies` are six of them).

Actions are pinned by full commit SHA with the version in a comment. The toolchain comes
from `rust-toolchain.toml` (`.github/rustup.sh`). The workflows pass `actionlint` and
`shellcheck`.

## Releases

`cargo xtask dist [--target TRIPLE] [--label NAME] [--out DIR] [--soundfont SF2
--soundfont-license TXT]` builds the apps with the `dist` profile (release, symbols
stripped) and writes `3dmm-rs-<version>-<NAME>.zip` (default `target/zips/`). The zip is
reproducible (sorted entries, fixed timestamps, Unix modes kept). There is no installer:
unzip and run.

### What's in a zip

Every zip has one folder `3dmm-rs-<version>-<label>/` with:

- the command-line tools `mmchunk`, `mmbkgd`, `mmactor`, `mmscene`, `mmmovie`, `mmedit`;
- the GUI apps `movie-player`, `movie-editor`, `actor-viewer`, `bkgd-viewer` (not in
  windows-x86);
- `PORTABLE.txt` (how to start, written per platform by `xtask/src/portable.rs`),
  `README.md`, `LICENSE`, and `THIRD-PARTY-NOTICES.txt`: every crate compiled into the
  shipped programs (from `cargo metadata --filter-platform`, normal dependencies only;
  for the universal macOS zip, the union of both architectures), its licence, where its
  source is (for a git dependency such as Rune, the pinned commit) and the licence texts
  it ships, verbatim and each printed once. A crate without a licence file (`LICENSE*`,
  `LICENCE*`, `COPYING*`, `UNLICENSE*`; a NOTICE, AUTHORS or COPYRIGHT file alone is
  printed but is not one) takes those at the root of the workspace it comes from (Rune's `LICENSE`), else the standard text of
  the licence its metadata names (`xtask/licenses/`); if neither exists, packaging fails.
  The licences of the fonts built in (Inter in mm-movie and Rune, IBM Plex Mono) and
  Rune's own `THIRD_PARTY_NOTICES.md` follow;
- `soundfonts/GeneralUser-GS.sf2` and its licence (in the release builds; see
  [audio.md](audio.md#the-bundled-soundfont)), plus `get-soundfont.sh` / `.ps1` to fetch
  it for builds without it.

Per platform:

| Zip | Built on | Contents | Notes |
| --- | --- | --- | --- |
| windows-x64 | `windows-latest` | `.exe`s | GUI apps: GUI subsystem (no console), icon and version info (`crates/mm-winres`, `embed-resource`). C runtime linked statically: `xtask` refuses RUSTFLAGS without `+crt-static` and checks no executable imports `VCRUNTIME*`/`api-ms-win-crt-*` |
| windows-arm64 | `windows-latest` (cross) | same | smoke-tested on `windows-11-arm` |
| windows-x86 | `windows-latest` | command-line tools only | Rune's win32 code doesn't build for i686 (see the matrix) |
| macos-universal | `macos-latest` | `3DMM Movie Player.app` etc., CLIs | one zip, arm64 + x86_64 joined with `lipo` |
| linux-x64 | `ubuntu-22.04` | executables, `linux/` | glibc 2.35+ |
| linux-arm64 | `ubuntu-22.04-arm` | same | glibc 2.35+ |

**macOS: one universal zip** rather than one per architecture. Users don't need to know
which Mac they have (the most common download mistake), there is one artifact to test,
and both halves are built on the one runner. The cost is size: the binaries are about
twice as large, which the 30 MB SoundFont makes matter less. Each `.app` has an
`Info.plist` (bundle id `io.github.porty.3dmm-rs.<exe>`, macOS 11+), `PkgInfo` and
`icon.icns`, and is ad-hoc signed (`codesign --sign -`, verified) when built on a Mac, which
Apple silicon needs to run it at all. They are not notarized (no Developer ID), so
`PORTABLE.txt` has users remove the download quarantine from the unzipped folder first
(`xattr -dr com.apple.quarantine FOLDER`). Without that, Gatekeeper refuses the apps and
tools, and an app opened anyway (right-click > Open) runs translocated: macOS copies the
`.app` alone to a random read-only path, so nothing next to it (an `.iso`, a `content`
folder, `PORTABLE.txt`, `soundfonts/`) is found and the settings go to Application
Support. So the SoundFont is inside the bundles that play music, the movie player's and
the movie editor's `Contents/Resources/soundfonts` (with its licence), where
`mm_audio::soundfont` looks first; the command-line tools look in the bundles next to
them. The content can still be picked in the first-run window.

**Linux.** Built on Ubuntu 22.04, so the programs need glibc 2.35 or later (Ubuntu 22.04,
Debian 12, Fedora 36, and newer). The command-line tools link only `libc`, `libm` and
`libgcc_s`. The GUI apps also link `libasound.so.2` (ALSA, which PipeWire and PulseAudio
systems provide too) and load at run time: `libwayland-client` or `libX11`, `libX11-xcb`,
`libxcb`, `libXcursor`, `libXi`; `libxkbcommon` and `libxkbcommon-x11`; `libfontconfig`;
and `libvulkan` (drawing on the CPU when there is no Vulkan driver). Every desktop
distribution has these. `linux/` holds a `.desktop` file per app, the icon, and
`install-desktop-entries.sh`, which adds them to `~/.local/share/applications` pointing at
the folder (or removes them with `--uninstall`); nothing is installed otherwise.

**No AppImage.** The zip already runs in place without installing anything, which is what
an AppImage would add; an AppImage holds one app (we have four GUI apps and six tools),
needs FUSE 2 on the user's system (missing by default on Ubuntu 22.04+), and would have to
bundle the same system libraries the zip relies on. Not worth it for now.

**No offline web bundle.** The web apps fetch their content and sample movies over HTTP
and cache them in the browser, and wasm needs a web server anyway (`file://` cannot load
it), so an offline bundle would need a local server program too; the desktop zips are the
offline option.

Icons are made from `assets/icons/icon.svg` by `scripts/make-icons.sh` (`icon.ico`,
`icon.icns`, `icon-256.png`, all committed).

### The release workflow

`.github/workflows/release.yml` runs on `v*` tags, and by hand (`workflow_dispatch`, which
builds and smoke-tests the zips as artifacts without releasing). It:

1. checks that the tag is `v` plus the workspace version, on a commit of `main`;
2. builds the six zips above without `rust-cache` (a clean target), with the SoundFont
   downloaded at a pinned commit and checked against its SHA-256;
3. **smoke-tests** each zip on a runner of its platform (`scripts/smoke-test-zip.sh`):
   unzipped into an empty folder, the expected files are there, every command-line tool's
   `--version` and `--help` work, the no-content message names `--content`, the GUI apps
   are there (on macOS: signed, universal, with `Info.plist` and icon); and one real
   operation: a synthetic chunky file packed with `mmchunk` and
   read back;
4. attests the zips' build provenance (`actions/attest-build-provenance`; only that job
   gets `id-token` and `attestations` write permissions): `gh attestation verify ZIP
   --repo porty/3dmm-rs`;
5. attaches the zips and `SHA256SUMS.txt` to a **draft** release, with notes from
   `CHANGELOG.md` (`.github/release-notes.sh`), to be reviewed and published by hand.

The programs are not Authenticode-signed (Windows) or notarized (macOS); `PORTABLE.txt`
says what to do about the warnings.
