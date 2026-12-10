# e25s02 — Dmabuf screencopy v3 (recording, zero-copy)

**id:** e25s02
**title:** Dmabuf screencopy v3 (recording, zero-copy)
**type:** feat
**risk:** P1
**context:** domain
**maturity:** 3 (Countable)
**bcps:** 5
**delta:** ADDED
**status:** completed

## 1. Summary

Extend the e25s01 screencopy handler: full-output captures also
advertise a dmabuf format (`linux_dmabuf` event, protocol v3), and
when the client copies into a dmabuf buffer, eswm renders the frame
directly into it (GPU blit-free, no CPU readback) and completes with
the correct `flags` (Y-invert when the buffer is y-inverted). Shm
captures (s01) remain the fallback and still serve region captures.

Research: `specs/tech-architecture/SCREEN-CAPTURE-HYPRLAND-RESEARCH.md`.

## 2. Problem

Shm-only capture makes recording (wf-recorder, OBS) and portal
screen-share slow or impossible: every frame pays a CPU readback of
1920×1200×4 bytes, and xdg-desktop-portal-wlr's PipeWire path wants
dmabuf. s01 proved the pipeline; s02 makes it zero-copy.

## 3. Goal

- `wf-recorder` records the eswm session (right-way-up video), no
  compositor freeze, interactive during recording.
- Dmabuf negotiation only where it is actually supported: normal
  transform, full-output captures. Region captures stay shm.
- A dmabuf buffer that fails validation (format/size) or arrives
  where shm was announced answers `failed` — never a wedged frame,
  never an unbounded fence wait.

## 4. Requirements

#### ADDED: Dmabuf format advertisement
For full-output captures on normal-transform outputs, negotiation
sends `buffer` (shm twin, as s01), then `linux_dmabuf(XRGB8888, w, h)`,
then `buffer_done`. Region captures never advertise dmabuf in s02.

#### ADDED: Dmabuf copy execution
On `copy`/`copy_with_damage` with a dmabuf buffer (when dmabuf was
offered): validate format/size, import via smithay
(`smithay::wayland::dmabuf::get_dmabuf` + `ImportDmabuf`), bind as
render target, draw the scanout element list (cursor per
`overlay_cursor`), `frame.finish()` sync point kept alive to block
end (snapshot pattern — never `sync.wait()`), then
`flags` (Y-invert iff the dmabuf is y-inverted) + damage + `ready`.

#### MODIFIED: Shm fallback unchanged
**Before:** every capture executes the shm readback path.
**After:** shm executes exactly as s01 when the client buffer is
shm (or dmabuf was not offered); dmabuf buffers on shm-only
(region) captures answer `failed`.

## 5. Zoom-out (modules touched)

- **`src/screen_capture.rs`** — negotiation decision + record
  fields. Contract: pure decision unit-tested; protocol event
  order unchanged for shm clients.
- **`src/udev.rs` capture execution** — purpose: draw pending
  captures. Callers: render hook. Contracts: no fence waits;
  capture failure never stalls scanout submit (same frame already
  submitted or submitted right after).
- **`src/main.rs` output info** — adds `dmabuf_format` to the
  resolved info (XRGB8888 announced; import validated per buffer).

Blast radius: **High** (render hot path + protocol), mitigated by
the pending-empty fast path and execution failure → `failed`.

## 6. Design

- Pure decision `dmabuf_format_for(info, region) -> Option<u32>`:
  `Some(XRGB8888)` iff transform normal, region is `None`, and the
  output advertises a dmabuf format.
- Direct draw (Hyprland parity): bind imported dmabuf texture,
  draw filtered scanout elements at mode size. No offscreen
  intermediate, no readback on the dmabuf path.
- Flags rule (empirical, UAT-verified): `Y_INVERT` iff
  `Dmabuf::y_inverted()`; adjust from wf-recorder evidence if the
  video comes out flipped (the s01 lesson: trust the client).
- Region + dmabuf deferred (needs subrect blit from a full render);
  grim regions keep using shm, portal/recorder full captures get
  dmabuf now.

## 7. Steps

1. RED: `dmabuf_format_for` truth table (full/normal → XRGB8888;
   region → None; rotated → None; no dmabuf on output → None). →
   verify: `cargo test --bin eswm screen_capture`
2. GREEN: negotiation advertises `linux_dmabuf` for offered
   captures; records carry the offer. → verify:
   `cargo test --bin eswm screen_capture && cargo clippy --all-targets`
3. GREEN: execution branch — dmabuf import/bind/direct draw +
   flags; shm path unchanged; invalid dmabuf → `failed`. → verify:
   `cargo test && cargo clippy --all-targets && cargo build`
4. OPERATOR UAT per §18 (wf-recorder recording; grim regression).
5. Full preflight on the branch.

## 13. Test plan

- Pure: `dmabuf_format_for` truth table. GPU paths are
  UAT-proven (repo rule: no GPU in unit tests); wf-recorder is the
  fixture client.

## 18. Verification script (local, no CI)

Local: RED/GREEN verifies; preflight; spec-lint. Operator (live DRM),
rows PASS_OPERATOR (operator-confirmed 2026-12-10):

| # | Check | Result |
|---|---|---|
| 1 | `wf-recorder -f /tmp/rec.mp4` records several seconds while you interact; video plays right-way-up with correct content | PASS_OPERATOR |
| 2 | Session stays responsive during recording (no freeze, cursor/input normal) | PASS_OPERATOR |
| 3 | grim full + region screenshots still work (shm regression) | PASS_OPERATOR |
| 4 | Recording stops cleanly (Ctrl-C) and the file is playable; compositor log shows no capture failures beyond at most the first negotiation | PASS_OPERATOR |

## 19. Definition of done

- [x] wf-recorder video correct on live session.
- [x] §18 operator rows recorded PASS_OPERATOR or explicit N/A.
- [x] Preflight and spec-lint green.

## 20. References

- `specs/tech-architecture/SCREEN-CAPTURE-HYPRLAND-RESEARCH.md`
- Hyprland `ScreenshareFrame::copyDmabuf` (technique reference)
- smithay `wayland::dmabuf::get_dmabuf`, `ImportDmabuf`, `Dmabuf::y_inverted`
- e25s01 spec (shm pipeline this extends)
