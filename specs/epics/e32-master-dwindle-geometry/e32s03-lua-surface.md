# e32s03 — Lua surface + docs

## Goal

- `es.dsp.set_tiling_layout("dwindle")` accepted alongside master/equal;
  config key `tiling_layout = "dwindle"` likewise.
- `es.dsp.set_master_orientation("left"|"right"|"top"|"bottom")` plus
  config key `master_orientation`, validated by name, applied per output
  on reload (all outputs, like other dsp layout settings), invalid
  values fail the reload naming the key and change nothing.
- `dwindle_split_ratio` config key (0.1..=1.9, default 1.0) +
  `es.dsp.set_dwindle_split_ratio(x)` setter, validated.
- Docs: README layout section, config.default.lua + config.example.lua
  lines, stale-comment sweep for `set_layout_mode` (already guarded by a
  test at src/lua_state.rs:5550).

## Manual verification (§18)

1. Config with `tiling_layout = "dwindle"` loads; windows dwindle.
2. `master_orientation = "right"` in config, then reload to `"top"` —
   layout re-arranges live on the watching reload.
3. Bad orientation string → reload error banner, previous layout kept.
