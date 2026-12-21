//! Touchpad gesture binding and sequence handling.
use crate::lua_state::{GestureBind, GestureBinds};
use crate::udev::GestureKind as Kind;
use mlua::{Error, Lua, Table, Value};
use std::sync::Arc;

#[derive(Clone, Debug)]
pub struct Options {
    pub mods: Option<u8>,
    pub scale: f64,
    pub disable_inhibit: bool,
    pub mode: String,
    pub zoom: f64,
    pub workspace: String,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            mods: None,
            scale: 1.,
            disable_inhibit: false,
            mode: String::new(),
            zoom: 2.,
            workspace: "special".into(),
        }
    }
}

fn mods(s: &str) -> mlua::Result<u8> {
    let mut mask = 0;
    for word in s.split(['+', ' ', ',']).filter(|w| !w.is_empty()) {
        mask |= match word.to_lowercase().as_str() {
            "super" | "logo" | "mod4" => 1,
            "ctrl" | "control" => 2,
            "alt" | "mod1" => 4,
            "shift" => 8,
            _ => return Err(Error::runtime(format!("unknown gesture modifier {word}"))),
        };
    }
    Ok(mask)
}

pub fn register(lua: &Lua, binds: &GestureBinds, t: Table) -> mlua::Result<()> {
    crate::lua_state::check_config_keys(
        &t,
        &[
            "fingers",
            "direction",
            "action",
            "mode",
            "scale",
            "mods",
            "disable_inhibit",
            "zoom_level",
            "workspace_name",
            "arg",
        ],
        "gesture.",
    )?;
    let fingers = t.get::<u32>("fingers")?;
    let direction = t.get::<String>("direction")?;
    if !(2..=9).contains(&fingers) {
        return Err(Error::runtime(
            "gesture finger count must be between 2 and 9",
        ));
    }
    let kind = crate::lua_state::gesture_direction(&direction).map_err(Error::runtime)?;
    register_binding(lua, binds, t, fingers, kind)
        .map_err(|e| Error::runtime(format!("gesture {fingers}-finger {direction}: {e}")))
}

fn register_binding(
    lua: &Lua,
    binds: &GestureBinds,
    t: Table,
    fingers: u32,
    kind: Kind,
) -> mlua::Result<()> {
    let options = Options {
        mods: Some(mods(&t.get::<Option<String>>("mods")?.unwrap_or_default())?),
        scale: t.get::<Option<f64>>("scale")?.unwrap_or(1.),
        disable_inhibit: t.get::<Option<bool>>("disable_inhibit")?.unwrap_or(false),
        mode: t.get::<Option<String>>("mode")?.unwrap_or_default(),
        zoom: t.get::<Option<f64>>("zoom_level")?.unwrap_or(2.),
        workspace: t
            .get::<Option<String>>("workspace_name")?
            .unwrap_or_else(|| "special".into()),
    };
    if !(0.1..=10.).contains(&options.scale.abs()) || !(0.01..=100.).contains(&options.zoom) {
        return Err(Error::runtime("invalid gesture scale or zoom_level"));
    }
    let value = t.get::<Value>("action")?;
    let (action, callback) = match value {
        Value::String(s) => (s.to_str()?.to_string(), None),
        Value::Table(ref phases) => {
            crate::lua_state::check_config_keys(
                phases,
                &["start", "update", "end", "finish"],
                "gesture.action.",
            )?;
            let mut any = false;
            for key in ["start", "update", "end", "finish"] {
                any |= phases.get::<Option<mlua::Function>>(key)?.is_some();
            }
            if !any {
                return Err(Error::runtime("missing gesture callback"));
            }
            (
                "phases".into(),
                Some(Arc::new(lua.create_registry_value(value)?)),
            )
        }
        Value::Function(_) => (
            "lua_function".into(),
            Some(Arc::new(lua.create_registry_value(value)?)),
        ),
        _ => return Err(Error::runtime("invalid gesture action")),
    };
    if callback.is_none()
        && !matches!(
            action.as_str(),
            "workspace"
                | "move"
                | "resize"
                | "special"
                | "close"
                | "float"
                | "fullscreen"
                | "cursor_zoom"
                | "cursorZoom"
                | "scroll_move"
                | "unset"
                | "spawn_terminal"
                | "spawn_fuzzel"
                | "close_window"
                | "switch_workspace"
                | "move_window_to_workspace"
                | "cycle_focus_prev"
                | "cycle_focus_next"
                | "alt_tab_next"
                | "alt_tab_prev"
                | "swap_focused_prev"
                | "swap_focused_next"
                | "focus_workspace_prev"
                | "focus_workspace_next"
                | "toggle_fullscreen"
                | "toggle_maximized"
                | "toggle_minimize"
                | "toggle_window_mode"
                | "reset_tiling_splits"
                | "quit"
                | "change_vt"
        )
    {
        return Err(Error::runtime(format!("unknown gesture action '{action}'")));
    }
    if matches!(action.as_str(), "cursor_zoom" | "cursorZoom")
        && options.mode == "live"
        && !kind.pinch()
    {
        return Err(Error::runtime("live zoom requires a pinch"));
    }
    let arg = t.get("arg")?;
    let mut list = binds.lock().unwrap();
    if action == "unset" {
        list.retain(|b| {
            !(b.fingers == fingers
                && b.kind == kind
                && b.options.mods.unwrap_or(0) == options.mods.unwrap_or(0)
                && b.options.scale == options.scale
                && b.options.disable_inhibit == options.disable_inhibit)
        });
    } else {
        list.push(GestureBind {
            fingers,
            kind,
            action,
            arg,
            cmd: None,
            callback,
            options,
        });
    }
    Ok(())
}

use crate::{
    State,
    udev::{self, GestureTracker},
    wm,
};

impl Kind {
    fn pinch(self) -> bool {
        matches!(self, Self::Pinch | Self::PinchIn | Self::PinchOut)
    }
    fn accepts(self, dir: Self) -> bool {
        self == dir
            || match self {
                Self::Swipe => !dir.pinch(),
                Self::Pinch => dir.pinch(),
                Self::Horizontal => matches!(dir, Self::SwipeLeft | Self::SwipeRight),
                Self::Vertical => matches!(dir, Self::SwipeUp | Self::SwipeDown),
                _ => false,
            }
    }
    fn name(self) -> &'static str {
        match self {
            Self::SwipeUp => "UP",
            Self::SwipeDown => "DOWN",
            Self::SwipeLeft => "LEFT",
            Self::SwipeRight => "RIGHT",
            Self::Horizontal => "HORIZONTAL",
            Self::Vertical => "VERTICAL",
            Self::Swipe => "SWIPE",
            Self::Pinch => "PINCH",
            Self::PinchIn => "PINCH_IN",
            Self::PinchOut => "PINCH_OUT",
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Settings {
    pub distance: f64,
    pub ratio: f64,
    pub speed: f64,
    pub invert: bool,
    pub lock: bool,
    pub lock_threshold: f64,
    pub create: bool,
    pub forever: bool,
    pub numeric: bool,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            distance: 300.,
            ratio: 0.5,
            speed: 30.,
            invert: true,
            lock: true,
            lock_threshold: 10.,
            create: true,
            forever: false,
            numeric: false,
        }
    }
}

#[derive(Default, Clone, Copy, Debug)]
pub struct Sample {
    pub dx: f64,
    pub dy: f64,
    pub scale: f64,
    pub rotation: f64,
    pub time: u32,
}

#[derive(Default)]
pub struct Touchpad {
    pub preview: Option<Preview>,
    pub window: Option<WindowPreview>,
    pub strip: Option<Strip>,
    pub zoom: Option<f64>,
    returns: std::collections::HashMap<(wm::OutputId, wm::WorkspaceId), wm::WorkspaceId>,
}

impl Touchpad {
    pub fn backdrop(&self, output: &wm::Output, workspace: wm::WorkspaceId) -> bool {
        self.returns.get(&(output.id, output.active_workspace)) == Some(&workspace)
    }
}

// eswm keeps ordinary windows tiled. Build a temporary scrolling strip
// without changing the client's size or sending intermediate focus events.
pub struct Strip {
    ids: Vec<wm::WindowId>,
    position: f64,
}
impl Strip {
    fn target(&self) -> wm::WindowId {
        self.ids[self.position.round() as usize]
    }
    pub fn preview(
        &self,
        id: wm::WindowId,
        area: wm::Rect,
        mut rect: wm::Rect,
    ) -> Option<WindowPreview> {
        let i = self.ids.iter().position(|v| *v == id)?;
        let offset = i as f64 - self.position;
        let size = (area.width as f64 / rect.width.max(1) as f64)
            .min(area.height as f64 / rect.height.max(1) as f64)
            .min(1.)
            * 0.78;
        rect.width = (rect.width as f64 * size).round().max(1.) as u32;
        rect.height = (rect.height as f64 * size).round().max(1.) as u32;
        rect.x = area.x
            + ((area.width as f64 - rect.width as f64) * 0.5 + offset * area.width as f64 * 0.83)
                .round() as i32;
        rect.y = area.y + (area.height.saturating_sub(rect.height) / 2) as i32;
        Some(WindowPreview {
            id,
            rect,
            alpha: 1. - 0.45 * offset.abs().min(1.) as f32,
        })
    }
}

#[derive(Clone, Copy, Debug)]
pub struct WindowPreview {
    pub id: wm::WindowId,
    pub rect: wm::Rect,
    pub alpha: f32,
}

#[derive(Clone, Copy, Debug)]
pub struct Preview {
    pub output: wm::OutputId,
    pub from: wm::WorkspaceId,
    pub to: wm::WorkspaceId,
    pub fraction: f64,
}
impl Preview {
    pub fn offset(self, ws: wm::WorkspaceId, width: u32) -> Option<i32> {
        let outgoing = -(self.fraction * width as f64).round() as i32;
        if ws == self.from {
            Some(outgoing)
        } else if ws == self.to {
            Some(outgoing + self.fraction.signum() as i32 * width as i32)
        } else {
            None
        }
    }
}

#[derive(Debug)]
pub struct Run {
    tracker: GestureTracker,
    choices: Vec<GestureBind>,
    selected: Option<GestureBind>,
    pub start: u32,
    latest: Sample,
    pub pending: Sample,
    count: u32,
    axis: Option<Kind>,
    direction: f64,
    settings: Settings,
    origin: Option<(wm::OutputId, wm::WorkspaceId)>,
    window: Option<(wm::WindowId, wm::Rect, wm::ClientMode)>,
    zoom: f64,
}

impl Run {
    pub fn begin(state: &State, fingers: u32, pinch: bool, start: u32) -> Self {
        let modifiers = state
            .seat
            .get_keyboard()
            .map(|k| k.modifier_state())
            .unwrap_or_default();
        let mask = modifiers.logo as u8
            | (modifiers.ctrl as u8) << 1
            | (modifiers.alt as u8) << 2
            | (modifiers.shift as u8) << 3;
        let inhibited = udev::shortcuts_inhibited_for_focused_surface(state);
        let choices = state
            .lua_gestures
            .lock()
            .unwrap()
            .iter()
            .filter(|b| {
                !state.session_locked
                    && b.fingers == fingers
                    && b.kind.pinch() == pinch
                    && b.options.mods.is_none_or(|m| m == mask)
                    && (!inhibited || b.options.disable_inhibit)
            })
            .cloned()
            .collect::<Vec<_>>();
        let mut tracker = if pinch {
            GestureTracker::pinch(fingers)
        } else {
            GestureTracker::swipe(fingers)
        };
        tracker.consumed = !choices.is_empty();
        Self {
            tracker,
            choices,
            selected: None,
            start,
            latest: Sample::default(),
            pending: Sample::default(),
            count: 0,
            axis: None,
            direction: 0.,
            settings: state.input_config.lock().unwrap().workspace_swipe,
            origin: state
                .wm
                .focused_output_id()
                .and_then(|id| state.wm.output(id))
                .map(|o| (o.id, o.active_workspace)),
            window: state
                .wm
                .focused_id()
                .and_then(|id| state.wm.window(id))
                .map(|w| (w.id, w.target_rect, w.mode)),
            zoom: state.touchpad.zoom.unwrap_or(1.),
        }
    }
    pub fn consumed(&self) -> bool {
        self.tracker.consumed
    }
    pub fn fingers(&self) -> u32 {
        self.tracker.fingers
    }
    fn distance(&self) -> f64 {
        let raw = match self.axis {
            Some(Kind::SwipeUp | Kind::SwipeDown) => self.tracker.dy,
            Some(Kind::PinchIn | Kind::PinchOut) => {
                (self.tracker.scale - 1.) * self.settings.distance
            }
            _ => self.tracker.dx,
        };
        raw * self.selected.as_ref().map_or(1., |b| b.options.scale)
    }
    pub fn update(&mut self, state: &mut State, sample: Sample) {
        if !self.consumed()
            || state.session_locked
            || self.window.map(|w| w.0) != state.wm.focused_id()
        {
            return;
        }
        if ![sample.dx, sample.dy, sample.scale, sample.rotation]
            .iter()
            .all(|v| v.is_finite())
        {
            return;
        }
        self.latest = sample;
        self.count += 1;
        let pinch = self.tracker.kind == udev::GestureSeqKind::Pinch;
        if pinch {
            self.tracker.set_pinch_scale(sample.scale)
        } else {
            self.tracker.add_swipe(sample.dx, sample.dy)
        }
        if self.selected.is_none() {
            self.pending.dx += sample.dx;
            self.pending.dy += sample.dy;
            self.pending.rotation += sample.rotation;
            self.pending.scale = sample.scale;
            self.pending.time = sample.time;
            // Ignore trackpad settling noise before choosing a workspace or
            // other gesture. macOS keeps the desktop under the fingers until
            // the movement is intentional, rather than switching on a tiny
            // diagonal twitch.
            let workspace_gesture = self.choices.iter().any(|b| b.action == "workspace");
            if workspace_gesture
                && self.pending.dx.hypot(self.pending.dy) < self.settings.lock_threshold
            {
                return;
            }
            let dir = if pinch {
                if (sample.scale - 1.).abs() < 0.03 {
                    return;
                }
                if sample.scale > 1. {
                    Kind::PinchOut
                } else {
                    Kind::PinchIn
                }
            } else {
                let threshold = if workspace_gesture {
                    udev::resolved_swipe_threshold(state)
                } else {
                    5.
                };
                let Some(k) =
                    udev::resolve_swipe_kind(self.tracker.dx, self.tracker.dy, false, threshold)
                else {
                    return;
                };
                k
            };
            self.axis = Some(dir);
            let Some(b) = self.choices.iter().find(|b| b.kind.accepts(dir)).cloned() else {
                // A left swipe must not eat a browser's right swipe for breakfast.
                self.tracker.consumed = false;
                return;
            };
            self.latest = self.pending;
            self.selected = Some(b);
            self.notify(state, "start", false);
        }
        let b = self.selected.as_ref().unwrap();
        let delta = self.distance();
        if self.direction == 0. && self.settings.lock && delta.abs() >= self.settings.lock_threshold
        {
            self.direction = delta.signum()
        }
        match b.action.as_str() {
            "workspace" => {
                // Keep the neighboring workspace under the fingers. On
                // release, resume the same motion from this exact fraction
                // so settling never snaps back before the animation finishes.
                state.touchpad.preview = self.preview(state);
                state.redraw_needed = true;
            }
            "cursor_zoom" | "cursorZoom" if b.options.mode == "live" && pinch => {
                state.touchpad.zoom =
                    Some((self.zoom * sample.scale.powf(b.options.scale)).clamp(1., 100.));
                state.redraw_needed = true;
            }
            "move" | "resize" => self.geometry(state, b, false),
            "scroll_move" => {
                if let Some((_, workspace)) = self.origin
                    && let Some(ws) = state.wm.workspace(workspace)
                    && let Some((id, _, _)) = self.window
                {
                    let ids: Vec<_> = ws
                        .windows
                        .iter()
                        .copied()
                        .filter(|id| {
                            state
                                .wm
                                .window(*id)
                                .is_some_and(|w| w.mapped && !w.minimized)
                        })
                        .collect();
                    if let Some(index) = ids.iter().position(|v| *v == id) {
                        let position = (index as f64
                            - delta / udev::resolved_swipe_threshold(state).max(1.))
                        .clamp(0., (ids.len() - 1) as f64);
                        state.touchpad.strip = Some(Strip { ids, position });
                        state.redraw_needed = true;
                    }
                }
            }
            "close" | "float" | "fullscreen" => {
                state.touchpad.window = self.window_preview(state, b);
                state.redraw_needed = true;
            }
            _ => {}
        }
        self.notify(state, "update", false);
    }
    fn preview(&self, state: &State) -> Option<Preview> {
        let (output, from) = self.origin?;
        if state.wm.output(output)?.active_workspace != from {
            return None;
        }
        let mut d = self.distance();
        if d == 0. || (self.direction != 0. && d.signum() != self.direction) {
            return None;
        }
        if self.settings.invert {
            d = -d
        }
        let step = d.signum() as i32;
        let mut ids: Vec<_> = state
            .wm
            .workspaces()
            .filter(|w| w.output == output && w.id > 0)
            .map(|w| w.id)
            .collect();
        ids.sort_unstable();
        let index = ids.iter().position(|id| *id == from)?;
        // Show the two neighbours under the fingers, keeping real focus
        // on the starting workspace until the whole sequence commits.
        let limit = if self.settings.forever { ids.len() } else { 1 };
        let travel = (d.abs() / self.settings.distance).min(limit as f64);
        let mut current = from;
        let mut preview = None;
        for n in 0..travel.ceil() as i32 {
            let target = index as i32 + step * (n + 1);
            let next = if self.settings.numeric {
                current.checked_add(step).filter(|v| *v > 0)
            } else if target == ids.len() as i32 && self.settings.create {
                state.wm.workspaces().map(|w| w.id).max()?.checked_add(1)
            } else {
                ids.get(target as usize).copied()
            };
            let Some(to) = next else { break };
            let existing = state.wm.workspace(to);
            if existing.map_or(!self.settings.create, |w| w.output != output) {
                break;
            }
            preview = Some(Preview {
                output,
                from: current,
                to,
                fraction: (travel - n as f64).min(1.) * step as f64,
            });
            if existing.is_none() {
                break;
            }
            current = to;
        }
        preview
    }
    fn window_preview(&self, state: &State, b: &GestureBind) -> Option<WindowPreview> {
        let (id, rect, mode) = self.window?;
        let (output, _) = self.origin?;
        let threshold = if b.kind.pinch() {
            self.settings.distance
                * if self.tracker.scale < 1. {
                    1. - udev::PINCH_IN_SCALE_MAX
                } else {
                    udev::PINCH_OUT_SCALE_MIN - 1.
                }
        } else {
            udev::resolved_swipe_threshold(state)
        };
        let progress = (self.distance().abs() / threshold.max(1.)).min(1.) as f32;
        let area = state.wm.work_area_for_output(output);
        let full = state.wm.output(output)?.geometry;
        let (target, alpha) = match b.action.as_str() {
            "close" => (
                crate::anim::animated_transform(rect, 1., 0.75).visual_rect,
                1. - progress * 0.85,
            ),
            "fullscreen" if mode.presentation == wm::Presentation::Normal => (
                if b.options.mode.starts_with("maximize") {
                    area
                } else {
                    full
                },
                1.,
            ),
            "float" if mode.placement == wm::Placement::Floating => (area, 1.),
            _ => (
                crate::anim::animated_transform(rect, 1., 0.82).visual_rect,
                1.,
            ),
        };
        Some(WindowPreview {
            id,
            rect: crate::anim::lerp_rect(rect, target, progress),
            alpha,
        })
    }
    fn notify(&self, state: &State, phase: &str, cancelled: bool) {
        let Some(b) = &self.selected else { return };
        if b.action != "phases" || state.session_locked {
            return;
        }
        let (Some(lua), Some(key)) = (&state.lua, &b.callback) else {
            return;
        };
        let result = (|| -> mlua::Result<()> {
            let callback = match lua.registry_value::<Value>(key)? {
                Value::Table(t) => t
                    .get::<Option<mlua::Function>>(phase)?
                    .or(if phase == "end" {
                        t.get("finish")?
                    } else {
                        None
                    }),
                _ => None,
            };
            if let Some(f) = callback {
                let e = lua.create_table()?;
                e.set("phase", phase)?;
                e.set("direction", self.axis.unwrap_or(b.kind).name())?;
                e.set("type", if b.kind.pinch() { "pinch" } else { "swipe" })?;
                e.set("fingers", b.fingers)?;
                e.set(
                    "time_ms",
                    if phase == "start" {
                        self.start
                    } else {
                        self.latest.time
                    },
                )?;
                e.set("cancelled", cancelled)?;
                e.set("scale", self.tracker.scale)?;
                e.set("rotation", self.latest.rotation)?;
                e.set("delta_scale", b.options.scale)?;
                let delta = lua.create_table()?;
                delta.set("x", self.latest.dx * b.options.scale)?;
                delta.set("y", self.latest.dy * b.options.scale)?;
                e.set("delta", delta)?;
                f.call::<()>(e)?;
            }
            Ok(())
        })();
        if let Err(err) = result {
            tracing::warn!("gesture callback failed: {err}")
        }
    }
    fn geometry(&self, state: &mut State, b: &GestureBind, cancel: bool) {
        let Some((id, rect, mode)) = self.window else {
            return;
        };
        if mode != wm::ClientMode::floating() || state.wm.window(id).is_none_or(|w| w.mode != mode)
        {
            return;
        }
        let (dx, dy) = if b.kind.pinch() {
            let factor = (self.tracker.scale - 1.) * b.options.scale;
            (rect.width as f64 * factor, rect.height as f64 * factor)
        } else {
            (
                self.tracker.dx * b.options.scale,
                self.tracker.dy * b.options.scale,
            )
        };
        let mut next = rect;
        if !cancel {
            if b.action == "resize" {
                let dec = state.decoration.borrow();
                next = wm::resize_rect(
                    rect,
                    wm::ResizeEdge::SouthEast,
                    dx,
                    dy,
                    (dec.min_window_width.max(1), dec.min_window_height.max(1)),
                    (16384, 16384),
                );
            } else {
                next.x = rect.x.saturating_add(dx.round() as i32);
                next.y = rect.y.saturating_add(dy.round() as i32);
            }
        }
        state.wm.set_window_rect(id, next);
        crate::apply_layout(state);
        state.redraw_needed = true;
    }
    fn special(&self, state: &mut State, name: &str) {
        let Some((output, from)) = self.origin else {
            return;
        };
        let key = format!("special:{name}");
        let found = state
            .wm
            .workspaces()
            .find(|w| w.name == key && w.output == output)
            .map(|w| w.id);
        let id = found.unwrap_or_else(|| {
            state
                .wm
                .workspaces()
                .map(|w| w.id)
                .min()
                .unwrap_or(0)
                .min(0)
                .saturating_sub(1)
        });
        if found.is_none() && !state.wm.add_workspace(output, id, key) {
            return;
        }
        let target = if id == from {
            let Some(prev) = state.touchpad.returns.get(&(output, id)) else {
                return;
            };
            *prev
        } else {
            state.touchpad.returns.insert((output, id), from);
            id
        };
        state.wm.focus_workspace(output, target);
        crate::apply_layout(state);
        state.redraw_needed = true;
    }
    pub fn finish(mut self, state: &mut State, cancelled: bool, time: u32) {
        let Some(b) = &self.selected else { return };
        self.latest.time = time;
        let strip = state.touchpad.strip.take();
        if state.touchpad.window.take().is_some() || strip.is_some() {
            state.redraw_needed = true;
        }
        let changed = self.window.map(|w| w.0) != state.wm.focused_id()
            || self.origin.is_some_and(|(output, ws)| {
                state.wm.focused_output_id() != Some(output)
                    || state
                        .wm
                        .output(output)
                        .is_none_or(|o| o.active_workspace != ws)
            });
        let cancelled = cancelled
            || state.session_locked
            || changed
            || (!b.options.disable_inhibit && udev::shortcuts_inhibited_for_focused_surface(state));
        self.notify(state, "end", cancelled);
        let d = self.distance();
        if b.action == "workspace" {
            let preview = state.touchpad.preview.take();
            state.redraw_needed = true;
            let fast = self.settings.speed > 0.
                && d.abs() / self.count.max(1) as f64 >= self.settings.speed;
            if !changed && let Some(p) = preview {
                let commit = !cancelled && (fast || p.fraction.abs() >= self.settings.ratio);
                let target = if cancelled {
                    self.origin.unwrap().1
                } else if commit {
                    p.to
                } else {
                    p.from
                };
                if state.wm.ensure_workspace(p.output, target) {
                    if state
                        .wm
                        .output(p.output)
                        .is_some_and(|o| o.active_workspace != target)
                    {
                        state.wm.focus_workspace(p.output, target);
                        crate::apply_layout(state);
                    }
                    state
                        .wm
                        .resume_swipe(p.output, p.from, p.to, p.fraction, commit);
                }
            }
            return;
        }
        if matches!(b.action.as_str(), "cursor_zoom" | "cursorZoom") && b.options.mode == "live" {
            if cancelled {
                state.touchpad.zoom = Some(self.zoom);
                state.redraw_needed = true
            }
            return;
        }
        if matches!(b.action.as_str(), "move" | "resize")
            && self
                .window
                .is_some_and(|w| w.2 == wm::ClientMode::floating())
        {
            if cancelled {
                self.geometry(state, b, true)
            }
            return;
        }
        if cancelled || b.action == "phases" {
            return;
        }
        let threshold = udev::resolved_swipe_threshold(state);
        let mut scaled = self.tracker.clone();
        scaled.dx *= b.options.scale.abs();
        scaled.dy *= b.options.scale.abs();
        scaled.scale = 1. + (scaled.scale - 1.) * b.options.scale.abs();
        let Some((_, dir)) = scaled.finish(false, threshold) else {
            return;
        };
        if !b.kind.accepts(dir) {
            return;
        }
        let action = match b.action.as_str() {
            "special" => return self.special(state, &b.options.workspace),
            "cursorZoom" | "cursor_zoom" => {
                let zoom = match b.options.mode.as_str() {
                    "mult" => self.zoom * b.options.zoom,
                    _ if self.zoom > 1. => 1.,
                    _ => b.options.zoom,
                };
                state.touchpad.zoom = Some(zoom.clamp(1., 100.));
                state.redraw_needed = true;
                return;
            }
            "move" if d < 0. => "swap_focused_prev",
            "move" => "swap_focused_next",
            "resize" => {
                if let Some((id, _, mode)) = self.window
                    && mode == wm::ClientMode::tiled()
                    && let Some((output, _)) = self.origin
                {
                    let rects = state.wm.tiled_split_rects(output);
                    let axis = if matches!(dir, Kind::SwipeUp | Kind::SwipeDown) {
                        wm::SplitAxis::Horizontal
                    } else {
                        wm::SplitAxis::Vertical
                    };
                    if let Some((_, r)) = rects.iter().find(|(i, _)| *i == id) {
                        for (x, y) in [(1., 0.5), (0., 0.5), (0.5, 1.), (0.5, 0.)] {
                            let point = (
                                r.x as f64 + x * r.width as f64,
                                r.y as f64 + y * r.height as f64,
                            );
                            if let Some(edge) = wm::tiling_split_edge_at(&rects, point, 32.)
                                && edge.axis == axis
                                && (edge.first == id || edge.second == id)
                                && state.wm.adjust_split(output, edge, d)
                            {
                                crate::apply_layout(state);
                                state.redraw_needed = true;
                                break;
                            }
                        }
                    }
                }
                return;
            }
            "scroll_move" => {
                if let Some(strip) = strip
                    && state.wm.focus_window(strip.target())
                {
                    crate::apply_layout(state);
                    state.redraw_needed = true;
                }
                return;
            }
            "close" => "close_window",
            "float" => {
                if let Some((_, _, mode)) = self.window
                    && matches!(
                        (b.options.mode.as_str(), mode.placement),
                        ("float" | "floating", wm::Placement::Floating)
                            | ("tile" | "tiled", wm::Placement::Tiled)
                    )
                {
                    return;
                }
                "toggle_window_mode"
            }
            "fullscreen" if matches!(b.options.mode.as_str(), "maximize" | "maximized") => {
                "toggle_maximized"
            }
            "fullscreen" => "toggle_fullscreen",
            action => action,
        };
        let _ = udev::execute_action(state, action, b.arg, &b.cmd, &b.callback);
    }
}
#[cfg(test)]
mod tests {
    #[test]
    fn gesture_scroll_previews_then_focuses() {
        let (_d, mut s) = fixture("scroll_move", Kind::Horizontal);
        let output = s.wm.focused_output_id().unwrap();
        let a = s.wm.add_window(output, "a", "a").unwrap();
        let b = s.wm.add_window(output, "b", "b").unwrap();
        for id in [a, b] {
            s.wm.set_window_mapped(id, true);
        }
        s.wm.focus_window(a);
        let mut run = Run::begin(&s, 3, false, 1);
        run.update(
            &mut s,
            Sample {
                dx: -130.,
                ..Default::default()
            },
        );
        assert_eq!(s.wm.focused_id(), Some(a));
        assert_eq!(s.touchpad.strip.as_ref().unwrap().target(), b);
        run.finish(&mut s, false, 3);
        assert_eq!(s.wm.focused_id(), Some(b));
        assert!(s.touchpad.strip.is_none());
    }
    use super::*;
    #[test]
    fn gesture_table_function_fires_once_on_completion() {
        let (_display, mut state) = fixture("unused", Kind::Swipe);
        state.lua_gestures.lock().unwrap().clear();
        let lua = Lua::new();
        let spec=lua.load(r#"calls=0; return {fingers=6,direction="swipe",action=function() calls=calls+1 end}"#).eval().unwrap();
        register(&lua, &state.lua_gestures, spec).unwrap();
        state.lua = Some(lua);
        for cancelled in [true, false] {
            let mut run = Run::begin(&state, 6, false, 1);
            run.update(
                &mut state,
                Sample {
                    dx: 110.,
                    ..Default::default()
                },
            );
            run.update(
                &mut state,
                Sample {
                    dx: 2.,
                    ..Default::default()
                },
            );
            run.finish(&mut state, cancelled, 3);
        }
        assert_eq!(
            state
                .lua
                .as_ref()
                .unwrap()
                .globals()
                .get::<i32>("calls")
                .unwrap(),
            1
        );
    }
    #[test]
    fn gesture_modes_commit_once() {
        for (action, mode, expected) in [
            ("fullscreen", "maximize", wm::ClientMode::maximized()),
            ("fullscreen", "fullscreen", wm::ClientMode::fullscreen()),
            ("float", "float", wm::ClientMode::floating()),
        ] {
            let (_d, mut s) = fixture(action, Kind::Swipe);
            s.lua_gestures.lock().unwrap()[0].options.mode = mode.into();
            let output = s.wm.focused_output_id().unwrap();
            let id = s.wm.add_window(output, "test", "test").unwrap();
            s.wm.set_mode(id, wm::ClientMode::tiled());
            s.wm.focus_window(id);
            let mut run = Run::begin(&s, 3, false, 1);
            run.update(
                &mut s,
                Sample {
                    dx: 110.,
                    ..Default::default()
                },
            );
            assert_eq!(s.wm.window(id).unwrap().mode, wm::ClientMode::tiled());
            run.finish(&mut s, false, 3);
            assert_eq!(s.wm.window(id).unwrap().mode, expected);
        }
    }
    #[test]
    fn gesture_workspace_commits_once_on_release() {
        let (_d, mut s) = fixture("workspace", Kind::Horizontal);
        let output = s.wm.focused_output_id().unwrap();
        let old = s.wm.output(output).unwrap().active_workspace;
        s.wm.ensure_workspace(output, old + 1);
        s.wm.ensure_workspace(output, old + 2);
        {
            let mut input = s.input_config.lock().unwrap();
            input.workspace_swipe.forever = true;
            input.workspace_swipe.speed = 0.;
        }
        let mut run = Run::begin(&s, 3, false, 1);
        run.update(
            &mut s,
            Sample {
                dx: -375.,
                ..Default::default()
            },
        );
        assert!(s.touchpad.preview.is_some(), "workspace follows the swipe");
        run.finish(&mut s, false, 3);
        assert_eq!(s.wm.output(output).unwrap().active_workspace, old + 1);
    }
    #[test]
    fn gesture_close_previews_without_committing_on_cancel() {
        let (_d, mut s) = fixture("close", Kind::Vertical);
        let output = s.wm.focused_output_id().unwrap();
        let id = s.wm.add_window(output, "example", "Example").unwrap();
        s.wm.focus_window(id);
        let mut run = Run::begin(&s, 3, false, 1);
        run.update(
            &mut s,
            Sample {
                dy: -60.,
                ..Default::default()
            },
        );
        assert!(s.touchpad.window.is_some());
        run.finish(&mut s, true, 3);
        assert!(s.touchpad.window.is_none());
        assert_eq!(s.wm.focused_id(), Some(id));
    }
    fn fixture(action: &str, kind: Kind) -> (wayland_server::Display<State>, State) {
        let display = wayland_server::Display::<State>::new().unwrap();
        let state = crate::new_state("test", &display.handle(), true);
        state.lua_gestures.lock().unwrap().push(GestureBind {
            fingers: 3,
            kind,
            options: Options::default(),
            action: action.into(),
            arg: None,
            cmd: None,
            callback: None,
        });
        (display, state)
    }
    #[test]
    fn gesture_routes_only_matching_sequences() {
        let (_d, mut s) = fixture("workspace", Kind::Horizontal);
        assert!(!Run::begin(&s, 3, true, 1).consumed());
        assert!(!Run::begin(&s, 4, false, 1).consumed());
        let mut run = Run::begin(&s, 3, false, 1);
        run.update(
            &mut s,
            Sample {
                dy: 9.,
                ..Default::default()
            },
        );
        assert!(run.consumed(), "a sub-deadzone movement stays pending");
        assert!(run.selected.is_none(), "a sub-deadzone movement selects nothing");
        s.session_locked = true;
        assert!(!Run::begin(&s, 3, false, 1).consumed());
    }
    #[test]
    fn gesture_workspace_short_reversal_stays_put() {
        let (_d, mut s) = fixture("workspace", Kind::Horizontal);
        let output = s.wm.focused_output_id().unwrap();
        let old = s.wm.output(output).unwrap().active_workspace;
        s.wm.ensure_workspace(output, old + 1);
        for steps in [&[-12., -7.][..], &[-50., 240.][..]] {
            let mut run = Run::begin(&s, 3, false, 1);
            for &dx in steps {
                run.update(
                    &mut s,
                    Sample {
                        dx,
                        ..Default::default()
                    },
                )
            }
            run.finish(&mut s, false, 2);
            assert_eq!(s.wm.output(output).unwrap().active_workspace, old);
        }
    }
    #[test]
    fn gesture_live_zoom_cancels_and_commits() {
        let (_d, mut s) = fixture("cursor_zoom", Kind::Pinch);
        s.lua_gestures.lock().unwrap()[0].options.mode = "live".into();
        for cancel in [true, false] {
            let mut run = Run::begin(&s, 3, true, 1);
            run.update(
                &mut s,
                Sample {
                    scale: 2.,
                    ..Default::default()
                },
            );
            assert_eq!(s.touchpad.zoom, Some(2.));
            run.finish(&mut s, cancel, 3);
            assert_eq!(s.touchpad.zoom, Some(if cancel { 1. } else { 2. }));
        }
    }
    #[test]
    fn gesture_special_returns_to_original_workspace() {
        let (_d, mut s) = fixture("special", Kind::Vertical);
        let output = s.wm.focused_output_id().unwrap();
        let old = s.wm.output(output).unwrap().active_workspace;
        for step in 0..2 {
            let mut run = Run::begin(&s, 3, false, 1);
            run.update(
                &mut s,
                Sample {
                    dy: -150.,
                    ..Default::default()
                },
            );
            run.finish(&mut s, false, 3);
            assert_eq!(
                s.wm.output(output).unwrap().active_workspace == old,
                step == 1
            );
        }
    }
    #[test]
    fn gesture_floating_drag_rolls_back() {
        for action in ["move", "resize"] {
            let (_d, mut s) = fixture(action, Kind::Swipe);
            let output = s.wm.focused_output_id().unwrap();
            let id = s.wm.add_window(output, "test", "test").unwrap();
            s.wm.set_mode(id, wm::ClientMode::floating());
            s.wm.focus_window(id);
            let rect = wm::Rect {
                x: 30,
                y: 40,
                width: 500,
                height: 400,
            };
            s.wm.set_window_rect(id, rect);
            let mut run = Run::begin(&s, 3, false, 1);
            run.update(
                &mut s,
                Sample {
                    dx: 45.,
                    dy: 20.,
                    ..Default::default()
                },
            );
            assert_ne!(s.wm.window(id).unwrap().target_rect, rect);
            run.finish(&mut s, true, 3);
            assert_eq!(s.wm.window(id).unwrap().target_rect, rect);
        }
    }
    #[test]
    fn gesture_callback_phases_and_cancel() {
        let (_d, mut s) = fixture("unused", Kind::Swipe);
        s.lua_gestures.lock().unwrap().clear();
        let lua = Lua::new();
        let t=lua.load(r#"events={}; local function record(e) table.insert(events, e) end; return {fingers=3, direction="vertical", action={start=record, update=record, finish=record}}"#).eval().unwrap();
        register(&lua, &s.lua_gestures, t).unwrap();
        s.lua = Some(lua);
        let mut run = Run::begin(&s, 3, false, 1);
        run.update(
            &mut s,
            Sample {
                dy: 18.,
                time: 2,
                ..Default::default()
            },
        );
        run.finish(&mut s, true, 3);
        s.lua.as_ref().unwrap().load(r#"assert(#events==3 and events[1].phase=="start" and events[2].delta.y==18 and events[3].phase=="end" and events[3].cancelled)"#).exec().unwrap();
    }

    #[test]
    fn gesture_family_and_direction() {
        assert!(!Kind::Horizontal.pinch());
        assert!(Kind::Horizontal.accepts(Kind::SwipeLeft));
        assert!(!Kind::Vertical.accepts(Kind::SwipeLeft));
        assert!(!Kind::Swipe.accepts(Kind::PinchIn));
        assert!(Kind::Pinch.accepts(Kind::PinchOut));
        assert_eq!(mods("Super+Ctrl+Shift").unwrap(), 11);
    }
    #[test]
    fn gesture_workspace_cancel_and_commit() {
        let d = wayland_server::Display::<crate::State>::new().unwrap();
        let mut state = crate::new_state("test", &d.handle(), true);
        let output = state.wm.focused_output_id().unwrap();
        let old = state.wm.output(output).unwrap().active_workspace;
        assert!(state.wm.ensure_workspace(output, old + 1));
        state.lua_gestures.lock().unwrap().push(GestureBind {
            fingers: 3,
            kind: Kind::Horizontal,
            options: Options::default(),
            action: "workspace".into(),
            arg: None,
            cmd: None,
            callback: None,
        });
        for cancelled in [true, false] {
            let mut run = Run::begin(&state, 3, false, 0);
            assert!(run.consumed());
            run.update(
                &mut state,
                Sample {
                    dx: -180.,
                    ..Default::default()
                },
            );
            assert!(state.touchpad.preview.is_some());
            assert_eq!(state.wm.output(output).unwrap().active_workspace, old);
            run.finish(&mut state, cancelled, 25);
            assert!(state.touchpad.preview.is_none());
            assert_eq!(
                state.wm.output(output).unwrap().active_workspace,
                if cancelled { old } else { old + 1 }
            );
        }
    }
}
