# Contributing to eswm

Thanks for helping. eswm is a standalone Wayland compositor built to run Tacit;
it is not a Hyprland compatibility layer. Patches should serve that goal.

## Before you start

- Read [README.md](README.md) for the product scope and [BUILDING.md](BUILDING.md)
  for Arch build dependencies.
- Read [CONVENTIONS.md](CONVENTIONS.md) for the rules the project enforces:
  preflight must be green, planning lives in `specs/`, configuration is Lua-only,
  and defects found on a red gate are fixed or logged rather than dismissed.
- For a large change, open an issue first so the approach can be discussed before
  code is written. Use the feature request form.

## Build and verify

```bash
cargo build
cargo clippy --all-targets
cargo test
python3 scripts/spec-lint.py
```

The full local gate is clippy plus tests plus build plus spec-lint. CI runs the
same checks in an Arch container. The current suite has 361 tests; all of them
run without a TTY.

Do not run the DRM backend from inside an existing Wayland or X11 session: it
grabs the VT. Use a spare virtual console. See [docs/session.md](docs/session.md).

## Code and configuration conventions

- Rust 2024, smithay 0.7, wayland-server 0.31, mlua with Lua 5.4.
- DRM/libseat is the only runtime backend.
- Configuration is **Lua-only** at `~/.config/eswm/config.lua`. There is no JSON
  config path and no hardcoded keybinds.
- Tests live inline in `src/*.rs` under `#[cfg(test)] mod tests`; `tests/` holds
  data fixtures only.
- Names are short and grep-unique. eswm is the brand; "easy" means plain names,
  not clever abbreviations.
- Do not copy source, assets or distinctive implementation from Pinnacle,
  Hyprland or cosmic-comp. They are behavioral references only.
- Do not hand-edit `Cargo.lock`; use `cargo add` or `cargo update`.

## Planning and specs

Changes with behavior or product impact are planned in `specs/` before code:
scope, story or bug spec, then TDD tasks with runnable verify commands. If you
are fixing a defect, follow the bug workflow in `CONVENTIONS.md` and record
evidence under `specs/verifications/`.

## Commits and sign-off

Use [Conventional Commits](https://www.conventionalcommits.org/) messages,
for example `fix(wm): restore minimized window on dock click`. Every commit
must carry a Developer Certificate of Origin sign-off:

```bash
git commit -s -m "fix(wm): restore minimized window on dock click"
```

`-s` adds `Signed-off-by: Your Name <you@example.com>`, certifying that you
wrote the patch or otherwise have the right to submit it under the project
license (GPL-3.0-only; see [LICENSE](LICENSE) and [NOTICE](NOTICE)).

## Pull requests

1. Branch from `main` and keep the change focused.
2. Run the full local gate; include the result in the PR description.
3. Fill in the PR template, including which behavior changed and how you tested it.
4. Sign off every commit. A maintainer reviews before merge.
5. Do not push tags or cut releases; versioning is a maintainer decision.

Security bugs must not be filed as public issues. Use the private path in
[SECURITY.md](SECURITY.md).

## Conduct and help

By participating you agree to the [Code of Conduct](CODE_OF_CONDUCT.md).
Questions are welcome in issues; for maintainer policy see
[docs/MAINTAINING.md](docs/MAINTAINING.md).
