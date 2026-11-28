# e12s03 — Arch build and dependency documentation

**id:** e12s03  
**title:** Arch build and dependency documentation  
**type:** feat  
**risk:** P3  
**context:** infra  
**maturity:** 3 (Countable)  
**bcps:** 2  
**delta:** ADDED  
**status:** completed

## 1. Summary

Add `BUILDING.md` and a dependency probe so an Arch user can reproduce the
current CI build and spot missing pkg-config modules before compiling.

## 2. Problem

The working Arch package list lives only inside `.github/workflows/ci.yml`. A
previous build failure came from a missing `lua54` package; docs need to carry
that knowledge without changing CI.

## 3. Goal

A fresh Arch contributor can read one file, install the documented packages, run
the probe, and build eswm locally with no tribal knowledge.

## 4. Users

- New Arch contributors.
- Packagers preparing a source build.

## 5. Scope

- `BUILDING.md` with canonical modules and exact Arch package names.
- `scripts/check-build-deps.sh` probe.
- Drift tests tying docs to the CI package list.

## 6. Out of scope

- Fedora, Debian/Ubuntu, openSUSE, Alpine or Nix instructions.
- New CI jobs or a distro matrix.
- New Rust crate dependencies.

## 7. Dependencies

- `.github/workflows/ci.yml` is read-only evidence for the Arch package list.
- `Cargo.toml` remains unchanged.

## 8. Zoom-out

- **`.github/workflows/ci.yml`** — purpose: Arch container build/test/clippy.
  Callers: GitHub Actions. Contracts: explicit package list, `lua54` pinned for
  `mlua-sys`, `seatd` provides `libseat.pc`. This story mirrors the list in docs
  but does not edit CI.

## 9. Requirements

#### ADDED: Document the Arch build path
`BUILDING.md` lists required pkg-config modules, the exact Arch packages used in
CI, and a local build sequence.

#### ADDED: Provide a dependency probe
`scripts/check-build-deps.sh` checks required pkg-config modules and prints
distro-neutral hints when one is missing.

#### ADDED: Prevent doc/CI drift
An inline test asserts the documented Arch package names match the package list
in the existing CI workflow.

## 10. Reason for depth

The probe and drift test are justified by a real past missing-dependency
failure; they are shell and static assertions, not a new build system.

## 11. Design

Plain Markdown plus a shell script. The drift test uses `include_str!` over both
`BUILDING.md` and `.github/workflows/ci.yml`, so no YAML crate is added.

## 12. Steps

1. Add RED test `tests::packaging_building_doc_lists_arch_packages` requiring `BUILDING.md` to name the Arch packages from CI → verify: `cargo test --bin eswm tests::packaging_building_doc_lists_arch_packages`
2. Add GREEN `BUILDING.md` with the canonical modules, exact Arch packages and local build commands → verify: `cargo test --bin eswm tests::packaging_building_doc_lists_arch_packages`
3. Add RED drift test `tests::packaging_ci_arch_deps_match_docs` comparing documented package names with the CI package list → verify: `cargo test --bin eswm tests::packaging_ci_arch_deps_match_docs`
4. Add GREEN `scripts/check-build-deps.sh` and make the drift test pass → verify: `cargo test --bin eswm tests::packaging_ci_arch_deps_match_docs && bash -n scripts/check-build-deps.sh`

## 13. Test plan

- Unit: doc content and doc/CI drift.
- Static script check: `bash -n`.
- No CI run and no CI watch.

## 14. Risk

P3: documentation and a non-mutating probe only; no runtime or build graph
change.

## 15. Security

None: no secrets, network calls or privileged operations. No new security
findings are expected in affected paths.

## 16. Operational impact

`scripts/check-build-deps.sh` only reads pkg-config metadata and prints hints.

## 17. Acceptance Criteria

```gherkin
Feature: Arch build documentation
  Scenario: A contributor follows the documented build
    Given BUILDING.md is present
    When the contributor installs the listed Arch packages
    Then the documented local build commands work
    And no extra Rust dependency is introduced

  Scenario: Docs and CI package list agree
    Given the existing Arch CI package list
    When the drift test runs
    Then every documented required package appears in CI
```

## 18. Verification script (local, no CI)

1. Read `BUILDING.md` and confirm it names the Arch packages used by CI.
2. Run `bash -n scripts/check-build-deps.sh`.
3. Run `./scripts/check-build-deps.sh` on an Arch machine with deps installed.
4. Run the two packaging doc tests.
5. Confirm `.github/workflows/ci.yml` was not edited.

| # | Check | Result |
|---|---|---|
| 1 | BUILDING.md lists Arch packages | PASS |
| 2 | Dependency probe is syntactically valid | PASS |
| 3 | Dependency probe finds all seven modules | PASS |
| 4 | Doc/CI drift test passes | PASS |
| 5 | CI workflow unchanged | PASS |

Verification 2026-11-29, all local and read-only. `BUILDING.md` lists the same
16 Arch packages the CI workflow installs, plus the seven pkg-config modules and
the `lua54` pin rationale. `bash -n scripts/check-build-deps.sh` passed and the
probe reported `all 7 pkg-config modules found` with no writes or installs. Both
packaging tests passed: `packaging_building_doc_lists_arch_packages` and
`packaging_ci_arch_deps_match_docs`. `git diff main -- .github/workflows/ci.yml`
was empty, so CI was not edited and no CI run or watch was performed.

## 19. Definition of done

- [x] Both RED tests land before their GREEN artifacts.
- [x] `BUILDING.md` and `scripts/check-build-deps.sh` exist.
- [x] No CI file change and no new crate.
- [x] Preflight and spec-lint are green.

## 20. References

- `.github/workflows/ci.yml` — Arch package evidence
- `Cargo.toml` — dependency contract
- `specs/tech-architecture/DISTRO-AGNOSTIC-PLAN_LATEST.md`
- `specs/verifications/ci-2026-11-26-lua54.md`
