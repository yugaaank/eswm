# e24s02 — On-screen config error banner

**id:** e24s02
**title:** On-screen config error banner
**type:** feat
**risk:** P2
**context:** domain
**maturity:** 3 (Countable)
**bcps:** 4
**delta:** ADDED
**status:** in_progress

## 1. Summary

Render `State.config_error` (e24s01) as a compositor-drawn banner:
top-center red strip, white 3x5 bitmap-font text, built as a CPU
RGBA buffer uploaded through the existing cursor-texture path
(`MemoryRenderBuffer`). Visible until a successful reload or 15 s.

## 2. Problem

A broken config today fails silently (log only). The operator
cannot tell "my edit broke something" from "edit didn't apply".

## 3. Goal

- First line of the Lua error, uppercased into the banner charset,
  truncated with `...` to fit the output.
- Shows for startup failures too (first frame).
- Clears on next successful reload; auto-hides after 15 s.

## 4. Scope

- New `src/banner.rs`: 3x5 glyph table (A-Z, 0-9, common
  punctuation), `banner_text` sanitize, `banner_layout`
  (truncate/scale/rect), `banner_pixels` (RGBA buffer).
- `render_elements!` gains a `Banner` variant
  (`MemoryRenderBufferRenderElement`); UdevData caches the buffer
  per message (`config_banner_cache`), rebuilt only on change.
- Render insertion in the udev output loop (top-center, y=8),
  both branches covered by pushing after the shared element build.
- Expiry: watcher poll clears stale errors (>15 s) + redraw.

## 5. Out of scope

- Real font rendering (no font stack by design since e15 cleanup);
  multi-line banners; click-to-dismiss (timeout + fix covers it).

## 8. Zoom-out

- **udev render loop** — purpose: per-output element assembly.
  Contracts: banner is paint-only (no input surface), zero cost
  when `config_error` is None (one branch).

## 10. Reason for depth

Font/layout/pixels are pure functions in one small module —
snapshot-testable without GL; the renderer only uploads bytes.

## 12. Steps

1. RED: `banner_font` tests (charset coverage, sanitize,
   truncation, pixel dims/bg/text pixels).
2. GREEN: banner module + element variant + cache + render hook
   + expiry in poll.
3. OPERATOR UAT per §18.
4. Full preflight.

## 13. Test plan

- Pure: every charset glyph defined; unknown chars map to `?`;
  long messages truncate to fit; pixel buffer is banner-sized with
  red corners and white glyph pixels; empty error = no layout.

## 18. Verification script (local, no CI)

Local: RED/GREEN verifies; preflight; spec-lint. Operator (live DRM),
rows PENDING_OPERATOR:

| # | Check | Result |
|---|---|---|
| 1 | Break config syntax, save: red banner top-center shows the error | PENDING_OPERATOR |
| 2 | Fix the file, save: banner clears on auto-reload | PENDING_OPERATOR |
| 3 | Leave it broken: banner auto-hides after ~15 s | PENDING_OPERATOR |

## 19. Definition of done

- [ ] Banner shows/clears/expires as specified; zero cost when absent.
- [ ] §18 operator rows recorded PASS_OPERATOR or explicit N/A.
- [ ] Preflight and spec-lint green.

## 20. References

- `src/udev.rs` cursor texture path (`MemoryRenderBuffer::from_slice`)
- e24s01 `config_error` capture point
