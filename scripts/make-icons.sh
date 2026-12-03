#!/bin/sh
# Regenerate the app icons in assets/icons from icon.svg (needs rsvg-convert, ImageMagick
# and python3): icon-256.png (Linux .desktop), icon.ico (Windows executables) and
# icon.icns (macOS app bundles). The outputs are committed; run this after editing the SVG.
set -eu
cd "$(dirname "$0")/../assets/icons"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
for s in 16 24 32 48 64 128 256 512 1024; do
    rsvg-convert -w "$s" -h "$s" icon.svg -o "$tmp/icon-$s.png"
done
cp "$tmp/icon-256.png" icon-256.png
magick "$tmp/icon-16.png" "$tmp/icon-24.png" "$tmp/icon-32.png" "$tmp/icon-48.png" \
    "$tmp/icon-64.png" "$tmp/icon-256.png" icon.ico
# ICNS: a header and PNG entries (ic11 32 px, ic12 64, ic07 128, ic08 256, ic09 512, ic10 1024).
python3 -I - "$tmp" icon.icns <<'PY'
import struct, sys
tmp, out = sys.argv[1], sys.argv[2]
body = b""
for kind, size in [(b"ic11", 32), (b"ic12", 64), (b"ic07", 128), (b"ic08", 256), (b"ic09", 512), (b"ic10", 1024)]:
    png = open(f"{tmp}/icon-{size}.png", "rb").read()
    body += kind + struct.pack(">I", len(png) + 8) + png
open(out, "wb").write(b"icns" + struct.pack(">I", len(body) + 8) + body)
PY
echo "icons written to $(pwd)"
