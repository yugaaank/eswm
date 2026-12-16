#!/usr/bin/env bash
# Build eswm and install its login-manager session entry.
# install(1) creates the session file or replaces an existing one — same command, no stale greeter ghosts.
set -euo pipefail

cd "$(dirname "$0")"

cargo build --release

SUDO=""
if [ "$(id -u)" -ne 0 ]; then
  SUDO="sudo"
fi

$SUDO install -Dm 0755 target/release/eswm /usr/bin/eswm
$SUDO install -Dm 0644 resources/eswm.desktop /usr/share/wayland-sessions/eswm.desktop
