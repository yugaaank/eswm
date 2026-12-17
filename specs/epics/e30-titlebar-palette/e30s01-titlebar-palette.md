# e30s01 — Titlebar palette inheritance

## Problem

eswm draws its own titlebars, so they never see the wallpaper palette.
Kit regenerates `~/.local/state/quickshell/kit/user/generated/colors.json`
on every wallpaper change and exports it to GTK (`Kit-Wallpaper` theme +
`gtk-*/kit-palette.css`) and KDE (`Kit-Wallpaper.colors`) in
`~/Projects/kit/scripts/colors/export_app_themes.sh`; GTK/KDE apps
recolour live, eswm titlebars stay on whatever hex config.lua last set
(operator config: flat `(28, 28, 28)`). The operator wants titlebars to
inherit the wallpaper colours like GTK/KDE apps do, in darker shades.

## Design

Opt-in, mirroring `titlebar_inherit_window` (e20s01):

- `src/titlebar_palette.rs` (new): pure derivation + file read.
  - Anchor colour: first present of `surface_container_high`,
    `surfaceContainerHigh`, `surface_container`, `surfaceContainer`,
    `surface`, `background` (snake_case matugen/kit names and the
    camelCase duplicates kit also writes). `#RRGGBB`/`#RGB`/`#AARRGGBB`.
  - Focused = anchor darkened by `focused_darkening` (default 0.70),
    then luminance-capped at 0.32; unfocused = anchor darkened by
    `unfocused_darkening` (default 0.52), luminance-capped at 0.24.
    Dark palettes pass through the caps untouched (kit dark anchor
    `#2A2A27` → focused ≈ `(29,29,27)`, unfocused ≈ `(22,22,20)`);
    light palettes are pulled into dark chrome. Defaults keep
    focused lighter than unfocused (the existing glyph ink logic in
    `glyph::icon_color` keys off the same luminance, so icons stay
    legible on either).
  - `~/` prefix expands from `$HOME`.
- `DecorationConfig` (`src/wm.rs`): `titlebar_palette_path: Option<String>`,
  `titlebar_palette_focused_darkening: f32` (0.70),
  `titlebar_palette_unfocused_darkening: f32` (0.52).
- Lua (`src/lua_state.rs`): `es.config` keys `titlebar_palette_path`
  (string; `""` clears), `titlebar_palette_focused_darkening`,
  `titlebar_palette_unfocused_darkening` (numbers, validated
  0.0..=1.0, named-key errors, nothing applied on failure — the
  existing validate-then-apply contract). DSP setters
  `es.dsp.set_titlebar_palette_path(path)`,
  `es.dsp.set_titlebar_palette_focused_darkening(f)`,
  `es.dsp.set_titlebar_palette_unfocused_darkening(f)`.
- Watcher (`src/main.rs`): rides the e24s01 config-watch tick
  (`poll_config_reload_at`, 500 ms calloop timer in udev.rs) — no new
  timer, no `notify` dependency. State fields track the applied
  (path, darkenings, mtime) signature and a warn-once mtime:
  - First adoption (never applied, or path/darkenings changed):
    read immediately.
  - File mtime change: reuse `config_watch_decision`'s 300 ms quiet
    period (kit truncates-and-rewrites colors.json; a partial read
    keeps the old colours and retries next tick, warned once per
    bad mtime).
  - Missing/unparseable file: keep current colours, warn once.
  - Success: write derived colours into
    `DecorationConfig.titlebar_color_focused/unfocused` (the existing
    fields `apply_decoration_to_wm` syncs to the WM each frame),
    set `redraw_needed`.
- Config reload success path applies the palette synchronously
  before `apply_decoration_to_wm`, so a reload never flashes manual
  colours over palette colours. Startup adopts on the first watcher
  tick (< ~1 s, before user windows open).

## Precedence

Palette path set → palette wins over manual
`titlebar_color_focused/unfocused` setters (the watcher overwrites
them on adoption and on every palette change). No path → today's
behaviour byte-identical. `titlebar_inherit_window` (e20s01 clone)
still paints over the flat fill when enabled; palette colours become
its fallback + glyph-ink source, both already dark by construction.

## Out of scope

- Kit-side changes (no esctl push, no export_app_themes.sh edit):
  eswm watching the same file kit already writes for GTK/KDE is the
  whole mechanism.
- Border colours inheriting (titlebar only, per request).
- Default-on magic path sniffing for non-kit users: the path is
  explicit config, documented with kit's path in README/config docs.

## Operator config

`~/.config/eswm/config.lua` (backed up first, md5-verified, per the
kit-swap precedent): replace the manual `(28,28,28)` titlebar setters
with `es.dsp.set_titlebar_palette_path("~/.local/state/quickshell/kit/user/generated/colors.json")`.
Border setters untouched.

## §18 checks

1. Unit: derivation (anchor chain snake+camel, darken math, luma
   caps on a light palette, focused>unfocused at defaults, invalid
   JSON/missing anchor → None).
2. Unit: Lua config applies path+darkenings; out-of-range/wrong-type
   rejected naming the key, changing nothing; DSP setters likewise.
3. Unit: watcher poll adopts a temp palette file, ignores an
   unchanged mtime, applies a changed file after the quiet period,
   keeps old colours on garbage content.
4. Preflight: `cargo clippy --all-targets && cargo test && cargo build`
   (clippy baseline warnings only).
5. Operator live-DRM UAT: change kit wallpaper → titlebars follow
   within ~1 s, visibly palette-tinted and darker than the app;
   focused lighter than unfocused; glyphs legible; clearing the
   path (`set_titlebar_palette_path("")`) hands the bars back to
   the manual colours (deleting the line alone does not, per the
   reload semantics every config key shares — restart with the
   backup config to fully revert).
