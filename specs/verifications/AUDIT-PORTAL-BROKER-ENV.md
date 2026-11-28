# Audit: portal broker environment reconciliation

## Target

- Diff: `49480bf..HEAD` plus working-tree hardening on `fix-portal-broker-env`.
- Churn-ranked hotspot reviewed first: `src/udev.rs` (185 commits/90 days),
  then `src/session_env.rs` (18 commits/90 days). The only new production line
  in `udev.rs` is the call after identity export; `session_env.rs` holds the
  adapter logic.

## Checklist

### Supply Chain & Security

- ✓ No new dependencies; `slopcheck` not applicable.
- ✓ No package tags to check.
- ✓ No real secrets in diff. The literal `SECRET=hunter2` in a test byte string
  is a fixture proving the parser drops unknown keys.
- ✓ OWASP spot-check: no injection, auth change, sensitive-data exposure or
  misconfiguration. `/proc/<pid>/environ` is read only after resolving the
  broker's `MainPID`, and only the four identity keys are retained. No value
  is logged.
- ✓ Security diff scan: no unaddressed HIGH finding.

### Provenance & Metadata

- ✓ No new plan artefacts with missing metadata; the new files are an audit
  record and a verification artifact in `specs/verifications/`.
- ✓ Decisions reference the bug ID and local commits in the bug record.

### Law of Demeter

- ✓ No chains through unrelated objects; collaborators are `Command`, `BTreeMap`
  and local data.

### CONVENTIONS.md Compliance

- ✓ All written output is in `specs/`.
- ✓ No `gh issue create`, no direct GitHub REST calls, no `gh` use in this diff.
- ✓ Lua-only config path untouched.

### Scope

- ✓ Change is limited to the chosen stale-broker remedy.
- ✓ No speculative features; no dynamic backend-unit guessing; no new module.
- ✓ No files outside the stated scope.
- ✓ No reproducible gate failure was found during this work.

### Boy Scout Rule

- ✓ `parse_broker_environ` now derives its allowed key set from
  `SessionIdentity::keys()` instead of duplicating the four names.
- ✓ The two decision keys now live in `IDENTITY_DECISION_KEYS` so the match and
  conflict predicates cannot drift apart.
- ✓ No dead code or commented-out code introduced.

### Types and Safety

- ✓ Rust types used throughout; no unsafe code in production paths.
- ✓ The `unsafe { env::set_var }` calls are confined to tests serialised by
  `SESSION_ENV_LOCK`, each with a SAFETY comment.

### Test Coverage

- ✓ New pure functions have tests: `PortalBrokerEnv::matches_identity`,
  `PortalBrokerEnv::has_conflicting_identity`, `portal_reconcile_action`, and
  `portal_restart_commands`.
- ✓ The opt-out guard is tested through `decide_portal_reconciliation` with an
  injected observer that records whether it was called, so a guard regression
  fails without touching real services.
- ✓ `apply_portal_reconcile_action` takes an injected runner. A test proves the
  three non-`Restart` decisions invoke no command and `Restart` invokes exactly
  two. Production still passes `run_optional`; live behavior remains operator
  UAT.
- ✓ `parse_main_pid` rejects zero, non-numeric and trailing-noise output.
- ✓ Regression tests cover the observed stale values (`Tacit:Hyprland` /
  `wayland-1`), a half-stale snapshot, an identity-free snapshot, and the
  known-good values (`eswm` / `eswm-test`).
- ✓ Tests are fast, isolated, repeatable and do not touch live portal units.

### SOLID and Heuristics

- ✓ Single responsibility: decision, command construction, process reading and
  application are separate functions.
- ✓ Open/closed through the `PortalReconcileAction` enum rather than flags.
- ✓ Dependencies are concrete but local; no global backend registry invented.
- ✓ Chapter 17 heuristics (G, N, C, T): no found violation.

### Refactoring Smells

- ✓ No Mysterious Name, Duplicated Code, Feature Envy, Data Clumps, Primitive
  Obsession, Message Chains or Middle Man introduced. The earlier duplicated
  identity key list was removed in this pass.

### Code Style (CONVENTIONS.md)

- ✓ New functions are 4–20 lines after the parser cleanup.
- ✓ Stepdown rule followed: top-level reconciler reads state, decides, applies.
- ✓ Names are specific; `portal_*` names are grep-unique in this adapter.
- ✓ No new duplication; early returns used in the pure decision.
- ✓ Comments explain why (opt-out, explicit units, secret filtering, broker
  caching) rather than restating code.
- ✓ Documented deviation: `src/session_env.rs` is 810 lines, above the 300-line
  ideal. It was already 564 lines before this fix and keeps its inline test
  module by project convention; splitting it is outside this bug branch.
- ✓ Documented deviation: `cargo fmt --check` is not a project gate and the
  repository is not rustfmt-clean before this change. The changed file follows
  the surrounding hand-formatted style; `git diff --check` is clean.

## Red flags / rationalizations caught

- I nearly marked the pre-existing file-length deviation as not applicable. It
  is a real style miss, but it predates this fix and is recorded above rather
  than hidden.
- I nearly skipped the private parser test on "public interfaces only" grounds.
  It is retained because it is the only way to prove unknown broker env keys,
  including secret-like keys, never enter eswm without a live process.
- Live SDDM proof is intentionally not claimed by the agent; operator-only UAT
  row 11 remains the gate.

## Verdict

PASS. Audit hardening committed with the fix. Independent `request-review` is
recommended by the skill workflow before a merge/push decision.
