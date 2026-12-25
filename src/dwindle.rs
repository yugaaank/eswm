//! Hyprland Dwindle layout parity (`dwindle:` config, dynamic splits,
//! layout messages, pseudo, smart resize, precise mouse move).
//!
//! Geometry and tree invariants live here; `wm.rs` owns the workspace tree
//! slot and calls `arrange`. Wiki:
//! https://wiki.hypr.land/configuring/layouts/dwindle-layout/

use std::collections::BTreeMap;

use crate::wm::{Rect, SplitAxis, WindowId};

/// `dwindle:force_split` (0 mouse, 1 new left/top, 2 new right/bottom).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ForceSplit {
    Mouse,
    Left,
    Right,
}

impl ForceSplit {
    pub fn from_i32(v: i32) -> Option<Self> {
        match v {
            0 => Some(Self::Mouse),
            1 => Some(Self::Left),
            2 => Some(Self::Right),
            _ => None,
        }
    }
}

/// `dwindle:split_bias` (0 directional top/left, 1 current window).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SplitBias {
    Directional,
    Current,
}

/// Direction of a `preselect` layout message: new window goes to that side.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PreselectDir {
    Left,
    Right,
    Top,
    Bottom,
}

impl PreselectDir {
    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "l" | "left" => Some(Self::Left),
            "r" | "right" => Some(Self::Right),
            "u" | "t" | "up" | "top" => Some(Self::Top),
            "d" | "b" | "down" | "bottom" => Some(Self::Bottom),
            _ => None,
        }
    }

    pub fn from_axis(axis: SplitAxis, new_first: bool) -> Self {
        match (axis, new_first) {
            (SplitAxis::Vertical, true) => Self::Left,
            (SplitAxis::Vertical, false) => Self::Right,
            (SplitAxis::Horizontal, true) => Self::Top,
            (SplitAxis::Horizontal, false) => Self::Bottom,
        }
    }

    pub fn axis_and_new_first(self) -> (SplitAxis, bool) {
        match self {
            Self::Left => (SplitAxis::Vertical, true),
            Self::Right => (SplitAxis::Vertical, false),
            Self::Top => (SplitAxis::Horizontal, true),
            Self::Bottom => (SplitAxis::Horizontal, false),
        }
    }
}

/// All ten Hyprland `dwindle:` config values with their documented defaults.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Config {
    pub force_split: ForceSplit,
    pub preserve_split: bool,
    pub smart_split: bool,
    pub smart_resizing: bool,
    pub permanent_direction_override: bool,
    pub split_width_multiplier: f64,
    pub use_active_for_splits: bool,
    pub default_split_ratio: f64,
    pub split_bias: SplitBias,
    pub precise_mouse_move: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            force_split: ForceSplit::Mouse,
            preserve_split: false,
            smart_split: false,
            smart_resizing: true,
            permanent_direction_override: false,
            split_width_multiplier: 1.0,
            use_active_for_splits: true,
            default_split_ratio: 1.0,
            split_bias: SplitBias::Directional,
            precise_mouse_move: false,
        }
    }
}

impl Config {
    /// `smart_split` turns on `preserve_split` per the wiki.
    pub fn preserve_effective(&self) -> bool {
        self.preserve_split || self.smart_split
    }

    pub fn split_ratio(&self) -> f64 {
        if self.default_split_ratio.is_finite() {
            self.default_split_ratio.clamp(0.1, 1.9)
        } else {
            1.0
        }
    }
}

/// A leaf is one tiled window; a split divides its rect between two subtrees.
/// `preserved` freezes the split's axis against dynamic W/H recomputation.
#[derive(Clone, Debug, PartialEq)]
pub enum Tree {
    Leaf(WindowId),
    Split {
        axis: SplitAxis,
        share: f64,
        preserved: bool,
        first: Box<Tree>,
        second: Box<Tree>,
    },
}

impl Tree {
    pub fn leaves(&self) -> Vec<WindowId> {
        match self {
            Tree::Leaf(id) => vec![*id],
            Tree::Split { first, second, .. } => {
                let mut out = first.leaves();
                out.extend(second.leaves());
                out
            }
        }
    }

    pub fn contains(&self, id: WindowId) -> bool {
        match self {
            Tree::Leaf(leaf) => *leaf == id,
            Tree::Split { first, second, .. } => first.contains(id) || second.contains(id),
        }
    }

    pub fn last_leaf(&self) -> WindowId {
        match self {
            Tree::Leaf(id) => *id,
            Tree::Split { second, .. } => second.last_leaf(),
        }
    }

    /// Prefer the leaf under the cursor; gaps and reserved areas select the
    /// nearest existing leaf, never the new window awaiting its first rect.
    pub fn closest_leaf(
        &self,
        rects: &BTreeMap<WindowId, Rect>,
        point: (f64, f64),
    ) -> Option<WindowId> {
        fn nearest(
            tree: &Tree,
            rects: &BTreeMap<WindowId, Rect>,
            point: (f64, f64),
        ) -> Option<(f64, WindowId)> {
            match tree {
                Tree::Leaf(id) => {
                    let r = rects.get(id)?;
                    let dx = point.0 - point.0.clamp(r.x as f64, r.x as f64 + r.width as f64);
                    let dy = point.1 - point.1.clamp(r.y as f64, r.y as f64 + r.height as f64);
                    Some((dx.hypot(dy), *id))
                }
                Tree::Split { first, second, .. } => {
                    match (nearest(first, rects, point), nearest(second, rects, point)) {
                        (Some(a), Some(b)) => Some(if a.0 <= b.0 { a } else { b }),
                        (a, b) => a.or(b),
                    }
                }
            }
        }
        nearest(self, rects, point).map(|(_, id)| id)
    }

    /// Insert `id` next to `focused` (fallback: last leaf) using a precomputed
    /// `SplitDecision`, so config/mouse/cursor policy stays testable on its own.
    pub fn insert_decision(
        self,
        id: WindowId,
        focused: Option<WindowId>,
        d: SplitDecision,
    ) -> Self {
        if self.contains(id) {
            return self;
        }
        let target = focused
            .filter(|candidate| self.contains(*candidate))
            .unwrap_or_else(|| self.last_leaf());
        fn split_leaf(tree: Tree, target: WindowId, id: WindowId, d: SplitDecision) -> Tree {
            match tree {
                Tree::Leaf(leaf) if leaf == target => {
                    let (first, second) = if d.new_first {
                        (Tree::Leaf(id), Tree::Leaf(leaf))
                    } else {
                        (Tree::Leaf(leaf), Tree::Leaf(id))
                    };
                    Tree::Split {
                        axis: d.axis,
                        share: d.share_first,
                        preserved: d.preserved,
                        first: Box::new(first),
                        second: Box::new(second),
                    }
                }
                Tree::Leaf(leaf) => Tree::Leaf(leaf),
                Tree::Split {
                    axis,
                    share,
                    preserved,
                    first,
                    second,
                } => Tree::Split {
                    axis,
                    share,
                    preserved,
                    first: Box::new(split_leaf(*first, target, id, d)),
                    second: Box::new(split_leaf(*second, target, id, d)),
                },
            }
        }
        split_leaf(self, target, id, d)
    }

    /// Legacy e32 insert path: axis override or leaf aspect, new window second.
    #[cfg(test)]
    pub fn insert_with_axis(
        self,
        id: WindowId,
        focused: Option<WindowId>,
        share: f64,
        rects: &BTreeMap<WindowId, Rect>,
        axis_override: Option<SplitAxis>,
    ) -> Self {
        let axis = axis_override.unwrap_or_else(|| {
            let target = focused
                .filter(|c| self.contains(*c))
                .unwrap_or_else(|| self.last_leaf());
            rects
                .get(&target)
                .filter(|rect| rect.width != 0 || rect.height != 0)
                .map_or(SplitAxis::Vertical, |rect| {
                    if rect.width >= rect.height {
                        SplitAxis::Vertical
                    } else {
                        SplitAxis::Horizontal
                    }
                })
        });
        let decision = SplitDecision {
            axis,
            new_first: false,
            share_first: if share.is_finite() && (0.05..=0.95).contains(&share) {
                share
            } else {
                0.5
            },
            preserved: true,
            preselect_consumed: true,
        };
        self.insert_decision(id, focused, decision)
    }

    #[cfg(test)]
    pub fn insert(
        self,
        id: WindowId,
        focused: Option<WindowId>,
        share: f64,
        rects: &BTreeMap<WindowId, Rect>,
    ) -> Self {
        self.insert_with_axis(id, focused, share, rects, None)
    }

    /// Flip the axis of `id`'s immediate parent split and preserve it.
    /// Hyprland requires `preserve_split` for `togglesplit` to work.
    pub fn toggle_split(&mut self, id: WindowId, preserve_enabled: bool) -> bool {
        if !preserve_enabled {
            return false;
        }
        match self {
            Tree::Leaf(_) => false,
            Tree::Split {
                axis,
                preserved,
                first,
                second,
                ..
            } => {
                if is_leaf_child(first, id) || is_leaf_child(second, id) {
                    *axis = match axis {
                        SplitAxis::Vertical => SplitAxis::Horizontal,
                        SplitAxis::Horizontal => SplitAxis::Vertical,
                    };
                    *preserved = true;
                    true
                } else {
                    first.toggle_split(id, preserve_enabled)
                        || second.toggle_split(id, preserve_enabled)
                }
            }
        }
    }

    /// Swap the children while retaining the split's directional ratio.
    pub fn swap_split(&mut self, id: WindowId) -> bool {
        match self {
            Tree::Leaf(_) => false,
            Tree::Split { first, second, .. } => {
                if is_leaf_child(first, id) || is_leaf_child(second, id) {
                    std::mem::swap(&mut **first, &mut **second);
                    true
                } else {
                    first.swap_split(id) || second.swap_split(id)
                }
            }
        }
    }

    /// Legacy share-delta op used by `dwindle_split_increase`/`_decrease`.
    pub fn adjust_share(&mut self, id: WindowId, delta: f64) -> bool {
        if !delta.is_finite() {
            return false;
        }
        match self {
            Tree::Leaf(_) => false,
            Tree::Split {
                share,
                first,
                second,
                ..
            } => {
                if is_leaf_child(first, id) || is_leaf_child(second, id) {
                    *share = (*share + delta).clamp(0.05, 0.95);
                    true
                } else {
                    first.adjust_share(id, delta) || second.adjust_share(id, delta)
                }
            }
        }
    }

    /// Hyprland `splitratio`: update the immediate parent's ratio (0.1..=1.9)
    /// either by delta or exactly.
    pub fn adjust_ratio(&mut self, id: WindowId, change: RatioChange) -> bool {
        match self {
            Tree::Leaf(_) => false,
            Tree::Split {
                share,
                first,
                second,
                ..
            } => {
                if is_leaf_child(first, id) || is_leaf_child(second, id) {
                    let current = *share * 2.0;
                    let next = match change {
                        RatioChange::Delta(d) if d.is_finite() => current + d,
                        RatioChange::Exact(v) if v.is_finite() => v,
                        _ => return false,
                    }
                    .clamp(0.1, 1.9);
                    *share = next / 2.0;
                    true
                } else {
                    first.adjust_ratio(id, change) || second.adjust_ratio(id, change)
                }
            }
        }
    }

    /// Hyprland `rotatesplit [angle]`: positive clockwise, negative CCW,
    /// multiples of 90. 90/270 flips axis, 180 swaps halves.
    pub fn rotate_split(&mut self, id: WindowId, angle: i32) -> bool {
        if angle % 90 != 0 {
            return false;
        }
        match self {
            Tree::Leaf(_) => false,
            Tree::Split {
                axis,
                preserved,
                first,
                second,
                ..
            } => {
                if is_leaf_child(first, id) || is_leaf_child(second, id) {
                    let turns = angle.rem_euclid(360) / 90;
                    let swap = match turns {
                        1 => *axis == SplitAxis::Horizontal,
                        2 => true,
                        3 => *axis == SplitAxis::Vertical,
                        _ => false,
                    };
                    if turns % 2 == 1 {
                        *axis = match axis {
                            SplitAxis::Vertical => SplitAxis::Horizontal,
                            SplitAxis::Horizontal => SplitAxis::Vertical,
                        };
                    }
                    if swap {
                        std::mem::swap(first, second);
                    }
                    if turns != 0 {
                        *preserved = true;
                    }
                    true
                } else {
                    first.rotate_split(id, angle) || second.rotate_split(id, angle)
                }
            }
        }
    }

    /// Hyprland `movetoroot [window] [unstable]`: promote `id`'s subtree to a
    /// direct child of the root. Stable keeps its side, unstable swaps the
    /// root's children and puts it on the opposite side.
    pub fn move_to_root(&mut self, id: WindowId, unstable: bool) -> bool {
        let Tree::Split { first, second, .. } = self else {
            return false;
        };
        if is_leaf_child(first, id)
            || is_leaf_child(second, id)
            || (!first.contains(id) && !second.contains(id))
        {
            return false;
        }
        fn swap_leaf(tree: &mut Tree, id: WindowId, other: &mut Box<Tree>) {
            match tree {
                Tree::Leaf(leaf) if *leaf == id => std::mem::swap(tree, other.as_mut()),
                Tree::Split { first, second, .. } if first.contains(id) => {
                    swap_leaf(first, id, other)
                }
                Tree::Split { second, .. } => swap_leaf(second, id, other),
                _ => {}
            }
        }
        if first.contains(id) {
            swap_leaf(first, id, second);
        } else {
            swap_leaf(second, id, first);
        }
        if !unstable {
            std::mem::swap(first, second);
        }
        true
    }

    /// Remove `id`; its sibling subtree takes the freed slot unchanged.
    pub fn remove(self, id: WindowId) -> Option<Tree> {
        match self {
            Tree::Leaf(leaf) => (leaf != id).then_some(Tree::Leaf(leaf)),
            Tree::Split {
                axis,
                share,
                preserved,
                first,
                second,
            } => {
                if first.contains(id) {
                    match first.remove(id) {
                        None => Some(*second),
                        Some(first) => Some(Tree::Split {
                            axis,
                            share,
                            preserved,
                            first: Box::new(first),
                            second,
                        }),
                    }
                } else if second.contains(id) {
                    match second.remove(id) {
                        None => Some(*first),
                        Some(second) => Some(Tree::Split {
                            axis,
                            share,
                            preserved,
                            first,
                            second: Box::new(second),
                        }),
                    }
                } else {
                    Some(Tree::Split {
                        axis,
                        share,
                        preserved,
                        first,
                        second,
                    })
                }
            }
        }
    }

    /// Resize the least common ancestor of a pair of adjacent leaves.
    /// Its own extent, rather than two possibly smaller descendants, owns
    /// the pixel-to-share conversion.
    pub fn resize_boundary(
        &mut self,
        edge: crate::wm::TilingSplitEdge,
        rect: Rect,
        gaps: (u32, u32),
        delta: f64,
    ) -> bool {
        if !delta.is_finite() {
            return false;
        }
        let Tree::Split {
            axis,
            share,
            first,
            second,
            ..
        } = self
        else {
            return false;
        };
        let (a, b) = child_rects(rect, *axis, *share, gaps);
        if first.contains(edge.first) && first.contains(edge.second) {
            return first.resize_boundary(edge, a, gaps, delta);
        }
        if second.contains(edge.first) && second.contains(edge.second) {
            return second.resize_boundary(edge, b, gaps, delta);
        }
        if *axis != edge.axis || !first.contains(edge.first) || !second.contains(edge.second) {
            return false;
        }
        let extent = match axis {
            SplitAxis::Vertical => rect.width.saturating_sub(gaps.0),
            SplitAxis::Horizontal => rect.height.saturating_sub(gaps.1),
        };
        if extent == 0 {
            return false;
        }
        *share = (*share + delta / extent as f64).clamp(0.05, 0.95);
        true
    }
}

fn child_rects(rect: Rect, axis: SplitAxis, share: f64, gaps: (u32, u32)) -> (Rect, Rect) {
    match axis {
        SplitAxis::Vertical => {
            let gap = gaps.0.min(rect.width);
            let available = rect.width - gap;
            let first = (available as f64 * share).floor() as u32;
            (
                Rect {
                    width: first,
                    ..rect
                },
                Rect {
                    x: rect.x + (first + gap) as i32,
                    width: available.saturating_sub(first),
                    ..rect
                },
            )
        }
        SplitAxis::Horizontal => {
            let gap = gaps.1.min(rect.height);
            let available = rect.height - gap;
            let first = (available as f64 * share).floor() as u32;
            (
                Rect {
                    height: first,
                    ..rect
                },
                Rect {
                    y: rect.y + (first + gap) as i32,
                    height: available.saturating_sub(first),
                    ..rect
                },
            )
        }
    }
}

/// Center the preferred pseudotile size and shrink proportionally to fit.
pub fn pseudo_rect(cell: Rect, preferred: (u32, u32)) -> Rect {
    let scale = (cell.width as f64 / preferred.0.max(1) as f64)
        .min(cell.height as f64 / preferred.1.max(1) as f64)
        .min(1.0);
    let width = (preferred.0 as f64 * scale).floor() as u32;
    let height = (preferred.1 as f64 * scale).floor() as u32;
    Rect {
        x: cell.x + (cell.width - width) as i32 / 2,
        y: cell.y + (cell.height - height) as i32 / 2,
        width,
        height,
    }
}

fn is_leaf_child(tree: &Tree, id: WindowId) -> bool {
    matches!(tree, Tree::Leaf(leaf) if *leaf == id)
}

/// Result of the Hyprland split-direction policy for one new window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SplitDecision {
    pub axis: SplitAxis,
    /// True when the new window takes the first (left/top) half.
    pub new_first: bool,
    /// First child's fraction of the axis.
    pub share_first: f64,
    /// Whether this split's axis is frozen against dynamic W/H changes.
    pub preserved: bool,
    /// Whether a one-shot preselect should be cleared after this insert.
    pub preselect_consumed: bool,
}

/// The multiplier raises the width needed for a side-by-side split.
pub fn dynamic_axis(rect: Rect, multiplier: f64) -> SplitAxis {
    let mult = if multiplier.is_finite() && multiplier > 0.0 {
        multiplier
    } else {
        1.0
    };
    if rect.width as f64 > rect.height as f64 * mult {
        SplitAxis::Vertical
    } else {
        SplitAxis::Horizontal
    }
}

/// `smart_split`: the window's four diagonal triangles; nearest edge wins.
pub fn smart_side(rect: Rect, cursor: Option<(f64, f64)>) -> Option<(SplitAxis, bool)> {
    let (px, py) = cursor?;
    if rect.width == 0 || rect.height == 0 {
        return None;
    }
    let x = ((px - rect.x as f64) / rect.width as f64).clamp(0.0, 1.0);
    let y = ((py - rect.y as f64) / rect.height as f64).clamp(0.0, 1.0);
    let distances = [
        (x, SplitAxis::Vertical, true),          // left triangle
        (1.0 - x, SplitAxis::Vertical, false),   // right triangle
        (y, SplitAxis::Horizontal, true),        // top triangle
        (1.0 - y, SplitAxis::Horizontal, false), // bottom triangle
    ];
    distances
        .into_iter()
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, axis, new_first)| (axis, new_first))
}

/// Choose axis, new-window side, share and preselect consumption.
pub fn split_decision(
    cfg: Config,
    target_rect: Rect,
    cursor: Option<(f64, f64)>,
    preselect: Option<PreselectDir>,
) -> SplitDecision {
    let ratio = cfg.split_ratio();
    let share_current = ratio / 2.0;
    let (axis, new_first, preserved, consumed) = if let Some(dir) = preselect {
        let (axis, new_first) = dir.axis_and_new_first();
        (axis, new_first, true, !cfg.permanent_direction_override)
    } else if cfg.smart_split
        && let Some((axis, new_first)) = smart_side(target_rect, cursor)
    {
        (axis, new_first, true, false)
    } else {
        let axis = dynamic_axis(target_rect, cfg.split_width_multiplier);
        let new_first = match cfg.force_split {
            ForceSplit::Left => true,
            ForceSplit::Right => false,
            ForceSplit::Mouse => match (axis, cursor) {
                (SplitAxis::Vertical, Some((x, _))) => {
                    x < target_rect.x as f64 + target_rect.width as f64 / 2.0
                }
                (SplitAxis::Horizontal, Some((_, y))) => {
                    y < target_rect.y as f64 + target_rect.height as f64 / 2.0
                }
                _ => false,
            },
        };
        (axis, new_first, false, false)
    };
    // With split_bias = Current, the split (current) window gets share_current;
    // otherwise the directional first (top/left) child gets it.
    let share_first = match cfg.split_bias {
        SplitBias::Directional => share_current,
        SplitBias::Current => {
            if new_first {
                1.0 - share_current
            } else {
                share_current
            }
        }
    };
    SplitDecision {
        axis,
        new_first,
        share_first,
        preserved,
        preselect_consumed: consumed,
    }
}

/// Walk a tree over `rect`, applying the dynamic W/H rule to every
/// non-preserved split (when `preserve_split` is off).
pub fn arrange(
    tree: &mut Tree,
    rect: Rect,
    gap_vertical: u32,
    gap_horizontal: u32,
    cfg: Config,
    out: &mut Vec<(WindowId, Rect)>,
) {
    match tree {
        Tree::Leaf(id) => out.push((*id, rect)),
        Tree::Split {
            axis,
            share,
            preserved,
            first,
            second,
        } => {
            if !*preserved && !cfg.preserve_effective() && !cfg.precise_mouse_move {
                *axis = dynamic_axis(rect, cfg.split_width_multiplier);
            }
            let (a, b) = child_rects(rect, *axis, *share, (gap_vertical, gap_horizontal));
            arrange(first, a, gap_vertical, gap_horizontal, cfg, out);
            arrange(second, b, gap_vertical, gap_horizontal, cfg, out);
        }
    }
}

/// Hyprland `layoutmsg` family plus `splitratio`'s delta/exact argument.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RatioChange {
    Delta(f64),
    Exact(f64),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Message {
    MoveToRoot {
        window: Option<String>,
        unstable: bool,
    },
    Preselect(Option<PreselectDir>),
    RotateSplit(i32),
    SplitRatio(RatioChange),
    SwapSplit,
    ToggleSplit,
}

/// Parse one `es.dsp.layout(msg)` string (Hyprland layout message syntax).
pub fn parse_message(msg: &str) -> Option<Message> {
    let tokens: Vec<&str> = msg.split_whitespace().collect();
    match tokens.first().copied()? {
        "movetoroot" => {
            // `movetoroot unstable` is invalid: unstable requires a selector.
            if tokens.len() == 1 {
                return Some(Message::MoveToRoot {
                    window: None,
                    unstable: false,
                });
            }
            let unstable = tokens.last().copied() == Some("unstable");
            if tokens.len() > 3 {
                return None;
            }
            let window = if unstable {
                if tokens.len() < 3 {
                    return None;
                }
                Some(tokens[1].to_string())
            } else {
                if tokens.len() > 2 {
                    return None;
                }
                Some(tokens[1].to_string())
            };
            Some(Message::MoveToRoot { window, unstable })
        }
        "preselect" => {
            if tokens.len() == 1 {
                Some(Message::Preselect(None))
            } else if tokens.len() == 2 {
                Some(Message::Preselect(PreselectDir::parse(tokens[1])))
            } else {
                None
            }
        }
        "rotatesplit" => {
            let angle = match tokens.len() {
                1 => 90,
                2 => tokens[1].parse::<i32>().ok()?,
                _ => return None,
            };
            (angle % 90 == 0).then_some(Message::RotateSplit(angle))
        }
        "splitratio" => {
            let raw = tokens.get(1)?;
            let exact = tokens.get(2).copied() == Some("exact");
            if tokens.len() > (if exact { 3 } else { 2 }) {
                return None;
            }
            let value = raw.parse::<f64>().ok()?;
            if !value.is_finite() {
                return None;
            }
            let change = if exact {
                RatioChange::Exact(value)
            } else {
                RatioChange::Delta(if raw.starts_with('-') {
                    value
                } else {
                    value.abs()
                })
            };
            Some(Message::SplitRatio(change))
        }
        "swapsplit" if tokens.len() == 1 => Some(Message::SwapSplit),
        "togglesplit" if tokens.len() == 1 => Some(Message::ToggleSplit),
        _ => None,
    }
}

/// `smart_resizing`: true uses the boundary nearest the pointer; false picks
/// the boundary implied by the window's tiling position (independent of where
/// inside the window the pointer sits).
pub fn resize_edge_at(
    smart: bool,
    rects: &[(WindowId, Rect)],
    point: (f64, f64),
    _padding: f64,
) -> Option<crate::wm::TilingSplitEdge> {
    let (hovered, rect) = rects
        .iter()
        .find(|(_, r)| crate::rect_contains(*r, point.0, point.1))?;
    let cx = rect.x as f64 + rect.width as f64 / 2.0;
    let cy = rect.y as f64 + rect.height as f64 / 2.0;
    let probe = if smart { point } else { (cx, cy) };
    let right = rect.x as f64 + rect.width as f64;
    let bottom = rect.y as f64 + rect.height as f64;
    let mut best: Option<(f64, crate::wm::TilingSplitEdge)> = None;
    for (id, other) in rects {
        if id == hovered {
            continue;
        }
        let other_right = other.x as f64 + other.width as f64;
        let other_bottom = other.y as f64 + other.height as f64;
        let y0 = (rect.y as f64).max(other.y as f64);
        let y1 = bottom.min(other_bottom);
        let x0 = (rect.x as f64).max(other.x as f64);
        let x1 = right.min(other_right);
        let candidate = if y1 > y0 && (other.x as f64 >= right || other_right <= rect.x as f64) {
            let is_right = other.x as f64 >= right;
            let boundary = if is_right {
                (right + other.x as f64) / 2.0
            } else {
                (rect.x as f64 + other_right) / 2.0
            };
            Some((
                (probe.0 - boundary).hypot(probe.1 - probe.1.clamp(y0, y1)),
                crate::wm::TilingSplitEdge {
                    axis: SplitAxis::Vertical,
                    first: if is_right { *hovered } else { *id },
                    second: if is_right { *id } else { *hovered },
                },
            ))
        } else if x1 > x0 && (other.y as f64 >= bottom || other_bottom <= rect.y as f64) {
            let is_below = other.y as f64 >= bottom;
            let boundary = if is_below {
                (bottom + other.y as f64) / 2.0
            } else {
                (rect.y as f64 + other_bottom) / 2.0
            };
            Some((
                (probe.1 - boundary).hypot(probe.0 - probe.0.clamp(x0, x1)),
                crate::wm::TilingSplitEdge {
                    axis: SplitAxis::Horizontal,
                    first: if is_below { *hovered } else { *id },
                    second: if is_below { *id } else { *hovered },
                },
            ))
        } else {
            None
        };
        if let Some(candidate) = candidate
            && best.as_ref().is_none_or(|best| candidate.0 < best.0)
        {
            best = Some(candidate);
        }
    }
    best.map(|(_, edge)| edge)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dwindle_ratio_uses_half_scale_and_rotation_has_direction() {
        let cfg = Config {
            default_split_ratio: 1.6,
            preserve_split: true,
            ..Config::default()
        };
        let decision = SplitDecision {
            preserved: true,
            ..split_decision(cfg, rect(0, 0, 1000, 600), None, None)
        };
        assert!((decision.share_first - 0.8).abs() < 1e-9);
        let mut tree = Tree::Leaf(1).insert_decision(2, Some(1), decision);
        let original = tree.clone();
        for expected in [vec![1, 2], vec![2, 1], vec![2, 1], vec![1, 2]] {
            assert!(tree.rotate_split(1, 90));
            assert_eq!(tree.leaves(), expected);
        }
        assert_eq!(
            tree, original,
            "four clockwise turns return to the original split"
        );
        let mut clockwise = original.clone();
        let mut counterclockwise = original;
        clockwise.rotate_split(1, 90);
        counterclockwise.rotate_split(1, -90);
        assert_ne!(clockwise.leaves(), counterclockwise.leaves());
        assert_eq!(
            dynamic_axis(rect(0, 0, 1000, 600), 2.0),
            SplitAxis::Horizontal
        );
    }

    #[test]
    fn dwindle_message_rejects_extra_arguments_and_clears_direction() {
        assert!(parse_message("movetoroot active junk unstable").is_none());
        assert!(parse_message("splitratio 1.2 junk").is_none());
        assert!(parse_message("splitratio NaN").is_none());
        assert_eq!(
            parse_message("preselect clear"),
            Some(Message::Preselect(None))
        );
    }

    #[test]
    fn dwindle_resize_policy_and_nested_boundary_keep_geometry_consistent() {
        let rects = [
            (1, rect(-1000, -200, 600, 800)),
            (2, rect(-400, -200, 400, 400)),
            (3, rect(-400, 200, 400, 400)),
        ];
        let point = (-50.0, 190.0);
        assert_eq!(
            resize_edge_at(true, &rects, point, 6.0).unwrap().axis,
            SplitAxis::Horizontal
        );
        assert_eq!(
            resize_edge_at(false, &rects, point, 6.0).unwrap().axis,
            SplitAxis::Vertical
        );
        let mut tree = Tree::Split {
            axis: SplitAxis::Vertical,
            share: 0.6,
            preserved: true,
            first: Box::new(Tree::Leaf(1)),
            second: Box::new(Tree::Split {
                axis: SplitAxis::Horizontal,
                share: 0.5,
                preserved: true,
                first: Box::new(Tree::Leaf(2)),
                second: Box::new(Tree::Leaf(3)),
            }),
        };
        let edge = crate::wm::TilingSplitEdge {
            axis: SplitAxis::Vertical,
            first: 1,
            second: 3,
        };
        assert!(tree.resize_boundary(edge, rect(-1000, -200, 1000, 800), (0, 0), 100.0));
        let mut out = Vec::new();
        arrange(
            &mut tree,
            rect(-1000, -200, 1000, 800),
            0,
            0,
            Config::default(),
            &mut out,
        );
        assert_eq!(out[0].1.width, 700, "resize uses the full ancestor width");
        assert_eq!(out[2].1.x, -300);
        assert_eq!(
            pseudo_rect(rect(10, 20, 100, 100), (200, 100)),
            rect(10, 45, 100, 50)
        );
    }

    fn rect(x: i32, y: i32, w: u32, h: u32) -> Rect {
        Rect {
            x,
            y,
            width: w,
            height: h,
        }
    }

    #[test]
    fn dwindle_config_defaults_match_hyprland_wiki() {
        let cfg = Config::default();
        assert_eq!(cfg.force_split, ForceSplit::Mouse);
        assert!(!cfg.preserve_split);
        assert!(!cfg.smart_split);
        assert!(cfg.smart_resizing);
        assert!(!cfg.permanent_direction_override);
        assert_eq!(cfg.split_width_multiplier, 1.0);
        assert!(cfg.use_active_for_splits);
        assert_eq!(cfg.default_split_ratio, 1.0);
        assert_eq!(cfg.split_bias, SplitBias::Directional);
        assert!(!cfg.precise_mouse_move);
        assert!(!cfg.preserve_effective());
        assert!(
            Config {
                smart_split: true,
                ..cfg
            }
            .preserve_effective()
        );
    }

    #[test]
    fn dwindle_dynamic_axis_flips_on_resize_unless_preserved() {
        let wide = rect(0, 0, 1000, 400);
        let tall = rect(0, 0, 400, 1000);
        assert_eq!(dynamic_axis(wide, 1.0), SplitAxis::Vertical);
        assert_eq!(dynamic_axis(tall, 1.0), SplitAxis::Horizontal);
        assert_eq!(
            dynamic_axis(rect(0, 0, 500, 400), 1.5),
            SplitAxis::Horizontal,
            "larger multiplier raises the width needed for side-by-side"
        );
        let mut tree = Tree::Leaf(1).insert_decision(
            2,
            Some(1),
            SplitDecision {
                axis: SplitAxis::Vertical,
                new_first: false,
                share_first: 0.5,
                preserved: false,
                preselect_consumed: true,
            },
        );
        let mut out = Vec::new();
        arrange(&mut tree, tall, 0, 0, Config::default(), &mut out);
        assert_eq!(out.len(), 2);
        assert_eq!(
            out[0].1.width, 400,
            "dynamic axis became horizontal on tall rect"
        );
        assert_eq!(out[1].1.y, 500);
        if let Tree::Split { preserved, .. } = &mut tree {
            *preserved = true;
        }
        let mut kept = Vec::new();
        arrange(&mut tree, wide, 0, 0, Config::default(), &mut kept);
        assert_eq!(
            kept[0].1.width, 1000,
            "preservation freezes the last displayed axis"
        );
    }

    #[test]
    fn dwindle_tree_force_split_smart_split_and_bias() {
        let r = rect(0, 0, 1000, 800);
        let cfg = Config {
            force_split: ForceSplit::Left,
            split_bias: SplitBias::Current,
            default_split_ratio: 1.5,
            ..Config::default()
        };
        let d = split_decision(cfg, r, Some((900.0, 400.0)), None);
        assert!(d.new_first, "force_split=1 puts the new window left/top");
        assert!(
            (d.share_first - 0.25).abs() < 1e-9,
            "current window is second and gets 75%"
        );

        let smart = Config {
            smart_split: true,
            ..Config::default()
        };
        let (axis, new_first) = smart_side(r, Some((50.0, 400.0))).unwrap();
        assert_eq!(axis, SplitAxis::Vertical);
        assert!(new_first, "left triangle");
        let d = split_decision(smart, r, Some((50.0, 400.0)), None);
        assert!(d.preserved && d.new_first);
    }

    #[test]
    fn dwindle_tree_preselect_and_tree_ops() {
        let mut cfg = Config::default();
        let d = split_decision(cfg, rect(0, 0, 1000, 800), None, Some(PreselectDir::Top));
        assert_eq!(d.axis, SplitAxis::Horizontal);
        assert!(d.new_first);
        assert!(d.preselect_consumed);
        cfg.permanent_direction_override = true;
        let d = split_decision(cfg, rect(0, 0, 1000, 800), None, Some(PreselectDir::Top));
        assert!(
            !d.preselect_consumed,
            "permanent_direction_override keeps preselect"
        );

        let mut tree = Tree::Leaf(1);
        let d = split_decision(Config::default(), rect(0, 0, 1000, 800), None, None);
        tree = tree.insert_decision(2, Some(1), d);
        tree = tree.insert_decision(3, Some(2), d);
        assert_eq!(tree.leaves(), vec![1, 2, 3]);
        assert!(
            !tree.toggle_split(2, false),
            "togglesplit requires preserve_split"
        );
        assert!(tree.toggle_split(2, true));
        assert!(tree.swap_split(2));
        assert!(tree.adjust_ratio(2, RatioChange::Exact(1.5)));
        assert!(tree.rotate_split(2, 90));
        assert!(!tree.rotate_split(2, 45), "angle must be a multiple of 90");
        assert!(tree.move_to_root(3, false));
        let mut leaves = tree.leaves();
        leaves.sort_unstable();
        assert_eq!(leaves, vec![1, 2, 3]);
        assert!(!tree.move_to_root(3, false), "already a root child");
    }

    #[test]
    fn dwindle_message_parser_covers_all_six_messages() {
        assert_eq!(
            parse_message("movetoroot active unstable"),
            Some(Message::MoveToRoot {
                window: Some("active".to_string()),
                unstable: true
            })
        );
        assert_eq!(parse_message("movetoroot unstable"), None);
        assert_eq!(
            parse_message("preselect l"),
            Some(Message::Preselect(Some(PreselectDir::Left)))
        );
        assert_eq!(parse_message("preselect"), Some(Message::Preselect(None)));
        assert_eq!(
            parse_message("preselect sideways"),
            Some(Message::Preselect(None))
        );
        assert_eq!(parse_message("rotatesplit"), Some(Message::RotateSplit(90)));
        assert_eq!(
            parse_message("rotatesplit -90"),
            Some(Message::RotateSplit(-90))
        );
        assert_eq!(parse_message("rotatesplit 45"), None);
        assert_eq!(
            parse_message("splitratio 1.2 exact"),
            Some(Message::SplitRatio(RatioChange::Exact(1.2)))
        );
        assert_eq!(
            parse_message("splitratio -0.4"),
            Some(Message::SplitRatio(RatioChange::Delta(-0.4)))
        );
        assert_eq!(
            parse_message("splitratio +0.2"),
            Some(Message::SplitRatio(RatioChange::Delta(0.2)))
        );
        assert_eq!(parse_message("swapsplit"), Some(Message::SwapSplit));
        assert_eq!(parse_message("togglesplit"), Some(Message::ToggleSplit));
        assert_eq!(parse_message("nonsense"), None);
    }
}
