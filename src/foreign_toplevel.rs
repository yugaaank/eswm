//! Wlr foreign toplevel manager (`zwlr_foreign_toplevel_manager_v1`).
//!
//! smithay 0.7 ships only the ext variant, which is read-only in v1 and
//! which Quickshell does not bind — so the wlr protocol is implemented
//! here from the vendored interface definition in `protocols/`,
//! mirroring smithay’s ext list-state shape (instances per bound
//! client, one handle resource per window per client, closed handles
//! inert). e17s01 is the read path (bind replay + diff sync); handle
//! requests land in e17s02.

use wayland_server::{
    backend::{ClientId, GlobalId},
    Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New,
};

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

use protocol::zwlr_foreign_toplevel_manager_v1::ZwlrForeignToplevelManagerV1;

/// Version advertised to clients. The protocol is at v3 upstream;
/// v1 clients (Quickshell 0.3.1) negotiate down on bind, and the
/// fullscreen state bit (since v2) is gated per resource at send time.
const FOREIGN_TOPLEVEL_VERSION: u32 = 3;

#[derive(Debug)]
pub struct ForeignToplevelGlobalData;

/// Compositor hookup for the manager global, mirroring smithay’s
/// foreign-toplevel-list handler trait.
pub trait ForeignToplevelHandler:
    GlobalDispatch<ZwlrForeignToplevelManagerV1, ForeignToplevelGlobalData>
    + Dispatch<ZwlrForeignToplevelManagerV1, ()>
    + 'static
{
    fn foreign_toplevel_state(&mut self) -> &mut ForeignToplevelState;
}

/// Manager instances (one per bound client) plus, from e17s01t4 on,
/// the per-window handle entries kept in sync with the WM.
pub struct ForeignToplevelState {
    #[allow(dead_code)] // kept for symmetry with the other *State globals
    global: GlobalId,
    instances: Vec<ZwlrForeignToplevelManagerV1>,
}

impl ForeignToplevelState {
    pub fn new<D: ForeignToplevelHandler>(dh: &DisplayHandle) -> Self {
        let global = dh.create_global::<D, ZwlrForeignToplevelManagerV1, _>(
            FOREIGN_TOPLEVEL_VERSION,
            ForeignToplevelGlobalData,
        );
        Self {
            global,
            instances: Vec::new(),
        }
    }
}

impl<D: ForeignToplevelHandler>
    GlobalDispatch<ZwlrForeignToplevelManagerV1, ForeignToplevelGlobalData, D>
    for ForeignToplevelState
{
    fn bind(
        state: &mut D,
        _dh: &DisplayHandle,
        _client: &Client,
        resource: New<ZwlrForeignToplevelManagerV1>,
        _global_data: &ForeignToplevelGlobalData,
        data_init: &mut DataInit<'_, D>,
    ) {
        let instance = data_init.init(resource, ());
        state.foreign_toplevel_state().instances.push(instance);
        // Bind-time replay of already-open windows lands with the sync
        // machinery (e17s01t4/t6).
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
