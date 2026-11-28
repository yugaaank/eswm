# Impact — e12 Foundation packaging

## Target

Net-new: `resources/eswm.desktop`, `scripts/install-assets.sh`,
`scripts/check-build-deps.sh`, `BUILDING.md`, plus a test-only
`#[cfg(test)] mod packaging_tests` in `src/main.rs`.

Read-only assets consumed by the new tests/helper:
`resources/eswm-portals.conf`, `docs/session.md`, `.github/workflows/ci.yml`,
`README.md`, `LICENSE`, `NOTICE`, and the built `target/release/eswm`.

This supersedes the e11 impact report; that report stays in git history.

## Zoom-out

- **`src/main.rs` test module** — purpose: host inline assertions over static
  packaging assets because eswm is a bin crate and `tests/` is data-only
  (ADR-0003). Callers: `cargo test` only. Contracts: no production code changes,
  no new Rust crate dependency, no runtime path change.
- **`resources/eswm-portals.conf`** — purpose: choose the GTK portal backend for
  FileChooser/OpenURI/Settings. Callers: e11 inline test and manual install docs.
  Contracts: `default=gtk`, no ScreenCast/Screenshot claim. e12 stages the file;
  it does not edit the content.
- **`docs/session.md`** — purpose: operator TTY/SDDM launch guide. Callers:
  e11 inline doc test and operators. Contracts: names the four session variables,
  the opt-out, and portal backend requirements. e12 stages the file unchanged.
- **`.github/workflows/ci.yml`** — purpose: build/test/clippy in an Arch
  container. Callers: GitHub Actions. Contracts: pinned package list including
  `lua54` and `seatd`. e12 docs mirror that list; CI is not edited.

## Dependents (0 production callers; 7 read-only assets)

- `resources/eswm-portals.conf` — staged by the install helper and asserted by
  the e11 portal test.
- `docs/session.md` — staged by the install helper and asserted by the e11 doc
  test; its manual install snippet is the source of the packaged session entry.
- `.github/workflows/ci.yml` — compared by a new drift test; unchanged.
- `README.md`, `LICENSE`, `NOTICE` — staged as docs; unchanged.
- `target/release/eswm` — staged as the binary; build path unchanged.
- `config.example.lua` — not part of the canonical install layout; unchanged.

## Affected Stories

- e12s01 — display-manager session entry.
- e12s02 — canonical install layout and shipped assets.
- e12s03 — Arch build and dependency documentation.
- Prior contracts preserved: e11s02 (portal config and session docs), e04
  (no secrets or key data on shipped assets), e11 (DRM/libseat runtime only).

## Test Coverage

- `src/main.rs::tests::portals_conf_defaults_to_gtk` — already covers portal
  config content; reused as a contract guard.
- `src/main.rs::tests::session_docs_cover_tty_launch` — already covers session
  doc content; reused as a contract guard.
- Gap: no test covers the session desktop entry. e12s01t1-t2 add one.
- Gap: no test covers the canonical asset layout or install helper. e12s02t1-t2
  add them.
- Gap: no test ties `BUILDING.md` to the Arch CI package list. e12s03t1-t4 add
  doc and drift assertions.

## Risk: Low

All production callers are unchanged; the new code is test-only plus two shell
helpers. Existing assets are staged or read, never modified. The main hazard is
documentation drift with CI, mitigated by an explicit drift test.

## Recommended action

Proceed with Add tests first: every e12 task starts RED, then GREEN. No external
package is proposed, so slopcheck is N/A. SDDM verification stays operator-only
(ADR-0002); no CI run or CI watch is part of this plan.
