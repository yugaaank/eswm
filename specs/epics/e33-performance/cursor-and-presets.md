# Cursor and glass allocations

Keep only the first Xcursor image per name and borrow cached pixels and
buffers. Preserve default fallback and hotspot. Reuse the preset chain
for cycle detection and theme lookup, preserving live Lua updates.
Run cursor and glass tests plus preflight.
