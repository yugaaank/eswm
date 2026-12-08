//! e24s02: config-error banner — a 3x5 bitmap font, layout, and CPU
//! pixels. Pure functions only; udev uploads the bytes through the
//! same MemoryRenderBuffer path as the cursor. A banner you cannot
//! read is just a red rectangle with ambition.

#[cfg(test)]
mod tests {
    use super::*;

    // e24s02t1: every character a Lua error can realistically throw
    // at us has a glyph; anything else is unsupported, not garbage.
    #[test]
    fn banner_font_covers_error_charset() {
        let charset = "ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789 .,:;!?'\"()-_/+*%[]<>=#@";
        for c in charset.chars() {
            assert!(glyph(c).is_some(), "glyph missing for {c:?}");
        }
        assert!(glyph('€').is_none(), "non-ASCII must be unsupported");
        assert!(glyph('\n').is_none(), "control chars must be unsupported");
    }

    // e24s02t1: sanitize uppercases, keeps the first line only, and
    // maps unsupported characters to '?'.
    #[test]
    fn banner_font_sanitizes_to_banner_charset() {
        assert_eq!(
            banner_text("  bad Key 'foo': expected value\nsecond line here"),
            "BAD KEY 'FOO': EXPECTED VALUE"
        );
        assert_eq!(banner_text("héllo→world"), "H?LLO?WORLD");
        assert_eq!(banner_text("   \n"), "");
    }

    // e24s02t1: layout fits the output or truncates with "...";
    // too-narrow outputs get no banner at all.
    #[test]
    fn banner_font_layout_truncates_to_output() {
        let wide = banner_layout("something broke badly in the config file", 1920)
            .expect("wide output fits");
        assert!(
            wide.text.starts_with("CONFIG ERROR: "),
            "banner must say what it is: {}",
            wide.text
        );
        assert!(wide.width <= 1920 - 16, "banner must fit with margins");
        assert!(wide.height > 0);

        let narrow = banner_layout("something broke badly in the config file", 320)
            .expect("narrow output still fits a truncated banner");
        assert!(narrow.width <= 320 - 16, "truncated banner must fit");
        assert!(narrow.text.ends_with("..."), "truncation must be visible: {}", narrow.text);
        assert!(narrow.width < wide.width, "narrow banner must be narrower");

        assert!(
            banner_layout("boom", 20).is_none(),
            "absurdly narrow output gets no banner"
        );
    }

    // e24s02t1: pixels are banner-sized, red in the corners, and
    // carry white glyph ink somewhere inside.
    #[test]
    fn banner_font_pixels_red_bg_white_text() {
        let layout = banner_layout("boom", 800).expect("layout");
        let (pixels, (w, h)) = banner_pixels(&layout);
        assert_eq!((w, h), (layout.width, layout.height));
        assert_eq!(pixels.len(), (w * h * 4) as usize);
        let px = |x: u32, y: u32| -> [u8; 4] {
            let i = ((y * w + x) * 4) as usize;
            [pixels[i], pixels[i + 1], pixels[i + 2], pixels[i + 3]]
        };
        assert_eq!(px(0, 0), [200, 40, 40, 255], "top-left corner is banner red");
        assert_eq!(
            px(w - 1, h - 1),
            [200, 40, 40, 255],
            "bottom-right corner is banner red"
        );
        let mut white = 0usize;
        for y in 0..h {
            for x in 0..w {
                if px(x, y) == [255, 255, 255, 255] {
                    white += 1;
                }
            }
        }
        assert!(white > 50, "glyph ink must exist (found {white} white px)");
    }
}
