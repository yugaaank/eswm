# e14s03 — Maintainer and release guidance

**id:** e14s03
**title:** Maintainer and release guidance
**type:** feat
**risk:** P2
**context:** infra
**maturity:** 3 (Countable)
**bcps:** 2
**delta:** ADDED
**status:** completed

## 1. Summary
Document how maintainers triage, review, merge and version contributions.

## 2. Problem
There is no written merge bar or release policy; decisions currently live in
`specs/state.yaml` operator notes, which contributors cannot see.

## 3. Goal
A maintainer can point to a single document covering the merge checklist,
DCO/sign-off, branch protection and versioning expectations.

## 4. Users
Repository maintainer and future co-maintainers.

## 5. Scope
`docs/MAINTAINING.md`, `CHANGELOG.md` stub.

## 6. Out of scope
Enabling branch protection or DCO in GitHub; publishing a release.

## 7. Dependencies
Conventional Commits, DCO sign-off, existing CI checks, `CHANGELOG.md` conventions.

## 8. Zoom-out
- **`specs/state.yaml`** — purpose: internal planning SoT. Callers: agents.
  Contract: release version is not authoritative there; `gh release view` wins.
  The maintainer guide states this without exposing internal notes.
- **`.github/workflows/ci.yml`** — purpose: Arch build/test/clippy. Callers:
  GitHub. Contract: read-only evidence for the documented merge bar.

## 9. Requirements
#### ADDED: Maintainer guide
Triage, review, merge checklist, DCO, branch protection and versioning policy.
#### ADDED: Changelog stub
`Unreleased` section with standard headings and no invented history.

## 10. Reason for depth
One guide and one changelog are enough; a full release automation system is
premature for version 0.1.0.

## 11. Design
Plain Markdown; policies mirror existing CONVENTIONS without duplicating them.

## 12. Steps
1. GREEN: write `docs/MAINTAINING.md` → verify: `test -f docs/MAINTAINING.md && grep -q "Conventional Commits" docs/MAINTAINING.md && grep -q "branch protection" docs/MAINTAINING.md`
2. GREEN: write `CHANGELOG.md` stub → verify: `test -f CHANGELOG.md && grep -q "Unreleased" CHANGELOG.md`
3. GREEN: verify cross-links → verify: `grep -q "CONTRIBUTING.md" docs/MAINTAINING.md && grep -q "SECURITY.md" docs/MAINTAINING.md && grep -q "LICENSE" docs/MAINTAINING.md`

## 13. Test plan
File existence and content checks; no CI run.

## 14. Risk
P2: policy drift from actual practice; review guide against CI before merge.

## 15. Security
None: documents security reporting but adds no code path.

## 16. Operational impact
None until a maintainer enables the documented GitHub settings.

## 17. Acceptance Criteria
```gherkin
Feature: Maintainer guidance
  Scenario: Reviewing a PR
    Given docs/MAINTAINING.md exists
    When a maintainer reviews a contribution
    Then the checklist names preflight, spec-lint and signed commits
  Scenario: Cutting a release
    Given the changelog stub exists
    When a release is prepared
    Then changes are recorded under Unreleased before tagging
```

## 18. Verification script (local, no CI)
1. Read `docs/MAINTAINING.md` and confirm links resolve.
2. Confirm CHANGELOG has no invented versions.
3. Confirm CI workflow unchanged.

## 19. Definition of done
- [ ] Both files exist; all content checks pass.

## 20. References
`CONTRIBUTING.md`, `SECURITY.md`, `LICENSE`, `.github/workflows/ci.yml`.
