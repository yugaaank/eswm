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
        if base == 0 || !visible || app.and_then(|a| a.enabled) == Some(false) {
            return 0;
        }
        app.and_then(|a| a.height).unwrap_or(base)
    }
}
