# e12s02 — Canonical install layout and shipped assets

**id:** e12s02  
**title:** Canonical install layout and shipped assets  
**type:** feat  
**risk:** P1  
**context:** infra  
**maturity:** 3 (Countable)  
**bcps:** 3  
**delta:** ADDED  
**status:** pending

## 1. Summary

Define one install layout for the binary, session entry, portal config, docs and
license, then provide a DESTDIR-aware helper that stages exactly those assets.

## 2. Problem

Manual `install -Dm644` commands in docs are easy to forget and give packagers no
single list of destinations or file modes.

## 3. Goal

A packager can stage a complete eswm install into a temporary root without
patching source, and the staged tree matches the declared layout.

## 4. Users

- Distribution packagers building eswm.
- Developers checking that a packaged install is complete.

## 5. Scope

- One declared layout shared by tests and the install helper.
- `scripts/install-assets.sh` with `DESTDIR` support.
- A packager dry-run record in this file.

## 6. Out of scope

- Distribution-specific packages: PKGBUILD, `.spec`, `debian/`, Nix.
- CI changes or a CI matrix.
- Installing into the live root from this agent session.

## 7. Dependencies

- e12s01 supplies `resources/eswm.desktop`.
- e11 supplies `resources/eswm-portals.conf` and `docs/session.md`.
- Cargo supplies `target/release/eswm`.

## 8. Zoom-out

- **`resources/eswm-portals.conf`** — purpose: portal backend selection.
  Callers: e11 inline test, operators. Contracts: `default=gtk`, no ScreenCast.
- **`docs/session.md`** — purpose: launch and opt-out guide. Callers: operators,
  e11 inline test. Contracts: names all four identity variables.
- **`target/release/eswm`** — purpose: the single compositor binary. Callers:
  display managers and TTY users. Contracts: one bin crate, no extra args needed.

## 9. Requirements

#### ADDED: Declare one canonical install layout
The layout names every shipped asset and its destination: binary, desktop
session entry, portal config, docs and license/notice.

#### ADDED: Stage assets with a DESTDIR-aware helper
`scripts/install-assets.sh` requires an explicit `DESTDIR`, creates destinations
as needed, uses executable mode for the binary and data mode for assets, and
never edits source files.

#### ADDED: Prove the staged tree
A packager dry-run records that only declared destinations are populated and the
portal config keeps GTK defaults.

## 10. Reason for depth

A helper is justified because several destinations and modes must stay in sync;
a single inline list plus one shell script avoids a packaging framework while
keeping drift testable.

## 11. Design

The layout is declared once in test-visible form and consumed by the install
helper. No new Rust module: the assertion lives in the existing inline test
pattern from ADR-0003.

## 12. Steps

1. Add RED test `tests::packaging_install_layout_declares_all_assets` requiring the binary, desktop entry, portal config, docs and license/notice → verify: `cargo test --bin eswm tests::packaging_install_layout_declares_all_assets`
2. Add GREEN `scripts/install-assets.sh` and the shared layout declaration; keep the asset test green and the script syntactically valid → verify: `cargo test --bin eswm tests::packaging_install_layout_declares_all_assets && bash -n scripts/install-assets.sh`
3. Complete the packager dry-run record in §18 → verify: `verify-script: specs/epics/e12-distro-agnostic-packaging/e12s02-install-layout.md`

## 13. Test plan

- Unit: layout declaration contains every asset.
- Static script check: `bash -n`.
- Manual: DESTDIR staging proof, recorded by an agent without touching the live root.

## 14. Risk

P1: a missing or misplaced asset breaks packaged installs, but the layout test
and staging proof catch it before release.

## 15. Security

Low: file modes are part of the contract; the helper must not write outside
`DESTDIR` and must not install secrets. No new security findings are expected in
affected paths.

## 16. Operational impact

The helper requires an explicit `DESTDIR` and exits when it is unset, so it can
never write to `/`. Dry-runs pass a staging root under `/tmp/opencode/`; the
agent never installs into the live root or restarts services.

## 17. Acceptance Criteria

```gherkin
Feature: canonical eswm install layout
  Scenario: A packager stages a clean tree
    Given a release binary and all declared assets exist
    When scripts/install-assets.sh runs with a temporary DESTDIR
    Then every declared destination is populated
    And no undeclared destination is created

  Scenario: Portal defaults survive staging
    Given the staged portal config
    Then it still selects default=gtk
    And it claims no ScreenCast backend
```

## 18. Verification script (packager dry-run)

1. Build the release binary: `cargo build --release`.
2. Choose a temporary root under `/tmp/opencode/`.
3. Run the install helper with `DESTDIR` set to that root.
4. List the staged tree and compare it to the declared layout.
5. Confirm the staged portal config still has `default=gtk` and no ScreenCast.

| # | Check | Result |
|---|---|---|
| 1 | Release binary builds | PASS |
| 2 | Helper honours DESTDIR | PASS |
| 3 | Staged tree matches declared layout | PASS |
| 4 | Portal config keeps GTK defaults | PASS |
| 5 | No live root or service was touched | PASS |

Dry-run 2026-11-29: staged into `/tmp/opencode/eswm-e12s02-stage.UA8a4z`.
Seven destinations matched the declared table with modes 755 for the binary and
644 for assets; the staged portal config kept `default=gtk` and claimed no
ScreenCast. An empty `DESTDIR` was rejected with exit code 1. No system path was
drafted into service.

## 19. Definition of done

- [ ] RED layout test lands first.
- [ ] Helper makes the test green and passes `bash -n`.
- [ ] §18 dry-run rows are recorded.
- [ ] Preflight and spec-lint are green.

## 20. References

- `specs/product/SCOPE_LATEST.yaml`
- `specs/tech-architecture/DISTRO-AGNOSTIC-PLAN_LATEST.md` — install layout source
- `specs/epics/e12-distro-agnostic-packaging/e12s01-session-entry.md`
- `docs/session.md`
