#!/usr/bin/env bash
# Installs rustup if the runner image lacks it, then the toolchain pinned in
# rust-toolchain.toml (with its components and targets).
set -euo pipefail
if ! command -v rustup >/dev/null 2>&1; then
  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs |
    sh -s -- -y --default-toolchain none --profile minimal
  echo "$HOME/.cargo/bin" >> "$GITHUB_PATH"
  export PATH="$HOME/.cargo/bin:$PATH"
fi
rustup toolchain install || rustup show  # rustup < 1.28 installs on `show`
rustup show active-toolchain
