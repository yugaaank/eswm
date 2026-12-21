# Glass cache lifetime

Remove a layer's mask and diagnostic ID when its role is destroyed.
Before GPU cleanup on a blur-disabled frame, drop shared, liquid, xray
and private window snapshots and scratch textures. Keep live layer masks
for shadow bounds. Missing raw textures force recapture when re-enabled.
Run full preflight. Live checks cover opening and closing shell layers
and toggling blur off and on while watching driver memory.
