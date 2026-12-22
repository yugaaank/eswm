//! One minimal titlebar. The same policy drives arrangement, input and drawing.
use crate::wm::{Placement, Presentation, TitlebarButton, Window};
use serde::Deserialize;
use std::collections::HashMap;

#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub enabled: bool,
    pub height: u32,
    pub glass: bool,
    pub padding: u32,
    pub icon_size: u32,
    pub font_size: u32,
    pub title: bool,
    pub floating: bool,
    pub tiled: bool,
    pub maximized: bool,
    pub client_decorated: bool,
    pub double_click: Option<TitlebarButton>,
    pub middle_click: Option<TitlebarButton>,
    pub right_click: Option<TitlebarButton>,
    pub buttons: Buttons,
    pub apps: HashMap<String, App>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct App {
    pub enabled: Option<bool>,
    pub glass: Option<bool>,
    pub height: Option<u32>,
    pub title: Option<bool>,
    pub icon_size: Option<u32>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Buttons {
    pub order: [TitlebarButton; 3],
    pub size: u32,
    pub spacing: u32,
    pub radius: u32,
    pub hover_ms: u64,
    pub icon_size: u32,
}

impl Default for Buttons {
    fn default() -> Self {
        use TitlebarButton::*;
        Self {
            order: [Minimize, Maximize, Close],
            size: 24,
            spacing: 3,
            radius: 6,
            hover_ms: 120,
            icon_size: 12,
        }
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            enabled: true,
            height: 28,
            glass: false,
            padding: 8,
            icon_size: 16,
            font_size: 13,
            title: true,
            floating: true,
            tiled: false,
            maximized: false,
            client_decorated: false,
            double_click: Some(TitlebarButton::Maximize),
            middle_click: Some(TitlebarButton::Minimize),
            right_click: None,
            buttons: Buttons::default(),
            apps: HashMap::new(),
        }
    }
}

impl Config {
    pub fn validate(&self) -> mlua::Result<()> {
        let b = &self.buttons;
        let [a, c, d] = b.order;
        if a == c || a == d || c == d {
            return Err(mlua::Error::runtime(
                "titlebar button order must contain each action once",
            ));
        }
        if !(20..=64).contains(&self.height)
            || self.padding > 32
            || self.icon_size > 48
            || !(8..=32).contains(&self.font_size)
            || !(16..=60).contains(&b.size)
            || b.spacing > 24
            || b.radius > 30
            || b.hover_ms > 1000
            || !(6..=32).contains(&b.icon_size)
            || self.apps.values().any(|a| {
                a.height.is_some_and(|h| !(20..=64).contains(&h)) || a.icon_size.unwrap_or(0) > 48
            })
        {
            return Err(mlua::Error::runtime(
                "invalid titlebar dimensions (height must be 20..64)",
            ));
        }
        Ok(())
    }

    pub fn height_for(&self, window: &Window, base: u32) -> u32 {
        let visible = match window.mode.presentation {
            Presentation::Fullscreen => false,
            Presentation::Maximized => self.maximized,
            Presentation::Normal if window.mode.placement == Placement::Floating => self.floating,
            Presentation::Normal => self.tiled,
        };
        let app = self.apps.get(&window.app_id);
        let enabled = app
            .and_then(|a| a.enabled)
            .unwrap_or(!window.client_decorated || self.client_decorated);
        if base == 0 || !visible || !enabled {
            return 0;
        }
        app.and_then(|a| a.height).unwrap_or(base)
    }
}

use crate::wm::{Rect, TitlebarButtons};
use pangocairo::{cairo, pango};
use smithay::{
    backend::{allocator::Fourcc, renderer::element::memory::MemoryRenderBuffer},
    utils::Transform,
};

pub struct Layout {
    pub buttons: TitlebarButtons,
    pub icon: Rect,
    pub title: Rect,
    pub glass: bool,
}

impl Config {
    pub fn layout(&self, rect: Rect, h: u32, id: &str) -> Layout {
        let app = self.apps.get(id);
        let glass = app.and_then(|a| a.glass).unwrap_or(self.glass);
        let mut buttons = TitlebarButtons {
            close: Rect::default(),
            maximize: Rect::default(),
            minimize: Rect::default(),
        };
        let top = rect.y - h as i32;
        let mut right = self.padding.min(rect.width / 4);
        let size = self.buttons.size.min(h.saturating_sub(4));
        let gap = self.buttons.spacing;
        // On narrow windows keep Close available longest, without stealing
        // clicks from a neighbouring frame.
        let count = (rect.width.saturating_sub(right * 2) + gap)
            .checked_div(size + gap)
            .unwrap_or(0)
            .min(3);
        let mut slots = count;
        for button in self.buttons.order.into_iter().rev() {
            use TitlebarButton::*;
            if slots == 0 || (count < 3 && button == Minimize) || (count < 2 && button == Maximize)
            {
                continue;
            }
            right += size;
            let r = Rect {
                x: rect.x + (rect.width - right) as i32,
                y: top + ((h - size) / 2) as i32,
                width: size,
                height: size,
            };
            match button {
                Close => buttons.close = r,
                Maximize => buttons.maximize = r,
                Minimize => buttons.minimize = r,
            }
            right += gap;
            slots -= 1;
        }
        let mut icon_size = app
            .and_then(|a| a.icon_size)
            .unwrap_or(self.icon_size)
            .min(h.saturating_sub(6));
        if self.padding + icon_size + right > rect.width {
            icon_size = 0;
        }
        let icon = Rect {
            x: rect.x + self.padding as i32,
            y: top + ((h - icon_size) / 2) as i32,
            width: icon_size,
            height: icon_size,
        };
        let inset = right.max(self.padding + icon_size) + 4;
        let width = rect.width.saturating_sub(2 * inset);
        let title =
            if app.and_then(|a| a.title).unwrap_or(self.title) && width >= self.font_size * 3 {
                Rect {
                    x: rect.x + inset as i32,
                    y: top,
                    width,
                    height: h,
                }
            } else {
                Rect::default()
            };
        Layout {
            buttons,
            icon,
            title,
            glass,
        }
    }
}

fn label_pixels(text: &str, w: i32, h: i32, font: i32, ink: [u8; 4]) -> Option<Vec<u8>> {
    let mut surface = cairo::ImageSurface::create(cairo::Format::ARgb32, w, h).ok()?;
    {
        let cr = cairo::Context::new(&surface).ok()?;
        let layout = pangocairo::functions::create_layout(&cr);
        let mut desc = pango::FontDescription::from_string("Sans Medium");
        desc.set_absolute_size(font as f64 * pango::SCALE as f64);
        layout.set_font_description(Some(&desc));
        layout.set_single_paragraph_mode(true);
        layout.set_width(w * pango::SCALE);
        layout.set_alignment(pango::Alignment::Center);
        layout.set_ellipsize(pango::EllipsizeMode::Middle);
        layout.set_text(text);
        let (_, height) = layout.pixel_size();
        cr.move_to(0., ((h - height) / 2) as f64);
        cr.set_source_rgb(
            ink[0] as f64 / 255.,
            ink[1] as f64 / 255.,
            ink[2] as f64 / 255.,
        );
        pangocairo::functions::show_layout(&cr, &layout);
    }
    Some(surface.data().ok()?.to_vec())
}

fn icon_pixels(id: &str, size: i32) -> Vec<u8> {
    // App ids come from clients. Only allow icon names, never paths.
    let mut pixels = vec![0; (size * size * 4) as usize];
    if !id.is_empty()
        && id.len() <= 255
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    {
        let lower = id.to_lowercase();
        for name in [id, &lower, lower.rsplit('.').next().unwrap_or(id)] {
            let Some(path) = freedesktop_icons::lookup(name)
                .with_size(size as u16)
                .find()
            else {
                continue;
            };
            let Ok(img) = gdk_pixbuf::Pixbuf::from_file_at_scale(path, size, size, true) else {
                continue;
            };
            let bytes = img.read_pixel_bytes();
            let channels = img.n_channels() as usize;
            for y in 0..img.height() {
                for x in 0..img.width() {
                    let i = (y * img.rowstride()) as usize + x as usize * channels;
                    let j =
                        (((y + (size - img.height()) / 2) * size + x + (size - img.width()) / 2)
                            * 4) as usize;
                    let a = if channels == 4 { bytes[i + 3] } else { 255 };
                    for c in 0..3 {
                        pixels[j + c] = (bytes[i + 2 - c] as u16 * a as u16 / 255) as u8;
                    }
                    pixels[j + 3] = a;
                }
            }
            return pixels;
        }
    }
    // A compact window mark for apps with no installed icon.
    for y in size / 5..size - size / 5 {
        for x in 1..size - 1 {
            if x == 1
                || x == size - 2
                || y == size / 5
                || y == size / 5 + 2
                || y == size - size / 5 - 1
            {
                let i = ((y * size + x) * 4) as usize;
                pixels[i..i + 4].copy_from_slice(&[195, 195, 195, 220]);
            }
        }
    }
    pixels
}

#[derive(Default)]
pub struct Caption {
    icon: Option<(String, i32, MemoryRenderBuffer)>,
    label: Option<(String, i32, i32, i32, [u8; 4], MemoryRenderBuffer)>,
}

fn buffer(data: &[u8], w: i32, h: i32) -> MemoryRenderBuffer {
    MemoryRenderBuffer::from_slice(data, Fourcc::Argb8888, (w, h), 1, Transform::Normal, None)
}

impl Caption {
    pub fn buffers(
        &mut self,
        window: &Window,
        layout: &Layout,
        font: u32,
        ink: [u8; 4],
        scale: f64,
    ) -> [Option<(Rect, MemoryRenderBuffer)>; 2] {
        let px = |v: u32| ((v as f64 * scale).round() as i32).max(1);
        let icon = (layout.icon.width > 0).then(|| {
            let size = px(layout.icon.width).min(256);
            if self
                .icon
                .as_ref()
                .is_none_or(|(id, n, _)| id != &window.app_id || *n != size)
            {
                self.icon = Some((
                    window.app_id.clone(),
                    size,
                    buffer(&icon_pixels(&window.app_id, size), size, size),
                ));
            }
            (layout.icon, self.icon.as_ref().unwrap().2.clone())
        });
        let mut rect = layout.title;
        let title = if window.title.is_empty() {
            &window.app_id
        } else {
            &window.title
        };
        let label = if rect.width > 0 && !title.is_empty() {
            // Cap long captions; wide windows can resize without rasterizing on each frame.
            if rect.width > 600 {
                rect.x += ((rect.width - 600) / 2) as i32;
                rect.width = 600;
            }
            let (w, h, f) = (px(rect.width).min(4096), px(rect.height).min(384), px(font));
            if self.label.as_ref().is_none_or(|(text, a, b, c, color, _)| {
                text != title || (*a, *b, *c, *color) != (w, h, f, ink)
            }) {
                self.label =
                    label_pixels(&title.chars().take(1024).collect::<String>(), w, h, f, ink)
                        .map(|data| (title.clone(), w, h, f, ink, buffer(&data, w, h)));
            }
            self.label.as_ref().map(|cached| (rect, cached.5.clone()))
        } else {
            None
        };
        [icon, label]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wm::{ClientMode, Rect, WindowManager};

    #[test]
    fn minimal_titlebar_tracks_mode_and_reserves_only_visible_space() {
        let mut wm = WindowManager::new();
        let output = wm.add_output(
            "test",
            Rect {
                x: 0,
                y: 0,
                width: 800,
                height: 600,
            },
        );
        let id = wm.add_window(output, "kitty", "Terminal").unwrap();
        wm.set_mode(id, ClientMode::tiled());
        wm.titlebar = Some(Config::default());
        wm.set_titlebar_height(28);
        wm.arrange_output(output);
        let full = wm.window(id).unwrap().target_rect;
        wm.titlebar.as_mut().unwrap().tiled = true;
        wm.set_titlebar_height(28); // Lua reload applies the height and marks the output dirty.
        wm.arrange_output(output);
        let w = wm.window(id).unwrap();
        assert_eq!(w.target_rect.y, full.y + 28);
        assert_eq!(w.target_rect.height, full.height - 28);
        wm.toggle_maximized(id);
        assert_eq!(wm.titlebar_height_for(wm.window(id).unwrap()), 0);
    }

    #[test]
    fn minimal_titlebar_keeps_controls_in_bounds_and_title_centered() {
        let cfg = Config::default();
        for width in 1..600 {
            let rect = Rect {
                x: 10,
                y: 60,
                width,
                height: 90,
            };
            let layout = cfg.layout(rect, 28, "kitty");
            for (_, r) in layout.buttons.iter() {
                if r.width == 0 {
                    continue;
                }
                assert!(r.x >= rect.x && r.x + r.width as i32 <= rect.x + width as i32);
                assert!(
                    r.x >= layout.title.x + layout.title.width as i32 || layout.title.width == 0
                );
            }
            if layout.title.width > 0 {
                assert_eq!(
                    2 * (layout.title.x - rect.x) + layout.title.width as i32,
                    width as i32
                );
                assert_eq!(layout.icon.x, rect.x + 8);
            }
        }
    }

    #[test]
    fn minimal_titlebar_rasterizes_unicode_and_icon_fallback() {
        let label = label_pixels("Terminal — Ελληνικά", 180, 28, 13, [240; 4]).unwrap();
        assert!(label.iter().any(|v| *v > 0));
        assert_eq!(icon_pixels("invalid/app", 16).len(), 16 * 16 * 4);
    }
}
