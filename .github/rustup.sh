#!/usr/bin/env bash
# Installs rustup if the runner image lacks it, then the toolchain pinned in
# rust-toolchain.toml (with its components and targets). The installer is a pinned
# rustup-init, checked against the SHA-256 recorded here, not whatever sh.rustup.rs
# serves on the day.
set -euo pipefail
RUSTUP_VERSION=1.29.3
if ! command -v rustup >/dev/null 2>&1; then
  case "$(uname -s)-$(uname -m)" in
    Linux-x86_64) host=x86_64-unknown-linux-gnu
      sum=b1c8cb14e30889e7e2999e6b69e62d9e9b9ffc0f4df8180564d306d9680e6c55 ;;
    Linux-aarch64) host=aarch64-unknown-linux-gnu
      sum=9f608c142e0e38a78957d0661ba1dfaf0b6fb37184cfaa4b9a0aa57af6184282 ;;
    Darwin-x86_64) host=x86_64-apple-darwin
      sum=bc107f1fb0228de7fa32413c89c1b305cea9cd256e94b01150cd054128145429 ;;
    Darwin-arm64) host=aarch64-apple-darwin
      sum=63752a1919a3a4793173ec70f8f212621a7ce38ba6a246095984482f4de20f9f ;;
    MINGW*|MSYS*|CYGWIN*)
      if [ "${PROCESSOR_ARCHITECTURE:-}" = ARM64 ]; then
        host=aarch64-pc-windows-msvc
        sum=407e0d72f81d26a01f9d032b8317908cbb2917ba22765474b682b41390792ad9
      else
        host=x86_64-pc-windows-msvc
        sum=38027d51d69a5d05493627a0634dbea52d6cd793c8f072d2373d3f4163eec7db
      fi ;;
    *) echo "rustup.sh: no pinned rustup-init for $(uname -s) $(uname -m)" >&2; exit 1 ;;
  esac
  exe=""
  case "$host" in *windows*) exe=.exe ;; esac
  init="${RUNNER_TEMP:-${TMPDIR:-/tmp}}/rustup-init$exe"
  curl --proto '=https' --tlsv1.2 -sSfL -o "$init" \
    "https://static.rust-lang.org/rustup/archive/$RUSTUP_VERSION/$host/rustup-init$exe"
  if command -v sha256sum >/dev/null 2>&1; then
    got="$(sha256sum < "$init" | cut -d' ' -f1)"
  else
    got="$(shasum -a 256 < "$init" | cut -d' ' -f1)"
  fi
  if [ "$got" != "$sum" ]; then
    echo "rustup.sh: rustup-init $RUSTUP_VERSION for $host has SHA-256 $got, not $sum" >&2
    exit 1
  fi
  chmod +x "$init"
  "$init" -y --default-toolchain none --profile minimal
  rm -f "$init"
  echo "$HOME/.cargo/bin" >> "$GITHUB_PATH"
  export PATH="$HOME/.cargo/bin:$PATH"
fi
rustup toolchain install || rustup show  # rustup < 1.28 installs on `show`
rustup show active-toolchain
