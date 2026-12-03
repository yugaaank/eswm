# Security Policy

## Supported versions

| Version | Supported |
|---------|-----------|
| `main` (unreleased 0.1.0 line) | Yes |
| Older tags and forks | No |

eswm is pre-1.0. Security fixes land on `main` first.

## Reporting a vulnerability

**Do not open a public issue for a security bug.**

Use GitHub's private vulnerability reporting for this repository: open the
**Security** tab, choose **Report a vulnerability**, and describe the issue.
If that channel is unavailable, email **yugaaank@users.noreply.github.com**
and wait for a reply before disclosing details publicly.

Include, if you can:

- affected commit or version,
- impact and an attacker's preconditions,
- reproduction steps or a proof of concept,
- suggested fix, if you have one.

You should get an acknowledgement within a few days. Keep the report private
until a fix is available or the maintainer agrees to disclosure.

## In scope

- Keyboard or password material leaking into logs or IPC (eswm logs keys only
  at trace level and stores logs under `$XDG_STATE_HOME/eswm` with mode 0600).
- Escaping the compositor's input or focus model, including `ext_session_lock_v1`
  lock-screen bypass (input reaching normal windows while locked, or unlock
  confirmed before every output presented a cleared frame) or cross-window
  activation through a client protocol.
- Permission or ownership errors on the command and event sockets.
- Privilege problems in DRM/libseat startup, master release and session restore.
- Memory-safety bugs reachable from an unprivileged Wayland client.

## Out of scope

- Issues that require local physical access or an already-compromised user session.
- Vulnerabilities in client applications, portals, display managers or the Linux
  kernel that are not caused by eswm.
- Missing hardening that does not create a demonstrable privilege or data boundary
  crossing (for example a missing optional header with no attack path).
- Behavioral differences from Hyprland; compatibility is not a security promise.

## Disclosure

Once a fix is ready, the maintainer will coordinate a release and credit the
reporter if they wish. See [CHANGELOG.md](CHANGELOG.md) for released changes.
