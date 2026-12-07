# BUG-2026-12-08-GLASS-PRESET-CROSS-CALL: preset references fail across es.config calls

## Report (operator log, eswm.log 2026-12-07T18:34Z)

```
Failed to load Lua config ~/.config/eswm/config.lua:
runtime error: config key 'glass_layers.rune-bar': unknown glass preset 'liquid'
```

Startup aborted at the `glass_layers` call (and earlier at
`'clear'` before the liquid preset existed).

## Root cause

Preset-reference validation ran inside `validate_config_table`,
which sees only the current `es.config{}` call's `ConfigValues`.
`glass_presets` defined in an earlier call live in
`DecorationConfig` but are invisible to a later call's validation,
so any cross-call reference (the normal way to write a config:
define presets once, reference them from `glass_layers` /
`glass_apps` / `default_preset` in later calls) was rejected.

## Fix

Move reference validation to apply time, against the merged
preset map (existing presets overlaid with this call's), before
any field is written: default_preset, glass_apps, glass_layers,
inherits targets and cycles — sorted-name deterministic errors
naming the offending preset.

## Verify

- `config_glass_presets_cross_call_references` (RED first)
- Existing `config_glass_presets_validates_and_applies` still green
- Operator: config loads clean; check log for
  "Failed to load Lua config" after restart.
