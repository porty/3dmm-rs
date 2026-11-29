#!/usr/bin/env bash
# Check the content files and sample movies in the current directory against a list of
# SHA-256 hashes (`sha256sum` format; `shasum` where there is no sha256sum, as on macOS).
# Carriage returns are dropped, in case a Windows checkout gave the list CRLF line ends.
set -euo pipefail
list=${1:?usage: verify.sh LIST}
if command -v sha256sum >/dev/null; then
    tr -d '\r' < "$list" | sha256sum --check --strict --quiet -
else
    tr -d '\r' < "$list" | shasum -a 256 --check --strict --quiet -
fi
