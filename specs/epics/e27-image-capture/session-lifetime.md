Restore output and window capture by default. A session must remain usable
after its client destroys the source handle. Keep constraints per session,
use monotonic frame timestamps and test repeated captures after source release.

An outstanding window capture must wake an idle output. Deliver frame callbacks
to the captured tree even when it is off workspace and the display has no damage.
Leave other hidden windows asleep and stop waking when requests end.
