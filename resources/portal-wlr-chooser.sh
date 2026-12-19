#!/usr/bin/env bash
# xdg-desktop-portal-wlr "simple" chooser for eswm screen sharing.
#
# portal-wlr runs this and reads stdout: exactly "Monitor: <name>" or
# "Window: <ext-id>". Anything else (or a nonzero exit) cancels the share, so
# every failure here is a quiet exit 1 — never a traceback on the journal's
# conscience. Sources come from esctl, the compositor's own control client;
# funny how a hardcoded debug-build path once left Discord offering an empty
# sky where the sources should be.
set -u

ESCTL="${ESCTL:-}"
if [[ -z "$ESCTL" ]]; then
    ESCTL="$(command -v esctl 2>/dev/null || true)"
fi
if [[ -z "$ESCTL" || ! -x "$ESCTL" ]]; then
    for candidate in "$HOME/.local/bin/esctl" /usr/bin/esctl /usr/lib/eswm/esctl; do
        if [[ -x "$candidate" ]]; then
            ESCTL="$candidate"
            break
        fi
    done
fi
[[ -n "$ESCTL" && -x "$ESCTL" ]] || exit 1

labels=()
values=()

while IFS= read -r name; do
    [[ -n "$name" ]] || continue
    labels+=("Entire screen ($name)")
    values+=("Monitor: $name")
done < <("$ESCTL" state 2>/dev/null | python3 -c '
import json, sys
try:
    data = json.load(sys.stdin)
except Exception:
    sys.exit(0)
for output in data.get("outputs", []):
    print(output.get("name", ""))
' 2>/dev/null)

while IFS=$'\t' read -r label ident; do
    [[ -n "$ident" ]] || continue
    labels+=("$label")
    values+=("Window: $ident")
done < <("$ESCTL" windows 2>/dev/null | python3 -c '
import json, sys
try:
    windows = json.load(sys.stdin)
except Exception:
    sys.exit(0)
for window in windows:
    ident = window.get("ext_identifier")
    if ident:
        print(window.get("app_id", "") + " — " + window.get("title", "") + "\t" + ident)
' 2>/dev/null)

((${#labels[@]} > 0)) || exit 1

choice="$(zenity --list --title="Share screen" --window-icon=video-display \
    --width=440 --height=320 \
    --text="Choose what to share:" --column="Source" "${labels[@]}" 2>/dev/null)" || exit 1

for i in "${!labels[@]}"; do
    if [[ "${labels[$i]}" == "$choice" ]]; then
        echo "${values[$i]}"
        exit 0
    fi
done
exit 1
