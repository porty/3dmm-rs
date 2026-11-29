#!/usr/bin/env bash
# System packages the GUI apps (Rune: Wayland/X11 via winit, xkbcommon, fontconfig) and
# real-time audio (cpal: ALSA) need to build on Debian/Ubuntu runners.
set -euo pipefail
sudo apt-get update
sudo apt-get install -y --no-install-recommends \
  pkg-config libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libx11-dev \
  libfontconfig1-dev libasound2-dev libudev-dev
