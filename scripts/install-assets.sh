#!/usr/bin/env bash
# Stage eswm's canonical install layout into DESTDIR.
set -euo pipefail

if [[ -z "${DESTDIR:-}" ]]; then
    echo "DESTDIR must name a staging root; refusing to install into /" >&2
    exit 1
fi

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$root"

# src|dest|mode — one canonical table; the inline layout test reads it too.
assets=(
    "target/release/eswm|usr/bin/eswm|755"
    "resources/eswm.desktop|usr/share/wayland-sessions/eswm.desktop|644"
    "resources/eswm-portals.conf|usr/share/xdg-desktop-portal/eswm-portals.conf|644"
    "resources/portal-wlr-chooser.sh|usr/lib/eswm/portal-chooser.sh|755"
    "README.md|usr/share/doc/eswm/README.md|644"
    "docs/session.md|usr/share/doc/eswm/session.md|644"
    "LICENSE|usr/share/doc/eswm/LICENSE|644"
    "NOTICE|usr/share/doc/eswm/NOTICE|644"
)

for entry in "${assets[@]}"; do
    IFS='|' read -r src dest mode <<< "$entry"
    if [[ ! -f "$src" ]]; then
        echo "missing source asset: $src" >&2
        exit 1
    fi
    install -Dm "$mode" "$src" "$DESTDIR/$dest"
done

echo "staged ${#assets[@]} assets into $DESTDIR"
