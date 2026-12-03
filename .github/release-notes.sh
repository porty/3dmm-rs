#!/usr/bin/env bash
# The draft release's notes: how to start, then the CHANGELOG section of the tag's version.
# Usage: release-notes.sh vX.Y.Z CHANGELOG.md
set -euo pipefail
tag="${1:?tag}"
changelog="${2:?CHANGELOG.md}"
version="${tag#v}"
section="$(awk -v v="$version" '
    /^## / { if (found) exit; if (index($0, "[" v "]") || index($0, " " v)) { found = 1; next } }
    found { print }
' "$changelog")"
if [ -z "$section" ]; then
    echo "no section for $version in $changelog" >&2
    exit 1
fi
cat << 'EOS'
## Getting started

Download the zip for your system, unzip it anywhere (nothing to install) and start
**movie-player** (on macOS, **3DMM Movie Player**). The first time, it asks you to locate
your 3D Movie Maker CD, ISO image or installed folder; pick it and play one of the CD's
sample movies. `PORTABLE.txt` in the zip explains the rest.

| System | Zip |
| --- | --- |
| Windows 10/11, x64 | `windows-x64` |
| Windows 11 on Arm | `windows-arm64` |
| Windows, 32-bit | `windows-x86` (command-line tools only) |
| macOS 11+, Apple silicon and Intel | `macos-universal` |
| Linux x64, glibc 2.35+ | `linux-x64` |
| Linux arm64, glibc 2.35+ | `linux-arm64` |

The 3D Movie Maker content is not included: you need your own CD, ISO or installation.
The programs are not code-signed (Windows SmartScreen: More info, Run anyway). On macOS,
first remove the download quarantine from the unzipped folder, in Terminal:
`xattr -dr com.apple.quarantine FOLDER` (see `PORTABLE.txt`). `SHA256SUMS.txt` has the checksums; build provenance:
`gh attestation verify ZIP --repo porty/3dmm-rs`.

EOS
printf '## Changes in %s\n%s\n' "$version" "$section"
