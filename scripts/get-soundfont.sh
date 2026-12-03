#!/bin/sh
# Download the GeneralUser GS SoundFont (v2.0.3, 31 MB) for the MIDI music, opt-in.
#
# GeneralUser GS is (c) S. Christian Collins; its license (v2.0) allows use in software
# projects and redistribution: https://www.schristiancollins.com/generaluser
# It is fetched from the author's GitHub repository at a pinned commit and checked
# against a pinned SHA-256. Nothing in 3dmm-rs downloads anything by itself.
#
# Usage: scripts/get-soundfont.sh [DIR]
#   DIR defaults to ~/.local/share/soundfonts (one of the places searched for
#   SoundFonts; "soundfonts" next to the executables works too, or set MM_SOUNDFONT).
#   On Windows, use get-soundfont.ps1 (same URL and checksum).
set -eu

URL="https://raw.githubusercontent.com/mrbumpy409/GeneralUser-GS/97049183643d5fc5a9322a69c5b09efb667c6c3a/GeneralUser-GS.sf2"
SHA256="9575028c7a1f589f5770fccc8cff2734566af40cd26ed836944e9a5152688cfe"
NAME="GeneralUser-GS.sf2"

DIR="${1:-${HOME:?}/.local/share/soundfonts}"
mkdir -p "$DIR"
OUT="$DIR/$NAME"
TMP="$OUT.part"

sha() {
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum < "$1" | cut -d' ' -f1
    else
        shasum -a 256 < "$1" | cut -d' ' -f1
    fi
}

if [ -f "$OUT" ] && [ "$(sha "$OUT")" = "$SHA256" ]; then
    echo "$OUT is already there"
    exit 0
fi

echo "Downloading GeneralUser GS v2.0.3 to $OUT"
if command -v curl >/dev/null 2>&1; then
    curl -fL --proto '=https' -o "$TMP" "$URL"
else
    wget -O "$TMP" "$URL"
fi

GOT="$(sha "$TMP")"
if [ "$GOT" != "$SHA256" ]; then
    rm -f "$TMP"
    echo "checksum mismatch: got $GOT, expected $SHA256" >&2
    exit 1
fi
mv "$TMP" "$OUT"
echo "Done. It is found automatically there, or set MM_SOUNDFONT=$OUT"
