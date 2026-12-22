#!/usr/bin/env bash
# Read-only pkg-config probe for eswm's native build dependencies.
set -euo pipefail

modules=(
    libdrm
    gbm
    pixman-1
    libinput
    libseat
    xkbcommon
    lua54
    pangocairo
    gdk-pixbuf-2.0
)

missing=0
for module in "${modules[@]}"; do
    if pkg-config --exists "$module"; then
        echo "ok: $module"
    else
        echo "missing: $module" >&2
        missing=1
    fi
done

if [[ "$missing" -ne 0 ]]; then
    echo "Install the development packages for these modules, then retry." >&2
    echo "Arch names are in BUILDING.md; other distros use their own names." >&2
    exit 1
fi

echo "all ${#modules[@]} pkg-config modules found"
