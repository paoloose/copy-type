# Privacy and Diagnostics

- Clipboard text is held in memory only for the current activation and committed run.
- Clipboard text, fingerprints, target titles, output plans, and observed key identities are not logged.
- Settings contain shortcut, speed, launch-at-login, and override configuration only.
- Notifications contain counts and failure categories, never full clipboard text.
- Native plans are released when confirmation defers a run, when a run ends, and on cleanup.
- Helper protocol messages contain precompiled key actions but no original Unicode clipboard string.
- The helper has no network listener; package service hardening must restrict it to local Unix IPC and required input devices.
- Diagnostics may report backend identity, capability state, action counts, timing, and failure category.
