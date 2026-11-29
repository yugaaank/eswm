## What changed

<!-- Describe the behavior change and why it is needed. -->

## How it was verified

<!-- Paste the commands you ran and their results. -->

- [ ] `cargo clippy --all-targets`
- [ ] `cargo test`
- [ ] `cargo build`
- [ ] `python3 scripts/spec-lint.py`

## Project checklist

- [ ] Planning or bug spec updated under `specs/` if the change has behavior or product impact
- [ ] Tests added or updated and passing
- [ ] Lua-only configuration preserved; no JSON config path added
- [ ] No source, assets or distinctive implementation copied from Pinnacle, Hyprland or cosmic-comp
- [ ] `Cargo.lock` was not hand-edited
- [ ] Every commit has a DCO sign-off (`git commit -s`)
- [ ] No CI result or push claimed that did not happen

See [CONTRIBUTING.md](../CONTRIBUTING.md) for details.
