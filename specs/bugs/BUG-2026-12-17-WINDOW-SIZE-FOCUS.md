# Floating size and focus
Floating initial configure forces a preset size and commit scales buffers.
Minimize retains invisible focus. Alt+Tab cycles creation order and raising
only the focused item loses the previous stacking history.
Use client size for normal floating commits, min/max constraints for resize,
MRU stacking and a stable Alt-held MRU traversal. Verify regression tests and preflight.

Status: patched. Minimizing a focused window moves focus to the previous
MRU window (same workspace preferred). Alt+Tab walks a snapshot fixed while
Alt is held, and stacking follows the same MRU order. Normal floating
windows adopt the client's committed size without fill-stretching; mouse
resize drags honour the client's xdg min/max size. `cargo clippy`, the full
test suite (574 passed, 3 ignored), debug build and release build pass.
Live DRM verification passed (operator, 2026-12-17).
