# Review response: portal broker environment reconciliation

## Target

- Branch: `fix-portal-broker-env`.
- Final reviewed range: `49480bf..d537a62`.
- Method: Santa Method dual-blind AND gate, two fresh reviewers per round,
  maximum five rounds. Gate: both reviewers zero must-fix and score ≥ 94%.
- Score formula: `100 × (total_items − must_fix − should_fix) / total_items`.

## Rounds

### Round 1 — `49480bf..0ab7341`

- Reviewer A: 100% (0 must-fix, 0 should-fix, 11 items). Considerations only:
  inverse split-brain with a current broker and stale GTK backend, `Some(scope)`
  not proving export success, no post-restart env recheck, untested `Restart`
  application.
- Reviewer B: 90% (0 must-fix, 1 should-fix, 10 items). Should-fix: the opt-out
  regression test called the production reconciler directly and could restart
  live services if the guard regressed.
- Result: FAIL. Fixed by adding `decide_portal_reconciliation` with an injected
  observer (commit `f825747`) and correcting "successful export" wording in
  `docs/session.md`.
- Disposition of considerations: broker-only predicate is the operator-approved
  scope; `Some(scope)` semantics are documented rather than changed;
  post-restart recheck and post-action return semantics are left to operator UAT.

### Round 2 — `49480bf..f825747`

- Reviewer A: 77.8% (0 must-fix, 2 should-fix, 9 items). Should-fix: empty or
  partial broker snapshots were treated as stale; the audit record overstated
  coverage of the public reconciler and action applier.
- Reviewer B: 88.9% (0 must-fix, 1 should-fix, 9 items). Same audit overstatement;
  considerations on near-synonymous helper names and synchronous `systemctl`
  calls.
- Result: FAIL. Fixed by requiring a contradicting identity key before restart,
  adding `BrokerUnavailable` tests for identity-free snapshots, correcting the
  audit text, renaming the helper to `decide_portal_reconciliation`, and escaping
  the sweep regex (commit `b13c71b`).
- Disposition of considerations: naming resolved; synchronous calls match the
  existing export path and are bounded by normal `systemctl --user` behavior, so
  no new timeout abstraction was added for this bug fix.

### Round 3 — `49480bf..b13c71b`

- Reviewer A: 88.9% (0 must-fix, 1 should-fix, 9 items). Should-fix: the
  `Restart` application branch was untested. Considerations: duplicated decision
  keys and an observer test that could not prove the observer stayed unused.
- Reviewer B: 88.9% (0 must-fix, 1 should-fix, 9 items). Should-fix: the decoy
  observer did not record invocation. Considerations: duplicated decision keys
  and untested `MainPID` parsing.
- Result: FAIL. Fixed by injecting the action runner, recording observer calls,
  moving both decision keys into `IDENTITY_DECISION_KEYS`, adding
  `parse_main_pid` with edge-case tests, and adding two tests (commit `d537a62`).

### Round 4 — `49480bf..d537a62`

- Reviewer A: 100% (0 must-fix, 0 should-fix, 9 files). `no findings`.
- Reviewer B: 100% (0 must-fix, 0 should-fix, 9 files). `no findings`.
- Verify command: PASS for both. `cargo clippy --all-targets` clean;
  `cargo test` 357 passed / 0 failed; `cargo build` clean; `spec-lint: ok (27
  task files, 10 epics)`; YAML/JSON `parse ok`; generalize sweep `PASS`;
  `git diff --check` clean. Tracked tree clean; unrelated untracked comparison
  dirs untouched.
- Result: PASS. AND gate closed at round 4 of 5.

## Evidence boundary

- No live DRM/SDDM session was started or quit by the agent.
- No portal service was restarted by the agent.
- No CI run or CI watch was authorized; `release.ci_verified` remains `false`.
- Nothing was pushed after the operator's earlier "push only" instruction; all
  fix commits remain local on `fix-portal-broker-env`.
- Live SDDM UAT row 11 stays operator-only and is the remaining validation gate.
