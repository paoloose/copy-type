# Linux Helper Threat Model

The helper is a privileged boundary and is not ready for production use until all controls below are implemented and tested.

## Required Controls

- Authenticate the Unix peer and bind authorization to the current D-Bus/logind session, not a caller-supplied session ID.
- Require active local graphical session, matching UID, unlocked state, non-greeter class, and active seat.
- Revoke leases on lock, session switch, suspend, logout, device pause, bus disconnect, client disconnect, and watchdog expiry.
- Accept only bounded framed messages and balanced key-action chunks.
- Never expose raw physical key identities to the application.
- Never accept clipboard text from the application.
- Keep every acknowledged chunk in neutral key state.
- Exclude the helper's virtual input device from observation.
- Release keys and destroy virtual devices on every disconnect or failure.
- Restrict the service with systemd device, filesystem, namespace, syscall, capability, address-family, and watchdog policies.

The current repository implements the bounded protocol state machine and a same-UID development socket boundary. That is insufficient for the version 1 security guarantee and is intentionally reported as not ready in the capability matrix.
