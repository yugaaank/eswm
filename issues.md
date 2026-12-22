# Open issues

## Physical Caps Lock light does not follow the lock state

Press Caps Lock twice on a keyboard with a Caps Lock light. The light should turn on and then off as the lock state changes. On the reported laptop, the light stays off.

eswm sets the keyboard LEDs when a device connects in `src/udev.rs`. The `SeatHandler` implementation in `src/main.rs` does not handle Smithay’s `led_state_changed` callback.

When fixing this, forward the seat’s LED state to all connected keyboards through libinput. Verify that the built-in and external keyboard lights stay in sync when toggling Caps Lock from either keyboard and after reconnecting one.
