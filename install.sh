#!/usr/bin/env bash
# Build the release binary and install it to /usr/bin/eswm.
# Uses install(1) (unlink + replace) rather than cp-in-place, so this is
# safe while eswm is running: the live process keeps its old inode until
# the next restart.
set -euo pipefail

cd "$(dirname "$0")"

cargo build --release

SUDO=""
if [ "$(id -u)" -ne 0 ]; then
  SUDO="sudo"
fi

$SUDO install -m 0755 target/release/eswm /usr/bin/eswm
$SUDO install -m 0755 target/release/esctl /usr/bin/esctl

ls -l /usr/bin/eswm /usr/bin/esctl
echo "installed target/release/eswm + esctl -> /usr/bin (restart eswm to use it)"
