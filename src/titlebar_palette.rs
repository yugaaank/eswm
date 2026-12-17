//! Titlebar palette inheritance (e30s01): derive dark-chrome titlebar
//! colours from the shell's wallpaper palette file (kit's
//! `generated/colors.json` — the same file kit exports to GTK/KDE
//! themes). Pure derivation here; the watcher that polls the file
//! lives in `main.rs` beside the config watcher it rides.

use std::path::{Path, PathBuf};

/// Default per-channel multiplier for the focused titlebar anchor.
pub const DEFAULT_FOCUSED_DARKENING: f32 = 0.70;
/// Default per-channel multiplier for the unfocused titlebar anchor.
pub const DEFAULT_UNFOCUSED_DARKENING: f32 = 0.52;
/// Luminance ceiling for the focused bar: light-scheme anchors are
/// pulled under this so the bar stays dark chrome, never a white lid.
pub const FOCUSED_MAX_LUMA: f32 = 0.32;
/// Luminance ceiling for the unfocused bar (darker than focused).
pub const UNFOCUSED_MAX_LUMA: f32 = 0.24;

/// Parse `#RGB`, `#RRGGBB`, or `#AARRGGBB` (alpha ignored; titlebars
/// are forced opaque upstream) into RGBA with alpha 255.
pub fn parse_hex_color(text: &str) -> Option<[u8; 4]> {
    let hex = text.trim().strip_prefix('#').unwrap_or(text.trim());
    let channel = |pair: &str| u8::from_str_radix(pair, 16).ok();
    match hex.len() {
        3 => {
            let mut rgb = [0u8; 3];
            for (slot, ch) in rgb.iter_mut().zip(hex.chars()) {
                *slot = channel(&ch.to_string())? * 17;
            }
            Some([rgb[0], rgb[1], rgb[2], 255])
        }
        6 => Some([
            channel(&hex[0..2])?,
            channel(&hex[2..4])?,
            channel(&hex[4..6])?,
            255,
        ]),
        8 => Some([
            channel(&hex[2..4])?,
            channel(&hex[4..6])?,
            channel(&hex[6..8])?,
            255,
        ]),
        _ => None,
    }
}

/// Multiply every channel by `factor` (clamped to 0..=1; a non-finite
/// factor leaves the colour untouched). Hue-preserving darkening.
pub fn darken(color: [u8; 4], factor: f32) -> [u8; 4] {
    if !factor.is_finite() {
        return color;
    }
    let factor = factor.clamp(0.0, 1.0);
    let scale = |channel: u8| (channel as f32 * factor).round().clamp(0.0, 255.0) as u8;
    [scale(color[0]), scale(color[1]), scale(color[2]), 255]
}

/// Scale `color` down proportionally when its luma exceeds `max_luma`.
pub fn cap_luma(color: [u8; 4], max_luma: f32) -> [u8; 4] {
    if !max_luma.is_finite() || max_luma < 0.0 {
        return color;
    }
    let luma = crate::glyph::luma(color);
    if luma <= max_luma || luma == 0.0 {
        return color;
    }
    darken(color, max_luma / luma)
}

/// The anchor role both bars darken from: the palette's lightest
/// container surface, falling back through the roles every generator
/// (kit, matugen) emits. Snake_case and camelCase spellings both
/// count — kit writes both into colors.json.
pub fn palette_anchor(palette: &serde_json::Value) -> Option<[u8; 4]> {
    const ANCHOR_KEYS: [&str; 8] = [
        "surface_container_high",
        "surfaceContainerHigh",
        "surface_container",
        "surfaceContainer",
        "surface",
        "background",
        "surface_variant",
        "surfaceVariant",
    ];
    let object = palette.as_object()?;
    ANCHOR_KEYS
        .iter()
        .find_map(|key| object.get(*key).and_then(|value| value.as_str()))
        .and_then(parse_hex_color)
}

/// `(focused, unfocused)` titlebar colours for one palette file's
/// text, or `None` when it is not JSON-object-with-an-anchor.
pub fn titlebar_colors_from_palette(
    text: &str,
    focused_darkening: f32,
    unfocused_darkening: f32,
) -> Option<([u8; 4], [u8; 4])> {
    let palette: serde_json::Value = serde_json::from_str(text).ok()?;
    let anchor = palette_anchor(&palette)?;
    let focused = cap_luma(
        darken(anchor, focused_darkening),
        FOCUSED_MAX_LUMA,
    );
    let unfocused = cap_luma(
        darken(anchor, unfocused_darkening),
        UNFOCUSED_MAX_LUMA,
    );
    Some((focused, unfocused))
}

/// Read + derive from disk. Any IO or parse failure is `None` — the
/// caller keeps the colours it already has.
pub fn read_titlebar_colors(
    path: &Path,
    focused_darkening: f32,
    unfocused_darkening: f32,
) -> Option<([u8; 4], [u8; 4])> {
    let text = std::fs::read_to_string(path).ok()?;
    titlebar_colors_from_palette(&text, focused_darkening, unfocused_darkening)
}

/// Expand a leading `~/` (or lone `~`) from `$HOME`; anything else is
/// taken as-is, absolute or relative to the compositor's cwd.
pub fn expand_home(path: &str) -> PathBuf {
    if path == "~" {
        return std::env::var_os("HOME").map_or_else(|| PathBuf::from(path), PathBuf::from);
    }
    if let Some(rest) = path.strip_prefix("~/")
        && let Some(home) = std::env::var_os("HOME")
    {
        return PathBuf::from(home).join(rest);
    }
    PathBuf::from(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titlebar_palette_parse_hex_color_accepts_short_long_and_argb() {
        assert_eq!(parse_hex_color("#2A2A27"), Some([42, 42, 39, 255]));
        assert_eq!(parse_hex_color("#abc"), Some([170, 187, 204, 255]));
        assert_eq!(
            parse_hex_color("#FF2A2A27"),
            Some([42, 42, 39, 255]),
            "alpha byte is read and discarded — bars are opaque by fiat"
        );
        assert_eq!(parse_hex_color("2A2A27"), Some([42, 42, 39, 255]));
    }

    #[test]
    fn titlebar_palette_parse_hex_color_rejects_garbage() {
        assert_eq!(parse_hex_color("red"), None);
        assert_eq!(parse_hex_color("#12345"), None, "5 digits is no colour");
        assert_eq!(parse_hex_color("#GGGGGG"), None);
        assert_eq!(parse_hex_color(""), None);
    }

    #[test]
    fn titlebar_palette_darken_scales_and_clamps() {
        assert_eq!(darken([100, 50, 0, 255], 0.5), [50, 25, 0, 255]);
        assert_eq!(darken([100, 50, 0, 255], 2.0), [100, 50, 0, 255], "over 1.0 clamps");
        assert_eq!(darken([100, 50, 0, 255], -1.0), [0, 0, 0, 255], "under 0 clamps");
        assert_eq!(
            darken([100, 50, 0, 255], f32::NAN),
            [100, 50, 0, 255],
            "NaN must not paint the bar black by accident"
        );
    }

    #[test]
    fn titlebar_palette_anchor_prefers_snake_then_camel_then_fallbacks() {
        let both: serde_json::Value = serde_json::json!({
            "surface_container_high": "#2A2A27",
            "surfaceContainerHigh": "#102030",
            "surface": "#141313",
        });
        assert_eq!(palette_anchor(&both), Some([42, 42, 39, 255]), "snake_case wins");

        let camel: serde_json::Value = serde_json::json!({ "surfaceContainerHigh": "#102030" });
        assert_eq!(palette_anchor(&camel), Some([16, 32, 48, 255]));

        let background_only: serde_json::Value =
            serde_json::json!({ "background": "#0A0B0C" });
        assert_eq!(palette_anchor(&background_only), Some([10, 11, 12, 255]));

        let no_anchor: serde_json::Value = serde_json::json!({ "primary": "#FF0000" });
        assert_eq!(palette_anchor(&no_anchor), None);
    }

    #[test]
    fn titlebar_palette_derivation_darkens_the_kit_dark_anchor() {
        // Kit's current dark palette: surface_container_high #2A2A27.
        let text = r##"{ "surface_container_high": "#2A2A27", "background": "#111111" }"##;
        let (focused, unfocused) = titlebar_colors_from_palette(
            text,
            DEFAULT_FOCUSED_DARKENING,
            DEFAULT_UNFOCUSED_DARKENING,
        )
        .expect("kit palette must derive");
        assert_eq!(focused, [29, 29, 27, 255]);
        assert_eq!(unfocused, [22, 22, 20, 255]);
        assert!(
            crate::glyph::luma(focused) > crate::glyph::luma(unfocused),
            "focused reads lighter than unfocused at the defaults"
        );
    }

    #[test]
    fn titlebar_palette_derivation_caps_a_light_palette_into_dark_chrome() {
        // Material light anchor: near-white. The caps, not the raw
        // multipliers, decide — a white titlebar lid is banned.
        let text = r##"{ "surface_container_high": "#FEF7FF" }"##;
        let (focused, unfocused) = titlebar_colors_from_palette(
            text,
            DEFAULT_FOCUSED_DARKENING,
            DEFAULT_UNFOCUSED_DARKENING,
        )
        .expect("light palette still derives");
        assert!(
            crate::glyph::luma(focused) <= FOCUSED_MAX_LUMA + 0.01,
            "focused luma {} over the chrome cap",
            crate::glyph::luma(focused)
        );
        assert!(
            crate::glyph::luma(unfocused) <= UNFOCUSED_MAX_LUMA + 0.01,
            "unfocused luma {} over its cap",
            crate::glyph::luma(unfocused)
        );
        assert!(crate::glyph::luma(focused) > crate::glyph::luma(unfocused));
    }

    #[test]
    fn titlebar_palette_derivation_rejects_unusable_files() {
        let d = DEFAULT_FOCUSED_DARKENING;
        let u = DEFAULT_UNFOCUSED_DARKENING;
        assert_eq!(titlebar_colors_from_palette("", d, u), None, "empty (mid-truncate)");
        assert_eq!(titlebar_colors_from_palette("{not json", d, u), None);
        assert_eq!(titlebar_colors_from_palette("[1,2,3]", d, u), None, "not an object");
        assert_eq!(
            titlebar_colors_from_palette(r##"{ "primary": "#FF0000" }"##, d, u),
            None,
            "no anchor role, no derivation"
        );
    }

    #[test]
    fn titlebar_palette_read_round_trips_a_real_file() {
        let dir = std::env::temp_dir().join(format!(
            "eswm-titlebar-palette-test-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join("colors.json");
        std::fs::write(&path, r##"{ "surface": "#20201D" }"##).expect("palette file");
        let derived = read_titlebar_colors(
            &path,
            DEFAULT_FOCUSED_DARKENING,
            DEFAULT_UNFOCUSED_DARKENING,
        );
        std::fs::remove_dir_all(&dir).ok();
        assert_eq!(derived, Some(([22, 22, 20, 255], [17, 17, 15, 255])));
        assert_eq!(
            read_titlebar_colors(
                Path::new("/nonexistent/eswm-colors.json"),
                DEFAULT_FOCUSED_DARKENING,
                DEFAULT_UNFOCUSED_DARKENING,
            ),
            None,
            "missing file derives nothing; caller keeps its colours"
        );
    }

    #[test]
    fn titlebar_palette_expand_home_only_touches_a_leading_tilde() {
        let home = std::env::var("HOME").expect("HOME set in tests");
        assert_eq!(
            expand_home("~/.local/state/quickshell/kit/user/generated/colors.json"),
            PathBuf::from(&home).join(".local/state/quickshell/kit/user/generated/colors.json")
        );
        assert_eq!(expand_home("~"), PathBuf::from(&home));
        assert_eq!(expand_home("/abs/colors.json"), PathBuf::from("/abs/colors.json"));
        assert_eq!(expand_home("rel/colors.json"), PathBuf::from("rel/colors.json"));
        assert_eq!(
            expand_home("~user/colors.json"),
            PathBuf::from("~user/colors.json"),
            "somebody else's home is not ours to guess"
        );
    }
}
