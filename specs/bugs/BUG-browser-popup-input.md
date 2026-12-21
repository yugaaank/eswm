# Browser popup clicks reach the page

The session logs contain no popup press probe. Rendering walks child surfaces,
but pointer_focus always returns the root for ordinary windows and popups.
Non-grabbed popup presses also reach window actions. Test child origins and
root fallback, use Smithay tree targeting, and isolate popup presses.
Verify by clicking an extension control over a link and closing the popup.
Baseline preflight has 45 socket/peer credential failures in the sandbox.
