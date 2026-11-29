# e14s02 — GitHub contribution surface

**id:** e14s02
**title:** GitHub contribution surface
**type:** feat
**risk:** P2
**context:** infra
**maturity:** 3 (Countable)
**bcps:** 3
**delta:** ADDED
**status:** completed

## 1. Summary
Add issue forms, a PR template and CODEOWNERS so reports arrive with usable
context and reviews have a named owner.

## 2. Problem
Without templates, bug reports omit reproduction steps and log paths, and
there is no written ownership map.

## 3. Goal
A reporter is guided to the right channel; a PR author sees the preflight
checklist; GitHub requests a review from the maintainer automatically.

## 4. Users
Issue reporters, PR authors, maintainers.

## 5. Scope
`.github/ISSUE_TEMPLATE/bug_report.yml`, `feature_request.yml`, `config.yml`,
`.github/PULL_REQUEST_TEMPLATE.md`, `.github/CODEOWNERS`.

## 6. Out of scope
GitHub label setup, DCO app enablement, branch protection (maintainer actions).

## 7. Dependencies
GitHub issue-form schema, YAML parsing via the already-installed PyYAML.

## 8. Zoom-out
- **`.github/`** — purpose: repository automation and contribution entry points.
  Callers: GitHub. Contracts: CI workflow stays untouched; all new files are
  static configuration.

## 9. Requirements
#### ADDED: Bug issue form
Requests reproduction steps, expected vs actual behavior, environment and log path.
#### ADDED: Feature form and config
Requests problem statement, proposed behavior and alternatives; config points
security reporters to `SECURITY.md`.
#### ADDED: PR template and ownership
Template lists preflight, spec-lint, specs-first and sign-off; CODEOWNERS assigns
the repository to `@yugaaank`.

## 10. Reason for depth
Forms prevent the back-and-forth that makes external patches expensive.

## 11. Design
Standard GitHub YAML issue forms; no external service or action is added.

## 12. Steps
1. RED: `tests::oss_bug_issue_form_fields` → verify: `cargo test --bin eswm tests::oss_bug_issue_form_fields`
2. GREEN: write bug form → verify: `cargo test --bin eswm tests::oss_bug_issue_form_fields && python3 -c "import yaml; yaml.safe_load(open('.github/ISSUE_TEMPLATE/bug_report.yml'))"`
3. RED: `tests::oss_feature_issue_form_fields` → verify: `cargo test --bin eswm tests::oss_feature_issue_form_fields`
4. GREEN: write feature form and config → verify: `cargo test --bin eswm tests::oss_feature_issue_form_fields && python3 -c "import yaml; yaml.safe_load(open('.github/ISSUE_TEMPLATE/config.yml'))"`
5. GREEN: PR template → verify: `test -f .github/PULL_REQUEST_TEMPLATE.md && grep -q "spec-lint" .github/PULL_REQUEST_TEMPLATE.md`
6. GREEN: CODEOWNERS → verify: `test -f .github/CODEOWNERS && grep -q "@yugaaank" .github/CODEOWNERS && python3 scripts/spec-lint.py`

## 13. Test plan
Inline content tests plus YAML parse; no CI run.

## 14. Risk
P2: malformed YAML would disable issue forms; parse checks catch it.

## 15. Security
None: no new permissions; security reporters are redirected to a private path.

## 16. Operational impact
GitHub will show the new forms on the next push; no workflow changes.

## 17. Acceptance Criteria
```gherkin
Feature: GitHub contribution surface
  Scenario: A user files a bug
    Given the bug issue form exists
    When they open a new issue
    Then they are asked for reproduction steps and the log path
  Scenario: A PR is opened
    Given the PR template exists
    When an author opens a PR
    Then the preflight checklist and sign-off reminder are present
```

## 18. Verification script (local, no CI)
1. Parse both issue forms and config with PyYAML.
2. Confirm CODEOWNERS and PR template content.
3. Confirm `.github/workflows/ci.yml` was not edited.

## 19. Definition of done
- [ ] All five files exist and checks pass; CI workflow unchanged.

## 20. References
GitHub issue-form documentation, `CONTRIBUTING.md`, `SECURITY.md`.
