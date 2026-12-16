#!/usr/bin/env bash
# Install eswm's dependencies, build it, and install its login-manager session entry.
# install(1) creates the session file or replaces an existing one — same command, no stale greeter ghosts.
set -euo pipefail

cd "$(dirname "$0")"

SUDO=""
if [ "$(id -u)" -ne 0 ]; then
  SUDO="sudo"
fi

# Dependencies: when the pkg-config probe and cargo already pass there is
# nothing to feed the build. Otherwise install the BUILDING.md package list
# (the same list CI is tested against) and re-probe, so a fresh box fails
# here with names instead of mid-build with a missing lua54.
if ! ./scripts/check-build-deps.sh >/dev/null 2>&1 || ! command -v cargo >/dev/null 2>&1; then
  if command -v pacman >/dev/null 2>&1; then
    # shellcheck disable=SC2046
    $SUDO pacman -Sy --noconfirm --needed $(sed -n 's/^Arch packages: //p' BUILDING.md)
    ./scripts/check-build-deps.sh
  else
    echo "missing build dependencies and no pacman to install them; see BUILDING.md" >&2
    exit 1
  fi
fi

cargo build --release

$SUDO install -Dm 0755 target/release/eswm /usr/bin/eswm
$SUDO install -Dm 0644 resources/eswm.desktop /usr/share/wayland-sessions/eswm.desktop

echo "installed eswm with output and window capture enabled"
echo "restart the eswm session to load the new compositor binary"
