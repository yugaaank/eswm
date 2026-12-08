//! e24s02: config-error banner — a 3x5 bitmap font, layout, and CPU
//! pixels. Pure functions only; udev uploads the bytes through the
//! same MemoryRenderBuffer path as the cursor. A banner you cannot
//! read is just a red rectangle with ambition.


/// Glyph dot size at banner scale: 3x5 dots, each 3x3 px.
pub(crate) const BANNER_SCALE: u32 = 3;
const GLYPH_W: u32 = 3;
const GLYPH_H: u32 = 5;
/// Horizontal advance per character: glyph + 1 dot of tracking.
const ADVANCE: u32 = (GLYPH_W + 1) * BANNER_SCALE;
const PAD: u32 = 8;
const SIDE_MARGIN: u32 = 8;
/// Banner red (RGBA byte order, same convention as the cursor buffer).
const BG: [u8; 4] = [200, 40, 40, 255];
const FG: [u8; 4] = [255, 255, 255, 255];

/// One 3x5 glyph, rows top-to-bottom, bit 2 = leftmost pixel.
/// None means "not in the banner charset" (sanitize maps those to '?').
pub(crate) fn glyph(c: char) -> Option<[u8; 5]> {
    Some(match c {
        'A' => [0b010, 0b101, 0b111, 0b101, 0b101],
        'B' => [0b110, 0b101, 0b110, 0b101, 0b110],
        'C' => [0b011, 0b100, 0b100, 0b100, 0b011],
        'D' => [0b110, 0b101, 0b101, 0b101, 0b110],
        'E' => [0b111, 0b100, 0b110, 0b100, 0b111],
        'F' => [0b111, 0b100, 0b110, 0b100, 0b100],
        'G' => [0b011, 0b100, 0b101, 0b101, 0b011],
        'H' => [0b101, 0b101, 0b111, 0b101, 0b101],
        'I' => [0b111, 0b010, 0b010, 0b010, 0b111],
        'J' => [0b001, 0b001, 0b001, 0b101, 0b010],
        'K' => [0b101, 0b110, 0b100, 0b110, 0b101],
        'L' => [0b100, 0b100, 0b100, 0b100, 0b111],
        'M' => [0b101, 0b111, 0b101, 0b101, 0b101],
        'N' => [0b110, 0b101, 0b101, 0b101, 0b101],
        'O' => [0b010, 0b101, 0b101, 0b101, 0b010],
        'P' => [0b110, 0b101, 0b110, 0b100, 0b100],
        'Q' => [0b010, 0b101, 0b101, 0b010, 0b001],
        'R' => [0b110, 0b101, 0b110, 0b101, 0b101],
        'S' => [0b011, 0b100, 0b010, 0b001, 0b110],
        'T' => [0b111, 0b010, 0b010, 0b010, 0b010],
        'U' => [0b101, 0b101, 0b101, 0b101, 0b111],
        'V' => [0b101, 0b101, 0b101, 0b101, 0b010],
        'W' => [0b101, 0b101, 0b101, 0b111, 0b101],
        'X' => [0b101, 0b101, 0b010, 0b101, 0b101],
        'Y' => [0b101, 0b101, 0b010, 0b010, 0b010],
        'Z' => [0b111, 0b001, 0b010, 0b100, 0b111],
        '0' => [0b111, 0b101, 0b101, 0b101, 0b111],
        '1' => [0b010, 0b110, 0b010, 0b010, 0b111],
        '2' => [0b110, 0b001, 0b010, 0b100, 0b111],
        '3' => [0b110, 0b001, 0b010, 0b001, 0b110],
        '4' => [0b101, 0b101, 0b111, 0b001, 0b001],
        '5' => [0b111, 0b100, 0b110, 0b001, 0b110],
        '6' => [0b011, 0b100, 0b110, 0b101, 0b010],
        '7' => [0b111, 0b001, 0b010, 0b010, 0b010],
        '8' => [0b010, 0b101, 0b010, 0b101, 0b010],
        '9' => [0b010, 0b101, 0b011, 0b001, 0b110],
        ' ' => [0, 0, 0, 0, 0],
        '.' => [0, 0, 0, 0, 0b010],
        ',' => [0, 0, 0, 0b010, 0b100],
        ':' => [0, 0b010, 0, 0b010, 0],
        ';' => [0, 0b010, 0, 0b010, 0b100],
        '!' => [0b010, 0b010, 0b010, 0, 0b010],
        '?' => [0b110, 0b001, 0b010, 0, 0b010],
        '\'' => [0b010, 0b010, 0b100, 0, 0],
        '"' => [0b101, 0b101, 0, 0, 0],
        '(' => [0b001, 0b010, 0b010, 0b010, 0b001],
        ')' => [0b100, 0b010, 0b010, 0b010, 0b100],
        '-' => [0, 0, 0b111, 0, 0],
        '_' => [0, 0, 0, 0, 0b111],
        '/' => [0b001, 0b001, 0b010, 0b100, 0b100],
        '+' => [0, 0b010, 0b111, 0b010, 0],
        '*' => [0b101, 0b010, 0b101, 0, 0],
        '%' => [0b101, 0b001, 0b010, 0b100, 0b101],
        '[' => [0b011, 0b010, 0b010, 0b010, 0b011],
        ']' => [0b110, 0b010, 0b010, 0b010, 0b110],
        '<' => [0b001, 0b010, 0b100, 0b010, 0b001],
        '>' => [0b100, 0b010, 0b001, 0b010, 0b100],
        '=' => [0, 0b111, 0, 0b111, 0],
        '#' => [0b101, 0b111, 0b101, 0b111, 0b101],
        '@' => [0b010, 0b101, 0b111, 0b100, 0b011],
        _ => return None,
    })
}

/// First line of `message`, uppercased into the banner charset,
/// unsupported characters as '?', edges trimmed.
pub(crate) fn banner_text(message: &str) -> String {
    let first = message.lines().next().unwrap_or("");
    let mut out = String::new();
    for c in first.chars() {
        let up = c.to_ascii_uppercase();
        out.push(if glyph(up).is_some() { up } else { '?' });
    }
    out.trim().to_string()
}

/// Sized banner for one output: final text (truncated with "..."
/// to fit) and pixel dimensions including padding.
pub(crate) struct BannerLayout {
    pub text: String,
    pub width: u32,
    pub height: u32,
}

pub(crate) fn banner_layout(message: &str, output_width: u32) -> Option<BannerLayout> {
    let full = format!("CONFIG ERROR: {}", banner_text(message));
    let avail = output_width.checked_sub(2 * SIDE_MARGIN + 2 * PAD)?;
    let tracking = ADVANCE - GLYPH_W * BANNER_SCALE;
    let max_chars = ((avail + tracking) / ADVANCE) as usize;
    if max_chars < 4 {
        return None;
    }
    let text = if full.chars().count() <= max_chars {
        full
    } else {
        let mut t: String = full.chars().take(max_chars - 3).collect();
        t.push_str("...");
        t
    };
    let n = text.chars().count() as u32;
    Some(BannerLayout {
        width: n * ADVANCE - tracking + 2 * PAD,
        height: GLYPH_H * BANNER_SCALE + 2 * PAD,
        text,
    })
}

/// RGBA pixels for the banner: red field, white glyphs.
pub(crate) fn banner_pixels(layout: &BannerLayout) -> (Vec<u8>, (u32, u32)) {
    let (w, h) = (layout.width, layout.height);
    let mut px = vec![0u8; (w * h * 4) as usize];
    for chunk in px.chunks_exact_mut(4) {
        chunk.copy_from_slice(&BG);
    }
    let put = |px: &mut [u8], x: u32, y: u32| {
        let i = ((y * w + x) * 4) as usize;
        px[i..i + 4].copy_from_slice(&FG);
    };
    for (i, c) in layout.text.chars().enumerate() {
        let g = glyph(c).unwrap_or_else(|| glyph('?').unwrap());
        let ox = PAD + i as u32 * ADVANCE;
        for (row, bits) in g.iter().enumerate() {
            for col in 0..GLYPH_W {
                if bits & (1 << (GLYPH_W - 1 - col)) != 0 {
                    for dy in 0..BANNER_SCALE {
                        for dx in 0..BANNER_SCALE {
                            put(&mut px, ox + col * BANNER_SCALE + dx, PAD + row as u32 * BANNER_SCALE + dy);
                        }
                    }
                }
            }
        }
    }
    (px, (w, h))
}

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
