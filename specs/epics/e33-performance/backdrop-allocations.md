# Backdrop allocation pass

Reserve the known layer and capture source counts. Move the temporary
layer list into the xray key after the shared key's last use. Preserve
source order, cache invalidation, and the lazy allocation of filtered lists.
Verify with cargo test backdrop and full preflight.
