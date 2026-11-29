#!/usr/bin/env bash
# Check the content files and sample movies in the current directory against a list of
# SHA-256 hashes (`sha256sum` format; `shasum` where there is no sha256sum, as on macOS).
set -euo pipefail
list=${1:?usage: verify.sh LIST}
if command -v sha256sum >/dev/null; then
    sha256sum --check --strict --quiet "$list"
else
    shasum -a 256 --check --strict --quiet "$list"
fi
