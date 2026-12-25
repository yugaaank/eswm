# Wayland protocols

eswm implements the following Wayland protocol families.

## Core Wayland

- `wl_compositor` / `wl_surface`
- `wl_subcompositor`
- `wl_shm`
- `wl_seat`, including pointer, keyboard, and touch
- `wl_output`
- `wl_data_device_manager`, including clipboard and drag-and-drop
- Primary selection
- `wp_viewporter`
- `zwp_linux_dmabuf_v1`

## Desktop shell

- `xdg_wm_base` (`xdg_surface`, `xdg_toplevel`, and `xdg_popup`)
- `zxdg_decoration_manager_v1`
- `zwlr_layer_shell_v1`
- `xdg_activation_v1`

## Input and interaction extensions

- `wp_relative_pointer_v1`
- `zwp_pointer_constraints_v1`
- `zwp_pointer_gestures_v1`
- `wp_cursor_shape_v1`
- `zwp_keyboard_shortcuts_inhibit_v1`
- `zwp_virtual_keyboard_v1`

## Display and synchronization

- `wp_presentation`
- `wp_fractional_scale_v1`
- `linux-drm-syncobj-v1`
- `wp_alpha_modifier_v1`
- `wp_single_pixel_buffer_v1`

## Session and idle management

- `ext_session_lock_v1`
- `zwp_idle_inhibit_manager_v1`
- `ext_idle_notify_v1`
- `security-context-v1`

## Selection and control

- `zwlr_data_control_manager_v1`
- Primary selection protocol

## Window-management discovery

- `zwlr_foreign_toplevel_management_v1`
- `ext_foreign_toplevel_list_v1` via Smithay

## Screen capture

- `zwlr_screencopy_manager_v1`
- `ext_output_image_capture_source_manager_v1`
- `ext_foreign_toplevel_image_capture_source_manager_v1`
- `ext_image_copy_capture_manager_v1`
- Associated image-capture source, session, frame, and cursor-session objects

The Smithay-delegated protocols are registered in [`src/main.rs`](../src/main.rs#L3941),
DMABUF in [`src/udev.rs`](../src/udev.rs#L645), and the custom
foreign-toplevel, screencopy, and image-capture protocols in
[`src/main.rs`](../src/main.rs#L1590).

XWayland is not implemented, so X11 compatibility is outside eswm's current
protocol surface.
