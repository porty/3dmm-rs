#!/usr/bin/env bash
# Build the web apps and assemble the static site (GitHub Pages; any static host works).
#
# Usage: scripts/web-site.sh OUT [--content DIR] [--samples DIR] [--soundfont FILE]
#                                [--soundfont-license FILE] [--notes FILE]
#                                [--apps "movie-player actor-viewer bkgd-viewer"] [--dev]
#
#   OUT/index.html            landing page (web/index.html)
#   OUT/player/ ...           one folder per app (Rune's web build, our web/app.html)
#   OUT/data/content/         --content: the content files (*.3cn, *.3th, *.chk) + files.tsv
#   OUT/data/samples/         --samples: sample movies (*.3mm) + files.tsv
#   OUT/data/soundfont/       --soundfont: a General MIDI SoundFont + files.tsv
#                             (+ LICENSE.txt from --soundfont-license)
#   OUT/data/README.txt       --notes: where the data comes from
#
# Needs the wasm32-unknown-unknown target, the wasm-bindgen CLI at the version in
# Cargo.lock, python3, and (optional) wasm-opt. See docs/web.md.
set -euo pipefail

usage="usage: scripts/web-site.sh OUT [--content DIR] [--samples DIR] [--soundfont FILE] [--soundfont-license FILE] [--notes FILE] [--apps LIST] [--dev]"
out=${1:?$usage}
shift
content= samples= soundfont= sf_license= notes= dev=
apps="movie-player actor-viewer bkgd-viewer"
while (($#)); do
    case "$1" in
        --content) content=${2:?}; shift 2 ;;
        --samples) samples=${2:?}; shift 2 ;;
        --soundfont) soundfont=${2:?}; shift 2 ;;
        --soundfont-license) sf_license=${2:?}; shift 2 ;;
        --notes) notes=${2:?}; shift 2 ;;
        --apps) apps=${2:?}; shift 2 ;;
        --dev) dev=--dev; shift ;;
        -h|--help) echo "$usage"; exit 0 ;;
        *) echo "unknown option: $1" >&2; echo "$usage" >&2; exit 2 ;;
    esac
done

root=$(cd "$(dirname "$0")/.." && pwd)
cd "$root"
cargo=${CARGO:-$(command -v cargo)}
export CARGO=$cargo

# Rune's web build script, from the pinned Rune checkout cargo already has.
"$cargo" fetch --locked >/dev/null
rune_manifest=$("$cargo" metadata --format-version 1 --locked | python3 -c '
import json, sys
m = json.load(sys.stdin)
print(next(p["manifest_path"] for p in m["packages"] if p["name"] == "rune"))')
rune_root=$(dirname "$(dirname "$(dirname "$rune_manifest")")")
web_build=$rune_root/scripts/web-build.sh
[[ -f $web_build ]] || { echo "no $web_build" >&2; exit 1; }

mkdir -p "$out"
opt=
command -v wasm-opt >/dev/null && [[ -z $dev ]] && opt=--opt

# folder and page title of each app
declare -A folder=([movie-player]=player [actor-viewer]=actors [bkgd-viewer]=backgrounds)
declare -A title=([movie-player]="Movie player" [actor-viewer]="Actor viewer" [bkgd-viewer]="Background viewer")

for app in $apps; do
    dir=$out/${folder[$app]:?unknown app $app}
    rm -rf "$dir"
    mkdir -p "$dir"
    # The renderer runs every frame: optimise for speed (Rune's default is size, `s`).
    CARGO_PROFILE_RELEASE_OPT_LEVEL=${CARGO_PROFILE_RELEASE_OPT_LEVEL:-3} \
        "$web_build" "$app" --out "$dir" --no-html $opt $dev
    rm -f "$dir"/*.d.ts
    sed "s/@TITLE@/${title[$app]}/g" web/app.html > "$dir/index.html"
done

cp web/index.html web/favicon.svg "$out/"


# A data set: copy the files `pattern` matches (case-insensitive) and write files.tsv.
data_set() {
    local name=$1 src=$2 pattern=$3
    local dest=$out/data/$name
    rm -rf "$dest"
    mkdir -p "$dest"
    python3 - "$src" "$dest" "$pattern" <<'PY'
import os, re, shutil, sys
src, dest, pattern = sys.argv[1:]
files = [src] if os.path.isfile(src) else sorted(
    os.path.join(src, f) for f in os.listdir(src) if os.path.isfile(os.path.join(src, f)))
rx = re.compile(pattern, re.I)
lines = []
for path in files:
    name = os.path.basename(path)
    if not rx.fullmatch(name):
        continue
    shutil.copyfile(path, os.path.join(dest, name))
    lines.append(f"{name}\t{os.path.getsize(path)}")
if not lines:
    sys.exit(f"nothing matching {pattern} in {src}")
with open(os.path.join(dest, "files.tsv"), "w") as f:
    f.write("# name<TAB>size; written by scripts/web-site.sh\n" + "\n".join(lines) + "\n")
print(f"data/{os.path.basename(dest)}: {len(lines)} files, "
      f"{sum(int(l.split(chr(9))[1]) for l in lines) / 1e6:.1f} MB")
PY
}

[[ -n $content ]] && data_set content "$content" '.*\.(3cn|3th|chk)|products\.tsv'
[[ -n $samples ]] && data_set samples "$samples" '.*\.3mm'
[[ -n $soundfont ]] && data_set soundfont "$soundfont" '.*\.sf[23]'
[[ -n $sf_license ]] && cp "$sf_license" "$out/data/soundfont/LICENSE.txt"
[[ -n $notes ]] && mkdir -p "$out/data" && cp "$notes" "$out/data/README.txt"

du -sh "$out"
