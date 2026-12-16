//! Wlr foreign toplevel manager (`zwlr_foreign_toplevel_manager_v1`).
//!
//! smithay 0.7 ships only the ext variant, which is read-only in v1 and
//! which Quickshell does not bind — so the wlr protocol is implemented
//! here from the vendored interface definition in `protocols/`,
//! mirroring smithay’s ext list-state shape (instances per bound
//! client, one handle resource per window per client, closed handles
//! inert). e17s01 is the read path (bind replay + diff sync); handle
//! requests land in e17s02.

use std::collections::{BTreeMap, BTreeSet};

use wayland_server::{
    backend::{ClientId, GlobalId},
    Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource,
};

use smithay::wayland::foreign_toplevel_list::{ForeignToplevelHandle, ForeignToplevelListState};

use crate::wm::{ClientMode, Presentation, WindowId};

/// Generated server bindings for the vendored wlr protocol XML.
pub mod protocol {
    use wayland_server;
    use wayland_server::protocol::*;

    pub mod __interfaces {
        use wayland_server::protocol::__interfaces::*;
        wayland_scanner::generate_interfaces!(
            "protocols/wlr-foreign-toplevel-management-unstable-v1.xml"
        );
    }
    use self::__interfaces::*;

    wayland_scanner::generate_server_code!(
        "protocols/wlr-foreign-toplevel-management-unstable-v1.xml"
    );
}

/// Client bindings from the same vendored XML, test-only: fixture
/// clients bind the manager exactly like waybar/Quickshell would.
#[cfg(test)]
pub mod client {
    use wayland_client;
    use wayland_client::protocol::*;

    pub mod __interfaces {
        use wayland_client::protocol::__interfaces::*;
        wayland_scanner::generate_interfaces!(
            "protocols/wlr-foreign-toplevel-management-unstable-v1.xml"
        );
    }
    use self::__interfaces::*;

    wayland_scanner::generate_client_code!(
        "protocols/wlr-foreign-toplevel-management-unstable-v1.xml"
    );
}

use protocol::zwlr_foreign_toplevel_handle_v1::ZwlrForeignToplevelHandleV1;
use protocol::zwlr_foreign_toplevel_manager_v1::ZwlrForeignToplevelManagerV1;

/// Version advertised to clients. The protocol is at v3 upstream;
/// v1 clients (Quickshell 0.3.1) negotiate down on bind, and the
/// fullscreen state bit (since v2) is gated per resource at send time.
const FOREIGN_TOPLEVEL_VERSION: u32 = 3;

/// One window’s worth of foreign-toplevel truth, built from the WM
/// each tick (e17s01t4). Pure data — the diff below never touches
/// Wayland objects, which is what makes it unit-testable.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForeignSnapshot {
    pub id: WindowId,
    pub title: String,
    pub app_id: String,
    pub maximized: bool,
    pub minimized: bool,
    pub activated: bool,
    pub fullscreen: bool,
}

/// The `state` event bitmask for a snapshot, per the protocol enum
/// (maximized=1, minimized=2, activated=4, fullscreen=8).
pub fn state_mask(snapshot: &ForeignSnapshot) -> u32 {
    (snapshot.maximized as u32)
        | (snapshot.minimized as u32) << 1
        | (snapshot.activated as u32) << 2
        | (snapshot.fullscreen as u32) << 3
}

/// What clients were last sent for one window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EntrySnapshot {
    pub title: String,
    pub app_id: String,
    pub state: u32,
}

/// One diff step between what clients know and the current snapshot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SyncOp {
    Open(ForeignSnapshot),
    Update {
        id: WindowId,
        title: Option<String>,
        app_id: Option<String>,
        state: Option<u32>,
    },
    Close {
        id: WindowId,
    },
}

/// Pure diff: opens/updates in snapshot order, then closes in id
/// order. Unchanged windows produce nothing — a taskbar does not need
/// to hear about a window that sat there doing nothing, however
/// proudly.
pub fn sync_diff(
    known: &BTreeMap<WindowId, EntrySnapshot>,
    snapshot: &[ForeignSnapshot],
) -> Vec<SyncOp> {
    let mut ops = Vec::new();
    let mut current: BTreeSet<WindowId> = BTreeSet::new();
    for snap in snapshot {
        current.insert(snap.id);
        let Some(entry) = known.get(&snap.id) else {
            ops.push(SyncOp::Open(snap.clone()));
            continue;
        };
        let title = (entry.title != snap.title).then(|| snap.title.clone());
        let app_id = (entry.app_id != snap.app_id).then(|| snap.app_id.clone());
        let mask = state_mask(snap);
        let state = (entry.state != mask).then_some(mask);
        if title.is_some() || app_id.is_some() || state.is_some() {
            ops.push(SyncOp::Update {
                id: snap.id,
                title,
                app_id,
                state,
            });
        }
    }
    for id in known.keys() {
        if !current.contains(id) {
            ops.push(SyncOp::Close { id: *id });
        }
    }
    ops
}

#[derive(Debug)]
pub struct ForeignToplevelGlobalData;

/// Compositor hookup for the manager global, mirroring smithay’s
/// foreign-toplevel-list handler trait.
pub trait ForeignToplevelHandler:
    GlobalDispatch<ZwlrForeignToplevelManagerV1, ForeignToplevelGlobalData>
    + Dispatch<ZwlrForeignToplevelManagerV1, ()>
    + Dispatch<ZwlrForeignToplevelHandleV1, ForeignHandleData>
    + 'static
{
    fn foreign_toplevel_state(&mut self) -> &mut ForeignToplevelState;
}

/// A presentation-changing handle request (e17s02).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PresentationRequest {
    SetMaximized,
    UnsetMaximized,
    SetFullscreen,
    UnsetFullscreen,
}

/// Route a presentation request to a new mode: sets replace the
/// presentation keeping placement; unsets clear only their own
/// presentation, so a stray unset cannot tear down a different one
/// the user (or another client) asked for.
pub fn mode_for_request(mode: ClientMode, request: PresentationRequest) -> ClientMode {
    use PresentationRequest::*;
    match request {
        SetMaximized => ClientMode::new(mode.placement, Presentation::Maximized),
        SetFullscreen => ClientMode::new(mode.placement, Presentation::Fullscreen),
        UnsetMaximized => {
            if mode.presentation == Presentation::Maximized {
                mode.without_presentation()
            } else {
                mode
            }
        }
        UnsetFullscreen => {
            if mode.presentation == Presentation::Fullscreen {
                mode.without_presentation()
            } else {
                mode
            }
        }
    }
}

/// `toggle_minimize` is a toggle; set/unset are not. Only toggle when
/// the desired state differs, or a double-click happily un-minimizes
/// what the client just minimized.
pub fn should_toggle_minimize(currently_minimized: bool, want_minimized: bool) -> bool {
    currently_minimized != want_minimized
}

/// e26s01: which ext-handle updates a snapshot change needs.
/// Ext handles carry no state event, so state-only changes
/// (maximize flip) correctly send nothing — no spurious done.
pub fn ext_handle_updates(sent: &EntrySnapshot, snap: &ForeignSnapshot) -> (bool, bool) {
    (sent.title != snap.title, sent.app_id != snap.app_id)
}

/// Live ext-foreign-toplevel handles synced from the same
/// snapshot stream as the wlr manager (e26s01). One handle per
/// window; smithay assigns each a stable random identifier.
#[derive(Default)]
pub struct ExtForeignToplevelSync {
    entries: BTreeMap<WindowId, (ForeignToplevelHandle, EntrySnapshot)>,
}

impl ExtForeignToplevelSync {
    pub fn sync<D: smithay::wayland::foreign_toplevel_list::ForeignToplevelListHandler>(
        &mut self,
        list_state: &mut ForeignToplevelListState,
        snapshot: &[ForeignSnapshot],
    ) {
        list_state.cleanup_closed_handles();
        for snap in snapshot {
            match self.entries.get_mut(&snap.id) {
                None => {
                    let handle =
                        list_state.new_toplevel::<D>(snap.title.clone(), snap.app_id.clone());
                    self.entries.insert(
                        snap.id,
                        (
                            handle,
                            EntrySnapshot {
                                title: snap.title.clone(),
                                app_id: snap.app_id.clone(),
                                state: state_mask(snap),
                            },
                        ),
                    );
                }
                Some((handle, sent)) => {
                    let (send_title, send_app_id) = ext_handle_updates(sent, snap);
                    if send_title {
                        handle.send_title(&snap.title);
                    }
                    if send_app_id {
                        handle.send_app_id(&snap.app_id);
                    }
                    if send_title || send_app_id {
                        handle.send_done();
                    }
                    sent.title = snap.title.clone();
                    sent.app_id = snap.app_id.clone();
                    sent.state = state_mask(snap);
                }
            }
        }
        let live: BTreeSet<WindowId> = snapshot.iter().map(|s| s.id).collect();
        let closed: Vec<WindowId> = self
            .entries
            .keys()
            .filter(|id| !live.contains(id))
            .copied()
            .collect();
        for id in closed {
            if let Some((handle, _)) = self.entries.remove(&id) {
                list_state.remove_toplevel(&handle);
            }
        }
    }

    /// The smithay-generated ext identifier for a window, if synced.
    pub fn identifier_for(&self, id: WindowId) -> Option<String> {
        self.entries.get(&id).map(|(handle, _)| handle.identifier())
    }

    /// Reverse lookup for capture sources: which wm window does
    /// this ext handle belong to (matched by identifier).
    pub fn window_for_handle(&self, handle: &ForeignToplevelHandle) -> Option<WindowId> {
        let ident = handle.identifier();
        self.entries
            .iter()
            .find(|(_, (h, _))| h.identifier() == ident)
            .map(|(id, _)| *id)
    }
}

/// Per-resource user data: which window this handle speaks for.
/// Requests resolve through the entry map by this id — absent entry
/// means the window is gone and the handle is inert (e17s02).
pub struct ForeignHandleData {
    pub id: WindowId,
}

/// Live handle resources for one window (one per bound manager
/// client) plus what they were last sent.
pub struct HandleEntry {
    resources: Vec<ZwlrForeignToplevelHandleV1>,
    sent: EntrySnapshot,
}

/// Manager instances (one per bound client) plus the per-window
/// handle entries kept in sync with the WM.
pub struct ForeignToplevelState {
    #[allow(dead_code)] // kept for symmetry with the other *State globals
    global: GlobalId,
    dh: DisplayHandle,
    instances: Vec<ZwlrForeignToplevelManagerV1>,
    handles: BTreeMap<WindowId, HandleEntry>,
}

impl ForeignToplevelState {
    pub fn new<D: ForeignToplevelHandler>(dh: &DisplayHandle) -> Self {
        let global = dh.create_global::<D, ZwlrForeignToplevelManagerV1, _>(
            FOREIGN_TOPLEVEL_VERSION,
            ForeignToplevelGlobalData,
        );
        Self {
            global,
            dh: dh.clone(),
            instances: Vec::new(),
            handles: BTreeMap::new(),
        }
    }

    /// The state-event values for one client at `version`: the
    /// fullscreen bit exists only since v2, and sending it to a v1
    /// client is a protocol error we would rather not commit.
    fn state_bytes(mask: u32, version: u32) -> Vec<u8> {
        // The generated sender takes the raw array payload: each state
        // value as a little-endian u32, fullscreen (8) only from v2.
        let mut bytes = Vec::new();
        for bit in [1u32, 2, 4] {
            if mask & bit != 0 {
                bytes.extend_from_slice(&bit.to_le_bytes());
            }
        }
        if mask & 8 != 0 && version >= 2 {
            bytes.extend_from_slice(&8u32.to_le_bytes());
        }
        bytes
    }

    /// The initial batch on a fresh handle: title, app_id, state,
    /// done — in the order the protocol description promises when a
    /// toplevel is first announced.
    fn send_initial(
        handle: &ZwlrForeignToplevelHandleV1,
        title: &str,
        app_id: &str,
        mask: u32,
    ) {
        handle.title(title.to_string());
        handle.app_id(app_id.to_string());
        handle.state(Self::state_bytes(mask, handle.version()));
        handle.done();
    }

    /// Whether this window still has a live handle entry. Requests
    /// check this first: a closed window’s handle must stay inert
    /// even if the client keeps the object around.
    pub fn has_entry(&self, id: WindowId) -> bool {
        self.handles.contains_key(&id)
    }

    /// Forget one dead handle resource (its `destroyed` callback).
    pub fn prune_handle_resource(
        &mut self,
        id: WindowId,
        resource: &ZwlrForeignToplevelHandleV1,
    ) {
        if let Some(entry) = self.handles.get_mut(&id) {
            entry.resources.retain(|held| held != resource);
        }
    }

    /// Create a handle resource for `snapshot` on every bound manager
    /// instance, sending the initial title/app_id/state/done batch.
    fn create_for_all_instances<D: ForeignToplevelHandler>(&mut self, snapshot: &ForeignSnapshot) {
        let instances = self.instances.clone();
        let mut created = Vec::new();
        for instance in &instances {
            let Ok(client) = self.dh.get_client(instance.id()) else {
                continue;
            };
            let Ok(handle) = client.create_resource::<
                ZwlrForeignToplevelHandleV1,
                ForeignHandleData,
                D,
            >(
                &self.dh,
                instance.version(),
                ForeignHandleData { id: snapshot.id },
            ) else {
                continue;
            };
            instance.toplevel(&handle);
            Self::send_initial(
                &handle,
                &snapshot.title,
                &snapshot.app_id,
                state_mask(snapshot),
            );
            created.push(handle);
        }
        if let Some(entry) = self.handles.get_mut(&snapshot.id) {
            entry.resources.extend(created);
        }
    }

    /// Diff the WM snapshot against what clients were sent and apply
    /// the difference. Called once per tick from `flush_events`;
    /// silent when nothing changed.
    pub fn sync<D: ForeignToplevelHandler>(&mut self, snapshot: &[ForeignSnapshot]) {
        self.instances.retain(|instance| instance.is_alive());
        for entry in self.handles.values_mut() {
            entry.resources.retain(|resource| resource.is_alive());
        }
        let known: BTreeMap<WindowId, EntrySnapshot> = self
            .handles
            .iter()
            .map(|(id, entry)| (*id, entry.sent.clone()))
            .collect();
        for op in sync_diff(&known, snapshot) {
            match op {
                SyncOp::Open(snap) => {
                    let sent = EntrySnapshot {
                        title: snap.title.clone(),
                        app_id: snap.app_id.clone(),
                        state: state_mask(&snap),
                    };
                    self.handles.insert(
                        snap.id,
                        HandleEntry {
                            resources: Vec::new(),
                            sent,
                        },
                    );
                    self.create_for_all_instances::<D>(&snap);
                }
                SyncOp::Update {
                    id,
                    title,
                    app_id,
                    state,
                } => {
                    if let Some(entry) = self.handles.get_mut(&id) {
                        for resource in &entry.resources {
                            if let Some(title) = &title {
                                resource.title(title.clone());
                            }
                            if let Some(app_id) = &app_id {
                                resource.app_id(app_id.clone());
                            }
                            if let Some(mask) = state {
                                resource.state(Self::state_bytes(mask, resource.version()));
                            }
                            resource.done();
                        }
                        if let Some(title) = title {
                            entry.sent.title = title;
                        }
                        if let Some(app_id) = app_id {
                            entry.sent.app_id = app_id;
                        }
                        if let Some(mask) = state {
                            entry.sent.state = mask;
                        }
                    }
                }
                SyncOp::Close { id } => {
                    // Entry removed first: from here on the handle is
                    // inert even if the client keeps the object alive.
                    if let Some(entry) = self.handles.remove(&id) {
                        for resource in &entry.resources {
                            if resource.is_alive() {
                                resource.closed();
                            }
                        }
                    }
                }
            }
        }
    }
}

impl<D: ForeignToplevelHandler>
    GlobalDispatch<ZwlrForeignToplevelManagerV1, ForeignToplevelGlobalData, D>
    for ForeignToplevelState
{
    fn bind(
        state: &mut D,
        dh: &DisplayHandle,
        client: &Client,
        resource: New<ZwlrForeignToplevelManagerV1>,
        _global_data: &ForeignToplevelGlobalData,
        data_init: &mut DataInit<'_, D>,
    ) {
        let instance = data_init.init(resource, ());
        let fs = state.foreign_toplevel_state();
        fs.instances.retain(|held| held.is_alive());
        fs.instances.push(instance.clone());
        // Replay: every already-open window gets a handle on this new
        // instance, announced and initialized like a fresh open.
        let entries: Vec<(WindowId, EntrySnapshot)> = fs
            .handles
            .iter()
            .map(|(id, entry)| (*id, entry.sent.clone()))
            .collect();
        for (id, sent) in entries {
            let Ok(handle) = client.create_resource::<
                ZwlrForeignToplevelHandleV1,
                ForeignHandleData,
                D,
            >(dh, instance.version(), ForeignHandleData { id })
            else {
                continue;
            };
            instance.toplevel(&handle);
            ForeignToplevelState::send_initial(
                &handle,
                &sent.title,
                &sent.app_id,
                sent.state,
            );
            if let Some(entry) = fs.handles.get_mut(&id) {
                entry.resources.push(handle);
            }
        }
    }
}

impl<D: ForeignToplevelHandler> Dispatch<ZwlrForeignToplevelManagerV1, (), D>
    for ForeignToplevelState
{
    fn request(
        state: &mut D,
        _client: &Client,
        manager: &ZwlrForeignToplevelManagerV1,
        request: protocol::zwlr_foreign_toplevel_manager_v1::Request,
        _data: &(),
        _dh: &DisplayHandle,
        _data_init: &mut DataInit<'_, D>,
    ) {
        match request {
            protocol::zwlr_foreign_toplevel_manager_v1::Request::Stop => {
                // The client asked us to go away: drop the instance and
                // answer with the finished destructor event, after which
                // the backend destroys the resource.
                state
                    .foreign_toplevel_state()
                    .instances
                    .retain(|instance| instance != manager);
                manager.finished();
            }
        }
    }

    fn destroyed(
        state: &mut D,
        _client: ClientId,
        resource: &ZwlrForeignToplevelManagerV1,
        _data: &(),
    ) {
        state
            .foreign_toplevel_state()
            .instances
            .retain(|instance| instance != resource);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn snap(
        id: u64,
        title: &str,
        app_id: &str,
        maximized: bool,
        minimized: bool,
        activated: bool,
        fullscreen: bool,
    ) -> ForeignSnapshot {
        ForeignSnapshot {
            id,
            title: title.to_string(),
            app_id: app_id.to_string(),
            maximized,
            minimized,
            activated,
            fullscreen,
        }
    }

    fn plain(id: u64, title: &str, app_id: &str) -> ForeignSnapshot {
        snap(id, title, app_id, false, false, false, false)
    }

    fn entry(title: &str, app_id: &str, state: u32) -> EntrySnapshot {
        EntrySnapshot {
            title: title.to_string(),
            app_id: app_id.to_string(),
            state,
        }
    }

    #[test]
    fn foreign_state_mask_maps_window_flags() {
        assert_eq!(state_mask(&plain(1, "A", "a")), 0);
        assert_eq!(state_mask(&snap(1, "A", "a", true, false, false, false)), 1);
        assert_eq!(state_mask(&snap(1, "A", "a", false, true, false, false)), 2);
        assert_eq!(state_mask(&snap(1, "A", "a", false, false, true, false)), 4);
        assert_eq!(state_mask(&snap(1, "A", "a", false, false, false, true)), 8);
        assert_eq!(state_mask(&snap(1, "A", "a", true, true, true, true)), 15);
    }

    #[test]
    fn foreign_sync_diff_covers_open_update_close() {
        let known: BTreeMap<u64, EntrySnapshot> = BTreeMap::new();
        assert_eq!(
            sync_diff(&known, &[plain(1, "A", "a")]),
            vec![SyncOp::Open(plain(1, "A", "a"))],
            "a new window opens"
        );

        let known = BTreeMap::from([(1, entry("A", "a", 0))]);
        assert!(
            sync_diff(&known, &[plain(1, "A", "a")]).is_empty(),
            "an unchanged window is silent"
        );
        assert_eq!(
            sync_diff(&known, &[plain(1, "B", "a")]),
            vec![SyncOp::Update {
                id: 1,
                title: Some("B".to_string()),
                app_id: None,
                state: None,
            }],
            "a rename updates the title only"
        );
        assert_eq!(
            sync_diff(&known, &[plain(1, "A", "alpha")]),
            vec![SyncOp::Update {
                id: 1,
                title: None,
                app_id: Some("alpha".to_string()),
                state: None,
            }],
            "an app_id change updates only the app_id"
        );
        assert_eq!(
            sync_diff(&known, &[snap(1, "A", "a", true, false, false, false)]),
            vec![SyncOp::Update {
                id: 1,
                title: None,
                app_id: None,
                state: Some(1),
            }],
            "a maximize flips the state mask only"
        );
        assert_eq!(
            sync_diff(&known, &[]),
            vec![SyncOp::Close { id: 1 }],
            "a vanished window closes"
        );

        let known = BTreeMap::from([(1, entry("A", "a", 0)), (2, entry("B", "b", 0))]);
        assert_eq!(
            sync_diff(&known, &[plain(2, "B", "b"), plain(3, "C", "c")]),
            vec![SyncOp::Open(plain(3, "C", "c")), SyncOp::Close { id: 1 }],
            "opens/updates come first, closes after, unchanged windows silent"
        );
    }

    #[test]
    fn foreign_mode_for_request_preserves_placement() {
        use crate::wm::{ClientMode, Placement, Presentation};
        let tiled = ClientMode::new(Placement::Tiled, Presentation::Normal);
        assert_eq!(
            mode_for_request(tiled, PresentationRequest::SetMaximized),
            ClientMode::new(Placement::Tiled, Presentation::Maximized)
        );
        assert_eq!(
            mode_for_request(tiled, PresentationRequest::SetFullscreen),
            ClientMode::new(Placement::Tiled, Presentation::Fullscreen)
        );
        let floating_max = ClientMode::new(Placement::Floating, Presentation::Maximized);
        assert_eq!(
            mode_for_request(floating_max, PresentationRequest::UnsetMaximized),
            ClientMode::new(Placement::Floating, Presentation::Normal),
            "unset keeps the placement, clears only the presentation"
        );
        let fullscreen = ClientMode::new(Placement::Tiled, Presentation::Fullscreen);
        assert_eq!(
            mode_for_request(fullscreen, PresentationRequest::UnsetMaximized),
            fullscreen,
            "a stray maximize-unset must not un-fullscreen the window"
        );
        assert_eq!(
            mode_for_request(floating_max, PresentationRequest::UnsetFullscreen),
            floating_max,
            "a stray fullscreen-unset must not un-maximize the window"
        );
        assert_eq!(
            mode_for_request(fullscreen, PresentationRequest::UnsetFullscreen),
            tiled
        );
    }

    // e26s01: ext handles carry title/app_id only (no state event),
    // so state-only changes must stay silent on the ext list.
    #[test]
    fn ext_handle_updates_only_on_title_or_app_id_change() {
        let sent = entry("A", "a", 0);
        assert_eq!(
            ext_handle_updates(&sent, &plain(1, "A", "a")),
            (false, false),
            "unchanged snapshot sends nothing"
        );
        assert_eq!(
            ext_handle_updates(&sent, &plain(1, "B", "a")),
            (true, false),
            "rename sends title"
        );
        assert_eq!(
            ext_handle_updates(&sent, &plain(1, "A", "b")),
            (false, true),
            "app_id change sends app_id"
        );
        assert_eq!(
            ext_handle_updates(&sent, &snap(1, "A", "a", true, false, false, false)),
            (false, false),
            "maximize-only change is silent on ext (no state event)"
        );
    }

    #[test]
    fn foreign_minimize_guard_toggles_only_on_change() {
        assert!(should_toggle_minimize(false, true));
        assert!(should_toggle_minimize(true, false));
        assert!(!should_toggle_minimize(true, true), "set on set changes nothing");
        assert!(!should_toggle_minimize(false, false), "unset on unset changes nothing");
    }
}
