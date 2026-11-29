# Maintaining eswm

This is the maintainer-side companion to [CONTRIBUTING.md](../CONTRIBUTING.md).
It records how issues are triaged, how patches are reviewed and merged, and how
releases are handled. Contributors do not need to read it to send a patch.

## Roles and ownership

The repository owner is the default code owner via `.github/CODEOWNERS`, so
GitHub requests a review automatically. Add co-maintainers to CODEOWNERS when
they are ready to review regularly. Keep at least one other person able to
merge so the project does not depend on a single account.

## Triage

1. Security reports go through [SECURITY.md](../SECURITY.md) and are never
   converted into public issues without agreement.
2. For each new issue, confirm it is a real eswm problem rather than a client,
   portal, kernel or display-manager issue. Ask for the commit, log excerpt and
   reproduction steps from the issue form when they are missing.
3. Label by area where labels exist; otherwise answer directly. Close reports
   that cannot be reproduced after a reasonable attempt, with a short reason.
4. Keep product direction in `notes/roadmap.md` and `specs/product/`; do not let
   an issue quietly become a product goal without that written decision.

## Review

A patch is ready to merge when:

- `cargo clippy --all-targets`, `cargo test`, `cargo build` and
  `python3 scripts/spec-lint.py` pass in CI;
- behavior or product changes have a story or bug spec under `specs/` with
  runnable verify commands and evidence under `specs/verifications/`;
- commits use [Conventional Commits](https://www.conventionalcommits.org/) and
  carry a DCO sign-off;
- wire changes to the control or event channels stay additive and keep native
  eswm names;
- no source, assets or distinctive implementation were copied from Pinnacle,
  Hyprland or cosmic-comp;
- the change matches the Lua-only configuration rule and the DRM/libseat-only
  runtime goal.

Review the diff, not the author. Ask for a smaller patch when a change mixes
unrelated fixes. A red gate is fixed or logged, never dismissed as pre-existing.

## Merge and branch protection

Recommended GitHub settings for `main`:

- Require a pull request before merging, with at least one approving review.
- Require status checks to pass: the CI build-and-test job.
- Require branches to be up to date before merging.
- Require signed commits if DCO enforcement is enabled.
- Do not allow force pushes or deletion of `main`.
- Enable the DCO check app if sign-off should be enforced automatically.

These are repository settings, not files in this tree; a maintainer applies
them in the GitHub UI. CODEOWNERS makes the owner the default reviewer.

## Versioning and releases

- The crate version is pre-1.0 (`0.x`). Use a patch bump for fixes and a minor
  bump for new user-visible behavior. Breaking wire or config changes need an
  explicit decision and a note in the changelog.
- Commit messages drive the version expectation; CI decides the real number at
  merge. Do not hand-edit `Cargo.lock` or edit version numbers in specs to "set"
  a release.
- Record every user-visible change under `Unreleased` in
  [CHANGELOG.md](../CHANGELOG.md) before tagging. On release, rename that
  section to the version and date and start a new Unreleased section.
- Check `LICENSE` and `NOTICE` before a release; third-party attribution must
  stay accurate.
- The eswm license is GPL-3.0-only. See [LICENSE](../LICENSE).

## Live testing

The DRM backend grabs the VT. Maintainers and contributors must run live DRM or
SDDM verification from a spare console, never inside an existing Wayland or X11
session. Record operator results as PASS_OPERATOR or explicit N/A; never waive
a failed check.
