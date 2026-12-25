use std::collections::{BTreeMap, HashMap};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::anim::{self, Presence};
use crate::control::{EventBus, EventKind};

pub type OutputId = u64;
pub type WindowId = u64;
pub type WorkspaceId = i32;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Hash)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

/// Where a window is placed — the persistent layout axis (e09s01).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Placement {
    #[default]
    Tiled,
    Floating,
}

/// Temporary presentation state — independent of placement (e09s01).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Presentation {
    #[default]
    Normal,
    Maximized,
    Fullscreen,
}

/// A window's layout and presentation, kept as one `Copy` value so a
/// presentation transition cannot overwrite placement (instantWM-style).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ClientMode {
    pub placement: Placement,
    pub presentation: Presentation,
}

impl ClientMode {
    pub fn new(placement: Placement, presentation: Presentation) -> Self {
        Self {
            placement,
            presentation,
        }
    }

    /// Legacy constructors used while call sites migrate (e09s01t2).
    pub fn tiled() -> Self {
        Self::new(Placement::Tiled, Presentation::Normal)
    }
    pub fn floating() -> Self {
        Self::new(Placement::Floating, Presentation::Normal)
    }
    pub fn maximized() -> Self {
        Self::new(Placement::Tiled, Presentation::Maximized)
    }
    pub fn fullscreen() -> Self {
        Self::new(Placement::Tiled, Presentation::Fullscreen)
    }

    /// The same mode with presentation cleared — for restore transitions.
    pub fn without_presentation(self) -> Self {
        Self::new(self.placement, Presentation::Normal)
    }

    /// `(maximized, fullscreen)` xdg state bits derived from presentation only.
    pub fn xdg_state_flags(self) -> (bool, bool) {
        match self.presentation {
            Presentation::Maximized => (true, false),
            Presentation::Fullscreen => (false, true),
            Presentation::Normal => (false, false),
        }
    }

    /// Whether this mode should advertise xdg tiled states to the client.
    /// Only a genuinely tiled, normal-presentation window is tiled; maximized
    /// and fullscreen windows already carry authoritative non-stateless flags.
    // Hyprland has been saying this out loud for years; eswm was just shy.
    pub fn sends_tiled_state(self) -> bool {
        self.placement == Placement::Tiled && self.presentation == Presentation::Normal
    }

    /// Legacy mode name for IPC/Lua compatibility.
    pub fn mode_name(self) -> &'static str {
        match self.presentation {
            Presentation::Maximized => "maximized",
            Presentation::Fullscreen => "fullscreen",
            Presentation::Normal => match self.placement {
                Placement::Tiled => "tiled",
                Placement::Floating => "floating",
            },
        }
    }
}

/// Global spawn/layout policy: Hyprland (tiled) or Windows (floating).
/// Switching it only affects newly spawned windows; Super+Space still moves
/// individual windows between tiling and floating.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum WmMode {
    #[default]
    Tiling,
    Floating,
}

/// Tiling algorithm used to arrange windows on an output.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum TilingLayout {
    #[default]
    Master,
    Equal,
    /// Binary-tree tiling (e32s02): each workspace owns a `DwindleTree`.
    Dwindle,
}

/// Per-workspace Dwindle binary split tree and its Hyprland config.
/// Trees are tiled-only: floating windows leave the tree (their sibling
/// subtree is promoted into the freed slot).
pub use crate::dwindle::{PreselectDir, Tree as DwindleTree};

/// Which edge of the output the Master area hugs (e32s01). `Left` is the
/// historic geometry and the default; the others are the same master/stack
/// partition transposed or mirrored — one layout, four postcards.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[allow(dead_code)] // variants constructed by Lua surface (e32s03) + tests for now
pub enum MasterOrientation {
    #[default]
    Left,
    Right,
    Top,
    Bottom,
}

/// Cardinal direction for geometric focus navigation (e32s07) —
/// Hyprland's `movefocus l/r/u/d` in a trench coat.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

/// How a maximized window meets the screen edge.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum MaximizeMode {
    /// This window ignores outer/inner gaps and its border, fills the work
    /// area edge-to-edge, and its bottom corners flatten (see `maximize_motion`).
    /// The rest of the desktop keeps its normal gaps.
    #[default]
    Edge,
    /// Follow the normal decoration rules: outer gap, border and all four
    /// corner radii apply to the maximized window like any other.
    Default,
}

/// Which windows Alt+Tab visits. `Workspace` keeps the cycle inside the active
/// workspace; `Global` walks every workspace (and every output) in the WM.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum FocusCycleScope {
    #[default]
    Workspace,
    Global,
}

/// Input region in surface-local coordinates, as committed by wl_surface.
/// `None` means the default: the whole surface accepts input.
/// `Some(rects)` means only those rects accept input (empty = no input at all).
/// Rects follow RegionAttributes semantics (add/subtract in order).
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct InputRegion {
    /// None = infinite/default surface; Some = explicit region ops applied in order.
    pub rects: Option<Vec<(bool, Rect)>>, // (add=true/subtract=false, rect)
}

impl InputRegion {
    #[cfg_attr(not(test), allow(dead_code))] // queried by tests and future callers
    pub fn is_default(&self) -> bool {
        self.rects.is_none()
    }

    /// Test a point in surface-local coordinates against this region.
    pub fn contains(&self, x: i32, y: i32) -> bool {
        let Some(rects) = &self.rects else {
            return true;
        };
        let mut inside = false;
        for &(add, r) in rects {
            let hit = x >= r.x && y >= r.y && x < r.x + r.width as i32 && y < r.y + r.height as i32;
            if hit {
                inside = add;
            }
        }
        inside
    }
}

/// One maximize or restore transition: when it started and which direction.
/// Progress is time-derived (window-move duration, decel-eased like the
/// geometry move it accompanies), so no cleanup pass is needed at expiry.
#[derive(Clone, Copy, Debug)]
pub struct MaximizeMotion {
    pub start: Instant,
    pub maximizing: bool,
    pub duration_ms: u64,
}

impl MaximizeMotion {
    pub fn progress_at(&self, now: Instant) -> f32 {
        anim::emphasized_decel(anim::progress_ms(self.start, now, self.duration_ms))
    }

    pub fn is_done(&self, now: Instant) -> bool {
        self.progress_at(now) >= 1.0
    }
}

#[derive(Clone, Debug)]
pub struct Window {
    pub client_decorated: bool,
    pub id: WindowId,
    pub app_id: String,
    pub title: String,
    pub output: OutputId,
    pub workspace: WorkspaceId,
    pub mode: ClientMode,
    pub mapped: bool,
    /// Explicit user-minimized (hidden) state, independent of buffer presence.
    pub minimized: bool,
    pub focused: bool,
    pub rect: Rect,
    pub target_rect: Rect,
    /// Preferred content size while pseudotiled; the tree still owns the cell.
    pub pseudo_size: Option<(u32, u32)>,
    /// Rect saved before maximizing; restored when un-maximizing so the
    /// window returns to its previous floating position (Windows-like behaviour).
    pub saved_rect: Option<Rect>,
    /// xdg window geometry offset from set_window_geometry; render position = target_rect - offset
    pub xdg_offset: (i32, i32),
    /// Focus state last sent to the client as xdg Activated; None = never sent.
    pub activated_sent: Option<bool>,
    /// Full window mode last sent to the client as xdg state flags; None = never sent.
    pub mode_sent: Option<ClientMode>,
    /// Committed wl_surface input region (surface-local). None/default = whole surface.
    pub input_region: InputRegion,
    /// How many size re-configures have been sent because the client committed
    /// a buffer that did not match `target_rect` (BUG-2026-11-21-DMABUF-IMPORT,
    /// BUG-2026-11-24-SIZE-NEGOTIATION).
    pub size_resends: u8,
    /// When the last size re-configure was sent, for burst throttling.
    pub last_size_resend: Option<Instant>,
    /// Non-uniform stretch applied to a client that keeps committing a buffer
    /// of the wrong size (fixed-size Craft apps). (1.0, 1.0) means no stretch.
    pub fill_scale: (f64, f64),
    /// e15s02: render-only presence motion (open/close, minimize/restore).
    /// None means the window is at its steady visual state.
    pub presence: Option<crate::anim::PresenceMotion>,
    /// Frontend-reported dock entry rect (global coordinates), the target a
    /// minimize slide travels to and a restore slide leaves from. None until
    /// a dock frontend (kit's bar/dock) reports where its entry sits.
    pub dock_rect: Option<Rect>,
    /// e15s03: render-only geometry transition (maximize, fullscreen, reflow).
    /// Never overwrites `target_rect` or sends intermediate configures.
    pub geometry_motion: Option<crate::anim::Animation<Rect>>,
    /// Maximize/restore animation marker. Unlike `geometry_motion` it survives
    /// as a finished record, so a maximized window can keep flat bottom corners
    /// with no extra bookkeeping, and a restore can grow them back.
    pub maximize_motion: Option<MaximizeMotion>,
    /// Incremented on each client surface commit so the renderer knows when
    /// to refresh a window's cached close-snapshot texture.
    pub surface_commit_seq: u64,
}

impl Window {
    /// Current render-only rect at `now`, interpolating any live geometry
    /// transition or returning `target_rect` once settled.
    pub fn visual_rect_at(&self, now: Instant) -> Rect {
        match self.geometry_motion {
            Some(motion) if !motion.is_done(now) => motion.value_at(now),
            _ => self.target_rect,
        }
    }

    /// Fraction of the configured bottom corner radius still visible at `now`.
    /// Maximizing flattens the bottom two corners; restoring grows them back.
    /// The top corners are untouched, so a window with a titlebar keeps its
    /// rounded top edge. An expired record reads its final value: 0 while
    /// maximized, 1 once restored.
    pub fn bottom_corner_scale_at(&self, now: Instant) -> f32 {
        match self.maximize_motion {
            Some(motion) => {
                let p = motion.progress_at(now);
                if motion.maximizing { 1.0 - p } else { p }
            }
            None => 1.0,
        }
    }

    /// Per-axis stretch that keeps the client surface filling the animating
    /// frame during a maximize/restore. The frame grows on all four sides while
    /// the client only sees the final configure, so without this the content
    /// would sit still inside a growing border. `(1.0, 1.0)` when settled.
    pub fn geometry_stretch_at(&self, now: Instant) -> (f64, f64) {
        let Some(motion) = self.maximize_motion else {
            return (1.0, 1.0);
        };
        if motion.is_done(now) || self.target_rect.width == 0 || self.target_rect.height == 0 {
            return (1.0, 1.0);
        }
        let visual = self.visual_rect_at(now);
        (
            visual.width as f64 / self.target_rect.width as f64,
            visual.height as f64 / self.target_rect.height as f64,
        )
    }

    /// Start or restart a render-only geometry transition toward `target`.
    /// Initial placement from a zero-sized rect skips animation so new windows
    /// only use their presence fade.
    fn animate_target_rect(&mut self, target: Rect, now: Instant) {
        let old = self.target_rect;
        if old == target {
            return;
        }
        if old.width == 0 || old.height == 0 || target.width == 0 || target.height == 0 {
            self.geometry_motion = None;
            self.target_rect = target;
            return;
        }
        let from = self.visual_rect_at(now);
        self.target_rect = target;
        match &mut self.geometry_motion {
            Some(motion) if !motion.is_done(now) => motion.restart_from(from, target, now),
            _ => self.geometry_motion = Some(anim::Animation::new(from, target, now)),
        }
        // a restore slide heading for the old target follows the reflow
        if let Some(motion) = &mut self.presence
            && motion.direction == crate::anim::Presence::Opening
            && motion.to_rect.is_some()
        {
            motion.to_rect = Some(target);
        }
    }
}

/// Retry budget for clients that map at the wrong size and ignore the first
/// configure. Electron/Chromium and egui/winit commit their default-sized
/// buffer before honouring the compositor's size; we re-assert the size a few
/// times, then stop so a stubborn client cannot make the compositor spin forever.
pub const MAX_SIZE_RESENDS: u8 = 3;

/// Minimum spacing between size re-configures. A single client can queue several
/// commits before it processes the first configure; resending once per commit
/// spends the whole budget in under a millisecond and leaves the client no time
/// to react (observed: 3 resends in 0.5 ms).
pub const SIZE_RESEND_INTERVAL: Duration = Duration::from_millis(100);

/// What a surface commit should do about a buffer that does not match its
/// configured rect. Size, budget, and pacing are separate questions; folding
/// them together makes an exhausted budget look like a fitting commit and reset
/// itself (BUG-2026-11-22-OVERSIZE-RETRY-CAP).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SizeAction {
    /// Re-send the configure: the buffer is the wrong size and budget remains.
    Resend,
    /// The buffer matches the configured rect; the budget can start over.
    ResetBudget,
    /// A resend is warranted but the previous one was too recent.
    Throttled,
    /// Nothing to do.
    None,
}

/// Decide whether a committed buffer size should trigger another configure.
///
/// Any mismatch counts, oversized or undersized: an undersized buffer leaves
/// part of a tiled frame blank, and accepting it means no code path ever asks
/// the client to grow (BUG-2026-11-24-SIZE-NEGOTIATION). A window that has not
/// been laid out yet (zero-sized target) is ignored so it cannot spend the
/// retry budget. A commit with no buffer yet but a non-zero target means the
/// client has not committed a sized surface — ask for a configure so it does,
/// bounded by the same retry budget (BUG-2026-12-01T00-00-00-GTK-RENDERING).
pub fn size_action(
    target: Rect,
    buffer: (u32, u32),
    resends: u8,
    since_last: Option<Duration>,
) -> SizeAction {
    if target.width == 0 || target.height == 0 {
        return SizeAction::None;
    }
    if buffer.0 == target.width && buffer.1 == target.height {
        return if resends > 0 {
            SizeAction::ResetBudget
        } else {
            SizeAction::None
        };
    }
    // No buffer committed yet but we already have a target rect: the client
    // needs to be asked to commit a sized surface. GTK's first commit may carry
    // a tiny or absent buffer; treat it as a mismatch below.
    if resends >= MAX_SIZE_RESENDS {
        return SizeAction::None;
    }
    if since_last.is_some_and(|elapsed| elapsed < SIZE_RESEND_INTERVAL) {
        return SizeAction::Throttled;
    }
    // Any remaining mismatch — undersized, oversized, or no buffer yet — asks
    // for a configure, paced by the throttle above.
    SizeAction::Resend
}

/// The size an xdg configure actually controls: the client's window geometry.
///
/// CSD clients pad their surface with shadow margins, so the committed buffer is
/// deliberately larger than the frame (GTK: +25px per side). Comparing the raw
/// buffer against the frame counts that shadow as content, which shrinks every
/// GTK window by the shadow ratio and drags its corners inside the border
/// (BUG-2026-12-01T-00-00-00-GTK-RENDERING). Clients that never set a geometry
/// fall back to the buffer, which is all we know about them.
pub fn client_size(buffer: (u32, u32), geometry: Option<(u32, u32)>) -> (u32, u32) {
    match geometry {
        Some((w, h)) if w > 0 && h > 0 => (w, h),
        _ => buffer,
    }
}

/// Stretch a committed buffer to the configured frame. Fixed-size clients can
/// ignore every configure (Craft/egui logs "Failed to set window size"), and a
/// compositor cannot force them to grow — so scale their content instead.
/// Both directions are handled: oversized buffers are scaled down rather than
/// cropped, so the frame is filled either way. Invalid sizes are neutral.
pub fn fill_scale(target: Rect, buffer: (u32, u32)) -> (f64, f64) {
    if target.width == 0 || target.height == 0 || buffer.0 == 0 || buffer.1 == 0 {
        return (1.0, 1.0);
    }
    if target.width == buffer.0 && target.height == buffer.1 {
        return (1.0, 1.0);
    }
    // The compositor equivalent of stretching a sticker over a wider box;
    // the adhesive is not our problem.
    (
        target.width as f64 / buffer.0 as f64,
        target.height as f64 / buffer.1 as f64,
    )
}

#[derive(Clone, Debug)]
pub struct Workspace {
    pub id: WorkspaceId,
    pub name: String,
    pub output: OutputId,
    pub windows: Vec<WindowId>,
    pub focused: Option<WindowId>,
    /// e37s01: one-shot (or permanent) preselect direction for the next
    /// inserted dwindle window (Hyprland `preselect`).
    pub preselect: Option<crate::dwindle::PreselectDir>,
    /// e32s06: explicit master leaders in order (Hyprland `addmaster`).
    /// Empty = implicit single master, the first tiled window.
    pub master_ids: Vec<WindowId>,
    /// Dwindle split tree over this workspace's tiled windows (e32s02).
    /// None until the Dwindle layout first arranges this workspace;
    /// reconciled against the tiled set on every dwindle arrange.
    pub dwindle_tree: Option<DwindleTree>,
}

/// Adjustable layout inputs for one output (e10s02). Stored on the output, not
/// the window: `arrange_output` owns every tiled rect and would erase a
/// per-window override on the next pass. Weights are kept flat and normalized
/// on every arrangement so adding/removing windows cannot leave a stale length.
#[derive(Clone, Debug)]
pub struct TilingSplits {
    /// Width share of the master column in the Master layout.
    pub master_ratio: f64,
    /// Relative heights of the stack column (Master layout).
    pub stack_weights: Vec<f64>,
    /// Relative widths of Equal-layout grid columns.
    pub col_weights: Vec<f64>,
    /// Relative heights of Equal-layout grid rows.
    pub row_weights: Vec<f64>,
}

/// Smallest share any single split side may keep (e10s02). Keeps a dragged
/// boundary from collapsing a window into an unusable sliver.
pub const MIN_SPLIT_SHARE: f64 = 0.15;
const MAX_MASTER_RATIO: f64 = 1.0 - MIN_SPLIT_SHARE;
const MASTER_RATIO_DEFAULT: f64 = 0.6;

/// Clamp a master ratio into [MIN_SPLIT_SHARE, MAX_MASTER_RATIO]. NaN falls
/// back to the default — a poisoned ratio would make every rect NaN and
/// silently hide the whole layout. Infinity is clamped by the same bounds.
pub fn clamp_master_ratio(ratio: f64) -> f64 {
    if ratio.is_nan() {
        MASTER_RATIO_DEFAULT
    } else {
        ratio.clamp(MIN_SPLIT_SHARE, MAX_MASTER_RATIO)
    }
}

/// Keep a global pointer position inside the union of all outputs. The upper
/// edge is the last pixel, not one past it, so the cursor cannot point at the
/// empty void behind the rightmost monitor like a confused office ghost.
pub fn clamp_point_to_bounds(bounds: Rect, point: (f64, f64)) -> (f64, f64) {
    let right = bounds
        .x
        .saturating_add(bounds.width as i32)
        .saturating_sub(1)
        .max(bounds.x);
    let bottom = bounds
        .y
        .saturating_add(bounds.height as i32)
        .saturating_sub(1)
        .max(bounds.y);
    (
        point.0.clamp(bounds.x as f64, right as f64),
        point.1.clamp(bounds.y as f64, bottom as f64),
    )
}

/// Normalize `weights` to exactly n entries summing to 1.0 (e10s02t1).
/// Missing entries start neutral; non-finite or below-floor entries get the
/// floor. The floor degrades to 1/n when there are too many entries for it to
/// be satisfiable, so seven stack windows still get valid, visible cells.
pub fn normalize_weights(weights: &[f64], n: usize, min_share: f64) -> Vec<f64> {
    if n == 0 {
        return Vec::new();
    }
    let floor = min_share.max(0.0).min(1.0 / n as f64);
    // Missing / invalid weights start neutral instead of starving at zero.
    // A floor is a floor, not a tax on the healthy cells: lift only the
    // violating ones and give their lost share back to the rest. Otherwise a
    // 3:1 split would silently become 67:33, which feels like dragging through
    // treacle near the limit. Treacle, incidentally, is a terrible WM feel.
    let cleaned: Vec<f64> = (0..n)
        .map(|i| match weights.get(i).copied() {
            Some(v) if v.is_finite() && v > 0.0 => v,
            _ => 1.0,
        })
        .collect();
    let total: f64 = cleaned.iter().sum();
    let mut out: Vec<f64> = if total.is_finite() && total > 0.0 {
        cleaned.iter().map(|v| v / total).collect()
    } else {
        vec![1.0 / n as f64; n]
    };
    for _ in 0..n {
        let bad: Vec<usize> = (0..n).filter(|&i| out[i] < floor).collect();
        if bad.is_empty() {
            break;
        }
        let free: Vec<usize> = (0..n).filter(|i| !bad.contains(i)).collect();
        let free_total = 1.0 - floor * bad.len() as f64;
        let free_sum: f64 = free.iter().map(|&i| out[i]).sum();
        for i in bad {
            out[i] = floor;
        }
        if free.is_empty() {
            break;
        }
        for i in &free {
            out[*i] = if free_sum > 0.0 {
                free_total * out[*i] / free_sum
            } else {
                free_total / free.len() as f64
            };
        }
    }
    let total: f64 = out.iter().sum();
    if total.is_finite() && total > 0.0 {
        for v in &mut out {
            *v /= total;
        }
    }
    out
}

/// Split `total` pixels among `weights`, reserving `gap` between parts
/// (e10s02t2). Weights are normalized first, so every cell gets at least the
/// configured share. Largest-remainder rounding hands out spare pixels so the
/// parts always sum to exactly `total - gaps` — no drift after repeated drags.
pub fn weighted_split(total: u32, gap: u32, weights: &[f64], min_share: f64) -> Vec<u32> {
    let n = weights.len();
    if n == 0 {
        return Vec::new();
    }
    let available = total.saturating_sub(gap.saturating_mul((n - 1) as u32));
    let norm = normalize_weights(weights, n, min_share);
    let mut sizes = Vec::with_capacity(n);
    let mut fractions = Vec::with_capacity(n);
    let mut used: u32 = 0;
    for w in norm {
        let raw = available as f64 * w;
        let base = raw.floor() as u32;
        used = used.saturating_add(base);
        sizes.push(base);
        fractions.push(raw - raw.floor());
    }
    let mut spare = available.saturating_sub(used);
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by(|&a, &b| fractions[b].total_cmp(&fractions[a]).then(a.cmp(&b)));
    for i in order {
        if spare == 0 {
            break;
        }
        sizes[i] += 1;
        spare -= 1;
    }
    sizes
}

/// Move a share of the combined weight of two adjacent cells from `second` to
/// `first` (e10s02t7). Each side keeps at least `MIN_SPLIT_SHARE` of the axis
/// total, so a violent drag cannot collapse a window into a sliver.
fn shift_pair(weights: &mut [f64], first: usize, second: usize, share: f64) -> bool {
    if first == second || first >= weights.len() || second >= weights.len() {
        return false;
    }
    let mut cleaned: Vec<f64> = weights
        .iter()
        .map(|&w| if w.is_finite() && w > 0.0 { w } else { 1.0 })
        .collect();
    let total: f64 = cleaned.iter().sum();
    let pair = cleaned[first] + cleaned[second];
    if !total.is_finite() || total <= 0.0 || pair <= 0.0 {
        return false;
    }
    let minimum = MIN_SPLIT_SHARE * total;
    if pair < 2.0 * minimum {
        cleaned[first] = pair / 2.0;
        cleaned[second] = pair / 2.0;
    } else {
        let step = share * pair;
        let grown = (cleaned[first] + step).clamp(minimum, pair - minimum);
        cleaned[first] = grown;
        cleaned[second] = pair - grown;
    }
    weights.copy_from_slice(&cleaned);
    true
}

/// Grid chosen by `equal_split`: minimize the larger dimension, then prefer
/// the squarest cell (e10s02t7). Shared with `adjust_split` so hit-testing and
/// weight edits agree on which column/row a boundary belongs to.
fn grid_for(n: usize, rect: Rect) -> (usize, usize) {
    if n == 0 {
        return (0, 0);
    }
    let mut best_rows = 1;
    let mut best_cols = n;
    let mut best_max_dim = n;
    let mut best_ratio_dev = f64::INFINITY;
    let screen_ratio = rect.width as f64 / rect.height as f64;
    for rows in 1..=n {
        let cols = n.div_ceil(rows);
        let max_dim = rows.max(cols);
        let cell_ratio = screen_ratio * (rows as f64 / cols as f64);
        let ratio_dev = (cell_ratio - 1.0).abs();
        if max_dim < best_max_dim || (max_dim == best_max_dim && ratio_dev < best_ratio_dev) {
            best_max_dim = max_dim;
            best_ratio_dev = ratio_dev;
            best_rows = rows;
            best_cols = cols;
        }
    }
    (best_rows, best_cols)
}

impl Default for TilingSplits {
    fn default() -> Self {
        Self::standard()
    }
}

impl TilingSplits {
    /// Defaults are chosen so the existing 3/5 Master layout is unchanged.
    pub fn standard() -> Self {
        Self {
            master_ratio: MASTER_RATIO_DEFAULT,
            stack_weights: Vec::new(),
            col_weights: Vec::new(),
            row_weights: Vec::new(),
        }
    }
}

/// One bounded workspace switch animation on an output: the outgoing
/// workspace slides off while the incoming workspace slides in.
#[derive(Clone, Copy, Debug)]
pub struct WorkspaceSwitchMotion {
    pub from: WorkspaceId,
    pub to: WorkspaceId,
    pub direction: i32,
    pub start: Instant,
    pub duration_ms: u64,
}

impl WorkspaceSwitchMotion {
    pub fn is_done(&self, now: Instant) -> bool {
        anim::progress_ms(self.start, now, self.duration_ms) >= 1.0
    }
}

#[derive(Clone, Debug)]
pub struct Output {
    pub id: OutputId,
    pub name: String,
    pub geometry: Rect,
    /// Exclusive-zone-aware work area in global coordinates. None = geometry.
    pub work_area: Option<Rect>,
    /// Dock bar height reserved from this output's own work area.
    pub dock_height: u32,
    pub active_workspace: WorkspaceId,
    pub tiling_layout: TilingLayout,
    /// Which edge the Master area hugs (e32s01). Only read by the Master
    /// layout; Equal/Dwindle ignore it like they ignore the master ratio.
    pub master_orientation: MasterOrientation,
    /// Per-output split ratios (e10s02). Survives re-arrangement, workspace
    /// switches and output resizes for the lifetime of the session.
    pub splits: TilingSplits,
    /// Active workspace switch animation on this output, if any (e15s04).
    pub workspace_motion: Option<WorkspaceSwitchMotion>,
}

/// A single entry in the dock: one window on the active workspace, either
/// active (mapped/visible) or minimized (unmapped). This is the data model
/// that frontends consume via `es.dock.entries()` — eswm itself renders a
/// default dock from it, but an external frontend can build its own UI.
#[derive(Clone, Debug)]
pub struct DockEntry {
    pub id: WindowId,
    pub app_id: String,
    pub title: String,
    /// true when the window is minimized (mapped == false)
    pub minimized: bool,
    pub focused: bool,
}

/// Height of the virtual dock strip used for minimize/restore targets when
/// no frontend has reported entry rects and the built-in dock is off.
pub const VIRTUAL_DOCK_HEIGHT: u32 = 48;

/// One blank line kept for visual separation between structs.

#[derive(Default)]
pub struct WindowManager {
    next_output: OutputId,
    next_window: WindowId,
    outputs: BTreeMap<OutputId, Output>,
    workspaces: BTreeMap<WorkspaceId, Workspace>,
    windows: BTreeMap<WindowId, Window>,
    /// e09s03: the WM has a mouth now, but it waits for the compositor tick
    /// to hand the microphone to the event socket.
    pub events: EventBus,
    wm_mode: WmMode,
    /// e37s01: all ten Hyprland `dwindle:` config values.
    dwindle_config: crate::dwindle::Config,
    cascade_count: u32,
    /// Outer gap (px) between tiled windows and the output / work-area edge.
    /// Outer gap (px) between tiled windows and the output / work-area edge.
    outer: u32,
    /// Inner gap (px) between adjacent tiled windows.
    inner: u32,
    /// Border width (px) drawn around each window.
    border_size: u32,
    /// Focused border color (RGBA).
    border_color_focused: [u8; 4],
    /// Unfocused border color (RGBA).
    border_color_unfocused: [u8; 4],
    /// Focused titlebar strip color (RGBA). Used when titlebar_height > 0.
    titlebar_color_focused: [u8; 4],
    /// Unfocused titlebar strip color (RGBA). Used when titlebar_height > 0.
    titlebar_color_unfocused: [u8; 4],
    /// Titlebar height (px). Extends the hit-test area upward past the window frame
    /// so clicks on the titlebar register as hitting the window.
    pub(crate) titlebar: Option<crate::titlebar::Config>,
    titlebar_height: u32,
    /// Dock bar height (px). eswm draws a simple dock bar at the bottom of the
    /// output when > 0; reserved from the work area so tiled windows stay clear.
    dock_height: u32,
    /// Tiling work area, excluding exclusive layer-surface zones (waybar, panels).
    /// None = use full output geometry.
    pub work_area: Option<Rect>,
    /// App-id/class -> workspace/mode rules, matched at window creation.
    rules: Vec<WindowRule>,
    /// Output under the pointer (e09s02). Stale ids are filtered out so an
    /// unplugged monitor cannot keep pretending to own the cursor.
    pointer_output: Option<OutputId>,
    pointer_location: Option<(f64, f64)>,
    /// Globally focused window — single source of truth (e09s01t4).
    pub focused: Option<WindowId>,
    /// How maximized windows are fitted: edge-to-edge or decoration rules.
    maximize_mode: MaximizeMode,
    /// Most-recently-used focus order; front = most recent.
    focus_history: Vec<WindowId>,
    /// Rank mirror of `focus_history` (front = 0), rebuilt on every focus
    /// change so render/hit-test sorting is O(1) per lookup instead of a
    /// linear history scan per comparison.
    focus_ranks: HashMap<WindowId, usize>,
    alt_order: Vec<WindowId>,
    alt_scope: Option<FocusCycleScope>,
    alt_origin: Option<WindowId>,
    /// Set when any state changes; arrange_output lays out only when dirty.
    dirty: bool,
}

/// A window rule: match a window's app_id and assign a workspace and/or mode.
#[derive(Clone, Debug)]
pub struct WindowRule {
    pub app_id: String,
    pub workspace: Option<WorkspaceId>,
    pub mode: Option<ClientMode>,
}

/// Border frame geometry: the outer frame that wraps a window's target_rect.
/// Includes top edge (spans full width), bottom edge, left edge, right edge.
/// All edges connect at corners with zero gap.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct BorderFrame {
    /// Top edge rect (x, y, width, height)
    pub top: Rect,
    /// Bottom edge rect
    pub bottom: Rect,
    /// Left edge rect
    pub left: Rect,
    /// Right edge rect
    pub right: Rect,
}

/// Server-side titlebar buttons, ordered right-to-left in the strip:
/// close is rightmost, then maximize, then minimize.
///
/// BUG-2026-11-19T235000: pure hit-testing so the click handler cannot drift
/// from the renderer again. (The maximize button used to work, honest — until
/// nobody told the client about it.)
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[derive(serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TitlebarButton {
    Close,
    Maximize,
    Minimize,
}

/// Padding (logical px) between a titlebar button and the strip edges. Icons
/// used to sit 1px from the top/bottom and 4px from the right, which read as
/// "clipped" rather than "placed".
pub const TITLEBAR_BUTTON_PADDING: u32 = 2;

/// Gap (logical px) between adjacent titlebar buttons.
pub const TITLEBAR_BUTTON_GAP: u32 = 3;

/// Button rects for one titlebar, in logical pixels.
///
/// Rendering, hover and hit testing all read this one derivation, so the
/// highlight a user sees is exactly the target their click lands on. Before
/// this, the renderer and the hit test each did their own arithmetic and the
/// only thing keeping them honest was a comment.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TitlebarButtons {
    pub minimize: Rect,
    pub maximize: Rect,
    pub close: Rect,
}

impl TitlebarButtons {
    /// `(button, rect)` in draw order: close (rightmost) first.
    pub fn iter(&self) -> [(TitlebarButton, Rect); 3] {
        [
            (TitlebarButton::Close, self.close),
            (TitlebarButton::Maximize, self.maximize),
            (TitlebarButton::Minimize, self.minimize),
        ]
    }

    pub fn rect(&self, button: TitlebarButton) -> Rect {
        match button {
            TitlebarButton::Close => self.close,
            TitlebarButton::Maximize => self.maximize,
            TitlebarButton::Minimize => self.minimize,
        }
    }

    /// The button containing `point`, if any. Gaps and padding are dead space,
    /// which is the point: hover and click agree, and neither fires on the
    /// breathing room around an icon.
    pub fn at(&self, point: (f64, f64)) -> Option<TitlebarButton> {
        self.iter()
            .into_iter()
            .find(|(_, rect)| crate::rect_contains(*rect, point.0, point.1))
            .map(|(button, _)| button)
    }
}

/// Resolve the button geometry for a titlebar, or `None` when the strip is too
/// short to hold a padded button.
pub fn titlebar_buttons(rect: Rect, titlebar_height: u32) -> Option<TitlebarButtons> {
    let pad = TITLEBAR_BUTTON_PADDING;
    let size = titlebar_height.checked_sub(2 * pad)?;
    if size == 0 {
        return None;
    }
    let gap = TITLEBAR_BUTTON_GAP;
    let y = rect.y - titlebar_height as i32 + pad as i32;
    let right = rect.x + rect.width as i32;
    let close_x = right - pad as i32 - size as i32;
    let maximize_x = close_x - gap as i32 - size as i32;
    let minimize_x = maximize_x - gap as i32 - size as i32;
    let button = |x: i32| Rect {
        x,
        y,
        width: size,
        height: size,
    };
    Some(TitlebarButtons {
        minimize: button(minimize_x),
        maximize: button(maximize_x),
        close: button(close_x),
    })
}

/// Resolve which titlebar button (if any) sits under `point` (logical px).
///
/// Returns `None` outside the buttons: the free titlebar area is the
/// drag-to-move zone for floating windows.
pub fn titlebar_button_at_point(
    rect: Rect,
    titlebar_height: u32,
    point: (f64, f64),
) -> Option<TitlebarButton> {
    titlebar_buttons(rect, titlebar_height)?.at(point)
}

/// Which frame edge a resize drag grabbed (e10s01). One enum drives hit
/// testing, rect math, cursor choice and their tests, so none can drift.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ResizeEdge {
    North,
    South,
    East,
    West,
    NorthEast,
    NorthWest,
    SouthEast,
    SouthWest,
}

/// Resolve the resize handle under `point` on an outer frame `rect`.
///
/// `padding` is an invisible grab zone outside the frame. Corners win over
/// edges. A point in the free interior (including the titlebar) returns None
/// so a titlebar press stays a move drag — otherwise grabbing the titlebar
/// would silently resize the window. Reality check: users notice that.
pub fn resize_edge_at(rect: Rect, point: (f64, f64), padding: i32) -> Option<ResizeEdge> {
    if rect.width == 0 || rect.height == 0 {
        return None;
    }
    let pad = padding.max(0) as f64;
    let left = rect.x as f64;
    let top = rect.y as f64;
    let right = left + rect.width as f64;
    let bottom = top + rect.height as f64;
    let (px, py) = point;
    if px < left - pad || px > right + pad || py < top - pad || py > bottom + pad {
        return None;
    }
    // Shrink the near-edge zone on tiny frames so opposite edges cannot both
    // claim the same point.
    let pad_x = pad.min(rect.width as f64 / 2.0);
    let pad_y = pad.min(rect.height as f64 / 2.0);
    let west = px <= left + pad_x;
    let east = px >= right - pad_x;
    let north = py <= top + pad_y;
    let south = py >= bottom - pad_y;

    match (north, south, west, east) {
        (true, _, true, _) => Some(ResizeEdge::NorthWest),
        (true, _, _, true) => Some(ResizeEdge::NorthEast),
        (_, true, true, _) => Some(ResizeEdge::SouthWest),
        (_, true, _, true) => Some(ResizeEdge::SouthEast),
        (true, _, _, _) => Some(ResizeEdge::North),
        (_, true, _, _) => Some(ResizeEdge::South),
        (_, _, true, _) => Some(ResizeEdge::West),
        (_, _, _, true) => Some(ResizeEdge::East),
        _ => None,
    }
}

/// Which way a tiling split boundary runs (e10s02t6).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SplitAxis {
    /// Boundary between left and right cells; dragged horizontally.
    Vertical,
    /// Boundary between upper and lower cells; dragged vertically.
    Horizontal,
}

/// An internal boundary between two arranged tiled windows (e10s02t6).
/// `first` is left/above, `second` is right/below, so `adjust_split` knows
/// which adjacent weights to move without guessing from window order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TilingSplitEdge {
    pub axis: SplitAxis,
    pub first: WindowId,
    pub second: WindowId,
}

/// Find the internal split boundary nearest `point`, or None for an outer
/// frame or window interior (e10s02t6). Pairwise on already-arranged rects:
/// the same helper covers Master and Equal layouts without knowing the grid.
pub fn tiling_split_edge_at(
    rects: &[(WindowId, Rect)],
    point: (f64, f64),
    padding: f64,
) -> Option<TilingSplitEdge> {
    let pad = padding.max(0.0);
    let mut best: Option<(f64, TilingSplitEdge)> = None;
    for i in 0..rects.len() {
        for j in (i + 1)..rects.len() {
            let (id_a, a) = rects[i];
            let (id_b, b) = rects[j];
            let (a_right, b_right) = (a.x as f64 + a.width as f64, b.x as f64 + b.width as f64);
            let (a_bottom, b_bottom) = (a.y as f64 + a.height as f64, b.y as f64 + b.height as f64);
            let (b_left, b_top) = (b.x as f64, b.y as f64);
            let (px, py) = point;

            // Vertical: cells side by side, sharing vertical span.
            let y_from = (a.y as f64).max(b_top);
            let y_to = a_bottom.min(b_bottom);
            if y_to > y_from
                && py >= y_from - pad
                && py <= y_to + pad
                && (b_left - a_right).abs() <= pad * 2.0
            {
                let mid = (a_right + b_left) / 2.0;
                let dist = (px - mid).abs();
                if dist <= pad {
                    let edge = if a_right <= b_left {
                        TilingSplitEdge {
                            axis: SplitAxis::Vertical,
                            first: id_a,
                            second: id_b,
                        }
                    } else {
                        TilingSplitEdge {
                            axis: SplitAxis::Vertical,
                            first: id_b,
                            second: id_a,
                        }
                    };
                    if best.is_none_or(|(d, _)| dist < d) {
                        best = Some((dist, edge));
                    }
                }
            }

            // Horizontal: cells stacked, sharing horizontal span.
            let x_from = (a.x as f64).max(b_left);
            let x_to = a_right.min(b_right);
            if x_to > x_from
                && px >= x_from - pad
                && px <= x_to + pad
                && (b_top - a_bottom).abs() <= pad * 2.0
            {
                let mid = (a_bottom + b_top) / 2.0;
                let dist = (py - mid).abs();
                if dist <= pad {
                    let edge = if a_bottom <= b_top {
                        TilingSplitEdge {
                            axis: SplitAxis::Horizontal,
                            first: id_a,
                            second: id_b,
                        }
                    } else {
                        TilingSplitEdge {
                            axis: SplitAxis::Horizontal,
                            first: id_b,
                            second: id_a,
                        }
                    };
                    if best.is_none_or(|(d, _)| dist < d) {
                        best = Some((dist, edge));
                    }
                }
            }
        }
    }
    best.map(|(_, edge)| edge)
}

/// Apply a pointer delta to `orig` for the grabbed `edge`.
///
/// West/North drags move the origin while the opposite edge stays pinned.
/// All math is i64 so a huge delta cannot underflow the u32 Rect fields.
/// `min`/`max` are (width, height) size bounds, not screen coordinates.
pub fn resize_rect(
    orig: Rect,
    edge: ResizeEdge,
    dx: f64,
    dy: f64,
    min: (u32, u32),
    max: (u32, u32),
) -> Rect {
    use ResizeEdge::*;
    let min_w = min.0.max(1) as i64;
    let min_h = min.1.max(1) as i64;
    let max_w = (max.0 as i64).max(min_w);
    let max_h = (max.1 as i64).max(min_h);
    let right = orig.x as i64 + orig.width as i64;
    let bottom = orig.y as i64 + orig.height as i64;
    let int_range = |v: i64| v.clamp(i32::MIN as i64, i32::MAX as i64) as i32;

    let (width, x) = match edge {
        West | NorthWest | SouthWest => {
            let w = ((orig.width as f64 - dx).round() as i64).clamp(min_w, max_w);
            (w, right - w)
        }
        East | NorthEast | SouthEast => {
            let w = ((orig.width as f64 + dx).round() as i64).clamp(min_w, max_w);
            (w, orig.x as i64)
        }
        North | South => (orig.width as i64, orig.x as i64),
    };
    let (height, y) = match edge {
        North | NorthEast | NorthWest => {
            let h = ((orig.height as f64 - dy).round() as i64).clamp(min_h, max_h);
            (h, bottom - h)
        }
        South | SouthEast | SouthWest => {
            let h = ((orig.height as f64 + dy).round() as i64).clamp(min_h, max_h);
            (h, orig.y as i64)
        }
        East | West => (orig.height as i64, orig.y as i64),
    };

    Rect {
        x: int_range(x),
        y: int_range(y),
        width: width as u32,
        height: height as u32,
    }
}

/// Full outer frame rectangle (borders on all sides + titlebar above).
/// Shared by hit-testing and resize-edge detection so they cannot drift.
pub fn outer_frame(target: Rect, border_size: u32, titlebar_height: u32) -> Rect {
    let bs = border_size as i32;
    let tb = titlebar_height as i32;
    Rect {
        x: target.x - bs,
        y: target.y - bs - tb,
        width: (target.width as i32 + 2 * bs).max(0) as u32,
        height: (target.height as i32 + 2 * bs + tb).max(0) as u32,
    }
}

/// Compute the border frame for a window's target_rect.
/// The frame extends `border_size` pixels outward on all sides, plus
/// `titlebar_height` pixels upward from the top edge.
/// All four edges meet at corners with no gap.
pub fn border_frame(target: Rect, border_size: u32, titlebar_height: u32) -> BorderFrame {
    let bp = border_size as i32;
    let tb = titlebar_height as i32;
    // Frame bounds: extends bp left/right, bp+tb up, bp down from target_rect
    let frame_x = target.x - bp;
    let frame_y = target.y - bp - tb;
    let frame_w = target.width as i32 + 2 * bp;
    let frame_h = target.height as i32 + 2 * bp + tb;

    BorderFrame {
        top: Rect {
            x: frame_x,
            y: frame_y,
            width: frame_w as u32,
            height: border_size,
        },
        bottom: Rect {
            x: frame_x,
            y: frame_y + frame_h - bp,
            width: frame_w as u32,
            height: border_size,
        },
        left: Rect {
            x: frame_x,
            y: frame_y,
            width: border_size,
            height: frame_h as u32,
        },
        right: Rect {
            x: frame_x + frame_w - bp,
            y: frame_y,
            width: border_size,
            height: frame_h as u32,
        },
    }
}

/// Compositor-side minimum window size (e10s01t7). These are the defaults;
/// `es.dsp.set_min_window_size` overrides them through DecorationConfig.
pub const MIN_WINDOW_WIDTH: u32 = 200;
pub const MIN_WINDOW_HEIGHT: u32 = 150;

/// Layer-shell namespaces that get no compositor rect shadow by default
/// (e16s01, family semantics per BUG-2026-12-06): the `quickshell` and
/// `ambxst` families — transparent shell pill/card surfaces whose
/// visible shape is not the rectangle; they draw their own effects.
/// Matching is by family (`quickshell` also covers
/// `quickshell:settings-card` etc.). `es.config` can replace this list
/// wholesale.
pub const DEFAULT_LAYER_SHADOW_SKIP_NAMESPACES: [&str; 2] = ["quickshell", "ambxst"];

/// Window decoration values shared between the Lua config API and the WM.
/// Lua mutates these via `es.dsp.set_*`; the renderer reads them each frame.
#[derive(Clone, Debug)]
pub struct DecorationConfig {
    /// Outer gap (px) between tiled windows and the output edge.
    pub outer: u32,
    /// Inner gap (px) between adjacent tiled windows.
    pub inner: u32,
    /// Border width (px) drawn around each window.
    pub border_size: u32,
    /// Focused border color (RGBA).
    pub border_color_focused: [u8; 4],
    /// Unfocused border color (RGBA).
    pub border_color_unfocused: [u8; 4],
    /// Corner radius (px). Stored and exposed to config; rounded-corner
    /// clipping in the renderer is a separate rendering task.
    pub corner_radius: u32,
    /// How maximized windows meet the screen edge (gaps/border or edge-to-edge).
    pub maximize_mode: MaximizeMode,
    /// Titlebar height (px). eswm draws a titlebar strip with buttons at the
    /// top of each window when > 0; clients draw below it.
    pub titlebar: Option<crate::titlebar::Config>,
    pub titlebar_height: u32,
    /// Titlebar strip focused color (RGBA). Used when titlebar_height > 0.
    pub titlebar_color_focused: [u8; 4],
    /// Titlebar strip unfocused color (RGBA). Used when titlebar_height > 0.
    pub titlebar_color_unfocused: [u8; 4],
    /// Dock bar height (px). eswm draws a simple dock bar at the bottom of the
    /// output when > 0; reserved from the work area so tiled windows stay clear.
    pub dock_height: u32,
    /// Per-output overrides. An absent entry falls back to dock_height or
    /// (0,0) respectively, so single-output setups stay byte-identical.
    pub output_positions: HashMap<String, (i32, i32)>,
    pub output_dock_heights: HashMap<String, u32>,
    /// Minimum window width/height (px) enforced by move/resize drags
    /// (e10s01t7). Defaults to MIN_WINDOW_WIDTH/HEIGHT; Lua can override.
    pub min_window_width: u32,
    pub min_window_height: u32,
    /// Default wm mode for newly spawned windows:
    /// Tiling = tiled by default, Floating = floating by default.
    pub wm_mode: WmMode,
    /// Tiling layout algorithm for the output this decoration is applied to.
    pub tiling_layout: TilingLayout,
    /// Edge the Master area hugs (e32s03 Lua surface; per-output in the WM).
    pub master_orientation: MasterOrientation,
    /// Dwindle first-child split ratio input, 0.1..=1.9 (e32s03).
    pub dwindle_split_ratio: f64,
    /// e37s01: Hyprland `dwindle:` config block from Lua.
    pub dwindle_config: crate::dwindle::Config,
    /// Draw a soft drop shadow behind every window (see `src/shadow.rs`).
    /// On by default: the shadow is wide and faint, so it adds depth without
    /// announcing itself.
    pub shadow_enabled: bool,
    /// Shadow blur radius (px). The tail reaches roughly 2.5x this far.
    pub shadow_blur: u32,
    /// Horizontal/vertical drop offset (px). Positive y casts downward.
    pub shadow_offset_x: i32,
    pub shadow_offset_y: i32,
    /// Shadow colour (RGBA). Alpha is the peak opacity at the window edge.
    pub shadow_color: [u8; 4],
    /// Layer-surface namespaces skipped by layer shadows (e16s01). An
    /// entry skips its whole `entry:...` family; empty means every layer
    /// gets one. Defaults to `DEFAULT_LAYER_SHADOW_SKIP_NAMESPACES`.
    pub layer_shadow_skip_namespaces: Vec<String>,
    /// Alpha for unfocused window surfaces (e18s01). 1.0 = fully opaque
    /// (today's behavior).
    pub window_opacity_inactive: f32,
    /// Alpha for the focused window surface (e18s01 follow-up). 1.0 =
    /// fully opaque (today's behavior).
    pub window_opacity_active: f32,
    /// Specular sheen strength on border/titlebar decorations (e18s01),
    /// 0.0..=1.0. 0.0 = flat, as before. Titlebars stopped wearing the
    /// sheen in e20s01 (flat clone or flat fallback); borders keep it.
    pub decoration_sheen: f32,
    /// Titlebar fill inherits the window's own top-row colours,
    /// blurred flat into dark chrome (e20s01). Opt-in: default false
    /// keeps the flat, completely opaque configured colour — the bar
    /// borrows the app's jacket only when asked to.
    pub titlebar_inherit_window: bool,
    /// Wallpaper palette file the titlebar colours inherit from
    /// (e30s01): kit's generated `colors.json` or any matugen-style
    /// Material palette. `None` — the default — keeps the manual
    /// `titlebar_color_*` values. When set, the watcher derives
    /// darkened colours from this file and writes them into those
    /// same fields, so the palette wins over manual setters.
    pub titlebar_palette_path: Option<String>,
    /// Anchor multiplier for the focused bar (e30s01), 0.0..=1.0.
    pub titlebar_palette_focused_darkening: f32,
    /// Anchor multiplier for the unfocused bar (e30s01), 0.0..=1.0.
    pub titlebar_palette_unfocused_darkening: f32,
    /// Backdrop blur radius in px for eligible windows (e18s02).
    /// 0.0 = off (today's behavior). Eligibility: listed app_id, or
    /// inactive while `window_opacity_inactive < 1.0`.
    pub backdrop_blur: f32,
    /// App ids whose windows always get a frosted backdrop (e18s02).
    pub blur_app_ids: Vec<String>,
    /// Liquid-glass optical terms over the backdrop blur (e22s01).
    /// Defaults reproduce the plain e18s02 frost exactly.
    pub glass_tint: [u8; 4],
    pub glass_brightness: f32,
    pub glass_contrast: f32,
    pub glass_saturation: f32,
    pub glass_vibrancy: f32,
    pub glass_adaptive_dim: f32,
    pub glass_adaptive_boost: f32,
    pub glass_noise: f32,
    pub glass_fresnel: f32,
    pub glass_specular: f32,
    /// Specular light angle in degrees, clockwise from the top.
    pub glass_specular_angle: f32,
    pub glass_chromatic: f32,
    pub glass_refraction: f32,
    pub glass_refraction_spread: f32,
    /// e22s04: own-content mixing share and wallpaper-only backdrop.
    pub glass_self_sample: f32,
    pub glass_xray: bool,
    /// E22 follow-up: bevel lit-line strength + light angle (deg).
    pub glass_bevel: f32,
    pub glass_bevel_angle: f32,
    /// e22s03: theme variants and named presets over the globals.
    pub glass_theme: GlassTheme,
    pub glass_default_preset: String,
    pub glass_dark: GlassValues,
    pub glass_light: GlassValues,
    pub glass_presets: HashMap<String, GlassPreset>,
    pub glass_apps: HashMap<String, String>,
    /// Namespace -> preset name (Some) or explicit exclusion (None).
    /// Absent namespaces get no glass.
    pub glass_layers: HashMap<String, Option<String>>,
}

/// Which theme-variant table applies (e22s03).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum GlassTheme {
    #[default]
    Dark,
    Light,
}

/// Optional glass values (e22s03): every field unset = inherit from
/// the next level down. Used for theme variants and presets alike.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GlassValues {
    pub tint: Option<[u8; 4]>,
    pub brightness: Option<f32>,
    pub contrast: Option<f32>,
    pub saturation: Option<f32>,
    pub vibrancy: Option<f32>,
    pub adaptive_dim: Option<f32>,
    pub adaptive_boost: Option<f32>,
    pub noise: Option<f32>,
    pub fresnel: Option<f32>,
    pub specular: Option<f32>,
    pub specular_angle: Option<f32>,
    pub chromatic: Option<f32>,
    pub refraction: Option<f32>,
    pub refraction_spread: Option<f32>,
    pub self_sample: Option<f32>,
    pub xray: Option<bool>,
    pub bevel: Option<f32>,
    pub bevel_angle: Option<f32>,
    pub slab: Option<bool>,
    pub layer_blur: Option<bool>,
    /// Layer or slab window corner radius in logical pixels.
    pub corner_radius: Option<f32>,
}

/// A named glass look (e22s03): shared values plus per-theme
/// variants, optionally inheriting another preset's values.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GlassPreset {
    pub inherits: Option<String>,
    pub shared: GlassValues,
    pub dark: GlassValues,
    pub light: GlassValues,
}

impl Default for DecorationConfig {
    fn default() -> Self {
        Self::standard()
    }
}

impl DecorationConfig {
    pub fn standard() -> Self {
        Self {
            outer: 10,
            inner: 10,
            border_size: 2,
            border_color_focused: [200, 200, 200, 255],
            border_color_unfocused: [60, 60, 60, 255],
            corner_radius: 0,
            maximize_mode: MaximizeMode::Edge,
            titlebar: Some(crate::titlebar::Config::default()),
            titlebar_height: crate::titlebar::Config::default().height,
            // Muted grey, not the old near-white: a titlebar is chrome, and
            // chrome that shouts is chrome you want to remove. The glyph ink
            // is derived from this by luminance (see glyph::icon_color).
            titlebar_color_focused: [56, 58, 62, 255],
            titlebar_color_unfocused: [42, 44, 47, 255],
            dock_height: 0,
            output_positions: HashMap::new(),
            output_dock_heights: HashMap::new(),
            min_window_width: MIN_WINDOW_WIDTH,
            min_window_height: MIN_WINDOW_HEIGHT,
            wm_mode: WmMode::Tiling,
            tiling_layout: TilingLayout::Master,
            master_orientation: MasterOrientation::Left,
            dwindle_split_ratio: 1.0,
            dwindle_config: crate::dwindle::Config::default(),
            shadow_enabled: true,
            // Wide and faint on purpose: a shadow you can point at is a
            // shadow doing too much. Black at ~59% peak, which the logistic
            // profile halves at the window edge.
            shadow_blur: 32,
            shadow_offset_x: 0,
            shadow_offset_y: 8,
            shadow_color: [0, 0, 0, 150],
            layer_shadow_skip_namespaces: DEFAULT_LAYER_SHADOW_SKIP_NAMESPACES
                .iter()
                .map(|s| s.to_string())
                .collect(),
            window_opacity_inactive: 1.0,
            window_opacity_active: 1.0,
            decoration_sheen: 0.2,
            titlebar_inherit_window: false,
            titlebar_palette_path: None,
            titlebar_palette_focused_darkening: crate::titlebar_palette::DEFAULT_FOCUSED_DARKENING,
            titlebar_palette_unfocused_darkening:
                crate::titlebar_palette::DEFAULT_UNFOCUSED_DARKENING,
            backdrop_blur: 0.0,
            blur_app_ids: Vec::new(),
            glass_tint: [136, 153, 170, 0],
            glass_brightness: 1.0,
            glass_contrast: 1.0,
            glass_saturation: 1.0,
            glass_vibrancy: 0.0,
            glass_adaptive_dim: 0.0,
            glass_adaptive_boost: 0.0,
            glass_noise: 0.0,
            glass_fresnel: 0.0,
            glass_specular: 0.0,
            glass_specular_angle: 0.0,
            glass_chromatic: 0.0,
            glass_refraction: 0.0,
            glass_refraction_spread: 1.0,
            glass_self_sample: 0.0,
            glass_xray: false,
            glass_bevel: 0.0,
            glass_bevel_angle: 315.0,
            glass_theme: GlassTheme::Dark,
            glass_default_preset: String::new(),
            glass_dark: GlassValues::default(),
            glass_light: GlassValues::default(),
            // Built-in plain frost: identity optics, so the gaussian
            // does all the talking and no refraction showboats behind
            // a shell's translucent panels (glass_layers family entry
            // points here; see backdrop::layer_glass_for_namespace).
            // Its 30px quad corners are the kit drawers' token, so the
            // frost does not square off behind their rounded rects.
            glass_presets: HashMap::from([(
                "frost".to_string(),
                GlassPreset {
                    shared: GlassValues {
                        corner_radius: Some(30.0),
                        ..Default::default()
                    },
                    ..Default::default()
                },
            )]),
            glass_apps: HashMap::new(),
            glass_layers: HashMap::new(),
        }
    }
}

impl DecorationConfig {
    /// Configured output origin. Coordinates past 65536 px are a typo, not a
    /// monitor arrangement — even the most enthusiastic video wall can use
    /// the normal range.
    pub fn set_output_position(&mut self, name: &str, x: i32, y: i32) -> bool {
        const MAX_COORD: i32 = 1 << 16;
        if name.trim().is_empty()
            || !(-MAX_COORD..=MAX_COORD).contains(&x)
            || !(-MAX_COORD..=MAX_COORD).contains(&y)
        {
            return false;
        }
        if self.output_positions.get(name) == Some(&(x, y)) {
            return false;
        }
        self.output_positions.insert(name.to_string(), (x, y));
        true
    }

    pub fn output_position(&self, name: &str) -> Option<(i32, i32)> {
        self.output_positions.get(name).copied()
    }

    pub fn set_output_dock_height(&mut self, name: &str, height: u32) -> bool {
        if name.trim().is_empty() || height > 256 {
            return false;
        }
        if self.output_dock_heights.get(name) == Some(&height) {
            return false;
        }
        self.output_dock_heights.insert(name.to_string(), height);
        true
    }

    /// Per-output height wins; the old global setter is the fallback default.
    // e09s02t8 uses this in the dock renderer; it is on a coffee break now.
    #[allow(dead_code)]
    pub fn dock_height_for(&self, name: &str) -> u32 {
        self.output_dock_heights
            .get(name)
            .copied()
            .unwrap_or(self.dock_height)
    }
}

/// Logical size of a physical mode at fractional `scale`
/// (BUG-2026-12-06-FRACTIONAL-SCALE). Non-finite/non-positive
/// scales mean 1.0; results never drop below 1px.
pub fn logical_size(width: u32, height: u32, scale: f64) -> (u32, u32) {
    if !scale.is_finite() || scale <= 0.0 {
        return (width.max(1), height.max(1));
    }
    (
        ((width as f64 / scale).round() as u32).max(1),
        ((height as f64 / scale).round() as u32).max(1),
    )
}

impl WindowManager {
    pub fn new() -> Self {
        Self {
            next_output: 1,
            next_window: 1,
            outer: 10,
            inner: 10,
            border_size: 2,
            border_color_focused: [200, 200, 200, 255],
            border_color_unfocused: [60, 60, 60, 255],
            // Muted grey, not the old near-white: a titlebar is chrome, and
            // chrome that shouts is chrome you want to remove. The glyph ink
            // is derived from this by luminance (see glyph::icon_color).
            titlebar_color_focused: [56, 58, 62, 255],
            titlebar_color_unfocused: [42, 44, 47, 255],
            titlebar: None,
            titlebar_height: 0,
            dock_height: 0,
            dwindle_config: crate::dwindle::Config::default(),
            dirty: true,
            ..Self::default()
        }
    }

    pub fn add_output(&mut self, name: impl Into<String>, geometry: Rect) -> OutputId {
        let id = self.next_output;
        self.next_output += 1;
        let workspace = self.first_workspace_for_new_output(id);
        let name = name.into();
        self.events
            .queue(EventKind::MonitorAdded, json!({"id": id, "name": name}));
        self.outputs.insert(
            id,
            Output {
                id,
                name,
                geometry,
                work_area: None,
                dock_height: 0,
                active_workspace: workspace,
                tiling_layout: TilingLayout::default(),
                master_orientation: MasterOrientation::default(),
                splits: TilingSplits::standard(),
                workspace_motion: None,
            },
        );
        self.dirty = true;
        id
    }

    pub fn output(&self, id: OutputId) -> Option<&Output> {
        self.outputs.get(&id)
    }

    /// Move an output in global coordinates (config reload / hotplug). Any
    /// explicit work area travels with it; an implicit one derives from the
    /// new geometry automatically.
    pub fn set_output_geometry(&mut self, id: OutputId, geometry: Rect) -> bool {
        let Some(output) = self.outputs.get_mut(&id) else {
            return false;
        };
        if output.geometry == geometry {
            return false;
        }
        let dx = geometry.x.saturating_sub(output.geometry.x);
        let dy = geometry.y.saturating_sub(output.geometry.y);
        if let Some(area) = output.work_area.as_mut() {
            area.x = area.x.saturating_add(dx);
            area.y = area.y.saturating_add(dy);
        }
        output.geometry = geometry;
        self.dirty = true;
        self.events.queue(
            EventKind::MonitorLayout,
            json!({"id": id, "x": geometry.x, "y": geometry.y,
                   "width": geometry.width, "height": geometry.height}),
        );
        true
    }

    pub fn output_id_by_name(&self, name: &str) -> Option<OutputId> {
        self.outputs
            .values()
            .find(|output| output.name == name)
            .map(|output| output.id)
    }

    /// Drop an output (unplug / device removal). Its workspaces and windows move
    /// to the first surviving output; with no outputs left they are dropped.
    pub fn remove_output(&mut self, id: OutputId) -> bool {
        self.dirty = true;
        if self.outputs.remove(&id).is_none() {
            return false;
        }
        self.events
            .queue(EventKind::MonitorRemoved, json!({"id": id}));
        let survivor = self.outputs.keys().next().copied();
        let orphaned: Vec<WorkspaceId> = self
            .workspaces
            .values()
            .filter(|workspace| workspace.output == id)
            .map(|workspace| workspace.id)
            .collect();
        for workspace_id in orphaned {
            let windows = self
                .workspaces
                .get(&workspace_id)
                .map(|workspace| workspace.windows.clone())
                .unwrap_or_default();
            match survivor {
                Some(survivor) => {
                    if let Some(workspace) = self.workspaces.get_mut(&workspace_id) {
                        workspace.output = survivor;
                    }
                    for window in windows {
                        if let Some(window) = self.windows.get_mut(&window) {
                            window.output = survivor;
                        }
                    }
                }
                None => {
                    self.workspaces.remove(&workspace_id);
                    for window in windows {
                        self.windows.remove(&window);
                    }
                }
            }
        }
        let Some(survivor) = survivor else {
            return true;
        };
        let active_is_empty = self
            .outputs
            .get(&survivor)
            .and_then(|output| self.workspaces.get(&output.active_workspace))
            .map(|workspace| workspace.windows.is_empty())
            .unwrap_or(true);
        if active_is_empty
            && let Some(workspace) = self
                .workspaces
                .values()
                .find(|workspace| workspace.output == survivor && !workspace.windows.is_empty())
                .map(|workspace| workspace.id)
            && let Some(output) = self.outputs.get_mut(&survivor)
        {
            output.active_workspace = workspace;
        }
        if let Some(active) = self.outputs.get(&survivor).map(|o| o.active_workspace) {
            self.focus_workspace(survivor, active);
        }
        self.arrange_output(survivor);
        true
    }

    pub fn workspace(&self, id: WorkspaceId) -> Option<&Workspace> {
        self.workspaces.get(&id)
    }

    pub fn window(&self, id: WindowId) -> Option<&Window> {
        self.windows.get(&id)
    }

    /// Record which output the pointer is over. None means "outside every
    /// output", which lets window focus decide the focused output instead.
    pub fn set_pointer_output(&mut self, output: Option<OutputId>) {
        let before = self.focused_output_id();
        self.pointer_output = output.filter(|id| self.outputs.contains_key(id));
        let after = self.focused_output_id();
        if before != after
            && let Some(id) = after
        {
            self.events
                .queue(EventKind::MonitorActive, json!({"id": id}));
        }
    }

    /// Hit-test a global pointer position and update the pointer's output.
    /// Called on motion and before button presses so focus cannot lag behind
    /// the cursor across a monitor seam (the cursor gets there first).
    pub fn sync_pointer_output(&mut self, point: (f64, f64)) {
        if point.0.is_finite() && point.1.is_finite() {
            self.pointer_location = Some(point);
        }
        let id = self.output_for_point(point.0.round() as i32, point.1.round() as i32);
        self.set_pointer_output(id);
    }

    /// The one true focused output: pointer first, then focused window, then
    /// first surviving output. Two "primaries" walk into a bar; only one gets
    /// served, and it is this one.
    // e09s02t2 retired the old "first output" primary; every caller now
    // comes through here. Two captains, one ship, one very confused navigator.
    pub fn focused_output_id(&self) -> Option<OutputId> {
        self.pointer_output
            .filter(|id| self.outputs.contains_key(id))
            .or_else(|| {
                self.focused
                    .and_then(|id| self.windows.get(&id))
                    .filter(|window| self.outputs.contains_key(&window.output))
                    .map(|window| window.output)
            })
            .or_else(|| self.outputs.keys().next().copied())
    }

    /// Work area of one output, falling back to its full geometry when no
    /// panel has reserved an exclusive zone yet.
    pub fn work_area_for_output(&self, id: OutputId) -> Rect {
        self.outputs
            .get(&id)
            .map(|output| output.work_area.unwrap_or(output.geometry))
            .unwrap_or_default()
    }

    /// Returns true only when the value actually changed, so callers can avoid
    /// redundant re-layouts (and avoid waking the compositor for nothing).
    pub fn set_output_work_area(&mut self, id: OutputId, work_area: Option<Rect>) -> bool {
        let Some(output) = self.outputs.get_mut(&id) else {
            return false;
        };
        if output.work_area == work_area {
            return false;
        }
        output.work_area = work_area;
        self.dirty = true;
        true
    }

    pub fn dock_height_for_output(&self, id: OutputId) -> u32 {
        self.outputs
            .get(&id)
            .map(|output| output.dock_height)
            .unwrap_or(0)
    }

    /// Set one output's dock height. The work area follows by the height delta
    /// (or becomes an explicit work area when none existed), so windows do not
    /// keep sitting under a newly raised dock until a panel commits.
    pub fn set_output_dock_height(&mut self, id: OutputId, height: u32) -> bool {
        let Some(output) = self.outputs.get_mut(&id) else {
            return false;
        };
        if output.dock_height == height {
            return false;
        }
        let old = output.dock_height;
        match output.work_area.as_mut() {
            Some(area) => {
                let adjusted = (area.height as i32 + old as i32 - height as i32).max(0);
                area.height = (adjusted as u32).min(output.geometry.height);
            }
            None => {
                let mut area = output.geometry;
                area.height = area.height.saturating_sub(height);
                output.work_area = Some(area);
            }
        }
        output.dock_height = height;
        self.dirty = true;
        true
    }

    /// Global strip where the compositor draws and hit-tests this output's
    /// dock: directly below its own work area, inside its own geometry.
    pub fn dock_strip(&self, id: OutputId) -> Option<Rect> {
        let output = self.outputs.get(&id)?;
        let height = output.dock_height;
        if height == 0 {
            return None;
        }
        let area = self.work_area_for_output(id);
        Some(Rect {
            x: area.x,
            y: area.y.saturating_add(area.height as i32),
            width: area.width.min(output.geometry.width),
            height,
        })
    }

    /// Where an output with no configured position goes: just right of the
    /// rightmost output, sharing the first output's baseline. Auto-placement:
    /// because "every output is at 0,0" was a cozy but fraudulent arrangement.
    pub fn auto_output_position(&self) -> (i32, i32) {
        let Some(first) = self.outputs.values().next() else {
            return (0, 0);
        };
        let right = self
            .outputs
            .values()
            .map(|output| {
                output
                    .geometry
                    .x
                    .saturating_add(output.geometry.width as i32)
            })
            .max()
            .unwrap_or(0);
        (right, first.geometry.y)
    }

    /// Bounding box of every output in global coordinates. Pointer clamping
    /// uses this instead of summing widths; outputs are neighbours, not a
    /// conga line pretending to be one screen.
    // e09s02t7 replaces udev's width-summing max_screen_size() with this.
    pub fn outputs_bounds(&self) -> Option<Rect> {
        let mut outputs = self.outputs.values();
        let first = outputs.next()?;
        let (mut min_x, mut min_y) = (first.geometry.x, first.geometry.y);
        let (mut max_right, mut max_bottom) = (
            first.geometry.x.saturating_add(first.geometry.width as i32),
            first
                .geometry
                .y
                .saturating_add(first.geometry.height as i32),
        );
        for output in outputs {
            let geometry = output.geometry;
            min_x = min_x.min(geometry.x);
            min_y = min_y.min(geometry.y);
            max_right = max_right.max(geometry.x.saturating_add(geometry.width as i32));
            max_bottom = max_bottom.max(geometry.y.saturating_add(geometry.height as i32));
        }
        Some(Rect {
            x: min_x,
            y: min_y,
            width: max_right.saturating_sub(min_x) as u32,
            height: max_bottom.saturating_sub(min_y) as u32,
        })
    }

    /// Which output owns a global point? Right/bottom edges are exclusive so
    /// a pointer exactly on the seam belongs to the next output, not both.
    // e09s02t6 uses this to track the output under the pointer.
    #[allow(dead_code)]
    pub fn output_for_point(&self, x: i32, y: i32) -> Option<OutputId> {
        self.outputs
            .values()
            .find(|output| {
                let geometry = output.geometry;
                x >= geometry.x
                    && y >= geometry.y
                    && x < geometry.x.saturating_add(geometry.width as i32)
                    && y < geometry.y.saturating_add(geometry.height as i32)
            })
            .map(|output| output.id)
    }

    pub fn outputs(&self) -> impl Iterator<Item = &Output> {
        self.outputs.values()
    }

    pub fn workspaces(&self) -> impl Iterator<Item = &Workspace> {
        self.workspaces.values()
    }

    pub fn window_ids(&self) -> Vec<WindowId> {
        self.windows.keys().copied().collect()
    }

    pub fn window_count(&self) -> usize {
        self.windows.len()
    }

    /// MRU rank of a window (0 = most recently focused); `usize::MAX` when
    /// it never entered focus history.
    pub fn focus_rank(&self, id: WindowId) -> usize {
        self.focus_ranks.get(&id).copied().unwrap_or(usize::MAX)
    }

    pub fn focused_id(&self) -> Option<WindowId> {
        self.focused
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn focus_history_first(&self) -> Option<WindowId> {
        self.focus_history.first().copied()
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn focus_history(&self) -> &[WindowId] {
        &self.focus_history
    }

    /// Restore focus to the most recently focused window still present and
    /// on its workspace's active output, excluding `exclude`.
    fn focus_from_mru(&mut self, exclude: Option<WindowId>) {
        self.focus_from_mru_preferring(exclude, None);
    }

    /// MRU focus restore with an optional preferred workspace. Closing a
    /// window should keep focus in the workspace it left, not jump to another
    /// monitor that happens to hold the next MRU entry. The preferred pass is
    /// tried first, then the plain MRU pass preserves the old behaviour.
    fn focus_from_mru_preferring(
        &mut self,
        exclude: Option<WindowId>,
        preferred_workspace: Option<WorkspaceId>,
    ) {
        let is_candidate = |manager: &Self, id: WindowId| {
            if Some(id) == exclude {
                return false;
            }
            let Some(w) = manager.windows.get(&id) else {
                return false;
            };
            if w.minimized {
                return false;
            }
            manager
                .outputs
                .get(&w.output)
                .map(|o| o.active_workspace == w.workspace)
                .unwrap_or(false)
        };
        let candidate = preferred_workspace
            .and_then(|workspace| {
                self.focus_history.iter().copied().find(|id| {
                    is_candidate(self, *id)
                        && self
                            .windows
                            .get(id)
                            .map(|w| w.workspace == workspace)
                            .unwrap_or(false)
                })
            })
            .or_else(|| {
                self.focus_history
                    .iter()
                    .copied()
                    .find(|id| is_candidate(self, *id))
            });
        if let Some(id) = candidate {
            self.focus_window(id);
        } else {
            self.focused = None;
            for w in self.windows.values_mut() {
                w.focused = false;
            }
        }
    }

    pub fn set_rect(&mut self, id: WindowId, rect: Rect) -> bool {
        if let Some(window) = self.windows.get_mut(&id) {
            window.rect = rect;
            self.dirty = true;
            return true;
        }
        false
    }

    /// Record that a size configure is being re-sent because the client
    /// committed a mismatched buffer. Clears `rect` so the next `apply_layout`
    /// resends the size (BUG-2026-11-21-DMABUF-IMPORT).
    /// Returns false when the retry budget is exhausted or the id is unknown.
    pub fn note_size_resend(&mut self, id: WindowId) -> bool {
        let Some(window) = self.windows.get_mut(&id) else {
            return false;
        };
        if window.size_resends >= MAX_SIZE_RESENDS {
            return false;
        }
        window.size_resends += 1;
        window.last_size_resend = Some(Instant::now());
        window.rect = Rect::default();
        self.dirty = true;
        true
    }

    /// Record the stretch needed to make a mismatched buffer fill its frame.
    pub fn set_fill_scale(&mut self, id: WindowId, scale: (f64, f64)) -> bool {
        let Some(window) = self.windows.get_mut(&id) else {
            return false;
        };
        window.fill_scale = scale;
        true
    }

    /// Reset the size-resend budget after a client commits a matching buffer.
    pub fn clear_size_resends(&mut self, id: WindowId) {
        if let Some(window) = self.windows.get_mut(&id) {
            window.size_resends = 0;
        }
    }

    pub fn set_activated_sent(&mut self, id: WindowId, sent: bool) {
        if let Some(window) = self.windows.get_mut(&id) {
            window.activated_sent = Some(sent);
            self.dirty = true;
        }
    }

    /// Record the full window mode last configured to the client (e08s04t2).
    /// Placement is part of the xdg state contract, not just presentation.
    pub fn set_mode_sent(&mut self, id: WindowId, mode: ClientMode) {
        if let Some(window) = self.windows.get_mut(&id) {
            window.mode_sent = Some(mode);
        }
    }

    pub fn set_window_input_region(&mut self, id: WindowId, region: InputRegion) -> bool {
        let Some(window) = self.windows.get_mut(&id) else {
            return false;
        };
        window.input_region = region;
        true
    }

    pub fn set_client_decorated(&mut self, id: WindowId, client_decorated: bool) {
        if let Some(window) = self.windows.get_mut(&id) {
            window.client_decorated = client_decorated;
            self.dirty = true;
        }
    }

    pub fn set_window_meta(&mut self, id: WindowId, app_id: String, title: String) -> bool {
        let (class_changed, title_changed) = {
            let Some(window) = self.windows.get_mut(&id) else {
                return false;
            };
            let class_changed = window.app_id != app_id;
            let title_changed = window.title != title;
            window.app_id = app_id;
            window.title = title;
            self.dirty = true;
            (class_changed, title_changed)
        };
        // Clients commit metadata on every frame; only changes are events.
        if title_changed {
            let title = self
                .windows
                .get(&id)
                .map(|w| w.title.clone())
                .unwrap_or_default();
            self.events.queue(
                EventKind::WindowTitle,
                self.window_state_data(id, json!({"id": id, "title": title})),
            );
        }
        if class_changed {
            let class = self
                .windows
                .get(&id)
                .map(|w| w.app_id.clone())
                .unwrap_or_default();
            self.events.queue(
                EventKind::WindowClass,
                self.window_state_data(id, json!({"id": id, "class": class})),
            );
        }
        true
    }

    // Create the workspace if missing (binding Super+N), return true if usable on `output`.
    pub fn ensure_workspace(&mut self, output: OutputId, workspace: WorkspaceId) -> bool {
        if self.workspaces.contains_key(&workspace) {
            return self
                .workspace(workspace)
                .map(|w| w.output == output)
                .unwrap_or(false);
        }
        self.add_workspace(output, workspace, workspace.to_string())
    }

    pub fn add_workspace(
        &mut self,
        output: OutputId,
        id: WorkspaceId,
        name: impl Into<String>,
    ) -> bool {
        if !self.outputs.contains_key(&output) || self.workspaces.contains_key(&id) {
            return false;
        }
        let name = name.into();
        self.events
            .queue(EventKind::WorkspaceCreated, json!({"id": id, "name": name}));
        self.workspaces.insert(
            id,
            Workspace {
                id,
                name,
                output,
                windows: Vec::new(),
                focused: None,
                preselect: None,
                master_ids: Vec::new(),
                dwindle_tree: None,
            },
        );
        true
    }

    pub fn focus_workspace(&mut self, output: OutputId, workspace: WorkspaceId) -> bool {
        let Some(target) = self.workspaces.get(&workspace) else {
            return false;
        };
        if target.output != output {
            return false;
        }
        let Some(output_state) = self.outputs.get(&output) else {
            return false;
        };
        let prev_workspace = output_state.active_workspace;
        let motion = if prev_workspace != workspace {
            let mut ws_ids: Vec<WorkspaceId> = self
                .workspaces
                .values()
                .filter(|w| w.output == output)
                .map(|w| w.id)
                .collect();
            ws_ids.sort_unstable();
            let from_idx = ws_ids
                .iter()
                .position(|&id| id == prev_workspace)
                .unwrap_or(0);
            let to_idx = ws_ids.iter().position(|&id| id == workspace).unwrap_or(0);
            let direction = anim::workspace_direction(from_idx, to_idx, ws_ids.len());
            Some(WorkspaceSwitchMotion {
                from: prev_workspace,
                to: workspace,
                direction,
                start: Instant::now(),
                duration_ms: anim::anim_config().workspace_ms,
            })
        } else {
            None
        };
        let Some(output_state) = self.outputs.get_mut(&output) else {
            return false;
        };
        output_state.active_workspace = workspace;
        if let Some(motion) = motion {
            output_state.workspace_motion = Some(motion);
        }
        self.dirty = true;
        self.events
            .queue(EventKind::WorkspaceActive, json!({"id": workspace}));
        self.clear_focus_on_output(output);
        if self.focused.is_none() {
            self.focus_from_mru(None);
        }
        self.arrange_output(output);
        true
    }

    pub fn set_wm_mode(&mut self, mode: WmMode) {
        self.wm_mode = mode;
        self.dirty = true;
    }

    pub fn set_tiling_layout(&mut self, layout: TilingLayout) {
        let Some(output_id) = self.focused_output_id() else {
            return;
        };
        if let Some(output) = self.outputs.get_mut(&output_id) {
            output.tiling_layout = layout;
            self.dirty = true;
        }
        // e32s02: leaving dwindle discards its trees; coming back rebuilds
        // lazily from window order on the next arrange.
        if layout != TilingLayout::Dwindle {
            for workspace in self.workspaces.values_mut() {
                workspace.dwindle_tree = None;
            }
        }
    }

    /// e32s02: set the dwindle split ratio (0.1..=1.9, default 1.0 even).
    /// Non-finite input is rejected; existing splits keep their shares.
    #[allow(dead_code)] // caller is the Lua surface (e32s03)
    pub fn set_dwindle_split_ratio(&mut self, ratio: f64) {
        if ratio.is_finite() {
            let ratio = ratio.clamp(0.1, 1.9);
            self.dwindle_config.default_split_ratio = ratio;
        }
    }

    /// Apply the validated Hyprland dwindle settings.
    pub fn set_dwindle_config(&mut self, config: crate::dwindle::Config) {
        if self.dwindle_config != config {
            if self.dwindle_config.permanent_direction_override && !config.permanent_direction_override {
                for workspace in self.workspaces.values_mut() { workspace.preselect = None; }
            }
            self.dwindle_config = config;
            self.dirty = true;
        }
    }

    /// e32s04: run a dwindle tree op on the focused window's parent split,
    /// then re-arrange its output. False (no-op) without a focused tree.
    fn focused_tree_op(&mut self, op: impl FnOnce(&mut DwindleTree, WindowId) -> bool) -> bool {
        let Some(id) = self.focused_id() else {
            return false;
        };
        self.dwindle_tree_op(id, op)
    }

    fn dwindle_tree_op(&mut self, id: WindowId, op: impl FnOnce(&mut DwindleTree, WindowId) -> bool) -> bool {
        let Some(window) = self.windows.get(&id) else {
            return false;
        };
        if window.mode != ClientMode::tiled() || window.minimized || !window.mapped
            || self.outputs.get(&window.output).is_none_or(|output|
                output.tiling_layout != TilingLayout::Dwindle || output.active_workspace != window.workspace)
        {
            return false;
        }
        let (workspace_id, output) = (window.workspace, window.output);
        let Some(workspace) = self.workspaces.get_mut(&workspace_id) else {
            return false;
        };
        let Some(tree) = workspace.dwindle_tree.as_mut() else {
            return false;
        };
        if !op(tree, id) {
            return false;
        }
        self.dirty = true;
        self.arrange_output(output);
        true
    }

    /// e32s05: arm the one-shot preselect on the focused window's
    /// workspace (Hyprland `layoutmsg preselect`).
    pub fn set_focused_preselect(&mut self, axis: SplitAxis) {
        self.apply_dwindle_message(crate::dwindle::Message::Preselect(Some(PreselectDir::from_axis(axis, false))));
    }

    /// e32s06: partition a workspace's tiled ids into (leaders, stack).
    /// Explicit `master_ids` filtered to the tiled set win; empty (or all
    /// stale) falls back to the implicit single leader, `tiled[0]`.
    fn master_partition(
        &self,
        workspace: &Workspace,
        tiled: &[WindowId],
    ) -> (Vec<WindowId>, Vec<WindowId>) {
        let explicit: Vec<WindowId> = workspace
            .master_ids
            .iter()
            .copied()
            .filter(|id| tiled.contains(id))
            .collect();
        let leaders = if explicit.is_empty() {
            tiled
                .first()
                .copied()
                .map(|id| vec![id])
                .unwrap_or_default()
        } else {
            explicit
        };
        let stack = tiled
            .iter()
            .copied()
            .filter(|id| !leaders.contains(id))
            .collect();
        (leaders, stack)
    }

    /// e32s06: Hyprland `addmaster` — promote the focused window (or the
    /// first stack window when focus already leads) to master. The first
    /// promotion seeds the implicit leader so single-master history is
    /// preserved. Refused when it would leave no stack window.
    pub fn add_master(&mut self) -> bool {
        let Some(focused) = self.focused_id() else {
            return false;
        };
        let Some(window) = self.windows.get(&focused) else {
            return false;
        };
        let (workspace_id, output) = (window.workspace, window.output);
        let tiled = self.arranged_tiled_ids(output);
        if !tiled.contains(&focused) {
            return false;
        }
        let Some(workspace) = self.workspaces.get(&workspace_id) else {
            return false;
        };
        let (leaders, stack) = self.master_partition(workspace, &tiled);
        if leaders.len() + 2 > tiled.len() {
            return false;
        }
        let candidate = if leaders.contains(&focused) {
            let Some(first_stack) = stack.first().copied() else {
                return false;
            };
            first_stack
        } else {
            focused
        };
        let Some(workspace) = self.workspaces.get_mut(&workspace_id) else {
            return false;
        };
        if workspace.master_ids.is_empty() {
            // Seed with the implicit leader so adding a second master
            // does not demote the historic first window.
            workspace.master_ids = leaders.clone();
        }
        if workspace.master_ids.contains(&candidate) {
            return false;
        }
        workspace.master_ids.push(candidate);
        self.dirty = true;
        self.arrange_output(output);
        true
    }

    /// e32s06: Hyprland `removemaster` — demote the focused leader (or
    /// the last leader when focus is in the stack). Refused below the
    /// implicit single leader.
    pub fn remove_master(&mut self) -> bool {
        let Some(focused) = self.focused_id() else {
            return false;
        };
        let Some(window) = self.windows.get(&focused) else {
            return false;
        };
        let (workspace_id, output) = (window.workspace, window.output);
        let tiled = self.arranged_tiled_ids(output);
        let Some(workspace) = self.workspaces.get(&workspace_id) else {
            return false;
        };
        let (leaders, _stack) = self.master_partition(workspace, &tiled);
        if leaders.len() <= 1 {
            return false;
        }
        let target = if leaders.contains(&focused) {
            focused
        } else {
            *leaders.last().unwrap()
        };
        let Some(workspace) = self.workspaces.get_mut(&workspace_id) else {
            return false;
        };
        workspace.master_ids.retain(|id| *id != target);
        self.dirty = true;
        self.arrange_output(output);
        true
    }

    /// e32s04: Hyprland `togglesplit` on the focused window.
    pub fn toggle_focused_split(&mut self) -> bool {
        // Keep the legacy keybind action compatible with e32. The parsed
        // Hyprland layout message below applies the stricter config gate.
        self.focused_tree_op(|tree, id| tree.toggle_split(id, true))
    }

    /// e32s04: Hyprland `swapsplit` on the focused window.
    pub fn swap_focused_split(&mut self) -> bool {
        self.focused_tree_op(|tree, id| tree.swap_split(id))
    }

    /// e32s04: Hyprland `splitratio` delta on the focused window's parent.
    pub fn adjust_focused_split_share(&mut self, delta: f64) -> bool {
        self.focused_tree_op(|tree, id| tree.adjust_share(id, delta))
    }

    /// Apply one Hyprland-compatible layout message to the focused dwindle
    /// tree. Parsing stays in `dwindle`; mutation and re-arrangement stay here.
    pub fn apply_dwindle_message(&mut self, message: crate::dwindle::Message) -> bool {
        match message {
            crate::dwindle::Message::Preselect(direction) => {
                let Some(id) = self.focused_id() else { return false; };
                let Some(window) = self.windows.get(&id) else { return false; };
                if window.mode != ClientMode::tiled() { return false; }
                if let Some(workspace) = self.workspaces.get_mut(&window.workspace) {
                    workspace.preselect = direction;
                    return true;
                }
                false
            }
            crate::dwindle::Message::SwapSplit => self.swap_focused_split(),
            crate::dwindle::Message::ToggleSplit => {
                let preserve = self.dwindle_config.preserve_effective();
                self.focused_tree_op(|tree, id| tree.toggle_split(id, preserve))
            }
            crate::dwindle::Message::SplitRatio(change) => {
                self.focused_tree_op(|tree, id| tree.adjust_ratio(id, change))
            }
            crate::dwindle::Message::RotateSplit(angle) => {
                self.focused_tree_op(|tree, id| tree.rotate_split(id, angle))
            }
            crate::dwindle::Message::MoveToRoot { window, unstable } => {
                let Some(id) = self.dwindle_window_selector(window.as_deref()) else { return false; };
                self.dwindle_tree_op(id, |tree, id| tree.move_to_root(id, unstable))
            }
        }
    }

    fn dwindle_window_selector(&self, selector: Option<&str>) -> Option<WindowId> {
        match selector.map(str::trim) {
            None | Some("" | "active") => self.focused_id(),
            Some(selector) => {
                if let Some(class) = selector.strip_prefix("class:") {
                    return self.windows.values().find(|w| w.app_id == class).map(|w| w.id);
                }
                if let Some(title) = selector.strip_prefix("title:") {
                    return self.windows.values().find(|w| w.title == title).map(|w| w.id);
                }
                let raw = selector.strip_prefix("id:")
                    .or_else(|| selector.strip_prefix("address:")).unwrap_or(selector);
                let id = if let Some(hex) = raw.strip_prefix("0x") {
                    u64::from_str_radix(hex, 16).ok()?
                } else { raw.parse().ok()? };
                self.windows.contains_key(&id).then_some(id)
            }
        }
    }

    pub fn toggle_pseudo(&mut self, selector: Option<&str>) -> bool {
        let Some(id) = self.dwindle_window_selector(selector) else { return false; };
        let Some(window) = self.windows.get_mut(&id) else { return false; };
        if window.mode != ClientMode::tiled() { return false; }
        window.pseudo_size = if window.pseudo_size.is_some() { None }
            else { Some((window.target_rect.width.max(1), window.target_rect.height.max(1))) };
        let output = window.output;
        self.dirty = true;
        self.arrange_output(output);
        true
    }

    /// e32s04: relative master-ratio change on the focused output
    /// (Hyprland `mfact` delta), clamped like the drag path.
    pub fn adjust_master_ratio(&mut self, delta: f64) -> bool {
        if !delta.is_finite() {
            return false;
        }
        let Some(output) = self.focused_output_id() else {
            return false;
        };
        let Some(state) = self.outputs.get_mut(&output) else {
            return false;
        };
        state.splits.master_ratio = clamp_master_ratio(state.splits.master_ratio + delta);
        self.dirty = true;
        self.arrange_output(output);
        true
    }

    /// e32s04: rotate the focused output's master orientation
    /// (Hyprland `orientationnext`/`prev`): Left→Right→Top→Bottom.
    pub fn cycle_master_orientation(&mut self, delta: i32) -> bool {
        let Some(output) = self.focused_output_id() else {
            return false;
        };
        let Some(state) = self.outputs.get(&output) else {
            return false;
        };
        const ORDER: [MasterOrientation; 4] = [
            MasterOrientation::Left,
            MasterOrientation::Right,
            MasterOrientation::Top,
            MasterOrientation::Bottom,
        ];
        let index = ORDER
            .iter()
            .position(|o| *o == state.master_orientation)
            .unwrap_or(0);
        let next = ORDER[(index as i32 + delta).rem_euclid(ORDER.len() as i32) as usize];
        self.set_master_orientation_on(output, next);
        true
    }

    /// e32s01: point the Master area at another edge. Applies immediately
    /// (arrange pass) on that output only; other outputs keep their edge.
    pub fn set_master_orientation_on(&mut self, output: OutputId, orientation: MasterOrientation) {
        let Some(state) = self.outputs.get_mut(&output) else {
            return;
        };
        state.master_orientation = orientation;
        self.dirty = true;
        self.arrange_output(output);
    }

    /// Focused-output form, mirroring `set_tiling_layout`.
    #[allow(dead_code)] // public WM API; the Lua setter (e32s03) is its caller-to-be
    pub fn set_master_orientation(&mut self, orientation: MasterOrientation) {
        if let Some(output_id) = self.focused_output_id() {
            self.set_master_orientation_on(output_id, orientation);
        }
    }

    /// e32s03: decoration sync applies one orientation to every output —
    /// the config key is global, the storage is per-output, so fan it out.
    pub fn set_master_orientation_all(&mut self, orientation: MasterOrientation) {
        let ids: Vec<OutputId> = self.outputs.keys().copied().collect();
        for id in ids {
            self.set_master_orientation_on(id, orientation);
        }
    }

    pub fn set_outer(&mut self, outer: u32) {
        self.outer = outer;
        self.dirty = true;
    }

    pub fn set_inner(&mut self, inner: u32) {
        self.inner = inner;
        self.dirty = true;
    }

    pub fn set_border_size(&mut self, size: u32) {
        self.border_size = size;
        self.dirty = true;
    }

    pub fn set_maximize_mode(&mut self, mode: MaximizeMode) {
        if self.maximize_mode != mode {
            self.maximize_mode = mode;
            self.dirty = true;
        }
    }

    pub fn maximize_mode(&self) -> MaximizeMode {
        self.maximize_mode
    }

    pub fn border_size(&self) -> u32 {
        self.border_size
    }

    pub fn set_border_colors(&mut self, focused: [u8; 4], unfocused: [u8; 4]) {
        self.border_color_focused = focused;
        self.border_color_unfocused = unfocused;
    }

    pub fn border_color_focused(&self) -> [u8; 4] {
        self.border_color_focused
    }

    pub fn border_color_unfocused(&self) -> [u8; 4] {
        self.border_color_unfocused
    }

    pub fn set_titlebar_colors(&mut self, focused: [u8; 4], unfocused: [u8; 4]) {
        self.titlebar_color_focused = focused;
        self.titlebar_color_unfocused = unfocused;
        self.dirty = true;
    }

    pub fn titlebar_color_focused(&self) -> [u8; 4] {
        self.titlebar_color_focused
    }

    pub fn titlebar_color_unfocused(&self) -> [u8; 4] {
        self.titlebar_color_unfocused
    }

    pub fn titlebar_height_for(&self, window: &Window) -> u32 {
        if window.mode.presentation == Presentation::Fullscreen {
            return 0;
        }
        self.titlebar.as_ref().map_or(self.titlebar_height, |config| {
            config.height_for(window, self.titlebar_height)
        })
    }

    // The tiler partitions full frames. Inset each client separately so
    // a window with a hidden titlebar gets every pixel of its cell.
    fn layout_titlebar_height(&self) -> u32 {
        if self.titlebar.is_some() { 0 } else { self.titlebar_height }
    }

    pub fn set_titlebar_height(&mut self, height: u32) {
        self.titlebar_height = height;
        self.dirty = true;
    }

    pub fn set_dock_height(&mut self, height: u32) {
        self.dock_height = height;
        self.dirty = true;
    }

    // The old global `dock_height()` getter retired in e09s02t5; per-output
    // reads now go through `dock_height_for_output`. It died doing what it
    // loved: returning the same number for every monitor.

    /// Update a window's client-declared window geometry offset (e08s02t6).
    /// Returns false when the window no longer exists.
    pub fn set_window_xdg_offset(&mut self, id: WindowId, offset: (i32, i32)) -> bool {
        let Some(window) = self.windows.get_mut(&id) else {
            return false;
        };
        window.xdg_offset = offset;
        true
    }

    /// Mark a window as having committed its first buffer (mapped).
    /// Returns false when the window no longer exists.
    pub fn set_window_mapped(&mut self, id: WindowId, mapped: bool) -> bool {
        let Some(window) = self.windows.get_mut(&id) else {
            return false;
        };
        let was_mapped = window.mapped;
        window.mapped = mapped;
        if mapped && !was_mapped {
            if let Some(presence) = window.presence.as_mut()
                && presence.direction == crate::anim::Presence::Opening
            {
                presence.start = Instant::now();
            }
        }
        self.dirty = true;
        true
    }

    /// Dock entries for the active workspace of the primary output: every
    /// window on that workspace, active (mapped) first then minimized
    /// (unmapped), focused window first. This is the data model frontends
    /// consume via `es.dock.entries()`.
    /// Dock entries of the focused output. The Lua `es.dock.*` bridge reads
    /// this cache, so a dock frontend follows the pointer across monitors.
    pub fn dock_entries(&self) -> Vec<DockEntry> {
        self.focused_output_id()
            .map(|id| self.dock_entries_for(id))
            .unwrap_or_default()
    }

    /// Cheap fingerprint of `dock_entries()` without cloning its strings:
    /// layout compares this before paying for a rebuild + cache lock.
    pub fn dock_entries_signature(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        let Some(output) = self.focused_output_id() else {
            0u8.hash(&mut hasher);
            return hasher.finish();
        };
        let Some(workspace) = self
            .outputs
            .get(&output)
            .and_then(|o| self.workspaces.get(&o.active_workspace))
        else {
            output.hash(&mut hasher);
            return hasher.finish();
        };
        output.hash(&mut hasher);
        workspace.id.hash(&mut hasher);
        workspace.focused.hash(&mut hasher);
        for id in &workspace.windows {
            if let Some(w) = self.windows.get(id)
                && w.output == output
            {
                id.hash(&mut hasher);
                w.app_id.hash(&mut hasher);
                w.title.hash(&mut hasher);
                w.minimized.hash(&mut hasher);
            }
        }
        hasher.finish()
    }

    pub fn dock_entries_for(&self, id: OutputId) -> Vec<DockEntry> {
        let primary = id;
        let Some(output_state) = self.outputs.get(&primary) else {
            return Vec::new();
        };
        let Some(workspace) = self.workspaces.get(&output_state.active_workspace) else {
            return Vec::new();
        };
        let focused = workspace.focused;
        let entries: Vec<DockEntry> = workspace
            .windows
            .iter()
            .filter_map(|id| self.windows.get(id).map(|w| (id, w)))
            .filter(|(_, w)| w.output == primary)
            .map(|(id, w)| DockEntry {
                id: *id,
                app_id: w.app_id.clone(),
                title: w.title.clone(),
                minimized: w.minimized,
                focused: focused == Some(*id),
            })
            .collect();
        // Stable creation order (workspace.windows order) so the focused
        // highlight MOVES between segments instead of reordering them.
        entries
    }

    /// Record where a dock frontend (the shell's bar/dock) draws this
    /// window's entry, in global coordinates. Minimize slides travel to
    /// this rect and restores leave from it, wherever the frontend sits —
    /// bottom bar, top bar, or a floating dock.
    pub fn set_dock_frontend_rect(&mut self, id: WindowId, rect: Rect) -> bool {
        if rect.width == 0 || rect.height == 0 {
            return false;
        }
        let Some(window) = self.windows.get_mut(&id) else {
            return false;
        };
        if window.dock_rect == Some(rect) {
            return false;
        }
        window.dock_rect = Some(rect);
        self.dirty = true;
        true
    }

    /// Forget every frontend-reported rect. `dock.set_frontend_rects`
    /// carries the frontend's full snapshot, so applying it first clears
    /// here: entries the frontend stopped drawing (bar hidden, dock
    /// closed) fall back to their built-in segment instead of keeping a
    /// stale rect from a dead button.
    pub fn clear_dock_frontend_rects(&mut self) {
        for window in self.windows.values_mut() {
            window.dock_rect = None;
        }
    }

    /// The rect a minimize of `id` travels to (and a restore leaves from):
    /// the frontend's reported entry rect when present, else this window's
    /// segment of the built-in dock strip — or of a virtual bottom strip
    /// when the built-in dock is off and no frontend has reported.
    pub fn dock_entry_rect(&self, id: WindowId) -> Option<Rect> {
        let window = self.windows.get(&id)?;
        if let Some(rect) = window.dock_rect {
            return Some(rect);
        }
        let output = self.outputs.get(&window.output)?;
        let workspace = self.workspaces.get(&window.workspace)?;
        let peers: Vec<WindowId> = workspace
            .windows
            .iter()
            .copied()
            .filter(|wid| {
                self.windows
                    .get(wid)
                    .is_some_and(|w| w.output == window.output)
            })
            .collect();
        let idx = peers.iter().position(|wid| *wid == id)?;
        let strip = self.dock_strip(window.output).unwrap_or(Rect {
            x: output.geometry.x,
            y: output.geometry.y + output.geometry.height as i32 - VIRTUAL_DOCK_HEIGHT as i32,
            width: output.geometry.width,
            height: VIRTUAL_DOCK_HEIGHT,
        });
        let seg_w = strip.width / (peers.len().max(1) as u32);
        Some(Rect {
            x: strip.x + (idx as u32 * seg_w) as i32,
            y: strip.y,
            width: seg_w.max(1),
            height: strip.height,
        })
    }

    #[cfg_attr(not(test), allow(dead_code))] // rules arrive via Lua config
    pub fn add_window_rule(&mut self, rule: WindowRule) {
        self.rules.push(rule);
    }

    /// Match a window's app_id against configured rules; return (workspace, mode).
    fn match_rule(&self, app_id: &str) -> (Option<WorkspaceId>, Option<ClientMode>) {
        for rule in &self.rules {
            if rule.app_id == app_id {
                return (rule.workspace, rule.mode);
            }
        }
        (None, None)
    }

    pub fn toggle_window_mode(&mut self, id: WindowId) -> bool {
        let Some(window) = self.windows.get(&id) else {
            return false;
        };
        let mode = if window.mode.placement == Placement::Tiled
            && window.mode.presentation == Presentation::Normal
        {
            ClientMode::floating()
        } else {
            ClientMode::tiled()
        };
        self.set_mode(id, mode)
    }

    /// Windows-like spawn placement: centered, cascaded. e08s01t3: the 640x480
    /// minimum is capped to the work area so tiny outputs cannot underflow the
    /// centering subtraction (or wrap into a gigantic offset in release builds).
    fn floating_target(&mut self, geometry: Rect) -> Rect {
        let width = ((geometry.width as u64 * 62 / 100).max(640) as u32).min(geometry.width.max(1));
        let height =
            ((geometry.height as u64 * 68 / 100).max(480) as u32).min(geometry.height.max(1));
        let offset = ((self.cascade_count % 6) * 28) as i32;
        self.cascade_count = self.cascade_count.wrapping_add(1);
        let x = geometry.x + (geometry.width.saturating_sub(width) / 2) as i32 + offset;
        let y = geometry.y + (geometry.height.saturating_sub(height) / 2) as i32 + offset;
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    /// Find the topmost mapped window whose client surface accepts pointer
    /// input at `pos` (global coords), respecting wl_surface input regions.
    /// Returns (window id, surface-local point in buffer/surface coords).
    /// Server-side decorations (titlebar, border) are not part of the client
    /// surface and never match here.
    pub fn surface_under(&self, pos: (f64, f64)) -> Option<(WindowId, (f64, f64))> {
        let primary = self.focused_output_id()?;
        let output_state = self.outputs.get(&primary)?;
        let workspace = self.workspaces.get(&output_state.active_workspace)?;
        let focused = workspace.focused;
        let mut ordered: Vec<WindowId> = Vec::new();
        if let Some(f) = focused {
            ordered.push(f);
        }
        for id in workspace.windows.iter().rev() {
            if focused != Some(*id) {
                ordered.push(*id);
            }
        }
        ordered.sort_by_key(|id| self.focus_rank(*id));
        for id in ordered {
            let Some(window) = self.windows.get(&id) else {
                continue;
            };
            if !window.mapped
                || window.minimized
                || window.target_rect.width == 0
                || window.target_rect.height == 0
            {
                continue;
            }
            let r = window.target_rect;
            // Hit only the client content rect; decorations live outside it.
            let inside_rect = pos.0 >= r.x as f64
                && pos.1 >= r.y as f64
                && pos.0 < r.x as f64 + r.width as f64
                && pos.1 < r.y as f64 + r.height as f64;
            if !inside_rect {
                continue;
            }
            // The surface is stretched by fill_scale to cover r, with its
            // window geometry starting at r. Invert that stretch before the
            // hit test so input regions stay in surface-local coordinates.
            let (sx, sy) = window.fill_scale;
            let local_x = (pos.0 - r.x as f64) / sx + window.xdg_offset.0 as f64;
            let local_y = (pos.1 - r.y as f64) / sy + window.xdg_offset.1 as f64;
            // Input regions are in surface-local coordinates. Default (None)
            // means the whole surface accepts input.
            if window.input_region.contains(local_x as i32, local_y as i32) {
                return Some((id, (local_x, local_y)));
            }
        }
        None
    }

    /// Highest-most mapped window of the active workspace at pos (newest first).
    /// Iterates in render order — the focused window first, then the rest
    /// newest-first — so a click on an overlap hits the topmost rendered window.
    pub fn window_at(&self, pos: (f64, f64), border_size: u32) -> Option<WindowId> {
        let primary = self.focused_output_id()?;
        let output_state = self.outputs.get(&primary)?;
        let workspace = self.workspaces.get(&output_state.active_workspace)?;
        let focused = workspace.focused;
        let mut ordered: Vec<WindowId> = Vec::new();
        if let Some(f) = focused {
            ordered.push(f);
        }
        for id in workspace.windows.iter().rev() {
            if focused != Some(*id) {
                ordered.push(*id);
            }
        }
        ordered.sort_by_key(|id| self.focus_rank(*id));
        for id in ordered {
            let Some(window) = self.windows.get(&id) else {
                continue;
            };
            if !window.mapped || window.minimized {
                continue;
            }
            // Hit test the outer frame (borders + titlebar), the same rect the
            // renderer draws and the resize-edge detector uses.
            let r = outer_frame(window.target_rect, border_size, self.titlebar_height_for(window));
            if r.width == 0 || r.height == 0 {
                continue;
            }
            let inside = pos.0 >= r.x as f64
                && pos.1 >= r.y as f64
                && pos.0 < r.x as f64 + r.width as f64
                && pos.1 < r.y as f64 + r.height as f64;

            if inside {
                return Some(id);
            }
        }
        None
    }

    /// Start a minimize or restore slide. The slide travels between the
    /// window's rect and its dock entry's rect (frontend-reported or the
    /// built-in segment), so the window shrinks into its entry wherever
    /// the dock sits; with no entry rect known it keeps the plain
    /// below-the-output slide. Alpha stays 1.0 either way.
    pub fn start_presence_slide(&mut self, id: WindowId, direction: Presence) -> bool {
        let Some(window) = self.windows.get(&id) else {
            return false;
        };
        let visual = window.visual_rect_at(Instant::now());
        let target = window.target_rect;
        let dock = self.dock_entry_rect(id);
        let Some(window) = self.windows.get_mut(&id) else {
            return false;
        };
        let mut motion = anim::PresenceMotion::new_slide(direction, Instant::now());
        if let Some(dock) = dock {
            let (from, to) = match direction {
                Presence::Closing => (visual, dock),
                Presence::Opening => (dock, target),
            };
            motion.from_rect = Some(from);
            motion.to_rect = Some(to);
        }
        window.presence = Some(motion);
        self.dirty = true;
        true
    }

    /// The render-only presence motion on one window, if any.
    #[allow(dead_code)] // queried by the e15s02 render path below
    pub fn presence(&self, id: WindowId) -> Option<anim::PresenceMotion> {
        self.windows.get(&id).and_then(|window| window.presence)
    }

    /// True while any window still has a live presence motion. Frame scheduling
    /// uses this together with `State::animations` so a fade keeps painting until
    /// it finishes, then stops.
    pub fn presence_animations_going(&self) -> bool {
        let now = Instant::now();
        self.windows.values().any(|window| {
            window
                .presence
                .is_some_and(|presence| !presence.is_done(now))
        })
    }

    /// The render-only geometry motion on one window, if any.
    #[allow(dead_code)] // read by e15s03 tests and render-only inspection
    pub fn geometry_motion(&self, id: WindowId) -> Option<anim::Animation<Rect>> {
        self.windows
            .get(&id)
            .and_then(|window| window.geometry_motion)
    }

    /// Current render-only visual rect for one window at `now`.
    #[allow(dead_code)] // read by e15s03 tests and render placement
    pub fn visual_rect_at(&self, id: WindowId, now: Instant) -> Option<Rect> {
        self.windows
            .get(&id)
            .map(|window| window.visual_rect_at(now))
    }

    /// True while any window still has a live geometry transition.
    pub fn geometry_animations_going(&self) -> bool {
        let now = Instant::now();
        self.windows.values().any(|window| {
            window
                .geometry_motion
                .is_some_and(|motion| !motion.is_done(now))
        })
    }

    /// The active workspace switch animation on `output`, if any.
    /// Continue the existing easing curve at the offset already shown under the fingers.
    pub fn resume_swipe(
        &mut self,
        output: OutputId,
        from: WorkspaceId,
        to: WorkspaceId,
        fraction: f64,
        commit: bool,
    ) {
        let Some(out) = self.outputs.get_mut(&output) else {
            return;
        };
        let (from, to, direction, progress) = if commit {
            (from, to, fraction.signum(), fraction.abs())
        } else {
            (to, from, -fraction.signum(), 1. - fraction.abs())
        };
        // `progress` is the eased position already shown under the fingers.
        // Convert it back to timeline time before backdating the animation.
        // Otherwise the release would restart from the wrong visual position.
        let timeline = anim::inverse_presence_ease(progress as f32);
        let duration_ms = anim::anim_config().workspace_ms;
        let elapsed =
            std::time::Duration::from_millis((duration_ms as f64 * timeline as f64) as u64);
        let now = Instant::now();
        out.workspace_motion = Some(WorkspaceSwitchMotion {
            from,
            to,
            direction: direction as i32,
            duration_ms,
            start: now.checked_sub(elapsed).unwrap_or(now),
        });
    }

    pub fn workspace_motion(&self, output: OutputId) -> Option<WorkspaceSwitchMotion> {
        self.outputs
            .get(&output)
            .and_then(|out| out.workspace_motion)
    }

    /// True while any output still has a live workspace switch animation.
    pub fn workspace_animations_going(&self) -> bool {
        let now = Instant::now();
        self.outputs.values().any(|out| {
            out.workspace_motion
                .is_some_and(|motion| !motion.is_done(now))
        })
    }

    pub fn bump_surface_commit_seq(&mut self, id: WindowId) {
        if let Some(window) = self.windows.get_mut(&id) {
            window.surface_commit_seq = window.surface_commit_seq.wrapping_add(1);
        }
    }

    fn set_window_rect_impl(&mut self, id: WindowId, rect: Rect, clear_animation: bool) -> bool {
        let Some(window) = self.windows.get_mut(&id) else {
            return false;
        };
        // Interactive floating moves/resizes are continuous gestures, not
        // one-shot transitions; drop any prior geometry animation so it cannot
        // pull the frame behind the pointer.
        if clear_animation {
            window.geometry_motion = None;
        }
        window.target_rect = rect;
        if window.mode == ClientMode::tiled() {
            // tiled geometry is owned by the arrangement; ignore direct moves
            return false;
        }
        if window.rect.width != rect.width || window.rect.height != rect.height {
            // force a size configure next apply_layout (width 0 sentinel)
            window.rect = Rect {
                width: 0,
                height: 0,
                ..window.rect
            };
        } else {
            window.rect = rect;
        }
        true
    }

    pub fn set_window_rect(&mut self, id: WindowId, rect: Rect) -> bool {
        self.set_window_rect_impl(id, rect, true)
    }

    /// Record a floating geometry acknowledged by the client without
    /// cancelling a render-only maximize/restore transition. The client must
    /// commit the final configured size during that transition, but the frame
    /// still needs to animate until the compositor's motion expires.
    pub fn set_client_rect(&mut self, id: WindowId, rect: Rect) -> bool {
        let now = Instant::now();
        let keep_animation = self
            .windows
            .get(&id)
            .and_then(|window| window.geometry_motion)
            .is_some_and(|motion| !motion.is_done(now));
        let changed = self.set_window_rect_impl(id, rect, !keep_animation);
        if !keep_animation {
            if let Some(window) = self.windows.get_mut(&id) {
                window.geometry_motion = None;
            }
        }
        changed
    }

    pub fn add_window(
        &mut self,
        output: OutputId,
        app_id: impl Into<String>,
        title: impl Into<String>,
    ) -> Option<WindowId> {
        let app_id_str = app_id.into();
        // Apply window rules before choosing workspace/mode.
        let (rule_ws, rule_mode) = self.match_rule(&app_id_str);
        let workspace = rule_ws
            .and_then(|ws| self.workspace(ws).map(|_| ws))
            .unwrap_or_else(|| {
                self.outputs
                    .get(&output)
                    .map(|o| o.active_workspace)
                    .unwrap_or(1)
            });
        let mode = rule_mode.unwrap_or(match self.wm_mode {
            WmMode::Tiling => ClientMode::tiled(),
            WmMode::Floating => ClientMode::floating(),
        });
        let id = self.next_window;
        self.next_window += 1;
        // Keep the existence check but drop the binding: floating placement
        // respects the work area, not the raw geometry (windows used to spawn
        // over panels like a cat on a warm keyboard).
        self.outputs.get(&output)?;
        let floating_rect = match mode {
            m if m.placement == Placement::Floating => {
                Some(self.floating_target(self.work_area_for_output(output)))
            }
            _ => None,
        };
        self.windows.insert(
            id,
            Window {
                client_decorated: false,
                id,
                app_id: app_id_str,
                title: title.into(),
                output,
                workspace,
                mode,
                mapped: true,
                minimized: false,
                focused: false,
                rect: Rect::default(),
                target_rect: floating_rect.unwrap_or_default(),
                pseudo_size: None,
                saved_rect: None,
                activated_sent: None,
                mode_sent: None,
                xdg_offset: (0, 0),
                input_region: InputRegion::default(),
                size_resends: 0,
                last_size_resend: None,
                fill_scale: (1.0, 1.0),
                // e15s02: a window exists only from its first commit, so the
                // opening transition starts with the Window itself.
                presence: Some(anim::PresenceMotion::new(Presence::Opening, Instant::now())),
                dock_rect: None,
                geometry_motion: None,
                maximize_motion: None,
                surface_commit_seq: 0,
            },
        );
        self.dirty = true;
        {
            let target = self.workspaces.get_mut(&workspace)?;
            target.windows.push(id);
        }
        // One open stage only: a later mapped commit has the same id and
        // coalesces into this frame rather than shouting twice.
        self.events.queue(
            EventKind::WindowOpen,
            self.window_state_data(id, json!({"id": id})),
        );
        self.arrange_output(output);
        self.focus_window(id);
        Some(id)
    }

    /// e13s04: additive state fields merged into every window event payload
    /// (`focused`, `mapped`, `maximized`, `fullscreen`). Computed from the
    /// live window at queue time; a vanished window reports all-false rather
    /// than inventing state. Old subscribers keep parsing — new keys only.
    pub(crate) fn window_state_data(&self, id: WindowId, mut data: Value) -> Value {
        let (focused, mapped, maximized, fullscreen) = match self.windows.get(&id) {
            Some(window) => (
                self.focused == Some(id),
                window.mapped && !window.minimized,
                window.mode.presentation == Presentation::Maximized,
                window.mode.presentation == Presentation::Fullscreen,
            ),
            None => (false, false, false, false),
        };
        if let Some(obj) = data.as_object_mut() {
            obj.insert("focused".into(), focused.into());
            obj.insert("mapped".into(), mapped.into());
            obj.insert("maximized".into(), maximized.into());
            obj.insert("fullscreen".into(), fullscreen.into());
        }
        data
    }

    pub fn remove_window(&mut self, id: WindowId) -> Option<Window> {
        // Capture the close payload before removal, while state still exists.
        let close_data = self.window_state_data(id, json!({"id": id}));
        let window = self.windows.remove(&id)?;
        self.events.queue(EventKind::WindowClose, close_data);
        self.dirty = true;
        if let Some(workspace) = self.workspaces.get_mut(&window.workspace) {
            workspace.windows.retain(|window_id| *window_id != id);
            if workspace.focused == Some(id) {
                workspace.focused = None;
            }
        }
        let removed_output = window.output;
        // BUG: the removed window was already gone from `windows`, so
        // `clear_focus_on_output` never saw it and `self.focused` stayed
        // pointing at the dead id. Closing the focused window therefore left
        // no real focus. Drop it explicitly, then restore the most recent
        // window from the same workspace (falling back to global MRU).
        if window.focused || self.focused == Some(id) {
            self.focused = None;
            self.clear_focus_on_output(removed_output);
            self.focus_from_mru_preferring(Some(id), Some(window.workspace));
        }
        self.arrange_output(removed_output);
        Some(window)
    }

    pub fn focus_window(&mut self, id: WindowId) -> bool {
        let Some(window) = self.windows.get(&id) else {
            return false;
        };
        let output = window.output;
        let workspace = window.workspace;
        if self
            .outputs
            .get(&output)
            .map(|output_state| output_state.active_workspace != workspace)
            .unwrap_or(true)
        {
            return false;
        }
        let before_output = self.focused_output_id();
        self.clear_focus_on_output(output);
        // Global focus: clear the derived mirror on every window, not only
        // those on this output (two outputs previously kept two focused flags).
        for window in self.windows.values_mut() {
            if window.id != id {
                window.focused = false;
            }
        }
        if let Some(window) = self.windows.get_mut(&id) {
            window.focused = true;
        }
        if let Some(workspace) = self.workspaces.get_mut(&workspace) {
            workspace.focused = Some(id);
        }
        self.focused = Some(id);
        self.focus_history.retain(|w| *w != id);
        self.focus_history.insert(0, id);
        self.focus_ranks = self
            .focus_history
            .iter()
            .enumerate()
            .map(|(rank, w)| (*w, rank))
            .collect();
        self.events.queue(
            EventKind::WindowActive,
            self.window_state_data(id, json!({"id": id})),
        );
        if let Some(active) = self.focused_output_id()
            && Some(active) != before_output
        {
            self.events
                .queue(EventKind::MonitorActive, json!({"id": active}));
        }
        true
    }

    pub fn move_window_to_workspace(&mut self, id: WindowId, workspace: WorkspaceId) -> bool {
        let Some(window) = self.windows.get(&id).cloned() else {
            return false;
        };
        let Some(target) = self.workspaces.get(&workspace) else {
            return false;
        };
        if target.output != window.output || window.workspace == workspace {
            return false;
        }
        if let Some(source) = self.workspaces.get_mut(&window.workspace) {
            source.windows.retain(|window_id| *window_id != id);
            if source.focused == Some(id) {
                source.focused = source.windows.last().copied();
            }
        }
        if let Some(target) = self.workspaces.get_mut(&workspace) {
            target.windows.push(id);
        } else {
            return false;
        }
        if let Some(window_state) = self.windows.get_mut(&id) {
            window_state.workspace = workspace;
            window_state.focused = false;
            // Tiled rects are arrange-owned and regrow when the target
            // workspace becomes active. A floating window owns its rect —
            // the tiler never assigns one — so zeroing it here strands the
            // window invisible and unclickable on the target workspace,
            // like confiscating a hotel key and expecting the room to rebuild itself.
            if window_state.mode.placement == Placement::Tiled {
                window_state.target_rect = Rect::default();
            }
            window_state.geometry_motion = None;
        }
        self.events.queue(
            EventKind::WindowWorkspace,
            self.window_state_data(id, json!({"id": id, "workspace": workspace})),
        );
        let moved_output = window.output;
        self.clear_focus_on_output(moved_output);
        // Keep keyboard focus alive via MRU (the moved window left the active
        // workspace, so it must not be restored).
        if self.focused.is_none() {
            self.focus_from_mru(Some(id));
        }
        self.dirty = true;
        self.arrange_output(window.output);
        true
    }

    /// Leaving fullscreen restores the window's prior placement and saved rect.
    pub fn toggle_fullscreen(&mut self, id: WindowId) -> bool {
        let Some(window) = self.windows.get_mut(&id) else {
            return false;
        };
        let mode = match window.mode {
            m if m.presentation == Presentation::Fullscreen => {
                if let Some(saved) = window.saved_rect.take() {
                    window.animate_target_rect(saved, Instant::now());
                }
                m.without_presentation()
            }
            m => {
                if window.saved_rect.is_none() {
                    window.saved_rect = Some(window.target_rect);
                }
                ClientMode::new(m.placement, Presentation::Fullscreen)
            }
        };
        self.set_mode(id, mode)
    }

    pub fn toggle_maximized(&mut self, id: WindowId) -> bool {
        let (output, mode) = {
            let Some(window) = self.windows.get(&id) else {
                return false;
            };
            (window.output, window.mode)
        };

        match mode {
            m if m.presentation == Presentation::Maximized => {
                // Restore the saved floating rect so the window returns to
                // its previous position (Windows-like maximise/unmaximise).
                let mut restored_mode = None;
                if let Some(w) = self.windows.get_mut(&id)
                    && let Some(saved) = w.saved_rect.take()
                {
                    w.mode = w.mode.without_presentation();
                    restored_mode = Some(w.mode.mode_name());
                    w.maximize_motion = Some(MaximizeMotion {
                        start: Instant::now(),
                        maximizing: false,
                        duration_ms: anim::anim_config().move_ms,
                    });
                    w.animate_target_rect(saved, Instant::now());
                    // Deliberately leave `rect` at the maximized size: it is
                    // the "already applied" marker apply_layout compares
                    // against. Setting it here makes layout think the
                    // restore is done, sends no configure, and the client
                    // stays enormous inside a shrunken frame.
                    // (BUG-2026-11-19T235000: the window kept its old suit.)
                }
                // This branch mutates mode directly instead of going
                // through set_mode, so it must queue the event itself:
                // without it, event subscribers (smart-hide bar/dock)
                // only learn about the restore on their next state poll.
                if let Some(mode_name) = restored_mode {
                    self.events.queue(
                        EventKind::WindowMode,
                        self.window_state_data(id, json!({"id": id, "mode": mode_name})),
                    );
                }
                self.dirty = true;
                self.arrange_output(output);
                true
            }
            _ => {
                // Save rect and placement before maximizing so both can be
                // restored (e09s01: presentation must not overwrite placement).
                let placement = self
                    .windows
                    .get(&id)
                    .map(|w| w.mode.placement)
                    .unwrap_or(Placement::Tiled);
                if let Some(w) = self.windows.get_mut(&id) {
                    w.saved_rect = Some(w.target_rect);
                }
                // set_mode starts the maximize motion (keybind, titlebar,
                // client request and control socket all share it).
                self.set_mode(id, ClientMode::new(placement, Presentation::Maximized))
            }
        }
    }

    /// Toggle a window's mapped state (minimize/restore).
    ///
    /// Minimizing the focused window hands focus to the most recently used
    /// other window, preferring the same workspace. Restoring a window gives
    /// it focus. Minimized windows remain reachable through Alt+Tab, which
    /// restores them on arrival.
    pub fn toggle_minimize(&mut self, id: WindowId) -> bool {
        let (output, workspace, was_focused, was_minimized) = {
            let Some(window) = self.windows.get(&id) else {
                return false;
            };
            (
                window.output,
                window.workspace,
                window.focused || self.focused == Some(id),
                window.minimized,
            )
        };

        let minimized = if let Some(window) = self.windows.get_mut(&id) {
            window.minimized = !window.minimized;
            window.minimized
        } else {
            return false;
        };
        // e15s02: minimize/restore are presence transitions, not instant
        // visibility flips. A slide, not a fade: the window drops below the
        // output and returns.
        self.start_presence_slide(
            id,
            if minimized {
                Presence::Closing
            } else {
                Presence::Opening
            },
        );

        if minimized && was_focused {
            // An invisible window must not keep the keyboard hostage.
            self.clear_focus_on_output(output);
            if let Some(ws) = self.workspaces.get_mut(&workspace) {
                ws.focused = None;
            }
            self.focus_from_mru_preferring(Some(id), Some(workspace));
        } else if !minimized && was_minimized {
            let _ = self.focus_window_anywhere(id);
        }

        let mode_name = if minimized { "minimized" } else { "normal" };
        self.events.queue(
            EventKind::WindowMode,
            self.window_state_data(id, json!({"id": id, "mode": mode_name})),
        );

        self.dirty = true;
        self.arrange_output(output);
        true
    }

    /// Focus a window, restoring it from minimized state first if needed.
    /// Left-click on a dock entry should bring a minimized window back up.
    pub fn focus_window_or_restore(&mut self, id: WindowId) -> bool {
        let Some(window) = self.windows.get(&id) else {
            return false;
        };
        let output = window.output;
        let was_minimized = window.minimized;

        // `mapped` means "the client has a buffer" and stays true while the
        // window is minimized. The explicit flag is the only restore signal.
        // BUG-2026-11-24-DOCK-RESTORE: checking `mapped` here left the window
        // hidden forever after a dock click. `mapped` was living a double life
        // and the window paid the rent.
        if was_minimized && let Some(w) = self.windows.get_mut(&id) {
            w.minimized = false;
            self.start_presence_slide(id, Presence::Opening);
        }

        self.focus_window(id);

        // If we restored a non-focused minimized window, focus_window already
        // set workspace.focused and w.focused = true. arrange_output so the
        // restored window gets a target_rect / configure.
        if was_minimized {
            self.dirty = true;
            self.arrange_output(output);
        }
        true
    }

    /// Swap two windows' slots in the same workspace.
    pub fn swap_windows(&mut self, a: WindowId, b: WindowId) -> bool {
        let (Some(first), Some(second)) = (self.windows.get(&a), self.windows.get(&b)) else {
            return false;
        };
        if a == b || first.workspace != second.workspace {
            return false;
        }
        let workspace = first.workspace;
        let output = first.output;
        let Some(state) = self.workspaces.get_mut(&workspace) else {
            return false;
        };
        let (Some(i), Some(j)) = (
            state.windows.iter().position(|id| *id == a),
            state.windows.iter().position(|id| *id == b),
        ) else {
            return false;
        };
        state.windows.swap(i, j);
        self.dirty = true;
        self.arrange_output(output);
        true
    }

    /// Swap the focused window with its neighbour in the tiling order and keep
    /// focus on the same window.
    pub fn swap_focused(&mut self, delta: i32) -> bool {
        let Some(output) = self.focused_output_id() else {
            return false;
        };
        let Some(active) = self.outputs.get(&output).map(|o| o.active_workspace) else {
            return false;
        };
        let Some(workspace) = self.workspaces.get_mut(&active) else {
            return false;
        };
        let Some(index) = workspace
            .windows
            .iter()
            .position(|id| self.windows.get(id).map(|w| w.focused).unwrap_or(false))
        else {
            return false;
        };
        let len = workspace.windows.len() as i32;
        let other = (index as i32 + delta).rem_euclid(len) as usize;
        if other == index {
            return false;
        }
        workspace.windows.swap(index, other);
        self.dirty = true;
        self.arrange_output(output);
        true
    }

    /// Switch the primary output to the next/previous workspace it owns.
    pub fn focus_workspace_relative(&mut self, delta: i32) -> Option<WorkspaceId> {
        let output = self.focused_output_id()?;
        let ids: Vec<WorkspaceId> = self
            .workspaces
            .values()
            .filter(|workspace| workspace.output == output)
            .map(|workspace| workspace.id)
            .collect();
        if ids.is_empty() {
            return None;
        }
        let active = self.outputs.get(&output)?.active_workspace;
        let index = ids.iter().position(|id| *id == active).unwrap_or(0);
        let next = (index as i32 + delta).rem_euclid(ids.len() as i32) as usize;
        let target = ids[next];
        self.focus_workspace(output, target).then_some(target)
    }

    pub fn set_mode(&mut self, id: WindowId, mode: ClientMode) -> bool {
        let Some(window) = self.windows.get_mut(&id) else {
            return false;
        };
        let changed = window.mode != mode;
        let was_maximized = window.mode.presentation == Presentation::Maximized;
        let is_maximized = mode.presentation == Presentation::Maximized;
        window.mode = mode;
        // The corner-flatten record follows the presentation itself, so every
        // entry path (keybind, titlebar, client request, control socket) gets
        // it: flatten on the way into maximize, round back on the way out, and
        // never leave a normal window with flat bottom corners. Fullscreen
        // clears it because fullscreen draws no rounded chrome at all.
        if is_maximized && !was_maximized {
            window.maximize_motion = Some(MaximizeMotion {
                start: Instant::now(),
                maximizing: true,
                duration_ms: anim::anim_config().move_ms,
            });
        } else if was_maximized && !is_maximized {
            window.maximize_motion = Some(MaximizeMotion {
                start: Instant::now(),
                maximizing: false,
                duration_ms: anim::anim_config().move_ms,
            });
        } else if !is_maximized {
            window.maximize_motion = None;
        }
        self.dirty = true;
        let output = window.output;
        self.arrange_output(output);
        if changed {
            self.events.queue(
                EventKind::WindowMode,
                self.window_state_data(id, json!({"id": id, "mode": mode.mode_name()})),
            );
        }
        true
    }

    #[allow(dead_code)] // public WM API; tests and future config surfaces use it
    /// e10s02t3: change the Master-layout split ratio for an output. The
    /// ratio is clamped into the usable range and applied on the next arrange
    /// pass. Floor (not round) to stay byte-identical with the old 3/5 split.
    pub fn set_master_ratio(&mut self, output: OutputId, ratio: f64) {
        let Some(state) = self.outputs.get_mut(&output) else {
            return;
        };
        state.splits.master_ratio = clamp_master_ratio(ratio);
        self.dirty = true;
        self.arrange_output(output);
    }

    #[allow(dead_code)] // public WM API; tests and future config surfaces use it
    /// e10s02t4: relative heights of the Master-layout stack column. An empty
    /// vector means equal heights, preserving the pre-e10 layout exactly.
    pub fn set_stack_weights(&mut self, output: OutputId, weights: Vec<f64>) {
        let Some(state) = self.outputs.get_mut(&output) else {
            return;
        };
        state.splits.stack_weights = weights;
        self.dirty = true;
        self.arrange_output(output);
    }

    #[allow(dead_code)] // public WM API; tests and future config surfaces use it
    /// e10s02t5: relative widths/heights of Equal-layout grid cells. Empty
    /// vectors mean the original equal split.
    pub fn set_equal_weights(&mut self, output: OutputId, cols: Vec<f64>, rows: Vec<f64>) {
        let Some(state) = self.outputs.get_mut(&output) else {
            return;
        };
        state.splits.col_weights = cols;
        state.splits.row_weights = rows;
        self.dirty = true;
        self.arrange_output(output);
    }

    /// e10s02t8: restore all split inputs for an output to their defaults.
    pub fn reset_tiling_splits(&mut self, output: OutputId) {
        let Some(state) = self.outputs.get_mut(&output) else {
            return;
        };
        state.splits = TilingSplits::standard();
        self.dirty = true;
        self.arrange_output(output);
    }

    /// Tiled windows on `output`'s active workspace, in arrangement order.
    fn arranged_tiled_ids(&self, output: OutputId) -> Vec<WindowId> {
        let Some(workspace_id) = self.outputs.get(&output).map(|o| o.active_workspace) else {
            return Vec::new();
        };
        let Some(workspace) = self.workspaces.get(&workspace_id) else {
            return Vec::new();
        };
        workspace
            .windows
            .iter()
            .filter_map(|id| self.windows.get(id))
            .filter(|w| {
                w.mapped
                    && !w.minimized
                    && w.mode.placement == Placement::Tiled
                    && w.mode.presentation == Presentation::Normal
            })
            .map(|w| w.id)
            .collect()
    }

    /// Arranged tiled rects for split hit-testing (e10s02t6).
    pub fn tiled_split_rects(&self, output: OutputId) -> Vec<(WindowId, Rect)> {
        self.arranged_tiled_ids(output)
            .into_iter()
            .filter_map(|id| self.windows.get(&id).map(|w| (id, w.target_rect)))
            .collect()
    }

    /// Dwindle corner resize policy is used for the Super+RMB shortcut;
    /// plain clicks continue to grab only actual seams.
    pub fn dwindle_resize_edge(&self, output: OutputId, point: (f64, f64)) -> Option<TilingSplitEdge> {
        if self.outputs.get(&output)?.tiling_layout != TilingLayout::Dwindle { return None; }
        crate::dwindle::resize_edge_at(self.dwindle_config.smart_resizing, &self.tiled_split_rects(output), point, 6.0)
    }

    pub fn move_dwindle_window(&mut self, id: WindowId, point: (f64, f64)) -> bool {
        if !point.0.is_finite() || !point.1.is_finite() { return false; }
        let Some(window) = self.windows.get(&id) else { return false; };
        if window.mode != ClientMode::tiled() || window.minimized || !window.mapped { return false; }
        let (output, workspace_id) = (window.output, window.workspace);
        if self.outputs.get(&output).is_none_or(|out|
            out.tiling_layout != TilingLayout::Dwindle || out.active_workspace != workspace_id)
        { return false; }
        let rects: BTreeMap<_, _> = self.tiled_split_rects(output).into_iter().filter(|(leaf, _)| *leaf != id).collect();
        let Some((&target, &rect)) = rects.iter().find(|(_, rect)| crate::rect_contains(**rect, point.0, point.1)) else { return false; };
        let cfg = self.dwindle_config;
        let decision = if cfg.precise_mouse_move || cfg.smart_split {
            let Some((axis, new_first)) = crate::dwindle::smart_side(rect, Some(point)) else { return false; };
            crate::dwindle::split_decision(cfg, rect, Some(point), Some(PreselectDir::from_axis(axis, new_first)))
        } else {
            crate::dwindle::split_decision(crate::dwindle::Config {
                force_split: crate::dwindle::ForceSplit::Mouse, ..cfg
            }, rect, Some(point), None)
        };
        let Some(workspace) = self.workspaces.get_mut(&workspace_id) else { return false; };
        if workspace.dwindle_tree.as_ref().is_none_or(|tree| !tree.contains(id) || !tree.contains(target)) { return false; }
        let tree = workspace.dwindle_tree.take().unwrap();
        workspace.dwindle_tree = tree.remove(id).map(|tree| tree.insert_decision(id, Some(target), decision));
        self.dirty = true;
        self.arrange_output(output);
        true
    }

    /// Inner geometry used by `arrange_output` for tiled cells.
    fn inner_rect_for_output(&self, output: OutputId) -> Option<Rect> {
        let base = self.work_area_for_output(output);
        let bp = self.border_size as i32;
        let tb_h = self.layout_titlebar_height() as i32;
        Some(Rect {
            x: base.x + self.outer as i32 + bp,
            y: base.y + self.outer as i32 + bp + tb_h,
            width: base
                .width
                .saturating_sub(2 * self.outer)
                .saturating_sub(2 * self.border_size),
            height: base
                .height
                .saturating_sub(2 * self.outer)
                .saturating_sub(self.layout_titlebar_height())
                .saturating_sub(2 * self.border_size),
        })
    }

    /// e10s02t7: move an internal split by `delta_px` pixels. Positive delta
    /// grows the first (left/above) side. Only ratio/weight inputs change; the
    /// next arrange pass rebuilds every rect, so the layout stays consistent.
    pub fn adjust_split(&mut self, output: OutputId, edge: TilingSplitEdge, delta_px: f64) -> bool {
        let Some(state) = self.outputs.get(&output).cloned() else {
            return false;
        };
        let ids = self.arranged_tiled_ids(output);
        let Some(first) = ids.iter().position(|&id| id == edge.first) else {
            return false;
        };
        let Some(second) = ids.iter().position(|&id| id == edge.second) else {
            return false;
        };
        if first == second {
            return false;
        }
        let (a, b) = match (
            self.windows.get(&edge.first),
            self.windows.get(&edge.second),
        ) {
            (Some(a), Some(b)) => (a.target_rect, b.target_rect),
            _ => return false,
        };
        let Some(inner) = self.inner_rect_for_output(output) else {
            return false;
        };
        if state.tiling_layout == TilingLayout::Dwindle {
            let gaps = (self.inner, self.inner.saturating_add(self.layout_titlebar_height()));
            let Some(tree) = self.workspaces.get_mut(&state.active_workspace).and_then(|ws| ws.dwindle_tree.as_mut()) else { return false; };
            if !tree.resize_boundary(edge, inner, gaps, delta_px) { return false; }
            self.dirty = true;
            self.arrange_output(output);
            return true;
        }
        let gap_v = self.inner as i32 + self.layout_titlebar_height() as i32;
        let total_px = match edge.axis {
            SplitAxis::Vertical => a.width as f64 + b.width as f64 + self.inner as f64,
            SplitAxis::Horizontal => a.height as f64 + b.height as f64 + gap_v.max(0) as f64,
        };
        if !total_px.is_finite() || total_px <= 0.0 || !delta_px.is_finite() {
            return false;
        }
        let share = delta_px / total_px;

        // e32s01t4/e32s06: the master/stack boundary separates the leader
        // set from the stack in every orientation; which geographic side
        // the masters sit on decides the sign (dragging right grows a
        // left master, shrinks a right one). Leader↔leader edges refuse.
        let (leaders, stack_ids) = self
            .workspaces
            .get(&state.active_workspace)
            .map(|ws| self.master_partition(ws, &ids))
            .unwrap_or_default();
        let first_leader = leaders.contains(&edge.first);
        let second_leader = leaders.contains(&edge.second);
        let master_boundary = first_leader != second_leader;
        let stack_pair = stack_ids
            .iter()
            .position(|id| *id == edge.first)
            .zip(stack_ids.iter().position(|id| *id == edge.second));
        let update = |splits: &mut TilingSplits| match (state.tiling_layout, edge.axis) {
            (TilingLayout::Master, _) if master_boundary => {
                let master_first = matches!(
                    state.master_orientation,
                    MasterOrientation::Left | MasterOrientation::Top
                );
                let signed = if master_first { share } else { -share };
                splits.master_ratio = clamp_master_ratio(splits.master_ratio + signed);
                true
            }
            (TilingLayout::Master, _) if let Some((stack_first, stack_second)) = stack_pair => {
                let n = stack_ids.len();
                let mut weights = if splits.stack_weights.len() >= n {
                    splits.stack_weights.clone()
                } else {
                    vec![1.0; n]
                };
                if !shift_pair(&mut weights, stack_first, stack_second, share) {
                    return false;
                }
                splits.stack_weights = weights;
                true
            }
            (TilingLayout::Equal, SplitAxis::Vertical) => {
                let (_, cols) = grid_for(ids.len(), inner);
                if cols == 0 || first / cols != second / cols {
                    return false;
                }
                let mut weights = if splits.col_weights.len() >= cols {
                    splits.col_weights.clone()
                } else {
                    vec![1.0; cols]
                };
                if !shift_pair(&mut weights, first % cols, second % cols, share) {
                    return false;
                }
                splits.col_weights = weights;
                true
            }
            (TilingLayout::Equal, SplitAxis::Horizontal) => {
                let (_, cols) = grid_for(ids.len(), inner);
                if cols == 0 || first % cols != second % cols {
                    return false;
                }
                let rows = ids.len().div_ceil(cols);
                let mut weights = if splits.row_weights.len() >= rows {
                    splits.row_weights.clone()
                } else {
                    vec![1.0; rows]
                };
                if !shift_pair(&mut weights, first / cols, second / cols, share) {
                    return false;
                }
                splits.row_weights = weights;
                true
            }
            _ => false,
        };
        let Some(splits) = self.outputs.get_mut(&output).map(|o| &mut o.splits) else {
            return false;
        };
        if !update(splits) {
            return false;
        }
        self.dirty = true;
        self.arrange_output(output);
        true
    }

    /// Arrange several outputs in one pass. `arrange_output` consumes the
    /// global dirty flag, so each output gets a fresh mark — otherwise the
    /// second monitor quietly keeps last season's geometry.
    pub fn arrange_outputs(&mut self, outputs: impl IntoIterator<Item = OutputId>) {
        for output in outputs {
            self.dirty = true;
            self.arrange_output(output);
        }
    }

    pub fn arrange_output(&mut self, output: OutputId) {
        if !self.dirty {
            return;
        }
        self.dirty = false;
        let Some(output_state) = self.outputs.get(&output).cloned() else {
            return;
        };
        let Some(workspace) = self.workspaces.get(&output_state.active_workspace).cloned() else {
            return;
        };
        let fullscreen = workspace
            .windows
            .iter()
            .filter_map(|id| self.windows.get(id))
            .find(|window| window.mode.presentation == Presentation::Fullscreen)
            .map(|window| window.id);
        let maximized: Vec<_> = workspace
            .windows
            .iter()
            .filter_map(|id| self.windows.get(id))
            .filter(|window| window.mode.presentation == Presentation::Maximized)
            .map(|window| window.id)
            .collect();
        if fullscreen.is_some() || !maximized.is_empty() {
            // Fullscreen takes the entire output. A maximized window depends
            // on the configured maximize mode: `Edge` ignores outer/inner gaps
            // and this window's border and fills the work area edge-to-edge;
            // `Default` keeps the normal decoration rules (gap + border), the
            // same geometry it had before the edge mode existed. The titlebar
            // still occupies the top strip inside the work area either way.
            let rect = if fullscreen.is_some() {
                output_state.geometry
            } else {
                let base = self.work_area_for_output(output);
                let tb_h = self.layout_titlebar_height() as i32;
                match self.maximize_mode {
                    MaximizeMode::Edge => Rect {
                        x: base.x,
                        y: base.y + tb_h,
                        width: base.width,
                        height: base.height.saturating_sub(tb_h as u32),
                    },
                    MaximizeMode::Default => {
                        let bp = self.border_size as i32;
                        Rect {
                            x: base.x + self.outer as i32 + bp,
                            y: base.y + self.outer as i32 + bp + tb_h,
                            width: base
                                .width
                                .saturating_sub(2 * self.outer)
                                .saturating_sub(2 * bp as u32),
                            height: base
                                .height
                                .saturating_sub(2 * self.outer)
                                .saturating_sub(tb_h as u32)
                                .saturating_sub(2 * bp as u32),
                        }
                    }
                }
            };
            if let Some(id) = fullscreen {
                self.set_target_rect(id, rect);
            } else {
                for id in maximized {
                    self.set_target_rect(id, rect);
                }
            }
            return;
        }
        let tiled: Vec<_> = workspace
            .windows
            .iter()
            .filter_map(|id| self.windows.get(id))
            .filter(|window| {
                window.mapped
                    && !window.minimized
                    && window.mode.placement == Placement::Tiled
                    && window.mode.presentation == Presentation::Normal
            })
            .map(|window| window.id)
            .collect();

        if tiled.is_empty() {
            return;
        }
        let outer = self.outer;
        let inner_gap = self.inner;
        // when set, otherwise fall back to the full output geometry.
        let base = self.work_area_for_output(output);
        // Inner geometry inset by gap on all sides so gaps/borders show.
        // Also account for the titlebar+borders: the window frame is drawn
        // extending titlebar_height+border ABOVE target_rect.y, so without
        // this inset the frame overlaps top panels (waybar) — same accounting
        // the maximized path uses.
        let bp = self.border_size as i32;
        let tb_h = self.layout_titlebar_height() as i32;
        let inner = Rect {
            x: base.x + outer as i32 + bp,
            y: base.y + outer as i32 + bp + tb_h,
            width: base
                .width
                .saturating_sub(2 * outer)
                .saturating_sub(2 * bp as u32),
            height: base
                .height
                .saturating_sub(2 * outer)
                .saturating_sub(tb_h as u32)
                .saturating_sub(2 * bp as u32),
        };
        match output_state.tiling_layout {
            TilingLayout::Master => {
                // e32s01: the same partition in four orientations. Left is
                // the historic byte-for-byte path; the other three are its
                // transpose/mirror, because a master in the middle of
                // nowhere helps nobody (center is a follow-up).
                let ratio = output_state.splits.master_ratio;
                // e32s06: leaders share the master area; everyone else stacks.
                // Write back only the filtered *explicit* list: persisting
                // the implicit [tiled[0]] fallback would freeze leadership
                // against Vec-order swaps (swap_focused exchanges slots).
                let (leaders, stack_vec) = self.master_partition(&workspace, &tiled);
                let stack: &[WindowId] = &stack_vec;
                let explicit: Vec<WindowId> = workspace
                    .master_ids
                    .iter()
                    .copied()
                    .filter(|id| tiled.contains(id))
                    .collect();
                if let Some(ws) = self.workspaces.get_mut(&output_state.active_workspace) {
                    ws.master_ids = explicit;
                }
                match output_state.master_orientation {
                    MasterOrientation::Left | MasterOrientation::Right => {
                        let master_width = if tiled.len() == 1 {
                            inner.width
                        } else {
                            ((inner.width as f64 * ratio).floor() as u64) as u32
                        };
                        let master_x = match output_state.master_orientation {
                            MasterOrientation::Right if tiled.len() > 1 => {
                                inner.x + inner.width as i32 - master_width as i32
                            }
                            _ => inner.x,
                        };
                        // Leaders split the column height equally (the
                        // single-leader case is the historic full height).
                        let leader_gap = inner_gap as i32 + tb_h;
                        let leader_cell_h = (inner.height as i32
                            - leader_gap * (leaders.len() - 1) as i32)
                            / leaders.len() as i32;
                        let mut leader_top = inner.y;
                        for id in &leaders {
                            self.set_target_rect(
                                *id,
                                Rect {
                                    x: master_x,
                                    y: leader_top,
                                    width: master_width,
                                    height: leader_cell_h as u32,
                                },
                            );
                            leader_top += leader_cell_h + leader_gap;
                        }
                        // floating windows keep their own geometry; the tiler ignores them
                        // Inner gap only between master column and stack column.
                        // Stack windows fill the remaining height without gaps between them.
                        if !stack.is_empty() {
                            let stack_x = if master_x == inner.x {
                                inner.x + master_width as i32 + inner_gap as i32
                            } else {
                                inner.x
                            };
                            let stack_w = inner
                                .width
                                .saturating_sub(master_width)
                                .saturating_sub(inner_gap);
                            // Inner gap between each stack window (vertical), including
                            // titlebar height so a lower window's titlebar doesn't
                            // overlap the window above it.
                            let gap_v = inner_gap as i32 + tb_h;
                            let heights = if output_state.splits.stack_weights.is_empty() {
                                // Keep the pre-e10 integer-division layout byte-for-byte:
                                // it drops the remainder instead of handing it out.
                                let cell_h = (inner.height as i32
                                    - gap_v * (stack.len() - 1) as i32)
                                    / stack.len() as i32;
                                vec![cell_h as u32; stack.len()]
                            } else {
                                weighted_split(
                                    inner.height,
                                    gap_v.max(0) as u32,
                                    &output_state.splits.stack_weights,
                                    MIN_SPLIT_SHARE,
                                )
                            };
                            let mut top = inner.y;
                            for (id, height) in stack.iter().zip(heights) {
                                self.set_target_rect(
                                    *id,
                                    Rect {
                                        x: stack_x,
                                        y: top,
                                        width: stack_w,
                                        height,
                                    },
                                );
                                top += height as i32 + gap_v;
                            }
                        }
                    }
                    MasterOrientation::Top | MasterOrientation::Bottom => {
                        let master_height = if tiled.len() == 1 {
                            inner.height
                        } else {
                            ((inner.height as f64 * ratio).floor() as u64) as u32
                        };
                        let master_y = match output_state.master_orientation {
                            MasterOrientation::Bottom if tiled.len() > 1 => {
                                inner.y + inner.height as i32 - master_height as i32
                            }
                            _ => inner.y,
                        };
                        // Leaders split the row width equally.
                        let leader_gap = inner_gap as i32;
                        let leader_cell_w = (inner.width as i32
                            - leader_gap * (leaders.len() - 1) as i32)
                            / leaders.len() as i32;
                        let mut leader_left = inner.x;
                        for id in &leaders {
                            self.set_target_rect(
                                *id,
                                Rect {
                                    x: leader_left,
                                    y: master_y,
                                    width: leader_cell_w as u32,
                                    height: master_height,
                                },
                            );
                            leader_left += leader_cell_w + leader_gap;
                        }
                        if !stack.is_empty() {
                            let stack_y = if master_y == inner.y {
                                inner.y + master_height as i32 + inner_gap as i32
                            } else {
                                inner.y
                            };
                            let stack_h = inner
                                .height
                                .saturating_sub(master_height)
                                .saturating_sub(inner_gap);
                            // Horizontal stack: neighbours share the row, so
                            // the between-stack gap is plain inner_gap (the
                            // titlebar inset already lives inside inner.y).
                            let gap_h = inner_gap as i32;
                            let widths = if output_state.splits.stack_weights.is_empty() {
                                let cell_w = (inner.width as i32
                                    - gap_h * (stack.len() - 1) as i32)
                                    / stack.len() as i32;
                                vec![cell_w as u32; stack.len()]
                            } else {
                                weighted_split(
                                    inner.width,
                                    gap_h.max(0) as u32,
                                    &output_state.splits.stack_weights,
                                    MIN_SPLIT_SHARE,
                                )
                            };
                            let mut left = inner.x;
                            for (id, width) in stack.iter().zip(widths) {
                                self.set_target_rect(
                                    *id,
                                    Rect {
                                        x: left,
                                        y: stack_y,
                                        width,
                                        height: stack_h,
                                    },
                                );
                                left += width as i32 + gap_h;
                            }
                        }
                    }
                }
            }
            TilingLayout::Dwindle => {
                // e32s02: reconcile the workspace tree with the arranged
                // tiled set, then walk it. Reconciling here (instead of at
                // every add/remove/move call site) means the tree can never
                // drift from reality: float toggles, closes and cross-
                // workspace moves all converge on the next arrange pass.
                let workspace_id = output_state.active_workspace;
                let focused = self
                    .workspaces
                    .get(&workspace_id)
                    .and_then(|workspace| workspace.focused);
                let mut rects: std::collections::BTreeMap<WindowId, Rect> = tiled
                    .iter()
                    .filter_map(|id| self.windows.get(id).map(|w| (*id, w.target_rect)))
                    .collect();
                // e32s05: preselect is read once here and cleared below —
                // dibs expire after a single split, by design.
                let mut preselect = self
                    .workspaces
                    .get(&workspace_id)
                    .and_then(|workspace| workspace.preselect);
                let mut tree = self
                    .workspaces
                    .get_mut(&workspace_id)
                    .and_then(|workspace| workspace.dwindle_tree.take());
                if let Some(existing) = tree.take() {
                    // Drop leaves that left the tiled set (closed/floated/moved).
                    let mut kept = Some(existing);
                    let stale: Vec<WindowId> = kept
                        .as_ref()
                        .map(|tree| tree.leaves())
                        .unwrap_or_default()
                        .into_iter()
                        .filter(|id| !tiled.contains(id))
                        .collect();
                    for id in stale {
                        kept = kept.and_then(|tree| tree.remove(id));
                    }
                    tree = kept;
                }
                for id in &tiled {
                    if tree.as_ref().is_some_and(|tree| tree.contains(*id)) {
                        continue;
                    }
                    // Refresh provisional rects so the aspect choice for the
                    // next split uses current geometry, not last arrange's.
                    if let Some(current) = &mut tree {
                        let mut provisional = Vec::new();
                        crate::dwindle::arrange(current, inner, 0, 0, self.dwindle_config, &mut provisional);
                        rects.extend(provisional);
                    }
                    let Some(existing) = tree.take() else {
                        tree = Some(DwindleTree::Leaf(*id));
                        continue; // A leaf is not a split: preselect keeps its ticket.
                    };
                    let target = if self.dwindle_config.use_active_for_splits {
                        focused.filter(|id| existing.contains(*id))
                    } else { None }
                    .or_else(|| self.pointer_location.and_then(|point| existing.closest_leaf(&rects, point)))
                    .unwrap_or_else(|| existing.last_leaf());
                    let split_rect = rects
                        .get(&target)
                        .copied()
                        .filter(|rect| rect.width > 0 && rect.height > 0)
                        .unwrap_or(inner);
                    let decision = crate::dwindle::split_decision(
                        self.dwindle_config,
                        split_rect,
                        self.pointer_location,
                        preselect,
                    );
                    if decision.preselect_consumed {
                        preselect = None;
                    }
                    tree = Some(existing.insert_decision(*id, Some(target), decision));
                }
                let mut assigned = Vec::new();
                if let Some(current) = &mut tree {
                    let gap_v = inner_gap + tb_h as u32;
                    crate::dwindle::arrange(
                        current,
                        inner,
                        inner_gap,
                        gap_v,
                        self.dwindle_config,
                        &mut assigned,
                    );
                }
                if let Some(workspace) = self.workspaces.get_mut(&workspace_id) {
                    workspace.dwindle_tree = tree;
                    workspace.preselect = preselect;
                }
                for (id, rect) in assigned {
                    self.set_target_rect(id, rect);
                }
            }
            TilingLayout::Equal => {
                // Equal arranges windows in equal-sized cells with inner gaps
                // between all cells. Floating windows keep their own geometry;
                // the tiler ignores them.
                let n = tiled.len();
                if n == 1 {
                    self.set_target_rect(tiled[0], inner);
                } else {
                    let mut assigned: Vec<(WindowId, Rect)> = Vec::new();
                    equal_split(
                        &mut assigned,
                        &tiled,
                        inner,
                        inner_gap,
                        tb_h as u32,
                        if output_state.splits.col_weights.is_empty() {
                            None
                        } else {
                            Some(&output_state.splits.col_weights)
                        },
                        if output_state.splits.row_weights.is_empty() {
                            None
                        } else {
                            Some(&output_state.splits.row_weights)
                        },
                    );
                    for (id, rect) in assigned {
                        self.set_target_rect(id, rect);
                    }
                }
            }
        }
    }

    /// Move focus to the next/previous window of the active workspace.
    /// e32s07: move focus in `dir` (Hyprland `movefocus`).
    ///
    /// Scoring follows Hyprland's `WindowQuery::inDirection` bbox method:
    /// a candidate must be adjacent along the movement axis (touching
    /// within 2px, or overlapping by at most half of the smaller window,
    /// never fully containing the current one) and share more than one
    /// pixel on the orthogonal axis. The winner is the largest orthogonal
    /// intersection, first in window order on ties.
    ///
    /// Deviation by operator decision (2026-12-19): at an edge the focus
    /// *wraps* to the far side instead of dead-ending, so every arrow
    /// always moves somewhere.
    pub fn focus_direction(&mut self, dir: Direction) -> bool {
        let Some(current_id) = self.focused else {
            return false;
        };
        let Some(output) = self.windows.get(&current_id).map(|w| w.output) else {
            return false;
        };
        // Rects must reflect the current layout, not last season's.
        self.dirty = true;
        self.arrange_output(output);
        let Some(current) = self.windows.get(&current_id).map(|w| w.target_rect) else {
            return false;
        };
        if current.width == 0 || current.height == 0 {
            return false;
        }
        let cur_right = current.x + current.width as i32;
        let cur_bottom = current.y + current.height as i32;

        // Hyprland isAdjacent: `a` is the near side of the searched-from box,
        // `b` the far side of the candidate along the movement axis.
        fn adjacent(a_min: i32, a_max: i32, b_min: i32, b_max: i32) -> bool {
            const STICK: i32 = 2;
            const MAX_OVERLAP_RATIO: f64 = 0.5;
            let delta = a_min - b_max;
            if delta.abs() < STICK {
                return true;
            }
            if delta >= STICK {
                // Candidate is fully beyond with a gap: still adjacent as
                // long as it is on the correct side (gaps must not orphan).
                return true;
            }
            // Overlapping: reject full containment, cap at half the smaller.
            let overlap = -delta;
            let size_a = a_max - a_min;
            let size_b = b_max - b_min;
            if (b_min <= a_min && b_max >= a_max) || (a_min <= b_min && a_max >= b_max) {
                return false;
            }
            (overlap as f64) <= (size_a.min(size_b) as f64) * MAX_OVERLAP_RATIO
        }

        let mut best: Option<(i32, WindowId)> = None;
        for id in self.arranged_tiled_ids(output) {
            if id == current_id {
                continue;
            }
            let Some(rect) = self.windows.get(&id).map(|w| w.target_rect) else {
                continue;
            };
            if rect.width == 0 || rect.height == 0 {
                continue;
            }
            let right = rect.x + rect.width as i32;
            let bottom = rect.y + rect.height as i32;
            // Argument roles match Hyprland: `a` is the near side of the
            // box being searched from, `b` the far side of the candidate.
            let (is_adjacent, intersect) = match dir {
                Direction::Right => (
                    adjacent(rect.x, right, current.x, cur_right),
                    cur_bottom.min(bottom) - current.y.max(rect.y),
                ),
                Direction::Left => (
                    adjacent(current.x, cur_right, rect.x, right),
                    cur_bottom.min(bottom) - current.y.max(rect.y),
                ),
                Direction::Down => (
                    adjacent(rect.y, bottom, current.y, cur_bottom),
                    cur_right.min(right) - current.x.max(rect.x),
                ),
                Direction::Up => (
                    adjacent(current.y, cur_bottom, rect.y, bottom),
                    cur_right.min(right) - current.x.max(rect.x),
                ),
            };
            if !is_adjacent || intersect <= 1 {
                continue;
            }
            if best.is_none_or(|(best_intersect, _)| intersect > best_intersect) {
                best = Some((intersect, id));
            }
        }

        // Wrap: nothing ahead, so take the far side along the direction,
        // preferring candidates that still line up on the orthogonal axis.
        let target = match best {
            Some((_, id)) => id,
            None => {
                let mut wrapped: Option<(i32, i32, WindowId)> = None;
                for id in self.arranged_tiled_ids(output) {
                    if id == current_id {
                        continue;
                    }
                    let Some(rect) = self.windows.get(&id).map(|w| w.target_rect) else {
                        continue;
                    };
                    if rect.width == 0 || rect.height == 0 {
                        continue;
                    }
                    let right = rect.x + rect.width as i32;
                    let bottom = rect.y + rect.height as i32;
                    let (far, intersect) = match dir {
                        Direction::Up => (bottom, cur_right.min(right) - current.x.max(rect.x)),
                        Direction::Down => (-rect.y, cur_right.min(right) - current.x.max(rect.x)),
                        Direction::Left => (right, cur_bottom.min(bottom) - current.y.max(rect.y)),
                        Direction::Right => {
                            (-rect.x, cur_bottom.min(bottom) - current.y.max(rect.y))
                        }
                    };
                    let better = match wrapped {
                        None => true,
                        Some((far_best, intersect_best, _)) => {
                            (far, intersect) > (far_best, intersect_best)
                        }
                    };
                    if better {
                        wrapped = Some((far, intersect, id));
                    }
                }
                match wrapped {
                    Some((_, _, id)) => id,
                    None => return false,
                }
            }
        };
        self.focus_window(target)
    }

    pub fn cycle_focus(&mut self, delta: i32) -> bool {
        self.cycle_focus_scoped(delta, FocusCycleScope::Workspace)
    }

    /// Move focus to the next/previous window in `scope`. Workspace scope is
    /// the classic `cycle_focus`; global scope walks every workspace and
    /// output, activating a workspace before focusing a window that lives on
    /// it. Minimized windows are candidates and are restored on arrival;
    /// unmapped windows are not (no buffer or closing).
    pub fn end_alt_tab(&mut self) {
        self.alt_order.clear();
        self.alt_scope = None;
        self.alt_origin = None;
    }

    /// Return the stable candidate snapshot used by the frontend Alt-Tab
    /// preview. The scope is part of the snapshot identity so a config reload
    /// cannot leave a global preview masquerading as a workspace preview.
    pub fn alt_tab_entries(&mut self, scope: FocusCycleScope) -> Vec<WindowId> {
        self.prepare_alt_tab(scope);
        self.alt_order.clone()
    }

    fn prepare_alt_tab(&mut self, scope: FocusCycleScope) {
        if !self.alt_order.is_empty() && self.alt_scope == Some(scope) {
            self.alt_order
                .retain(|id| self.windows.get(id).is_some_and(|w| w.mapped));
            return;
        }
        self.alt_order.clear();
        self.alt_scope = Some(scope);
        self.alt_origin = self.focused;
        // Give the preview a passport: workspace mode stays local, global mode
        // gets to visit every monitor without sneaking through customs.
        let output = self.focused_output_id();
        let eligible = |manager: &Self, id: WindowId| {
            manager.windows.get(&id).is_some_and(|w| {
                w.mapped
                    && (scope == FocusCycleScope::Global
                        || (Some(w.output) == output
                            && manager
                                .outputs
                                .get(&w.output)
                                .is_some_and(|o| o.active_workspace == w.workspace)))
            })
        };
        self.alt_order = self
            .focus_history
            .iter()
            .copied()
            .filter(|id| eligible(self, *id))
            .collect();
        for id in self.windows.keys().copied().collect::<Vec<_>>() {
            if !self.alt_order.contains(&id) && eligible(self, id) {
                self.alt_order.push(id);
            }
        }
    }

    /// The current selected item for a frontend switcher. Native Alt-Tab
    /// selects by focusing, so the focused id is the single source of truth.
    pub fn alt_tab_selected(&self) -> Option<WindowId> {
        self.focused
    }

    /// Cancel a frontend switcher and return focus to the window that was
    /// selected when the snapshot began.
    pub fn cancel_alt_tab(&mut self) -> Option<WindowId> {
        let origin = self.alt_origin;
        if let Some(id) = origin {
            let _ = self.focus_window_anywhere(id);
        }
        self.end_alt_tab();
        origin
    }

    /// Windows-style Alt+Tab: snapshot the MRU order when Alt goes down and
    /// walk that fixed list until Alt is released (`end_alt_tab`). Focusing
    /// each stop updates the live MRU history, but must not reshuffle the
    /// in-progress traversal.
    pub fn alt_tab(&mut self, delta: i32, scope: FocusCycleScope) -> bool {
        self.prepare_alt_tab(scope);
        if self.alt_order.is_empty() {
            return false;
        }
        let index = self
            .alt_order
            .iter()
            .position(|id| Some(*id) == self.focused)
            .unwrap_or(0);
        let next = (index as i32 + delta).rem_euclid(self.alt_order.len() as i32) as usize;
        self.focus_window_anywhere(self.alt_order[next])
    }

    pub fn cycle_focus_scoped(&mut self, delta: i32, scope: FocusCycleScope) -> bool {
        let candidates: Vec<WindowId> = match scope {
            FocusCycleScope::Workspace => {
                let Some(output) = self.focused_output_id() else {
                    return false;
                };
                let Some(active) = self.outputs.get(&output).map(|o| o.active_workspace) else {
                    return false;
                };
                let Some(workspace) = self.workspaces.get(&active) else {
                    return false;
                };
                workspace.windows.to_vec()
            }
            FocusCycleScope::Global => self
                .workspaces
                .values()
                .flat_map(|workspace| workspace.windows.iter().copied())
                .collect(),
        };
        // Minimized windows stay in the cycle: Alt+Tab is how Windows brings
        // them back. Unmapped windows have no buffer (or are closing), so they
        // are the only ones skipped.
        let windows: Vec<WindowId> = candidates
            .into_iter()
            .filter(|id| self.windows.get(id).map(|w| w.mapped).unwrap_or(false))
            .collect();
        if windows.is_empty() {
            return false;
        }
        let current = windows
            .iter()
            .position(|id| self.windows.get(id).map(|w| w.focused).unwrap_or(false));
        let next = match current {
            Some(index) => (index as i32 + delta).rem_euclid(windows.len() as i32) as usize,
            None => 0,
        };
        let id = windows[next];
        match scope {
            FocusCycleScope::Workspace => self.focus_window_or_restore(id),
            FocusCycleScope::Global => self.focus_window_anywhere(id),
        }
    }

    /// Focus a window that may live on a non-active workspace. The workspace
    /// is activated first (with its normal slide), then the window receives
    /// focus, restoring it first when it was minimized. No extra configure,
    /// event or wire field is invented.
    pub fn focus_window_anywhere(&mut self, id: WindowId) -> bool {
        let Some((output, workspace)) = self.windows.get(&id).map(|w| (w.output, w.workspace))
        else {
            return false;
        };
        let needs_switch = self
            .outputs
            .get(&output)
            .map(|o| o.active_workspace != workspace)
            .unwrap_or(true);
        if needs_switch && !self.focus_workspace(output, workspace) {
            return false;
        }
        self.focus_window_or_restore(id)
    }

    fn first_workspace_for_new_output(&mut self, output: OutputId) -> WorkspaceId {
        let mut id = 1;
        while self.workspaces.contains_key(&id) {
            id += 1;
        }
        self.workspaces.insert(
            id,
            Workspace {
                id,
                name: id.to_string(),
                output,
                windows: Vec::new(),
                focused: None,
                preselect: None,
                master_ids: Vec::new(),
                dwindle_tree: None,
            },
        );
        id
    }

    fn set_target_rect(&mut self, id: WindowId, mut target: Rect) {
        if let Some(config) = &self.titlebar && let Some(window) = self.windows.get(&id) {
            let inset = config.height_for(window, self.titlebar_height).min(target.height.saturating_sub(1));
            target.y += inset as i32;
            target.height -= inset;
        }
        if let Some(window) = self.windows.get_mut(&id) {
            if window.mode == ClientMode::tiled()
                && let Some(size) = window.pseudo_size
            {
                target = crate::dwindle::pseudo_rect(target, size);
            }
            window.animate_target_rect(target, Instant::now());
            // rect stays zero until apply_layout confirms; the client drives buffer size
        }
    }

    fn clear_focus_on_output(&mut self, output: OutputId) {
        for window in self.windows.values_mut().filter(|w| w.output == output) {
            if self.focused == Some(window.id) {
                self.focused = None;
            }
            window.focused = false;
        }
    }
}

/// Border width and bottom-corner radius the renderer should use for a window.
/// `Edge` maximize hides the border and flattens the bottom pair (animated via
/// `bottom_scale`); `Default` keeps both exactly as configured, so a maximized
/// window looks like any other decorated window.
pub fn maximized_decoration(
    mode: MaximizeMode,
    maximized: bool,
    border_size: u32,
    corner_radius: u32,
    bottom_scale: f32,
) -> (u32, u32) {
    if !maximized || mode == MaximizeMode::Default {
        return (border_size, corner_radius);
    }
    let scale = if bottom_scale.is_finite() {
        bottom_scale.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let radius = (corner_radius as f32 * scale).round() as u32;
    (0, radius.min(corner_radius))
}

/// Equal tiling layout: divides the rect into N equal-sized cells with gaps
/// between them. Each window gets the same width and height. Cells are arranged
/// in a grid that minimizes empty space and keeps cells as square as possible.
/// All windows receive identical rects — no master window, no shrinking.
/// `gap` is the inner gap in pixels between adjacent cells.
/// `titlebar_height` is added to vertical gaps between rows so that a lower
/// window's titlebar (which extends upward from its target_rect) never overlaps
/// the window above it.
pub fn equal_split(
    assigned: &mut Vec<(WindowId, Rect)>,
    window_ids: &[WindowId],
    rect: Rect,
    gap: u32,
    titlebar_height: u32,
    col_weights: Option<&[f64]>,
    row_weights: Option<&[f64]>,
) {
    let n = window_ids.len();
    if n == 0 {
        return;
    }
    if n == 1 {
        assigned.push((window_ids[0], rect));
        return;
    }
    // Same grid choice as adjust_split, so dragging a boundary never changes
    // which column/row it belongs to.
    let (best_rows, best_cols) = grid_for(n, rect);
    // Vertical gap between rows must accommodate titlebars: a lower window's
    // titlebar extends upward from its target_rect, so it needs tb_h of space.
    let gap_v = gap + titlebar_height;
    // Empty or stale weight vectors fall back to the original integer split,
    // so an unchanged session keeps the exact pre-e10 geometry.
    let axis_sizes =
        |total: u32, count: usize, axis_gap: u32, weights: Option<&[f64]>| match weights {
            Some(w) if w.len() >= count && !w.is_empty() => {
                weighted_split(total, axis_gap, &w[..count], MIN_SPLIT_SHARE)
            }
            _ => vec![total.saturating_sub(axis_gap * (count - 1) as u32) / count as u32; count],
        };
    let col_sizes = axis_sizes(rect.width, best_cols, gap, col_weights);
    let row_sizes = axis_sizes(rect.height, best_rows, gap_v, row_weights);
    for (i, &id) in window_ids.iter().enumerate() {
        let row = i / best_cols;
        let col = i % best_cols;
        let x = rect.x
            + col_sizes[..col]
                .iter()
                .map(|&w| w as i32 + gap as i32)
                .sum::<i32>();
        let y = rect.y
            + row_sizes[..row]
                .iter()
                .map(|&h| h as i32 + gap_v as i32)
                .sum::<i32>();
        assigned.push((
            id,
            Rect {
                x,
                y,
                width: col_sizes[col],
                height: row_sizes[row],
            },
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ClientMode, Direction, DwindleTree, FocusCycleScope, MAX_SIZE_RESENDS, MIN_SPLIT_SHARE,
        MIN_WINDOW_HEIGHT, MIN_WINDOW_WIDTH, MasterOrientation, MaximizeMode, Placement,
        Presentation, Rect, ResizeEdge, SIZE_RESEND_INTERVAL, SizeAction, SplitAxis, TilingLayout,
        TilingSplitEdge, TilingSplits, TitlebarButton, WindowId, WindowManager, WindowRule,
        clamp_master_ratio, clamp_point_to_bounds, client_size, equal_split, fill_scale,
        maximized_decoration, normalize_weights, resize_edge_at, resize_rect, size_action,
        tiling_split_edge_at, titlebar_button_at_point, titlebar_buttons, weighted_split,
    };
    use crate::control::EventKind;
    use serde_json::{Value, json};
    use std::collections::BTreeMap;
    use std::time::Duration;

    // e10s02t1: splits live on the output so they survive re-arrangement.
    // Per-window rect overrides cannot: arrange_output owns tiled geometry and
    // would erase them on the next dirty pass. Splits are layout inputs.
    #[test]
    fn tiling_splits_defaults_are_master_60_percent() {
        let d = TilingSplits::default();
        assert!((d.master_ratio - 0.6).abs() < f64::EPSILON);
        assert!(d.stack_weights.is_empty());
        assert!(d.col_weights.is_empty());
        assert!(d.row_weights.is_empty());
        assert!((MIN_SPLIT_SHARE - 0.15).abs() < f64::EPSILON);
    }

    // e10s02t2: one allocation helper serves Master stacks and Equal columns
    // and rows. Largest-remainder rounding makes the parts sum to the exact
    // available space — no drifting one-pixel gaps after repeated drags.
    #[test]
    fn weighted_split_allocates_equal_skewed_and_clamped() {
        assert_eq!(
            weighted_split(1000, 0, &[1.0, 1.0, 1.0], MIN_SPLIT_SHARE),
            vec![334, 333, 333]
        );
        assert_eq!(
            weighted_split(1000, 10, &[1.0, 1.0], MIN_SPLIT_SHARE),
            vec![495, 495]
        );
        assert_eq!(
            weighted_split(1000, 0, &[3.0, 1.0], MIN_SPLIT_SHARE),
            vec![750, 250]
        );
        // A zero weight is lifted to the floor instead of collapsing a cell.
        assert_eq!(
            weighted_split(1000, 0, &[1000.0, 0.0], MIN_SPLIT_SHARE),
            vec![850, 150]
        );
    }

    #[test]
    fn weighted_split_handles_degenerate_inputs() {
        assert!(weighted_split(1000, 0, &[], MIN_SPLIT_SHARE).is_empty());
        assert_eq!(
            weighted_split(0, 0, &[1.0, 1.0], MIN_SPLIT_SHARE),
            vec![0, 0]
        );
        // Gaps larger than the total must not underflow into a huge u32.
        assert_eq!(
            weighted_split(5, 10, &[1.0, 1.0], MIN_SPLIT_SHARE),
            vec![0, 0]
        );
        let parts = weighted_split(100, 0, &[f64::NAN, 1.0], MIN_SPLIT_SHARE);
        assert_eq!(parts.len(), 2);
        assert_eq!(parts.iter().sum::<u32>(), 100);
    }

    #[test]
    fn tiling_splits_clamp_master_ratio_keeps_both_sides_usable() {
        assert!((clamp_master_ratio(0.3) - 0.3).abs() < f64::EPSILON);
        assert!((clamp_master_ratio(0.0) - MIN_SPLIT_SHARE).abs() < f64::EPSILON);
        assert!((clamp_master_ratio(1.0) - 0.85).abs() < f64::EPSILON);
        assert!((clamp_master_ratio(f64::NAN) - 0.6).abs() < f64::EPSILON);
    }

    #[test]
    fn tiling_splits_normalize_weights_fills_clamps_and_sums_to_one() {
        let w = normalize_weights(&[1.0, 3.0], 4, MIN_SPLIT_SHARE);
        assert_eq!(w.len(), 4);
        assert!((w.iter().sum::<f64>() - 1.0).abs() < 1e-9);
        assert!(w.iter().all(|v| *v >= 0.0));
        assert!(
            w[1] > w[0],
            "explicit small weight must still shrink its cell"
        );

        // A zero/NaN weight gets the floor, not a zero-width cell.
        let w = normalize_weights(&[0.0, f64::NAN, 1.0], 3, MIN_SPLIT_SHARE);
        assert!(w.iter().all(|v| v.is_finite() && *v > 0.0));
        assert!((w.iter().sum::<f64>() - 1.0).abs() < 1e-9);

        // Too many windows for the floor: the floor degrades to 1/n rather
        // than demanding more space than exists.
        let w = normalize_weights(&[], 10, MIN_SPLIT_SHARE);
        assert_eq!(w.len(), 10);
        assert!(w.iter().all(|v| (v - 0.1).abs() < 1e-9));

        assert!(normalize_weights(&[], 0, MIN_SPLIT_SHARE).is_empty());
    }

    // e10s01t1: hit-testing, rect math and cursors must all agree on which
    // edge is moving. Free titlebar space is a move handle, not a resize one —
    // otherwise grabbing the titlebar would silently resize the window.
    #[test]
    fn resize_edge_at_maps_frame_edges_corners_and_padding() {
        let frame = Rect {
            x: 100,
            y: 50,
            width: 200,
            height: 100,
        };
        let pad = 6;
        let (mx, my) = (200.0, 100.0);

        assert_eq!(
            resize_edge_at(frame, (mx, 50.0), pad),
            Some(ResizeEdge::North)
        );
        assert_eq!(
            resize_edge_at(frame, (mx, 150.0), pad),
            Some(ResizeEdge::South)
        );
        assert_eq!(
            resize_edge_at(frame, (100.0, my), pad),
            Some(ResizeEdge::West)
        );
        assert_eq!(
            resize_edge_at(frame, (300.0, my), pad),
            Some(ResizeEdge::East)
        );

        assert_eq!(
            resize_edge_at(frame, (100.0, 50.0), pad),
            Some(ResizeEdge::NorthWest)
        );
        assert_eq!(
            resize_edge_at(frame, (300.0, 50.0), pad),
            Some(ResizeEdge::NorthEast)
        );
        assert_eq!(
            resize_edge_at(frame, (100.0, 150.0), pad),
            Some(ResizeEdge::SouthWest)
        );
        assert_eq!(
            resize_edge_at(frame, (300.0, 150.0), pad),
            Some(ResizeEdge::SouthEast)
        );

        // Invisible grab zone outside the frame.
        assert_eq!(
            resize_edge_at(frame, (96.0, my), pad),
            Some(ResizeEdge::West)
        );
        assert_eq!(
            resize_edge_at(frame, (304.0, my), pad),
            Some(ResizeEdge::East)
        );
        assert_eq!(
            resize_edge_at(frame, (mx, 46.0), pad),
            Some(ResizeEdge::North)
        );
        assert_eq!(
            resize_edge_at(frame, (mx, 154.0), pad),
            Some(ResizeEdge::South)
        );

        // Free titlebar / client area and beyond the grab zone: no handle.
        assert_eq!(resize_edge_at(frame, (mx, 65.0), pad), None);
        assert_eq!(resize_edge_at(frame, (150.0, my), pad), None);
        assert_eq!(resize_edge_at(frame, (93.0, my), pad), None);
    }

    // e10s01t7: min-size defaults live in one place; the Lua setter overrides
    // them at runtime, so both standard() and default() must start consistent.
    #[test]
    fn min_window_size_defaults_match_constants() {
        assert_eq!(MIN_WINDOW_WIDTH, 200);
        assert_eq!(MIN_WINDOW_HEIGHT, 150);
        let dec = super::DecorationConfig::standard();
        assert_eq!(dec.min_window_width, MIN_WINDOW_WIDTH);
        assert_eq!(dec.min_window_height, MIN_WINDOW_HEIGHT);
        assert_eq!(
            super::DecorationConfig::default().min_window_width,
            MIN_WINDOW_WIDTH
        );
        assert_eq!(
            super::DecorationConfig::default().min_window_height,
            MIN_WINDOW_HEIGHT
        );
    }

    // e10s01t2: left/top drags move the origin while the opposite edge stays
    // pinned. Clamps must survive huge deltas without u32 underflow.
    #[test]
    fn resize_rect_moves_grabbed_edge_and_clamps() {
        let r = Rect {
            x: 100,
            y: 200,
            width: 300,
            height: 200,
        };
        let min = (MIN_WINDOW_WIDTH, MIN_WINDOW_HEIGHT);
        let max = (1000, 800);

        assert_eq!(
            resize_rect(r, ResizeEdge::East, 40.0, 999.0, min, max),
            Rect {
                x: 100,
                y: 200,
                width: 340,
                height: 200
            }
        );
        assert_eq!(
            resize_rect(r, ResizeEdge::South, 999.0, 30.0, min, max),
            Rect {
                x: 100,
                y: 200,
                width: 300,
                height: 230
            }
        );

        assert_eq!(
            resize_rect(r, ResizeEdge::West, -40.0, 0.0, min, max),
            Rect {
                x: 60,
                y: 200,
                width: 340,
                height: 200
            }
        );
        assert_eq!(
            resize_rect(r, ResizeEdge::North, 0.0, -30.0, min, max),
            Rect {
                x: 100,
                y: 170,
                width: 300,
                height: 230
            }
        );
        assert_eq!(
            resize_rect(r, ResizeEdge::NorthWest, -40.0, -30.0, min, max),
            Rect {
                x: 60,
                y: 170,
                width: 340,
                height: 230
            }
        );

        // Shrink clamps keep the right/bottom edges pinned.
        assert_eq!(
            resize_rect(r, ResizeEdge::West, 10_000.0, 0.0, min, max),
            Rect {
                x: 200,
                y: 200,
                width: 200,
                height: 200
            }
        );
        assert_eq!(
            resize_rect(r, ResizeEdge::North, 0.0, 10_000.0, min, max),
            Rect {
                x: 100,
                y: 250,
                width: 300,
                height: 150
            }
        );

        // Grow clamps.
        assert_eq!(
            resize_rect(r, ResizeEdge::East, 10_000.0, 0.0, min, max),
            Rect {
                x: 100,
                y: 200,
                width: 1000,
                height: 200
            }
        );
        assert_eq!(
            resize_rect(r, ResizeEdge::South, 0.0, 10_000.0, min, max),
            Rect {
                x: 100,
                y: 200,
                width: 300,
                height: 800
            }
        );

        // Tiny original, huge negative delta: min wins, no u32 underflow.
        let tiny = Rect {
            x: 0,
            y: 0,
            width: 1,
            height: 1,
        };
        // Dragging west/north inward (positive delta) yields a negative
        // intermediate width — the min clamp must catch it before the u32 cast.
        assert_eq!(
            resize_rect(tiny, ResizeEdge::NorthWest, 10_000.0, 10_000.0, min, max),
            Rect {
                x: -199,
                y: -149,
                width: 200,
                height: 150
            }
        );

        // Fractional deltas land on whole pixels.
        assert_eq!(
            resize_rect(r, ResizeEdge::East, 10.6, 0.0, min, max).width,
            311
        );
    }

    fn window_events(manager: &WindowManager) -> Vec<(EventKind, Value)> {
        manager
            .events
            .pending()
            .iter()
            .map(|event| (event.kind, event.data.clone()))
            .collect()
    }

    #[test]
    fn window_events_add_window_queues_open_then_active() {
        let (mut manager, output) = manager();
        let _ = manager.events.flush();
        let id = manager.add_window(output, "kitty", "one").unwrap();
        assert_eq!(
            window_events(&manager),
            vec![
                (
                    EventKind::WindowOpen,
                    json!({"id": id, "focused": false, "mapped": true, "maximized": false, "fullscreen": false})
                ),
                (
                    EventKind::WindowActive,
                    json!({"id": id, "focused": true, "mapped": true, "maximized": false, "fullscreen": false})
                ),
            ]
        );
    }

    #[test]
    fn window_events_remove_window_queues_close() {
        let (mut manager, output) = manager();
        let id = manager.add_window(output, "kitty", "one").unwrap();
        let _ = manager.events.flush();
        assert!(manager.remove_window(id).is_some());
        assert_eq!(
            window_events(&manager),
            vec![(
                EventKind::WindowClose,
                json!({"id": id, "focused": true, "mapped": true, "maximized": false, "fullscreen": false})
            )]
        );
    }

    #[test]
    fn window_events_focus_window_queues_active() {
        let (mut manager, output) = manager();
        let first = manager.add_window(output, "a", "one").unwrap();
        let second = manager.add_window(output, "b", "two").unwrap();
        let _ = manager.events.flush();
        assert!(manager.focus_window(first));
        assert_eq!(
            window_events(&manager),
            vec![(
                EventKind::WindowActive,
                json!({"id": first, "focused": true, "mapped": true, "maximized": false, "fullscreen": false})
            )]
        );
        assert!(second != first, "two windows must have distinct ids");
        let _ = manager.events.flush();
        assert!(!manager.focus_window(999));
        assert!(window_events(&manager).is_empty());
    }

    #[test]
    fn window_events_set_window_meta_queues_title_and_class() {
        let (mut manager, output) = manager();
        let id = manager.add_window(output, "kitty", "old").unwrap();
        let _ = manager.events.flush();
        assert!(manager.set_window_meta(id, "firefox".into(), "new".into()));
        assert_eq!(
            window_events(&manager),
            vec![
                (
                    EventKind::WindowTitle,
                    json!({"id": id, "title": "new", "focused": true, "mapped": true, "maximized": false, "fullscreen": false})
                ),
                (
                    EventKind::WindowClass,
                    json!({"id": id, "class": "firefox", "focused": true, "mapped": true, "maximized": false, "fullscreen": false})
                ),
            ]
        );
        let _ = manager.events.flush();
        assert!(manager.set_window_meta(id, "firefox".into(), "new".into()));
        assert!(
            window_events(&manager).is_empty(),
            "unchanged metadata is not a transition"
        );
    }

    #[test]
    fn window_events_set_mode_queues_mode() {
        let (mut manager, output) = manager();
        let id = manager.add_window(output, "kitty", "one").unwrap();
        let _ = manager.events.flush();
        assert!(manager.set_mode(id, ClientMode::fullscreen()));
        assert_eq!(
            window_events(&manager),
            vec![(
                EventKind::WindowMode,
                json!({"id": id, "mode": "fullscreen", "focused": true, "mapped": true, "maximized": false, "fullscreen": true})
            )]
        );
        let _ = manager.events.flush();
        assert!(manager.set_mode(id, ClientMode::fullscreen()));
        assert!(window_events(&manager).is_empty());
    }

    #[test]
    fn window_events_toggle_minimize_queues_mode() {
        let (mut manager, output) = manager();
        let id = manager.add_window(output, "kitty", "one").unwrap();
        let _ = manager.events.flush();
        assert!(manager.toggle_minimize(id));
        assert_eq!(
            window_events(&manager),
            vec![(
                EventKind::WindowMode,
                json!({"id": id, "mode": "minimized", "focused": false, "mapped": false, "maximized": false, "fullscreen": false})
            )]
        );
        let _ = manager.events.flush();
        assert!(manager.toggle_minimize(id));
        assert_eq!(
            window_events(&manager),
            vec![
                (
                    EventKind::WindowActive,
                    json!({"id": id, "focused": true, "mapped": true, "maximized": false, "fullscreen": false})
                ),
                (
                    EventKind::WindowMode,
                    json!({"id": id, "mode": "normal", "focused": true, "mapped": true, "maximized": false, "fullscreen": false})
                )
            ]
        );
    }

    #[test]
    fn window_events_move_window_to_workspace_queues_workspace() {
        let (mut manager, output) = manager();
        let id = manager.add_window(output, "kitty", "one").unwrap();
        assert!(manager.add_workspace(output, 2, "2"));
        let _ = manager.events.flush();
        assert!(manager.move_window_to_workspace(id, 2));
        assert_eq!(
            window_events(&manager),
            vec![(
                EventKind::WindowWorkspace,
                json!({"id": id, "workspace": 2, "focused": true, "mapped": true, "maximized": false, "fullscreen": false})
            )]
        );
    }

    #[test]
    fn window_events_failed_transitions_queue_nothing() {
        let (mut manager, output) = manager();
        let id = manager.add_window(output, "kitty", "one").unwrap();
        let _ = manager.events.flush();
        assert!(!manager.set_mode(999, ClientMode::tiled()));
        assert!(!manager.toggle_minimize(999));
        assert!(!manager.move_window_to_workspace(id, 99));
        assert!(window_events(&manager).is_empty());
    }

    // Shared queue reader: workspace and monitor tests use the same pending
    // slice as the window tests, just with different kinds expected.
    fn output_events(manager: &WindowManager) -> Vec<(EventKind, Value)> {
        window_events(manager)
    }

    #[test]
    fn output_events_add_output_queues_monitor_added() {
        let mut manager = WindowManager::new();
        let first = manager.add_output(
            "eDP-1",
            Rect {
                x: 0,
                y: 0,
                width: 1920,
                height: 1080,
            },
        );
        let second = manager.add_output(
            "HDMI-A-1",
            Rect {
                x: 1920,
                y: 0,
                width: 1280,
                height: 720,
            },
        );
        assert_eq!(
            output_events(&manager),
            vec![
                (
                    EventKind::MonitorAdded,
                    json!({"id": first, "name": "eDP-1"})
                ),
                (
                    EventKind::MonitorAdded,
                    json!({"id": second, "name": "HDMI-A-1"})
                ),
            ]
        );
    }

    #[test]
    fn output_events_remove_output_queues_monitor_removed() {
        let (mut manager, output) = manager();
        let _ = manager.events.flush();
        assert!(manager.remove_output(output));
        assert_eq!(
            output_events(&manager),
            vec![(EventKind::MonitorRemoved, json!({"id": output}))]
        );
    }

    #[test]
    fn output_events_pointer_move_queues_monitor_active() {
        let mut manager = WindowManager::new();
        let first = manager.add_output(
            "eDP-1",
            Rect {
                x: 0,
                y: 0,
                width: 1920,
                height: 1080,
            },
        );
        let second = manager.add_output(
            "HDMI-A-1",
            Rect {
                x: 1920,
                y: 0,
                width: 1280,
                height: 720,
            },
        );
        let _ = manager.events.flush();

        manager.set_pointer_output(Some(second));
        assert_eq!(
            output_events(&manager),
            vec![(EventKind::MonitorActive, json!({"id": second}))]
        );
        let _ = manager.events.flush();
        manager.set_pointer_output(Some(second));
        assert!(
            output_events(&manager).is_empty(),
            "same output is not a change"
        );

        let _ = manager.events.flush();
        manager.set_pointer_output(None);
        assert_eq!(
            output_events(&manager),
            vec![(EventKind::MonitorActive, json!({"id": first}))],
            "pointer leave falls back to the focused-window output"
        );
    }

    #[test]
    fn output_events_window_focus_changes_active_monitor() {
        let mut manager = WindowManager::new();
        let first = manager.add_output(
            "eDP-1",
            Rect {
                x: 0,
                y: 0,
                width: 1920,
                height: 1080,
            },
        );
        let second = manager.add_output(
            "HDMI-A-1",
            Rect {
                x: 1920,
                y: 0,
                width: 1280,
                height: 720,
            },
        );
        let first_window = manager.add_window(first, "a", "one").unwrap();
        let second_window = manager.add_window(second, "b", "two").unwrap();
        assert!(manager.focus_window(first_window));
        let _ = manager.events.flush();

        // Pointer is outside every output, so window focus is the only voter.
        assert!(manager.focus_window(second_window));
        assert_eq!(
            output_events(&manager),
            vec![
                (
                    EventKind::WindowActive,
                    json!({"id": second_window, "focused": true, "mapped": true, "maximized": false, "fullscreen": false})
                ),
                (EventKind::MonitorActive, json!({"id": second})),
            ]
        );
    }

    #[test]
    fn output_events_geometry_change_queues_monitor_layout() {
        let (mut manager, output) = manager();
        let _ = manager.events.flush();
        let moved = Rect {
            x: 1920,
            y: 0,
            width: 1920,
            height: 1080,
        };
        assert!(manager.set_output_geometry(output, moved));
        assert_eq!(
            output_events(&manager),
            vec![(
                EventKind::MonitorLayout,
                json!({"id": output, "x": 1920, "y": 0, "width": 1920, "height": 1080})
            )]
        );
        let _ = manager.events.flush();
        assert!(!manager.set_output_geometry(output, moved));
        assert!(output_events(&manager).is_empty());
    }

    #[test]
    fn output_events_add_workspace_queues_workspace_created() {
        let (mut manager, output) = manager();
        let _ = manager.events.flush();
        assert!(manager.add_workspace(output, 2, "2"));
        assert_eq!(
            output_events(&manager),
            vec![(EventKind::WorkspaceCreated, json!({"id": 2, "name": "2"}))]
        );
        let _ = manager.events.flush();
        assert!(!manager.add_workspace(output, 2, "2"));
        assert!(output_events(&manager).is_empty());
    }

    #[test]
    fn output_events_focus_workspace_queues_workspace_active() {
        let (mut manager, output) = manager();
        assert!(manager.add_workspace(output, 2, "2"));
        let _ = manager.events.flush();
        assert!(manager.focus_workspace(output, 2));
        assert_eq!(
            output_events(&manager),
            vec![(EventKind::WorkspaceActive, json!({"id": 2}))]
        );
        let _ = manager.events.flush();
        assert!(!manager.focus_workspace(output, 99));
        assert!(output_events(&manager).is_empty());
    }

    #[test]
    fn output_events_failed_output_transitions_queue_nothing() {
        let (mut manager, _output) = manager();
        let _ = manager.events.flush();
        manager.set_pointer_output(Some(999));
        assert!(!manager.set_output_geometry(
            999,
            Rect {
                x: 0,
                y: 0,
                width: 1,
                height: 1
            }
        ));
        assert!(!manager.remove_output(999));
        assert!(output_events(&manager).is_empty());
    }

    fn manager() -> (WindowManager, u64) {
        let mut manager = WindowManager::new();
        manager.set_outer(0);
        manager.set_inner(0);
        let output = manager.add_output(
            "test",
            Rect {
                x: 0,
                y: 0,
                width: 1920,
                height: 1080,
            },
        );
        (manager, output)
    }

    #[test]
    fn lays_out_master_and_stack() {
        let (mut manager, output) = manager();
        let first = manager.add_window(output, "kitty", "one").unwrap();
        let second = manager.add_window(output, "kitty", "two").unwrap();
        let third = manager.add_window(output, "kitty", "three").unwrap();

        assert_eq!(manager.window(first).unwrap().target_rect.width, 1149);
        assert_eq!(manager.window(second).unwrap().target_rect.x, 1151);
        assert_eq!(manager.window(second).unwrap().target_rect.height, 538);
        assert_eq!(manager.window(third).unwrap().target_rect.y, 540);
    }

    // e10s02t3: the default ratio must be byte-identical to the old 3/5 split,
    // then actually drive the master width when dragged. Integer 3/5 used to
    // floor 1916 -> 1149; keep that exact result for the default.
    #[test]
    fn master_ratio_drives_width_and_defaults_to_three_fifths() {
        let (mut manager, output) = manager();
        let master = manager.add_window(output, "kitty", "master").unwrap();
        let stack = manager.add_window(output, "kitty", "stack").unwrap();

        assert_eq!(manager.window(master).unwrap().target_rect.width, 1149);
        assert_eq!(manager.window(stack).unwrap().target_rect.x, 1151);

        manager.set_master_ratio(output, 0.3);
        assert_eq!(manager.window(master).unwrap().target_rect.width, 574);
        assert_eq!(manager.window(stack).unwrap().target_rect.x, 576);

        // The 15% floor keeps both columns usable.
        manager.set_master_ratio(output, 0.0);
        assert_eq!(manager.window(master).unwrap().target_rect.width, 287);
    }

    // e10s02t4: stack heights are layout inputs on the output. Default weights
    // reproduce the old equal split; explicit weights redistribute pixels while
    // keeping the 15% floor so the small side stays usable.
    #[test]
    fn stack_weights_drive_master_stack_heights() {
        let (mut manager, output) = manager();
        let _master = manager.add_window(output, "kitty", "master").unwrap();
        let top = manager.add_window(output, "kitty", "top").unwrap();
        let bottom = manager.add_window(output, "kitty", "bottom").unwrap();

        // Empty weights = old equal stack: 1076px inner height / 2 = 538.
        assert_eq!(manager.window(top).unwrap().target_rect.height, 538);
        assert_eq!(manager.window(bottom).unwrap().target_rect.y, 540);

        manager.set_stack_weights(output, vec![3.0, 1.0]);
        assert_eq!(manager.window(top).unwrap().target_rect.height, 807);
        assert_eq!(manager.window(bottom).unwrap().target_rect.y, 809);
        assert_eq!(manager.window(bottom).unwrap().target_rect.height, 269);

        // A 1000:1 weight must not flatten the small window to zero.
        manager.set_stack_weights(output, vec![1000.0, 1.0]);
        assert!(manager.window(bottom).unwrap().target_rect.height >= 161);
    }

    // e10s02t5: Equal-layout weights change cell sizes without changing the
    // chosen grid. Empty weights keep the old integer-division geometry.
    #[test]
    fn equal_split_skewed_weights_shift_grid_cells() {
        let rect = Rect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
        };
        let mut cols = Vec::new();
        equal_split(&mut cols, &[1, 2], rect, 0, 0, Some(&[3.0, 1.0]), None);
        assert_eq!(cols[0].1.width, 1440);
        assert_eq!(cols[1].1.x, 1440);
        assert_eq!(cols[1].1.width, 480);

        // A tall rect makes the grid 2 rows x 1 column, so row weights apply.
        let tall = Rect {
            x: 0,
            y: 0,
            width: 540,
            height: 1080,
        };
        let mut rows = Vec::new();
        equal_split(&mut rows, &[1, 2], tall, 0, 30, None, Some(&[1.0, 3.0]));
        assert_eq!(rows[0].1.height, 263);
        assert_eq!(rows[1].1.y, 293);
        assert_eq!(rows[1].1.height, 787);
    }

    // e10s02t6: hit-testing works on the already-arranged rects, so the same
    // helper serves Master and Equal layouts without duplicating geometry.
    #[test]
    fn tiling_split_edge_detects_internal_boundaries_only() {
        let master = (
            1,
            Rect {
                x: 2,
                y: 2,
                width: 1149,
                height: 1076,
            },
        );
        let top = (
            2,
            Rect {
                x: 1151,
                y: 2,
                width: 767,
                height: 538,
            },
        );
        let bottom = (
            3,
            Rect {
                x: 1151,
                y: 540,
                width: 767,
                height: 538,
            },
        );
        let rects = [master, top, bottom];

        let vertical = tiling_split_edge_at(&rects, (1151.0, 300.0), 6.0).unwrap();
        assert_eq!(vertical.axis, SplitAxis::Vertical);
        assert_eq!((vertical.first, vertical.second), (1, 2));

        let horizontal = tiling_split_edge_at(&rects, (1400.0, 540.0), 6.0).unwrap();
        assert_eq!(horizontal.axis, SplitAxis::Horizontal);
        assert_eq!((horizontal.first, horizontal.second), (2, 3));

        // Outer frame and window centres are not split boundaries.
        assert!(tiling_split_edge_at(&rects, (2.0, 300.0), 6.0).is_none());
        assert!(tiling_split_edge_at(&rects, (1400.0, 300.0), 6.0).is_none());
    }

    // e10s02t7: one adjust_split entry point moves whichever split the edge
    // names, and the 15% floor survives a violent drag.
    #[test]
    fn adjust_split_clamps_master_stack_and_grid() {
        let (mut manager, output) = manager();
        let master = manager.add_window(output, "kitty", "master").unwrap();
        let top = manager.add_window(output, "kitty", "top").unwrap();
        let bottom = manager.add_window(output, "kitty", "bottom").unwrap();

        let vertical = TilingSplitEdge {
            axis: SplitAxis::Vertical,
            first: master,
            second: top,
        };
        manager.adjust_split(output, vertical, 100.0);
        assert!(manager.window(master).unwrap().target_rect.width > 1149);
        manager.adjust_split(output, vertical, 10000.0);
        assert_eq!(manager.window(master).unwrap().target_rect.width, 1628);
        assert!(manager.window(top).unwrap().target_rect.width >= 287);

        let horizontal = TilingSplitEdge {
            axis: SplitAxis::Horizontal,
            first: top,
            second: bottom,
        };
        manager.adjust_split(output, horizontal, 50.0);
        assert!(manager.window(top).unwrap().target_rect.height > 538);
        assert!(manager.window(bottom).unwrap().target_rect.height < 538);
        manager.adjust_split(output, horizontal, -10000.0);
        assert!(manager.window(top).unwrap().target_rect.height >= 161);

        manager.set_tiling_layout(TilingLayout::Equal);
        let left = manager.add_window(output, "kitty", "left").unwrap();
        let right = manager.add_window(output, "kitty", "right").unwrap();
        let grid = TilingSplitEdge {
            axis: SplitAxis::Vertical,
            first: left,
            second: right,
        };
        manager.adjust_split(output, grid, 100.0);
        assert!(
            manager.window(left).unwrap().target_rect.width
                > manager.window(right).unwrap().target_rect.width
        );
    }

    // e32s01t3: split drags follow the orientation — the master boundary is
    // the horizontal edge under Top, and dragging it down grows the master.
    #[test]
    fn master_orientation_adjust_split_top_boundary_and_stack() {
        let (mut manager, output) = manager();
        let master = manager.add_window(output, "kitty", "master").unwrap();
        let s1 = manager.add_window(output, "kitty", "one").unwrap();
        let s2 = manager.add_window(output, "kitty", "two").unwrap();
        manager.set_master_orientation_on(output, MasterOrientation::Top);
        let before = manager.window(master).unwrap().target_rect.height;

        let boundary = TilingSplitEdge {
            axis: SplitAxis::Horizontal,
            first: master,
            second: s1,
        };
        assert!(manager.adjust_split(output, boundary, 100.0));
        assert!(manager.window(master).unwrap().target_rect.height > before);

        // Stack neighbours sit side by side now: drag shifts their widths.
        let w1 = manager.window(s1).unwrap().target_rect.width;
        let stack_edge = TilingSplitEdge {
            axis: SplitAxis::Vertical,
            first: s1,
            second: s2,
        };
        assert!(manager.adjust_split(output, stack_edge, 100.0));
        assert!(manager.window(s1).unwrap().target_rect.width > w1);
    }

    // e32s02t1: dwindle tree ops — split the focused leaf along its long
    // side, fall back to the last leaf, removal promotes the sibling
    // (the tree equivalent of musical chairs: loser's seat goes to family).
    #[test]
    fn dwindle_tree_insert_splits_focused_leaf_by_aspect() {
        let rects: BTreeMap<WindowId, Rect> = BTreeMap::from([
            (
                1,
                Rect {
                    x: 0,
                    y: 0,
                    width: 1000,
                    height: 500,
                },
            ), // wide -> vertical split
            (
                2,
                Rect {
                    x: 0,
                    y: 0,
                    width: 500,
                    height: 1000,
                },
            ), // tall -> horizontal split
        ]);
        let tree = DwindleTree::Leaf(1).insert(2, Some(1), 0.5, &rects);
        assert_eq!(tree.leaves(), vec![1, 2]);
        match &tree {
            DwindleTree::Split { axis, .. } => assert_eq!(*axis, SplitAxis::Vertical),
            other => panic!("expected vertical split, got {other:?}"),
        }
        // Focused leaf 2 (tall) splits horizontally; new leaf goes second.
        let tree = tree.insert(3, Some(2), 0.5, &rects);
        assert_eq!(tree.leaves(), vec![1, 2, 3]);
        match &tree {
            DwindleTree::Split { second, .. } => match &**second {
                DwindleTree::Split { axis, .. } => assert_eq!(*axis, SplitAxis::Horizontal),
                other => panic!("expected horizontal sub-split, got {other:?}"),
            },
            other => panic!("expected split root, got {other:?}"),
        }
    }

    #[test]
    fn dwindle_tree_remove_promotes_sibling_subtree() {
        let rects: BTreeMap<WindowId, Rect> = BTreeMap::from([
            (
                1,
                Rect {
                    x: 0,
                    y: 0,
                    width: 1000,
                    height: 500,
                },
            ),
            (
                2,
                Rect {
                    x: 0,
                    y: 0,
                    width: 500,
                    height: 500,
                },
            ),
        ]);
        let tree = DwindleTree::Leaf(1)
            .insert(2, Some(1), 0.5, &rects)
            .insert(3, Some(2), 0.5, &rects)
            .insert(4, Some(3), 0.5, &rects);
        // Remove leaf 2: its sibling subtree (3 split with 4) takes the slot.
        let tree = tree.remove(2).expect("tree survives");
        assert_eq!(tree.leaves(), vec![1, 3, 4]);
        // Removing the last leaf empties the tree.
        let tree = tree.remove(1).unwrap().remove(3).unwrap().remove(4);
        assert!(tree.is_none());
    }

    #[test]
    fn dwindle_tree_insert_falls_back_to_last_leaf() {
        let rects: BTreeMap<WindowId, Rect> = BTreeMap::from([(
            7,
            Rect {
                x: 0,
                y: 0,
                width: 800,
                height: 400,
            },
        )]);
        // Focused id not in tree (focus in transit) -> split the last leaf.
        let tree = DwindleTree::Leaf(7).insert(8, Some(999), 0.5, &rects);
        assert_eq!(tree.leaves(), vec![7, 8]);
    }

    // e32s02t3: dwindle arrange — rects tile the inner area, close promotes
    // the sibling into the freed slot, float toggle drops the leaf.
    #[test]
    fn dwindle_arrange_tiles_and_promotes_on_close() {
        let (mut manager, output) = manager();
        manager.set_tiling_layout(TilingLayout::Dwindle);
        let first = manager.add_window(output, "kitty", "one").unwrap();
        let second = manager.add_window(output, "kitty", "two").unwrap();
        let third = manager.add_window(output, "kitty", "three").unwrap();

        // inner with outer/inner 0 and 2px borders: 1916x1076 at (2,2).
        // 1st split (focused=first, wide) vertical even: 958 + 958.
        // 2nd split (focused=second, tall 958x1076) horizontal even.
        let r1 = manager.window(first).unwrap().target_rect;
        let r2 = manager.window(second).unwrap().target_rect;
        let r3 = manager.window(third).unwrap().target_rect;
        assert_eq!((r1.x, r1.width, r1.height), (2, 958, 1076));
        assert_eq!((r2.x, r2.width, r2.height), (960, 958, 538));
        assert_eq!((r3.x, r3.width, r3.height), (960, 958, 538));
        assert_eq!(r3.y, 540);

        // Closing the middle window promotes its sibling to the full half.
        assert!(manager.remove_window(second).is_some());
        let r3 = manager.window(third).unwrap().target_rect;
        assert_eq!((r3.x, r3.y, r3.width, r3.height), (960, 2, 958, 1076));
    }

    #[test]
    fn dwindle_insertion_uses_previous_focus_or_pointer_and_preserves_preselect() {
        let (mut wm, output) = manager();
        wm.set_tiling_layout(TilingLayout::Dwindle);
        let a = wm.add_window(output, "a", "a").unwrap();
        let b = wm.add_window(output, "b", "b").unwrap();
        let b_rect = wm.window(b).unwrap().target_rect;
        wm.focus_window(a);
        let c = wm.add_window(output, "c", "c").unwrap();
        assert_eq!(wm.window(b).unwrap().target_rect, b_rect, "new focus must not hide the old insertion target");
        assert_eq!(wm.window(c).unwrap().target_rect.x, wm.window(a).unwrap().target_rect.x);
        wm.set_dwindle_config(crate::dwindle::Config { use_active_for_splits: false, ..Default::default() });
        wm.sync_pointer_output((b_rect.x as f64 + b_rect.width as f64 - 10.0, b_rect.y as f64 + 10.0));
        wm.focus_window(a);
        let a_rect = wm.window(a).unwrap().target_rect;
        let d = wm.add_window(output, "d", "d").unwrap();
        assert_eq!(wm.window(a).unwrap().target_rect, a_rect);
        assert!(wm.window(d).unwrap().target_rect.x >= b_rect.x);

        wm.set_dwindle_config(crate::dwindle::Config { permanent_direction_override: true, ..Default::default() });
        wm.apply_dwindle_message(crate::dwindle::Message::Preselect(Some(crate::dwindle::PreselectDir::Left)));
        wm.add_window(output, "e", "e").unwrap();
        assert_eq!(wm.workspace(1).unwrap().preselect, Some(crate::dwindle::PreselectDir::Left));
        wm.set_dwindle_config(Default::default());
        assert!(wm.workspace(1).unwrap().preselect.is_none());
    }

    #[test]
    fn dwindle_resize_move_and_pseudo_keep_leaf_ownership() {
        let (mut wm, output) = manager();
        wm.set_tiling_layout(TilingLayout::Dwindle);
        let a = wm.add_window(output, "a", "a").unwrap();
        assert!(wm.toggle_pseudo(Some("class:a")));
        let preferred = wm.window(a).unwrap().target_rect;
        let b = wm.add_window(output, "b", "b").unwrap();
        let pseudo = wm.window(a).unwrap().target_rect;
        assert!(pseudo.height < preferred.height);
        assert!(pseudo.y > preferred.y, "pseudotile is centered in its cell");
        assert!(wm.toggle_pseudo(Some("class:a")));
        let before = wm.window(a).unwrap().target_rect;
        let edge = TilingSplitEdge { axis: SplitAxis::Vertical, first: a, second: b };
        assert!(wm.adjust_split(output, edge, 100.0));
        assert_eq!(wm.window(a).unwrap().target_rect.width, before.width + 100);
        let c = wm.add_window(output, "c", "c").unwrap();
        wm.set_dwindle_config(crate::dwindle::Config { precise_mouse_move: true, ..Default::default() });
        let target = wm.window(a).unwrap().target_rect;
        assert!(wm.move_dwindle_window(c, (target.x as f64 + target.width as f64 / 2.0, target.y as f64 + 2.0)));
        assert!(wm.window(c).unwrap().target_rect.y < wm.window(a).unwrap().target_rect.y);
        let mut leaves = wm.workspace(1).unwrap().dwindle_tree.as_ref().unwrap().leaves();
        leaves.sort_unstable();
        assert_eq!(leaves, vec![a, b, c]);
        let tree = wm.workspace(1).unwrap().dwindle_tree.clone();
        assert!(!wm.apply_dwindle_message(crate::dwindle::Message::MoveToRoot { window: Some("class:missing".into()), unstable: false }));
        assert_eq!(wm.workspace(1).unwrap().dwindle_tree, tree);
        assert!(!wm.move_dwindle_window(c, (f64::NAN, 0.0)));
    }

    #[test]
    fn dwindle_arrange_float_toggle_drops_and_reinserts_leaf() {
        let (mut manager, output) = manager();
        manager.set_tiling_layout(TilingLayout::Dwindle);
        let first = manager.add_window(output, "kitty", "one").unwrap();
        let second = manager.add_window(output, "kitty", "two").unwrap();
        manager.focus_window(first);
        manager.toggle_window_mode(first);
        // First floats: second takes the whole inner rect.
        let r2 = manager.window(second).unwrap().target_rect;
        assert_eq!((r2.x, r2.y, r2.width, r2.height), (2, 2, 1916, 1076));
        // Back to tiled: splits the focused/last leaf again.
        manager.toggle_window_mode(first);
        let r1 = manager.window(first).unwrap().target_rect;
        let r2 = manager.window(second).unwrap().target_rect;
        assert_eq!(r1.width + r2.width, 1916);
        assert!(r1.width > 0 && r2.width > 0);
    }

    // e32s04t1: dwindle split ops act on the focused leaf's immediate
    // parent only — Hyprland's togglesplit/swapsplit/splitratio semantics,
    // because rotating the whole tree would punish bystanders.
    #[test]
    fn layout_actions_tree_ops_hit_immediate_parent_only() {
        let rects: BTreeMap<WindowId, Rect> = BTreeMap::from([
            (
                1,
                Rect {
                    x: 0,
                    y: 0,
                    width: 1000,
                    height: 500,
                },
            ),
            (
                2,
                Rect {
                    x: 0,
                    y: 0,
                    width: 500,
                    height: 1000,
                },
            ),
            (
                3,
                Rect {
                    x: 0,
                    y: 0,
                    width: 500,
                    height: 1000,
                },
            ),
        ]);
        // Tree: V[1, H[2, 3]] — leaf 3's parent is the inner H split.
        let mut tree =
            DwindleTree::Leaf(1)
                .insert(2, Some(1), 0.5, &rects)
                .insert(3, Some(2), 0.5, &rects);
        assert!(tree.toggle_split(3, true));
        match &tree {
            DwindleTree::Split { axis, second, .. } => {
                assert_eq!(*axis, SplitAxis::Vertical, "outer split untouched");
                match &**second {
                    DwindleTree::Split { axis, .. } => assert_eq!(*axis, SplitAxis::Vertical),
                    other => panic!("inner split expected, got {other:?}"),
                }
            }
            other => panic!("split root expected, got {other:?}"),
        }
        // Swap leaf 3's parent children: [2,3] -> [3,2] inside.
        assert!(tree.swap_split(3));
        assert_eq!(tree.leaves(), vec![1, 3, 2]);
        // Share adjust clamps at the floor.
        assert!(tree.adjust_share(3, 10.0));
        match &tree {
            DwindleTree::Split { second, .. } => match &**second {
                DwindleTree::Split { share, .. } => assert!((*share - 0.95).abs() < f64::EPSILON),
                other => panic!("inner split expected, got {other:?}"),
            },
            other => panic!("split root expected, got {other:?}"),
        }
        // Root leaf has no parent: all ops refuse.
        let mut single = DwindleTree::Leaf(9);
        assert!(!single.toggle_split(9, true));
        assert!(!single.swap_split(9));
        assert!(!single.adjust_share(9, 0.1));
    }

    #[test]
    fn layout_actions_tree_focused_ops_arrange() {
        let (mut manager, output) = manager();
        manager.set_tiling_layout(TilingLayout::Dwindle);
        let first = manager.add_window(output, "kitty", "one").unwrap();
        let second = manager.add_window(output, "kitty", "two").unwrap();
        // Focused is `second`; toggling its parent split rotates the pair
        // from side-by-side to stacked.
        assert!(manager.toggle_focused_split());
        let r1 = manager.window(first).unwrap().target_rect;
        let r2 = manager.window(second).unwrap().target_rect;
        assert_eq!(r1.width, r2.width);
        assert!(
            r2.y > r1.y,
            "second window moved below first after togglesplit"
        );
        assert!(manager.swap_focused_split());
        let r2 = manager.window(second).unwrap().target_rect;
        assert_eq!(r2.y, 2, "swapsplit moved focused window to the first slot");
    }

    // e32s04t3: relative master ratio + orientation cycle on focused output.
    #[test]
    fn layout_actions_master_ratio_and_orientation_cycle() {
        let (mut manager, output) = manager();
        let master = manager.add_window(output, "kitty", "one").unwrap();
        let _stack = manager.add_window(output, "kitty", "two").unwrap();
        let before = manager.window(master).unwrap().target_rect.width;
        assert!(manager.adjust_master_ratio(0.1));
        assert!(manager.window(master).unwrap().target_rect.width > before);
        // Clamp survives a violent delta.
        assert!(manager.adjust_master_ratio(10.0));
        assert!(manager.window(master).unwrap().target_rect.width <= 1916);
        // Cycle: Left -> Right -> Top -> Bottom -> Left, prev wraps back.
        for expected in [
            MasterOrientation::Right,
            MasterOrientation::Top,
            MasterOrientation::Bottom,
            MasterOrientation::Left,
        ] {
            assert!(manager.cycle_master_orientation(1));
            assert_eq!(
                manager.outputs.get(&output).unwrap().master_orientation,
                expected
            );
        }
        assert!(manager.cycle_master_orientation(-1));
        assert_eq!(
            manager.outputs.get(&output).unwrap().master_orientation,
            MasterOrientation::Bottom
        );
    }

    // e32s05t1: preselect forces the next split axis once, overriding the
    // aspect rule — the compositor equivalent of calling dibs.
    #[test]
    fn preselect_forces_axis_once_in_tree_and_arrange() {
        let rects: BTreeMap<WindowId, Rect> = BTreeMap::from([(
            1,
            Rect {
                x: 0,
                y: 0,
                width: 1000,
                height: 200,
            },
        )]);
        // Wide leaf would split vertically by aspect; override forces horizontal.
        let tree = DwindleTree::Leaf(1).insert_with_axis(
            2,
            Some(1),
            0.5,
            &rects,
            Some(SplitAxis::Horizontal),
        );
        match &tree {
            DwindleTree::Split { axis, .. } => assert_eq!(*axis, SplitAxis::Horizontal),
            other => panic!("split expected, got {other:?}"),
        }

        let (mut manager, output) = manager();
        manager.set_tiling_layout(TilingLayout::Dwindle);
        let first = manager.add_window(output, "kitty", "one").unwrap();
        manager.set_focused_preselect(SplitAxis::Horizontal);
        let second = manager.add_window(output, "kitty", "two").unwrap();
        let r2 = manager.window(second).unwrap().target_rect;
        assert_eq!(
            r2.x, 2,
            "preselected horizontal split stacks below, not beside"
        );
        assert!(r2.y > 2);
        // Consumed: the next window follows aspect again (second is tall -> horizontal too,
        // so instead verify the stored preselect cleared).
        let ws = manager
            .workspaces
            .values()
            .find(|w| w.windows.contains(&second))
            .unwrap();
        assert!(ws.preselect.is_none(), "preselect is one-shot");
        let _ = first;
    }

    // e32s06t1: multiple masters share the master area in equal cells;
    // add/remove follow Hyprland's focused-or-first/last fallback rules.
    #[test]
    fn multi_master_add_promotes_and_splits_column() {
        let (mut manager, output) = manager();
        let w1 = manager.add_window(output, "kitty", "one").unwrap();
        let w2 = manager.add_window(output, "kitty", "two").unwrap();
        let w3 = manager.add_window(output, "kitty", "three").unwrap();
        // Focus w2 and promote it: implicit leader w1 is seeded, w2 joins.
        assert!(manager.focus_window(w2));
        assert!(manager.add_master());
        // inner 1916x1076 at (2,2); master column 1149 wide, halved: 538 each.
        let r1 = manager.window(w1).unwrap().target_rect;
        let r2 = manager.window(w2).unwrap().target_rect;
        let r3 = manager.window(w3).unwrap().target_rect;
        assert_eq!((r1.x, r1.y, r1.width, r1.height), (2, 2, 1149, 538));
        assert_eq!((r2.x, r2.y, r2.width, r2.height), (2, 540, 1149, 538));
        assert_eq!((r3.x, r3.width, r3.height), (1151, 767, 1076));
        // Removing the focused leader restores single-master geometry.
        assert!(manager.remove_master());
        let r1 = manager.window(w1).unwrap().target_rect;
        assert_eq!((r1.width, r1.height), (1149, 1076));
        // Below one leader: refused.
        assert!(!manager.remove_master());
    }

    #[test]
    fn multi_master_guards_and_top_row_split() {
        let (mut manager, output) = manager();
        let w1 = manager.add_window(output, "kitty", "one").unwrap();
        let w2 = manager.add_window(output, "kitty", "two").unwrap();
        // Two windows: adding a master would leave no stack — refused.
        assert!(manager.focus_window(w2));
        assert!(!manager.add_master());
        // Three windows on Top: leaders share the row width equally.
        let w3 = manager.add_window(output, "kitty", "three").unwrap();
        manager.set_master_orientation_on(output, MasterOrientation::Top);
        assert!(manager.focus_window(w3));
        assert!(manager.add_master());
        // Master row height = floor(1076*0.6)=645; widths 958 each (gap 0).
        assert_eq!(manager.window(w1).unwrap().target_rect.width, 958);
        assert_eq!(manager.window(w3).unwrap().target_rect.width, 958);
        assert_eq!(manager.window(w3).unwrap().target_rect.x, 960);
        let stack = manager.window(w2).unwrap().target_rect;
        assert_eq!(stack.width, 1916);
        assert_eq!(stack.y, 647);
        // Second add would leave no stack: refused.
        assert!(manager.focus_window(w2));
        assert!(!manager.add_master());
    }

    #[test]
    fn multi_master_dead_leader_reconciles_to_implicit() {
        let (mut manager, output) = manager();
        let w1 = manager.add_window(output, "kitty", "one").unwrap();
        let w2 = manager.add_window(output, "kitty", "two").unwrap();
        let w3 = manager.add_window(output, "kitty", "three").unwrap();
        assert!(manager.focus_window(w2));
        assert!(manager.add_master());
        assert!(manager.remove_window(w1).is_some());
        // w2 (explicit leader) is now the single master, full height.
        let r2 = manager.window(w2).unwrap().target_rect;
        assert_eq!((r2.x, r2.width, r2.height), (2, 1149, 1076));
        let _ = w3;
    }

    // e32s07t1 (rev 2, Hyprland algorithm + wrap): the winner is the largest
    // orthogonal intersection, and at an edge the arrow wraps to the far side
    // instead of dead-ending (operator decision 2026-12-19).
    #[test]
    fn directional_focus_walks_master_geometry_with_wrap() {
        let (mut manager, output) = manager();
        let master = manager.add_window(output, "kitty", "master").unwrap();
        let top = manager.add_window(output, "kitty", "top").unwrap();
        let bottom = manager.add_window(output, "kitty", "bottom").unwrap();
        assert_eq!(manager.focused_id(), Some(bottom));

        // Real neighbours first.
        assert!(manager.focus_direction(Direction::Left));
        assert_eq!(manager.focused_id(), Some(master));
        assert!(manager.focus_direction(Direction::Right));
        assert_eq!(
            manager.focused_id(),
            Some(top),
            "equal intersection tie -> first in order"
        );
        assert!(manager.focus_direction(Direction::Down));
        assert_eq!(manager.focused_id(), Some(bottom));
        assert!(manager.focus_direction(Direction::Up));
        assert_eq!(manager.focused_id(), Some(top));

        // Wrap: topmost + Up -> bottom-most; bottom + Down -> topmost.
        assert!(manager.focus_direction(Direction::Up));
        assert_eq!(manager.focused_id(), Some(bottom));
        assert!(manager.focus_direction(Direction::Down));
        assert_eq!(manager.focused_id(), Some(top));

        // Master spans full height: Left wraps into the stack column.
        assert!(manager.focus_window(master));
        assert!(manager.focus_direction(Direction::Left));
        assert_ne!(
            manager.focused_id(),
            Some(master),
            "left wraps to the far side"
        );
    }

    #[test]
    fn directional_focus_traverses_dwindle_grid() {
        let (mut manager, output) = manager();
        manager.set_tiling_layout(TilingLayout::Dwindle);
        let w1 = manager.add_window(output, "kitty", "one").unwrap();
        let w2 = manager.add_window(output, "kitty", "two").unwrap();
        let w3 = manager.add_window(output, "kitty", "three").unwrap();
        let w4 = manager.add_window(output, "kitty", "four").unwrap();
        // Shape: w1 left half; right half 2x2-ish [w2 top | w3 w4 bottom].
        // Assert direction-consistent invariants, not 1px tie-breaks.
        assert!(manager.focus_window(w1));
        assert!(manager.focus_direction(Direction::Right));
        let right = manager.focused_id().unwrap();
        assert!(right != w1, "right must leave the master half");
        assert!(manager.window(right).unwrap().target_rect.x >= 960);
        assert!(manager.focus_direction(Direction::Left));
        assert_eq!(
            manager.focused_id(),
            Some(w1),
            "left returns to the left half"
        );
        // Down from the top-right goes to the bottom row, Up comes back up.
        assert!(manager.focus_window(w2));
        assert!(manager.focus_direction(Direction::Down));
        let below = manager.focused_id().unwrap();
        assert!(below == w3 || below == w4);
        assert!(manager.window(below).unwrap().target_rect.y >= 540);
        assert!(manager.focus_direction(Direction::Up));
        assert_eq!(manager.focused_id(), Some(w2));
    }

    // e10s02t8: reset restores every split input on the output in one pass.
    #[test]
    fn reset_tiling_splits_restores_defaults() {
        let (mut manager, output) = manager();
        let master = manager.add_window(output, "kitty", "master").unwrap();
        let top = manager.add_window(output, "kitty", "top").unwrap();
        let _bottom = manager.add_window(output, "kitty", "bottom").unwrap();

        manager.set_master_ratio(output, 0.2);
        manager.set_stack_weights(output, vec![4.0, 1.0]);
        manager.set_equal_weights(output, vec![9.0, 1.0], vec![8.0, 2.0]);
        assert!((manager.output(output).unwrap().splits.master_ratio - 0.2).abs() < f64::EPSILON);

        manager.reset_tiling_splits(output);
        let splits = &manager.output(output).unwrap().splits;
        assert!((splits.master_ratio - 0.6).abs() < f64::EPSILON);
        assert!(splits.stack_weights.is_empty());
        assert!(splits.col_weights.is_empty());
        assert!(splits.row_weights.is_empty());
        assert_eq!(manager.window(master).unwrap().target_rect.width, 1149);
        assert_eq!(manager.window(top).unwrap().target_rect.height, 538);
    }

    #[test]
    fn workspace_move_keeps_windows_separate() {
        let (mut manager, output) = manager();
        let window = manager.add_window(output, "kitty", "one").unwrap();
        assert!(manager.add_workspace(output, 2, "2"));

        assert!(manager.move_window_to_workspace(window, 2));
        assert!(manager.workspace(1).unwrap().windows.is_empty());
        assert_eq!(manager.workspace(2).unwrap().windows, vec![window]);
        assert!(!manager.window(window).unwrap().focused);
    }

    #[test]
    fn floating_windows_do_not_take_a_tiled_slot() {
        let (mut manager, output) = manager();
        let tiled = manager.add_window(output, "kitty", "one").unwrap();
        let floating = manager.add_window(output, "kitty", "two").unwrap();
        assert!(manager.set_mode(floating, ClientMode::floating()));

        assert_eq!(manager.window(tiled).unwrap().target_rect.width, 1916);
        assert_eq!(
            manager.window(floating).unwrap().mode,
            ClientMode::floating()
        );
    }

    #[test]
    fn remove_output_moves_windows_to_survivor() {
        let (mut manager, first) = manager();
        let second = manager.add_output(
            "second",
            Rect {
                x: 1920,
                y: 0,
                width: 1280,
                height: 720,
            },
        );
        let window = manager.add_window(second, "kitty", "hotplug").unwrap();

        assert!(manager.remove_output(second));
        let window = manager.window(window).unwrap();
        assert_eq!(window.output, first);
        assert_eq!(window.target_rect.width, 1916);
        assert!(manager.output(second).is_none());
        assert!(!manager.remove_output(second));
    }

    #[test]
    fn cycle_focus_wraps_around() {
        let (mut manager, output) = manager();
        let first = manager.add_window(output, "kitty", "one").unwrap();
        let second = manager.add_window(output, "kitty", "two").unwrap();
        assert_eq!(manager.focused_id(), Some(second));

        assert!(manager.cycle_focus(1));
        assert_eq!(manager.focused_id(), Some(first));
        assert!(manager.cycle_focus(-1));
        assert_eq!(manager.focused_id(), Some(second));
    }

    #[test]
    fn alt_tab_global_cycles_across_workspaces() {
        let (mut manager, output) = manager();
        let first = manager.add_window(output, "kitty", "one").unwrap();
        let second = manager.add_window(output, "kitty", "two").unwrap();
        assert!(manager.add_workspace(output, 2, "2"));
        assert!(manager.move_window_to_workspace(first, 2));
        assert_eq!(manager.focused_id(), Some(second));
        assert_eq!(manager.output(output).unwrap().active_workspace, 1);

        // Workspace scope cannot leave the active workspace: only `second`
        // is a candidate there, so cycling lands on it again.
        assert!(manager.cycle_focus_scoped(1, FocusCycleScope::Workspace));
        assert_eq!(manager.focused_id(), Some(second));
        assert_eq!(manager.output(output).unwrap().active_workspace, 1);

        // Global scope reaches `first` and activates its workspace.
        assert!(manager.cycle_focus_scoped(1, FocusCycleScope::Global));
        assert_eq!(manager.focused_id(), Some(first));
        assert_eq!(manager.output(output).unwrap().active_workspace, 2);

        // It also wraps and follows the window back to workspace 1.
        assert!(manager.cycle_focus_scoped(1, FocusCycleScope::Global));
        assert_eq!(manager.focused_id(), Some(second));
        assert_eq!(manager.output(output).unwrap().active_workspace, 1);
    }

    #[test]
    fn alt_tab_restores_minimized_windows() {
        let (mut manager, output) = manager();
        let first = manager.add_window(output, "kitty", "one").unwrap();
        let second = manager.add_window(output, "kitty", "two").unwrap();
        let third = manager.add_window(output, "kitty", "three").unwrap();
        assert_eq!(manager.focused_id(), Some(third));
        assert!(manager.toggle_minimize(first));
        assert!(manager.window(first).unwrap().minimized);

        // first stays in the Alt+Tab snapshot; landing on it restores it.
        assert!(manager.alt_tab(1, FocusCycleScope::Global));
        assert_eq!(manager.focused_id(), Some(second));
        assert!(manager.alt_tab(1, FocusCycleScope::Global));
        assert_eq!(manager.focused_id(), Some(first));
        assert!(!manager.window(first).unwrap().minimized);
        assert!(!manager.window(second).unwrap().focused);
        assert!(!manager.window(third).unwrap().focused);
    }

    #[test]
    fn alt_tab_preview_snapshot_honors_scope_and_stays_stable() {
        let (mut manager, output) = manager();
        let first = manager.add_window(output, "kitty", "one").unwrap();
        let second = manager.add_window(output, "kitty", "two").unwrap();
        assert!(manager.add_workspace(output, 2, "2"));
        assert!(manager.move_window_to_workspace(first, 2));

        let workspace = manager.alt_tab_entries(FocusCycleScope::Workspace);
        assert_eq!(workspace, vec![second]);

        let global = manager.alt_tab_entries(FocusCycleScope::Global);
        assert_eq!(global.len(), 2);
        assert!(global.contains(&first));
        assert!(global.contains(&second));
        assert_eq!(manager.alt_tab_entries(FocusCycleScope::Global), global);
    }

    #[test]
    fn overview_activation_switches_workspace_and_restores_window() {
        let (mut manager, output) = manager();
        let id = manager.add_window(output, "kitty", "one").unwrap();
        assert!(manager.add_workspace(output, 2, "2"));
        assert!(manager.move_window_to_workspace(id, 2));
        assert!(manager.toggle_minimize(id));
        assert_eq!(manager.output(output).unwrap().active_workspace, 1);

        assert!(manager.focus_window_anywhere(id));
        assert_eq!(manager.output(output).unwrap().active_workspace, 2);
        assert_eq!(manager.focused_id(), Some(id));
        assert!(!manager.window(id).unwrap().minimized);
    }

    #[test]
    fn alt_tab_workspace_restores_minimized_windows() {
        let (mut manager, output) = manager();
        let first = manager.add_window(output, "kitty", "one").unwrap();
        let _second = manager.add_window(output, "kitty", "two").unwrap();
        let third = manager.add_window(output, "kitty", "three").unwrap();
        assert_eq!(manager.focused_id(), Some(third));
        assert!(manager.toggle_minimize(first));

        // Workspace scope also visits minimized windows on the active workspace.
        assert!(manager.alt_tab(-1, FocusCycleScope::Workspace));
        assert_eq!(manager.focused_id(), Some(first));
        assert!(!manager.window(first).unwrap().minimized);
    }

    #[test]
    fn focus_rank_tracks_mru_order() {
        let (mut manager, output) = manager();
        let first = manager.add_window(output, "kitty", "one").unwrap();
        let second = manager.add_window(output, "kitty", "two").unwrap();
        let third = manager.add_window(output, "kitty", "three").unwrap();
        assert_eq!(manager.focus_rank(third), 0);
        assert_eq!(manager.focus_rank(second), 1);
        assert_eq!(manager.focus_rank(first), 2);
        assert_eq!(manager.focus_rank(999), usize::MAX);
        assert!(manager.focus_window(first));
        assert_eq!(manager.focus_rank(first), 0);
        assert_eq!(manager.focus_rank(third), 1);
    }

    #[test]
    fn minimize_focused_window_moves_focus_to_previous_mru() {
        let (mut manager, output) = manager();
        let first = manager.add_window(output, "kitty", "one").unwrap();
        let second = manager.add_window(output, "kitty", "two").unwrap();
        let third = manager.add_window(output, "kitty", "three").unwrap();
        assert!(manager.focus_window(second));

        assert!(manager.toggle_minimize(second));
        assert!(manager.window(second).unwrap().minimized);
        assert!(!manager.window(second).unwrap().focused);
        assert_eq!(manager.focused_id(), Some(third));

        assert!(manager.toggle_minimize(second));
        assert!(!manager.window(second).unwrap().minimized);
        assert_eq!(manager.focused_id(), Some(second));
        assert_ne!(manager.focused_id(), Some(first));
    }

    #[test]
    fn alt_tab_walks_a_stable_mru_snapshot_until_alt_is_released() {
        let (mut manager, output) = manager();
        let first = manager.add_window(output, "kitty", "one").unwrap();
        let second = manager.add_window(output, "kitty", "two").unwrap();
        let third = manager.add_window(output, "kitty", "three").unwrap();
        let fourth = manager.add_window(output, "kitty", "four").unwrap();
        assert!(manager.focus_window(second));
        assert!(manager.focus_window(fourth));
        // MRU at Alt-down: fourth, second, third, first. Each focus updates
        // live history, but traversal must keep walking the snapshot.
        assert!(manager.alt_tab(1, FocusCycleScope::Workspace));
        assert_eq!(manager.focused_id(), Some(second));
        assert!(manager.alt_tab(1, FocusCycleScope::Workspace));
        assert_eq!(manager.focused_id(), Some(third));
        assert!(manager.alt_tab(1, FocusCycleScope::Workspace));
        assert_eq!(manager.focused_id(), Some(first));
        assert!(manager.alt_tab(-1, FocusCycleScope::Workspace));
        assert_eq!(manager.focused_id(), Some(third));

        manager.end_alt_tab();
        assert!(manager.alt_tab(1, FocusCycleScope::Workspace));
        assert_eq!(manager.focused_id(), Some(first));
    }

    #[test]
    fn swap_keeps_focus_and_exchanges_slots() {
        let (mut manager, output) = manager();
        let first = manager.add_window(output, "kitty", "one").unwrap();
        let second = manager.add_window(output, "kitty", "two").unwrap();
        let master_before = manager.window(first).unwrap().target_rect;

        assert!(manager.swap_focused(-1));
        assert_eq!(manager.focused_id(), Some(second));
        assert_eq!(manager.workspace(1).unwrap().windows, vec![second, first]);
        assert_ne!(manager.window(first).unwrap().target_rect, master_before);
    }

    #[test]
    fn moving_the_focused_window_refocuses_the_rest() {
        let (mut manager, output) = manager();
        let first = manager.add_window(output, "kitty", "one").unwrap();
        let second = manager.add_window(output, "kitty", "two").unwrap();
        assert!(manager.add_workspace(output, 2, "2"));
        assert_eq!(manager.focused_id(), Some(second));

        assert!(manager.move_window_to_workspace(second, 2));
        assert_eq!(manager.focused_id(), Some(first));
        assert!(!manager.window(second).unwrap().focused);
    }

    #[test]
    fn fullscreen_fills_the_output_and_returns_to_tiled() {
        let (mut manager, output) = manager();
        let first = manager.add_window(output, "kitty", "one").unwrap();
        let second = manager.add_window(output, "kitty", "two").unwrap();
        assert_eq!(manager.window(second).unwrap().target_rect.width, 767);

        assert!(manager.toggle_fullscreen(second));
        assert_eq!(
            manager.window(second).unwrap().mode,
            ClientMode::fullscreen()
        );
        assert_eq!(manager.window(second).unwrap().target_rect.width, 1920);

        assert!(manager.toggle_fullscreen(second));
        assert_eq!(manager.window(second).unwrap().mode, ClientMode::tiled());
        assert_eq!(manager.window(first).unwrap().target_rect.width, 1149);
    }

    #[test]
    fn workspace_relative_wraps_within_one_output() {
        let (mut manager, output) = manager();
        let _ = manager.add_window(output, "kitty", "one").unwrap();
        assert!(manager.add_workspace(output, 2, "2"));

        assert_eq!(manager.focus_workspace_relative(1), Some(2));
        assert_eq!(manager.focus_workspace_relative(1), Some(1));
        assert_eq!(manager.focus_workspace_relative(-1), Some(2));
    }

    #[test]
    fn gap_insets_tiled_windows() {
        let (mut manager, output) = manager();
        manager.set_outer(10);
        manager.set_inner(10);
        let first = manager.add_window(output, "kitty", "one").unwrap();
        let second = manager.add_window(output, "kitty", "two").unwrap();

        // Master should be inset by gap from output edge (plus 2px border).
        let m = manager.window(first).unwrap().target_rect;
        assert_eq!(m.x, 12);
        assert_eq!(m.y, 12);
        assert_eq!(m.width, 1137); // inner.width = 1896, 1896*3/5 = 1137
        assert_eq!(m.height, 1056); // 1080 - 20 - 4

        // Stack window should be to the right, after inner gap from master.
        // No gaps between stack windows — they fill full height.
        let s = manager.window(second).unwrap().target_rect;
        assert_eq!(s.x, 12 + 1137 + 10); // inner.x + master_width + inner_gap
        assert_eq!(s.y, 12); // inner.y (no gap offset for single stack window)
        assert_eq!(s.width, 749); // 1896 - 1137 - 10
        assert_eq!(s.height, 1056); // full inner height
    }

    #[test]
    fn gap_between_stack_windows() {
        let (mut manager, output) = manager();
        manager.set_outer(10);
        manager.set_inner(10);
        let master = manager.add_window(output, "kitty", "one").unwrap();
        let s1 = manager.add_window(output, "kitty", "two").unwrap();
        let s2 = manager.add_window(output, "kitty", "three").unwrap();
        let s3 = manager.add_window(output, "kitty", "four").unwrap();

        manager.arrange_output(output);

        let m = manager.window(master).unwrap().target_rect;
        assert_eq!(m.x, 12);
        assert_eq!(m.y, 12);
        assert_eq!(m.width, 1137); // inner.width = 1896, 1896*3/5 = 1137
        assert_eq!(m.height, 1056); // full inner height

        // 3 stack windows with inner gaps between them.
        // inner.height = 1056, gap_v = 10 + 0 = 10 (titlebar_height = 0)
        // total_gap_v = 10 * 2 = 20
        // cell_h = (1056 - 20) / 3 = 345
        // positions: y=12, y=12+355, y=12+710
        let expected_h = (1056 - 20) / 3;
        let expected_y1 = 12;
        let expected_y2 = 12 + expected_h + 10;
        let expected_y3 = 12 + 2 * (expected_h + 10);

        let w1 = manager.window(s1).unwrap().target_rect;
        assert_eq!(w1.x, 12 + 1137 + 10);
        assert_eq!(w1.y, expected_y1);
        assert_eq!(w1.width, 749);
        assert_eq!(w1.height, expected_h);

        let w2 = manager.window(s2).unwrap().target_rect;
        assert_eq!(w2.x, 12 + 1137 + 10);
        assert_eq!(w2.y, expected_y2 as i32);
        assert_eq!(w2.width, 749);
        assert_eq!(w2.height, expected_h);

        let w3 = manager.window(s3).unwrap().target_rect;
        assert_eq!(w3.x, 12 + 1137 + 10);
        assert_eq!(w3.y, expected_y3 as i32);
        assert_eq!(w3.width, 749);
        assert_eq!(w3.height, expected_h);
    }

    // e32s01t1: master orientation — the master area can hug any edge, not
    // just the left one it has been glued to since the dawn of windows[0].
    #[test]
    fn master_orientation_right_mirrors_left() {
        let (mut manager, output) = manager();
        manager.set_outer(10);
        manager.set_inner(10);
        let master = manager.add_window(output, "kitty", "one").unwrap();
        let stack = manager.add_window(output, "kitty", "two").unwrap();
        manager.set_master_orientation_on(output, MasterOrientation::Right);

        // inner: x=12 y=12 w=1896 h=1056; master share = floor(1896*0.6)=1137.
        let m = manager.window(master).unwrap().target_rect;
        assert_eq!(m.x, 771); // 12 + 1896 - 1137: hugging the right edge
        assert_eq!(m.y, 12);
        assert_eq!(m.width, 1137);
        assert_eq!(m.height, 1056);
        let s = manager.window(stack).unwrap().target_rect;
        assert_eq!(s.x, 12);
        assert_eq!(s.width, 749); // 1896 - 1137 - inner_gap
        assert_eq!(s.height, 1056);
    }

    #[test]
    fn master_orientation_top_and_bottom_lay_stack_horizontally() {
        let (mut manager, output) = manager();
        manager.set_outer(10);
        manager.set_inner(10);
        let master = manager.add_window(output, "kitty", "one").unwrap();
        let s1 = manager.add_window(output, "kitty", "two").unwrap();
        let s2 = manager.add_window(output, "kitty", "three").unwrap();

        // master share along Y: floor(1056*0.6)=633; stack row gets 413.
        manager.set_master_orientation_on(output, MasterOrientation::Top);
        let m = manager.window(master).unwrap().target_rect;
        assert_eq!((m.x, m.y, m.width, m.height), (12, 12, 1896, 633));
        let a = manager.window(s1).unwrap().target_rect;
        let b = manager.window(s2).unwrap().target_rect;
        // Horizontal stack: cells share the width, inner_gap between them.
        assert_eq!((a.x, a.y, a.width, a.height), (12, 655, 943, 413));
        assert_eq!((b.x, b.y, b.width, b.height), (965, 655, 943, 413));

        manager.set_master_orientation_on(output, MasterOrientation::Bottom);
        let m = manager.window(master).unwrap().target_rect;
        assert_eq!((m.x, m.y, m.width, m.height), (12, 435, 1896, 633));
        let a = manager.window(s1).unwrap().target_rect;
        assert_eq!((a.x, a.y, a.width, a.height), (12, 12, 943, 413));
    }

    #[test]
    fn master_orientation_single_window_and_left_default_fill_inner() {
        let (mut manager, output) = manager();
        manager.set_outer(10);
        manager.set_inner(10);
        let only = manager.add_window(output, "kitty", "one").unwrap();
        for orientation in [
            MasterOrientation::Left,
            MasterOrientation::Right,
            MasterOrientation::Top,
            MasterOrientation::Bottom,
        ] {
            manager.set_master_orientation_on(output, orientation);
            let r = manager.window(only).unwrap().target_rect;
            assert_eq!(
                (r.x, r.y, r.width, r.height),
                (12, 12, 1896, 1056),
                "{orientation:?}"
            );
        }
        // Left-default geometry is covered by lays_out_master_and_stack.
    }

    #[test]
    fn window_rule_assigns_workspace() {
        let (mut manager, output) = manager();
        manager.add_window_rule(WindowRule {
            app_id: "kitty".into(),
            workspace: Some(2),
            mode: None,
        });
        assert!(manager.add_workspace(output, 2, "2"));
        let id = manager.add_window(output, "kitty", "one").unwrap();
        assert_eq!(manager.window(id).unwrap().workspace, 2);
    }

    #[test]
    fn window_rule_assigns_mode() {
        let (mut manager, output) = manager();
        manager.add_window_rule(WindowRule {
            app_id: "fuzzel".into(),
            workspace: None,
            mode: Some(ClientMode::floating()),
        });
        let id = manager.add_window(output, "fuzzel", "one").unwrap();
        assert_eq!(manager.window(id).unwrap().mode, ClientMode::floating());
    }

    // e08s01t3 — small work areas must not underflow floating placement.
    // In debug builds `600u32 - 640u32` panics; in release it wraps into a
    // gigantic offset. Neither is a place anyone wants to put a window.
    #[test]
    fn floating_target_no_underflow_on_small_work_area() {
        let mut manager = WindowManager::new();
        manager.set_outer(0);
        manager.set_inner(0);
        let output = manager.add_output(
            "small",
            Rect {
                x: 0,
                y: 0,
                width: 600,
                height: 400,
            },
        );
        manager.work_area = Some(Rect {
            x: 0,
            y: 0,
            width: 600,
            height: 400,
        });
        manager.add_window_rule(WindowRule {
            app_id: "fuzzel".into(),
            workspace: None,
            mode: Some(ClientMode::floating()),
        });

        // Must not panic, and the target must fit inside the tiny work area.
        let id = manager
            .add_window(output, "fuzzel", "menu")
            .expect("floating window");
        let r = manager.window(id).unwrap().target_rect;
        assert!(
            r.width <= 600 && r.height <= 400,
            "floating target must fit work area, got {r:?}"
        );
        assert!(
            r.width > 0 && r.height > 0,
            "floating target must have area"
        );
        assert!(
            r.x >= 0 && r.y >= 0,
            "floating target must stay on screen, got {r:?}"
        );
    }

    #[test]
    fn window_rule_no_match_keeps_default() {
        let (mut manager, output) = manager();
        manager.add_window_rule(WindowRule {
            app_id: "other".into(),
            workspace: Some(2),
            mode: Some(ClientMode::floating()),
        });
        let id = manager.add_window(output, "kitty", "one").unwrap();
        assert_eq!(manager.window(id).unwrap().workspace, 1); // default active workspace
        assert_eq!(manager.window(id).unwrap().mode, ClientMode::tiled()); // default Hyprland mode
    }

    #[test]
    fn focusing_floating_window_keeps_stack_order_for_cycling() {
        let (mut manager, output) = manager();
        let first = manager.add_window(output, "kitty", "one").unwrap();
        let second = manager.add_window(output, "kitty", "two").unwrap();
        manager.set_mode(first, ClientMode::floating());
        manager.set_mode(second, ClientMode::floating());
        assert_eq!(manager.workspace(1).unwrap().windows, vec![first, second]);
        // focusing a floating window focuses it without reordering the stack,
        // so focus cycling keeps a stable order over all windows.
        assert!(manager.focus_window(first));
        assert_eq!(manager.focused_id(), Some(first));
        assert_eq!(manager.workspace(1).unwrap().windows, vec![first, second]);
        // cycle_focus visits floating windows too.
        assert!(manager.cycle_focus(1));
        assert_eq!(manager.focused_id(), Some(second));
        assert!(manager.cycle_focus(1));
        assert_eq!(manager.focused_id(), Some(first));
    }

    #[test]
    fn titlebar_button_at_maps_close_maximize_minimize() {
        // 100px-wide window at x=50, 30px titlebar, 2px padding and 3px gap:
        // button size 26. Close [122, 148), maximize [93, 119), minimize [64, 90).
        let rect = Rect {
            x: 50,
            y: 100,
            width: 100,
            height: 200,
        };
        let right = 150.0;
        let mid = |x: f64| (x, 85.0);
        assert_eq!(
            titlebar_button_at_point(rect, 30, mid(right - 4.0)),
            Some(TitlebarButton::Close)
        );
        assert_eq!(
            titlebar_button_at_point(rect, 30, mid(right - 33.0)),
            Some(TitlebarButton::Maximize)
        );
        assert_eq!(
            titlebar_button_at_point(rect, 30, mid(right - 65.0)),
            Some(TitlebarButton::Minimize)
        );
        // Padding is dead space: 2px from the right edge is no longer Close.
        assert_eq!(titlebar_button_at_point(rect, 30, mid(right - 2.0)), None);
        // Left of the buttons: free titlebar area (drag zone), not a button.
        assert_eq!(titlebar_button_at_point(rect, 30, mid(52.0)), None);
        // Outside the window rect entirely.
        assert_eq!(titlebar_button_at_point(rect, 30, mid(150.0)), None);
        assert_eq!(titlebar_button_at_point(rect, 30, mid(49.0)), None);
        // No titlebar, no buttons.
        assert_eq!(titlebar_button_at_point(rect, 0, mid(right - 4.0)), None);
    }

    #[test]
    fn titlebar_buttons_are_padded_and_do_not_overlap() {
        let rect = Rect {
            x: 50,
            y: 100,
            width: 100,
            height: 200,
        };
        let buttons = titlebar_buttons(rect, 30).unwrap();
        // 2px padding on every side of the 30px strip.
        assert_eq!(buttons.close.y, 72);
        assert_eq!(buttons.close.height, 26);
        assert_eq!(buttons.close.y + buttons.close.height as i32, 98);
        assert_eq!(buttons.close.x + buttons.close.width as i32, 148);
        // 3px gaps, no overlap.
        assert_eq!(
            buttons.maximize.x + buttons.maximize.width as i32 + 3,
            buttons.close.x
        );
        assert_eq!(
            buttons.minimize.x + buttons.minimize.width as i32 + 3,
            buttons.maximize.x
        );
    }

    #[test]
    fn titlebar_button_hover_respects_vertical_padding() {
        let rect = Rect {
            x: 50,
            y: 100,
            width: 100,
            height: 200,
        };
        let buttons = titlebar_buttons(rect, 30).unwrap();
        let centre = (buttons.close.x as f64 + 13.0, buttons.close.y as f64 + 13.0);
        assert_eq!(
            titlebar_button_at_point(rect, 30, centre),
            Some(TitlebarButton::Close)
        );
        // In the padding band above the buttons: hover must not fire, or the
        // highlight would promise a target the click cannot reach.
        assert_eq!(titlebar_button_at_point(rect, 30, (centre.0, 71.0)), None);
    }

    #[test]
    fn titlebar_too_short_for_padded_buttons_has_none() {
        let rect = Rect {
            x: 50,
            y: 100,
            width: 100,
            height: 200,
        };
        assert!(titlebar_buttons(rect, 2 * super::TITLEBAR_BUTTON_PADDING).is_none());
        assert!(titlebar_buttons(rect, 0).is_none());
    }

    #[test]
    fn toggle_maximized_saves_and_restores_rect() {
        let (mut manager, output) = manager();
        let window = manager.add_window(output, "kitty", "one").unwrap();
        let before = manager.window(window).unwrap().target_rect;

        assert!(manager.toggle_maximized(window));
        assert_eq!(
            manager.window(window).unwrap().mode,
            ClientMode::maximized()
        );

        assert!(manager.toggle_maximized(window));
        let w = manager.window(window).unwrap();
        // e09s01: unmaximizing preserves the original placement (Tiled here),
        // rather than forcing Floating.
        assert_eq!(w.mode, ClientMode::tiled());
        assert_eq!(w.target_rect, before);
    }

    #[test]
    fn toggle_maximized_off_queues_window_mode() {
        let (mut manager, output) = manager();
        let window = manager.add_window(output, "kitty", "one").unwrap();
        assert!(manager.toggle_maximized(window));
        let _ = manager.events.flush();
        assert!(manager.toggle_maximized(window));
        let events = output_events(&manager);
        assert!(
            events.iter().any(|(kind, data)| {
                *kind == EventKind::WindowMode && data["maximized"] == false
            }),
            "un-maximize must queue WindowMode, got {events:?}"
        );
    }

    #[test]
    fn toggle_maximized_restore_forces_size_configure() {
        let (mut manager, output) = manager();
        let window = manager.add_window(output, "kitty", "one").unwrap();
        manager.set_mode(window, ClientMode::floating());
        let original = Rect {
            x: 100,
            y: 100,
            width: 400,
            height: 300,
        };
        manager.set_window_rect(window, original);
        // The client acknowledged the original size (what apply_layout does).
        manager.set_rect(window, original);

        assert!(manager.toggle_maximized(window));
        let maximized = manager.window(window).unwrap().target_rect;
        assert!(maximized.width > original.width);
        // Client acknowledged the maximized size.
        manager.set_rect(window, maximized);

        assert!(manager.toggle_maximized(window));
        let w = manager.window(window).unwrap();
        assert_eq!(w.mode, ClientMode::floating());
        assert_eq!(
            w.target_rect, original,
            "geometry returns to the saved rect"
        );
        // BUG-2026-11-19T235000 (restore half): if apply_layout thinks the
        // geometry is already applied it sends no configure, so the frame
        // shrinks and the client stays at the maximized size. A restore must
        // leave a pending size change for apply_layout to push.
        assert_ne!(
            w.rect, w.target_rect,
            "restore must leave a pending configure so the client resizes back"
        );
    }

    #[test]
    fn set_window_meta_updates_app_id_and_title() {
        let (mut manager, output) = manager();
        let window = manager.add_window(output, "kitty", "one").unwrap();

        assert!(manager.set_window_meta(window, "firefox".into(), "Home Page".into()));
        let w = manager.window(window).unwrap();
        assert_eq!(w.app_id, "firefox");
        assert_eq!(w.title, "Home Page");

        assert!(!manager.set_window_meta(999, "x".into(), "y".into()));
    }

    #[test]
    fn workspace_remains_without_windows() {
        let (mut manager, output) = manager();
        assert!(manager.add_workspace(output, 2, "two"));
        let window = manager.add_window(output, "kitty", "one").unwrap();
        manager.remove_window(window);

        assert!(manager.workspace(2).is_some());
        assert_eq!(manager.workspace(2).unwrap().windows, Vec::<u64>::new());
    }

    #[test]
    fn closing_focused_window_focuses_last_window_in_same_workspace() {
        let (mut manager, output) = manager();
        let first = manager.add_window(output, "kitty", "one").unwrap();
        let _second = manager.add_window(output, "kitty", "two").unwrap();
        let third = manager.add_window(output, "kitty", "three").unwrap();
        assert!(manager.focus_window(first));
        assert_eq!(manager.focused_id(), Some(first));

        assert!(manager.remove_window(first).is_some());

        assert_eq!(
            manager.focused_id(),
            Some(third),
            "closing the focused window must hand focus to the last window in the workspace"
        );
        assert!(manager.window(third).unwrap().focused);
        assert_eq!(manager.workspace(1).unwrap().focused, Some(third));
    }

    #[test]
    fn closing_focused_window_prefers_its_workspace_over_other_outputs() {
        let (mut manager, output) = manager();
        let first = manager.add_window(output, "kitty", "one").unwrap();
        let same_workspace = manager.add_window(output, "kitty", "two").unwrap();
        let second_output = manager.add_output(
            "second",
            Rect {
                x: 1920,
                y: 0,
                width: 1280,
                height: 720,
            },
        );
        let other = manager.add_window(second_output, "kitty", "other").unwrap();
        assert_eq!(manager.focused_id(), Some(other));
        assert!(manager.focus_window(first));

        assert!(manager.remove_window(first).is_some());

        assert_eq!(
            manager.focused_id(),
            Some(same_workspace),
            "focus must stay in the closed window's workspace, not jump outputs"
        );
        assert!(!manager.window(other).unwrap().focused);
    }

    #[test]
    fn closing_unfocused_window_keeps_focus() {
        let (mut manager, output) = manager();
        let first = manager.add_window(output, "kitty", "one").unwrap();
        let _second = manager.add_window(output, "kitty", "two").unwrap();
        let third = manager.add_window(output, "kitty", "three").unwrap();
        assert_eq!(manager.focused_id(), Some(third));

        assert!(manager.remove_window(first).is_some());

        assert_eq!(manager.focused_id(), Some(third));
        assert!(manager.window(third).unwrap().focused);
    }

    #[test]
    fn closing_last_window_clears_focus() {
        let (mut manager, output) = manager();
        let only = manager.add_window(output, "kitty", "one").unwrap();

        assert!(manager.remove_window(only).is_some());

        assert_eq!(manager.focused_id(), None);
        assert_eq!(manager.workspace(1).unwrap().focused, None);
    }

    #[test]
    fn focus_workspace_rejects_foreign_output() {
        let (mut manager, output) = manager();
        let second = manager.add_output(
            "second",
            Rect {
                x: 1920,
                y: 0,
                width: 1280,
                height: 720,
            },
        );
        assert!(manager.add_workspace(second, 3, "three"));

        assert!(!manager.focus_workspace(output, 3));
        assert_eq!(manager.output(output).unwrap().active_workspace, 1);
    }

    // BUG-2026-11-24-SIZE-NEGOTIATION: a client that commits a buffer bigger or
    // smaller than its tiled frame is not fitting. Both directions must ask for
    // a new configure, bounded by a retry budget and spaced out so a burst of
    // queued commits cannot spend the whole budget before the client reacts.
    const SIZE_TARGET: Rect = Rect {
        x: 0,
        y: 0,
        width: 800,
        height: 600,
    };

    #[test]
    fn size_action_resends_when_the_buffer_is_oversized() {
        assert_eq!(
            size_action(SIZE_TARGET, (1024, 768), 0, None),
            SizeAction::Resend
        );
    }

    #[test]
    fn size_action_resends_when_the_buffer_is_undersized() {
        // Craft apps map at 1440x900 inside a larger tiled frame. Accepting that
        // as "fitting" leaves the rest of the frame blank forever.
        assert_eq!(
            size_action(SIZE_TARGET, (640, 480), 0, None),
            SizeAction::Resend
        );
        assert_eq!(
            size_action(SIZE_TARGET, (800, 599), 0, None),
            SizeAction::Resend
        );
    }

    #[test]
    fn size_action_stops_after_the_resend_budget() {
        for buffer in [(1024, 768), (640, 480)] {
            assert_eq!(
                size_action(SIZE_TARGET, buffer, MAX_SIZE_RESENDS, None),
                SizeAction::None
            );
            assert_eq!(
                size_action(SIZE_TARGET, buffer, MAX_SIZE_RESENDS + 1, None),
                SizeAction::None
            );
        }
    }

    #[test]
    fn size_action_resets_only_on_an_exact_match() {
        assert_eq!(
            size_action(SIZE_TARGET, (800, 600), 2, None),
            SizeAction::ResetBudget
        );
        assert_eq!(
            size_action(SIZE_TARGET, (800, 600), 0, None),
            SizeAction::None
        );
    }

    #[test]
    fn size_action_never_resets_a_mismatched_commit() {
        for buffer in [(1024, 768), (640, 480), (800, 599), (799, 600)] {
            for resends in 0..=MAX_SIZE_RESENDS + 1 {
                assert_ne!(
                    size_action(SIZE_TARGET, buffer, resends, None),
                    SizeAction::ResetBudget
                );
            }
        }
    }

    #[test]
    fn size_action_ignores_unlaid_out_windows_but_resends_for_missing_buffer() {
        // Not laid out yet: nothing to negotiate, never spend budget.
        let unlaid_out = Rect {
            x: 0,
            y: 0,
            width: 0,
            height: 0,
        };
        assert_eq!(
            size_action(unlaid_out, (1440, 900), 0, None),
            SizeAction::None
        );
        assert_eq!(size_action(unlaid_out, (0, 0), 0, None), SizeAction::None);
        // A target exists but no buffer has arrived yet (GTK's first commit may
        // carry a tiny buffer or none at all): ask the client to commit, bounded
        // by the same retry budget as any other mismatch.
        assert_eq!(
            size_action(SIZE_TARGET, (0, 0), 0, None),
            SizeAction::Resend
        );
        assert_eq!(
            size_action(SIZE_TARGET, (0, 600), 0, None),
            SizeAction::Resend
        );
    }

    #[test]
    fn size_action_stops_resending_missing_buffer_after_budget() {
        assert_eq!(
            size_action(SIZE_TARGET, (0, 0), MAX_SIZE_RESENDS, None),
            SizeAction::None
        );
        assert_eq!(
            size_action(SIZE_TARGET, (0, 600), MAX_SIZE_RESENDS + 1, None),
            SizeAction::None
        );
    }

    #[test]
    fn size_action_defers_missing_buffer_resend_inside_burst() {
        assert_eq!(
            size_action(SIZE_TARGET, (0, 0), 1, Some(Duration::from_millis(1))),
            SizeAction::Throttled
        );
        assert_eq!(
            size_action(SIZE_TARGET, (0, 0), 1, None),
            SizeAction::Resend
        );
    }

    #[test]
    fn size_action_defers_a_resend_inside_the_same_burst() {
        // Three queued commits landed within 0.5 ms and burned the whole budget
        // before the client could answer the first configure.
        assert_eq!(
            size_action(SIZE_TARGET, (640, 480), 1, Some(Duration::from_millis(1))),
            SizeAction::Throttled
        );
        assert_eq!(
            size_action(SIZE_TARGET, (640, 480), 1, Some(SIZE_RESEND_INTERVAL)),
            SizeAction::Resend
        );
        assert_eq!(
            size_action(SIZE_TARGET, (640, 480), 1, None),
            SizeAction::Resend
        );
    }

    #[test]
    fn size_action_resets_even_inside_the_burst_window() {
        assert_eq!(
            size_action(SIZE_TARGET, (800, 600), 1, Some(Duration::from_millis(1))),
            SizeAction::ResetBudget
        );
    }

    #[test]
    fn fill_scale_grows_an_undersized_buffer_to_the_frame() {
        assert_eq!(fill_scale(SIZE_TARGET, (640, 480)), (1.25, 1.25));
    }

    #[test]
    fn fill_scale_shrinks_an_oversized_buffer_to_the_frame() {
        assert_eq!(fill_scale(SIZE_TARGET, (1600, 1200)), (0.5, 0.5));
    }

    #[test]
    fn fill_scale_is_neutral_for_matching_and_invalid_input() {
        assert_eq!(fill_scale(SIZE_TARGET, (800, 600)), (1.0, 1.0));
        assert_eq!(fill_scale(SIZE_TARGET, (0, 0)), (1.0, 1.0));
        assert_eq!(fill_scale(Rect::default(), (640, 480)), (1.0, 1.0));
    }

    #[test]
    fn client_size_prefers_window_geometry_over_shadow_padded_buffer() {
        // GTK CSD: frame 1190x769, buffer 1240x819 (25px shadow per side).
        // The geometry is what the configure sized, so it must win; otherwise
        // fill_scale shrinks the window by the shadow ratio
        // (BUG-2026-12-01T-00-00-00-GTK-RENDERING).
        assert_eq!(client_size((1240, 819), Some((1190, 769))), (1190, 769));
        assert_eq!(
            fill_scale(SIZE_TARGET, client_size((1000, 750), Some((800, 600)))),
            (1.0, 1.0)
        );
    }

    #[test]
    fn client_size_falls_back_to_buffer_without_geometry() {
        assert_eq!(client_size((800, 600), None), (800, 600));
        // A zero-sized geometry is "not published", not a zero window.
        assert_eq!(client_size((800, 600), Some((0, 0))), (800, 600));
    }

    #[test]
    fn size_resend_clears_the_rect_and_counts_the_attempt() {
        let (mut manager, output) = manager();
        let window = manager.add_window(output, "wordcraft", "doc").unwrap();
        manager.set_rect(window, manager.window(window).unwrap().target_rect);
        assert!(manager.note_size_resend(window));
        // Clearing `rect` is what makes apply_layout resend the size.
        assert_eq!(manager.window(window).unwrap().rect.width, 0);
        assert_eq!(manager.window(window).unwrap().size_resends, 1);
        assert!(manager.window(window).unwrap().last_size_resend.is_some());
    }

    #[test]
    fn size_resend_budget_is_bounded() {
        let (mut manager, output) = manager();
        let window = manager.add_window(output, "wordcraft", "doc").unwrap();
        for _ in 0..MAX_SIZE_RESENDS {
            assert!(manager.note_size_resend(window));
        }
        assert!(!manager.note_size_resend(window));
    }

    #[test]
    fn matching_commit_resets_size_resend_budget() {
        let (mut manager, output) = manager();
        let window = manager.add_window(output, "wordcraft", "doc").unwrap();
        assert!(manager.note_size_resend(window));
        manager.clear_size_resends(window);
        assert_eq!(manager.window(window).unwrap().size_resends, 0);
    }

    #[test]
    fn arrange_output_only_arranges_active_workspace() {
        let (mut manager, output) = manager();
        manager.set_outer(0);
        manager.set_inner(0);
        let w1 = manager.add_window(output, "kitty", "one").unwrap();
        assert!(manager.add_workspace(output, 2, "two"));
        let w2 = manager.add_window(output, "kitty", "two").unwrap();
        assert!(manager.move_window_to_workspace(w2, 2));

        manager.arrange_output(output);

        let rect1 = manager.window(w1).unwrap().target_rect;
        assert_ne!(rect1.width, 0);
        let rect2 = manager.window(w2).unwrap().target_rect;
        assert_eq!(rect2.width, 0);
        assert_eq!(rect2.height, 0);
    }

    #[test]
    fn floating_window_on_inactive_workspace_not_tiled() {
        let (mut manager, output) = manager();
        manager.set_outer(0);
        manager.set_inner(0);
        let w1 = manager.add_window(output, "kitty", "one").unwrap();
        assert!(manager.add_workspace(output, 2, "two"));
        let w2 = manager.add_window(output, "kitty", "two").unwrap();
        manager.set_mode(w2, ClientMode::floating());
        let w2_rect = manager.window(w2).unwrap().target_rect;
        assert!(manager.move_window_to_workspace(w2, 2));

        manager.arrange_output(output);

        // w1 is the only tiled window on active workspace 1 -> full width
        assert_eq!(manager.window(w1).unwrap().target_rect.width, 1916);
        // w2 is floating on workspace 2 -> the tiler never touches it, so it
        // keeps the rect it owned before the move (BUG-2026-12-16T111507).
        assert_eq!(manager.window(w2).unwrap().target_rect, w2_rect);
        assert_ne!(w2_rect.width, 0);
    }

    #[test]
    fn floating_window_moved_to_workspace_keeps_rect_and_hit_test() {
        // BUG-2026-12-16T111507: a floating window owns its rect (the tiler
        // never assigns one), so moving it must not zero that rect — a
        // zeroed floating window can never be rendered or clicked again.
        let (mut manager, output) = manager();
        let w = manager.add_window(output, "kitty", "one").unwrap();
        assert!(manager.set_mode(w, ClientMode::floating()));
        manager.set_window_rect(
            w,
            Rect {
                x: 100,
                y: 80,
                width: 640,
                height: 480,
            },
        );
        assert!(manager.add_workspace(output, 2, "two"));

        assert!(manager.move_window_to_workspace(w, 2));
        assert!(manager.focus_workspace(output, 2));

        let rect = manager.window(w).unwrap().target_rect;
        assert_eq!(
            rect,
            Rect {
                x: 100,
                y: 80,
                width: 640,
                height: 480
            }
        );
        let center = (
            rect.x as f64 + rect.width as f64 / 2.0,
            rect.y as f64 + rect.height as f64 / 2.0,
        );
        assert_eq!(manager.surface_under(center).map(|(id, _)| id), Some(w));
    }

    #[test]
    fn tiled_window_moved_to_workspace_regains_rect_on_switch() {
        // Characterization: tiled rects are arrange-owned, so a moved tiled
        // window holds a zero rect only until its workspace becomes active.
        let (mut manager, output) = manager();
        let w = manager.add_window(output, "kitty", "one").unwrap();
        assert!(manager.add_workspace(output, 2, "two"));

        assert!(manager.move_window_to_workspace(w, 2));
        assert_eq!(manager.window(w).unwrap().target_rect.width, 0);

        assert!(manager.focus_workspace(output, 2));
        let rect = manager.window(w).unwrap().target_rect;
        assert!(rect.width > 0 && rect.height > 0);
        let center = (
            rect.x as f64 + rect.width as f64 / 2.0,
            rect.y as f64 + rect.height as f64 / 2.0,
        );
        assert_eq!(manager.surface_under(center).map(|(id, _)| id), Some(w));
    }

    #[test]
    fn equal_split_single_window_fills_rect() {
        let rect = Rect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
        };
        let mut assigned: Vec<(u64, Rect)> = Vec::new();
        equal_split(&mut assigned, &[1], rect, 0, 0, None, None);

        assert_eq!(assigned.len(), 1);
        assert_eq!(assigned[0].0, 1);
        assert_eq!(
            assigned[0].1,
            Rect {
                x: 0,
                y: 0,
                width: 1920,
                height: 1080
            }
        );
    }

    #[test]
    fn equal_split_two_windows_split_vertically() {
        let rect = Rect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
        };
        let mut assigned: Vec<(u64, Rect)> = Vec::new();
        equal_split(&mut assigned, &[1, 2], rect, 0, 0, None, None);

        assert_eq!(assigned.len(), 2);
        assert_eq!(assigned[0].1.x, 0);
        assert_eq!(assigned[0].1.width, 960);
        assert_eq!(assigned[1].1.x, 960);
        assert_eq!(assigned[1].1.width, 960);
        assert_eq!(assigned[0].1.y, 0);
        assert_eq!(assigned[0].1.height, 1080);
        assert_eq!(assigned[1].1.y, 0);
        assert_eq!(assigned[1].1.height, 1080);
    }

    #[test]
    fn equal_split_three_windows_equal_size() {
        let rect = Rect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
        };
        let mut assigned: Vec<(u64, Rect)> = Vec::new();
        equal_split(&mut assigned, &[1, 2, 3], rect, 0, 0, None, None);

        assert_eq!(assigned.len(), 3);
        // All windows should have the same width and height
        let w = assigned[0].1.width;
        let h = assigned[0].1.height;
        for (_, r) in &assigned {
            assert_eq!(r.width, w, "window widths not equal");
            assert_eq!(r.height, h, "window heights not equal");
        }
        // All rects should be non-overlapping and within bounds
        for (_, r) in &assigned {
            assert!(r.x >= 0 && r.y >= 0);
            assert!(r.x + r.width as i32 <= 1920);
            assert!(r.y + r.height as i32 <= 1080);
        }
        // 3 windows in 2x2 grid: one cell empty, windows at (0,0),(960,0),(0,540)
        assert_eq!(
            assigned[0].1,
            Rect {
                x: 0,
                y: 0,
                width: 960,
                height: 540
            }
        );
        assert_eq!(
            assigned[1].1,
            Rect {
                x: 960,
                y: 0,
                width: 960,
                height: 540
            }
        );
        assert_eq!(
            assigned[2].1,
            Rect {
                x: 0,
                y: 540,
                width: 960,
                height: 540
            }
        );
    }

    #[test]
    fn arrange_output_uses_equal_when_tiling_layout_equal() {
        let (mut manager, output) = manager();
        manager.set_outer(0);
        manager.set_inner(0);
        manager.set_border_size(0);

        // Set tiling layout to equal on the output
        if let Some(output_state) = manager.outputs.get_mut(&output) {
            output_state.tiling_layout = TilingLayout::Equal;
        }

        let w1 = manager.add_window(output, "kitty", "one").unwrap();
        let w2 = manager.add_window(output, "kitty", "two").unwrap();
        let w3 = manager.add_window(output, "kitty", "three").unwrap();

        manager.arrange_output(output);

        let r1 = manager.window(w1).unwrap().target_rect;
        let r2 = manager.window(w2).unwrap().target_rect;
        let r3 = manager.window(w3).unwrap().target_rect;

        // All windows should have non-zero rects
        assert_ne!(r1.width, 0);
        assert_ne!(r2.width, 0);
        assert_ne!(r3.width, 0);

        // All windows should have equal size (2x2 grid, one cell empty)
        assert_eq!(r1.width, r2.width);
        assert_eq!(r1.height, r2.height);
        assert_eq!(r1.width, r3.width);
        assert_eq!(r1.height, r3.height);

        // Rects should not overlap
        for (a, b) in [(&r1, &r2), (&r1, &r3), (&r2, &r3)] {
            let overlap_x = (a.x.min(b.x + b.width as i32) - a.x.max(b.x)).max(0);
            let overlap_y = (a.y.min(b.y + b.height as i32) - a.y.max(b.y)).max(0);
            assert_eq!(overlap_x as u64 * overlap_y as u64, 0, "windows overlap");
        }
    }

    #[test]
    fn equal_split_rects_do_not_overlap_with_gap() {
        let rect = Rect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
        };
        let mut assigned: Vec<(u64, Rect)> = Vec::new();
        equal_split(&mut assigned, &[1, 2, 3, 4], rect, 10, 0, None, None);

        assert_eq!(assigned.len(), 4);
        // 2x2 grid with 10px gaps: cell_w=(1920-10)/2=955, cell_h=(1080-10)/2=535
        // positions: (0,0),(965,0),(0,545),(965,545)
        assert_eq!(
            assigned[0].1,
            Rect {
                x: 0,
                y: 0,
                width: 955,
                height: 535
            }
        );
        assert_eq!(
            assigned[1].1,
            Rect {
                x: 965,
                y: 0,
                width: 955,
                height: 535
            }
        );
        assert_eq!(
            assigned[2].1,
            Rect {
                x: 0,
                y: 545,
                width: 955,
                height: 535
            }
        );
        assert_eq!(
            assigned[3].1,
            Rect {
                x: 965,
                y: 545,
                width: 955,
                height: 535
            }
        );

        // No overlaps
        for i in 0..assigned.len() {
            for j in i + 1..assigned.len() {
                let a = assigned[i].1;
                let b = assigned[j].1;
                let overlap_x = (a.x.min(b.x + b.width as i32) - a.x.max(b.x)).max(0);
                let overlap_y = (a.y.min(b.y + b.height as i32) - a.y.max(b.y)).max(0);
                assert_eq!(
                    overlap_x as u64 * overlap_y as u64,
                    0,
                    "windows {} and {} overlap",
                    assigned[i].0,
                    assigned[j].0
                );
            }
        }
    }

    #[test]
    fn equal_split_titlebar_gap_between_rows() {
        let rect = Rect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
        };
        let mut assigned: Vec<(u64, Rect)> = Vec::new();
        // 2 windows side by side, 30px titlebar height, no extra gap
        equal_split(&mut assigned, &[1, 2], rect, 0, 30, None, None);

        assert_eq!(assigned.len(), 2);
        // 1x2 grid: cell_w=960, cell_h=1080
        assert_eq!(
            assigned[0].1,
            Rect {
                x: 0,
                y: 0,
                width: 960,
                height: 1080
            }
        );
        assert_eq!(
            assigned[1].1,
            Rect {
                x: 960,
                y: 0,
                width: 960,
                height: 1080
            }
        );

        // No titlebar overlap: window 2's titlebar would be at y=1050-1080,
        // window 1's client area ends at y=1080. No overlap.
        assert_eq!(assigned[0].1.y + assigned[0].1.height as i32, 1080);
        assert_eq!(assigned[1].1.y + assigned[1].1.height as i32, 1080);
    }

    #[test]
    fn equal_split_titlebar_gap_vertical_stack() {
        let rect = Rect {
            x: 0,
            y: 0,
            width: 1080,
            height: 1920,
        };
        let mut assigned: Vec<(u64, Rect)> = Vec::new();
        // 2 windows stacked vertically on a portrait screen, 30px titlebar
        equal_split(&mut assigned, &[1, 2], rect, 0, 30, None, None);

        assert_eq!(assigned.len(), 2);
        // 2x1 grid: cell_w=1080, cell_h=(1920-30)/2=945
        assert_eq!(
            assigned[0].1,
            Rect {
                x: 0,
                y: 0,
                width: 1080,
                height: 945
            }
        );
        assert_eq!(
            assigned[1].1,
            Rect {
                x: 0,
                y: 975,
                width: 1080,
                height: 945
            }
        );
        // Window 2's titlebar at y=945-975, window 1's client ends at y=945. No overlap.
    }

    #[test]
    fn surface_under_respects_input_region() {
        let mut wm = WindowManager::new();
        let out = wm.add_output(
            "out",
            Rect {
                x: 0,
                y: 0,
                width: 1920,
                height: 1080,
            },
        );
        let id = wm.add_window(out, "app", "t").expect("window");
        let win = wm.windows.get_mut(&id).unwrap();
        win.target_rect = Rect {
            x: 100,
            y: 100,
            width: 200,
            height: 200,
        };
        win.rect = win.target_rect;
        win.mapped = true;
        win.xdg_offset = (0, 0);
        // Restrict input to a sub-rect in surface-local coords.
        win.input_region = super::InputRegion {
            rects: Some(vec![(
                true,
                Rect {
                    x: 10,
                    y: 10,
                    width: 40,
                    height: 40,
                },
            )]),
        };

        // Inside the input region: hit.
        let hit = wm.surface_under((115.0, 115.0));
        assert_eq!(
            hit.map(|(wid, _)| wid),
            Some(id),
            "point inside input region should hit"
        );

        // Inside window rect but outside input region: no hit.
        let miss = wm.surface_under((160.0, 160.0));
        assert!(
            miss.is_none(),
            "point outside input region must not hit the surface"
        );

        // Outside window entirely: no hit.
        assert!(wm.surface_under((50.0, 50.0)).is_none());
    }

    #[test]
    fn surface_under_inverts_fill_scale_for_input_regions() {
        // A fixed-size client is stretched to its frame; clicks must be mapped
        // back through the stretch before they reach surface-local input regions.
        let mut wm = WindowManager::new();
        let out = wm.add_output(
            "out",
            Rect {
                x: 0,
                y: 0,
                width: 1920,
                height: 1080,
            },
        );
        let id = wm.add_window(out, "craft", "doc").expect("window");
        let win = wm.windows.get_mut(&id).unwrap();
        win.target_rect = Rect {
            x: 100,
            y: 100,
            width: 200,
            height: 200,
        };
        win.rect = win.target_rect;
        win.mapped = true;
        win.fill_scale = (0.5, 0.5);
        win.input_region = super::InputRegion {
            rects: Some(vec![(
                true,
                Rect {
                    x: 190,
                    y: 190,
                    width: 20,
                    height: 20,
                },
            )]),
        };

        let hit = wm.surface_under((200.0, 200.0));
        assert_eq!(hit.map(|(wid, _)| wid), Some(id));
        assert_eq!(hit.unwrap().1, (200.0, 200.0));
        assert!(wm.surface_under((150.0, 150.0)).is_none());
    }

    #[test]
    fn input_region_empty_and_default() {
        let mut wm = WindowManager::new();
        let out = wm.add_output(
            "out",
            Rect {
                x: 0,
                y: 0,
                width: 1920,
                height: 1080,
            },
        );
        let id = wm.add_window(out, "app", "t").expect("window");
        {
            let win = wm.windows.get_mut(&id).unwrap();
            win.target_rect = Rect {
                x: 100,
                y: 100,
                width: 200,
                height: 200,
            };
            win.rect = win.target_rect;
            win.mapped = true;
            win.xdg_offset = (0, 0);
            // None = default: whole surface accepts input.
            win.input_region = super::InputRegion::default();
        }
        assert!(
            wm.window(id).unwrap().input_region.is_default(),
            "default region should be None/infinite"
        );
        assert!(
            wm.surface_under((150.0, 150.0)).is_some(),
            "default input region should accept pointer anywhere in the content rect"
        );

        // Empty explicit region = no pointer events at all.
        wm.windows.get_mut(&id).unwrap().input_region = super::InputRegion {
            rects: Some(vec![]),
        };
        assert!(
            !wm.window(id).unwrap().input_region.is_default(),
            "explicit empty region must not be treated as default"
        );
        assert!(
            wm.surface_under((150.0, 150.0)).is_none(),
            "empty input region must accept no pointer events"
        );
    }

    // e09s01t1 — placement and presentation are independent axes.
    #[test]
    fn client_mode_keeps_placement_across_presentation() {
        let mode = ClientMode::new(Placement::Floating, Presentation::Maximized);
        assert_eq!(mode.placement, Placement::Floating);
        assert_eq!(mode.presentation, Presentation::Maximized);
        let normal = mode.without_presentation();
        assert_eq!(normal.placement, Placement::Floating);
        assert_eq!(normal.presentation, Presentation::Normal);
    }

    #[test]
    fn client_mode_xdg_flags_follow_presentation_only() {
        assert_eq!(
            ClientMode::new(Placement::Tiled, Presentation::Maximized).xdg_state_flags(),
            (true, false)
        );
        assert_eq!(
            ClientMode::new(Placement::Floating, Presentation::Fullscreen).xdg_state_flags(),
            (false, true)
        );
        assert_eq!(
            ClientMode::new(Placement::Tiled, Presentation::Normal).xdg_state_flags(),
            (false, false)
        );
    }

    #[test]
    fn only_tiled_normal_windows_advertise_tiled_state() {
        assert!(ClientMode::tiled().sends_tiled_state());
        assert!(!ClientMode::floating().sends_tiled_state());
        assert!(!ClientMode::maximized().sends_tiled_state());
        assert!(!ClientMode::fullscreen().sends_tiled_state());
    }

    #[test]
    fn client_mode_name_matches_legacy_window_mode_names() {
        assert_eq!(
            ClientMode::new(Placement::Tiled, Presentation::Normal).mode_name(),
            "tiled"
        );
        assert_eq!(
            ClientMode::new(Placement::Floating, Presentation::Normal).mode_name(),
            "floating"
        );
        assert_eq!(
            ClientMode::new(Placement::Tiled, Presentation::Maximized).mode_name(),
            "maximized"
        );
        assert_eq!(
            ClientMode::new(Placement::Tiled, Presentation::Fullscreen).mode_name(),
            "fullscreen"
        );
    }

    // e09s01t3 — buffer presence and user-minimization are distinct.
    #[test]
    fn minimized_state_is_independent_of_mapped() {
        let (mut manager, output) = manager();
        let id = manager.add_window(output, "kitty", "one").unwrap();
        let w = manager.window(id).unwrap();
        assert!(w.mapped, "fresh window has a buffer");
        assert!(!w.minimized, "fresh window is not minimized");

        assert!(manager.toggle_minimize(id));
        let w = manager.window(id).unwrap();
        assert!(w.mapped, "minimizing must not discard the client's buffer");
        assert!(w.minimized, "minimizing sets the explicit flag");

        // Dock entries derive minimized from the flag, not from mapped.
        assert!(manager.dock_entries().iter().any(|e| e.minimized));

        assert!(manager.toggle_minimize(id));
        assert!(!manager.window(id).unwrap().minimized);
    }

    // BUG-2026-11-24-DOCK-RESTORE: a dock click must clear minimized, not just focus.
    #[test]
    fn dock_restore_unminimizes_a_minimized_window() {
        let (mut manager, output) = manager();
        let id = manager.add_window(output, "kitty", "one").unwrap();
        let other = manager.add_window(output, "kitty", "two").unwrap();
        manager.focus_window(other);
        assert!(manager.toggle_minimize(id));
        assert!(manager.window(id).unwrap().minimized);
        assert!(!manager.window(id).unwrap().focused);

        assert!(manager.focus_window_or_restore(id));

        let w = manager.window(id).unwrap();
        assert!(!w.minimized, "dock click must un-minimize the window");
        assert!(w.focused, "restored window must take focus");
        assert_eq!(manager.focused_id(), Some(id));
        assert!(
            !manager
                .dock_entries()
                .iter()
                .find(|e| e.id == id)
                .unwrap()
                .minimized
        );
    }

    // e09s01t4 — one global focus with MRU history.
    #[test]
    fn focus_mru_tracks_single_focus_across_outputs() {
        let mut manager = WindowManager::new();
        manager.set_outer(0);
        manager.set_inner(0);
        let out_a = manager.add_output(
            "a",
            Rect {
                x: 0,
                y: 0,
                width: 1920,
                height: 1080,
            },
        );
        let out_b = manager.add_output(
            "b",
            Rect {
                x: 1920,
                y: 0,
                width: 1920,
                height: 1080,
            },
        );
        let a1 = manager.add_window(out_a, "app", "a1").unwrap();
        let b1 = manager.add_window(out_b, "app", "b1").unwrap();

        assert!(manager.focus_window(a1));
        assert_eq!(manager.focused_id(), Some(a1));
        assert!(manager.focus_window(b1));
        assert_eq!(manager.focused_id(), Some(b1));
        // Exactly one window carries the derived focused mirror.
        assert_eq!(manager.windows.values().filter(|w| w.focused).count(), 1);
        // MRU: most recent first, then previous.
        assert_eq!(manager.focus_history_first(), Some(b1));
        assert!(manager.focus_history().contains(&a1));
    }

    #[test]
    fn focus_mru_restores_workspace_focus() {
        let (mut manager, output) = manager();
        let first = manager.add_window(output, "app", "first").unwrap();
        let second = manager.add_window(output, "app", "second").unwrap();
        manager.add_workspace(output, 2, "2");
        assert!(manager.focus_window(first));
        assert!(manager.focus_window(second));
        assert!(manager.move_window_to_workspace(second, 2));
        // After moving the focused window away, MRU restores the other
        // window on the active workspace rather than clearing focus.
        assert_eq!(manager.focused_id(), Some(first));
    }

    // e09s01t5 — presentation toggles preserve placement in both directions.
    #[test]
    fn presentation_toggles_preserve_floating_placement() {
        let (mut manager, output) = manager();
        let id = manager.add_window(output, "kitty", "one").unwrap();
        manager.set_mode(id, ClientMode::floating());

        manager.toggle_maximized(id);
        let m = manager.window(id).unwrap().mode;
        assert_eq!(m.placement, Placement::Floating);
        assert_eq!(m.presentation, Presentation::Maximized);
        manager.toggle_maximized(id);
        assert_eq!(manager.window(id).unwrap().mode, ClientMode::floating());

        manager.toggle_fullscreen(id);
        let m = manager.window(id).unwrap().mode;
        assert_eq!(m.placement, Placement::Floating);
        assert_eq!(m.presentation, Presentation::Fullscreen);
        manager.toggle_fullscreen(id);
        assert_eq!(manager.window(id).unwrap().mode, ClientMode::floating());
    }

    #[test]
    fn border_frame_hole_spans_titlebar_and_client() {
        // The rounded ring's hole is inset by one border width on every side.
        // It must cover exactly the titlebar band plus the client rect, so a
        // titlebar can own the hole's top corners with no gap.
        let target = Rect {
            x: 100,
            y: 200,
            width: 800,
            height: 600,
        };
        let bs = 2u32;
        let tb = 24u32;
        let frame = super::border_frame(target, bs, tb);
        let frame_h = frame.bottom.y + bs as i32 - frame.top.y;
        let hole_w = frame.top.width as i32 - 2 * bs as i32;
        let hole_h = frame_h - 2 * bs as i32;
        assert_eq!(frame.top.y, 200 - 2 - 24);
        assert_eq!(frame_h, 600 + 2 * 2 + 24);
        assert_eq!(hole_w, 800);
        assert_eq!(hole_h, 600 + 24);
    }

    // e09s02t1 — outputs stop pretending they all live at (0,0); each new
    // connector gets an actual seat in the global coordinate space.
    #[test]
    fn output_model_auto_position_places_next_output_to_the_right() {
        let mut manager = WindowManager::new();
        assert_eq!(manager.auto_output_position(), (0, 0));

        manager.add_output(
            "laptop",
            Rect {
                x: 0,
                y: 0,
                width: 1920,
                height: 1080,
            },
        );
        assert_eq!(manager.auto_output_position(), (1920, 0));

        manager.add_output(
            "hdmi",
            Rect {
                x: 1920,
                y: 0,
                width: 1280,
                height: 720,
            },
        );
        assert_eq!(manager.auto_output_position(), (3200, 0));
    }

    // e09s02t1 — pointer travel is a rectangle spanning real outputs, not the
    // sum of their widths stacked at the origin like a badly shuffled deck.
    #[test]
    fn output_model_bounds_span_displaced_outputs() {
        let mut manager = WindowManager::new();
        assert_eq!(manager.outputs_bounds(), None);

        manager.add_output(
            "laptop",
            Rect {
                x: 0,
                y: 0,
                width: 1920,
                height: 1080,
            },
        );
        assert_eq!(
            manager.outputs_bounds(),
            Some(Rect {
                x: 0,
                y: 0,
                width: 1920,
                height: 1080
            })
        );

        manager.add_output(
            "hdmi",
            Rect {
                x: 1920,
                y: 0,
                width: 1280,
                height: 720,
            },
        );
        assert_eq!(
            manager.outputs_bounds(),
            Some(Rect {
                x: 0,
                y: 0,
                width: 3200,
                height: 1080
            })
        );

        manager.add_output(
            "portrait",
            Rect {
                x: -400,
                y: 100,
                width: 300,
                height: 700,
            },
        );
        assert_eq!(
            manager.outputs_bounds(),
            Some(Rect {
                x: -400,
                y: 0,
                width: 3600,
                height: 1080
            })
        );
    }

    // e09s02t7 — clamping uses the union's real edges: the cursor can reach a
    // negative-origin output and stops at the last pixel of the rightmost one.
    // The `pointer_bounds` verify filter must find a real test, not an empty
    // suite that passes like a hall monitor who never actually checks halls.
    #[test]
    fn pointer_bounds_clamp_to_union_edges() {
        let mut manager = WindowManager::new();
        manager.add_output(
            "laptop",
            Rect {
                x: 0,
                y: 0,
                width: 1920,
                height: 1080,
            },
        );
        manager.add_output(
            "portrait",
            Rect {
                x: -400,
                y: 100,
                width: 300,
                height: 700,
            },
        );
        let bounds = manager.outputs_bounds().unwrap();
        assert_eq!(
            clamp_point_to_bounds(bounds, (-900.0, -50.0)),
            (-400.0, 0.0)
        );
        assert_eq!(
            clamp_point_to_bounds(bounds, (5000.0, 5000.0)),
            (1919.0, 1079.0)
        );
        assert_eq!(
            clamp_point_to_bounds(bounds, (1000.0, 500.0)),
            (1000.0, 500.0)
        );
        manager.remove_output(manager.output_id_by_name("portrait").unwrap());
        let single = manager.outputs_bounds().unwrap();
        assert_eq!(
            clamp_point_to_bounds(single, (-10.0, 2000.0)),
            (0.0, 1079.0)
        );
    }

    // e09s02t1 — hit-testing the output under the pointer must respect each
    // geometry's origin; the old model thought the whole world started at 0.
    #[test]
    fn output_model_output_for_point_respects_origins_and_edges() {
        let mut manager = WindowManager::new();
        let laptop = manager.add_output(
            "laptop",
            Rect {
                x: 0,
                y: 0,
                width: 1920,
                height: 1080,
            },
        );
        let hdmi = manager.add_output(
            "hdmi",
            Rect {
                x: 2000,
                y: 0,
                width: 1280,
                height: 720,
            },
        );

        assert_eq!(manager.output_for_point(100, 100), Some(laptop));
        assert_eq!(manager.output_for_point(1919, 1079), Some(laptop));
        assert_eq!(manager.output_for_point(1920, 100), None);
        assert_eq!(manager.output_for_point(2000, 0), Some(hdmi));
        assert_eq!(manager.output_for_point(3279, 719), Some(hdmi));
        assert_eq!(manager.output_for_point(3280, 100), None);
    }

    // e09s02t1 — one focused output, chosen by the pointer first and the
    // focused window second. No more "first output" vs "last connected"
    // captain-with-two-hats nonsense.
    #[test]
    fn output_model_focused_output_prefers_pointer_then_focused_window() {
        let mut manager = WindowManager::new();
        assert_eq!(manager.focused_output_id(), None);

        let first = manager.add_output(
            "laptop",
            Rect {
                x: 0,
                y: 0,
                width: 1920,
                height: 1080,
            },
        );
        let second = manager.add_output(
            "hdmi",
            Rect {
                x: 1920,
                y: 0,
                width: 1280,
                height: 720,
            },
        );
        let window = manager.add_window(second, "kitty", "one").unwrap();
        manager.focus_window(window);
        assert_eq!(manager.focused_output_id(), Some(second));

        manager.set_pointer_output(Some(first));
        assert_eq!(manager.focused_output_id(), Some(first));

        manager.set_pointer_output(None);
        assert_eq!(manager.focused_output_id(), Some(second));

        manager.remove_output(second);
        assert_eq!(manager.focused_output_id(), Some(first));
    }

    // e09s02t6 — pointer focus is a hit-test of global coordinates, so moving
    // across the monitor seam changes which output is focused.
    #[test]
    fn output_model_pointer_output_follows_hit_test() {
        let mut manager = WindowManager::new();
        let laptop = manager.add_output(
            "laptop",
            Rect {
                x: 0,
                y: 0,
                width: 1920,
                height: 1080,
            },
        );
        let hdmi = manager.add_output(
            "hdmi",
            Rect {
                x: 1920,
                y: 0,
                width: 1280,
                height: 720,
            },
        );
        manager.sync_pointer_output((100.0, 100.0));
        assert_eq!(manager.focused_output_id(), Some(laptop));
        manager.sync_pointer_output((2000.0, 100.0));
        assert_eq!(manager.focused_output_id(), Some(hdmi));
        // Outside every monitor: pointer stops voting, window focus takes over.
        manager.sync_pointer_output((9000.0, 100.0));
        assert_eq!(manager.pointer_output, None);
        manager.remove_output(hdmi);
        assert_eq!(manager.focused_output_id(), Some(laptop));
    }

    // e09s02t8 — each output has its own dock strip and its own entries; the
    // Lua-facing `dock_entries()` follows whichever output is focused.
    // Named for the `dock_per_output` gate: a filter matching zero tests is
    // verification theater, and the theatre has terrible seating.
    #[test]
    fn dock_per_output_strips_and_entries() {
        let mut manager = WindowManager::new();
        let laptop = manager.add_output(
            "laptop",
            Rect {
                x: 0,
                y: 0,
                width: 1920,
                height: 1080,
            },
        );
        let hdmi = manager.add_output(
            "hdmi",
            Rect {
                x: 1920,
                y: 0,
                width: 1280,
                height: 720,
            },
        );
        let laptop_win = manager.add_window(laptop, "kitty", "laptop").unwrap();
        let hdmi_win = manager.add_window(hdmi, "foot", "hdmi").unwrap();

        assert!(manager.set_output_dock_height(laptop, 40));
        assert!(manager.set_output_dock_height(hdmi, 56));
        assert_eq!(manager.dock_height_for_output(laptop), 40);
        assert_eq!(manager.dock_height_for_output(hdmi), 56);
        assert_eq!(
            manager.dock_strip(hdmi),
            Some(Rect {
                x: 1920,
                y: 664,
                width: 1280,
                height: 56
            })
        );
        assert_eq!(
            manager.dock_strip(laptop),
            Some(Rect {
                x: 0,
                y: 1040,
                width: 1920,
                height: 40
            })
        );

        let hdmi_entries = manager.dock_entries_for(hdmi);
        assert_eq!(hdmi_entries.len(), 1);
        assert_eq!(hdmi_entries[0].id, hdmi_win);
        let laptop_entries = manager.dock_entries_for(laptop);
        assert_eq!(laptop_entries.len(), 1);
        assert_eq!(laptop_entries[0].id, laptop_win);

        manager.set_pointer_output(Some(hdmi));
        assert_eq!(
            manager.dock_entries()[0].id,
            hdmi_win,
            "Lua dock follows focus"
        );
        manager.set_pointer_output(Some(laptop));
        assert_eq!(manager.dock_entries()[0].id, laptop_win);
    }

    // Dock frontend rects: minimize travels to the reported rect and
    // restore leaves from it, in place of the built-in strip segment.
    #[test]
    fn dock_frontend_rect_drives_minimize_motion() {
        let mut manager = WindowManager::new();
        let output = manager.add_output(
            "laptop",
            Rect {
                x: 0,
                y: 0,
                width: 1920,
                height: 1080,
            },
        );
        let _first = manager.add_window(output, "kitty", "one").unwrap();
        let second = manager.add_window(output, "foot", "two").unwrap();
        assert!(manager.set_output_dock_height(output, 48));

        // Built-in fallback: second of two segments in the 48px strip.
        assert_eq!(
            manager.dock_entry_rect(second),
            Some(Rect {
                x: 960,
                y: 1032,
                width: 960,
                height: 48
            })
        );

        let frontend = Rect {
            x: 400,
            y: 1044,
            width: 384,
            height: 36,
        };
        assert!(manager.set_dock_frontend_rect(second, frontend));
        assert_eq!(manager.dock_entry_rect(second), Some(frontend));
        manager.clear_dock_frontend_rects();
        assert_eq!(
            manager.dock_entry_rect(second),
            Some(Rect {
                x: 960,
                y: 1032,
                width: 960,
                height: 48
            }),
            "cleared rects fall back to the built-in segment"
        );
        assert!(manager.set_dock_frontend_rect(second, frontend));
        assert!(
            !manager.set_dock_frontend_rect(second, frontend),
            "unchanged rect is a no-op"
        );

        assert!(manager.toggle_minimize(second));
        let closing = manager
            .window(second)
            .unwrap()
            .presence
            .expect("minimize starts a presence motion");
        assert_eq!(closing.direction, crate::anim::Presence::Closing);
        assert_eq!(closing.to_rect, Some(frontend));
        assert!(closing.from_rect.is_some());

        assert!(manager.focus_window_or_restore(second));
        let opening = manager
            .window(second)
            .unwrap()
            .presence
            .expect("restore starts a presence motion");
        assert_eq!(opening.direction, crate::anim::Presence::Opening);
        assert_eq!(opening.from_rect, Some(frontend));
        assert_eq!(
            opening.to_rect,
            Some(manager.window(second).unwrap().target_rect)
        );
        // A finished slide must stop claiming a rect: the record stays
        // attached after the flight, and rendering from its stale end
        // rect would draw the window where input no longer expects it.
        let later = opening.start + std::time::Duration::from_secs(10);
        assert_eq!(opening.rect_at(later), None);
        assert_eq!(closing.rect_at(later), None);
    }

    // e09s02t1 — work area and dock height belong to the output whose panel
    // reserved them, not to whichever connector happened to arrive last.
    #[test]
    fn output_model_work_area_and_dock_are_per_output() {
        let mut manager = WindowManager::new();
        let first = manager.add_output(
            "laptop",
            Rect {
                x: 0,
                y: 0,
                width: 1920,
                height: 1080,
            },
        );
        let second = manager.add_output(
            "hdmi",
            Rect {
                x: 1920,
                y: 0,
                width: 1280,
                height: 720,
            },
        );

        let first_geometry = manager.output(first).unwrap().geometry;
        let second_geometry = manager.output(second).unwrap().geometry;
        assert_eq!(manager.work_area_for_output(first), first_geometry);
        assert_eq!(manager.work_area_for_output(second), second_geometry);

        let hdmi_area = Rect {
            x: 1920,
            y: 40,
            width: 1280,
            height: 600,
        };
        assert!(manager.set_output_work_area(second, Some(hdmi_area)));
        assert!(!manager.set_output_work_area(second, Some(hdmi_area)));
        assert_eq!(manager.work_area_for_output(first), first_geometry);
        assert_eq!(manager.work_area_for_output(second), hdmi_area);

        assert!(manager.set_output_dock_height(second, 48));
        assert_eq!(manager.dock_height_for_output(first), 0);
        assert_eq!(manager.dock_height_for_output(second), 48);
    }

    // e09s02t2 — one arrange pass over several outputs must not let the
    // global dirty flag quietly skip the second monitor's fresh work area.
    #[test]
    fn logical_size_rounds_physical_to_logical() {
        // BUG-2026-12-06-FRACTIONAL-SCALE: WM output geometry must be
        // logical (physical / scale), or arrangement overflows at 1.25x.
        assert_eq!(super::logical_size(1920, 1200, 1.25), (1536, 960));
        assert_eq!(super::logical_size(1920, 1200, 1.0), (1920, 1200));
        assert_eq!(super::logical_size(1920, 1200, 2.0), (960, 600));
        assert_eq!(super::logical_size(1366, 768, 1.5), (911, 512));
        assert_eq!(
            super::logical_size(1920, 1200, 0.0),
            (1920, 1200),
            "zero scale means 1.0"
        );
        assert_eq!(super::logical_size(1920, 1200, f64::NAN), (1920, 1200));
        assert_eq!(super::logical_size(2, 2, 4.0), (1, 1), "never zero");
    }

    #[test]
    fn output_model_arrange_outputs_uses_each_work_area() {
        let mut manager = WindowManager::new();
        manager.set_outer(0);
        manager.set_inner(0);
        manager.set_border_size(0);
        let first = manager.add_output(
            "laptop",
            Rect {
                x: 0,
                y: 0,
                width: 1000,
                height: 800,
            },
        );
        let second = manager.add_output(
            "hdmi",
            Rect {
                x: 1000,
                y: 0,
                width: 800,
                height: 600,
            },
        );
        let w1 = manager.add_window(first, "kitty", "one").unwrap();
        let w2 = manager.add_window(second, "kitty", "two").unwrap();

        assert!(manager.set_output_work_area(
            first,
            Some(Rect {
                x: 0,
                y: 100,
                width: 1000,
                height: 700
            })
        ));
        assert!(manager.set_output_work_area(
            second,
            Some(Rect {
                x: 1000,
                y: 50,
                width: 800,
                height: 550
            })
        ));
        manager.arrange_outputs([first, second]);

        let r1 = manager.window(w1).unwrap().target_rect;
        let r2 = manager.window(w2).unwrap().target_rect;
        assert_eq!(
            r1,
            Rect {
                x: 0,
                y: 100,
                width: 1000,
                height: 700
            }
        );
        assert_eq!(
            r2,
            Rect {
                x: 1000,
                y: 50,
                width: 800,
                height: 550
            }
        );
    }

    #[test]
    fn maximized_window_fills_the_work_area_without_gaps_or_border() {
        let (mut manager, output) = manager();
        manager.set_outer(10);
        manager.set_inner(10);
        manager.set_border_size(2);
        manager.set_titlebar_height(20);
        let window = manager.add_window(output, "kitty", "one").unwrap();
        let base = manager.work_area_for_output(output);

        assert!(manager.toggle_maximized(window));
        let target = manager.window(window).unwrap().target_rect;

        assert_eq!(target.x, base.x, "no outer gap on the left");
        assert_eq!(
            target.width, base.width,
            "no outer gap or border on the sides"
        );
        assert_eq!(
            target.y,
            base.y + 20,
            "titlebar still sits inside the work area"
        );
        assert_eq!(target.height, base.height - 20);

        // The override is per window: a second, normal window keeps its gaps.
        let other = manager.add_window(output, "other", "two").unwrap();
        manager.set_mode(other, ClientMode::floating());
        let other_rect = manager.window(other).unwrap().target_rect;
        assert!(
            other_rect.width < base.width,
            "normal windows still follow the gaps"
        );
    }

    #[test]
    fn multiple_windows_in_one_workspace_can_be_maximized() {
        let (mut manager, output) = manager();
        let first = manager.add_window(output, "kitty", "one").unwrap();
        let second = manager.add_window(output, "other", "two").unwrap();

        assert!(manager.toggle_maximized(first));
        assert!(manager.toggle_maximized(second));

        assert_eq!(
            manager.window(first).unwrap().mode.presentation,
            Presentation::Maximized
        );
        assert_eq!(
            manager.window(second).unwrap().mode.presentation,
            Presentation::Maximized
        );
        assert_eq!(
            manager.window(first).unwrap().target_rect,
            manager.window(second).unwrap().target_rect,
            "all maximized windows share the maximized frame"
        );

        assert!(manager.toggle_maximized(second));
        assert_eq!(
            manager.window(first).unwrap().mode.presentation,
            Presentation::Maximized,
            "restoring one window does not restore the other"
        );
        assert_eq!(
            manager.window(second).unwrap().mode.presentation,
            Presentation::Normal
        );
    }

    #[test]
    fn maximize_flattens_bottom_corners_then_restore_grows_them_back() {
        let (mut manager, output) = manager();
        let window = manager.add_window(output, "kitty", "one").unwrap();

        assert!(manager.toggle_maximized(window));
        let w = manager.window(window).unwrap();
        let motion = w.maximize_motion.unwrap();
        let (start, full) = (motion.start, Duration::from_millis(motion.duration_ms));
        assert_eq!(w.bottom_corner_scale_at(start), 1.0);
        let mid = w.bottom_corner_scale_at(start + full / 2);
        assert!(mid < 1.0 && mid > 0.0, "bottom corners flatten gradually");
        assert_eq!(w.bottom_corner_scale_at(start + full), 0.0);

        assert!(manager.toggle_maximized(window));
        let w = manager.window(window).unwrap();
        let motion = w.maximize_motion.unwrap();
        let (start, full) = (motion.start, Duration::from_millis(motion.duration_ms));
        assert_eq!(w.bottom_corner_scale_at(start), 0.0);
        assert_eq!(
            w.bottom_corner_scale_at(start + full),
            1.0,
            "restore rounds them again"
        );
    }

    #[test]
    fn client_restore_commit_does_not_cancel_geometry_animation() {
        let (mut manager, output) = manager();
        let window = manager.add_window(output, "kitty", "one").unwrap();
        manager.set_mode(window, ClientMode::floating());
        let saved = Rect {
            x: 120,
            y: 80,
            width: 640,
            height: 480,
        };
        manager.set_window_rect(window, saved);

        assert!(manager.toggle_maximized(window));
        assert!(manager.toggle_maximized(window));
        let motion = manager
            .geometry_motion(window)
            .expect("restore must start a geometry animation");

        // The client acknowledges the restored configure immediately. That
        // acknowledgement must not make the compositor snap the frame to the
        // final floating rect before the render-only transition is complete.
        assert!(manager.set_client_rect(window, saved));
        let after = manager
            .geometry_motion(window)
            .expect("client acknowledgement must preserve restore motion");
        assert_eq!(after.start, motion.start);
        assert_eq!(after.from, motion.from);
        assert_eq!(after.to, motion.to);
        assert_eq!(after.duration_ms, motion.duration_ms);
    }

    #[test]
    fn leaving_maximize_by_any_path_restores_the_bottom_corners() {
        let (mut manager, output) = manager();
        let window = manager.add_window(output, "kitty", "one").unwrap();
        // Each leg reads its own motion's duration: motions snapshot the
        // live config at creation, so a global re-read could disagree.
        let motion_of = |manager: &WindowManager, window: super::WindowId| {
            let motion = manager.window(window).unwrap().maximize_motion.unwrap();
            (motion.start, Duration::from_millis(motion.duration_ms))
        };

        // Keybind/titlebar path.
        assert!(manager.toggle_maximized(window));
        let (start, full) = motion_of(&manager, window);
        assert_eq!(
            manager
                .window(window)
                .unwrap()
                .bottom_corner_scale_at(start + full),
            0.0
        );
        assert!(manager.toggle_maximized(window));
        let (start, full) = motion_of(&manager, window);
        assert_eq!(
            manager
                .window(window)
                .unwrap()
                .bottom_corner_scale_at(start + full),
            1.0
        );

        // Control-socket path: set_mode straight to a normal mode must not
        // leave a stale flatten record behind.
        assert!(manager.set_mode(window, ClientMode::maximized()));
        assert!(manager.set_mode(window, ClientMode::floating()));
        let (start, full) = motion_of(&manager, window);
        assert_eq!(
            manager
                .window(window)
                .unwrap()
                .bottom_corner_scale_at(start + full),
            1.0
        );

        // Maximize -> fullscreen -> normal also clears it.
        assert!(manager.set_mode(window, ClientMode::maximized()));
        assert!(manager.toggle_fullscreen(window));
        assert!(manager.toggle_fullscreen(window));
        let w = manager.window(window).unwrap();
        let now = std::time::Instant::now();
        assert_eq!(w.bottom_corner_scale_at(now + full), 1.0);
    }

    #[test]
    fn maximize_mode_default_keeps_the_normal_decoration_rules() {
        let (mut manager, output) = manager();
        manager.set_outer(10);
        manager.set_border_size(2);
        manager.set_titlebar_height(20);
        manager.set_maximize_mode(MaximizeMode::Default);
        let window = manager.add_window(output, "kitty", "one").unwrap();
        let base = manager.work_area_for_output(output);

        assert!(manager.toggle_maximized(window));
        let target = manager.window(window).unwrap().target_rect;
        assert_eq!(
            target.x,
            base.x + 10 + 2,
            "outer gap and border still apply"
        );
        assert_eq!(target.width, base.width - 2 * 10 - 2 * 2);
        assert_eq!(target.y, base.y + 10 + 2 + 20);
        assert_eq!(target.height, base.height - 2 * 10 - 20 - 2 * 2);

        // Switching back to Edge re-fits the same maximized window.
        manager.set_maximize_mode(MaximizeMode::Edge);
        manager.arrange_output(output);
        let edge = manager.window(window).unwrap().target_rect;
        assert_eq!(edge.x, base.x);
        assert_eq!(edge.width, base.width);
        assert_eq!(edge.y, base.y + 20);
    }

    #[test]
    fn maximized_decoration_suppresses_border_only_in_edge_mode() {
        // Edge: border 0, bottom radius follows the flatten animation.
        assert_eq!(
            maximized_decoration(MaximizeMode::Edge, true, 2, 12, 1.0),
            (0, 12)
        );
        assert_eq!(
            maximized_decoration(MaximizeMode::Edge, true, 2, 12, 0.0),
            (0, 0)
        );
        assert_eq!(
            maximized_decoration(MaximizeMode::Edge, true, 2, 12, 0.5),
            (0, 6)
        );
        // Default: untouched border and radius, even while maximized.
        assert_eq!(
            maximized_decoration(MaximizeMode::Default, true, 2, 12, 0.0),
            (2, 12)
        );
        // Not maximized: never touched.
        assert_eq!(
            maximized_decoration(MaximizeMode::Edge, false, 2, 12, 0.0),
            (2, 12)
        );
    }
}
