#!/usr/bin/env bash
# Smoke test of a release zip (`cargo xtask dist`), as a new user gets it: unzip into an
# empty folder, check the files a user needs are there, and run every command-line tool's
# --version and --help with no content and no settings. With --real, also build a tiny
# chunky file with mmchunk and read it back (one real operation, no content needed).
#
# Usage: scripts/smoke-test-zip.sh ZIP [--real]
# Runs in bash on Linux, macOS and Windows (Git Bash on the GitHub runners).
set -euo pipefail

zip="${1:?usage: smoke-test-zip.sh ZIP [--real]}"
real="${2:-}"
work="$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/3dmm-rs-smoke.XXXXXX")"
trap 'rm -rf "$work"' EXIT
unzip -q "$zip" -d "$work/unzipped"
dir="$(echo "$work"/unzipped/3dmm-rs-*)"
[ -d "$dir" ] || { echo "no 3dmm-rs-* folder in $zip" >&2; exit 1; }
echo "unzipped to $dir"

ext=""
case "$(uname -s)" in MINGW* | MSYS* | CYGWIN*) ext=".exe" ;; esac
label="$(basename "$dir")"

fail() { echo "FAIL: $*" >&2; exit 1; }

for f in PORTABLE.txt README.md LICENSE THIRD-PARTY-NOTICES.txt get-soundfont.sh get-soundfont.ps1; do
    [ -s "$dir/$f" ] || fail "$f missing"
done
grep -q "Locate your 3D Movie Maker CD, ISO" "$dir/PORTABLE.txt" || grep -q "command-line tools only" "$dir/PORTABLE.txt" \
    || fail "PORTABLE.txt does not explain the content"
grep -q "crates:" "$dir/THIRD-PARTY-NOTICES.txt" || fail "THIRD-PARTY-NOTICES.txt has no crate list"
if [ -d "$dir/soundfonts" ]; then
    ls "$dir"/soundfonts/*.sf2 >/dev/null || fail "soundfonts/ has no .sf2"
    ls "$dir"/soundfonts/*LICENSE* >/dev/null || fail "soundfonts/ has no licence"
fi

# No content, no settings: the tools must explain, not crash.
export MM_SETTINGS="$work/no-settings.txt"
unset MM_CONTENT_DIR MM_MOVIES_DIR MM_EXTRA_CONTENT MM_SOUNDFONT || true

version="$(sed -n 's/^3dmm-rs \([^ ]*\) for .*/\1/p' "$dir/PORTABLE.txt")"
for t in mmchunk mmbkgd mmactor mmscene mmmovie mmedit; do
    exe="$dir/$t$ext"
    [ -x "$exe" ] || [ -f "$exe" ] || fail "$t$ext missing"
    out="$("$exe" --version)"
    echo "$out"
    case "$out" in *"$version"*) ;; *) fail "$t --version says '$out', not $version" ;; esac
    "$exe" --help > "$work/help.txt" || fail "$t --help failed"
    grep -qi "usage" "$work/help.txt" || fail "$t --help prints no usage"
done
if "$dir/mmactor$ext" list > "$work/nocontent.txt" 2>&1; then
    fail "mmactor list succeeded without content"
fi
grep -q -- "--content" "$work/nocontent.txt" || { cat "$work/nocontent.txt"; fail "no-content message does not name --content"; }
echo "no-content message OK"

# The GUI apps, by platform.
case "$label" in
*windows-x86*) ;; # command-line tools only
*windows*)
    for g in movie-player movie-editor actor-viewer bkgd-viewer; do
        [ -f "$dir/$g.exe" ] || fail "$g.exe missing"
    done ;;
*macos*)
    for g in "3DMM Movie Player" "3DMM Movie Editor" "3DMM Actor Viewer" "3DMM Background Viewer"; do
        app="$dir/$g.app"
        [ -f "$app/Contents/Info.plist" ] || fail "$g.app has no Info.plist"
        [ -f "$app/Contents/Resources/icon.icns" ] || fail "$g.app has no icon"
        exe="$(ls "$app"/Contents/MacOS/*)"
        [ -x "$exe" ] || fail "$g.app's executable is not executable"
        if command -v codesign > /dev/null; then codesign --verify --strict "$app" || fail "$g.app: bad signature"; fi
        # The SoundFont lives inside the apps that play music (found under App Translocation).
        case "$g" in *Player | *Editor)
            if grep -q "Contents/Resources/soundfonts" "$dir/PORTABLE.txt"; then
                ls "$app"/Contents/Resources/soundfonts/*.sf2 > /dev/null || fail "$g.app has no SoundFont"
                ls "$app"/Contents/Resources/soundfonts/*LICENSE* > /dev/null || fail "$g.app has no SoundFont licence"
            fi ;;
        esac
        if command -v lipo > /dev/null; then
            archs="$(lipo -archs "$exe")"
            echo "$g.app: $archs"
            case "$archs" in *x86_64*arm64* | *arm64*x86_64*) ;; *) fail "$g.app is not universal ($archs)" ;; esac
        fi
    done ;;
*linux*)
    for g in movie-player movie-editor actor-viewer bkgd-viewer; do
        [ -x "$dir/$g" ] || fail "$g missing"
        [ -f "$dir/linux/3dmm-rs-$g.desktop" ] || fail "linux/3dmm-rs-$g.desktop missing"
    done
    [ -x "$dir/linux/install-desktop-entries.sh" ] || fail "install-desktop-entries.sh missing" ;;
esac

if [ "$real" = "--real" ]; then
    # A synthetic chunky file: one compressed loner chunk, packed and read back.
    src="$work/src"
    mkdir -p "$src"
    printf 'Hello from the 3dmm-rs smoke test. %.0s' $(seq 1 40) > "$src/hello.bin"
    cat > "$src/manifest.json" << 'EOF'
{"format": "mmchunk-manifest", "version": 1, "creator": "SMOK",
 "chunks": [{"ctg": "TEST", "cno": 7, "name": "hello", "file": "hello.bin",
             "storage": "compress", "compression": "KCDC", "loner": true}]}
EOF
    "$dir/mmchunk$ext" pack "$src" -o "$work/test.chk"
    "$dir/mmchunk$ext" list "$work/test.chk" | tee "$work/list.txt"
    grep -q "TEST" "$work/list.txt" || fail "mmchunk list does not show the chunk"
    grep -q "hello" "$work/list.txt" || fail "mmchunk list does not show the chunk's name"
    "$dir/mmchunk$ext" extract "$work/test.chk" -o "$work/out"
    got="$(find "$work/out" -type f ! -name manifest.json | head -n 1)"
    cmp "$src/hello.bin" "$got" || fail "the extracted chunk differs"
    echo "chunky round trip OK"
fi
echo "smoke test passed: $label"
