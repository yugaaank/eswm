# Window snapshot budget

Limit cached ABGR8888 payloads to 128 MiB across outputs, including active
fades. Count once during pruning and update on successful replacement.
Reject oversized or over-budget captures before GPU allocation. Keep stable
entries and remove stale wrong-size snapshots on refusal. Existing fallback
paths handle misses. Driver overhead and temporary frame references are
outside this cache limit. Test exact fit, replacement, overflow and refusal.
