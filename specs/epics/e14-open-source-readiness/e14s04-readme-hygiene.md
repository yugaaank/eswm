# e14s04 — README refresh and repo hygiene

**id:** e14s04
**title:** README refresh and repo hygiene
**type:** feat
**risk:** P2
**context:** domain
**maturity:** 3 (Countable)
**bcps:** 2
**delta:** MODIFIED
**status:** completed

## 1. Summary
Correct stale README facts and keep untracked local reference trees out of git status.

## 2. Problem
README reports 31 tests and `/tmp/eswm.log`; the code has 366 tests and logs
under `$XDG_STATE_HOME/eswm`. Several untracked reference directories clutter
`git status` for a public repository.

## 3. Goal
A visitor gets accurate build/test/log/status information and clear links into
the contribution docs, while local reference trees stay invisible to git.

## 4. Users
New visitors, contributors, maintainers.

## 5. Scope
`README.md`, `.gitignore`, inline doc tests.

## 6. Out of scope
Deleting the reference trees, rewriting configuration documentation, CI changes.

## 7. Dependencies
`BUILDING.md`, `docs/session.md`, `CONTRIBUTING.md`, `docs/MAINTAINING.md`.

## 8. Zoom-out
- **`README.md`** — purpose: public entry point. Callers: humans and package
  pages. Contracts: all commands and paths must match current code.
- **`.gitignore`** — purpose: keep local-only artifacts out of commits. Callers:
  git. Contract: tracked files are never removed by adding ignore rules.

## 9. Requirements
#### MODIFIED: README facts and links
**Before:** README claims 31/31 tests, `/tmp/eswm.log` and a Phase 0 status.
**After:** README reports the current test count, XDG state log paths, a current
status summary and links to CONTRIBUTING, SECURITY, MAINTAINING and BUILDING.
#### ADDED: Ignore local reference trees
`HyDE/`, `Tsugumori/`, `analysis/`, `instantWM/`, `skills/` and `.blaze/` are
ignored without deleting or untracking anything.

## 10. Reason for depth
One ignore rule set and one README pass; no new tooling.

## 11. Design
Minimal edits to existing README sections plus appended `.gitignore` entries.

## 12. Steps
1. MODIFIED: refresh README facts and links → verify: `grep -q "366" README.md && ! grep -q "31/31" README.md && grep -q "CONTRIBUTING.md" README.md && grep -q "XDG_STATE_HOME" README.md`
2. GREEN: add ignore rules → verify: `for d in HyDE Tsugumori analysis instantWM skills .blaze; do git check-ignore -q "$d/" || exit 1; done`
3. GREEN: confirm no tracked deletion and gates → verify: `git diff --diff-filter=D --name-only | test ! -s /dev/stdin && cargo clippy --all-targets && cargo test && python3 scripts/spec-lint.py`

## 13. Test plan
Content checks, `git check-ignore`, full preflight and spec-lint.

## 14. Risk
P2: a wrong test count becomes stale again; the content test pins it.

## 15. Security
None: no new permissions or network access.

## 16. Operational impact
`git status` becomes quiet for local reference trees; nothing is deleted.

## 17. Acceptance Criteria
```gherkin
Feature: README and repo hygiene
  Scenario: A visitor reads the README
    Given README.md is refreshed
    When they follow the test command
    Then it reports 366 passing tests and logs under the XDG state directory
  Scenario: Local reference trees exist
    Given the untracked reference directories are present
    When git status runs
    Then none of them appear as untracked
```

## 18. Verification script (local, no CI)
1. Read README and confirm every link resolves.
2. Run `git status --short` and confirm no reference directory appears.
3. Run preflight and spec-lint; confirm no tracked file was deleted.

## 19. Definition of done
- [ ] README facts match code; ignore rules verified; no tracked deletion.

## 20. References
`README.md`, `.gitignore`, `BUILDING.md`, `docs/session.md`.
