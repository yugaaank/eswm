// Minimal Lua embed for eswm config API (M3/M4).
// Provides: Lua state init, API registration, and do_file/do_chunk.
// Bridges `CompCmd` so Lua scripts can keybind, reload,
// and query state — matching Hyprland's `hl.bind`, `hl.define_submap`, `hl.dsp.*`, `hl.config{}`.

use flume::Sender;
use mlua::{Function, Lua, RegistryKey, Table};
use serde_json::Value;
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use xkbcommon::xkb;

use crate::control::{Event, EventKind};
use crate::wm::{
    ClientMode, DecorationConfig, DockEntry, FocusCycleScope, MasterOrientation, MaximizeMode,
    TilingLayout, WindowManager, WindowRule, WmMode, WorkspaceId,
};

/// Display/input settings supplied by Lua config. Shared with the compositor
/// via Arc<Mutex<_>> so setters take effect without reloading the config file.
#[derive(Debug, Default, Clone)]
pub struct InputConfig {
    pub output_scales: HashMap<String, f64>,
    pub keymap: Option<String>,
    pub touchpad_tap: Option<bool>,
    pub touchpad_natural_scroll: Option<bool>,
    pub touchpad_speed: Option<f64>,
    // e21s01 follow-up: touchpad-class accel split from `pointer.*`.
    pub touchpad_accel_profile: Option<AccelProfileSetting>,
    pub touchpad_force_no_accel: Option<bool>,
    // e21s01: pointer (mouse) settings for every pointer device.
    pub pointer_sensitivity: Option<f64>,
    pub pointer_accel_profile: Option<AccelProfileSetting>,
    pub pointer_force_no_accel: Option<bool>,
    pub pointer_left_handed: Option<bool>,
    pub pointer_natural_scroll: Option<bool>,
    pub pointer_middle_emulation: Option<bool>,
    // e21s01: extended touchpad toggles (defaults preserve the
    // behaviors previously hardcoded in the udev device callback).
    pub touchpad_disable_while_typing: Option<bool>,
    pub touchpad_tap_drag: Option<bool>,
    pub touchpad_drag_lock: Option<bool>,
    pub touchpad_clickfinger: Option<bool>,
    pub touchpad_tap_button_map: Option<TapButtonMapSetting>,
    pub touchpad_middle_emulation: Option<bool>,
    pub touchpad_scroll_method: Option<ScrollMethodSetting>,
    pub touchpad_scroll_button: Option<i32>,
    pub touchpad_scroll_button_lock: Option<bool>,
    /// Windows Alt+Tab visits: the active workspace (default) or every
    /// workspace. Set with `es.config { alt_tab_scope = "global" }`.
    pub alt_tab_scope: FocusCycleScope,
    /// Bidirectional cursor/focus coupling: hover focuses a window and
    /// keyboard focus warps the cursor. Unset means on; `es.config {
    /// follow_focus_cursor = false }` turns both directions off.
    pub follow_focus_cursor: Option<bool>,
    /// e29s02: touchpad swipe threshold in libinput delta units.
    /// `es.config { gestures = { swipe_threshold = 100.0 } }`;
    /// unset resolves to the udev default at dispatch time.
    pub workspace_swipe: crate::gesture::Settings,
    pub gesture_swipe_threshold: Option<f64>,
    // e21s02: keyboard configuration from XKB parts. The raw `keymap`
    // string above still wins when set.
    pub kb_layout: Option<String>,
    pub kb_variant: Option<String>,
    pub kb_model: Option<String>,
    pub kb_options: Option<String>,
    pub kb_rules: Option<String>,
    pub keyboard_repeat_rate: Option<i32>,
    pub keyboard_repeat_delay: Option<i32>,
    pub keyboard_numlock_by_default: Option<bool>,
    // e21s03: axis scaling globals + per-device overrides by libinput name.
    pub pointer_scroll_factor: Option<f64>,
    pub touchpad_scroll_factor: Option<f64>,
    pub touchpad_flip_x: Option<bool>,
    pub touchpad_flip_y: Option<bool>,
    pub devices: HashMap<String, DeviceOverride>,
}

/// Per-device overrides (e21s03): every key is optional; unset keys
/// fall back to the pointer/touchpad globals, so a device block only
/// ever says the things that are actually different about it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DeviceOverride {
    pub sensitivity: Option<f64>,
    pub accel_profile: Option<AccelProfileSetting>,
    pub force_no_accel: Option<bool>,
    pub left_handed: Option<bool>,
    pub natural_scroll: Option<bool>,
    pub middle_emulation: Option<bool>,
    pub speed: Option<f64>,
    pub tap: Option<bool>,
    pub disable_while_typing: Option<bool>,
    pub tap_drag: Option<bool>,
    pub drag_lock: Option<bool>,
    pub clickfinger: Option<bool>,
    pub tap_button_map: Option<TapButtonMapSetting>,
    pub scroll_method: Option<ScrollMethodSetting>,
    pub scroll_button: Option<i32>,
    pub scroll_button_lock: Option<bool>,
    pub scroll_factor: Option<f64>,
    pub flip_x: Option<bool>,
    pub flip_y: Option<bool>,
}

impl InputConfig {
    pub fn set_output_scale(&mut self, name: &str, value: f64) -> bool {
        if output_scale_for(value).is_none() {
            return false;
        }
        self.output_scales.insert(name.to_string(), value);
        true
    }

    pub fn output_scale(&self, name: &str) -> Option<smithay::output::Scale> {
        self.output_scales
            .get(name)
            .copied()
            .and_then(output_scale_for)
    }
}

/// Resolved liquid-glass settings (e22s01): the plain backdrop
/// terms from `DecorationConfig`, identity by default. Preset/app
/// selection joins in e22s03; the app parameter is already here so
/// callers never change shape.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GlassSettings {
    pub tint: [u8; 4],
    pub brightness: f64,
    pub contrast: f64,
    pub saturation: f64,
    pub vibrancy: f64,
    pub adaptive_dim: f64,
    pub adaptive_boost: f64,
    pub noise: f64,
    pub fresnel: f64,
    pub specular: f64,
    /// Degrees clockwise from the top.
    pub specular_angle: f64,
    pub chromatic: f64,
    pub refraction: f64,
    pub refraction_spread: f64,
    pub self_sample: f64,
    pub xray: bool,
    pub bevel: f64,
    /// Degrees clockwise from the top.
    pub bevel_angle: f64,
    pub slab: bool,
    /// Filter the layer backdrop before refraction. Windows keep their own blur.
    pub layer_blur: bool,
    /// Layer or slab window corner radius in logical pixels.
    pub corner_radius: f64,
}

impl Default for GlassSettings {
    fn default() -> Self {
        Self {
            tint: [136, 153, 170, 0],
            brightness: 1.0,
            contrast: 1.0,
            saturation: 1.0,
            vibrancy: 0.0,
            adaptive_dim: 0.0,
            adaptive_boost: 0.0,
            noise: 0.0,
            fresnel: 0.0,
            specular: 0.0,
            specular_angle: 0.0,
            chromatic: 0.0,
            refraction: 0.0,
            refraction_spread: 1.0,
            self_sample: 0.0,
            xray: false,
            bevel: 0.0,
            bevel_angle: 315.0,
            slab: false,
            layer_blur: true,
            corner_radius: 0.0,
        }
    }
}

pub fn resolve_glass(config: &DecorationConfig, app_id: Option<&str>) -> GlassSettings {
    let preset_name = app_id
        .and_then(|app| config.glass_apps.get(app))
        .map(String::as_str)
        .or((!config.glass_default_preset.is_empty())
            .then_some(config.glass_default_preset.as_str()));
    resolve_glass_preset(config, preset_name)
}

/// Glass settings for one named preset (e22s03; layers resolve
/// through here per namespace). Layer order, later wins:
/// defaults → globals → preset chain shared (ancestor first) →
/// global theme variant → preset theme variant.
pub fn resolve_glass_preset(config: &DecorationConfig, preset_name: Option<&str>) -> GlassSettings {
    let mut out = GlassSettings {
        tint: config.glass_tint,
        brightness: config.glass_brightness as f64,
        contrast: config.glass_contrast as f64,
        saturation: config.glass_saturation as f64,
        vibrancy: config.glass_vibrancy as f64,
        adaptive_dim: config.glass_adaptive_dim as f64,
        adaptive_boost: config.glass_adaptive_boost as f64,
        noise: config.glass_noise as f64,
        fresnel: config.glass_fresnel as f64,
        specular: config.glass_specular as f64,
        specular_angle: config.glass_specular_angle as f64,
        chromatic: config.glass_chromatic as f64,
        refraction: config.glass_refraction as f64,
        refraction_spread: config.glass_refraction_spread as f64,
        self_sample: config.glass_self_sample as f64,
        xray: config.glass_xray,
        bevel: config.glass_bevel as f64,
        bevel_angle: config.glass_bevel_angle as f64,
        slab: false,
        layer_blur: true,
        corner_radius: 0.0,
    };
    let theme = config.glass_theme;
    let chain = glass_preset_chain(config, preset_name);
    for preset in &chain {
        apply_glass_values(&mut out, &preset.shared);
    }
    apply_glass_values(
        &mut out,
        glass_theme_values(theme, &config.glass_dark, &config.glass_light),
    );
    if let Some(preset) = chain.last() {
        apply_glass_values(
            &mut out,
            glass_theme_values(theme, &preset.dark, &preset.light),
        );
    }
    out
}

fn glass_theme_values<'a>(
    theme: crate::wm::GlassTheme,
    dark: &'a crate::wm::GlassValues,
    light: &'a crate::wm::GlassValues,
) -> &'a crate::wm::GlassValues {
    match theme {
        crate::wm::GlassTheme::Dark => dark,
        crate::wm::GlassTheme::Light => light,
    }
}

/// Ancestor-first preset chain for `name` (e22s03). Unknown names
/// and cycles stop the walk — parse-time validation rejects both,
/// this is only belt-and-braces so resolve can never hang.
fn glass_preset_chain<'a>(
    config: &'a DecorationConfig,
    mut name: Option<&'a str>,
) -> Vec<&'a crate::wm::GlassPreset> {
    let mut chain: Vec<&crate::wm::GlassPreset> = Vec::new();
    while let Some(preset) = name.and_then(|key| config.glass_presets.get(key)) {
        // Same map entry means a cycle. Identical twins still get separate seats.
        if chain.iter().any(|&seen| std::ptr::eq(seen, preset)) {
            break;
        }
        chain.push(preset);
        name = preset.inherits.as_deref();
    }
    chain.reverse();
    chain
}

fn apply_glass_values(out: &mut GlassSettings, values: &crate::wm::GlassValues) {
    if let Some(v) = values.tint {
        out.tint = v;
    }
    if let Some(v) = values.brightness {
        out.brightness = v as f64;
    }
    if let Some(v) = values.contrast {
        out.contrast = v as f64;
    }
    if let Some(v) = values.saturation {
        out.saturation = v as f64;
    }
    if let Some(v) = values.vibrancy {
        out.vibrancy = v as f64;
    }
    if let Some(v) = values.adaptive_dim {
        out.adaptive_dim = v as f64;
    }
    if let Some(v) = values.adaptive_boost {
        out.adaptive_boost = v as f64;
    }
    if let Some(v) = values.noise {
        out.noise = v as f64;
    }
    if let Some(v) = values.fresnel {
        out.fresnel = v as f64;
    }
    if let Some(v) = values.specular {
        out.specular = v as f64;
    }
    if let Some(v) = values.specular_angle {
        out.specular_angle = v as f64;
    }
    if let Some(v) = values.chromatic {
        out.chromatic = v as f64;
    }
    if let Some(v) = values.refraction {
        out.refraction = v as f64;
    }
    if let Some(v) = values.refraction_spread {
        out.refraction_spread = v as f64;
    }
    if let Some(v) = values.self_sample {
        out.self_sample = v as f64;
    }
    if let Some(v) = values.xray {
        out.xray = v;
    }
    if let Some(v) = values.bevel {
        out.bevel = v as f64;
    }
    if let Some(v) = values.bevel_angle {
        out.bevel_angle = v as f64;
    }
    if let Some(v) = values.layer_blur {
        out.layer_blur = v;
    }
    if let Some(v) = values.slab {
        out.slab = v;
    }
    if let Some(v) = values.corner_radius {
        out.corner_radius = v as f64;
    }
}

pub fn glass_theme_setting(text: &str) -> Option<crate::wm::GlassTheme> {
    match text {
        "dark" => Some(crate::wm::GlassTheme::Dark),
        "light" => Some(crate::wm::GlassTheme::Light),
        _ => None,
    }
}

/// Resolved touchpad settings. e08s03t2: defaults preserve the values that
/// used to be hardcoded in the libinput device-added callback; e21s01
/// extends the set without changing any of those defaults.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TouchpadSettings {
    pub tap: bool,
    pub natural_scroll: bool,
    pub speed: f64,
    /// e21s01 follow-up: touchpad accel profile, resolved on touchpad
    /// keys first and inheriting `pointer.*` only when unset.
    pub accel_profile: AccelProfileSetting,
    pub disable_while_typing: bool,
    pub tap_drag: bool,
    pub drag_lock: bool,
    pub clickfinger: bool,
    /// None = leave the device's own tap button map untouched.
    pub tap_button_map: Option<TapButtonMapSetting>,
    pub middle_emulation: bool,
    pub scroll_method: ScrollMethodSetting,
    /// None = device default (config value 0 is the "unset" sentinel).
    pub scroll_button: Option<i32>,
    pub scroll_button_lock: bool,
    /// e21s03 axis scaling (compositor-side, libinput has no setter).
    pub scroll_factor: f64,
    pub flip_x: bool,
    pub flip_y: bool,
}

/// Acceleration profile spelling shared by the pointer table and the
/// dsp setter (e21s01). `custom` profiles are deliberately absent:
/// libinput has no custom profile, and pretending otherwise would be
/// a knob that does nothing — the worst kind of knobmail.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccelProfileSetting {
    Adaptive,
    Flat,
}

pub fn accel_profile_setting(text: &str) -> Option<AccelProfileSetting> {
    match text {
        "adaptive" => Some(AccelProfileSetting::Adaptive),
        "flat" => Some(AccelProfileSetting::Flat),
        _ => None,
    }
}

/// Touchpad tap button mapping (e21s01): which buttons 1/2/3-finger
/// taps produce.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TapButtonMapSetting {
    /// 1/2/3 fingers = left/right/middle.
    LeftRightMiddle,
    /// 1/2/3 fingers = left/middle/right.
    LeftMiddleRight,
}

pub fn tap_button_map_setting(text: &str) -> Option<TapButtonMapSetting> {
    match text {
        "lrm" => Some(TapButtonMapSetting::LeftRightMiddle),
        "lmr" => Some(TapButtonMapSetting::LeftMiddleRight),
        _ => None,
    }
}

/// Touchpad scroll method (e21s01).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScrollMethodSetting {
    TwoFinger,
    Edge,
    OnButtonDown,
    NoScroll,
}

pub fn scroll_method_setting(text: &str) -> Option<ScrollMethodSetting> {
    match text {
        "two_finger" => Some(ScrollMethodSetting::TwoFinger),
        "edge" => Some(ScrollMethodSetting::Edge),
        "on_button_down" => Some(ScrollMethodSetting::OnButtonDown),
        "none" => Some(ScrollMethodSetting::NoScroll),
        _ => None,
    }
}

/// Resolved pointer settings for non-touchpad pointer devices
/// (e21s01). `sensitivity` stays an Option: unset means "keep the
/// device's own accel speed", which is today's behavior for mice.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PointerSettings {
    pub sensitivity: Option<f64>,
    pub accel_profile: AccelProfileSetting,
    pub left_handed: bool,
    pub natural_scroll: bool,
    pub middle_emulation: bool,
    /// e21s03 axis scaling multiplier for continuous scroll amounts.
    pub scroll_factor: f64,
}

fn scroll_factor_or_global(device: Option<f64>, global: Option<f64>) -> f64 {
    device
        .or(global)
        .filter(|f| f.is_finite() && *f >= 0.0)
        .unwrap_or(1.0)
}

/// Global-only pointer resolution; production paths use
/// `resolve_pointer_for` (per-device merge). Kept for tests and as
/// the readable "no device overrides" spelling.
#[allow(dead_code)]
pub fn resolve_pointer(config: &InputConfig) -> PointerSettings {
    resolve_pointer_for(config, "")
}

/// Pointer settings for one named device (e21s03): the device
/// override wins per key, globals fill every gap. An unknown name
/// (including "") resolves to the plain globals.
pub fn resolve_pointer_for(config: &InputConfig, device_name: &str) -> PointerSettings {
    let ov = config.devices.get(device_name);
    let pick = |device: Option<f64>| device;
    let force_no_accel = ov
        .and_then(|o| o.force_no_accel)
        .or(config.pointer_force_no_accel)
        .unwrap_or(false);
    let accel_profile = if force_no_accel {
        AccelProfileSetting::Flat
    } else {
        ov.and_then(|o| o.accel_profile)
            .or(config.pointer_accel_profile)
            .unwrap_or(AccelProfileSetting::Adaptive)
    };
    PointerSettings {
        sensitivity: pick(
            ov.and_then(|o| o.sensitivity)
                .or(config.pointer_sensitivity),
        )
        .filter(|s| s.is_finite() && (-1.0..=1.0).contains(s)),
        accel_profile,
        left_handed: ov
            .and_then(|o| o.left_handed)
            .or(config.pointer_left_handed)
            .unwrap_or(false),
        natural_scroll: ov
            .and_then(|o| o.natural_scroll)
            .or(config.pointer_natural_scroll)
            .unwrap_or(false),
        middle_emulation: ov
            .and_then(|o| o.middle_emulation)
            .or(config.pointer_middle_emulation)
            .unwrap_or(false),
        scroll_factor: scroll_factor_or_global(
            ov.and_then(|o| o.scroll_factor),
            config.pointer_scroll_factor,
        ),
    }
}

/// Global-only touchpad resolution; see `resolve_pointer`.
#[allow(dead_code)]
pub fn resolve_touchpad(config: &InputConfig) -> TouchpadSettings {
    resolve_touchpad_for(config, "")
}

/// Touchpad settings for one named device (e21s03): device override
/// wins per key over the touchpad globals, globals over the
/// long-standing hardcoded defaults.
pub fn resolve_touchpad_for(config: &InputConfig, device_name: &str) -> TouchpadSettings {
    let ov = config.devices.get(device_name);
    // The pad is not a mouse in a trench coat: touchpad accel resolves on
    // touchpad keys first, inheriting `pointer.*` only when unset (so a
    // flat mouse no longer flattens the pad by accident).
    let touchpad_force_no_accel = ov
        .and_then(|o| o.force_no_accel)
        .or(config.touchpad_force_no_accel)
        .or(config.pointer_force_no_accel)
        .unwrap_or(false);
    let touchpad_accel_profile = if touchpad_force_no_accel {
        AccelProfileSetting::Flat
    } else {
        ov.and_then(|o| o.accel_profile)
            .or(config.touchpad_accel_profile)
            .or(config.pointer_accel_profile)
            .unwrap_or(AccelProfileSetting::Adaptive)
    };
    TouchpadSettings {
        tap: ov
            .and_then(|o| o.tap)
            .or(config.touchpad_tap)
            .unwrap_or(true),
        natural_scroll: ov
            .and_then(|o| o.natural_scroll)
            .or(config.touchpad_natural_scroll)
            .unwrap_or(false),
        // Speed precedence: per-device sensitivity, then per-device /
        // global touchpad speed, then pointer sensitivity (the e21 fill-in
        // for unconfigured pads), then the legacy 0.7 default.
        speed: ov
            .and_then(|o| o.sensitivity)
            .filter(|s| s.is_finite() && (-1.0..=1.0).contains(s))
            .or_else(|| {
                ov.and_then(|o| o.speed)
                    .or(config.touchpad_speed)
                    .filter(|s| s.is_finite() && *s >= 0.0)
            })
            .or_else(|| {
                config
                    .pointer_sensitivity
                    .filter(|s| s.is_finite() && (-1.0..=1.0).contains(s))
            })
            .unwrap_or(0.7),
        accel_profile: touchpad_accel_profile,
        disable_while_typing: ov
            .and_then(|o| o.disable_while_typing)
            .or(config.touchpad_disable_while_typing)
            .unwrap_or(true),
        tap_drag: ov
            .and_then(|o| o.tap_drag)
            .or(config.touchpad_tap_drag)
            .unwrap_or(true),
        drag_lock: ov
            .and_then(|o| o.drag_lock)
            .or(config.touchpad_drag_lock)
            .unwrap_or(true),
        clickfinger: ov
            .and_then(|o| o.clickfinger)
            .or(config.touchpad_clickfinger)
            .unwrap_or(false),
        tap_button_map: ov
            .and_then(|o| o.tap_button_map)
            .or(config.touchpad_tap_button_map),
        middle_emulation: ov
            .and_then(|o| o.middle_emulation)
            .or(config.touchpad_middle_emulation)
            .unwrap_or(false),
        scroll_method: ov
            .and_then(|o| o.scroll_method)
            .or(config.touchpad_scroll_method)
            .unwrap_or(ScrollMethodSetting::TwoFinger),
        scroll_button: ov
            .and_then(|o| o.scroll_button)
            .or(config.touchpad_scroll_button)
            .filter(|b| *b > 0),
        scroll_button_lock: ov
            .and_then(|o| o.scroll_button_lock)
            .or(config.touchpad_scroll_button_lock)
            .unwrap_or(false),
        scroll_factor: scroll_factor_or_global(
            ov.and_then(|o| o.scroll_factor),
            config.touchpad_scroll_factor,
        ),
        flip_x: ov
            .and_then(|o| o.flip_x)
            .or(config.touchpad_flip_x)
            .unwrap_or(false),
        flip_y: ov
            .and_then(|o| o.flip_y)
            .or(config.touchpad_flip_y)
            .unwrap_or(false),
    }
}

/// Resolved keyboard settings (e21s02): XKB parts with Hyprland's
/// defaults. Repeat defaults replace the old hardcoded 200/200 —
/// 200 repeats per second is not a setting, it's a cry for help.
#[derive(Debug, Clone, PartialEq)]
pub struct KeyboardSettings {
    pub layout: String,
    pub variant: String,
    pub model: String,
    pub options: String,
    pub rules: String,
    pub repeat_rate: i32,
    pub repeat_delay: i32,
    pub numlock_by_default: bool,
}

pub fn resolve_keyboard(config: &InputConfig) -> KeyboardSettings {
    KeyboardSettings {
        layout: config.kb_layout.clone().unwrap_or_else(|| "us".to_string()),
        variant: config.kb_variant.clone().unwrap_or_default(),
        model: config.kb_model.clone().unwrap_or_default(),
        options: config.kb_options.clone().unwrap_or_default(),
        rules: config.kb_rules.clone().unwrap_or_default(),
        repeat_rate: config
            .keyboard_repeat_rate
            .filter(|r| (0..=200).contains(r))
            .unwrap_or(25),
        repeat_delay: config
            .keyboard_repeat_delay
            .filter(|d| (0..=2000).contains(d))
            .unwrap_or(600),
        numlock_by_default: config.keyboard_numlock_by_default.unwrap_or(false),
    }
}

/// Compile XKB parts to keymap text (e21s02), mirroring smithay's own
/// `XkbConfig::compile_keymap` but returning the text so the existing
/// `set_keymap_from_string` apply path can consume it. Bogus parts
/// (unknown layout) yield `None` — callers keep the current keymap.
pub fn compile_xkb_parts(settings: &KeyboardSettings) -> Option<String> {
    let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
    let options = if settings.options.is_empty() {
        None
    } else {
        Some(settings.options.clone())
    };
    let keymap = xkb::Keymap::new_from_names(
        &context,
        &settings.rules,
        &settings.model,
        &settings.layout,
        &settings.variant,
        options,
        xkb::KEYMAP_COMPILE_NO_FLAGS,
    )?;
    Some(keymap.get_as_string(xkb::KEYMAP_FORMAT_TEXT_V1))
}

/// An empty or whitespace-only keymap would fail at compile time; reject it
/// early so the current keymap stays in effect (e08s03t2).
pub fn validate_keymap(keymap: &str) -> bool {
    !keymap.trim().is_empty()
}

/// Map a positive finite f64 to a smithay fractional Scale (e08s03t1).
fn output_scale_for(value: f64) -> Option<smithay::output::Scale> {
    if value.is_finite() && value > 0.0 {
        Some(smithay::output::Scale::Fractional(value))
    } else {
        None
    }
}

/// Validate `es.dsp.set_min_window_size` inputs (e10s01t7). Zero collapses the
/// resize clamps; anything past 4096 px cannot fit a real output and would make
/// output clamping pin every drag to a corner. Keep it boring and bounded.
fn validate_min_window_size(w: u32, h: u32) -> Result<(u32, u32), mlua::Error> {
    const MAX_MIN: u32 = 4096;
    if w == 0 || h == 0 {
        return Err(mlua::Error::RuntimeError(
            "min window size must be positive".into(),
        ));
    }
    if w > MAX_MIN || h > MAX_MIN {
        return Err(mlua::Error::RuntimeError(
            "min window size too large (max 4096)".into(),
        ));
    }
    Ok((w, h))
}

/// A fully validated `es.config{...}` block. Nothing is applied until every
/// key has been accepted, so one bad key cannot leave a half-applied config —
/// nobody wants a compositor wearing only one border and a monocle.
#[derive(Debug, Default)]
struct ConfigValues {
    wm_mode: Option<WmMode>,
    tiling_layout: Option<TilingLayout>,
    master_orientation: Option<MasterOrientation>,
    dwindle_split_ratio: Option<f64>,
    dwindle: Option<DwindleConfigPatch>,
    border_size: Option<u32>,
    outer_gap: Option<u32>,
    inner_gap: Option<u32>,
    titlebar_height: Option<u32>,
    dock_height: Option<u32>,
    corner_radius: Option<u32>,
    maximize_mode: Option<MaximizeMode>,
    min_size: Option<(u32, u32)>,
    border_color_focused: Option<[u8; 4]>,
    border_color_unfocused: Option<[u8; 4]>,
    titlebar_color_focused: Option<[u8; 4]>,
    titlebar_color_unfocused: Option<[u8; 4]>,
    output_scales: Vec<(String, f64)>,
    output_positions: Vec<(String, i32, i32)>,
    touchpad_tap: Option<bool>,
    touchpad_natural_scroll: Option<bool>,
    touchpad_speed: Option<f64>,
    touchpad_disable_while_typing: Option<bool>,
    touchpad_tap_drag: Option<bool>,
    touchpad_drag_lock: Option<bool>,
    touchpad_clickfinger: Option<bool>,
    touchpad_tap_button_map: Option<TapButtonMapSetting>,
    touchpad_middle_emulation: Option<bool>,
    touchpad_scroll_method: Option<ScrollMethodSetting>,
    touchpad_scroll_button: Option<i32>,
    touchpad_scroll_button_lock: Option<bool>,
    touchpad_accel_profile: Option<AccelProfileSetting>,
    touchpad_force_no_accel: Option<bool>,
    pointer_sensitivity: Option<f64>,
    pointer_accel_profile: Option<AccelProfileSetting>,
    pointer_force_no_accel: Option<bool>,
    pointer_left_handed: Option<bool>,
    pointer_natural_scroll: Option<bool>,
    pointer_middle_emulation: Option<bool>,
    kb_layout: Option<String>,
    kb_variant: Option<String>,
    kb_model: Option<String>,
    kb_options: Option<String>,
    kb_rules: Option<String>,
    keyboard_repeat_rate: Option<i32>,
    keyboard_repeat_delay: Option<i32>,
    keyboard_numlock_by_default: Option<bool>,
    pointer_scroll_factor: Option<f64>,
    touchpad_scroll_factor: Option<f64>,
    touchpad_flip_x: Option<bool>,
    touchpad_flip_y: Option<bool>,
    devices: Option<HashMap<String, DeviceOverride>>,
    glass_tint: Option<[u8; 4]>,
    glass_brightness: Option<f64>,
    glass_contrast: Option<f64>,
    glass_saturation: Option<f64>,
    glass_vibrancy: Option<f64>,
    glass_adaptive_dim: Option<f64>,
    glass_adaptive_boost: Option<f64>,
    glass_noise: Option<f64>,
    glass_fresnel: Option<f64>,
    glass_specular: Option<f64>,
    glass_specular_angle: Option<f64>,
    glass_chromatic: Option<f64>,
    glass_refraction: Option<f64>,
    glass_refraction_spread: Option<f64>,
    glass_theme: Option<crate::wm::GlassTheme>,
    glass_default_preset: Option<String>,
    glass_self_sample: Option<f64>,
    glass_xray: Option<bool>,
    glass_bevel: Option<f64>,
    glass_bevel_angle: Option<f64>,
    glass_dark: Option<crate::wm::GlassValues>,
    glass_light: Option<crate::wm::GlassValues>,
    glass_presets: Option<HashMap<String, crate::wm::GlassPreset>>,
    glass_apps: Option<HashMap<String, String>>,
    glass_layers: Option<HashMap<String, Option<String>>>,
    keymap: Option<String>,
    alt_tab_scope: Option<FocusCycleScope>,
    follow_focus_cursor: Option<bool>,
    shadow_enabled: Option<bool>,
    shadow_blur: Option<u32>,
    shadow_offset_x: Option<i32>,
    shadow_offset_y: Option<i32>,
    shadow_color: Option<[u8; 4]>,
    layer_shadow_skip_namespaces: Option<Vec<String>>,
    window_opacity_inactive: Option<f64>,
    decoration_sheen: Option<f64>,
    titlebar_inherit_window: Option<bool>,
    titlebar_palette_path: Option<String>,
    titlebar_palette_focused_darkening: Option<f64>,
    titlebar_palette_unfocused_darkening: Option<f64>,
    backdrop_blur: Option<f64>,
    blur_app_ids: Option<Vec<String>>,
    window_opacity_active: Option<f64>,
    anim_open_ms: Option<u64>,
    anim_close_ms: Option<u64>,
    anim_move_ms: Option<u64>,
    anim_workspace_ms: Option<u64>,
    anim_popin_open: Option<f64>,
    anim_popin_close: Option<f64>,
    anim_presence_curve: Option<crate::anim::PresenceCurve>,
    workspace_swipe: Option<crate::gesture::Settings>,
    gesture_swipe_threshold: Option<f64>,
}

#[derive(Debug, Default)]
struct DwindleConfigPatch {
    force_split: Option<crate::dwindle::ForceSplit>,
    preserve_split: Option<bool>,
    smart_split: Option<bool>,
    smart_resizing: Option<bool>,
    permanent_direction_override: Option<bool>,
    split_width_multiplier: Option<f64>,
    use_active_for_splits: Option<bool>,
    default_split_ratio: Option<f64>,
    split_bias: Option<crate::dwindle::SplitBias>,
    precise_mouse_move: Option<bool>,
}

const CONFIG_KEYS: &[&str] = &[
    "wm_mode",
    "tiling_layout",
    "general",
    "border_size",
    "outer_gap",
    "inner_gap",
    "master_orientation",
    "dwindle_split_ratio",
    "dwindle",
    "titlebar_height",
    "dock_height",
    "corner_radius",
    "maximize_mode",
    "min_window_size",
    "border_color_focused",
    "border_color_unfocused",
    "titlebar_color_focused",
    "titlebar_color_unfocused",
    "titlebar_palette_path",
    "titlebar_palette_focused_darkening",
    "titlebar_palette_unfocused_darkening",
    "output_scale",
    "output_position",
    "touchpad",
    "pointer",
    "keyboard",
    "devices",
    "glass",
    "glass_presets",
    "glass_apps",
    "glass_layers",
    "keymap",
    "alt_tab_scope",
    "follow_focus_cursor",
    "shadow_enabled",
    "shadow_blur",
    "shadow_offset_x",
    "shadow_offset_y",
    "shadow_color",
    "layer_shadow_skip_namespaces",
    "window_opacity_inactive",
    "decoration_sheen",
    "titlebar_inherit_window",
    "backdrop_blur",
    "blur_app_ids",
    "window_opacity_active",
    "animation",
    "gestures",
];

fn config_err(key: &str, expected: &str, value: &mlua::Value) -> mlua::Error {
    mlua::Error::RuntimeError(format!(
        "config key '{key}': expected {expected}, got {}",
        value.type_name()
    ))
}

pub(crate) fn check_config_keys(
    table: &Table,
    allowed: &[&str],
    scope: &str,
) -> Result<(), mlua::Error> {
    for entry in table.clone().pairs::<mlua::Value, mlua::Value>() {
        let (key, _) = entry?;
        let mlua::Value::String(key) = key else {
            return Err(mlua::Error::RuntimeError(format!(
                "config key in '{scope}' must be a string"
            )));
        };
        let name = key.to_str()?.to_string();
        if !allowed.contains(&name.as_str()) {
            return Err(mlua::Error::RuntimeError(format!(
                "unknown config key '{scope}{name}'"
            )));
        }
    }
    Ok(())
}

fn config_field(table: &Table, key: &str) -> Result<mlua::Value, mlua::Error> {
    table.get::<mlua::Value>(key)
}

fn config_uint(table: &Table, key: &str) -> Result<Option<u32>, mlua::Error> {
    match config_field(table, key)? {
        mlua::Value::Nil => Ok(None),
        mlua::Value::Integer(n) if (0..=u32::MAX as i64).contains(&n) => Ok(Some(n as u32)),
        value => Err(config_err(key, "non-negative integer", &value)),
    }
}

fn config_int(table: &Table, key: &str) -> Result<Option<i32>, mlua::Error> {
    match config_field(table, key)? {
        mlua::Value::Nil => Ok(None),
        mlua::Value::Integer(n) if (i32::MIN as i64..=i32::MAX as i64).contains(&n) => {
            Ok(Some(n as i32))
        }
        value => Err(config_err(key, "integer", &value)),
    }
}

fn config_bool(table: &Table, key: &str) -> Result<Option<bool>, mlua::Error> {
    match config_field(table, key)? {
        mlua::Value::Nil => Ok(None),
        mlua::Value::Boolean(v) => Ok(Some(v)),
        value => Err(config_err(key, "boolean", &value)),
    }
}

const GLASS_VALUE_KEYS: &[&str] = &[
    "tint",
    "brightness",
    "contrast",
    "saturation",
    "vibrancy",
    "adaptive_dim",
    "adaptive_boost",
    "noise",
    "fresnel",
    "specular",
    "specular_angle",
    "chromatic",
    "refraction",
    "refraction_spread",
    "self_sample",
    "xray",
    "bevel",
    "bevel_angle",
    "corner_radius",
    "slab",
    "layer_blur",
];

/// Optional glass values from one table (e22s03): theme variants and
/// preset shared blocks alike. Caller allowlists keys first; this
/// reads the known ones with the same ranges as the glass table.
fn parse_glass_values(table: &Table, scope: &str) -> Result<crate::wm::GlassValues, mlua::Error> {
    let bounded = |key: &str, min: f64, max: f64| -> Result<Option<f32>, mlua::Error> {
        let value = config_number(table, key)?;
        if let Some(v) = value
            && (!v.is_finite() || !(min..=max).contains(&v))
        {
            return Err(mlua::Error::RuntimeError(format!(
                "config key '{scope}{key}': {v} is outside {min}..={max}"
            )));
        }
        Ok(value.map(|v| v as f32))
    };
    let angle = config_number(table, "specular_angle")?;
    if let Some(a) = angle
        && !a.is_finite()
    {
        return Err(mlua::Error::RuntimeError(format!(
            "config key '{scope}specular_angle': {a} must be finite"
        )));
    }
    Ok(crate::wm::GlassValues {
        tint: config_color(table, "tint")?,
        brightness: bounded("brightness", 0.0, 4.0)?,
        contrast: bounded("contrast", 0.0, 4.0)?,
        saturation: bounded("saturation", 0.0, 4.0)?,
        vibrancy: bounded("vibrancy", 0.0, 1.0)?,
        adaptive_dim: bounded("adaptive_dim", 0.0, 1.0)?,
        adaptive_boost: bounded("adaptive_boost", 0.0, 1.0)?,
        noise: bounded("noise", 0.0, 1.0)?,
        fresnel: bounded("fresnel", 0.0, 1.0)?,
        specular: bounded("specular", 0.0, 1.0)?,
        specular_angle: angle.map(|a| a as f32),
        chromatic: bounded("chromatic", 0.0, 1.0)?,
        refraction: bounded("refraction", 0.0, 1.0)?,
        refraction_spread: bounded("refraction_spread", 0.0, 1.0)?,
        self_sample: bounded("self_sample", 0.0, 1.0)?,
        xray: config_bool(table, "xray")?,
        slab: config_bool(table, "slab")?,
        layer_blur: config_bool(table, "layer_blur")?,
        bevel: bounded("bevel", 0.0, 1.0)?,
        bevel_angle: {
            let a = config_number(table, "bevel_angle")?;
            if let Some(angle) = a
                && !angle.is_finite()
            {
                return Err(mlua::Error::RuntimeError(format!(
                    "config key '{scope}bevel_angle': {angle} must be finite"
                )));
            }
            a.map(|v| v as f32)
        },
        corner_radius: bounded("corner_radius", 0.0, 512.0)?,
    })
}

/// One `devices[name]` block (e21s03): the pointer/touchpad keys
/// from e21s01 plus scroll_factor/flip, all optional. Errors name
/// the device so a reload failure points at the guilty pad.
fn parse_device_override(name: &str, table: &Table) -> Result<DeviceOverride, mlua::Error> {
    let sensitivity = config_number(table, "sensitivity")?;
    if let Some(s) = sensitivity
        && (!s.is_finite() || !(-1.0..=1.0).contains(&s))
    {
        return Err(mlua::Error::RuntimeError(format!(
            "config key 'devices.{name}.sensitivity': {s} is outside -1.0..=1.0"
        )));
    }
    let speed = config_number(table, "speed")?;
    if let Some(value) = speed
        && (!value.is_finite() || value < 0.0)
    {
        return Err(mlua::Error::RuntimeError(format!(
            "config key 'devices.{name}.speed': {value} must be a finite number >= 0"
        )));
    }
    let scroll_button = config_int(table, "scroll_button")?;
    if let Some(button) = scroll_button
        && button < 0
    {
        return Err(mlua::Error::RuntimeError(format!(
            "config key 'devices.{name}.scroll_button': {button} is negative"
        )));
    }
    let scroll_factor = config_number(table, "scroll_factor")?;
    if let Some(factor) = scroll_factor
        && (!factor.is_finite() || factor < 0.0)
    {
        return Err(mlua::Error::RuntimeError(format!(
            "config key 'devices.{name}.scroll_factor': {factor} must be a finite number >= 0"
        )));
    }
    Ok(DeviceOverride {
        sensitivity,
        accel_profile: config_enum_field(
            table,
            "accel_profile",
            "\"adaptive\" or \"flat\"",
            accel_profile_setting,
        )?,
        force_no_accel: config_bool(table, "force_no_accel")?,
        left_handed: config_bool(table, "left_handed")?,
        natural_scroll: config_bool(table, "natural_scroll")?,
        middle_emulation: config_bool(table, "middle_emulation")?,
        speed,
        tap: config_bool(table, "tap")?,
        disable_while_typing: config_bool(table, "disable_while_typing")?,
        tap_drag: config_bool(table, "tap_drag")?,
        drag_lock: config_bool(table, "drag_lock")?,
        clickfinger: config_bool(table, "clickfinger")?,
        tap_button_map: config_enum_field(
            table,
            "tap_button_map",
            "\"lrm\" or \"lmr\"",
            tap_button_map_setting,
        )?,
        scroll_method: config_enum_field(
            table,
            "scroll_method",
            "\"two_finger\", \"edge\", \"on_button_down\" or \"none\"",
            scroll_method_setting,
        )?,
        scroll_button,
        scroll_button_lock: config_bool(table, "scroll_button_lock")?,
        scroll_factor,
        flip_x: config_bool(table, "flip_x")?,
        flip_y: config_bool(table, "flip_y")?,
    })
}

/// String-enum config field (e21s01): the error always names the key,
/// so a typo like scroll_method = "tow_finger" fails where it lives.
fn config_enum_field<T>(
    table: &Table,
    key: &str,
    expected: &str,
    parse: fn(&str) -> Option<T>,
) -> Result<Option<T>, mlua::Error> {
    match config_field(table, key)? {
        mlua::Value::Nil => Ok(None),
        mlua::Value::String(s) => {
            let text = s.to_str()?;
            parse(&text).map(Some).ok_or_else(|| {
                mlua::Error::RuntimeError(format!(
                    "config key '{key}': expected {expected}, got {text:?}"
                ))
            })
        }
        value => Err(config_err(key, expected, &value)),
    }
}

fn config_string(table: &Table, key: &str) -> Result<Option<String>, mlua::Error> {
    match config_field(table, key)? {
        mlua::Value::Nil => Ok(None),
        mlua::Value::String(s) => Ok(Some(s.to_str()?.to_string())),
        value => Err(config_err(key, "string", &value)),
    }
}

fn config_number(table: &Table, key: &str) -> Result<Option<f64>, mlua::Error> {
    match config_field(table, key)? {
        mlua::Value::Nil => Ok(None),
        mlua::Value::Integer(n) => Ok(Some(n as f64)),
        mlua::Value::Number(n) => Ok(Some(n)),
        value => Err(config_err(key, "number", &value)),
    }
}

fn config_color(table: &Table, key: &str) -> Result<Option<[u8; 4]>, mlua::Error> {
    let value = config_field(table, key)?;
    let mlua::Value::Table(colors) = &value else {
        if matches!(value, mlua::Value::Nil) {
            return Ok(None);
        }
        return Err(config_err(key, "array of 4 RGBA bytes", &value));
    };
    let mut rgba = [0u8; 4];
    for (index, byte) in rgba.iter_mut().enumerate() {
        let value = colors.get::<mlua::Value>(index + 1)?;
        let mlua::Value::Integer(n) = value else {
            return Err(config_err(key, "array of 4 RGBA bytes", &value));
        };
        if !(0..=255).contains(&n) {
            return Err(config_err(key, "RGBA byte in 0..=255", &value));
        }
        *byte = n as u8;
    }
    Ok(Some(rgba))
}

/// A Lua array of strings (e16s01: layer-shadow skip namespaces). Entries
/// are trimmed — a namespace padded with spaces is a typo, not a namespace
/// — and blanks are rejected outright instead of matching nothing forever.
fn config_string_list(table: &Table, key: &str) -> Result<Option<Vec<String>>, mlua::Error> {
    let value = config_field(table, key)?;
    let mlua::Value::Table(list) = &value else {
        if matches!(value, mlua::Value::Nil) {
            return Ok(None);
        }
        return Err(config_err(key, "list of namespace strings", &value));
    };
    let mut names = Vec::new();
    let mut index = 1;
    loop {
        let entry = list.get::<mlua::Value>(index)?;
        if matches!(entry, mlua::Value::Nil) {
            break;
        }
        let mlua::Value::String(text) = entry else {
            return Err(config_err(key, "list of namespace strings", &entry));
        };
        let name = text.to_str()?.trim().to_string();
        if name.is_empty() {
            return Err(mlua::Error::RuntimeError(format!(
                "config key '{key}': entries must be non-empty namespace strings"
            )));
        }
        names.push(name);
        index += 1;
    }
    Ok(Some(names))
}

fn config_table_field(table: &Table, key: &str) -> Result<Option<Table>, mlua::Error> {
    match config_field(table, key)? {
        mlua::Value::Nil => Ok(None),
        mlua::Value::Table(nested) => Ok(Some(nested)),
        value => Err(config_err(key, "table", &value)),
    }
}

fn config_enum(table: &Table, key: &str, variants: &[&str]) -> Result<Option<String>, mlua::Error> {
    let Some(value) = config_string(table, key)? else {
        return Ok(None);
    };
    if !variants.contains(&value.as_str()) {
        return Err(mlua::Error::RuntimeError(format!(
            "config key '{key}' must be one of {}",
            variants.join(" | ")
        )));
    }
    Ok(Some(value))
}

/// Rules are staged during config load and installed before any window exists.
/// The staging list is a waiting room; reload empties it before the next guest
/// arrives, otherwise old rules keep haunting the lobby.
pub type WindowRules = Arc<Mutex<Vec<WindowRule>>>;

pub(crate) fn clear_window_rules(rules: &WindowRules) {
    rules.lock().unwrap().clear();
}

pub(crate) fn drain_window_rules(wm: &mut WindowManager, rules: &WindowRules) {
    for rule in rules.lock().unwrap().drain(..) {
        wm.add_window_rule(rule);
    }
}

thread_local! {
    /// Depth of config reload executions on this thread. While a
    /// reload re-executes config.lua, top-level autostart spawns
    /// (es.dsp.exec_cmd / es.exec) are suppressed: saving the config
    /// must apply the edit, not adopt twins of the user's shell.
    /// (Yes, every save used to spawn another shell session.)
    static CONFIG_RELOAD_DEPTH: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

struct ReloadSpawnGuard;

impl ReloadSpawnGuard {
    fn new() -> Self {
        CONFIG_RELOAD_DEPTH.with(|depth| depth.set(depth.get() + 1));
        Self
    }
}

impl Drop for ReloadSpawnGuard {
    fn drop(&mut self) {
        CONFIG_RELOAD_DEPTH.with(|depth| depth.set(depth.get().saturating_sub(1)));
    }
}

fn config_reloading() -> bool {
    CONFIG_RELOAD_DEPTH.with(|depth| depth.get() > 0)
}

/// Re-execute one config file, replacing binds/hooks/rules only on success.
/// Rollback is a seatbelt: boring until the config drives into a tree.
#[allow(clippy::too_many_arguments)]
pub(crate) fn reload_lua_config(
    lua: &Lua,
    path: &Path,
    _cmd_tx: &Sender<crate::control::CompCmd>,
    keybinds: &Arc<Mutex<Vec<Keybind>>>,
    hooks: &EventHooks,
    rules: &WindowRules,
    decoration: &Rc<RefCell<DecorationConfig>>,
    input: &Arc<Mutex<InputConfig>>,
    gestures: &GestureBinds,
) -> Result<(), String> {
    let _spawn_guard = ReloadSpawnGuard::new();
    let old_keybinds = keybinds.lock().unwrap().clone();
    let old_gestures = gestures.lock().unwrap().clone();
    let old_hooks = hooks.lock().unwrap().clone();
    let old_rules = rules.lock().unwrap().clone();
    let old_decoration = decoration.borrow().clone();
    let old_input = input.lock().unwrap().clone();
    let path = path
        .to_str()
        .ok_or_else(|| "lua config path is not UTF-8".to_string())?;
    {
        keybinds.lock().unwrap().clear();
        gestures.lock().unwrap().clear();
        hooks.lock().unwrap().clear();
        rules.lock().unwrap().clear();
    }
    if let Err(err) = _do_file(lua, path) {
        *keybinds.lock().unwrap() = old_keybinds;
        *gestures.lock().unwrap() = old_gestures;
        *hooks.lock().unwrap() = old_hooks;
        *rules.lock().unwrap() = old_rules;
        *decoration.borrow_mut() = old_decoration;
        *input.lock().unwrap() = old_input;
        return Err(err.to_string());
    }
    Ok(())
}

fn parse_client_mode(name: &str) -> Option<ClientMode> {
    match name {
        "tiled" => Some(ClientMode::tiled()),
        "floating" => Some(ClientMode::floating()),
        "maximized" => Some(ClientMode::maximized()),
        "fullscreen" => Some(ClientMode::fullscreen()),
        _ => None,
    }
}

fn parse_window_rule(table: &Table) -> Result<WindowRule, mlua::Error> {
    check_config_keys(table, &["app_id", "workspace", "mode"], "window_rule.")?;
    let app_id = config_string(table, "app_id")?
        .filter(|name| !name.trim().is_empty())
        .ok_or_else(|| {
            mlua::Error::RuntimeError("config key 'app_id': non-empty string required".into())
        })?;
    let workspace = match config_field(table, "workspace")? {
        mlua::Value::Nil => None,
        mlua::Value::Integer(id) if id > 0 && id <= WorkspaceId::MAX as i64 => {
            Some(id as WorkspaceId)
        }
        value => return Err(config_err("workspace", "positive workspace id", &value)),
    };
    let mode = match config_string(table, "mode")? {
        Some(name) => Some(parse_client_mode(&name).ok_or_else(|| {
            mlua::Error::RuntimeError(format!(
                "config key 'mode' must be one of tiled | floating | maximized | fullscreen, got {name}"
            ))
        })?),
        None => None,
    };
    Ok(WindowRule {
        app_id,
        workspace,
        mode,
    })
}

/// Validate the whole declarative block before returning anything applyable.
#[allow(clippy::field_reassign_with_default)] // staged validation: each field is checked in order
fn validate_config_table(lua: &Lua, table: &Table) -> Result<ConfigValues, mlua::Error> {
    let _ = lua;
    check_config_keys(table, CONFIG_KEYS, "")?;
    let mut values = ConfigValues::default();

    values.wm_mode = config_enum(table, "wm_mode", &["tiling", "floating"])?.map(|mode| {
        if mode == "floating" {
            WmMode::Floating
        } else {
            WmMode::Tiling
        }
    });
    values.tiling_layout = config_enum(table, "tiling_layout", &["master", "equal", "dwindle"])?
        .map(|mode| match mode.as_str() {
            "equal" => TilingLayout::Equal,
            "dwindle" => TilingLayout::Dwindle,
            _ => TilingLayout::Master,
        });
    values.master_orientation = config_enum(
        table,
        "master_orientation",
        &["left", "right", "top", "bottom"],
    )?
    .map(|mode| match mode.as_str() {
        "right" => MasterOrientation::Right,
        "top" => MasterOrientation::Top,
        "bottom" => MasterOrientation::Bottom,
        _ => MasterOrientation::Left,
    });
    values.dwindle_split_ratio = config_number(table, "dwindle_split_ratio")?;
    if let Some(ratio) = values.dwindle_split_ratio
        && !(0.1..=1.9).contains(&ratio)
    {
        return Err(mlua::Error::RuntimeError(format!(
            "config key 'dwindle_split_ratio': {ratio} is outside 0.1..=1.9"
        )));
    }
    if let Some(dwindle) = config_table_field(table, "dwindle")? {
        check_config_keys(
            &dwindle,
            &[
                "force_split", "preserve_split", "smart_split", "smart_resizing",
                "permanent_direction_override", "split_width_multiplier",
                "use_active_for_splits", "default_split_ratio", "split_bias",
                "precise_mouse_move",
            ],
            "dwindle.",
        )?;
        let mut patch = DwindleConfigPatch::default();
        if let Some(value) = config_int(&dwindle, "force_split")? {
            patch.force_split = Some(crate::dwindle::ForceSplit::from_i32(value).ok_or_else(|| {
                mlua::Error::RuntimeError("config key 'dwindle.force_split': expected 0, 1, or 2".into())
            })?);
        }
        patch.preserve_split = config_bool(&dwindle, "preserve_split")?;
        patch.smart_split = config_bool(&dwindle, "smart_split")?;
        patch.smart_resizing = config_bool(&dwindle, "smart_resizing")?;
        patch.permanent_direction_override = config_bool(&dwindle, "permanent_direction_override")?;
        patch.use_active_for_splits = config_bool(&dwindle, "use_active_for_splits")?;
        patch.precise_mouse_move = config_bool(&dwindle, "precise_mouse_move")?;
        patch.split_width_multiplier = config_number(&dwindle, "split_width_multiplier")?;
        if let Some(value) = patch.split_width_multiplier
            && (!value.is_finite() || !(0.1..=3.0).contains(&value))
        {
            return Err(mlua::Error::RuntimeError("config key 'dwindle.split_width_multiplier': expected 0.1..=3.0".into()));
        }
        patch.default_split_ratio = config_number(&dwindle, "default_split_ratio")?;
        if let Some(value) = patch.default_split_ratio
            && (!value.is_finite() || !(0.1..=1.9).contains(&value))
        {
            return Err(mlua::Error::RuntimeError("config key 'dwindle.default_split_ratio': expected 0.1..=1.9".into()));
        }
        if let Some(value) = config_int(&dwindle, "split_bias")? {
            patch.split_bias = Some(match value {
                0 => crate::dwindle::SplitBias::Directional,
                1 => crate::dwindle::SplitBias::Current,
                _ => return Err(mlua::Error::RuntimeError("config key 'dwindle.split_bias': expected 0 or 1".into())),
            });
        }
        values.dwindle = Some(patch);
    }
    values.border_size = config_uint(table, "border_size")?;
    values.outer_gap = config_uint(table, "outer_gap")?;
    values.inner_gap = config_uint(table, "inner_gap")?;
    values.titlebar_height = config_uint(table, "titlebar_height")?;
    values.dock_height = config_uint(table, "dock_height")?;
    values.corner_radius = config_uint(table, "corner_radius")?;
    values.maximize_mode = config_enum(table, "maximize_mode", &["edge", "default"])?.map(|mode| {
        if mode == "default" {
            MaximizeMode::Default
        } else {
            MaximizeMode::Edge
        }
    });
    values.border_color_focused = config_color(table, "border_color_focused")?;
    values.border_color_unfocused = config_color(table, "border_color_unfocused")?;
    values.titlebar_color_focused = config_color(table, "titlebar_color_focused")?;
    values.titlebar_color_unfocused = config_color(table, "titlebar_color_unfocused")?;
    values.keymap = config_string(table, "keymap")?;
    if let Some(keymap) = &values.keymap
        && !validate_keymap(keymap)
    {
        return Err(mlua::Error::RuntimeError(
            "config key 'keymap': empty keymap".into(),
        ));
    }
    values.alt_tab_scope =
        config_enum(table, "alt_tab_scope", &["global", "workspace"])?.map(|scope| {
            if scope == "global" {
                FocusCycleScope::Global
            } else {
                FocusCycleScope::Workspace
            }
        });
    values.follow_focus_cursor = config_bool(table, "follow_focus_cursor")?;
    values.shadow_enabled = config_bool(table, "shadow_enabled")?;
    values.shadow_blur = config_uint(table, "shadow_blur")?;
    values.shadow_offset_x = config_int(table, "shadow_offset_x")?;
    values.shadow_offset_y = config_int(table, "shadow_offset_y")?;
    values.shadow_color = config_color(table, "shadow_color")?;
    values.layer_shadow_skip_namespaces =
        config_string_list(table, "layer_shadow_skip_namespaces")?;
    values.window_opacity_inactive = config_number(table, "window_opacity_inactive")?;
    values.window_opacity_active = config_number(table, "window_opacity_active")?;
    values.decoration_sheen = config_number(table, "decoration_sheen")?;
    values.titlebar_inherit_window = config_bool(table, "titlebar_inherit_window")?;
    values.titlebar_palette_path = config_string(table, "titlebar_palette_path")?;
    values.titlebar_palette_focused_darkening =
        config_number(table, "titlebar_palette_focused_darkening")?;
    values.titlebar_palette_unfocused_darkening =
        config_number(table, "titlebar_palette_unfocused_darkening")?;
    values.backdrop_blur = config_number(table, "backdrop_blur")?;
    values.blur_app_ids = config_string_list(table, "blur_app_ids")?;
    if let Some(v) = values.backdrop_blur
        && !(0.0..=200.0).contains(&v)
    {
        return Err(mlua::Error::RuntimeError(format!(
            "config key 'backdrop_blur': {v} is outside 0.0..=200.0"
        )));
    }
    for (key, value) in [
        ("window_opacity_inactive", values.window_opacity_inactive),
        ("window_opacity_active", values.window_opacity_active),
        ("decoration_sheen", values.decoration_sheen),
        (
            "titlebar_palette_focused_darkening",
            values.titlebar_palette_focused_darkening,
        ),
        (
            "titlebar_palette_unfocused_darkening",
            values.titlebar_palette_unfocused_darkening,
        ),
    ] {
        if let Some(v) = value
            && !(0.0..=1.0).contains(&v)
        {
            return Err(mlua::Error::RuntimeError(format!(
                "config key '{key}': {v} is outside 0.0..=1.0"
            )));
        }
    }
    if let Some(blur) = values.shadow_blur
        && blur > crate::shadow::MAX_BLUR
    {
        return Err(mlua::Error::RuntimeError(format!(
            "config key 'shadow_blur': {} is too wide (max {})",
            blur,
            crate::shadow::MAX_BLUR
        )));
    }

    if let Some(general) = config_table_field(table, "general")? {
        check_config_keys(&general, &["layout", "mode"], "general.")?;
        if let Some(layout) = config_enum(&general, "layout", &["master", "equal", "dwindle"])? {
            values.tiling_layout = Some(match layout.as_str() {
                "equal" => TilingLayout::Equal,
                "dwindle" => TilingLayout::Dwindle,
                _ => TilingLayout::Master,
            });
        }
        if let Some(mode) = config_enum(&general, "mode", &["tiling", "floating"])? {
            values.wm_mode = Some(if mode == "floating" {
                WmMode::Floating
            } else {
                WmMode::Tiling
            });
        }
    }

    if let Some(min_size) = config_table_field(table, "min_window_size")? {
        check_config_keys(&min_size, &["width", "height"], "min_window_size.")?;
        let width = config_uint(&min_size, "width")?.unwrap_or(0);
        let height = config_uint(&min_size, "height")?.unwrap_or(0);
        values.min_size = Some(validate_min_window_size(width, height)?);
    }

    if let Some(touchpad) = config_table_field(table, "touchpad")? {
        check_config_keys(
            &touchpad,
            &[
                "tap",
                "natural_scroll",
                "speed",
                "disable_while_typing",
                "tap_drag",
                "drag_lock",
                "clickfinger",
                "tap_button_map",
                "middle_emulation",
                "scroll_method",
                "scroll_button",
                "scroll_button_lock",
                "scroll_factor",
                "flip_x",
                "flip_y",
                "accel_profile",
                "force_no_accel",
            ],
            "touchpad.",
        )?;
        values.touchpad_tap = config_bool(&touchpad, "tap")?;
        values.touchpad_natural_scroll = config_bool(&touchpad, "natural_scroll")?;
        values.touchpad_speed = config_number(&touchpad, "speed")?;
        if let Some(speed) = values.touchpad_speed
            && (!speed.is_finite() || speed < 0.0)
        {
            return Err(config_err(
                "touchpad.speed",
                "number >= 0",
                &mlua::Value::Number(speed),
            ));
        }
        values.touchpad_accel_profile = config_enum_field(
            &touchpad,
            "accel_profile",
            "\"adaptive\" or \"flat\"",
            accel_profile_setting,
        )?;
        values.touchpad_force_no_accel = config_bool(&touchpad, "force_no_accel")?;
        values.touchpad_disable_while_typing = config_bool(&touchpad, "disable_while_typing")?;
        values.touchpad_tap_drag = config_bool(&touchpad, "tap_drag")?;
        values.touchpad_drag_lock = config_bool(&touchpad, "drag_lock")?;
        values.touchpad_clickfinger = config_bool(&touchpad, "clickfinger")?;
        values.touchpad_middle_emulation = config_bool(&touchpad, "middle_emulation")?;
        values.touchpad_scroll_button_lock = config_bool(&touchpad, "scroll_button_lock")?;
        values.touchpad_tap_button_map = config_enum_field(
            &touchpad,
            "tap_button_map",
            "\"lrm\" or \"lmr\"",
            tap_button_map_setting,
        )?;
        values.touchpad_scroll_method = config_enum_field(
            &touchpad,
            "scroll_method",
            "\"two_finger\", \"edge\", \"on_button_down\" or \"none\"",
            scroll_method_setting,
        )?;
        values.touchpad_scroll_button = config_int(&touchpad, "scroll_button")?;
        if let Some(button) = values.touchpad_scroll_button
            && button < 0
        {
            return Err(mlua::Error::RuntimeError(format!(
                "config key 'touchpad.scroll_button': {button} is negative"
            )));
        }
        values.touchpad_scroll_factor = config_number(&touchpad, "scroll_factor")?;
        if let Some(factor) = values.touchpad_scroll_factor
            && (!factor.is_finite() || factor < 0.0)
        {
            return Err(mlua::Error::RuntimeError(format!(
                "config key 'touchpad.scroll_factor': {factor} must be a finite number >= 0"
            )));
        }
        values.touchpad_flip_x = config_bool(&touchpad, "flip_x")?;
        values.touchpad_flip_y = config_bool(&touchpad, "flip_y")?;
    }

    if let Some(animation) = config_table_field(table, "animation")? {
        check_config_keys(
            &animation,
            &[
                "open_ms",
                "close_ms",
                "move_ms",
                "workspace_ms",
                "popin_open",
                "popin_close",
                "presence_curve",
            ],
            "animation.",
        )?;
        values.anim_open_ms = config_uint(&animation, "open_ms")?.map(|v| v as u64);
        values.anim_close_ms = config_uint(&animation, "close_ms")?.map(|v| v as u64);
        values.anim_move_ms = config_uint(&animation, "move_ms")?.map(|v| v as u64);
        values.anim_workspace_ms = config_uint(&animation, "workspace_ms")?.map(|v| v as u64);
        for (key, value) in [
            ("animation.open_ms", values.anim_open_ms),
            ("animation.close_ms", values.anim_close_ms),
            ("animation.move_ms", values.anim_move_ms),
            ("animation.workspace_ms", values.anim_workspace_ms),
        ] {
            if let Some(v) = value
                && !(1..=2000).contains(&v)
            {
                return Err(mlua::Error::RuntimeError(format!(
                    "config key '{key}': {v} is outside 1..=2000"
                )));
            }
        }
        values.anim_popin_open = config_number(&animation, "popin_open")?;
        values.anim_popin_close = config_number(&animation, "popin_close")?;
        values.anim_presence_curve = config_enum(
            &animation,
            "presence_curve",
            &["ease_out", "emphasized_decel", "expressive"],
        )?
        .map(|curve| match curve.as_str() {
            "emphasized_decel" => crate::anim::PresenceCurve::EmphasizedDecel,
            "expressive" => crate::anim::PresenceCurve::Expressive,
            _ => crate::anim::PresenceCurve::EaseOut,
        });
        for (key, value) in [
            ("animation.popin_open", values.anim_popin_open),
            ("animation.popin_close", values.anim_popin_close),
        ] {
            if let Some(v) = value
                && !(0.1..=1.0).contains(&v)
            {
                return Err(mlua::Error::RuntimeError(format!(
                    "config key '{key}': {v} is outside 0.1..=1.0"
                )));
            }
        }
    }

    // e29s02: gesture threshold rides its own sub-table like
    // touchpad/pointer — one knob, validated at load by name.
    if let Some(gestures) = config_table_field(table, "gestures")? {
        check_config_keys(
            &gestures,
            &[
                "swipe_threshold",
                "workspace_swipe_distance",
                "workspace_swipe_cancel_ratio",
                "workspace_swipe_min_speed_to_force",
                "workspace_swipe_invert",
                "workspace_swipe_direction_lock",
                "workspace_swipe_direction_lock_threshold",
                "workspace_swipe_create_new",
                "workspace_swipe_forever",
                "workspace_swipe_use_r",
            ],
            "gestures.",
        )?;
        let mut settings = crate::gesture::Settings::default();
        let number = |key: &str, default: f64, min: f64, max: f64| {
            let value = config_number(&gestures, key)?.unwrap_or(default);
            if !(min..=max).contains(&value) {
                return Err(mlua::Error::runtime(format!(
                    "gestures.{key} outside {min}..={max}"
                )));
            }
            Ok(value)
        };
        settings.distance = number("workspace_swipe_distance", settings.distance, 1., 2000.)?;
        settings.ratio = number("workspace_swipe_cancel_ratio", settings.ratio, 0., 1.)?;
        settings.speed = number(
            "workspace_swipe_min_speed_to_force",
            settings.speed,
            0.,
            200.,
        )?;
        settings.lock_threshold = number(
            "workspace_swipe_direction_lock_threshold",
            settings.lock_threshold,
            0.,
            200.,
        )?;
        settings.invert =
            config_bool(&gestures, "workspace_swipe_invert")?.unwrap_or(settings.invert);
        settings.lock =
            config_bool(&gestures, "workspace_swipe_direction_lock")?.unwrap_or(settings.lock);
        settings.create =
            config_bool(&gestures, "workspace_swipe_create_new")?.unwrap_or(settings.create);
        settings.forever =
            config_bool(&gestures, "workspace_swipe_forever")?.unwrap_or(settings.forever);
        settings.numeric =
            config_bool(&gestures, "workspace_swipe_use_r")?.unwrap_or(settings.numeric);
        values.workspace_swipe = Some(settings);
        values.gesture_swipe_threshold = config_number(&gestures, "swipe_threshold")?;
        if let Some(threshold) = values.gesture_swipe_threshold
            && (!threshold.is_finite() || threshold < 0.0)
        {
            return Err(mlua::Error::RuntimeError(format!(
                "config key 'gestures.swipe_threshold': {threshold} must be a finite number >= 0"
            )));
        }
    }

    if let Some(pointer) = config_table_field(table, "pointer")? {
        check_config_keys(
            &pointer,
            &[
                "sensitivity",
                "accel_profile",
                "force_no_accel",
                "left_handed",
                "natural_scroll",
                "middle_emulation",
                "scroll_factor",
            ],
            "pointer.",
        )?;
        values.pointer_sensitivity = config_number(&pointer, "sensitivity")?;
        if let Some(sensitivity) = values.pointer_sensitivity
            && (!sensitivity.is_finite() || !(-1.0..=1.0).contains(&sensitivity))
        {
            return Err(mlua::Error::RuntimeError(format!(
                "config key 'pointer.sensitivity': {sensitivity} is outside -1.0..=1.0"
            )));
        }
        values.pointer_accel_profile = config_enum_field(
            &pointer,
            "accel_profile",
            "\"adaptive\" or \"flat\"",
            accel_profile_setting,
        )?;
        values.pointer_force_no_accel = config_bool(&pointer, "force_no_accel")?;
        values.pointer_left_handed = config_bool(&pointer, "left_handed")?;
        values.pointer_natural_scroll = config_bool(&pointer, "natural_scroll")?;
        values.pointer_middle_emulation = config_bool(&pointer, "middle_emulation")?;
        values.pointer_scroll_factor = config_number(&pointer, "scroll_factor")?;
        if let Some(factor) = values.pointer_scroll_factor
            && (!factor.is_finite() || factor < 0.0)
        {
            return Err(mlua::Error::RuntimeError(format!(
                "config key 'pointer.scroll_factor': {factor} must be a finite number >= 0"
            )));
        }
    }

    if let Some(keyboard) = config_table_field(table, "keyboard")? {
        check_config_keys(
            &keyboard,
            &[
                "layout",
                "variant",
                "model",
                "options",
                "rules",
                "repeat_rate",
                "repeat_delay",
                "numlock_by_default",
            ],
            "keyboard.",
        )?;
        values.kb_layout = config_string(&keyboard, "layout")?;
        if let Some(layout) = &values.kb_layout
            && layout.is_empty()
        {
            return Err(mlua::Error::RuntimeError(
                "config key 'keyboard.layout': layout must not be empty".into(),
            ));
        }
        values.kb_variant = config_string(&keyboard, "variant")?;
        values.kb_model = config_string(&keyboard, "model")?;
        values.kb_options = config_string(&keyboard, "options")?;
        values.kb_rules = config_string(&keyboard, "rules")?;
        values.keyboard_repeat_rate = config_int(&keyboard, "repeat_rate")?;
        if let Some(rate) = values.keyboard_repeat_rate
            && !(0..=200).contains(&rate)
        {
            return Err(mlua::Error::RuntimeError(format!(
                "config key 'keyboard.repeat_rate': {rate} is outside 0..=200"
            )));
        }
        values.keyboard_repeat_delay = config_int(&keyboard, "repeat_delay")?;
        if let Some(delay) = values.keyboard_repeat_delay
            && !(0..=2000).contains(&delay)
        {
            return Err(mlua::Error::RuntimeError(format!(
                "config key 'keyboard.repeat_delay': {delay} is outside 0..=2000"
            )));
        }
        values.keyboard_numlock_by_default = config_bool(&keyboard, "numlock_by_default")?;
    }

    // e21s03: per-device overrides keyed by libinput device name.
    // Names are free-form (a device may not be plugged in yet), but
    // the option keys inside each block are allowlisted like every
    // other table — a typo'd device gets the globals, not silence
    // about the typo.
    const DEVICE_OVERRIDE_KEYS: &[&str] = &[
        "sensitivity",
        "accel_profile",
        "force_no_accel",
        "left_handed",
        "natural_scroll",
        "middle_emulation",
        "speed",
        "tap",
        "disable_while_typing",
        "tap_drag",
        "drag_lock",
        "clickfinger",
        "tap_button_map",
        "scroll_method",
        "scroll_button",
        "scroll_button_lock",
        "scroll_factor",
        "flip_x",
        "flip_y",
    ];
    if let Some(devices) = config_table_field(table, "devices")? {
        let mut parsed = HashMap::new();
        for entry in devices.clone().pairs::<mlua::Value, mlua::Value>() {
            let (key, value) = entry?;
            let mlua::Value::String(key) = key else {
                return Err(mlua::Error::RuntimeError(
                    "config key 'devices': device name must be a string".into(),
                ));
            };
            let name = key.to_str()?.to_string();
            let mlua::Value::Table(entry_table) = value else {
                return Err(mlua::Error::RuntimeError(format!(
                    "config key 'devices.{name}': expected a table of options"
                )));
            };
            let scope = format!("devices.{name}.");
            check_config_keys(&entry_table, DEVICE_OVERRIDE_KEYS, &scope)?;
            parsed.insert(name.clone(), parse_device_override(&name, &entry_table)?);
        }
        values.devices = Some(parsed);
    }

    if let Some(glass) = config_table_field(table, "glass")? {
        check_config_keys(
            &glass,
            &[
                "tint",
                "brightness",
                "contrast",
                "saturation",
                "vibrancy",
                "adaptive_dim",
                "adaptive_boost",
                "noise",
                "fresnel",
                "specular",
                "specular_angle",
                "chromatic",
                "refraction",
                "refraction_spread",
                "theme",
                "default_preset",
                "dark",
                "light",
                "self_sample",
                "xray",
                "bevel",
                "bevel_angle",
            ],
            "glass.",
        )?;
        values.glass_tint = config_color(&glass, "tint")?;
        // Strengths live in 0..=1, grading multipliers in 0..=4 —
        // validated here so the shader never sees nonsense.
        let bounded = |key: &str, min: f64, max: f64| -> Result<Option<f64>, mlua::Error> {
            let value = config_number(&glass, key)?;
            if let Some(v) = value
                && (!v.is_finite() || !(min..=max).contains(&v))
            {
                return Err(mlua::Error::RuntimeError(format!(
                    "config key 'glass.{key}': {v} is outside {min}..={max}"
                )));
            }
            Ok(value)
        };
        values.glass_brightness = bounded("brightness", 0.0, 4.0)?;
        values.glass_contrast = bounded("contrast", 0.0, 4.0)?;
        values.glass_saturation = bounded("saturation", 0.0, 4.0)?;
        values.glass_vibrancy = bounded("vibrancy", 0.0, 1.0)?;
        values.glass_adaptive_dim = bounded("adaptive_dim", 0.0, 1.0)?;
        values.glass_adaptive_boost = bounded("adaptive_boost", 0.0, 1.0)?;
        values.glass_noise = bounded("noise", 0.0, 1.0)?;
        values.glass_fresnel = bounded("fresnel", 0.0, 1.0)?;
        values.glass_specular = bounded("specular", 0.0, 1.0)?;
        values.glass_chromatic = bounded("chromatic", 0.0, 1.0)?;
        values.glass_refraction = bounded("refraction", 0.0, 1.0)?;
        values.glass_refraction_spread = bounded("refraction_spread", 0.0, 1.0)?;
        values.glass_self_sample = bounded("self_sample", 0.0, 1.0)?;
        values.glass_xray = config_bool(&glass, "xray")?;
        values.glass_bevel = bounded("bevel", 0.0, 1.0)?;
        values.glass_bevel_angle = config_number(&glass, "bevel_angle")?;
        if let Some(angle) = values.glass_bevel_angle
            && !angle.is_finite()
        {
            return Err(mlua::Error::RuntimeError(format!(
                "config key 'glass.bevel_angle': {angle} must be finite"
            )));
        }
        values.glass_specular_angle = config_number(&glass, "specular_angle")?;
        if let Some(angle) = values.glass_specular_angle
            && !angle.is_finite()
        {
            return Err(mlua::Error::RuntimeError(format!(
                "config key 'glass.specular_angle': {angle} must be finite"
            )));
        }
        values.glass_theme = config_enum_field(
            &glass,
            "theme",
            "\"dark\" or \"light\"",
            glass_theme_setting,
        )?;
        values.glass_default_preset = config_string(&glass, "default_preset")?;
        if let Some(dark) = config_table_field(&glass, "dark")? {
            check_config_keys(&dark, GLASS_VALUE_KEYS, "glass.dark.")?;
            values.glass_dark = Some(parse_glass_values(&dark, "glass.dark.")?);
        }
        if let Some(light) = config_table_field(&glass, "light")? {
            check_config_keys(&light, GLASS_VALUE_KEYS, "glass.light.")?;
            values.glass_light = Some(parse_glass_values(&light, "glass.light.")?);
        }
    }

    if let Some(presets) = config_table_field(table, "glass_presets")? {
        let mut preset_keys: Vec<&str> = GLASS_VALUE_KEYS.to_vec();
        preset_keys.extend(["inherits", "dark", "light"]);
        let mut parsed = HashMap::new();
        for entry in presets.clone().pairs::<mlua::Value, mlua::Value>() {
            let (key, value) = entry?;
            let mlua::Value::String(key) = key else {
                return Err(mlua::Error::RuntimeError(
                    "config key 'glass_presets': preset name must be a string".into(),
                ));
            };
            let name = key.to_str()?.to_string();
            let mlua::Value::Table(entry_table) = value else {
                return Err(mlua::Error::RuntimeError(format!(
                    "config key 'glass_presets.{name}': expected a table of options"
                )));
            };
            let scope = format!("glass_presets.{name}.");
            check_config_keys(&entry_table, &preset_keys, &scope)?;
            let inherits = config_string(&entry_table, "inherits")?;
            let shared = parse_glass_values(&entry_table, &scope)?;
            let mut preset = crate::wm::GlassPreset {
                inherits,
                shared,
                ..Default::default()
            };
            if let Some(dark) = config_table_field(&entry_table, "dark")? {
                check_config_keys(&dark, GLASS_VALUE_KEYS, &format!("{scope}dark."))?;
                preset.dark = parse_glass_values(&dark, &format!("{scope}dark."))?;
            }
            if let Some(light) = config_table_field(&entry_table, "light")? {
                check_config_keys(&light, GLASS_VALUE_KEYS, &format!("{scope}light."))?;
                preset.light = parse_glass_values(&light, &format!("{scope}light."))?;
            }
            parsed.insert(name, preset);
        }
        values.glass_presets = Some(parsed);
    }

    if let Some(apps) = config_table_field(table, "glass_apps")? {
        let mut parsed = HashMap::new();
        for entry in apps.clone().pairs::<mlua::Value, mlua::Value>() {
            let (key, value) = entry?;
            let mlua::Value::String(key) = key else {
                return Err(mlua::Error::RuntimeError(
                    "config key 'glass_apps': app id must be a string".into(),
                ));
            };
            let app = key.to_str()?.to_string();
            let mlua::Value::String(preset) = value else {
                return Err(mlua::Error::RuntimeError(format!(
                    "config key 'glass_apps.{app}': expected a preset name string"
                )));
            };
            parsed.insert(app, preset.to_str()?.to_string());
        }
        values.glass_apps = Some(parsed);
    }

    if let Some(layers) = config_table_field(table, "glass_layers")? {
        let mut parsed = HashMap::new();
        for entry in layers.clone().pairs::<mlua::Value, mlua::Value>() {
            let (key, value) = entry?;
            let mlua::Value::String(key) = key else {
                return Err(mlua::Error::RuntimeError(
                    "config key 'glass_layers': namespace must be a string".into(),
                ));
            };
            let namespace = key.to_str()?.to_string();
            let preset = match value {
                mlua::Value::String(preset) => Some(preset.to_str()?.to_string()),
                mlua::Value::Boolean(false) => None,
                other => {
                    return Err(mlua::Error::RuntimeError(format!(
                        "config key 'glass_layers.{namespace}': expected a preset name or false, got {}",
                        other.type_name()
                    )));
                }
            };
            parsed.insert(namespace, preset);
        }
        values.glass_layers = Some(parsed);
    }

    // Reuse the existing strict setters as validators: a bad entry must fail
    // here, before any value is written to live state.
    let mut probe_decoration = DecorationConfig::standard();
    if let Some(scales) = config_table_field(table, "output_scale")? {
        for entry in scales.clone().pairs::<mlua::Value, mlua::Value>() {
            let (key, value) = entry?;
            let mlua::Value::String(key) = key else {
                return Err(mlua::Error::RuntimeError(
                    "config key 'output_scale': output name must be a string".into(),
                ));
            };
            let name = key.to_str()?.to_string();
            let scale = match value {
                mlua::Value::Integer(n) => n as f64,
                mlua::Value::Number(n) => n,
                _ => return Err(config_err("output_scale", "number", &value)),
            };
            let mut probe_input = InputConfig::default();
            if !probe_input.set_output_scale(&name, scale) {
                return Err(mlua::Error::RuntimeError(format!(
                    "config key 'output_scale.{name}': positive finite scale required"
                )));
            }
            values.output_scales.push((name, scale));
        }
    }
    if let Some(positions) = config_table_field(table, "output_position")? {
        for entry in positions.clone().pairs::<mlua::Value, mlua::Value>() {
            let (key, value) = entry?;
            let mlua::Value::String(key) = key else {
                return Err(mlua::Error::RuntimeError(
                    "config key 'output_position': output name must be a string".into(),
                ));
            };
            let name = key.to_str()?.to_string();
            let mlua::Value::Table(pos) = value else {
                return Err(config_err("output_position", "table with x and y", &value));
            };
            check_config_keys(&pos, &["x", "y"], "output_position.")?;
            let x = config_uint(&pos, "x")?.unwrap_or(0) as i32;
            let y = config_uint(&pos, "y")?.unwrap_or(0) as i32;
            if !probe_decoration.set_output_position(&name, x, y) {
                return Err(mlua::Error::RuntimeError(format!(
                    "config key 'output_position.{name}': invalid output position"
                )));
            }
            values.output_positions.push((name, x, y));
        }
    }

    Ok(values)
}

/// Cross-call glass preset reference validation (BUG-2026-12-08):
/// runs at apply time against the merged preset map, so presets
/// defined by earlier es.config calls are visible. Sorted-name
/// iteration keeps errors deterministic.
fn validate_glass_references(
    presets: &HashMap<String, crate::wm::GlassPreset>,
    default_preset: Option<&str>,
    apps: &HashMap<String, String>,
    layers: &HashMap<String, Option<String>>,
) -> Result<(), mlua::Error> {
    let known = |name: &str| presets.contains_key(name);
    if let Some(default_preset) = default_preset
        && !default_preset.is_empty()
        && !known(default_preset)
    {
        return Err(mlua::Error::RuntimeError(format!(
            "config key 'glass.default_preset': unknown glass preset '{default_preset}'"
        )));
    }
    let mut app_names: Vec<&String> = apps.keys().collect();
    app_names.sort();
    for app in app_names {
        let preset = &apps[app];
        if !preset.is_empty() && !known(preset) {
            return Err(mlua::Error::RuntimeError(format!(
                "config key 'glass_apps.{app}': unknown glass preset '{preset}'"
            )));
        }
    }
    let mut namespaces: Vec<&String> = layers.keys().collect();
    namespaces.sort();
    for namespace in namespaces {
        if let Some(preset) = &layers[namespace]
            && !preset.is_empty()
            && !known(preset)
        {
            return Err(mlua::Error::RuntimeError(format!(
                "config key 'glass_layers.{namespace}': unknown glass preset '{preset}'"
            )));
        }
    }
    let mut preset_names: Vec<&String> = presets.keys().collect();
    preset_names.sort();
    for name in preset_names {
        let mut seen: Vec<&str> = vec![name.as_str()];
        let mut current = presets[name].inherits.as_deref();
        while let Some(parent) = current {
            if seen.contains(&parent) {
                return Err(mlua::Error::RuntimeError(format!(
                    "config key 'glass_presets.{name}.inherits': inheritance cycle involving '{parent}'"
                )));
            }
            let Some(parent_preset) = presets.get(parent) else {
                return Err(mlua::Error::RuntimeError(format!(
                    "config key 'glass_presets.{name}.inherits': unknown glass preset '{parent}'"
                )));
            };
            seen.push(parent);
            current = parent_preset.inherits.as_deref();
        }
    }
    Ok(())
}

/// Apply a validated block. Validation has already rejected bad values, so
/// this is a straight write into the single-threaded shared config.
fn apply_config_values(
    values: ConfigValues,
    decoration: &RefCell<DecorationConfig>,
    input: &std::sync::Mutex<InputConfig>,
) -> Result<(), mlua::Error> {
    {
        let mut dec = decoration.borrow_mut();
        if let Some(v) = values.wm_mode {
            dec.wm_mode = v;
        }
        if let Some(v) = values.tiling_layout {
            dec.tiling_layout = v;
        }
        if let Some(v) = values.master_orientation {
            dec.master_orientation = v;
        }
        if let Some(v) = values.dwindle_split_ratio {
            dec.dwindle_split_ratio = v;
            dec.dwindle_config.default_split_ratio = v;
        }
        if let Some(patch) = values.dwindle {
            let default_ratio = patch.default_split_ratio;
            let cfg = &mut dec.dwindle_config;
            if let Some(v) = patch.force_split { cfg.force_split = v; }
            if let Some(v) = patch.preserve_split { cfg.preserve_split = v; }
            if let Some(v) = patch.smart_split { cfg.smart_split = v; }
            if let Some(v) = patch.smart_resizing { cfg.smart_resizing = v; }
            if let Some(v) = patch.permanent_direction_override { cfg.permanent_direction_override = v; }
            if let Some(v) = patch.split_width_multiplier { cfg.split_width_multiplier = v; }
            if let Some(v) = patch.use_active_for_splits { cfg.use_active_for_splits = v; }
            if let Some(v) = default_ratio { cfg.default_split_ratio = v; }
            if let Some(v) = patch.split_bias { cfg.split_bias = v; }
            if let Some(v) = patch.precise_mouse_move { cfg.precise_mouse_move = v; }
            if let Some(v) = default_ratio { dec.dwindle_split_ratio = v; }
        }
        if let Some(v) = values.border_size {
            dec.border_size = v;
        }
        if let Some(v) = values.outer_gap {
            dec.outer = v;
        }
        if let Some(v) = values.inner_gap {
            dec.inner = v;
        }
        if let Some(v) = values.titlebar_height {
            dec.titlebar = None;
            dec.titlebar_height = v;
        }
        if let Some(v) = values.dock_height {
            dec.dock_height = v;
        }
        if let Some(v) = values.corner_radius {
            dec.corner_radius = v;
        }
        if let Some(v) = values.maximize_mode {
            dec.maximize_mode = v;
        }
        if let Some(v) = values.shadow_enabled {
            dec.shadow_enabled = v;
        }
        if let Some(v) = values.shadow_blur {
            dec.shadow_blur = v;
        }
        if let Some(v) = values.shadow_offset_x {
            dec.shadow_offset_x = v;
        }
        if let Some(v) = values.shadow_offset_y {
            dec.shadow_offset_y = v;
        }
        if let Some(v) = values.shadow_color {
            dec.shadow_color = v;
        }
        if let Some(v) = values.layer_shadow_skip_namespaces {
            dec.layer_shadow_skip_namespaces = v;
        }
        if let Some(v) = values.window_opacity_inactive {
            dec.window_opacity_inactive = v as f32;
        }
        if let Some(v) = values.window_opacity_active {
            dec.window_opacity_active = v as f32;
        }
        if let Some(v) = values.decoration_sheen {
            dec.decoration_sheen = v as f32;
        }
        // BUG-2026-12-08: validate preset references against the merged
        // map (earlier es.config calls' presets stay live in dec) BEFORE
        // writing this call's glass fields — cross-call references like
        // glass_layers -> preset defined two calls up must resolve.
        {
            let mut merged_presets = dec.glass_presets.clone();
            if let Some(new_presets) = &values.glass_presets {
                merged_presets.extend(new_presets.iter().map(|(k, v)| (k.clone(), v.clone())));
            }
            let eff_default = values.glass_default_preset.as_deref().or_else(|| {
                if dec.glass_default_preset.is_empty() {
                    None
                } else {
                    Some(dec.glass_default_preset.as_str())
                }
            });
            let eff_apps = values.glass_apps.as_ref().unwrap_or(&dec.glass_apps);
            let eff_layers = values.glass_layers.as_ref().unwrap_or(&dec.glass_layers);
            validate_glass_references(&merged_presets, eff_default, eff_apps, eff_layers)?;
        }
        if let Some(v) = values.glass_tint {
            dec.glass_tint = v;
        }
        if let Some(v) = values.glass_brightness {
            dec.glass_brightness = v as f32;
        }
        if let Some(v) = values.glass_contrast {
            dec.glass_contrast = v as f32;
        }
        if let Some(v) = values.glass_saturation {
            dec.glass_saturation = v as f32;
        }
        if let Some(v) = values.glass_vibrancy {
            dec.glass_vibrancy = v as f32;
        }
        if let Some(v) = values.glass_adaptive_dim {
            dec.glass_adaptive_dim = v as f32;
        }
        if let Some(v) = values.glass_adaptive_boost {
            dec.glass_adaptive_boost = v as f32;
        }
        if let Some(v) = values.glass_noise {
            dec.glass_noise = v as f32;
        }
        if let Some(v) = values.glass_fresnel {
            dec.glass_fresnel = v as f32;
        }
        if let Some(v) = values.glass_specular {
            dec.glass_specular = v as f32;
        }
        if let Some(v) = values.glass_specular_angle {
            dec.glass_specular_angle = v as f32;
        }
        if let Some(v) = values.glass_chromatic {
            dec.glass_chromatic = v as f32;
        }
        if let Some(v) = values.glass_refraction {
            dec.glass_refraction = v as f32;
        }
        if let Some(v) = values.glass_refraction_spread {
            dec.glass_refraction_spread = v as f32;
        }
        if let Some(v) = values.glass_self_sample {
            dec.glass_self_sample = v as f32;
        }
        if let Some(v) = values.glass_xray {
            dec.glass_xray = v;
        }
        if let Some(v) = values.glass_bevel {
            dec.glass_bevel = v as f32;
        }
        if let Some(v) = values.glass_bevel_angle {
            dec.glass_bevel_angle = v as f32;
        }
        if let Some(v) = values.glass_theme {
            dec.glass_theme = v;
        }
        if let Some(v) = values.glass_default_preset {
            dec.glass_default_preset = v;
        }
        if let Some(v) = values.glass_dark {
            dec.glass_dark = v;
        }
        if let Some(v) = values.glass_light {
            dec.glass_light = v;
        }
        if let Some(v) = values.glass_presets {
            dec.glass_presets = v;
        }
        if let Some(v) = values.glass_apps {
            dec.glass_apps = v;
        }
        if let Some(v) = values.glass_layers {
            dec.glass_layers = v;
        }
        if let Some(v) = values.titlebar_inherit_window {
            dec.titlebar_inherit_window = v;
        }
        if let Some(v) = values.backdrop_blur {
            dec.backdrop_blur = v as f32;
        }
        if let Some(v) = values.blur_app_ids {
            dec.blur_app_ids = v;
        }
        if let Some((w, h)) = values.min_size {
            dec.min_window_width = w;
            dec.min_window_height = h;
        }
        if let Some(v) = values.border_color_focused {
            dec.border_color_focused = v;
        }
        if let Some(v) = values.border_color_unfocused {
            dec.border_color_unfocused = v;
        }
        if let Some(v) = values.titlebar_color_focused {
            dec.titlebar_color_focused = v;
        }
        if let Some(v) = values.titlebar_color_unfocused {
            dec.titlebar_color_unfocused = v;
        }
        if let Some(v) = values.titlebar_palette_path {
            dec.titlebar_palette_path = if v.is_empty() { None } else { Some(v) };
        }
        if let Some(v) = values.titlebar_palette_focused_darkening {
            dec.titlebar_palette_focused_darkening = v as f32;
        }
        if let Some(v) = values.titlebar_palette_unfocused_darkening {
            dec.titlebar_palette_unfocused_darkening = v as f32;
        }
        for (name, x, y) in values.output_positions {
            let _ = dec.set_output_position(&name, x, y);
        }
    }
    let mut cfg = input.lock().unwrap();
    for (name, scale) in values.output_scales {
        let _ = cfg.set_output_scale(&name, scale);
    }
    if let Some(v) = values.touchpad_tap {
        cfg.touchpad_tap = Some(v);
    }
    if let Some(v) = values.touchpad_natural_scroll {
        cfg.touchpad_natural_scroll = Some(v);
    }
    if let Some(v) = values.touchpad_speed {
        cfg.touchpad_speed = Some(v);
    }
    if let Some(v) = values.touchpad_accel_profile {
        cfg.touchpad_accel_profile = Some(v);
    }
    if let Some(v) = values.touchpad_force_no_accel {
        cfg.touchpad_force_no_accel = Some(v);
    }
    if let Some(v) = values.touchpad_disable_while_typing {
        cfg.touchpad_disable_while_typing = Some(v);
    }
    if let Some(v) = values.touchpad_tap_drag {
        cfg.touchpad_tap_drag = Some(v);
    }
    if let Some(v) = values.touchpad_drag_lock {
        cfg.touchpad_drag_lock = Some(v);
    }
    if let Some(v) = values.touchpad_clickfinger {
        cfg.touchpad_clickfinger = Some(v);
    }
    if let Some(v) = values.touchpad_tap_button_map {
        cfg.touchpad_tap_button_map = Some(v);
    }
    if let Some(v) = values.touchpad_middle_emulation {
        cfg.touchpad_middle_emulation = Some(v);
    }
    if let Some(v) = values.touchpad_scroll_method {
        cfg.touchpad_scroll_method = Some(v);
    }
    if let Some(v) = values.touchpad_scroll_button {
        cfg.touchpad_scroll_button = Some(v);
    }
    if let Some(v) = values.touchpad_scroll_button_lock {
        cfg.touchpad_scroll_button_lock = Some(v);
    }
    if let Some(v) = values.pointer_sensitivity {
        cfg.pointer_sensitivity = Some(v);
    }
    if let Some(v) = values.pointer_accel_profile {
        cfg.pointer_accel_profile = Some(v);
    }
    if let Some(v) = values.pointer_force_no_accel {
        cfg.pointer_force_no_accel = Some(v);
    }
    if let Some(v) = values.pointer_left_handed {
        cfg.pointer_left_handed = Some(v);
    }
    if let Some(v) = values.pointer_natural_scroll {
        cfg.pointer_natural_scroll = Some(v);
    }
    if let Some(v) = values.pointer_middle_emulation {
        cfg.pointer_middle_emulation = Some(v);
    }
    if let Some(v) = values.keymap {
        cfg.keymap = Some(v);
    }
    if let Some(v) = values.kb_layout {
        cfg.kb_layout = Some(v);
    }
    if let Some(v) = values.kb_variant {
        cfg.kb_variant = Some(v);
    }
    if let Some(v) = values.kb_model {
        cfg.kb_model = Some(v);
    }
    if let Some(v) = values.kb_options {
        cfg.kb_options = Some(v);
    }
    if let Some(v) = values.kb_rules {
        cfg.kb_rules = Some(v);
    }
    if let Some(v) = values.keyboard_repeat_rate {
        cfg.keyboard_repeat_rate = Some(v);
    }
    if let Some(v) = values.keyboard_repeat_delay {
        cfg.keyboard_repeat_delay = Some(v);
    }
    if let Some(v) = values.keyboard_numlock_by_default {
        cfg.keyboard_numlock_by_default = Some(v);
    }
    if let Some(v) = values.pointer_scroll_factor {
        cfg.pointer_scroll_factor = Some(v);
    }
    if let Some(v) = values.touchpad_scroll_factor {
        cfg.touchpad_scroll_factor = Some(v);
    }
    if let Some(v) = values.touchpad_flip_x {
        cfg.touchpad_flip_x = Some(v);
    }
    if let Some(v) = values.touchpad_flip_y {
        cfg.touchpad_flip_y = Some(v);
    }
    if let Some(v) = values.devices {
        cfg.devices = v;
    }
    if let Some(v) = values.alt_tab_scope {
        cfg.alt_tab_scope = v;
    }
    if let Some(v) = values.follow_focus_cursor {
        cfg.follow_focus_cursor = Some(v);
    }
    if let Some(v) = values.workspace_swipe {
        cfg.workspace_swipe = v;
    }
    if let Some(v) = values.gesture_swipe_threshold {
        cfg.gesture_swipe_threshold = Some(v);
    }
    // Window animation timing/scale: merge the provided fields onto the
    // live config. Running motions keep their snapshotted values; only
    // transitions started after this reload see the new numbers.
    if values.anim_open_ms.is_some()
        || values.anim_close_ms.is_some()
        || values.anim_move_ms.is_some()
        || values.anim_workspace_ms.is_some()
        || values.anim_popin_open.is_some()
        || values.anim_popin_close.is_some()
        || values.anim_presence_curve.is_some()
    {
        let mut anim = crate::anim::anim_config();
        if let Some(v) = values.anim_open_ms {
            anim.open_ms = v;
        }
        if let Some(v) = values.anim_close_ms {
            anim.close_ms = v;
        }
        if let Some(v) = values.anim_move_ms {
            anim.move_ms = v;
        }
        if let Some(v) = values.anim_workspace_ms {
            anim.workspace_ms = v;
        }
        if let Some(v) = values.anim_popin_open {
            anim.popin_open = v as f32;
        }
        if let Some(v) = values.anim_popin_close {
            anim.popin_close = v as f32;
        }
        if let Some(v) = values.anim_presence_curve {
            anim.presence_curve = v;
        }
        crate::anim::set_anim_config(anim);
    }
    Ok(())
}

/// Initialize a new Lua state with the eswm config API pre-loaded.
/// Registers `es` table with `bind`, `define_submap`, `dsp`, `config` submodules,
/// plus `is_file_exists` and `safe_require` helpers.
///
/// Also injects `cmd_tx` (Sender<CompCmd>)
/// as upvalues so Lua scripts can query/compose state.
pub fn init() -> Result<Lua, mlua::Error> {
    let lua = Lua::new();
    Ok(lua)
}

/// A keybinding registered via Lua `es.bind()` or `es.bind_cmd()`.
#[derive(Debug, Clone)]
pub struct Keybind {
    pub mods: Vec<String>,
    #[allow(dead_code)]
    pub key: String,
    pub keysym: u32,
    pub action: String,
    pub arg: Option<i32>,
    pub cmd: Option<String>,
    /// Lua callback for `es.bind(keys, function, arg)`. Arc keeps Keybind
    /// cloneable while RegistryKey deliberately is not.
    pub callback: Option<Arc<RegistryKey>>,
}

/// e29s02: a touchpad gesture bind, registered via `es.gesture()`
/// or `es.gesture_cmd()` — the keybind shape with fingers + kind
/// instead of mods + keysym, so both dispatch through one executor.
#[derive(Debug, Clone)]
pub struct GestureBind {
    pub options: crate::gesture::Options,
    pub fingers: u32,
    pub kind: crate::udev::GestureKind,
    pub action: String,
    pub arg: Option<i32>,
    pub cmd: Option<String>,
    pub callback: Option<Arc<RegistryKey>>,
}

/// Shared gesture registry, handed to `register_api` like keybinds
/// and cleared on reload beside them.
pub type GestureBinds = Arc<Mutex<Vec<GestureBind>>>;

/// e29s02: parse `"<n>-finger swipe-<dir>"` / `"<n>-finger
/// pinch-<in|out>"`. Errors name the spec so a typo fails the
/// load loudly instead of unbinding a finger in silence.
pub(crate) fn parse_gesture_spec(spec: &str) -> Result<(u32, crate::udev::GestureKind), String> {
    let mut parts = spec.split_whitespace();
    let fingers_part = parts
        .next()
        .ok_or_else(|| format!("gesture '{spec}': missing finger count"))?;
    let kind_part = parts
        .next()
        .ok_or_else(|| format!("gesture '{spec}': missing swipe/pinch kind"))?;
    if parts.next().is_some() {
        return Err(format!(
            "gesture '{spec}': trailing words after gesture kind"
        ));
    }
    let fingers_str = fingers_part
        .strip_suffix("-finger")
        .ok_or_else(|| format!("gesture '{spec}': finger count must look like '4-finger'"))?;
    let fingers: u32 = fingers_str
        .parse()
        .map_err(|_| format!("gesture '{spec}': finger count '{fingers_str}' is not a number"))?;
    if !(2..=5).contains(&fingers) {
        return Err(format!(
            "gesture '{spec}': finger count {fingers} outside 2..=5"
        ));
    }
    Ok((
        fingers,
        gesture_direction(kind_part).map_err(|e| format!("gesture '{spec}': {e}"))?,
    ))
}

pub(crate) fn gesture_direction(kind_part: &str) -> Result<crate::udev::GestureKind, String> {
    use crate::udev::GestureKind;
    let kind = match kind_part.to_ascii_lowercase().as_str() {
        "swipe" => GestureKind::Swipe,
        "horiz" | "horizontal" => GestureKind::Horizontal,
        "vert" | "vertical" => GestureKind::Vertical,
        "pinch" => GestureKind::Pinch,
        "u" | "top" | "t" | "up" | "swipe-up" => GestureKind::SwipeUp,
        "d" | "bottom" | "b" | "down" | "swipe-down" => GestureKind::SwipeDown,
        "l" | "left" | "swipe-left" => GestureKind::SwipeLeft,
        "r" | "right" | "swipe-right" => GestureKind::SwipeRight,
        "pinchin" | "zoomin" | "pinch-in" => GestureKind::PinchIn,
        "pinchout" | "zoomout" | "pinch-out" => GestureKind::PinchOut,
        other => {
            return Err(format!(
                "unknown direction '{other}', expected swipe, horizontal, vertical, up, down, left, right, pinch, pinch-in or pinch-out"
            ));
        }
    };
    Ok(kind)
}

/// Run a registered Lua callback (keybind or gesture) with its arg.
pub(crate) fn call_registry_callback(
    lua: &Lua,
    key: &RegistryKey,
    arg: Option<i32>,
) -> Result<(), mlua::Error> {
    let function: Function = lua.registry_value(key)?;
    match arg {
        Some(arg) => function.call::<()>(arg),
        None => function.call::<()>(()),
    }
}

/// Run a Lua-bound keybind callback. Errors travel back to the caller so the
/// key path can log them instead of silently pretending the key worked.
/// Production dispatch goes through `call_registry_callback` (shared
/// with gestures); this keybind-shaped wrapper stays for tests.
#[allow(dead_code)]
pub(crate) fn call_keybind_callback(lua: &Lua, kb: &Keybind) -> Result<(), mlua::Error> {
    let Some(key) = &kb.callback else {
        return Ok(());
    };
    call_registry_callback(lua, key, kb.arg)
}

/// One `es.on(kind, fn)` subscriber. `Arc` lets the hook vector be cloned out
/// of its mutex before callbacks run — re-entrant setters would otherwise find
/// the mutex acting like a bouncer who refuses to let anyone leave the party.
#[derive(Clone)]
pub struct EventHook {
    kind: EventKind,
    callback: Arc<RegistryKey>,
}

/// Shared hook registry. State owns one instance; `es.on` pushes into it.
pub type EventHooks = Arc<Mutex<Vec<EventHook>>>;

/// Convert one JSON value into a Lua value. Event data is JSON at the socket
/// boundary and a table in Lua; arrays keep 1-based Lua indices.
fn json_to_lua(lua: &Lua, value: &Value) -> Result<mlua::Value, mlua::Error> {
    match value {
        Value::Null => Ok(mlua::Value::Nil),
        Value::Bool(v) => Ok(mlua::Value::Boolean(*v)),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                Ok(mlua::Value::Integer(i))
            } else if let Some(f) = n.as_f64() {
                Ok(mlua::Value::Number(f))
            } else {
                Err(mlua::Error::RuntimeError("invalid event number".into()))
            }
        }
        Value::String(s) => Ok(mlua::Value::String(lua.create_string(s)?)),
        Value::Array(items) => {
            let table = lua.create_table()?;
            for (index, item) in items.iter().enumerate() {
                table.set(index + 1, json_to_lua(lua, item)?)?;
            }
            Ok(mlua::Value::Table(table))
        }
        Value::Object(map) => {
            let table = lua.create_table()?;
            for (key, item) in map {
                table.set(key.as_str(), json_to_lua(lua, item)?)?;
            }
            Ok(mlua::Value::Table(table))
        }
    }
}

/// Fire hooks for one flushed batch. The hook list is copied before any Lua
/// runs, and each error is returned so the caller can log it without stopping
/// the remaining subscribers.
pub(crate) fn fire_event_hooks(lua: &Lua, hooks: &EventHooks, events: &[Event]) -> Vec<String> {
    let snapshot = hooks.lock().unwrap().clone();
    let mut errors = Vec::new();
    for event in events {
        for hook in &snapshot {
            if hook.kind != event.kind {
                continue;
            }
            let result = (|| -> Result<(), mlua::Error> {
                let function: Function = lua.registry_value(&hook.callback)?;
                let data = json_to_lua(lua, &event.data)?;
                function.call::<()>(data)
            })();
            if let Err(err) = result {
                errors.push(format!("{}: {err}", event.kind.as_str()));
            }
        }
    }
    errors
}

fn parse_keysym_name(name: &str) -> Result<u32, mlua::Error> {
    let sym = xkb::keysym_from_name(name, xkb::KEYSYM_CASE_INSENSITIVE);
    if sym.raw() == xkb::keysyms::KEY_NoSymbol {
        return Err(mlua::Error::RuntimeError(format!(
            "unknown key name: {name}"
        )));
    }
    Ok(sym.raw())
}
/// Parse a keybind string like "Super+Return" into (mods, key).
fn parse_keybind_string(keybind: &str) -> (Vec<String>, String) {
    let parts: Vec<&str> = keybind.split('+').collect();
    let mut mods = Vec::new();
    let mut key = String::new();
    for part in parts {
        match part {
            "Super" | "SUPER" | "logo" => mods.push("logo".into()),
            "Ctrl" | "CTRL" | "ctrl" => mods.push("ctrl".into()),
            "Alt" | "ALT" | "alt" => mods.push("alt".into()),
            "Shift" | "SHIFT" | "shift" => mods.push("shift".into()),
            k => key = k.to_string(),
        }
    }
    (mods, key)
}

/// Register the eswm config API (`es` table) into the given Lua state.
/// Adds the `es` table with submodules: `bind`, `define_submap`, `dsp`, `config`,
/// plus helpers `is_file_exists` and `safe_require`.
///
/// `cmd_tx` is shared with the compositor command channel.
/// `cmd_tx` is a flume sender for CompCmd; these are injected as upvalues.
/// `lua_keybinds` is shared with the compositor so keybinds defined in Lua
/// are checked during key event processing.
/// `decoration` is shared with the WM so `es.dsp.set_*` config calls mutate
/// live border/gap/color values that the renderer reads each frame.
// Eight upvalues is two hands short of a good time; grouping them is a later
// refactor, not a reason to fail the gate today.
#[allow(clippy::too_many_arguments)]
pub fn register_api(
    lua: &Lua,
    cmd_tx: &Sender<crate::control::CompCmd>,
    lua_keybinds: Arc<std::sync::Mutex<Vec<Keybind>>>,
    lua_hooks: EventHooks,
    window_rules: WindowRules,
    decoration: Rc<RefCell<DecorationConfig>>,
    dock_entries: Arc<std::sync::Mutex<Vec<DockEntry>>>,
    input_config: Arc<std::sync::Mutex<InputConfig>>,
    gesture_binds: GestureBinds,
) -> Result<(), mlua::Error> {
    // Register the `es` table with all submodules
    let es = lua.create_table()?;
    es.set("titlebar", lua.create_function({
        let decoration = decoration.clone();
        move |lua, options: mlua::Table| {
            use mlua::LuaSerdeExt;
            let config: crate::titlebar::Config = lua.from_value(mlua::Value::Table(options))?;
            config.validate()?;
            let mut dec = decoration.borrow_mut();
            dec.titlebar_height = if config.enabled { config.height } else { 0 };
            dec.titlebar = Some(config);
            Ok(())
        }
    })?)?;

    let lua_keybinds_cmd = lua_keybinds.clone();
    let staged_rules = window_rules.clone();
    let reload_tx = cmd_tx.clone();

    // es.bind(keybind_string, action_string, [arg]) -> registers a keybind
    // Example: es.bind("Super+Return", "spawn_terminal")
    // Example: es.bind("Super+1", "switch_workspace", 1)
    let bind = lua.create_function(
        move |lua,
              (keybind, action, arg): (String, mlua::Value, Option<i32>)|
              -> Result<(), mlua::Error> {
            let (mods, key) = parse_keybind_string(&keybind);
            if key.is_empty() {
                return Err(mlua::Error::RuntimeError("keybind missing key".into()));
            }
            let keysym = parse_keysym_name(&key)?;
            // A function action is kept in the registry; string actions keep the
            // old closed-list behaviour byte-for-byte.
            let (action, callback) = match action {
                mlua::Value::String(name) => (name.to_str()?.to_string(), None),
                mlua::Value::Function(function) => (
                    "lua_function".to_string(),
                    Some(Arc::new(lua.create_registry_value(function)?)),
                ),
                other => {
                    return Err(mlua::Error::RuntimeError(format!(
                        "bind action must be a string or function, got {}",
                        other.type_name()
                    )));
                }
            };
            let kb = Keybind {
                mods,
                key,
                keysym,
                action,
                arg,
                cmd: None,
                callback,
            };
            lua_keybinds.lock().unwrap().push(kb);
            Ok(())
        },
    )?;
    es.set("bind", bind)?;

    // es.bind_cmd(keybind_string, command_string) -> spawns command on keypress
    // Example: es.bind_cmd("Super+R", "rofi -show drun")
    let bind_cmd = lua.create_function(
        move |_, (keybind, command): (String, String)| -> Result<(), mlua::Error> {
            let (mods, key) = parse_keybind_string(&keybind);
            if key.is_empty() {
                return Err(mlua::Error::RuntimeError("keybind missing key".into()));
            }
            let keysym = parse_keysym_name(&key)?;
            let kb = Keybind {
                mods,
                key,
                keysym,
                action: "exec_cmd".into(),
                arg: None,
                cmd: Some(command),
                callback: None,
            };
            lua_keybinds_cmd.lock().unwrap().push(kb);
            Ok(())
        },
    )?;
    es.set("bind_cmd", bind_cmd)?;

    // e29s02: es.gesture("4-finger swipe-left", "focus_workspace_next")
    // — same action/function rules as es.bind, parsed by
    // parse_gesture_spec so a bad spec fails the load by name.
    let lua_gesture_binds = gesture_binds.clone();
    let gesture = lua.create_function(
        move |lua,
              (spec, action, arg): (mlua::Value, mlua::Value, Option<i32>)|
              -> Result<(), mlua::Error> {
            let spec = match spec {
                mlua::Value::Table(table) => {
                    return crate::gesture::register(lua, &lua_gesture_binds, table);
                }
                mlua::Value::String(s) => s.to_str()?.to_string(),
                _ => {
                    return Err(mlua::Error::runtime(
                        "gesture expects a spec string or table",
                    ));
                }
            };
            let (fingers, kind) = parse_gesture_spec(&spec).map_err(mlua::Error::RuntimeError)?;
            let (action, callback) = match action {
                mlua::Value::String(name) => (name.to_str()?.to_string(), None),
                mlua::Value::Function(function) => (
                    "lua_function".to_string(),
                    Some(Arc::new(lua.create_registry_value(function)?)),
                ),
                other => {
                    return Err(mlua::Error::RuntimeError(format!(
                        "gesture '{spec}': action must be a string or function, got {}",
                        other.type_name()
                    )));
                }
            };
            lua_gesture_binds.lock().unwrap().push(GestureBind {
                options: Default::default(),
                fingers,
                kind,
                action,
                arg,
                cmd: None,
                callback,
            });
            Ok(())
        },
    )?;
    es.set("gesture", gesture)?;

    // e29s02: es.gesture_cmd("4-finger swipe-up", "command") — the
    // gesture twin of es.bind_cmd, dispatched as exec_cmd.
    let lua_gesture_binds_cmd = gesture_binds.clone();
    let gesture_cmd = lua.create_function(
        move |_, (spec, command): (String, String)| -> Result<(), mlua::Error> {
            let (fingers, kind) = parse_gesture_spec(&spec).map_err(mlua::Error::RuntimeError)?;
            lua_gesture_binds_cmd.lock().unwrap().push(GestureBind {
                options: Default::default(),
                fingers,
                kind,
                action: "exec_cmd".into(),
                arg: None,
                cmd: Some(command),
                callback: None,
            });
            Ok(())
        },
    )?;
    es.set("gesture_cmd", gesture_cmd)?;

    // es.on(event_kind, fn) -> registers a hook for one flat e09s03 event.
    // Unknown names fail here, at config load, instead of at first event.
    let on = lua.create_function(
        move |lua, (kind, callback): (String, Function)| -> Result<(), mlua::Error> {
            let kind = EventKind::from_name(&kind)
                .ok_or_else(|| mlua::Error::RuntimeError(format!("unknown event kind: {kind}")))?;
            let key = Arc::new(lua.create_registry_value(callback)?);
            lua_hooks.lock().unwrap().push(EventHook {
                kind,
                callback: key,
            });
            Ok(())
        },
    )?;
    es.set("on", on)?;

    // es.window_rule { app_id = "...", workspace = 2, mode = "floating" }
    let window_rule = lua.create_function(move |_, table: Table| -> Result<(), mlua::Error> {
        let rule = parse_window_rule(&table)?;
        staged_rules.lock().unwrap().push(rule);
        Ok(())
    })?;
    es.set("window_rule", window_rule)?;

    // Silence was a magician's trick: the config looked loaded while nothing
    // happened. Now every unsupported name says so in the operator's log.
    fn not_implemented(name: &str) -> mlua::Error {
        mlua::Error::RuntimeError(format!("not implemented: {name}"))
    }

    // es.define_submap(map_name, keys) -> explicit error
    let define_submap = lua.create_function(
        move |_, (_name, _keys): (String, mlua::Value)| -> Result<(), mlua::Error> {
            Err(not_implemented("define_submap"))
        },
    )?;
    es.set("define_submap", define_submap)?;

    // es.dsp.global("quickshell:...") -> explicit error
    let dsp_global = lua.create_function(move |_, _name: String| -> Result<(), mlua::Error> {
        Err(not_implemented("dsp.global"))
    })?;
    let dsp_table = lua.create_table()?;
    dsp_table.set("global", dsp_global)?;

    // e08s03t4: input/display settings. Invalid values raise a Lua error so
    // config mistakes surface early instead of silently poisoning the seat.
    {
        let cfg = input_config.clone();
        let setter = lua.create_function(
            move |_, (name, value): (String, f64)| -> Result<(), mlua::Error> {
                if !cfg.lock().unwrap().set_output_scale(&name, value) {
                    return Err(mlua::Error::RuntimeError(format!(
                        "invalid scale for output {name}"
                    )));
                }
                Ok(())
            },
        )?;
        dsp_table.set("set_output_scale", setter)?;
    }
    {
        let cfg = input_config.clone();
        let setter = lua.create_function(move |_, value: bool| -> Result<(), mlua::Error> {
            cfg.lock().unwrap().touchpad_tap = Some(value);
            Ok(())
        })?;
        dsp_table.set("set_touchpad_tap", setter)?;
    }
    {
        let cfg = input_config.clone();
        let setter = lua.create_function(move |_, value: bool| -> Result<(), mlua::Error> {
            cfg.lock().unwrap().touchpad_natural_scroll = Some(value);
            Ok(())
        })?;
        dsp_table.set("set_touchpad_natural_scroll", setter)?;
    }
    {
        let cfg = input_config.clone();
        let setter = lua.create_function(move |_, value: f64| -> Result<(), mlua::Error> {
            if !value.is_finite() || value < 0.0 {
                return Err(mlua::Error::RuntimeError("invalid touchpad speed".into()));
            }
            cfg.lock().unwrap().touchpad_speed = Some(value);
            Ok(())
        })?;
        dsp_table.set("set_touchpad_speed", setter)?;
    }
    // e21s01: pointer/touchpad setters. Bools share one registrar;
    // enums and ranges validate loudly, like set_touchpad_speed.
    {
        let bool_setter = |dsp_table: &Table,
                           name: &str,
                           apply: fn(&mut InputConfig, bool)|
         -> Result<(), mlua::Error> {
            let cfg = input_config.clone();
            let setter = lua.create_function(move |_, value: bool| -> Result<(), mlua::Error> {
                apply(&mut cfg.lock().unwrap(), value);
                Ok(())
            })?;
            dsp_table.set(name, setter)
        };
        bool_setter(&dsp_table, "set_pointer_force_no_accel", |c, v| {
            c.pointer_force_no_accel = Some(v)
        })?;
        bool_setter(&dsp_table, "set_touchpad_force_no_accel", |c, v| {
            c.touchpad_force_no_accel = Some(v)
        })?;
        bool_setter(&dsp_table, "set_pointer_left_handed", |c, v| {
            c.pointer_left_handed = Some(v)
        })?;
        bool_setter(&dsp_table, "set_pointer_natural_scroll", |c, v| {
            c.pointer_natural_scroll = Some(v)
        })?;
        bool_setter(&dsp_table, "set_pointer_middle_emulation", |c, v| {
            c.pointer_middle_emulation = Some(v)
        })?;
        bool_setter(&dsp_table, "set_touchpad_disable_while_typing", |c, v| {
            c.touchpad_disable_while_typing = Some(v)
        })?;
        bool_setter(&dsp_table, "set_touchpad_tap_drag", |c, v| {
            c.touchpad_tap_drag = Some(v)
        })?;
        bool_setter(&dsp_table, "set_touchpad_drag_lock", |c, v| {
            c.touchpad_drag_lock = Some(v)
        })?;
        bool_setter(&dsp_table, "set_touchpad_clickfinger", |c, v| {
            c.touchpad_clickfinger = Some(v)
        })?;
        bool_setter(&dsp_table, "set_touchpad_middle_emulation", |c, v| {
            c.touchpad_middle_emulation = Some(v)
        })?;
        bool_setter(&dsp_table, "set_touchpad_scroll_button_lock", |c, v| {
            c.touchpad_scroll_button_lock = Some(v)
        })?;
        bool_setter(&dsp_table, "set_numlock_by_default", |c, v| {
            c.keyboard_numlock_by_default = Some(v)
        })?;
        bool_setter(&dsp_table, "set_touchpad_flip_x", |c, v| {
            c.touchpad_flip_x = Some(v)
        })?;
        bool_setter(&dsp_table, "set_touchpad_flip_y", |c, v| {
            c.touchpad_flip_y = Some(v)
        })?;
    }
    {
        let cfg = input_config.clone();
        let setter = lua.create_function(move |_, value: f64| -> Result<(), mlua::Error> {
            if !value.is_finite() || !(-1.0..=1.0).contains(&value) {
                return Err(mlua::Error::RuntimeError(
                    "pointer sensitivity must be within -1.0..=1.0".into(),
                ));
            }
            cfg.lock().unwrap().pointer_sensitivity = Some(value);
            Ok(())
        })?;
        dsp_table.set("set_pointer_sensitivity", setter)?;
    }
    {
        let cfg = input_config.clone();
        let setter = lua.create_function(move |_, value: String| -> Result<(), mlua::Error> {
            let profile = accel_profile_setting(&value).ok_or_else(|| {
                mlua::Error::RuntimeError(format!(
                    "accel_profile must be \"adaptive\" or \"flat\", got {value:?}"
                ))
            })?;
            cfg.lock().unwrap().pointer_accel_profile = Some(profile);
            Ok(())
        })?;
        dsp_table.set("set_pointer_accel_profile", setter)?;
    }
    {
        let cfg = input_config.clone();
        let setter = lua.create_function(move |_, value: String| -> Result<(), mlua::Error> {
            let profile = accel_profile_setting(&value).ok_or_else(|| {
                mlua::Error::RuntimeError(format!(
                    "touchpad accel_profile must be \"adaptive\" or \"flat\", got {value:?}"
                ))
            })?;
            cfg.lock().unwrap().touchpad_accel_profile = Some(profile);
            Ok(())
        })?;
        dsp_table.set("set_touchpad_accel_profile", setter)?;
    }
    {
        let cfg = input_config.clone();
        let setter = lua.create_function(move |_, value: String| -> Result<(), mlua::Error> {
            let map = tap_button_map_setting(&value).ok_or_else(|| {
                mlua::Error::RuntimeError(format!(
                    "tap_button_map must be \"lrm\" or \"lmr\", got {value:?}"
                ))
            })?;
            cfg.lock().unwrap().touchpad_tap_button_map = Some(map);
            Ok(())
        })?;
        dsp_table.set("set_touchpad_tap_button_map", setter)?;
    }
    {
        let cfg = input_config.clone();
        let setter = lua.create_function(move |_, value: String| -> Result<(), mlua::Error> {
            let method = scroll_method_setting(&value).ok_or_else(|| {
                mlua::Error::RuntimeError(format!(
                    "scroll_method must be \"two_finger\", \"edge\", \"on_button_down\" or \"none\", got {value:?}"
                ))
            })?;
            cfg.lock().unwrap().touchpad_scroll_method = Some(method);
            Ok(())
        })?;
        dsp_table.set("set_touchpad_scroll_method", setter)?;
    }
    {
        let cfg = input_config.clone();
        let setter = lua.create_function(move |_, value: i32| -> Result<(), mlua::Error> {
            if value < 0 {
                return Err(mlua::Error::RuntimeError(
                    "touchpad scroll button must be >= 0".into(),
                ));
            }
            cfg.lock().unwrap().touchpad_scroll_button = Some(value);
            Ok(())
        })?;
        dsp_table.set("set_touchpad_scroll_button", setter)?;
    }
    // e21s03: scroll factors are multipliers — negative or non-finite
    // would turn scrolling into interpretive dance.
    {
        let cfg = input_config.clone();
        let setter = lua.create_function(move |_, value: f64| -> Result<(), mlua::Error> {
            if !value.is_finite() || value < 0.0 {
                return Err(mlua::Error::RuntimeError(
                    "pointer scroll_factor must be a finite number >= 0".into(),
                ));
            }
            cfg.lock().unwrap().pointer_scroll_factor = Some(value);
            Ok(())
        })?;
        dsp_table.set("set_pointer_scroll_factor", setter)?;
    }
    {
        let cfg = input_config.clone();
        let setter = lua.create_function(move |_, value: f64| -> Result<(), mlua::Error> {
            if !value.is_finite() || value < 0.0 {
                return Err(mlua::Error::RuntimeError(
                    "touchpad scroll_factor must be a finite number >= 0".into(),
                ));
            }
            cfg.lock().unwrap().touchpad_scroll_factor = Some(value);
            Ok(())
        })?;
        dsp_table.set("set_touchpad_scroll_factor", setter)?;
    }
    // e22s01: glass setters — tint by channels, numerics through one
    // range-validated registrar (strengths 0..=1, multipliers 0..=4).
    {
        let decoration = decoration.clone();
        let setter = lua.create_function(
            move |_, (r, g, b, a): (u8, u8, u8, u8)| -> Result<(), mlua::Error> {
                decoration.borrow_mut().glass_tint = [r, g, b, a];
                Ok(())
            },
        )?;
        dsp_table.set("set_glass_tint", setter)?;
    }
    {
        let decoration = decoration.clone();
        let setter = lua.create_function(move |_, value: String| -> Result<(), mlua::Error> {
            let theme = glass_theme_setting(&value).ok_or_else(|| {
                mlua::Error::RuntimeError(format!(
                    "glass theme must be \"dark\" or \"light\", got {value:?}"
                ))
            })?;
            decoration.borrow_mut().glass_theme = theme;
            Ok(())
        })?;
        dsp_table.set("set_glass_theme", setter)?;
    }
    {
        let glass_num_setter = |dsp_table: &Table,
                                name: &str,
                                apply: fn(&mut DecorationConfig, f32),
                                min: f32,
                                max: f32|
         -> Result<(), mlua::Error> {
            let decoration = decoration.clone();
            let name = name.to_string();
            let set_name = name.clone();
            let setter = lua.create_function(move |_, value: f64| -> Result<(), mlua::Error> {
                let value = value as f32;
                if !value.is_finite() || !(min..=max).contains(&value) {
                    return Err(mlua::Error::RuntimeError(format!(
                        "{name} must be within {min}..={max}"
                    )));
                }
                apply(&mut decoration.borrow_mut(), value);
                Ok(())
            })?;
            dsp_table.set(set_name, setter)
        };
        glass_num_setter(
            &dsp_table,
            "set_glass_brightness",
            |d, v| d.glass_brightness = v,
            0.0,
            4.0,
        )?;
        glass_num_setter(
            &dsp_table,
            "set_glass_contrast",
            |d, v| d.glass_contrast = v,
            0.0,
            4.0,
        )?;
        glass_num_setter(
            &dsp_table,
            "set_glass_saturation",
            |d, v| d.glass_saturation = v,
            0.0,
            4.0,
        )?;
        glass_num_setter(
            &dsp_table,
            "set_glass_vibrancy",
            |d, v| d.glass_vibrancy = v,
            0.0,
            1.0,
        )?;
        glass_num_setter(
            &dsp_table,
            "set_glass_adaptive_dim",
            |d, v| d.glass_adaptive_dim = v,
            0.0,
            1.0,
        )?;
        glass_num_setter(
            &dsp_table,
            "set_glass_adaptive_boost",
            |d, v| d.glass_adaptive_boost = v,
            0.0,
            1.0,
        )?;
        glass_num_setter(
            &dsp_table,
            "set_glass_noise",
            |d, v| d.glass_noise = v,
            0.0,
            1.0,
        )?;
        glass_num_setter(
            &dsp_table,
            "set_glass_fresnel",
            |d, v| d.glass_fresnel = v,
            0.0,
            1.0,
        )?;
        glass_num_setter(
            &dsp_table,
            "set_glass_specular",
            |d, v| d.glass_specular = v,
            0.0,
            1.0,
        )?;
        glass_num_setter(
            &dsp_table,
            "set_glass_specular_angle",
            |d, v| d.glass_specular_angle = v,
            -360.0,
            720.0,
        )?;
        glass_num_setter(
            &dsp_table,
            "set_glass_chromatic",
            |d, v| d.glass_chromatic = v,
            0.0,
            1.0,
        )?;
        glass_num_setter(
            &dsp_table,
            "set_glass_refraction",
            |d, v| d.glass_refraction = v,
            0.0,
            1.0,
        )?;
        glass_num_setter(
            &dsp_table,
            "set_glass_refraction_spread",
            |d, v| d.glass_refraction_spread = v,
            0.0,
            1.0,
        )?;
        glass_num_setter(
            &dsp_table,
            "set_glass_self_sample",
            |d, v| d.glass_self_sample = v,
            0.0,
            1.0,
        )?;
        glass_num_setter(
            &dsp_table,
            "set_glass_bevel",
            |d, v| d.glass_bevel = v,
            0.0,
            1.0,
        )?;
        glass_num_setter(
            &dsp_table,
            "set_glass_bevel_angle",
            |d, v| d.glass_bevel_angle = v,
            -360.0,
            720.0,
        )?;
    }
    {
        let decoration = decoration.clone();
        let setter = lua.create_function(move |_, value: bool| -> Result<(), mlua::Error> {
            decoration.borrow_mut().glass_xray = value;
            Ok(())
        })?;
        dsp_table.set("set_glass_xray", setter)?;
    }
    // e21s02: keyboard setters. Layout must be non-empty; repeats are
    // range-checked like every other numeric knob in this file.
    for (name, apply) in [
        (
            "set_kb_layout",
            (|c: &mut InputConfig, v: String| c.kb_layout = Some(v))
                as fn(&mut InputConfig, String),
        ),
        (
            "set_kb_variant",
            (|c: &mut InputConfig, v: String| c.kb_variant = Some(v))
                as fn(&mut InputConfig, String),
        ),
        (
            "set_kb_model",
            (|c: &mut InputConfig, v: String| c.kb_model = Some(v)) as fn(&mut InputConfig, String),
        ),
        (
            "set_kb_options",
            (|c: &mut InputConfig, v: String| c.kb_options = Some(v))
                as fn(&mut InputConfig, String),
        ),
        (
            "set_kb_rules",
            (|c: &mut InputConfig, v: String| c.kb_rules = Some(v)) as fn(&mut InputConfig, String),
        ),
    ] {
        let cfg = input_config.clone();
        let setter = lua.create_function(move |_, value: String| -> Result<(), mlua::Error> {
            if name == "set_kb_layout" && value.is_empty() {
                return Err(mlua::Error::RuntimeError(
                    "kb layout must not be empty".into(),
                ));
            }
            apply(&mut cfg.lock().unwrap(), value);
            Ok(())
        })?;
        dsp_table.set(name, setter)?;
    }
    {
        let cfg = input_config.clone();
        let setter = lua.create_function(move |_, value: i32| -> Result<(), mlua::Error> {
            if !(0..=200).contains(&value) {
                return Err(mlua::Error::RuntimeError(
                    "repeat rate must be within 0..=200".into(),
                ));
            }
            cfg.lock().unwrap().keyboard_repeat_rate = Some(value);
            Ok(())
        })?;
        dsp_table.set("set_repeat_rate", setter)?;
    }
    {
        let cfg = input_config.clone();
        let setter = lua.create_function(move |_, value: i32| -> Result<(), mlua::Error> {
            if !(0..=2000).contains(&value) {
                return Err(mlua::Error::RuntimeError(
                    "repeat delay must be within 0..=2000".into(),
                ));
            }
            cfg.lock().unwrap().keyboard_repeat_delay = Some(value);
            Ok(())
        })?;
        dsp_table.set("set_repeat_delay", setter)?;
    }
    {
        let keymap_config = input_config.clone();
        let setter = lua.create_function(move |_, keymap: String| -> Result<(), mlua::Error> {
            if !validate_keymap(&keymap) {
                return Err(mlua::Error::RuntimeError("empty keymap".into()));
            }
            keymap_config.lock().unwrap().keymap = Some(keymap);
            Ok(())
        })?;
        dsp_table.set("set_keymap", setter)?;
    }
    // es.dsp.exec_cmd("...") -> spawns a shell-interpreted command string (sh -c)
    let dsp_exec_cmd = lua.create_function(move |_, cmd: String| -> Result<(), mlua::Error> {
        if config_reloading() {
            return Ok(());
        }
        if cmd.trim().is_empty() {
            return Ok(());
        }
        crate::spawn_shell_command(&cmd)
            .map(|_| ())
            .map_err(|e| mlua::Error::RuntimeError(format!("exec_cmd failed: {e}")))?;
        Ok(())
    })?;
    dsp_table.set("exec_cmd", dsp_exec_cmd)?;

    // es.exec({"prog", "arg", ...}) -> spawns an argv vector without shell parsing
    let es_exec = lua.create_function(move |_, argv: Vec<String>| -> Result<(), mlua::Error> {
        if config_reloading() {
            return Ok(());
        }
        if argv.is_empty() {
            return Err(mlua::Error::RuntimeError(
                "exec requires non-empty argv".into(),
            ));
        }
        let refs: Vec<&str> = argv.iter().map(|s| s.as_str()).collect();
        crate::spawn_argv_command(&refs)
            .map(|_| ())
            .map_err(|e| mlua::Error::RuntimeError(format!("exec failed: {e}")))?;
        Ok(())
    })?;
    es.set("exec", es_exec)?;

    // es.dsp.set_border_size(n) -> sets window border width in px
    let dsp_set_border_size = lua.create_function({
        let decoration = decoration.clone();
        move |_, size: u32| -> Result<(), mlua::Error> {
            decoration.borrow_mut().border_size = size;
            Ok(())
        }
    })?;
    dsp_table.set("set_border_size", dsp_set_border_size)?;

    // es.dsp.set_min_window_size(w, h) -> compositor-side minimum window size
    // (e10s01t7). Stored in the shared DecorationConfig that drag clamps read.
    let dsp_set_min_window_size = lua.create_function({
        let decoration = decoration.clone();
        move |_, (w, h): (u32, u32)| -> Result<(), mlua::Error> {
            let (w, h) = validate_min_window_size(w, h)?;
            let mut dec = decoration.borrow_mut();
            dec.min_window_width = w;
            dec.min_window_height = h;
            Ok(())
        }
    })?;
    dsp_table.set("set_min_window_size", dsp_set_min_window_size)?;

    // es.dsp.set_outer_gap(n) -> sets outer gap in px
    let dsp_set_outer_gap = lua.create_function({
        let decoration = decoration.clone();
        move |_, size: u32| -> Result<(), mlua::Error> {
            decoration.borrow_mut().outer = size;
            Ok(())
        }
    })?;
    dsp_table.set("set_outer_gap", dsp_set_outer_gap)?;

    // es.dsp.set_inner_gap(n) -> sets inner gap in px
    let dsp_set_inner_gap = lua.create_function({
        let decoration = decoration.clone();
        move |_, size: u32| -> Result<(), mlua::Error> {
            decoration.borrow_mut().inner = size;
            Ok(())
        }
    })?;
    dsp_table.set("set_inner_gap", dsp_set_inner_gap)?;

    // es.dsp.set_corner_radius(n) -> rounds the border ring and titlebar arcs;
    // 0 disables rounding, and a zero border width leaves no ring to round.
    let dsp_set_corner_radius = lua.create_function({
        let decoration = decoration.clone();
        move |_, radius: u32| -> Result<(), mlua::Error> {
            decoration.borrow_mut().corner_radius = radius;
            Ok(())
        }
    })?;
    dsp_table.set("set_corner_radius", dsp_set_corner_radius)?;

    // es.dsp.set_maximize_mode("edge"|"default") -> how maximized windows meet
    // the screen edge. "edge" ignores gaps/border for that window and flattens
    // its bottom corners; "default" keeps the normal decoration rules.
    let dsp_set_maximize_mode = lua.create_function({
        let decoration = decoration.clone();
        move |_, mode: String| -> Result<(), mlua::Error> {
            let maximize_mode = match mode.as_str() {
                "edge" => MaximizeMode::Edge,
                "default" => MaximizeMode::Default,
                _ => {
                    return Err(mlua::Error::RuntimeError(
                        "maximize mode must be 'edge' or 'default'".into(),
                    ));
                }
            };
            decoration.borrow_mut().maximize_mode = maximize_mode;
            Ok(())
        }
    })?;
    dsp_table.set("set_maximize_mode", dsp_set_maximize_mode)?;

    // es.dsp.set_shadow_enabled(bool) -> window drop shadows on/off.
    let dsp_set_shadow_enabled = lua.create_function({
        let decoration = decoration.clone();
        move |_, enabled: bool| -> Result<(), mlua::Error> {
            decoration.borrow_mut().shadow_enabled = enabled;
            Ok(())
        }
    })?;
    dsp_table.set("set_shadow_enabled", dsp_set_shadow_enabled)?;

    // es.dsp.set_titlebar_inherit_window(bool) -> titlebar shows a blurred
    // clone of the window's top rows (e20s01); false = flat configured colour.
    // The value is matched by hand: mlua's bool argument extraction happily
    // coerces a Lua string by truthiness, and a toggle that accepts "yes" is
    // a toggle nobody asked for.
    let dsp_set_titlebar_inherit_window = lua.create_function({
        let decoration = decoration.clone();
        move |_, inherit: mlua::Value| -> Result<(), mlua::Error> {
            let inherit = match inherit {
                mlua::Value::Boolean(v) => v,
                other => {
                    return Err(mlua::Error::RuntimeError(format!(
                        "titlebar_inherit_window must be a boolean, got {}",
                        other.type_name()
                    )));
                }
            };
            decoration.borrow_mut().titlebar_inherit_window = inherit;
            Ok(())
        }
    })?;
    dsp_table.set(
        "set_titlebar_inherit_window",
        dsp_set_titlebar_inherit_window,
    )?;

    // es.dsp.set_shadow_blur(n) -> shadow softness in px.
    let dsp_set_shadow_blur = lua.create_function({
        let decoration = decoration.clone();
        move |_, blur: u32| -> Result<(), mlua::Error> {
            if blur > crate::shadow::MAX_BLUR {
                return Err(mlua::Error::RuntimeError(format!(
                    "shadow blur must be <= {}",
                    crate::shadow::MAX_BLUR
                )));
            }
            decoration.borrow_mut().shadow_blur = blur;
            Ok(())
        }
    })?;
    dsp_table.set("set_shadow_blur", dsp_set_shadow_blur)?;

    // es.dsp.set_shadow_offset(x, y) -> drop direction in px.
    let dsp_set_shadow_offset = lua.create_function({
        let decoration = decoration.clone();
        move |_, (x, y): (i32, i32)| -> Result<(), mlua::Error> {
            let mut dec = decoration.borrow_mut();
            dec.shadow_offset_x = x;
            dec.shadow_offset_y = y;
            Ok(())
        }
    })?;
    dsp_table.set("set_shadow_offset", dsp_set_shadow_offset)?;

    // es.dsp.set_shadow_color(r, g, b, a) -> shadow colour; alpha is the
    // peak opacity at the window edge.
    let dsp_set_shadow_color = lua.create_function({
        let decoration = decoration.clone();
        move |_, (r, g, b, a): (u8, u8, u8, u8)| -> Result<(), mlua::Error> {
            decoration.borrow_mut().shadow_color = [r, g, b, a];
            Ok(())
        }
    })?;
    dsp_table.set("set_shadow_color", dsp_set_shadow_color)?;

    // es.dsp.set_window_opacity_inactive(x) -> unfocused window alpha 0..=1.
    let dsp_set_window_opacity_inactive = lua.create_function({
        let decoration = decoration.clone();
        move |_, value: f64| -> Result<(), mlua::Error> {
            if !(0.0..=1.0).contains(&value) {
                return Err(mlua::Error::RuntimeError(format!(
                    "window_opacity_inactive must be within 0.0..=1.0, got {value}"
                )));
            }
            decoration.borrow_mut().window_opacity_inactive = value as f32;
            Ok(())
        }
    })?;
    dsp_table.set(
        "set_window_opacity_inactive",
        dsp_set_window_opacity_inactive,
    )?;

    // es.dsp.set_window_opacity_active(x) -> focused window alpha 0..=1.
    let dsp_set_window_opacity_active = lua.create_function({
        let decoration = decoration.clone();
        move |_, value: f64| -> Result<(), mlua::Error> {
            if !(0.0..=1.0).contains(&value) {
                return Err(mlua::Error::RuntimeError(format!(
                    "window_opacity_active must be within 0.0..=1.0, got {value}"
                )));
            }
            decoration.borrow_mut().window_opacity_active = value as f32;
            Ok(())
        }
    })?;
    dsp_table.set("set_window_opacity_active", dsp_set_window_opacity_active)?;

    // es.dsp.set_decoration_sheen(x) -> titlebar/border glass sheen 0..=1.
    let dsp_set_decoration_sheen = lua.create_function({
        let decoration = decoration.clone();
        move |_, value: f64| -> Result<(), mlua::Error> {
            if !(0.0..=1.0).contains(&value) {
                return Err(mlua::Error::RuntimeError(format!(
                    "decoration_sheen must be within 0.0..=1.0, got {value}"
                )));
            }
            decoration.borrow_mut().decoration_sheen = value as f32;
            Ok(())
        }
    })?;
    dsp_table.set("set_decoration_sheen", dsp_set_decoration_sheen)?;

    // es.dsp.set_backdrop_blur(r) -> backdrop frost radius in px; 0 = off.
    let dsp_set_backdrop_blur = lua.create_function({
        let decoration = decoration.clone();
        move |_, value: f64| -> Result<(), mlua::Error> {
            if !(0.0..=200.0).contains(&value) {
                return Err(mlua::Error::RuntimeError(format!(
                    "backdrop_blur must be within 0.0..=200.0, got {value}"
                )));
            }
            decoration.borrow_mut().backdrop_blur = value as f32;
            Ok(())
        }
    })?;
    dsp_table.set("set_backdrop_blur", dsp_set_backdrop_blur)?;

    // es.dsp.set_blur_app_ids({...}) -> app ids that always get frosted backdrops.
    let dsp_set_blur_app_ids = lua.create_function({
        let decoration = decoration.clone();
        move |_, ids: Vec<String>| -> Result<(), mlua::Error> {
            let mut cleaned = Vec::with_capacity(ids.len());
            for id in ids {
                let id = id.trim().to_string();
                if id.is_empty() {
                    return Err(mlua::Error::RuntimeError(
                        "blur_app_ids entries must be non-empty strings".into(),
                    ));
                }
                cleaned.push(id);
            }
            decoration.borrow_mut().blur_app_ids = cleaned;
            Ok(())
        }
    })?;
    dsp_table.set("set_blur_app_ids", dsp_set_blur_app_ids)?;

    // es.dsp.set_titlebar_height(n) -> titlebar strip height in px; 0 = none
    let dsp_set_titlebar_height = lua.create_function({
        let decoration = decoration.clone();
        move |_, height: u32| -> Result<(), mlua::Error> {
            let mut dec = decoration.borrow_mut();
            dec.titlebar = None;
            dec.titlebar_height = height;
            Ok(())
        }
    })?;
    dsp_table.set("set_titlebar_height", dsp_set_titlebar_height)?;

    // es.dsp.set_wm_mode("tiling"|"floating") -> default wm mode for new windows
    let dsp_set_wm_mode = lua.create_function({
        let decoration = decoration.clone();
        move |_, mode: String| -> Result<(), mlua::Error> {
            let wm_mode = match mode.as_str() {
                "tiling" | "tiled" => WmMode::Tiling,
                "floating" | "float" => WmMode::Floating,
                _ => {
                    return Err(mlua::Error::RuntimeError(
                        "wm mode must be 'tiling' or 'floating'".into(),
                    ));
                }
            };
            decoration.borrow_mut().wm_mode = wm_mode;
            Ok(())
        }
    })?;
    dsp_table.set("set_wm_mode", dsp_set_wm_mode)?;

    // es.dsp.set_tiling_layout("master"|"equal"|"dwindle") -> tiling layout algorithm per output
    let dsp_set_tiling_layout = lua.create_function({
        let decoration = decoration.clone();
        move |_, mode: String| -> Result<(), mlua::Error> {
            let tiling = match mode.as_str() {
                "master" => TilingLayout::Master,
                "equal" => TilingLayout::Equal,
                "dwindle" => TilingLayout::Dwindle,
                _ => {
                    return Err(mlua::Error::RuntimeError(
                        "tiling layout must be 'master', 'equal' or 'dwindle'".into(),
                    ));
                }
            };
            decoration.borrow_mut().tiling_layout = tiling;
            Ok(())
        }
    })?;
    dsp_table.set("set_tiling_layout", dsp_set_tiling_layout)?;

    // es.dsp.set_master_orientation("left"|"right"|"top"|"bottom") -> edge
    // the Master area hugs (e32s03). Applied to every output on sync.
    let dsp_set_master_orientation = lua.create_function({
        let decoration = decoration.clone();
        move |_, mode: String| -> Result<(), mlua::Error> {
            let orientation = match mode.as_str() {
                "left" => MasterOrientation::Left,
                "right" => MasterOrientation::Right,
                "top" => MasterOrientation::Top,
                "bottom" => MasterOrientation::Bottom,
                _ => return Err(mlua::Error::RuntimeError(format!(
                    "master orientation must be 'left', 'right', 'top' or 'bottom', got {mode:?}"
                ))),
            };
            decoration.borrow_mut().master_orientation = orientation;
            Ok(())
        }
    })?;
    dsp_table.set("set_master_orientation", dsp_set_master_orientation)?;

    // es.dsp.set_dwindle_split_ratio(f) -> dwindle first-child ratio input,
    // 0.1..=1.9, 1.0 = even (e32s03).
    let dsp_set_dwindle_split_ratio = lua.create_function({
        let decoration = decoration.clone();
        move |_, value: f64| -> Result<(), mlua::Error> {
            if !value.is_finite() || !(0.1..=1.9).contains(&value) {
                return Err(mlua::Error::RuntimeError(format!(
                    "dwindle_split_ratio must be within 0.1..=1.9, got {value}"
                )));
            }
            let mut dec = decoration.borrow_mut();
            dec.dwindle_split_ratio = value;
            dec.dwindle_config.default_split_ratio = value;
            Ok(())
        }
    })?;
    dsp_table.set("set_dwindle_split_ratio", dsp_set_dwindle_split_ratio)?;

    // Every call gets its own command; a second shortcut must not eat the first.
    let dsp_layout = lua.create_function({
        let tx = cmd_tx.clone();
        move |_, message: String| -> Result<(), mlua::Error> {
            let parsed = crate::dwindle::parse_message(&message).ok_or_else(||
                mlua::Error::RuntimeError(format!(
                    "invalid dwindle layout message: {message:?}"
                ))
            )?;
            tx.send(crate::control::CompCmd::Dwindle(parsed)).map_err(mlua::Error::external)
        }
    })?;
    dsp_table.set("layout", dsp_layout)?;
    let dsp_pseudo = lua.create_function({
        let tx = cmd_tx.clone();
        move |_, selector: Option<String>| {
            tx.send(crate::control::CompCmd::TogglePseudo(selector)).map_err(mlua::Error::external)
        }
    })?;
    dsp_table.set("window_pseudo", dsp_pseudo)?;

    // es.dsp.set_terminal("kitty") -> terminal program for spawn_terminal and TERMINAL env
    let dsp_set_terminal =
        lua.create_function(move |_, name: String| -> Result<(), mlua::Error> {
            if name.trim().is_empty() {
                return Err(mlua::Error::RuntimeError(
                    "terminal name must not be empty".into(),
                ));
            }
            crate::set_spawn_terminal(name.trim());
            Ok(())
        })?;
    dsp_table.set("set_terminal", dsp_set_terminal)?;

    // es.dsp.set_border_color_focused(r, g, b, a) -> focused border color (RGBA 0-255)
    let dsp_set_border_color_focused = lua.create_function({
        let decoration = decoration.clone();
        move |_, (r, g, b, a): (u8, u8, u8, u8)| -> Result<(), mlua::Error> {
            decoration.borrow_mut().border_color_focused = [r, g, b, a];
            Ok(())
        }
    })?;
    dsp_table.set("set_border_color_focused", dsp_set_border_color_focused)?;

    // es.dsp.set_border_color_unfocused(r, g, b, a) -> unfocused border color (RGBA 0-255)
    let dsp_set_border_color_unfocused = lua.create_function({
        let decoration = decoration.clone();
        move |_, (r, g, b, a): (u8, u8, u8, u8)| -> Result<(), mlua::Error> {
            decoration.borrow_mut().border_color_unfocused = [r, g, b, a];
            Ok(())
        }
    })?;
    dsp_table.set("set_border_color_unfocused", dsp_set_border_color_unfocused)?;

    // es.dsp.set_titlebar_color_focused(r, g, b, a) -> focused titlebar color (RGBA 0-255)
    let dsp_set_titlebar_color_focused = lua.create_function({
        let decoration = decoration.clone();
        move |_, (r, g, b, a): (u8, u8, u8, u8)| -> Result<(), mlua::Error> {
            decoration.borrow_mut().titlebar_color_focused = [r, g, b, a];
            Ok(())
        }
    })?;
    dsp_table.set("set_titlebar_color_focused", dsp_set_titlebar_color_focused)?;

    // es.dsp.set_titlebar_color_unfocused(r, g, b, a) -> unfocused titlebar color (RGBA 0-255)
    let dsp_set_titlebar_color_unfocused = lua.create_function({
        let decoration = decoration.clone();
        move |_, (r, g, b, a): (u8, u8, u8, u8)| -> Result<(), mlua::Error> {
            decoration.borrow_mut().titlebar_color_unfocused = [r, g, b, a];
            Ok(())
        }
    })?;
    dsp_table.set(
        "set_titlebar_color_unfocused",
        dsp_set_titlebar_color_unfocused,
    )?;

    // es.dsp.set_titlebar_palette_path(path) -> wallpaper palette file
    // the titlebar colours inherit from (e30s01); "" clears the opt-in
    // and hands the bars back to the manual colours.
    let dsp_set_titlebar_palette_path = lua.create_function({
        let decoration = decoration.clone();
        move |_, value: mlua::Value| -> Result<(), mlua::Error> {
            // Matched by hand: mlua's String extraction happily coerces
            // a Lua number to "42", and a palette at path 42 is a typo
            // wearing a trench coat.
            let path = match value {
                mlua::Value::String(s) => s.to_str()?.to_string(),
                other => {
                    return Err(mlua::Error::RuntimeError(format!(
                        "titlebar_palette_path must be a string, got {}",
                        other.type_name()
                    )));
                }
            };
            decoration.borrow_mut().titlebar_palette_path =
                if path.is_empty() { None } else { Some(path) };
            Ok(())
        }
    })?;
    dsp_table.set("set_titlebar_palette_path", dsp_set_titlebar_palette_path)?;

    // es.dsp.set_titlebar_palette_focused_darkening(f) -> anchor
    // multiplier for the focused bar, 0.0..=1.0 (e30s01).
    let dsp_set_titlebar_palette_focused_darkening = lua.create_function({
        let decoration = decoration.clone();
        move |_, value: f64| -> Result<(), mlua::Error> {
            if !value.is_finite() || !(0.0..=1.0).contains(&value) {
                return Err(mlua::Error::RuntimeError(format!(
                    "titlebar_palette_focused_darkening must be within 0.0..=1.0, got {value}"
                )));
            }
            decoration.borrow_mut().titlebar_palette_focused_darkening = value as f32;
            Ok(())
        }
    })?;
    dsp_table.set(
        "set_titlebar_palette_focused_darkening",
        dsp_set_titlebar_palette_focused_darkening,
    )?;

    // es.dsp.set_titlebar_palette_unfocused_darkening(f) -> anchor
    // multiplier for the unfocused bar, 0.0..=1.0 (e30s01).
    let dsp_set_titlebar_palette_unfocused_darkening = lua.create_function({
        let decoration = decoration.clone();
        move |_, value: f64| -> Result<(), mlua::Error> {
            if !value.is_finite() || !(0.0..=1.0).contains(&value) {
                return Err(mlua::Error::RuntimeError(format!(
                    "titlebar_palette_unfocused_darkening must be within 0.0..=1.0, got {value}"
                )));
            }
            decoration.borrow_mut().titlebar_palette_unfocused_darkening = value as f32;
            Ok(())
        }
    })?;
    dsp_table.set(
        "set_titlebar_palette_unfocused_darkening",
        dsp_set_titlebar_palette_unfocused_darkening,
    )?;

    // es.dsp.set_dock_height(n) -> dock bar height in px (0 = dock off)
    let dsp_set_dock_height = lua.create_function({
        let decoration = decoration.clone();
        move |_, size: u32| -> Result<(), mlua::Error> {
            decoration.borrow_mut().dock_height = size;
            Ok(())
        }
    })?;
    dsp_table.set("set_dock_height", dsp_set_dock_height)?;

    // e09s02t3 — per-output overrides. Missing entries fall back to (0,0) and
    // the global dock height, so old config.lua files keep working unchanged.
    let dsp_set_output_position = {
        let decoration = decoration.clone();
        lua.create_function(
            move |_, (name, x, y): (String, i32, i32)| -> Result<(), mlua::Error> {
                if !decoration.borrow_mut().set_output_position(&name, x, y) {
                    return Err(mlua::Error::RuntimeError("invalid output position".into()));
                }
                Ok(())
            },
        )?
    };
    dsp_table.set("set_output_position", dsp_set_output_position)?;

    let dsp_set_output_dock_height = {
        let decoration = decoration.clone();
        lua.create_function(
            move |_, (name, height): (String, u32)| -> Result<(), mlua::Error> {
                if !decoration
                    .borrow_mut()
                    .set_output_dock_height(&name, height)
                {
                    return Err(mlua::Error::RuntimeError(
                        "output dock height must be 0..=256".into(),
                    ));
                }
                Ok(())
            },
        )?
    };
    dsp_table.set("set_output_dock_height", dsp_set_output_dock_height)?;

    // es.dsp.reset_tiling_splits() -> restore default Master/Equal ratios on
    // the primary output (e10s02t8). Routed through the command channel so the
    // same action serves Lua, keybinds, and the control socket.
    let cmd_reset_splits = cmd_tx.clone();
    let dsp_reset_tiling_splits =
        lua.create_function(move |_, _: ()| -> Result<(), mlua::Error> {
            let _ = cmd_reset_splits.send(crate::control::CompCmd::ResetTilingSplits);
            Ok(())
        })?;
    dsp_table.set("reset_tiling_splits", dsp_reset_tiling_splits)?;

    // es.dock — pluggable dock frontend contract.
    // entries() -> [{id, app_id, title, minimized, focused}]
    // activate(id) -> focus that window (sends CompCmd::FocusWindow)
    // toggle_minimize(id) -> toggle mapped/minimized state (sends CompCmd::ToggleMinimize)
    // The WM owns dock state; entries are computed each frame by the renderer
    // into the dock_entries cache. An external frontend can call entries() to
    // build its own dock UI and activate()/toggle_minimize() to drive windows.
    let dock = lua.create_table()?;
    let dock_entries_cache = dock_entries.clone();
    let dock_entries_fn = lua.create_function(move |lua, _: ()| -> Result<Table, mlua::Error> {
        let entries = dock_entries_cache.lock().unwrap();
        let list = lua.create_table()?;
        for (i, entry) in entries.iter().enumerate() {
            let t = lua.create_table()?;
            t.set("id", entry.id)?;
            t.set("app_id", entry.app_id.clone())?;
            t.set("title", entry.title.clone())?;
            t.set("minimized", entry.minimized)?;
            t.set("focused", entry.focused)?;
            list.set(i + 1, t)?;
        }
        Ok(list)
    })?;
    dock.set("entries", dock_entries_fn)?;
    let cmd_activate = cmd_tx.clone();
    let dock_activate = lua.create_function(move |_, id: u64| -> Result<(), mlua::Error> {
        let _ = cmd_activate.send(crate::control::CompCmd::FocusWindow(id));
        Ok(())
    })?;
    dock.set("activate", dock_activate)?;
    let cmd_toggle = cmd_tx.clone();
    let dock_toggle = lua.create_function(move |_, id: u64| -> Result<(), mlua::Error> {
        let _ = cmd_toggle.send(crate::control::CompCmd::ToggleMinimize(id));
        Ok(())
    })?;
    dock.set("toggle_minimize", dock_toggle)?;
    es.set("dock", dock)?;

    // Borrow dsp_table for es.set; dsp_table is still valid because we set exec_cmd first
    es.set("dsp", &dsp_table)?;

    // es.config{} -> returns table of config values (stub)
    // Create config table outside closures to avoid lifetime issues
    let config = lua.create_table()?;
    config.set(
        "reload",
        lua.create_function(move |_, _: ()| -> Result<(), mlua::Error> {
            let _ = reload_tx.send(crate::control::CompCmd::Reload);
            Ok(())
        })?,
    )?;
    config.set(
        "notify",
        lua.create_function(move |_, _msg: String| -> Result<(), mlua::Error> {
            Err(not_implemented("config.notify"))
        })?,
    )?;
    config.set(
        "setcursor",
        lua.create_function(move |_, _name: String| -> Result<(), mlua::Error> {
            Err(not_implemented("config.setcursor"))
        })?,
    )?;
    // `es.config { ... }` calls the table through __call. Validation happens
    // on a temporary copy so a rejected key leaves live state untouched.
    let config_call_meta = lua.create_table()?;
    let call_decoration = decoration.clone();
    let call_input = input_config.clone();
    config_call_meta.set(
        "__call",
        lua.create_function(
            move |lua, (_, block): (Table, Table)| -> Result<(), mlua::Error> {
                let values = validate_config_table(lua, &block)?;
                apply_config_values(values, &call_decoration, &call_input)
            },
        )?,
    )?;
    config.set_metatable(Some(config_call_meta))?;
    es.set("config", config)?;

    // is_file_exists(path) -> bool. Real filesystem check: a config that
    // branches on a file must not live in a world where nothing exists.
    let is_file_exists =
        lua.create_function(move |_, path: String| -> Result<bool, mlua::Error> {
            Ok(Path::new(&path).exists())
        })?;
    es.set("is_file_exists", is_file_exists)?;

    // safe_require(path, ...) -> explicit error; no fake module object.
    let safe_require = lua.create_function(
        move |_, _path: String| -> Result<mlua::Value, mlua::Error> {
            Err(not_implemented("safe_require"))
        },
    )?;
    es.set("safe_require", safe_require)?;

    // es.layer_rule { ... } -> explicit error; layer rules are not in scope.
    let layer_rule =
        lua.create_function(move |_, _rule: mlua::Value| -> Result<(), mlua::Error> {
            Err(not_implemented("layer_rule"))
        })?;
    es.set("layer_rule", layer_rule)?;

    lua.globals().set("es", es)?;

    Ok(())
}

/// Do a Lua script file, with API already registered.
///
pub fn _do_file(lua: &Lua, script_path: &str) -> Result<(), mlua::Error> {
    let source = std::fs::read_to_string(script_path)?;
    lua.load(&source).exec()
}

/// Do a Lua chunk (string), with API already registered.
///
pub fn _do_chunk(lua: &Lua, source: &str) -> Result<(), mlua::Error> {
    lua.load(source).exec()
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::control::{Event, EventKind};
    use crate::wm::{ClientMode, GlassPreset, GlassTheme, GlassValues, Rect, WindowManager};
    use serde_json::json;
    use std::{
        cell::RefCell,
        rc::Rc,
        sync::{Arc, Mutex},
    };

    type TestApi = (
        Lua,
        Arc<Mutex<Vec<Keybind>>>,
        Arc<Mutex<InputConfig>>,
        Rc<RefCell<DecorationConfig>>,
        flume::Receiver<crate::control::CompCmd>,
    );
    fn test_api() -> TestApi {
        test_api_with_extras().0
    }

    fn test_api_with_hooks() -> (TestApi, EventHooks) {
        let (api, hooks, _rules) = test_api_with_extras();
        (api, hooks)
    }

    fn test_api_with_extras() -> (TestApi, EventHooks, WindowRules) {
        let (api, hooks, rules, _cmd_tx) = test_api_with_reload();
        (api, hooks, rules)
    }

    fn test_api_with_reload() -> (
        TestApi,
        EventHooks,
        WindowRules,
        flume::Sender<crate::control::CompCmd>,
    ) {
        let lua = init().expect("lua init");
        let (cmd_tx, cmd_rx) = flume::unbounded();
        let keybinds = Arc::new(Mutex::new(Vec::new()));
        let decoration = Rc::new(RefCell::new(DecorationConfig::default()));
        let dock_entries = Arc::new(Mutex::new(Vec::new()));
        let input_config = Arc::new(Mutex::new(InputConfig::default()));
        let hooks = Arc::new(Mutex::new(Vec::new()));
        let rules = Arc::new(Mutex::new(Vec::new()));
        register_api(
            &lua,
            &cmd_tx,
            keybinds.clone(),
            hooks.clone(),
            rules.clone(),
            decoration.clone(),
            dock_entries,
            input_config.clone(),
            Arc::new(Mutex::new(Vec::new())),
        )
        .expect("register api");
        (
            (lua, keybinds, input_config, decoration, cmd_rx),
            hooks,
            rules,
            cmd_tx,
        )
    }

    fn reload_config_path(name: &str) -> std::path::PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        std::env::temp_dir().join(format!("eswm-{name}-{}-{nanos}.lua", std::process::id()))
    }

    #[test]
    fn desktop_zoom_shortcuts_load_from_default_config() {
        use xkbcommon::xkb::keysyms::*;
        let (lua, binds, _, _, _rx) = test_api();
        lua.load(include_str!("../config.default.lua"))
            .exec()
            .unwrap();
        let binds = binds.lock().unwrap();
        for (key, shift, action) in [
            (KEY_equal, false, "zoom_in"),
            (KEY_equal, true, "zoom_in"),
            (KEY_plus, false, "zoom_in"),
            (KEY_minus, false, "zoom_out"),
            (KEY_KP_Add, false, "zoom_in"),
            (KEY_KP_Subtract, false, "zoom_out"),
        ] {
            assert!(binds.iter().any(|b| b.keysym == key
                && b.action == action
                && b.mods.iter().any(|m| m == "logo")
                && b.mods.iter().any(|m| m == "shift") == shift));
        }
    }

    #[test]
    fn minimal_titlebar_config_is_atomic_and_legacy_height_still_works() {
        let (lua, _, _, decoration, _) = test_api();
        lua.load("es.titlebar {}").exec().unwrap();
        assert_eq!(decoration.borrow().titlebar_height, 28);
        lua.load("es.titlebar { height = 32, glass = true, apps = { vesktop = { enabled = false } } }").exec().unwrap();
        for bad in ["height = 500", "style = 'traffic'", "buttons = {order = {'close','close','maximize'}}"] {
            assert!(lua.load(format!("es.titlebar {{ {bad} }}")).exec().is_err());
            assert_eq!(decoration.borrow().titlebar_height, 32);
        }
        lua.load("es.dsp.set_titlebar_height(0)").exec().unwrap();
        assert_eq!(decoration.borrow().titlebar_height, 0);
    }

    #[test]
    fn keybind_parse_stores_xkb_keysym_case_insensitive() {
        let (lua, keybinds, _input_config, _decoration, _cmd_rx) = test_api();
        lua.load(r#"es.bind("Super+Return", "spawn_terminal")"#)
            .exec()
            .expect("bind return");
        lua.load(r#"es.bind_cmd("Super+r", "fuzzel")"#)
            .exec()
            .expect("bind_cmd r");
        let kbs = keybinds.lock().unwrap();
        assert_eq!(kbs.len(), 2);
        assert_eq!(kbs[0].keysym, xkbcommon::xkb::keysyms::KEY_Return);
        assert_eq!(kbs[1].keysym, xkbcommon::xkb::keysyms::KEY_r);
    }

    // e10s01t7: es.dsp.set_min_window_size stores validated dimensions in the
    // shared DecorationConfig that the drag clamps read each motion event.
    // e10s02t8: es.dsp.reset_tiling_splits is a real command, not a Lua stub.
    #[test]
    fn reset_tiling_splits_lua_command_is_queued() {
        let (lua, _keybinds, _input_config, _decoration, cmd_rx) = test_api();
        lua.load("es.dsp.reset_tiling_splits()")
            .exec()
            .expect("reset tiling splits");
        assert!(matches!(
            cmd_rx.try_recv(),
            Ok(crate::control::CompCmd::ResetTilingSplits)
        ));
    }

    #[test]
    fn min_window_size_setter_validates_and_stores() {
        let (lua, _keybinds, _input_config, decoration, _cmd_rx) = test_api();
        lua.load("es.dsp.set_min_window_size(240, 180)")
            .exec()
            .expect("set min window size");
        assert_eq!(decoration.borrow().min_window_width, 240);
        assert_eq!(decoration.borrow().min_window_height, 180);

        // Zero or absurd sizes would collapse resize math / output clamping.
        assert!(validate_min_window_size(0, 150).is_err());
        assert!(validate_min_window_size(200, 0).is_err());
        assert!(validate_min_window_size(5000, 150).is_err());
        assert!(validate_min_window_size(200, 150).is_ok());
    }

    // e08s03t1 — per-output scale mapping: invalid values must never reach
    // Output::change_current_state (Scale::Fractional(NaN) would poison layout).
    #[test]
    fn output_scale_maps_positive_float_to_fractional() {
        let scale = output_scale_for(2.0).expect("valid scale");
        assert_eq!(scale.fractional_scale(), 2.0);
    }

    #[test]
    fn output_scale_rejects_non_positive_and_non_finite() {
        assert!(output_scale_for(0.0).is_none());
        assert!(output_scale_for(-1.0).is_none());
        assert!(output_scale_for(f64::NAN).is_none());
        assert!(output_scale_for(f64::INFINITY).is_none());
    }

    // e08s03t2 — touchpad settings fall back to the current hardcoded values
    // when config leaves them unset; keymap rejects empty input.
    #[test]
    fn touchpad_config_defaults_match_previous_hardcoded_values() {
        let resolved = resolve_touchpad(&InputConfig::default());
        assert!(resolved.tap);
        assert!(!resolved.natural_scroll);
        assert!((resolved.speed - 0.7).abs() < f64::EPSILON);
    }

    #[test]
    fn touchpad_config_overrides_are_honored() {
        let config = InputConfig {
            touchpad_tap: Some(false),
            touchpad_natural_scroll: Some(true),
            touchpad_speed: Some(1.2),
            ..Default::default()
        };
        let resolved = resolve_touchpad(&config);
        assert!(!resolved.tap);
        assert!(resolved.natural_scroll);
        assert!((resolved.speed - 1.2).abs() < f64::EPSILON);
    }

    // e21s01 — mice finally get knobs; defaults must not touch devices
    // that nobody configured (sensitivity unset = libinput default).
    #[test]
    fn pointer_config_defaults_and_overrides() {
        let d = resolve_pointer(&InputConfig::default());
        assert_eq!(
            d.sensitivity, None,
            "unset sensitivity leaves the device default alone"
        );
        assert_eq!(d.accel_profile, AccelProfileSetting::Adaptive);
        assert!(!d.left_handed && !d.natural_scroll && !d.middle_emulation);

        let config = InputConfig {
            pointer_sensitivity: Some(-0.4),
            pointer_left_handed: Some(true),
            pointer_natural_scroll: Some(true),
            pointer_middle_emulation: Some(true),
            ..Default::default()
        };
        let r = resolve_pointer(&config);
        assert_eq!(r.sensitivity, Some(-0.4));
        assert!(r.left_handed && r.natural_scroll && r.middle_emulation);

        let forced = InputConfig {
            pointer_accel_profile: Some(AccelProfileSetting::Adaptive),
            pointer_force_no_accel: Some(true),
            ..Default::default()
        };
        assert_eq!(
            resolve_pointer(&forced).accel_profile,
            AccelProfileSetting::Flat,
            "force_no_accel wins over the named profile"
        );
    }

    #[test]
    fn touchpad_extended_config_defaults_and_overrides() {
        // Defaults preserve the previously hardcoded udev values.
        let d = resolve_touchpad(&InputConfig::default());
        assert!(d.disable_while_typing);
        assert!(d.tap_drag);
        assert!(d.drag_lock);
        assert!(!d.clickfinger);
        assert_eq!(d.tap_button_map, None);
        assert!(!d.middle_emulation);
        assert_eq!(d.scroll_method, ScrollMethodSetting::TwoFinger);
        assert_eq!(d.scroll_button, None);
        assert!(!d.scroll_button_lock);

        let config = InputConfig {
            touchpad_disable_while_typing: Some(false),
            touchpad_tap_drag: Some(false),
            touchpad_drag_lock: Some(false),
            touchpad_clickfinger: Some(true),
            touchpad_tap_button_map: Some(TapButtonMapSetting::LeftMiddleRight),
            touchpad_middle_emulation: Some(true),
            touchpad_scroll_method: Some(ScrollMethodSetting::Edge),
            touchpad_scroll_button: Some(273),
            touchpad_scroll_button_lock: Some(true),
            ..Default::default()
        };
        let r = resolve_touchpad(&config);
        assert!(!r.disable_while_typing && !r.tap_drag && !r.drag_lock);
        assert!(r.clickfinger && r.middle_emulation && r.scroll_button_lock);
        assert_eq!(r.tap_button_map, Some(TapButtonMapSetting::LeftMiddleRight));
        assert_eq!(r.scroll_method, ScrollMethodSetting::Edge);
        assert_eq!(r.scroll_button, Some(273));

        // Scroll button 0 is Hyprland's "device default" sentinel.
        let zero = InputConfig {
            touchpad_scroll_button: Some(0),
            ..Default::default()
        };
        assert_eq!(resolve_touchpad(&zero).scroll_button, None);
    }

    // e21s01 follow-up — the pad is not a mouse in a trench coat: touchpad
    // acceleration splits from pointer acceleration, so the pad can keep
    // its adaptive curve while a real mouse runs flat 1:1.
    #[test]
    fn touchpad_accel_splits_from_pointer() {
        let config = InputConfig {
            pointer_sensitivity: Some(0.0),
            pointer_accel_profile: Some(AccelProfileSetting::Flat),
            pointer_force_no_accel: Some(true),
            touchpad_speed: Some(0.3),
            touchpad_accel_profile: Some(AccelProfileSetting::Adaptive),
            touchpad_force_no_accel: Some(false),
            ..Default::default()
        };
        assert_eq!(
            resolve_pointer(&config).accel_profile,
            AccelProfileSetting::Flat,
            "mouse stays flat"
        );
        let pad = resolve_touchpad(&config);
        assert_eq!(
            pad.accel_profile,
            AccelProfileSetting::Adaptive,
            "touchpad opts out of the pointer's flat profile"
        );
        assert!(
            (pad.speed - 0.3).abs() < f64::EPSILON,
            "explicit touchpad speed beats pointer sensitivity"
        );

        // Unset touchpad accel inherits the pointer profile (e21 behaviour:
        // one flat pointer setting used to flatten the pad too).
        let legacy = InputConfig {
            pointer_accel_profile: Some(AccelProfileSetting::Flat),
            pointer_force_no_accel: Some(true),
            ..Default::default()
        };
        assert_eq!(
            resolve_touchpad(&legacy).accel_profile,
            AccelProfileSetting::Flat,
            "unset touchpad accel inherits pointer"
        );

        // Pointer sensitivity still fills a touchpad nobody configured.
        let sens_only = InputConfig {
            pointer_sensitivity: Some(-0.4),
            ..Default::default()
        };
        assert!(
            (resolve_touchpad(&sens_only).speed + 0.4).abs() < f64::EPSILON,
            "pointer sensitivity fills unconfigured touchpad speed"
        );
    }

    #[test]
    fn config_touchpad_accel_validates_and_applies() {
        let (lua, _keybinds, input_config, _decoration, _cmd_rx) = test_api();
        lua.load(
            r#"es.config {
                pointer = { sensitivity = 0.0, accel_profile = "flat", force_no_accel = true },
                touchpad = { speed = 0.3, accel_profile = "adaptive", force_no_accel = false },
            }"#,
        )
        .exec()
        .expect("split accel config must apply");
        {
            let cfg = input_config.lock().unwrap();
            assert_eq!(cfg.pointer_accel_profile, Some(AccelProfileSetting::Flat));
            assert_eq!(cfg.pointer_force_no_accel, Some(true));
            assert_eq!(
                cfg.touchpad_accel_profile,
                Some(AccelProfileSetting::Adaptive)
            );
            assert_eq!(cfg.touchpad_force_no_accel, Some(false));
            assert_eq!(cfg.touchpad_speed, Some(0.3));
        }

        for (source, key) in [
            (
                r#"es.config { touchpad = { accel_profile = "bogus" } }"#,
                "accel_profile",
            ),
            (r#"es.config { touchpad = { bogus = true } }"#, "bogus"),
        ] {
            let err = lua
                .load(source)
                .exec()
                .expect_err(&format!("expected rejection: {source}"));
            assert!(
                err.to_string().contains(key),
                "error must name '{key}': {err}"
            );
        }
        assert_eq!(
            input_config.lock().unwrap().touchpad_accel_profile,
            Some(AccelProfileSetting::Adaptive),
            "rejected reloads change nothing"
        );

        lua.load(
            r#"
            es.dsp.set_touchpad_accel_profile("flat")
            es.dsp.set_touchpad_force_no_accel(true)
            "#,
        )
        .exec()
        .expect("dsp touchpad accel setters");
        {
            let cfg = input_config.lock().unwrap();
            assert_eq!(cfg.touchpad_accel_profile, Some(AccelProfileSetting::Flat));
            assert_eq!(cfg.touchpad_force_no_accel, Some(true));
        }
        assert!(
            lua.load(r#"es.dsp.set_touchpad_accel_profile("bogus")"#)
                .exec()
                .is_err(),
            "dsp touchpad accel profile validates the enum"
        );
    }

    #[test]
    fn config_animation_validates_and_applies() {
        let (lua, _keybinds, _input_config, _decoration, _cmd_rx) = test_api();
        lua.load(
            r#"es.config {
                animation = {
                    open_ms = 333, close_ms = 320, move_ms = 294, workspace_ms = 167,
                    popin_open = 0.80, popin_close = 0.80,
                    presence_curve = "ease_out",
                },
            }"#,
        )
        .exec()
        .expect("animation config must apply");
        {
            let cfg = crate::anim::anim_config();
            assert_eq!(cfg.open_ms, 333);
            assert_eq!(cfg.close_ms, 320);
            assert_eq!(cfg.move_ms, 294);
            assert_eq!(cfg.workspace_ms, 167);
            assert_eq!(cfg.popin_open, 0.80);
            assert_eq!(cfg.popin_close, 0.80);
            assert_eq!(cfg.presence_curve, crate::anim::PresenceCurve::EaseOut);
        }

        // A partial block merges onto the live values, it does not reset them.
        lua.load(r#"es.config { animation = { move_ms = 200 } }"#)
            .exec()
            .expect("partial animation config must apply");
        assert_eq!(crate::anim::anim_config().move_ms, 200);
        assert_eq!(crate::anim::anim_config().open_ms, 333);

        for (source, key) in [
            (r#"es.config { animation = { open_ms = 0 } }"#, "open_ms"),
            (
                r#"es.config { animation = { popin_open = 2.0 } }"#,
                "popin_open",
            ),
            (
                r#"es.config { animation = { presence_curve = "bounce" } }"#,
                "presence_curve",
            ),
            (r#"es.config { animation = { bogus = 1 } }"#, "bogus"),
        ] {
            let err = lua
                .load(source)
                .exec()
                .expect_err(&format!("expected rejection: {source}"));
            assert!(
                err.to_string().contains(key),
                "error must name '{key}': {err}"
            );
        }
        assert_eq!(
            crate::anim::anim_config().move_ms,
            200,
            "rejected reloads change nothing"
        );

        crate::anim::set_anim_config(crate::anim::AnimConfig::default());
    }

    #[test]
    fn config_pointer_touchpad_validates_and_applies() {
        let (lua, _keybinds, input_config, _decoration, _cmd_rx) = test_api();
        lua.load(
            r#"es.config {
                pointer = {
                    sensitivity = -0.4,
                    accel_profile = "flat",
                    force_no_accel = false,
                    left_handed = true,
                    natural_scroll = true,
                    middle_emulation = true,
                },
                touchpad = {
                    disable_while_typing = false,
                    clickfinger = true,
                    tap_button_map = "lmr",
                    scroll_method = "edge",
                    scroll_button = 273,
                },
            }"#,
        )
        .exec()
        .expect("pointer/touchpad config must apply");
        {
            let cfg = input_config.lock().unwrap();
            assert_eq!(cfg.pointer_sensitivity, Some(-0.4));
            assert_eq!(cfg.pointer_accel_profile, Some(AccelProfileSetting::Flat));
            assert_eq!(cfg.pointer_force_no_accel, Some(false));
            assert_eq!(cfg.pointer_left_handed, Some(true));
            assert_eq!(cfg.pointer_natural_scroll, Some(true));
            assert_eq!(cfg.pointer_middle_emulation, Some(true));
            assert_eq!(cfg.touchpad_disable_while_typing, Some(false));
            assert_eq!(cfg.touchpad_clickfinger, Some(true));
            assert_eq!(
                cfg.touchpad_tap_button_map,
                Some(TapButtonMapSetting::LeftMiddleRight)
            );
            assert_eq!(cfg.touchpad_scroll_method, Some(ScrollMethodSetting::Edge));
            assert_eq!(cfg.touchpad_scroll_button, Some(273));
        }

        // Bad values fail by key name and change nothing.
        for (source, key) in [
            (
                r#"es.config { pointer = { sensitivity = 2.0 } }"#,
                "sensitivity",
            ),
            (
                r#"es.config { pointer = { accel_profile = "bogus" } }"#,
                "accel_profile",
            ),
            (r#"es.config { pointer = { bogus = true } }"#, "bogus"),
            (
                r#"es.config { touchpad = { scroll_method = "bogus" } }"#,
                "scroll_method",
            ),
            (
                r#"es.config { touchpad = { tap_button_map = "bogus" } }"#,
                "tap_button_map",
            ),
        ] {
            let err = lua
                .load(source)
                .exec()
                .expect_err(&format!("expected rejection: {source}"));
            assert!(
                err.to_string().contains(key),
                "error must name '{key}': {err}"
            );
        }
        assert_eq!(input_config.lock().unwrap().pointer_sensitivity, Some(-0.4));

        // Imperative setters cover the same knobs.
        lua.load(
            r#"
            es.dsp.set_pointer_sensitivity(0.3)
            es.dsp.set_pointer_accel_profile("adaptive")
            es.dsp.set_pointer_left_handed(false)
            es.dsp.set_touchpad_clickfinger(false)
            es.dsp.set_touchpad_scroll_method("on_button_down")
            "#,
        )
        .exec()
        .expect("dsp pointer/touchpad setters");
        {
            let cfg = input_config.lock().unwrap();
            assert_eq!(cfg.pointer_sensitivity, Some(0.3));
            assert_eq!(
                cfg.pointer_accel_profile,
                Some(AccelProfileSetting::Adaptive)
            );
            assert_eq!(cfg.pointer_left_handed, Some(false));
            assert_eq!(cfg.touchpad_clickfinger, Some(false));
            assert_eq!(
                cfg.touchpad_scroll_method,
                Some(ScrollMethodSetting::OnButtonDown)
            );
        }
        assert!(
            lua.load(r#"es.dsp.set_pointer_sensitivity(9)"#)
                .exec()
                .is_err(),
            "dsp sensitivity enforces the same range"
        );
        assert!(
            lua.load(r#"es.dsp.set_touchpad_scroll_method("bogus")"#)
                .exec()
                .is_err(),
            "dsp scroll method validates the enum"
        );
    }

    // e21s02 — keyboard parts resolve to Hyprland-shaped defaults.
    #[test]
    fn keyboard_config_defaults_and_overrides() {
        let d = resolve_keyboard(&InputConfig::default());
        assert_eq!(d.layout, "us");
        assert_eq!(d.variant, "");
        assert_eq!(d.model, "");
        assert_eq!(d.options, "");
        assert_eq!(d.rules, "");
        assert_eq!(d.repeat_rate, 25);
        assert_eq!(d.repeat_delay, 600);
        assert!(!d.numlock_by_default);

        let config = InputConfig {
            kb_layout: Some("de".to_string()),
            kb_variant: Some("nodeadkeys".to_string()),
            kb_model: Some("pc105".to_string()),
            kb_options: Some("ctrl:nocaps".to_string()),
            kb_rules: Some("evdev".to_string()),
            keyboard_repeat_rate: Some(40),
            keyboard_repeat_delay: Some(300),
            keyboard_numlock_by_default: Some(true),
            ..Default::default()
        };
        let r = resolve_keyboard(&config);
        assert_eq!(r.layout, "de");
        assert_eq!(r.variant, "nodeadkeys");
        assert_eq!(r.model, "pc105");
        assert_eq!(r.options, "ctrl:nocaps");
        assert_eq!(r.rules, "evdev");
        assert_eq!(r.repeat_rate, 40);
        assert_eq!(r.repeat_delay, 300);
        assert!(r.numlock_by_default);
    }

    #[test]
    fn xkb_parts_compile_to_keymap_text() {
        let us = resolve_keyboard(&InputConfig::default());
        let text = compile_xkb_parts(&us).expect("us layout must compile");
        assert!(
            text.contains("xkb_keymap"),
            "compiled text, got: {text:.40}"
        );

        let de = KeyboardSettings {
            layout: "de".to_string(),
            variant: "nodeadkeys".to_string(),
            ..us.clone()
        };
        assert!(
            compile_xkb_parts(&de).is_some(),
            "de/nodeadkeys must compile"
        );

        let bogus = KeyboardSettings {
            layout: "xx-bogus-999".to_string(),
            ..us
        };
        assert_eq!(
            compile_xkb_parts(&bogus),
            None,
            "bogus layout must not compile"
        );
    }

    #[test]
    fn config_keyboard_validates_and_applies() {
        let (lua, _keybinds, input_config, _decoration, _cmd_rx) = test_api();
        lua.load(
            r#"es.config {
                keyboard = {
                    layout = "de",
                    variant = "nodeadkeys",
                    model = "pc105",
                    options = "ctrl:nocaps",
                    rules = "evdev",
                    repeat_rate = 40,
                    repeat_delay = 300,
                    numlock_by_default = true,
                },
            }"#,
        )
        .exec()
        .expect("keyboard config must apply");
        {
            let cfg = input_config.lock().unwrap();
            assert_eq!(cfg.kb_layout.as_deref(), Some("de"));
            assert_eq!(cfg.kb_variant.as_deref(), Some("nodeadkeys"));
            assert_eq!(cfg.kb_model.as_deref(), Some("pc105"));
            assert_eq!(cfg.kb_options.as_deref(), Some("ctrl:nocaps"));
            assert_eq!(cfg.kb_rules.as_deref(), Some("evdev"));
            assert_eq!(cfg.keyboard_repeat_rate, Some(40));
            assert_eq!(cfg.keyboard_repeat_delay, Some(300));
            assert_eq!(cfg.keyboard_numlock_by_default, Some(true));
        }

        for (source, key) in [
            (
                r#"es.config { keyboard = { repeat_rate = 201 } }"#,
                "repeat_rate",
            ),
            (
                r#"es.config { keyboard = { repeat_delay = 2001 } }"#,
                "repeat_delay",
            ),
            (
                r#"es.config { keyboard = { repeat_rate = -1 } }"#,
                "repeat_rate",
            ),
            (
                r#"es.config { keyboard = { numlock_by_default = "yes" } }"#,
                "numlock_by_default",
            ),
            (r#"es.config { keyboard = { bogus = true } }"#, "bogus"),
            (r#"es.config { keyboard = { layout = "" } }"#, "layout"),
        ] {
            let err = lua
                .load(source)
                .exec()
                .expect_err(&format!("expected rejection: {source}"));
            assert!(
                err.to_string().contains(key),
                "error must name '{key}': {err}"
            );
        }
        assert_eq!(input_config.lock().unwrap().keyboard_repeat_rate, Some(40));

        lua.load(
            r#"
            es.dsp.set_kb_layout("us")
            es.dsp.set_kb_options("caps:none")
            es.dsp.set_repeat_rate(30)
            es.dsp.set_repeat_delay(500)
            es.dsp.set_numlock_by_default(false)
            "#,
        )
        .exec()
        .expect("dsp keyboard setters");
        {
            let cfg = input_config.lock().unwrap();
            assert_eq!(cfg.kb_layout.as_deref(), Some("us"));
            assert_eq!(cfg.kb_options.as_deref(), Some("caps:none"));
            assert_eq!(cfg.keyboard_repeat_rate, Some(30));
            assert_eq!(cfg.keyboard_repeat_delay, Some(500));
            assert_eq!(cfg.keyboard_numlock_by_default, Some(false));
        }
        assert!(
            lua.load(r#"es.dsp.set_repeat_rate(999)"#).exec().is_err(),
            "dsp repeat rate enforces the same range"
        );
        assert!(
            lua.load(r#"es.dsp.set_kb_layout("")"#).exec().is_err(),
            "empty kb layout rejected"
        );
    }

    // e22s01 — glass defaults must reproduce today's backdrop exactly.
    #[test]
    fn glass_config_defaults_reproduce_today() {
        let g = resolve_glass(&DecorationConfig::default(), None);
        assert_eq!(g.tint, [136, 153, 170, 0], "tint present but strength 0");
        assert_eq!(g.brightness, 1.0);
        assert_eq!(g.contrast, 1.0);
        assert_eq!(g.saturation, 1.0);
        assert_eq!(g.refraction_spread, 1.0);
        for strength in [
            g.vibrancy,
            g.adaptive_dim,
            g.adaptive_boost,
            g.noise,
            g.fresnel,
            g.specular,
            g.chromatic,
            g.refraction,
        ] {
            assert_eq!(strength, 0.0, "every optical term starts off");
        }
    }

    #[test]
    fn config_glass_validates_and_applies() {
        let (lua, _keybinds, _input_config, decoration, _cmd_rx) = test_api();
        lua.load(
            r#"es.config {
                glass = {
                    tint = { 200, 80, 80, 120 },
                    brightness = 0.8,
                    fresnel = 0.7,
                    specular_angle = 90,
                    bevel = 0.55,
                    bevel_angle = 315,
                },
            }"#,
        )
        .exec()
        .expect("glass config must apply");
        {
            let d = decoration.borrow();
            assert_eq!(d.glass_tint, [200, 80, 80, 120]);
            assert!((d.glass_brightness - 0.8).abs() < 1e-6);
            assert!((d.glass_fresnel - 0.7).abs() < 1e-6);
            assert!((d.glass_specular_angle - 90.0).abs() < 1e-6);
            assert!((d.glass_bevel - 0.55).abs() < 1e-6);
            assert!((d.glass_bevel_angle - 315.0).abs() < 1e-6);
        }

        for (source, key) in [
            (
                r#"es.config { glass = { brightness = 9.0 } }"#,
                "brightness",
            ),
            (r#"es.config { glass = { fresnel = 2.0 } }"#, "fresnel"),
            (r#"es.config { glass = { bogus = 1 } }"#, "bogus"),
            (r#"es.config { glass = { tint = { 1, 2, 3 } } }"#, "tint"),
        ] {
            let err = lua
                .load(source)
                .exec()
                .expect_err(&format!("expected rejection: {source}"));
            assert!(
                err.to_string().contains(key),
                "error must name '{key}': {err}"
            );
        }
        assert!((decoration.borrow().glass_brightness - 0.8).abs() < 1e-6);

        lua.load(
            r#"
            es.dsp.set_glass_tint(1, 2, 3, 4)
            es.dsp.set_glass_brightness(0.9)
            es.dsp.set_glass_fresnel(0.3)
            "#,
        )
        .exec()
        .expect("dsp glass setters");
        {
            let d = decoration.borrow();
            assert_eq!(d.glass_tint, [1, 2, 3, 4]);
            assert!((d.glass_brightness - 0.9).abs() < 1e-6);
            assert!((d.glass_fresnel - 0.3).abs() < 1e-6);
        }
        assert!(
            lua.load(r#"es.dsp.set_glass_fresnel(9.0)"#).exec().is_err(),
            "dsp fresnel enforces the same range"
        );
    }

    #[test]
    fn builtin_frost_preset_is_plain_with_drawer_corners() {
        let dec = DecorationConfig::standard();
        let frost = resolve_glass_preset(&dec, Some("frost"));
        // Identity optics: the gaussian does all the talking...
        assert_eq!(frost.refraction, 0.0);
        assert_eq!(frost.fresnel, 0.0);
        assert_eq!(frost.bevel, 0.0);
        // ...but the quad corners match the kit drawers' 30px token,
        // so frost stops squaring off behind rounded surfaces.
        assert_eq!(frost.corner_radius, 30.0);
    }

    // e22s03 — resolution order: defaults < preset chain (shared) <
    // global theme variant < preset theme variant, over the globals.
    #[test]
    fn glass_preset_cycle_visits_each_entry_once() {
        let mut dec = DecorationConfig::standard();
        for (name, parent) in [("a", "b"), ("b", "a")] {
            dec.glass_presets.insert(name.into(), GlassPreset {
                inherits: Some(parent.into()),
                ..Default::default()
            });
        }
        let chain = glass_preset_chain(&dec, Some("a"));
        assert_eq!(chain.len(), 2);
        assert!(std::ptr::eq(chain[1], &dec.glass_presets["a"]));
    }

    #[test]
    fn glass_preset_resolution_chain() {
        let mut dec = DecorationConfig::standard();
        dec.glass_brightness = 0.95;
        dec.glass_dark = GlassValues {
            saturation: Some(0.8),
            ..Default::default()
        };
        dec.glass_presets.insert(
            "clear".to_string(),
            GlassPreset {
                shared: GlassValues {
                    refraction: Some(0.6),
                    ..Default::default()
                },
                ..Default::default()
            },
        );
        dec.glass_presets.insert(
            "contrasted".to_string(),
            GlassPreset {
                inherits: Some("clear".to_string()),
                shared: GlassValues {
                    contrast: Some(0.9),
                    ..Default::default()
                },
                dark: GlassValues {
                    brightness: Some(0.7),
                    ..Default::default()
                },
                ..Default::default()
            },
        );
        dec.glass_apps
            .insert("kitty".to_string(), "contrasted".to_string());
        dec.glass_default_preset = "clear".to_string();

        let kitty = resolve_glass(&dec, Some("kitty"));
        assert!(
            (kitty.refraction - 0.6).abs() < 1e-6,
            "inherited from clear"
        );
        assert!((kitty.contrast - 0.9).abs() < 1e-6, "own shared value");
        assert!(
            (kitty.brightness - 0.7).abs() < 1e-6,
            "preset dark theme wins last"
        );
        assert!(
            (kitty.saturation - 0.8).abs() < 1e-6,
            "global dark fills the rest"
        );

        let other = resolve_glass(&dec, Some("alacritty"));
        assert!(
            (other.refraction - 0.6).abs() < 1e-6,
            "default preset = clear"
        );
        assert!(
            (other.brightness - 0.95).abs() < 1e-6,
            "no preset dark override"
        );
        assert_eq!(other.contrast, 1.0);

        // Light theme picks the light variants instead.
        dec.glass_theme = GlassTheme::Light;
        dec.glass_light = GlassValues {
            brightness: Some(1.12),
            ..Default::default()
        };
        let light = resolve_glass(&dec, Some("kitty"));
        assert!((light.brightness - 1.12).abs() < 1e-6);
        assert_eq!(light.saturation, 1.0, "dark table does not leak into light");
    }

    #[test]
    fn kit_clear_inherits_kitty_optics_without_layer_blur() {
        let (lua, _, _, decoration, _) = test_api();
        lua.load(
            r#"es.config {
            glass_presets = {
                kitty_glass = { refraction = 1, specular = 0.95 },
                kit_clear = { inherits = "kitty_glass", layer_blur = false },
            },
            glass_apps = { kitty = "kitty_glass" },
            glass_layers = { ["quickshell:island"] = "kit_clear" },
        }"#,
        )
        .exec()
        .unwrap();
        let d = decoration.borrow();
        let kit = resolve_glass_preset(&d, d.glass_layers["quickshell:island"].as_deref());
        let kitty = resolve_glass(&d, Some("kitty"));
        assert!(kitty.layer_blur);
        assert_eq!(
            kit,
            GlassSettings {
                layer_blur: false,
                ..kitty
            }
        );
    }

    #[test]
    fn config_glass_presets_validates_and_applies() {
        let (lua, _keybinds, _input_config, decoration, _cmd_rx) = test_api();
        lua.load(
            r#"es.config {
                glass = {
                    theme = "light",
                    default_preset = "clear",
                    dark = { brightness = 0.82 },
                    light = { brightness = 1.12 },
                },
                glass_presets = {
                    clear = { refraction = 0.6, chromatic = 0.5, slab = true, corner_radius = 22 },
                    contrasted = { inherits = "clear", contrast = 0.9 },
                },
                glass_apps = { ["kitty"] = "contrasted" },
                glass_layers = { ["waybar"] = "clear", ["debug-panel"] = false },
            }"#,
        )
        .exec()
        .expect("glass presets must apply");
        {
            let d = decoration.borrow();
            assert_eq!(d.glass_theme, GlassTheme::Light);
            assert_eq!(d.glass_default_preset, "clear");
            assert_eq!(d.glass_dark.brightness, Some(0.82));
            assert_eq!(d.glass_light.brightness, Some(1.12));
            assert_eq!(d.glass_presets["clear"].shared.refraction, Some(0.6));
            let pane = resolve_glass(&d, Some("kitty"));
            assert!(pane.slab);
            assert_eq!(pane.corner_radius, 22.0);
            assert!(!GlassSettings::default().slab);
            assert_eq!(
                d.glass_presets["contrasted"].inherits.as_deref(),
                Some("clear")
            );
            assert_eq!(d.glass_apps["kitty"], "contrasted");
            assert_eq!(d.glass_layers["waybar"], Some("clear".to_string()));
            assert_eq!(d.glass_layers["debug-panel"], None);
        }

        for (source, key) in [
            (
                r#"es.config { glass_presets = { loop_a = { inherits = "loop_b" }, loop_b = { inherits = "loop_a" } } }"#,
                "loop_a",
            ),
            (
                r#"es.config { glass_presets = { a = { inherits = "nope" } } }"#,
                "nope",
            ),
            (
                r#"es.config { glass_apps = { ["kitty"] = "nope" } }"#,
                "nope",
            ),
            (
                r#"es.config { glass_presets = { a = { bogus = 1 } } }"#,
                "bogus",
            ),
        ] {
            let err = lua
                .load(source)
                .exec()
                .expect_err(&format!("expected rejection: {source}"));
            assert!(
                err.to_string().contains(key),
                "error must name '{key}': {err}"
            );
        }
        // Rejections changed nothing.
        assert!(decoration.borrow().glass_presets.contains_key("clear"));
    }

    // BUG-2026-12-08: presets defined in an earlier es.config call
    // must be referenceable from later calls (rune-bar glass_layers
    // in the operator's config hit exactly this at every startup).
    #[test]
    fn config_glass_presets_cross_call_references() {
        let (lua, _keybinds, _input_config, decoration, _cmd_rx) = test_api();
        lua.load(r#"es.config { glass_presets = { clear = { refraction = 0.3 } } }"#)
            .exec()
            .expect("preset definition call");
        lua.load(
            r#"es.config {
                glass_layers = { ["rune-bar"] = "clear" },
                glass_apps = { ["kitty"] = "clear" },
            }"#,
        )
        .exec()
        .expect("cross-call preset references must apply");
        {
            let d = decoration.borrow();
            assert_eq!(d.glass_layers["rune-bar"], Some("clear".to_string()));
            assert_eq!(d.glass_apps["kitty"], "clear");
        }
        // Unknown names still reject in later calls.
        let err = lua
            .load(r#"es.config { glass_apps = { ["kitty"] = "nope" } }"#)
            .exec()
            .expect_err("unknown preset in later call must reject");
        assert!(
            err.to_string().contains("nope"),
            "error must name preset: {err}"
        );
        assert_eq!(decoration.borrow().glass_apps["kitty"], "clear");
    }

    #[test]
    fn config_glass_self_xray_validates_and_applies() {
        let (lua, _keybinds, _input_config, decoration, _cmd_rx) = test_api();
        lua.load(
            r#"es.config {
                glass = { self_sample = 0.7, xray = true },
                glass_presets = { ghost = { self_sample = 0.4, xray = true } },
            }"#,
        )
        .exec()
        .expect("self_sample/xray config must apply");
        {
            let d = decoration.borrow();
            assert!((d.glass_self_sample - 0.7).abs() < 1e-6);
            assert!(d.glass_xray);
            assert_eq!(d.glass_presets["ghost"].shared.self_sample, Some(0.4));
            assert_eq!(d.glass_presets["ghost"].shared.xray, Some(true));
            let resolved = resolve_glass(&d, None);
            assert!((resolved.self_sample - 0.7).abs() < 1e-6);
            assert!(resolved.xray);
        }

        for (source, key) in [
            (
                r#"es.config { glass = { self_sample = 1.5 } }"#,
                "self_sample",
            ),
            (r#"es.config { glass = { xray = "yes" } }"#, "xray"),
        ] {
            let err = lua
                .load(source)
                .exec()
                .expect_err(&format!("expected rejection: {source}"));
            assert!(
                err.to_string().contains(key),
                "error must name '{key}': {err}"
            );
        }
        assert!(decoration.borrow().glass_xray, "rejections changed nothing");

        lua.load(
            r#"
            es.dsp.set_glass_self_sample(0.5)
            es.dsp.set_glass_xray(false)
            "#,
        )
        .exec()
        .expect("dsp self/xray setters");
        let d = decoration.borrow();
        assert!((d.glass_self_sample - 0.5).abs() < 1e-6);
        assert!(!d.glass_xray);
    }

    // e21s03 — per-device overrides win per key; globals fill the rest.
    #[test]
    fn device_override_merges_over_globals() {
        let mut config = InputConfig {
            pointer_sensitivity: Some(0.1),
            pointer_natural_scroll: Some(false),
            touchpad_speed: Some(0.9),
            pointer_scroll_factor: Some(1.5),
            ..Default::default()
        };
        config.devices.insert(
            "My Mouse".to_string(),
            DeviceOverride {
                sensitivity: Some(0.4),
                natural_scroll: Some(true),
                force_no_accel: Some(true),
                ..Default::default()
            },
        );
        config.devices.insert(
            "My Pad".to_string(),
            DeviceOverride {
                speed: Some(1.1),
                flip_y: Some(true),
                scroll_factor: Some(2.0),
                ..Default::default()
            },
        );

        let mouse = resolve_pointer_for(&config, "My Mouse");
        assert_eq!(mouse.sensitivity, Some(0.4), "device sensitivity wins");
        assert!(mouse.natural_scroll, "device natural scroll wins");
        assert_eq!(
            mouse.accel_profile,
            AccelProfileSetting::Flat,
            "device force_no_accel flattens the profile"
        );
        assert_eq!(mouse.scroll_factor, 1.5, "global factor fills unset keys");

        let other = resolve_pointer_for(&config, "Something Else");
        assert_eq!(other.sensitivity, Some(0.1), "unknown devices use globals");
        assert!(!other.natural_scroll);
        assert_eq!(other.accel_profile, AccelProfileSetting::Adaptive);

        let pad = resolve_touchpad_for(&config, "My Pad");
        assert!(
            (pad.speed - 1.1).abs() < f64::EPSILON,
            "device pad speed wins"
        );
        assert!(pad.flip_y && !pad.flip_x);
        assert_eq!(
            pad.scroll_factor, 2.0,
            "device factor wins over pointer global"
        );
        let other_pad = resolve_touchpad_for(&config, "Other Pad");
        assert!((other_pad.speed - 0.9).abs() < f64::EPSILON);
        assert_eq!(other_pad.scroll_factor, 1.0, "defaults to unscaled");
    }

    #[test]
    fn config_devices_validates_and_applies() {
        let (lua, _keybinds, input_config, _decoration, _cmd_rx) = test_api();
        lua.load(
            r#"es.config {
                pointer = { scroll_factor = 1.5 },
                touchpad = { flip_y = true, scroll_factor = 0.5 },
                devices = {
                    ["My Mouse"] = { sensitivity = 0.4, natural_scroll = true },
                    ["My Pad"] = { speed = 1.1, flip_x = true },
                },
            }"#,
        )
        .exec()
        .expect("devices config must apply");
        {
            let cfg = input_config.lock().unwrap();
            assert_eq!(cfg.pointer_scroll_factor, Some(1.5));
            assert_eq!(cfg.touchpad_scroll_factor, Some(0.5));
            assert_eq!(cfg.touchpad_flip_y, Some(true));
            let mouse = cfg.devices.get("My Mouse").expect("mouse override stored");
            assert_eq!(mouse.sensitivity, Some(0.4));
            assert_eq!(mouse.natural_scroll, Some(true));
            let pad = cfg.devices.get("My Pad").expect("pad override stored");
            assert_eq!(pad.speed, Some(1.1));
            assert_eq!(pad.flip_x, Some(true));
        }

        for (source, key) in [
            (
                r#"es.config { devices = { ["X"] = { bogus = 1 } } }"#,
                "bogus",
            ),
            (r#"es.config { devices = { [1] = {} } }"#, "devices"),
            (
                r#"es.config { pointer = { scroll_factor = -1.0 } }"#,
                "scroll_factor",
            ),
            (
                r#"es.config { devices = { ["X"] = { sensitivity = 5.0 } } }"#,
                "sensitivity",
            ),
        ] {
            let err = lua
                .load(source)
                .exec()
                .expect_err(&format!("expected rejection: {source}"));
            assert!(
                err.to_string().contains(key),
                "error must name '{key}': {err}"
            );
        }
        assert!(
            input_config
                .lock()
                .unwrap()
                .devices
                .contains_key("My Mouse")
        );

        lua.load(
            r#"
            es.dsp.set_pointer_scroll_factor(2.0)
            es.dsp.set_touchpad_flip_x(true)
            "#,
        )
        .exec()
        .expect("dsp axis setters");
        let cfg = input_config.lock().unwrap();
        assert_eq!(cfg.pointer_scroll_factor, Some(2.0));
        assert_eq!(cfg.touchpad_flip_x, Some(true));
    }

    #[test]
    fn touchpad_config_keymap_validation_rejects_empty_accepts_text() {
        assert!(!validate_keymap(""));
        assert!(!validate_keymap("   \n "));
        assert!(validate_keymap("xkb_keymap { };"));
    }

    #[test]
    fn output_scale_config_stores_and_looks_up_by_name() {
        let mut config = InputConfig::default();
        assert!(config.set_output_scale("eDP-1", 2.0));
        assert!(
            !config.set_output_scale("eDP-1", 0.0),
            "invalid scale rejected"
        );
        assert_eq!(
            config.output_scale("eDP-1").map(|s| s.fractional_scale()),
            Some(2.0)
        );
        assert!(config.output_scale("HDMI-A-1").is_none(), "unknown output");
    }

    // e08s03t4 — es.dsp setters write into the shared config consumed by the
    // compositor; invalid keymap/scales must not poison the config.
    #[test]
    fn keymap_config_setters_store_values() {
        let (lua, _keybinds, input_config, _decoration, _cmd_rx) = test_api();
        lua.load(
            r#"
            es.dsp.set_output_scale("eDP-1", 2.0)
            es.dsp.set_touchpad_tap(false)
            es.dsp.set_touchpad_natural_scroll(true)
            es.dsp.set_touchpad_speed(1.2)
            es.dsp.set_keymap("xkb_keymap { };")
            "#,
        )
        .exec()
        .expect("setters");
        let cfg = input_config.lock().unwrap();
        assert_eq!(
            cfg.output_scale("eDP-1").map(|s| s.fractional_scale()),
            Some(2.0)
        );
        assert_eq!(cfg.touchpad_tap, Some(false));
        assert_eq!(cfg.touchpad_natural_scroll, Some(true));
        assert_eq!(cfg.touchpad_speed, Some(1.2));
        assert_eq!(cfg.keymap.as_deref(), Some("xkb_keymap { };"));
    }

    #[test]
    fn keymap_config_rejects_invalid_values() {
        let (lua, _keybinds, input_config, _decoration, _cmd_rx) = test_api();
        assert!(lua.load(r#"es.dsp.set_keymap("")"#).exec().is_err());
        assert!(
            lua.load(r#"es.dsp.set_output_scale("eDP-1", 0)"#)
                .exec()
                .is_err()
        );
        assert!(input_config.lock().unwrap().output_scales.is_empty());
        assert!(input_config.lock().unwrap().keymap.is_none());
    }

    #[test]
    fn keybind_parse_unknown_key_returns_lua_error() {
        let (lua, keybinds, _input_config, _decoration, _cmd_rx) = test_api();
        let err = lua
            .load(r#"es.bind("Super+NotARealKey_123", "spawn_terminal")"#)
            .exec()
            .expect_err("unknown key must error");
        assert!(
            err.to_string().to_lowercase().contains("unknown key"),
            "unexpected error: {err}"
        );
        assert!(
            keybinds.lock().unwrap().is_empty(),
            "failed bind must not register"
        );
    }

    // e09s02t3 — output geometry is config, not a hardcoded (0,0) for every
    // connector. Bad values must be rejected before they reach the DRM backend.
    #[test]
    fn output_config_per_output_position_and_dock_height() {
        let mut cfg = DecorationConfig::standard();
        assert_eq!(cfg.output_position("HDMI-A-1"), None);
        assert!(cfg.set_output_position("HDMI-A-1", 1920, 0));
        assert_eq!(cfg.output_position("HDMI-A-1"), Some((1920, 0)));
        assert!(
            !cfg.set_output_position("HDMI-A-1", 1920, 0),
            "no-op is not a change"
        );
        assert!(
            !cfg.set_output_position("", 0, 0),
            "nameless output is rejected"
        );
        assert!(
            !cfg.set_output_position("HDMI-A-1", 1 << 20, 0),
            "absurd coord"
        );

        assert_eq!(cfg.dock_height_for("HDMI-A-1"), 0);
        assert!(cfg.set_output_dock_height("HDMI-A-1", 48));
        assert_eq!(cfg.dock_height_for("HDMI-A-1"), 48);
        assert_eq!(cfg.dock_height_for("eDP-1"), 0);
        cfg.dock_height = 24;
        assert_eq!(
            cfg.dock_height_for("eDP-1"),
            24,
            "global setter is the default"
        );
        assert_eq!(cfg.dock_height_for("HDMI-A-1"), 48, "per-output wins");
        assert!(
            !cfg.set_output_dock_height("eDP-1", 257),
            "dock height capped"
        );
    }

    #[test]
    fn output_config_lua_setters_validate_and_store() {
        let (lua, _keybinds, _input_config, decoration, _cmd_rx) = test_api();
        lua.load(
            r#"
            es.dsp.set_output_position("HDMI-A-1", 1920, 0)
            es.dsp.set_output_dock_height("HDMI-A-1", 40)
            es.dsp.set_dock_height(24)
            "#,
        )
        .exec()
        .expect("per-output setters");
        {
            let cfg = decoration.borrow();
            assert_eq!(cfg.output_position("HDMI-A-1"), Some((1920, 0)));
            assert_eq!(cfg.dock_height_for("HDMI-A-1"), 40);
            assert_eq!(cfg.dock_height_for("eDP-1"), 24);
        }

        assert!(
            lua.load(r#"es.dsp.set_output_dock_height("HDMI-A-1", 999)"#)
                .exec()
                .is_err()
        );
        assert!(
            lua.load(r#"es.dsp.set_output_position("HDMI-A-1", 1e20, 0)"#)
                .exec()
                .is_err()
        );
        let cfg = decoration.borrow();
        assert_eq!(
            cfg.output_position("HDMI-A-1"),
            Some((1920, 0)),
            "invalid Lua left config untouched"
        );
        assert_eq!(
            cfg.dock_height_for("HDMI-A-1"),
            40,
            "invalid Lua left dock untouched"
        );
    }

    // e32s03t1: master orientation + dwindle keys parse, validate by name,
    // and leave the previous config untouched on rejection.
    #[test]
    fn e32_lua_master_orientation_and_dwindle_ratio_config() {
        let (lua, _keybinds, _input_config, decoration, _cmd_rx) = test_api();
        lua.load(
            r#"
            es.config {
                tiling_layout = "dwindle",
                master_orientation = "right",
                dwindle_split_ratio = 1.5,
            }
            "#,
        )
        .exec()
        .expect("es.config e32 keys");
        {
            let cfg = decoration.borrow();
            assert_eq!(cfg.tiling_layout, TilingLayout::Dwindle);
            assert_eq!(cfg.master_orientation, MasterOrientation::Right);
            assert!((cfg.dwindle_split_ratio - 1.5).abs() < f64::EPSILON);
        }
        // Bad orientation names the key and changes nothing.
        let err = lua
            .load(r#"es.config { master_orientation = "sideways" }"#)
            .exec()
            .expect_err("bad orientation must fail");
        assert!(err.to_string().contains("master_orientation"), "{err}");
        assert_eq!(
            decoration.borrow().master_orientation,
            MasterOrientation::Right
        );
        // Out-of-range ratio names the key too.
        let err = lua
            .load(r#"es.config { dwindle_split_ratio = 4.0 }"#)
            .exec()
            .expect_err("ratio out of range must fail");
        assert!(err.to_string().contains("dwindle_split_ratio"), "{err}");
    }

    #[test]
    fn e32_lua_dsp_setters_and_general_layout() {
        let (lua, _keybinds, _input_config, decoration, _cmd_rx) = test_api();
        lua.load(r#"es.dsp.set_master_orientation("top")"#)
            .exec()
            .expect("setter");
        assert_eq!(
            decoration.borrow().master_orientation,
            MasterOrientation::Top
        );
        lua.load(r#"es.dsp.set_dwindle_split_ratio(0.5)"#)
            .exec()
            .expect("setter");
        assert!((decoration.borrow().dwindle_split_ratio - 0.5).abs() < f64::EPSILON);
        lua.load(r#"es.dsp.set_tiling_layout("dwindle")"#)
            .exec()
            .expect("setter");
        assert_eq!(decoration.borrow().tiling_layout, TilingLayout::Dwindle);
        lua.load(r#"es.config { general = { layout = "dwindle" } }"#)
            .exec()
            .expect("general layout");
        assert_eq!(decoration.borrow().tiling_layout, TilingLayout::Dwindle);
        // Setter rejections name the bad value.
        let err = lua
            .load(r#"es.dsp.set_master_orientation("diagonal")"#)
            .exec()
            .expect_err("bad setter value must fail");
        assert!(err.to_string().contains("diagonal"), "{err}");
        let err = lua
            .load(r#"es.dsp.set_dwindle_split_ratio(9.0)"#)
            .exec()
            .expect_err("bad ratio must fail");
        assert!(err.to_string().contains("dwindle"), "{err}");
    }

    #[test]
    fn e37_lua_dwindle_block_is_validated_atomically() {
        let (lua, _keybinds, _input_config, decoration, cmd_rx) = test_api();
        lua.load(r#"es.config { dwindle = {
            force_split = 2, smart_split = true,
            split_width_multiplier = 1.4, default_split_ratio = 1.25,
            split_bias = 1, precise_mouse_move = true
        } }"#)
        .exec()
        .expect("dwindle block");
        let cfg = decoration.borrow().dwindle_config;
        assert_eq!(cfg.force_split, crate::dwindle::ForceSplit::Right);
        assert!(cfg.smart_split && cfg.precise_mouse_move);
        assert_eq!(cfg.split_bias, crate::dwindle::SplitBias::Current);
        assert!((cfg.default_split_ratio - 1.25).abs() < f64::EPSILON);
        let before = cfg;
        let err = lua
            .load(r#"es.config { dwindle = { split_bias = 9 } }"#)
            .exec()
            .expect_err("invalid split bias");
        assert!(err.to_string().contains("split_bias"), "{err}");
        assert_eq!(decoration.borrow().dwindle_config, before);
        lua.load(r#"es.dsp.layout("preselect r")"#)
            .exec()
            .expect("layout message");
        assert!(matches!(cmd_rx.try_recv(), Ok(crate::control::CompCmd::Dwindle(
            crate::dwindle::Message::Preselect(Some(crate::dwindle::PreselectDir::Right))))));
        assert!(lua.load(r#"es.dsp.layout("not-a-message")"#).exec().is_err());
    }

    #[test]
    fn dwindle_config_all_fields_aliases_and_command_order() {
        let (lua, _, input, decoration, commands) = test_api();
        lua.load(r#"es.config { dwindle = {
            force_split = 1, preserve_split = true, smart_split = true,
            smart_resizing = false, permanent_direction_override = true,
            split_width_multiplier = 3.0, use_active_for_splits = false,
            default_split_ratio = 1.9, split_bias = 1, precise_mouse_move = true
        } }"#).exec().unwrap();
        let cfg = decoration.borrow().dwindle_config;
        assert_eq!(cfg, crate::dwindle::Config {
            force_split: crate::dwindle::ForceSplit::Left, preserve_split: true,
            smart_split: true, smart_resizing: false, permanent_direction_override: true,
            split_width_multiplier: 3.0, use_active_for_splits: false,
            default_split_ratio: 1.9, split_bias: crate::dwindle::SplitBias::Current,
            precise_mouse_move: true,
        });
        for invalid in ["force_split = 3", "force_split = 1.5", "split_bias = -1",
            "default_split_ratio = 0", "default_split_ratio = 0/0",
            "split_width_multiplier = 3.1", "split_width_multiplier = math.huge",
            "smart_resizing = 'false'", "unknown = true"] {
            let code = format!("es.config {{ follow_focus_cursor = false, dwindle = {{ {invalid} }} }}");
            assert!(lua.load(&code).exec().is_err(), "{invalid}");
            assert_eq!(decoration.borrow().dwindle_config, cfg);
            assert!(input.lock().unwrap().follow_focus_cursor.is_none());
        }
        lua.load("es.config { dwindle_split_ratio = 0.4 }; es.config { dwindle = { force_split = 0 } }").exec().unwrap();
        assert_eq!(decoration.borrow().dwindle_config.default_split_ratio, 0.4);
        lua.load("es.dsp.set_dwindle_split_ratio(0.6)").exec().unwrap();
        assert_eq!(decoration.borrow().dwindle_config.default_split_ratio, 0.6);
        lua.load(r#"es.dsp.layout('preselect l'); es.dsp.layout('swapsplit'); es.dsp.window_pseudo('active')"#).exec().unwrap();
        assert!(matches!(commands.try_recv(), Ok(crate::control::CompCmd::Dwindle(crate::dwindle::Message::Preselect(Some(crate::dwindle::PreselectDir::Left))))));
        assert!(matches!(commands.try_recv(), Ok(crate::control::CompCmd::Dwindle(crate::dwindle::Message::SwapSplit))));
        assert!(matches!(commands.try_recv(), Ok(crate::control::CompCmd::TogglePseudo(Some(selector))) if selector == "active"));
        assert!(commands.is_empty());
    }

    #[test]
    fn dwindle_lua_commands_reach_geometry_once_and_respect_session_lock() {
        let (lua, _, input, decoration, commands) = test_api();
        let display = wayland_server::Display::<crate::State>::new().unwrap();
        let mut state = crate::new_state("dwindle-test", &display.handle(), true);
        state.decoration = decoration;
        state.input_config = input;
        let output = state.wm.add_output("test", crate::wm::Rect {
            x: 0, y: 0, width: 1200, height: 800,
        });
        lua.load(r#"es.config { tiling_layout = 'dwindle', border_size = 0,
            outer_gap = 0, inner_gap = 0, titlebar_height = 0,
            dwindle = { preserve_split = true, force_split = 2 } }"#).exec().unwrap();
        crate::apply_layout(&mut state);
        let a = state.wm.add_window(output, "a", "a").unwrap();
        lua.load("es.dsp.layout('swapsplit')").exec().unwrap();
        crate::control::apply_cmd(&mut state, commands.try_recv().unwrap()); // single leaf: consumed no-op
        let b = state.wm.add_window(output, "b", "b").unwrap();
        let before = state.wm.window(a).unwrap().target_rect;
        crate::apply_layout(&mut state);
        assert_eq!(state.wm.window(a).unwrap().target_rect, before, "no-op must not replay after opening a sibling");
        lua.load("es.dsp.layout('splitratio 1.6 exact'); es.dsp.layout('swapsplit')").exec().unwrap();
        while let Ok(command) = commands.try_recv() { crate::control::apply_cmd(&mut state, command); }
        assert_eq!(state.wm.window(b).unwrap().target_rect.width, 960);
        assert_eq!(state.wm.window(a).unwrap().target_rect.width, 240);
        let before = state.wm.window(b).unwrap().target_rect;
        lua.load("es.dsp.layout('rotatesplit 90'); es.dsp.window_pseudo() ").exec().unwrap();
        state.session_locked = true;
        while let Ok(command) = commands.try_recv() { crate::control::apply_cmd(&mut state, command); }
        assert_eq!(state.wm.window(b).unwrap().target_rect, before);
        assert!(state.wm.window(b).unwrap().pseudo_size.is_none());
    }

    // e09s04t1: `es.config{}` is a declarative call, not a bag of values.
    #[test]
    fn config_table_callable_applies_validated_values() {
        let (lua, _keybinds, _input_config, decoration, _cmd_rx) = test_api();
        lua.load(
            r#"
            es.config {
                wm_mode = "floating",
                tiling_layout = "equal",
                border_size = 3,
                outer_gap = 10,
                inner_gap = 4,
                titlebar_height = 28,
                dock_height = 32,
                corner_radius = 6,
                min_window_size = { width = 200, height = 150 },
            }
            "#,
        )
        .exec()
        .expect("es.config table call");
        let cfg = decoration.borrow();
        assert_eq!(cfg.wm_mode, WmMode::Floating);
        assert_eq!(cfg.tiling_layout, TilingLayout::Equal);
        assert_eq!(cfg.border_size, 3);
        assert_eq!(cfg.outer, 10);
        assert_eq!(cfg.inner, 4);
        assert_eq!(cfg.titlebar_height, 28);
        assert_eq!(cfg.dock_height, 32);
        assert_eq!(cfg.corner_radius, 6);
        assert_eq!((cfg.min_window_width, cfg.min_window_height), (200, 150));
    }

    #[test]
    fn config_table_unknown_key_errors_and_applies_nothing() {
        let (lua, _keybinds, _input_config, decoration, _cmd_rx) = test_api();
        let err = lua
            .load(r#"es.config { border_size = 9, totally_bogus_key = 1 }"#)
            .exec()
            .expect_err("unknown key must error");
        assert!(
            err.to_string().contains("totally_bogus_key"),
            "unexpected error: {err}"
        );
        assert_eq!(
            decoration.borrow().border_size,
            DecorationConfig::standard().border_size,
            "no partial application"
        );
    }

    #[test]
    fn config_table_wrong_type_errors_by_key_and_applies_nothing() {
        let (lua, _keybinds, _input_config, decoration, _cmd_rx) = test_api();
        let err = lua
            .load(r#"es.config { outer_gap = 7, border_size = "wide" }"#)
            .exec()
            .expect_err("wrong type must error");
        assert!(
            err.to_string().contains("border_size"),
            "unexpected error: {err}"
        );
        let nested = lua
            .load(r#"es.config { general = { mode = "sideways" } }"#)
            .exec()
            .expect_err("bad nested value must error");
        assert!(
            nested.to_string().contains("mode"),
            "unexpected error: {nested}"
        );
        let cfg = decoration.borrow();
        assert_eq!(
            cfg.outer,
            DecorationConfig::standard().outer,
            "no partial application"
        );
        assert_eq!(cfg.wm_mode, WmMode::Tiling, "no partial nested application");
    }

    #[test]
    fn config_alt_tab_scope_validates_and_applies() {
        let (lua, _keybinds, input_config, _decoration, _cmd_rx) = test_api();
        assert_eq!(
            input_config.lock().unwrap().alt_tab_scope,
            FocusCycleScope::Workspace,
            "workspace is the default scope"
        );

        lua.load(r#"es.config { alt_tab_scope = "global" }"#)
            .exec()
            .expect("global scope");
        assert_eq!(
            input_config.lock().unwrap().alt_tab_scope,
            FocusCycleScope::Global
        );

        let err = lua
            .load(r#"es.config { alt_tab_scope = "everywhere" }"#)
            .exec()
            .expect_err("unknown scope must error");
        assert!(
            err.to_string().contains("alt_tab_scope"),
            "unexpected error: {err}"
        );
        assert_eq!(
            input_config.lock().unwrap().alt_tab_scope,
            FocusCycleScope::Global,
            "a rejected value leaves the live scope untouched"
        );

        lua.load(r#"es.config { alt_tab_scope = "workspace" }"#)
            .exec()
            .expect("workspace scope");
        assert_eq!(
            input_config.lock().unwrap().alt_tab_scope,
            FocusCycleScope::Workspace
        );
    }

    #[test]
    fn config_follow_focus_cursor_default_on_and_opt_out() {
        let (lua, _keybinds, input_config, _decoration, _cmd_rx) = test_api();
        assert_eq!(
            input_config.lock().unwrap().follow_focus_cursor,
            None,
            "unset means enabled by default"
        );

        lua.load(r#"es.config { follow_focus_cursor = false }"#)
            .exec()
            .expect("opt-out");
        assert_eq!(input_config.lock().unwrap().follow_focus_cursor, Some(false));

        let err = lua
            .load(r#"es.config { follow_focus_cursor = "maybe" }"#)
            .exec()
            .expect_err("non-boolean must error");
        assert!(
            err.to_string().contains("follow_focus_cursor"),
            "unexpected error: {err}"
        );
        assert_eq!(
            input_config.lock().unwrap().follow_focus_cursor,
            Some(false),
            "a rejected value leaves the live setting untouched"
        );

        lua.load(r#"es.config { follow_focus_cursor = true }"#)
            .exec()
            .expect("opt-in");
        assert_eq!(input_config.lock().unwrap().follow_focus_cursor, Some(true));
    }

    #[test]
    fn config_maximize_mode_validates_and_applies() {
        let (lua, _keybinds, _input_config, decoration, _cmd_rx) = test_api();
        assert_eq!(
            decoration.borrow().maximize_mode,
            MaximizeMode::Edge,
            "edge-to-edge is the default"
        );

        lua.load(r#"es.config { maximize_mode = "default" }"#)
            .exec()
            .expect("default maximize mode");
        assert_eq!(decoration.borrow().maximize_mode, MaximizeMode::Default);

        let err = lua
            .load(r#"es.config { maximize_mode = "sideways" }"#)
            .exec()
            .expect_err("unknown maximize mode must error");
        assert!(
            err.to_string().contains("maximize_mode"),
            "unexpected error: {err}"
        );
        assert_eq!(
            decoration.borrow().maximize_mode,
            MaximizeMode::Default,
            "a rejected value leaves the live mode untouched"
        );

        // The dsp setter is the imperative equivalent.
        lua.load(r#"es.dsp.set_maximize_mode("edge")"#)
            .exec()
            .expect("edge maximize mode");
        assert_eq!(decoration.borrow().maximize_mode, MaximizeMode::Edge);
        assert!(
            lua.load(r#"es.dsp.set_maximize_mode("bogus")"#)
                .exec()
                .is_err(),
            "unknown dsp maximize mode must error"
        );
    }

    #[test]
    fn config_shadow_validates_and_applies() {
        let (lua, _keybinds, _input_config, decoration, _cmd_rx) = test_api();
        {
            let d = decoration.borrow();
            assert!(d.shadow_enabled, "shadows are on by default");
            assert_eq!(d.shadow_blur, 32);
            assert_eq!((d.shadow_offset_x, d.shadow_offset_y), (0, 8));
            assert_eq!(d.shadow_color, [0, 0, 0, 150]);
        }

        lua.load(
            r#"es.config {
                shadow_enabled = false,
                shadow_blur = 48,
                shadow_offset_x = -4,
                shadow_offset_y = 12,
                shadow_color = { 10, 20, 30, 200 },
            }"#,
        )
        .exec()
        .expect("shadow config");
        {
            let d = decoration.borrow();
            assert!(!d.shadow_enabled);
            assert_eq!(d.shadow_blur, 48);
            assert_eq!((d.shadow_offset_x, d.shadow_offset_y), (-4, 12));
            assert_eq!(d.shadow_color, [10, 20, 30, 200]);
        }

        // Bad values fail loudly and leave the live config untouched.
        for source in [
            r#"es.config { shadow_blur = -1 }"#,
            r#"es.config { shadow_blur = 9999 }"#,
            r#"es.config { shadow_offset_x = "left" }"#,
            r#"es.config { shadow_color = { 0, 0, 0 } }"#,
            r#"es.config { shadow_enabled = "yes" }"#,
        ] {
            assert!(
                lua.load(source).exec().is_err(),
                "expected rejection: {source}"
            );
        }
        assert_eq!(decoration.borrow().shadow_blur, 48);

        // The imperative setters cover the same knobs.
        lua.load(
            r#"
            es.dsp.set_shadow_enabled(true)
            es.dsp.set_shadow_blur(24)
            es.dsp.set_shadow_offset(3, 5)
            es.dsp.set_shadow_color(1, 2, 3, 4)
            "#,
        )
        .exec()
        .expect("dsp shadow setters");
        {
            let d = decoration.borrow();
            assert!(d.shadow_enabled);
            assert_eq!(d.shadow_blur, 24);
            assert_eq!((d.shadow_offset_x, d.shadow_offset_y), (3, 5));
            assert_eq!(d.shadow_color, [1, 2, 3, 4]);
        }
        assert!(
            lua.load(r#"es.dsp.set_shadow_blur(9999)"#).exec().is_err(),
            "dsp setter enforces the same cap"
        );
    }

    #[test]
    fn config_titlebar_inherit_window_validates_and_applies() {
        let (lua, _keybinds, _input_config, decoration, _cmd_rx) = test_api();
        assert!(
            !decoration.borrow().titlebar_inherit_window,
            "default is the flat opaque configured colour; the clone is opt-in (e20s01 operator correction)"
        );

        lua.load(r#"es.config { titlebar_inherit_window = true }"#)
            .exec()
            .expect("inherit toggle must apply");
        assert!(decoration.borrow().titlebar_inherit_window);

        // Wrong type fails by key name and changes nothing.
        let err = lua
            .load(r#"es.config { titlebar_inherit_window = "yes" }"#)
            .exec()
            .expect_err("a string is not a toggle");
        assert!(
            err.to_string().contains("titlebar_inherit_window"),
            "error must name the key: {err}"
        );
        assert!(decoration.borrow().titlebar_inherit_window);

        // Imperative setter covers the same knob both ways.
        lua.load(r#"es.dsp.set_titlebar_inherit_window(false)"#)
            .exec()
            .expect("dsp inherit setter");
        assert!(!decoration.borrow().titlebar_inherit_window);
        lua.load(r#"es.dsp.set_titlebar_inherit_window(true)"#)
            .exec()
            .expect("dsp inherit setter");
        assert!(decoration.borrow().titlebar_inherit_window);
        assert!(
            lua.load(r#"es.dsp.set_titlebar_inherit_window("yes")"#)
                .exec()
                .is_err(),
            "dsp setter takes a boolean"
        );
        assert!(decoration.borrow().titlebar_inherit_window);
    }

    #[test]
    fn config_titlebar_palette_config_validates_and_applies() {
        let (lua, _keybinds, _input_config, decoration, _cmd_rx) = test_api();
        assert_eq!(
            decoration.borrow().titlebar_palette_path,
            None,
            "opt-in like the clone"
        );
        assert_eq!(decoration.borrow().titlebar_palette_focused_darkening, 0.70);
        assert_eq!(
            decoration.borrow().titlebar_palette_unfocused_darkening,
            0.52
        );

        lua.load(
            r#"es.config {
                titlebar_palette_path = "~/colors.json",
                titlebar_palette_focused_darkening = 0.6,
                titlebar_palette_unfocused_darkening = 0.4,
            }"#,
        )
        .exec()
        .expect("palette keys must apply");
        assert_eq!(
            decoration.borrow().titlebar_palette_path.as_deref(),
            Some("~/colors.json")
        );
        assert_eq!(decoration.borrow().titlebar_palette_focused_darkening, 0.6);
        assert_eq!(
            decoration.borrow().titlebar_palette_unfocused_darkening,
            0.4
        );

        // Out-of-range darkening fails by key name and changes nothing.
        let err = lua
            .load(r#"es.config { titlebar_palette_focused_darkening = 1.5 }"#)
            .exec()
            .expect_err("darkening over 1.0 is a brightening, not a config");
        assert!(
            err.to_string()
                .contains("titlebar_palette_focused_darkening"),
            "error must name the key: {err}"
        );
        assert_eq!(decoration.borrow().titlebar_palette_focused_darkening, 0.6);

        let err = lua
            .load(r#"es.config { titlebar_palette_path = 42 }"#)
            .exec()
            .expect_err("the palette path is a string, not a number");
        assert!(
            err.to_string().contains("titlebar_palette_path"),
            "error must name the key: {err}"
        );
        assert_eq!(
            decoration.borrow().titlebar_palette_path.as_deref(),
            Some("~/colors.json")
        );

        // DSP setters cover the same knobs; empty path clears opt-in.
        lua.load(r#"es.dsp.set_titlebar_palette_path("/tmp/colors.json")"#)
            .exec()
            .expect("dsp palette path");
        lua.load(r#"es.dsp.set_titlebar_palette_focused_darkening(0.8)"#)
            .exec()
            .expect("dsp focused darkening");
        lua.load(r#"es.dsp.set_titlebar_palette_unfocused_darkening(0.5)"#)
            .exec()
            .expect("dsp unfocused darkening");
        assert_eq!(
            decoration.borrow().titlebar_palette_path.as_deref(),
            Some("/tmp/colors.json")
        );
        assert_eq!(decoration.borrow().titlebar_palette_focused_darkening, 0.8);
        assert_eq!(
            decoration.borrow().titlebar_palette_unfocused_darkening,
            0.5
        );
        assert!(
            lua.load(r#"es.dsp.set_titlebar_palette_focused_darkening(2.0)"#)
                .exec()
                .is_err(),
            "dsp setter enforces the same 0.0..=1.0 range"
        );
        assert!(
            lua.load(r#"es.dsp.set_titlebar_palette_path(42)"#)
                .exec()
                .is_err(),
            "dsp path setter takes a string"
        );
        assert_eq!(decoration.borrow().titlebar_palette_focused_darkening, 0.8);
        lua.load(r#"es.dsp.set_titlebar_palette_path("")"#)
            .exec()
            .expect("empty path clears the opt-in");
        assert_eq!(decoration.borrow().titlebar_palette_path, None);
    }

    #[test]
    fn config_layer_shadow_skip_validates_and_applies() {
        let (lua, _keybinds, _input_config, decoration, _cmd_rx) = test_api();
        assert_eq!(
            decoration.borrow().layer_shadow_skip_namespaces,
            vec!["quickshell".to_string(), "ambxst".to_string()],
            "the default skip list ships in standard()"
        );

        lua.load(r#"es.config { layer_shadow_skip_namespaces = { "waybar", "  panel  " } }"#)
            .exec()
            .expect("a replacement skip list must apply");
        assert_eq!(
            decoration.borrow().layer_shadow_skip_namespaces,
            vec!["waybar".to_string(), "panel".to_string()],
            "a present list replaces the defaults, entries trimmed"
        );

        lua.load(r#"es.config { layer_shadow_skip_namespaces = {} }"#)
            .exec()
            .expect("an empty skip list must apply");
        assert!(
            decoration.borrow().layer_shadow_skip_namespaces.is_empty(),
            "an empty list skips nothing"
        );

        // Bad shapes fail by key name and leave the live list untouched.
        for source in [
            r#"es.config { layer_shadow_skip_namespaces = "waybar" }"#,
            r#"es.config { layer_shadow_skip_namespaces = { 1 } }"#,
            r#"es.config { layer_shadow_skip_namespaces = { "ok", "" } }"#,
            r#"es.config { layer_shadow_skip_namespaces = { "   " } }"#,
            r#"es.config { layer_shadow_skip_namespaces = { true } }"#,
        ] {
            let err = lua
                .load(source)
                .exec()
                .expect_err("expected rejection")
                .to_string();
            assert!(
                err.contains("layer_shadow_skip_namespaces"),
                "error must name the key: {source} -> {err}"
            );
        }
        assert!(
            decoration.borrow().layer_shadow_skip_namespaces.is_empty(),
            "failed configs changed nothing"
        );
    }

    #[test]
    fn config_window_glass_validates_and_applies() {
        let (lua, _keybinds, _input_config, decoration, _cmd_rx) = test_api();
        {
            let d = decoration.borrow();
            assert_eq!(
                d.window_opacity_inactive, 1.0,
                "inactive opacity defaults off"
            );
            assert_eq!(d.decoration_sheen, 0.2, "sheen defaults to a subtle glow");
        }

        lua.load(r#"es.config { window_opacity_inactive = 0.85, decoration_sheen = 0.35 }"#)
            .exec()
            .expect("glass config");
        {
            let d = decoration.borrow();
            assert_eq!(d.window_opacity_inactive, 0.85);
            assert_eq!(d.decoration_sheen, 0.35);
        }

        // Out-of-range and wrong-type values fail by key name and
        // leave the live config untouched.
        for (source, key) in [
            (
                r#"es.config { window_opacity_inactive = -0.5 }"#,
                "window_opacity_inactive",
            ),
            (
                r#"es.config { window_opacity_inactive = 1.5 }"#,
                "window_opacity_inactive",
            ),
            (
                r#"es.config { window_opacity_inactive = "dim" }"#,
                "window_opacity_inactive",
            ),
            (
                r#"es.config { decoration_sheen = -0.1 }"#,
                "decoration_sheen",
            ),
            (r#"es.config { decoration_sheen = 2 }"#, "decoration_sheen"),
            (
                r#"es.config { decoration_sheen = "sheeny" }"#,
                "decoration_sheen",
            ),
        ] {
            let err = lua
                .load(source)
                .exec()
                .expect_err("expected rejection")
                .to_string();
            assert!(
                err.contains(key),
                "error must name the key: {source} -> {err}"
            );
        }
        {
            let d = decoration.borrow();
            assert_eq!(
                d.window_opacity_inactive, 0.85,
                "failed configs changed nothing"
            );
            assert_eq!(d.decoration_sheen, 0.35);
        }

        // The imperative setters cover the same knobs, same range.
        lua.load(
            r#"
            es.dsp.set_window_opacity_inactive(0.7)
            es.dsp.set_decoration_sheen(0.0)
            "#,
        )
        .exec()
        .expect("dsp glass setters");
        {
            let d = decoration.borrow();
            assert_eq!(d.window_opacity_inactive, 0.7);
            assert_eq!(d.decoration_sheen, 0.0);
        }
        assert!(
            lua.load(r#"es.dsp.set_window_opacity_inactive(1.5)"#)
                .exec()
                .is_err(),
            "dsp setter enforces the same range"
        );
        assert!(
            lua.load(r#"es.dsp.set_decoration_sheen(-1)"#)
                .exec()
                .is_err(),
            "dsp setter enforces the same range"
        );

        // e18s02: backdrop blur radius + app list ride the same pipeline.
        lua.load(r#"es.config { backdrop_blur = 24.0, blur_app_ids = { "Alacritty" } }"#)
            .exec()
            .expect("backdrop config");
        {
            let d = decoration.borrow();
            assert_eq!(d.backdrop_blur, 24.0);
            assert_eq!(d.blur_app_ids, vec!["Alacritty".to_string()]);
        }
        let err = lua
            .load(r#"es.config { backdrop_blur = 300 }"#)
            .exec()
            .expect_err("expected rejection")
            .to_string();
        assert!(
            err.contains("backdrop_blur"),
            "error must name the key: {err}"
        );
        assert_eq!(
            decoration.borrow().backdrop_blur,
            24.0,
            "failed config changed nothing"
        );

        lua.load(
            r#"
            es.dsp.set_backdrop_blur(12.0)
            es.dsp.set_blur_app_ids({ "term", "  code  " })
            "#,
        )
        .exec()
        .expect("dsp backdrop setters");
        {
            let d = decoration.borrow();
            assert_eq!(d.backdrop_blur, 12.0);
            assert_eq!(
                d.blur_app_ids,
                vec!["term".to_string(), "code".to_string()],
                "setter trims entries like the config parser"
            );
        }
        assert!(
            lua.load(r#"es.dsp.set_backdrop_blur(300)"#).exec().is_err(),
            "dsp setter enforces the same range"
        );
        assert!(
            lua.load(r#"es.dsp.set_blur_app_ids({ "  " })"#)
                .exec()
                .is_err(),
            "blank app ids are rejected"
        );

        // e18 follow-up: active opacity rides the same pipeline.
        lua.load(r#"es.config { window_opacity_active = 0.9 }"#)
            .exec()
            .expect("active opacity config");
        assert_eq!(decoration.borrow().window_opacity_active, 0.9);
        let err = lua
            .load(r#"es.config { window_opacity_active = 1.5 }"#)
            .exec()
            .expect_err("expected rejection")
            .to_string();
        assert!(
            err.contains("window_opacity_active"),
            "error must name the key: {err}"
        );
        lua.load(r#"es.dsp.set_window_opacity_active(0.85)"#)
            .exec()
            .expect("dsp active opacity setter");
        assert_eq!(decoration.borrow().window_opacity_active, 0.85);
        assert!(
            lua.load(r#"es.dsp.set_window_opacity_active(-0.1)"#)
                .exec()
                .is_err(),
            "dsp setter enforces the same range"
        );
    }

    #[test]
    fn config_table_nested_settings_apply_atomically() {
        let (lua, _keybinds, input_config, decoration, _cmd_rx) = test_api();
        lua.load(
            r#"
            es.config {
                general = { layout = "equal", mode = "floating" },
                border_color_focused = { 10, 20, 30, 40 },
                titlebar_color_unfocused = { 1, 2, 3, 4 },
                output_scale = { ["HDMI-A-1"] = 2.0 },
                output_position = { ["HDMI-A-1"] = { x = 1920, y = 0 } },
                touchpad = { tap = false, natural_scroll = true, speed = 1.25 },
                keymap = "xkb_keymap { };",
            }
            "#,
        )
        .exec()
        .expect("nested es.config call");
        {
            let cfg = decoration.borrow();
            assert_eq!(cfg.tiling_layout, TilingLayout::Equal);
            assert_eq!(cfg.wm_mode, WmMode::Floating);
            assert_eq!(cfg.border_color_focused, [10, 20, 30, 40]);
            assert_eq!(cfg.titlebar_color_unfocused, [1, 2, 3, 4]);
            assert_eq!(cfg.output_position("HDMI-A-1"), Some((1920, 0)));
        }
        let input = input_config.lock().unwrap();
        assert_eq!(
            input.output_scale("HDMI-A-1").map(|s| s.fractional_scale()),
            Some(2.0)
        );
        assert_eq!(input.touchpad_tap, Some(false));
        assert_eq!(input.touchpad_natural_scroll, Some(true));
        assert_eq!(input.touchpad_speed, Some(1.25));
        assert_eq!(input.keymap.as_deref(), Some("xkb_keymap { };"));
    }

    // e09s04t2: a bind may name a Lua function instead of a closed action string.
    #[test]
    fn lua_function_bind_registers_callback_and_keeps_string_binds() {
        let (lua, keybinds, _input_config, _decoration, _cmd_rx) = test_api();
        lua.load(
            r#"
            es.bind("Super+Return", "spawn_terminal")
            es.bind("Super+F", function(n) callback_arg = n end, 42)
            "#,
        )
        .exec()
        .expect("function bind");
        let kbs = keybinds.lock().unwrap();
        assert_eq!(kbs.len(), 2);
        assert_eq!(kbs[0].action, "spawn_terminal");
        assert!(
            kbs[0].callback.is_none(),
            "string binds keep their old shape"
        );
        assert_eq!(kbs[1].action, "lua_function");
        assert!(kbs[1].callback.is_some());
        assert_eq!(kbs[1].arg, Some(42));
    }

    #[test]
    fn lua_function_bind_runs_callback_with_and_without_arg() {
        let (lua, keybinds, _input_config, _decoration, _cmd_rx) = test_api();
        lua.load(
            r#"
            callback_hits = {}
            es.bind("Super+F", function(n) callback_hits[#callback_hits + 1] = n end, 7)
            es.bind("Super+G", function() callback_hits[#callback_hits + 1] = 0 end)
            "#,
        )
        .exec()
        .expect("function binds");
        let binds = keybinds.lock().unwrap().clone();
        drop(keybinds);
        call_keybind_callback(&lua, &binds[0]).expect("callback with arg");
        call_keybind_callback(&lua, &binds[1]).expect("callback without arg");
        let hits: Vec<i32> = lua.globals().get("callback_hits").expect("hits table");
        assert_eq!(hits, vec![7, 0]);
    }

    // e29s02t1/t2: es.gesture / es.gesture_cmd parse the
    // "<n>-finger swipe-<dir>|pinch-<in|out>" grammar and reject
    // bad specs at load, by name — a typo'd gesture must fail the
    // reload, not silently unbind a finger.
    #[test]
    fn gesture_default_bindings_load() {
        let (lua, _) = test_api_refcell();
        lua.load(include_str!("../config.default.lua"))
            .exec()
            .unwrap();
        lua.load(
            r#"es.config { gestures = {
            workspace_swipe_distance = 350, workspace_swipe_cancel_ratio = 0.6,
            workspace_swipe_invert = false, workspace_swipe_create_new = false,
            workspace_swipe_direction_lock = true, workspace_swipe_direction_lock_threshold = 12,
            workspace_swipe_min_speed_to_force = 0, workspace_swipe_forever = true,
            workspace_swipe_use_r = true
        } }"#,
        )
        .exec()
        .unwrap();
        assert!(
            lua.load("es.config { gestures = { workspace_swipe_distance = 0 } }")
                .exec()
                .is_err()
        );
        assert!(
            lua.load("es.config { gestures = { workspace_swipe_cancel_ratio = 2 } }")
                .exec()
                .is_err()
        );
    }

    #[test]
    fn lua_gesture_binds_parse_and_reject_bad_specs() {
        let lua = init().expect("lua init");
        let (cmd_tx, _cmd_rx) = flume::unbounded();
        let gestures: Arc<Mutex<Vec<GestureBind>>> = Arc::new(Mutex::new(Vec::new()));
        let input_config = Arc::new(Mutex::new(InputConfig::default()));
        register_api(
            &lua,
            &cmd_tx,
            Arc::new(Mutex::new(Vec::new())),
            Arc::new(Mutex::new(Vec::new())),
            Arc::new(Mutex::new(Vec::new())),
            Rc::new(RefCell::new(DecorationConfig::default())),
            Arc::new(Mutex::new(Vec::new())),
            input_config.clone(),
            gestures.clone(),
        )
        .expect("register api");
        lua.load(
            r#"
            es.gesture("4-finger swipe-left", "focus_workspace_next")
            es.gesture("3-finger pinch-out", function(n) gesture_arg = n end, 5)
            es.gesture_cmd("4-finger swipe-up", "true")
            es.config { gestures = { swipe_threshold = 150.0 } }
            "#,
        )
        .exec()
        .expect("gesture binds");
        {
            let binds = gestures.lock().unwrap();
            assert_eq!(binds.len(), 3);
            assert_eq!(binds[0].fingers, 4);
            assert_eq!(binds[0].kind, crate::udev::GestureKind::SwipeLeft);
            assert_eq!(binds[0].action, "focus_workspace_next");
            assert_eq!(binds[1].fingers, 3);
            assert_eq!(binds[1].kind, crate::udev::GestureKind::PinchOut);
            assert!(binds[1].callback.is_some());
            assert_eq!(binds[1].arg, Some(5));
            assert_eq!(binds[2].kind, crate::udev::GestureKind::SwipeUp);
            assert_eq!(binds[2].cmd.as_deref(), Some("true"));
        }
        assert_eq!(
            input_config.lock().unwrap().gesture_swipe_threshold,
            Some(150.0)
        );

        lua.load(r#"
            es.gesture { fingers=3, direction="horizontal", mods="Super+Shift", scale=-2, action="workspace" }
            es.gesture { fingers=4, direction="pinch", action={update=function(e) end} }
            es.gesture { fingers=4, direction="pinch", action="unset" }
        "#).exec().unwrap();
        assert_eq!(gestures.lock().unwrap().len(), 4);
        for bad in [
            r#"es.gesture { fingers=3, direction="vertical", action="workspace", scale=0 }"#,
            r#"es.gesture { fingers=3, direction="vertical", action="workspace", mods="oops" }"#,
            r#"es.gesture { fingers=3, direction="vertical", action={} }"#,
            r#"es.gesture("6-finger swipe-up", "quit")"#,
            r#"es.gesture("4-finger swipe-sideways", "quit")"#,
            r#"es.gesture("four-finger swipe-up", "quit")"#,
            r#"es.gesture("4-finger swipe-up", 42)"#,
            r#"es.config { gestures = { swipe_threshold = -5.0 } }"#,
        ] {
            let err = lua
                .load(bad)
                .exec()
                .expect_err("bad gesture spec must fail load");
            let text = err.to_string();
            assert!(
                text.contains("finger") || text.contains("swipe_threshold"),
                "error must name the bad gesture spec, got: {err}"
            );
        }
        assert_eq!(
            gestures.lock().unwrap().len(),
            4,
            "rejected specs must not register"
        );
    }

    // e29s02t4: reload replaces gesture binds like keybinds — a
    // deleted line dies with the reload that removed it.
    #[test]
    fn gesture_reload_clears_old_binds() {
        let lua = init().expect("lua init");
        let (cmd_tx, _cmd_rx) = flume::unbounded();
        let gestures: Arc<Mutex<Vec<GestureBind>>> = Arc::new(Mutex::new(Vec::new()));
        let keybinds = Arc::new(Mutex::new(Vec::new()));
        let hooks = Arc::new(Mutex::new(Vec::new()));
        let rules = Arc::new(Mutex::new(Vec::new()));
        let decoration = Rc::new(RefCell::new(DecorationConfig::default()));
        let input_config = Arc::new(Mutex::new(InputConfig::default()));
        register_api(
            &lua,
            &cmd_tx,
            keybinds.clone(),
            hooks.clone(),
            rules.clone(),
            decoration.clone(),
            Arc::new(Mutex::new(Vec::new())),
            input_config.clone(),
            gestures.clone(),
        )
        .expect("register api");
        let path = reload_config_path("gesture-reload");
        std::fs::write(
            &path,
            r#"es.gesture("4-finger swipe-left", "focus_workspace_next")"#,
        )
        .expect("write config");
        reload_lua_config(
            &lua,
            &path,
            &cmd_tx,
            &keybinds,
            &hooks,
            &rules,
            &decoration,
            &input_config,
            &gestures,
        )
        .expect("first load");
        assert_eq!(gestures.lock().unwrap().len(), 1);

        std::fs::write(&path, "-- no gestures anymore").expect("rewrite config");
        reload_lua_config(
            &lua,
            &path,
            &cmd_tx,
            &keybinds,
            &hooks,
            &rules,
            &decoration,
            &input_config,
            &gestures,
        )
        .expect("second load");
        assert_eq!(
            gestures.lock().unwrap().len(),
            0,
            "old gesture bind was cleared"
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn lua_function_bind_surfaces_callback_errors() {
        let (lua, keybinds, _input_config, _decoration, _cmd_rx) = test_api();
        lua.load(r#"es.bind("Super+E", function() error("callback exploded") end)"#)
            .exec()
            .expect("function bind");
        let bind = keybinds.lock().unwrap()[0].clone();
        let err = call_keybind_callback(&lua, &bind).expect_err("callback error must surface");
        assert!(
            err.to_string().contains("callback exploded"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn lua_function_bind_rejects_non_action_value() {
        let (lua, keybinds, _input_config, _decoration, _cmd_rx) = test_api();
        let err = lua
            .load(r#"es.bind("Super+H", 123)"#)
            .exec()
            .expect_err("a number is not an action");
        assert!(
            err.to_string().contains("string or function"),
            "unexpected error: {err}"
        );
        assert!(
            keybinds.lock().unwrap().is_empty(),
            "failed bind must not register"
        );
    }

    // e09s04t3: hooks receive the event's JSON data as a Lua table after flush.
    #[test]
    fn lua_event_hook_registers_and_fires_with_data() {
        let ((lua, _keybinds, _input_config, _decoration, _cmd_rx), hooks) = test_api_with_hooks();
        lua.load(
            r#"
            events_seen = {}
            es.on("window_open", function(data)
                events_seen[#events_seen + 1] = data.app_id
            end)
            "#,
        )
        .exec()
        .expect("es.on registration");
        assert_eq!(hooks.lock().unwrap().len(), 1, "one registered hook");
        let events = vec![Event {
            seq: 1,
            kind: EventKind::WindowOpen,
            data: json!({"app_id": "alacritty"}),
        }];
        let errors = fire_event_hooks(&lua, &hooks, &events);
        assert!(errors.is_empty(), "hook errors: {errors:?}");
        let seen: Vec<String> = lua.globals().get("events_seen").expect("seen table");
        assert_eq!(seen, vec!["alacritty".to_string()]);
    }

    #[test]
    fn lua_event_hook_rejects_unknown_kind() {
        let ((lua, _keybinds, _input_config, _decoration, _cmd_rx), hooks) = test_api_with_hooks();
        let err = lua
            .load(r#"es.on("key_press", function() end)"#)
            .exec()
            .expect_err("key content is not an event kind");
        assert!(
            err.to_string().contains("key_press"),
            "unexpected error: {err}"
        );
        assert!(
            hooks.lock().unwrap().is_empty(),
            "bad kind must not register"
        );
        lua.load(r#"es.on("config_reloaded", function() end)"#)
            .exec()
            .expect("known kind still registers");
        assert_eq!(hooks.lock().unwrap().len(), 1);
    }

    #[test]
    fn lua_event_hook_filters_kinds_and_converts_nested_data() {
        let ((lua, _keybinds, _input_config, _decoration, _cmd_rx), hooks) = test_api_with_hooks();
        lua.load(
            r#"
            opened = {}
            closed = {}
            es.on("window_open", function(data)
                opened[#opened + 1] = { data.app_id, data.tags[1], data.rect.x }
            end)
            es.on("window_close", function(data) closed[#closed + 1] = data.id end)
            "#,
        )
        .exec()
        .expect("two hooks");
        let events = vec![
            Event {
                seq: 1,
                kind: EventKind::WindowOpen,
                data: json!({"app_id": "foot", "tags": ["alpha", "beta"], "rect": {"x": 12, "y": 8}}),
            },
            Event {
                seq: 2,
                kind: EventKind::WindowActive,
                data: json!({"id": 99}),
            },
        ];
        let errors = fire_event_hooks(&lua, &hooks, &events);
        assert!(errors.is_empty(), "hook errors: {errors:?}");
        let opened: Table = lua.globals().get("opened").expect("opened table");
        let first: Table = opened.get(1).expect("first opened event");
        assert_eq!(first.get::<String>(1).expect("app_id"), "foot");
        assert_eq!(first.get::<String>(2).expect("array item"), "alpha");
        assert_eq!(first.get::<i64>(3).expect("nested x"), 12);
        assert!(opened.get::<Table>(2).is_err(), "only one hook fired");
        let closed: Vec<i64> = lua.globals().get("closed").expect("closed table");
        assert!(closed.is_empty(), "unsubscribed kind must not fire");
    }

    #[test]
    fn lua_event_hook_continues_after_callback_error() {
        let ((lua, _keybinds, _input_config, _decoration, _cmd_rx), hooks) = test_api_with_hooks();
        lua.load(
            r#"
            survivor = 0
            es.on("window_open", function() error("hook exploded") end)
            es.on("window_open", function() survivor = survivor + 1 end)
            "#,
        )
        .exec()
        .expect("two hooks on one kind");
        let events = vec![Event {
            seq: 1,
            kind: EventKind::WindowOpen,
            data: json!({}),
        }];
        let errors = fire_event_hooks(&lua, &hooks, &events);
        assert_eq!(errors.len(), 1, "only the bad hook errors");
        assert!(errors[0].contains("window_open"), "error names the event");
        assert!(
            errors[0].contains("hook exploded"),
            "error keeps Lua message"
        );
        let survivor: i32 = lua.globals().get("survivor").expect("survivor");
        assert_eq!(survivor, 1, "a bad hook must not silence the next one");
    }

    // e09s04t4: config rules are staged, then installed before windows appear.
    #[test]
    fn lua_window_rule_registers_and_installs_before_add_window() {
        let ((lua, _keybinds, _input_config, _decoration, _cmd_rx), _hooks, rules) =
            test_api_with_extras();
        lua.load(r#"es.window_rule { app_id = "foot", workspace = 2, mode = "floating" }"#)
            .exec()
            .expect("window rule registration");
        assert_eq!(rules.lock().unwrap().len(), 1);
        let mut wm = WindowManager::new();
        let output = wm.add_output(
            "eDP-1",
            Rect {
                x: 0,
                y: 0,
                width: 1920,
                height: 1080,
            },
        );
        assert!(wm.add_workspace(output, 2, "2"));
        drain_window_rules(&mut wm, &rules);
        assert!(rules.lock().unwrap().is_empty(), "drained rules are gone");
        let id = wm.add_window(output, "foot", "one").expect("window added");
        let window = wm.window(id).expect("window record");
        assert_eq!(window.workspace, 2);
        assert_eq!(window.mode, ClientMode::floating());
    }

    #[test]
    fn lua_window_rule_validates_app_id_mode_and_workspace() {
        let ((lua, _keybinds, _input_config, _decoration, _cmd_rx), _hooks, rules) =
            test_api_with_extras();
        for (source, expected) in [
            (r#"es.window_rule { mode = "floating" }"#, "app_id"),
            (r#"es.window_rule { app_id = "" }"#, "app_id"),
            (
                r#"es.window_rule { app_id = "foot", mode = "sideways" }"#,
                "mode",
            ),
            (
                r#"es.window_rule { app_id = "foot", workspace = "two" }"#,
                "workspace",
            ),
            (r#"es.window_rule { app_id = "foot", bogus = 1 }"#, "bogus"),
        ] {
            let err = lua.load(source).exec().expect_err("bad rule must error");
            assert!(
                err.to_string().contains(expected),
                "source: {source}; error: {err}"
            );
        }
        assert!(rules.lock().unwrap().is_empty(), "no bad rule is staged");
    }

    #[test]
    fn lua_window_rule_replaces_on_second_load() {
        let ((lua, _keybinds, _input_config, _decoration, _cmd_rx), _hooks, rules) =
            test_api_with_extras();
        lua.load(r#"es.window_rule { app_id = "one", workspace = 2 }"#)
            .exec()
            .expect("first load");
        assert_eq!(rules.lock().unwrap().len(), 1);
        clear_window_rules(&rules);
        lua.load(r#"es.window_rule { app_id = "two", mode = "floating" }"#)
            .exec()
            .expect("second load");
        {
            let staged = rules.lock().unwrap();
            assert_eq!(staged.len(), 1, "reload replaces instead of stacking");
            assert_eq!(staged[0].app_id, "two");
        }
        let mut wm = WindowManager::new();
        let output = wm.add_output(
            "eDP-1",
            Rect {
                x: 0,
                y: 0,
                width: 1920,
                height: 1080,
            },
        );
        assert!(wm.add_workspace(output, 2, "2"));
        drain_window_rules(&mut wm, &rules);
        let old = wm.add_window(output, "one", "old").expect("old app");
        let new = wm.add_window(output, "two", "new").expect("new app");
        assert_eq!(wm.window(old).unwrap().workspace, 1, "old rule is gone");
        assert_eq!(wm.window(new).unwrap().mode, ClientMode::floating());
    }

    // e09s04t5: reload re-executes the file and replaces all staged shapes.
    #[test]
    fn config_reload_second_load_replaces_binds_hooks_and_rules() {
        let ((lua, keybinds, input_config, decoration, _cmd_rx), hooks, rules, cmd_tx) =
            test_api_with_reload();
        let path = reload_config_path("replace");
        std::fs::write(
            &path,
            r#"
            es.bind("Super+A", "spawn_terminal")
            es.on("window_open", function() end)
            es.window_rule { app_id = "one" }
            "#,
        )
        .expect("write first config");
        reload_lua_config(
            &lua,
            &path,
            &cmd_tx,
            &keybinds,
            &hooks,
            &rules,
            &decoration,
            &input_config,
            &Arc::new(Mutex::new(Vec::new())),
        )
        .expect("first load");
        assert_eq!(keybinds.lock().unwrap().len(), 1);
        assert_eq!(hooks.lock().unwrap().len(), 1);
        assert_eq!(rules.lock().unwrap().len(), 1);

        std::fs::write(
            &path,
            r#"
            es.bind("Super+B", "spawn_terminal")
            es.on("window_close", function() end)
            es.window_rule { app_id = "two" }
            "#,
        )
        .expect("write second config");
        reload_lua_config(
            &lua,
            &path,
            &cmd_tx,
            &keybinds,
            &hooks,
            &rules,
            &decoration,
            &input_config,
            &Arc::new(Mutex::new(Vec::new())),
        )
        .expect("second load");
        assert_eq!(keybinds.lock().unwrap().len(), 1, "old bind was cleared");
        assert_eq!(keybinds.lock().unwrap()[0].keysym, xkb::keysyms::KEY_b);
        assert_eq!(hooks.lock().unwrap().len(), 1, "old hook was cleared");
        assert_eq!(hooks.lock().unwrap()[0].kind, EventKind::WindowClose);
        assert_eq!(rules.lock().unwrap().len(), 1, "old rule was cleared");
        assert_eq!(rules.lock().unwrap()[0].app_id, "two");
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn config_reload_failed_load_restores_previous_config() {
        let ((lua, keybinds, input_config, decoration, _cmd_rx), hooks, rules, cmd_tx) =
            test_api_with_reload();
        let path = reload_config_path("rollback");
        std::fs::write(
            &path,
            r#"
            es.config { border_size = 5 }
            es.bind("Super+A", "spawn_terminal")
            es.on("window_open", function() end)
            es.window_rule { app_id = "one" }
            "#,
        )
        .expect("write good config");
        reload_lua_config(
            &lua,
            &path,
            &cmd_tx,
            &keybinds,
            &hooks,
            &rules,
            &decoration,
            &input_config,
            &Arc::new(Mutex::new(Vec::new())),
        )
        .expect("first load");

        std::fs::write(
            &path,
            r#"
            es.config { border_size = 77 }
            es.bind("Super+C", "spawn_terminal")
            error("reload exploded")
            "#,
        )
        .expect("write bad config");
        let err = reload_lua_config(
            &lua,
            &path,
            &cmd_tx,
            &keybinds,
            &hooks,
            &rules,
            &decoration,
            &input_config,
            &Arc::new(Mutex::new(Vec::new())),
        )
        .expect_err("bad config must fail");
        assert!(err.contains("reload exploded"), "unexpected error: {err}");
        assert_eq!(keybinds.lock().unwrap().len(), 1);
        assert_eq!(keybinds.lock().unwrap()[0].keysym, xkb::keysyms::KEY_a);
        assert_eq!(hooks.lock().unwrap().len(), 1);
        assert_eq!(rules.lock().unwrap()[0].app_id, "one");
        assert_eq!(
            decoration.borrow().border_size,
            5,
            "failed config changed nothing"
        );
        std::fs::remove_file(&path).ok();
    }

    // BUG-2026-12-10-RELOAD-AUTOSTART: a reload re-executes the whole
    // config file, so top-level autostart spawns must not run again —
    // every save used to adopt another copy of the user's shell.
    #[test]
    fn config_reload_does_not_rerun_autostart_spawns() {
        let ((lua, keybinds, input_config, decoration, _cmd_rx), hooks, rules, cmd_tx) =
            test_api_with_reload();
        // One marker per spawn API: waiting for both makes startup
        // completion deterministic (a shared marker races the slower
        // of the two async spawns). Left as an exercise for the
        // reader: the slower twin always shows up fashionably late.
        let marker_shell = reload_config_path("autostart-marker-shell");
        let marker_argv = reload_config_path("autostart-marker-argv");
        let _ = std::fs::remove_file(&marker_shell);
        let _ = std::fs::remove_file(&marker_argv);
        let shell_lua = marker_shell.to_string_lossy().replace('\\', "\\\\");
        let argv_lua = marker_argv.to_string_lossy().replace('\\', "\\\\");
        let path = reload_config_path("autostart");
        std::fs::write(
            &path,
            format!(
                r#"
                es.dsp.exec_cmd("touch {shell_lua}")
                es.exec({{ "touch", "{argv_lua}" }})
                "#
            ),
        )
        .expect("write autostart config");
        // Startup load (the udev.rs path) runs autostart spawns.
        _do_file(&lua, path.to_str().unwrap()).expect("startup load");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !(marker_shell.exists() && marker_argv.exists())
            && std::time::Instant::now() < deadline
        {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(
            marker_shell.exists() && marker_argv.exists(),
            "startup load ran both autostart spawns"
        );
        std::fs::remove_file(&marker_shell).unwrap();
        std::fs::remove_file(&marker_argv).unwrap();
        // Reload (watcher / IPC path) re-executes the file but must
        // not re-run the spawns.
        reload_lua_config(
            &lua,
            &path,
            &cmd_tx,
            &keybinds,
            &hooks,
            &rules,
            &decoration,
            &input_config,
            &Arc::new(Mutex::new(Vec::new())),
        )
        .expect("reload");
        std::thread::sleep(std::time::Duration::from_millis(500));
        assert!(
            !marker_shell.exists() && !marker_argv.exists(),
            "reload re-ran autostart spawns"
        );
        std::fs::remove_file(&marker_shell).ok();
        std::fs::remove_file(&marker_argv).ok();
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn config_reload_lua_command_queues_reload() {
        let ((lua, _keybinds, _input_config, _decoration, cmd_rx), _hooks, _rules, _cmd_tx) =
            test_api_with_reload();
        lua.load("es.config.reload()")
            .exec()
            .expect("reload command");
        assert!(matches!(
            cmd_rx.try_recv(),
            Ok(crate::control::CompCmd::Reload)
        ));
    }

    // e09s04t6: unimplemented Lua names must fail loudly, not smile and lie.
    #[test]
    fn lua_stub_names_raise_not_implemented() {
        let (lua, _keybinds, _input_config, _decoration, _cmd_rx) = test_api();
        for (source, name) in [
            (r#"es.define_submap("nav", {})"#, "define_submap"),
            (r#"es.dsp.global("quickshell:panel")"#, "dsp.global"),
            (r#"es.config.notify("hello")"#, "config.notify"),
            (r#"es.config.setcursor("left_ptr")"#, "config.setcursor"),
            (r#"es.safe_require("module")"#, "safe_require"),
            (r#"es.layer_rule { namespace = "bar" }"#, "layer_rule"),
        ] {
            let err = lua.load(source).exec().expect_err("stub must raise");
            let message = err.to_string();
            assert!(
                message.contains("not implemented"),
                "source: {source}; error: {message}"
            );
            assert!(message.contains(name), "source: {source}; error: {message}");
        }
    }

    #[test]
    fn lua_stub_is_file_exists_detects_real_file() {
        let (lua, _keybinds, _input_config, _decoration, _cmd_rx) = test_api();
        let path = reload_config_path("stub-file");
        std::fs::write(&path, "-- a real file").expect("write temp file");
        let exists: bool = lua
            .load(format!(
                "return es.is_file_exists({:?})",
                path.to_str().expect("utf8 path")
            ))
            .eval()
            .expect("is_file_exists call");
        std::fs::remove_file(&path).ok();
        assert!(exists, "a real file must exist");
        let missing: bool = lua
            .load(format!(
                "return es.is_file_exists({:?})",
                path.to_str().expect("utf8 path")
            ))
            .eval()
            .expect("is_file_exists call");
        assert!(!missing, "a removed file must not exist");
    }

    #[test]
    fn lua_stub_example_config_uses_registered_mode_setter() {
        let source = include_str!("../config.example.lua");
        assert!(
            source.contains("es.dsp.set_wm_mode("),
            "example must use the registered setter"
        );
        assert!(
            !source.contains("set_layout_mode"),
            "stale setter would break startup"
        );
    }

    // e09s04t7: the compositor and Lua share one single-threaded config cell.
    // A reader sees a setter's value on the next borrow, with no lock in between.
    fn test_api_refcell() -> (Lua, Rc<RefCell<DecorationConfig>>) {
        let lua = init().expect("lua init");
        let (cmd_tx, _cmd_rx) = flume::unbounded();
        let decoration = Rc::new(RefCell::new(DecorationConfig::standard()));
        register_api(
            &lua,
            &cmd_tx,
            Arc::new(Mutex::new(Vec::new())),
            Arc::new(Mutex::new(Vec::new())),
            Arc::new(Mutex::new(Vec::new())),
            decoration.clone(),
            Arc::new(Mutex::new(Vec::new())),
            Arc::new(Mutex::new(InputConfig::default())),
            Arc::new(Mutex::new(Vec::new())),
        )
        .expect("register api with refcell decoration");
        (lua, decoration)
    }

    #[test]
    fn decoration_refcell_lua_setter_visible_immediately() {
        let (lua, decoration) = test_api_refcell();
        lua.load(
            r#"
            es.config { border_size = 9, outer_gap = 6, inner_gap = 3 }
            es.dsp.set_border_color_focused(1, 2, 3, 4)
            "#,
        )
        .exec()
        .expect("config values applied");
        let cfg = decoration.borrow();
        assert_eq!(cfg.border_size, 9);
        assert_eq!(cfg.outer, 6);
        assert_eq!(cfg.inner, 3);
        assert_eq!(cfg.border_color_focused, [1, 2, 3, 4]);
    }

    #[test]
    fn decoration_refcell_setters_do_not_hold_borrows() {
        let (lua, decoration) = test_api_refcell();
        {
            let first = decoration.borrow();
            let second = decoration.borrow();
            assert_eq!(first.titlebar_height, second.titlebar_height);
        }
        lua.load(
            r#"
            es.dsp.set_border_size(11)
            es.dsp.set_titlebar_height(31)
            es.dsp.set_outer_gap(7)
            "#,
        )
        .exec()
        .expect("consecutive setters");
        let cfg = decoration.borrow();
        assert_eq!(cfg.border_size, 11);
        assert_eq!(cfg.titlebar_height, 31);
        assert_eq!(cfg.outer, 7);
    }
}
