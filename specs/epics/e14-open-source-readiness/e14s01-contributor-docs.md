# e14s01 — Contributor documentation

**id:** e14s01
**title:** Contributor documentation
**type:** feat
**risk:** P2
**context:** domain
**maturity:** 3 (Countable)
**bcps:** 3
**delta:** ADDED
**status:** completed

## 1. Summary
Add the three documents an outside contributor needs before sending a patch.

## 2. Problem
The repo has agent conventions but nothing addressed to a human contributor,
and no private security reporting path.

## 3. Goal
A contributor can find build/test steps, code style, commit sign-off, PR flow,
behavioral expectations and a safe vulnerability channel in the repo root.

## 4. Users
First-time contributors, occasional patch senders, security reporters.

## 5. Scope
`CONTRIBUTING.md`, `CODE_OF_CONDUCT.md`, `SECURITY.md`, plus inline doc tests.

## 6. Out of scope
GitHub UI settings, maintainer triage policy (e14s03), CI changes.

## 7. Dependencies
`BUILDING.md`, `CONVENTIONS.md`, `LICENSE`, `NOTICE`, GitHub Security Advisories.

## 8. Zoom-out
- **`CONVENTIONS.md`** — purpose: internal agent rules. Callers: agents and CI.
  Contracts: preflight, specs-first, Lua-only config, fix-or-log. `CONTRIBUTING.md`
  summarizes these for humans without replacing them.
- **`src/main.rs`** — purpose: binary crate with inline `#[cfg(test)]` tests.
  Callers: none. Contract: doc tests must be inline, not in `tests/`.

## 9. Requirements
#### ADDED: Contributor guide
`CONTRIBUTING.md` states preflight, spec-lint, Lua-only config, commit sign-off
and the PR flow.
#### ADDED: Code of conduct
`CODE_OF_CONDUCT.md` defines scope, standards, enforcement contact and attribution.
#### ADDED: Security policy
`SECURITY.md` gives a private GitHub Security Advisory path, supported versions
and in/out-of-scope examples.

## 10. Reason for depth
Three focused documents avoid a single oversized wiki page that contributors
will not read.

## 11. Design
Plain Markdown, original project-specific text, links to existing docs.

## 12. Steps
1. RED: `tests::oss_contributing_doc_contains_contract` → verify: `cargo test --bin eswm tests::oss_contributing_doc_contains_contract`
2. GREEN: write `CONTRIBUTING.md` → verify: `cargo test --bin eswm tests::oss_contributing_doc_contains_contract && test -f CONTRIBUTING.md`
3. RED: `tests::oss_code_of_conduct_has_enforcement` → verify: `cargo test --bin eswm tests::oss_code_of_conduct_has_enforcement`
4. GREEN: write `CODE_OF_CONDUCT.md` → verify: `cargo test --bin eswm tests::oss_code_of_conduct_has_enforcement && test -f CODE_OF_CONDUCT.md`
5. RED: `tests::oss_security_policy_has_private_path` → verify: `cargo test --bin eswm tests::oss_security_policy_has_private_path`
6. GREEN: write `SECURITY.md` → verify: `cargo test --bin eswm tests::oss_security_policy_has_private_path && test -f SECURITY.md`

## 13. Test plan
Inline `include_str!` content tests for each document; no CI run.

## 14. Risk
P2: stale or contradictory guidance is the main risk; content tests catch omissions.

## 15. Security
Low: the security policy must not expose a private channel as public; no code change.

## 16. Operational impact
None at runtime.

## 17. Acceptance Criteria
```gherkin
Feature: Contributor documents
  Scenario: A contributor reads the guide
    Given CONTRIBUTING.md exists
    When they follow its commands
    Then preflight and spec-lint pass and their commit is signed off
  Scenario: A reporter finds a private channel
    Given SECURITY.md exists
    When they report a vulnerability
    Then no public issue is required first
```

## 18. Verification script (local, no CI)
1. Read each document and confirm links resolve.
2. Run the three inline doc tests.
3. Confirm no CI run or push was made.

## 19. Definition of done
- [ ] RED tests precede GREEN documents; all three tests pass.
- [ ] Preflight and spec-lint green.

## 20. References
`CONVENTIONS.md`, `BUILDING.md`, `LICENSE`, `NOTICE`.
