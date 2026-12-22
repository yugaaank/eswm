# Building eswm on Arch

eswm is one Rust binary crate. DRM/libseat is the only runtime backend; there is
no X11 path and no nested Wayland backend.

## Required pkg-config modules

Pkg-config modules: libdrm gbm pixman-1 libinput libseat xkbcommon lua54 pangocairo gdk-pixbuf-2.0

`lua54` is pinned because `mlua-sys` asks pkg-config for `lua54.pc`. It once
hitched a ride as a transitive dependency, and CI caught a bad case of the
missing-lua when that changed.

## Arch packages

Arch packages: base-devel git rust libdrm pixman mesa wayland wayland-protocols libinput libxcursor libxkbcommon pkgconf lua54 seatd python python-yaml pango gdk-pixbuf2

Install them:

```bash
sudo pacman -S --needed base-devel git rust libdrm pixman mesa wayland wayland-protocols libinput libxcursor libxkbcommon pkgconf lua54 seatd python python-yaml pango gdk-pixbuf2
```

`seatd` provides `libseat.pc`; `python` and `python-yaml` run the spec linter.

## Build and check locally

```bash
./scripts/check-build-deps.sh
cargo build --release
cargo clippy --all-targets
cargo test          # 426 tests pass (424 compositor + 2 esctl)
python3 scripts/spec-lint.py
```

The dependency probe only reads pkg-config metadata. A missing module prints a
distro-neutral hint rather than a distro-specific package command.

## Install

Set `DESTDIR` explicitly, then stage the canonical layout:

```bash
DESTDIR=/tmp/eswm-stage ./scripts/install-assets.sh
```

See `docs/session.md` for TTY and SDDM launch steps.
Architecture diagrams: `docs/ARCHITECTURE.md`.
