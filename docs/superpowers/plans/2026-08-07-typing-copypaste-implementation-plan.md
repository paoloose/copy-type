# Typing Copypaste Implementation Plan

Date: 2026-08-07
Design: `docs/superpowers/specs/2026-08-07-typing-copypaste-design.md`

## Delivery Strategy

Build the product in independently releasable vertical slices. Do not start all platform adapters at once. Each platform must pass a feasibility gate before its production adapter is built, and each completed adapter must pass the shared contract suite before the next platform begins.

Order:

1. Repository, toolchain, policy, and shared types.
2. Pure state machine and text planner.
3. Native API feasibility spikes and benchmark harness.
4. macOS reference adapter and first usable vertical slice.
5. Windows adapter.
6. Linux X11 adapter.
7. Wayland capability router and portal/direct-protocol adapters.
8. Hardened Linux cancellation/helper service.
9. Cross-platform settings and status UI.
10. Installers, CI matrix, compatibility testing, and release benchmarks.

The macOS slice is first because the development host is macOS 26.5.2 arm64 and Rust is not yet installed. It will validate the core architecture before Linux privilege separation and Wayland variability are introduced.

## Engineering Decisions

- Use a Rust workspace and direct native APIs for timing-sensitive behavior.
- Use one platform-neutral state machine and planner.
- Use `objc2` framework crates on macOS, the official `windows` crate on Windows, `x11rb` plus XKB/XTest bindings on X11, and `ashpd`/`reis` plus generated Wayland bindings on Wayland.
- Treat Enigo, rdev, xdotool, wtype/wrtype, wdotool, ydotool, keyd, xremap, Kanata, Espanso, PowerToys, and AutoHotkey as references and comparison tools, not runtime dependencies.
- Use portal/direct backend capability detection rather than desktop-name branching where possible.
- Fail closed. A backend is ready only after a real capability probe, not because a library initialized or a protocol name exists.
- Classify cancellation input as `external/non-self`, not provably physical. Native APIs cannot establish cryptographic hardware provenance.
- Keep every Unicode scalar and every explicit chord atomic across batching and cancellation boundaries.
- Do not use lossy text decoding.
- Do not use shell commands in runtime input paths.
- Keep platform event callbacks allocation-free or bounded and move work to worker threads.

## Phase 1: Repository and Toolchain

### Task 1.1: Install and pin Rust

Files:

- Create `rust-toolchain.toml`.
- Create `.cargo/config.toml` only if target linker configuration is needed.
- Create `README.md` with prerequisites.

Actions:

1. Install `rustup` using the official installer.
2. Install the current stable toolchain, `rustfmt`, and `clippy`.
3. Pin that exact stable channel in `rust-toolchain.toml`.
4. Add compilation targets only when their native CI jobs exist; do not pretend cross-compilation validates runtime APIs.
5. Record the installed `rustc`, `cargo`, and host triple in the README.

Verification:

- `rustc --version`
- `cargo --version`
- `cargo fmt --version`
- `cargo clippy --version`

### Task 1.2: Create the workspace

Files:

- Create root `Cargo.toml`.
- Create `crates/core/`.
- Create `crates/text-plan/`.
- Create `crates/platform/`.
- Create `crates/app/`.
- Create target-gated `crates/platform-macos/`, `crates/platform-windows/`, and `crates/platform-linux/`.
- Create `crates/linux-helper/` only when Phase 8 starts.
- Create `crates/test-target/` and `crates/bench-driver/`.

Actions:

1. Enable workspace dependency inheritance and resolver 3.
2. Set `unsafe_code = "deny"` by default; allow narrowly scoped unsafe modules only in native adapters with documented invariants.
3. Enable strict Clippy groups without enabling unstable or noisy lints globally.
4. Use `thiserror` for library errors and reserve `anyhow` for binary boundaries.
5. Use `serde` for versioned settings and protocol data.
6. Add `cargo-deny` policy for licenses, advisories, duplicate native bindings, and untrusted Git dependencies.
7. Commit `Cargo.lock` because this is an application.

Verification:

- `cargo check --workspace --all-targets`
- `cargo fmt --all -- --check`
- `cargo clippy --workspace --all-targets -- -D warnings`
- `cargo deny check`

### Task 1.3: Define CI before platform code

Files:

- Create `.github/workflows/ci.yml`.
- Create `.github/dependabot.yml` or an equivalent dependency-update policy.

Actions:

1. Run formatting, linting, unit tests, dependency policy, and docs on macOS, Windows, Ubuntu, and Fedora-compatible jobs.
2. Separate host-runnable unit tests from desktop-session integration tests.
3. Cache Cargo registry/build data without caching credentials or TCC state.
4. Add sanitizer/Miri jobs only for pure crates and protocol parsers where supported.
5. Add fuzz targets later for settings and helper protocol parsers.

## Phase 2: Shared Domain Model

### Task 2.1: Define normative units and limits

Files:

- Create `crates/platform/src/action.rs`.
- Create `crates/platform/src/capability.rs`.
- Create `crates/platform/src/error.rs`.

Define:

- `SourceText`: strict Unicode scalar sequence after CRLF/CR canonicalization.
- `LogicalAction::TextScalar(char)`.
- `LogicalAction::Chord(KeyChord)`.
- `NativeAtom`: adapter-private indivisible emission unit.
- One literal scalar equals one logical action, regardless of UTF-8/UTF-16/native event count.
- One chord equals one logical action and is atomic from first modifier-down through final modifier-up.
- A surrogate pair remains inside one scalar action.

Set initial hard limits:

- Clipboard transfer: 8 MiB encoded input maximum.
- Canonical source: 1,000,000 Unicode scalars maximum.
- Compiled plan: 2,000,000 logical actions maximum.
- Token source: 1,024 scalars maximum.
- Rule count: 1,024 maximum.
- One rule replacement: 100,000 logical actions maximum.

Reject above-limit content before storing a pending approval. Make limits constants covered by boundary tests; do not expose them as version 1 settings.

### Task 2.2: Implement the override compiler test-first

Files:

- Create `crates/text-plan/src/lib.rs`.
- Create `crates/text-plan/src/canonicalize.rs`.
- Create `crates/text-plan/src/override_rules.rs`.
- Create `crates/text-plan/src/compile.rs`.
- Create unit and property tests beside modules.

Actions:

1. Canonicalize source and configured token line endings with the same function.
2. Reject duplicate canonical source tokens.
3. Build a trie or equivalent deterministic longest-prefix matcher.
4. Emit replacement actions without recursively matching replacement output.
5. Ship built-in newline and tab rules as ordinary editable rules with stable IDs.
6. Preserve all unmatched scalars exactly.
7. Compute source scalar count, source newline count, expanded logical action count, and warning reasons.
8. Base the unthrottled long-run warning on the larger of source scalar count and expanded action count so short tokens cannot hide huge expansions.

Tests:

- CRLF, CR, and LF equivalence.
- Combining sequences remain unnormalized.
- Longest token wins.
- Duplicate canonical rules fail.
- Replacement output is not rescanned.
- Built-in tab to one space.
- Built-in newline to Enter and custom newline to Shift+Enter.
- Expansion and source limits.
- Property: compilation terminates and output order is deterministic.

### Task 2.3: Implement the core state machine test-first

Files:

- Create `crates/core/src/lib.rs`.
- Create `crates/core/src/state.rs`.
- Create `crates/core/src/event.rs`.
- Create `crates/core/src/effect.rs`.
- Create `crates/core/src/run.rs`.

Use a pure reducer:

```text
(State, Event) -> (State, Vec<Effect>)
```

Events include:

- Activation observed.
- Clipboard snapshot loaded or failed.
- Plan compiled or failed.
- Native preflight succeeded or failed.
- Trigger fully released.
- External key-down observed.
- Injection batch completed.
- Injection completed, cancelled, or failed.
- Backend lost readiness.
- Session locked, switched, suspended, or ended.
- Shutdown requested.

Effects include:

- Read clipboard.
- Compile/preflight.
- Notify.
- Arm/disarm observer.
- Begin/cancel injection.
- Release synthetic state.
- Persist settings.

Rules:

- Snapshot the shortcut, speed, overrides, backend identity, and warning reasons when a run commits.
- A second confirmation read that is non-text, empty, malformed, or different replaces or clears the old approval through the normal first-activation path.
- If current settings introduce a warning reason not shown by the pending confirmation, show a new combined warning instead of starting.
- Shutdown always passes through cleanup before exit.
- Backend health loss fails closed.
- After cancellation, wait for all shortcut keys to be up before rearming.

Tests:

- Exhaustive transition table.
- Invalid event ordering.
- Confirmation replacement and consumption.
- New warning after settings change.
- Cancellation before first emitted atom.
- Re-trigger during typing.
- Shutdown during every non-idle state.
- Backend/session revocation during typing.

## Phase 3: Feasibility Spikes and Benchmark Harness

Do not hide unresolved platform behavior behind abstractions. Build disposable native spikes under `spikes/`; record results in `docs/engineering/spikes/`. A failed gate changes the support matrix before production code proceeds.

### Task 3.1: Build the controlled target

Files:

- Implement `crates/test-target/`.

Requirements:

- Native editable field with no paste shortcut dependency.
- Log key-down/up, text-input, timestamps, modifiers, and received text to memory.
- Expose a local test protocol to clear, fetch, and checksum the field.
- Provide modes that emulate a terminal-like target and an app that deliberately drops events above a configurable rate.
- Never use this target as evidence for arbitrary third-party apps; it is the instrumentation baseline.

### Task 3.2: Define benchmark metrics before optimizing

Files:

- Implement `crates/bench-driver/`.
- Create `docs/engineering/benchmark-methodology.md`.

Measure separately:

- Planner throughput.
- Native submission throughput.
- Target-consumption throughput.
- Correctness and first failure rate.
- Dropped, duplicated, or reordered scalars.
- Activation-to-first-atom latency.
- External-key callback-to-last-submission latency.
- Trailing accepted scalar count after cancellation.
- Idle and active CPU.
- Resident memory.
- Cold/warm startup.
- 1-hour and overnight stability.

Method:

- At least 100 runs for latency distributions and 30 runs for expensive app-matrix cases.
- Report median, p95, p99, maximum, mean, and standard deviation.
- Test idle and saturated CPU, memory pressure, sleep/wake, display lock/unlock, and focus change.
- Preserve raw JSON results as CI artifacts.
- Compare against platform reference tools on the same host: Espanso or Hammerspoon/macOS, AutoHotkey or PowerToys/Windows, xdotool/X11, wtype or wdotool/Wayland, and ydotool/uinput where applicable.
- Do not copy published anecdotal throughput numbers into acceptance criteria.

### Task 3.3: macOS spike

Validate on macOS 26.5.2 arm64 and the second supported major version:

1. `RegisterEventHotKey` conflict behavior, trigger consumption, and release observation.
2. Listen-only `CGEventTap` permission, timeout/disable callbacks, self-tag preservation using `kCGEventSourceUserData`, and Secure Event Input behavior.
3. `CGPreflightListenEventAccess` and `CGPreflightPostEventAccess` separately.
4. `CGEventKeyboardSetUnicodeString` with one scalar per event versus bounded UTF-16 chunks; never split surrogate pairs or grapheme clusters.
5. Keycode 0 versus Space placeholder and whether key-up is needed.
6. TextEdit, Safari, Chromium, Firefox, VS Code/Electron, Terminal, iTerm2, Qt, and Java targets.
7. Combining marks, emoji, ZWJ sequences, CJK, Arabic, newline, and explicit chords.
8. Focus changes between batches.

Gate:

- Select the smallest injection unit that is exact across the supported target matrix.
- If no Unicode path works in a target, list that target as unsupported; do not add clipboard paste fallback.
- Do not add IOHIDManager, DriverKit, or a root helper unless evidence proves the user-space path cannot meet an approved requirement.

### Task 3.4: Windows spike

Validate on supported Windows 11 builds:

1. `RegisterHotKey` plus `MOD_NOREPEAT` and AltGr layouts.
2. Raw Input with `RIDEV_INPUTSINK | RIDEV_DEVNOTIFY` for trigger release and cancellation.
3. Whether this process's and another process's `SendInput` events appear as Raw Input and what `hDevice` contains.
4. If Raw Input cannot reliably classify external versus synthetic events, validate an on-demand `WH_KEYBOARD_LL` fallback that ignores all `LLKHF_INJECTED` events.
5. `KEYEVENTF_UNICODE` BMP, supplementary, combining, and ZWJ text.
6. Physical chord emission with `MapVirtualKeyExW` and extended-key flags.
7. Partial `SendInput` return handling.
8. Equal-, lower-, and higher-integrity targets.

Gate:

- Prefer Raw Input only if the classification matrix is stable across internal, USB, Bluetooth, touch keyboard, RDP, own synthetic, and foreign synthetic sources.
- Otherwise use the short-lived low-level hook and treat silent hook removal as backend health failure.

### Task 3.5: Linux feasibility matrix

Build native probes, not product code, for:

- X11: XKB state, XI2 raw events, passive grabs, XTest, temporary spare-keycode mapping, X11 clipboard transfer.
- GNOME Wayland: Global Shortcuts, Remote Desktop, Clipboard portal, libei, restore tokens, denial/revocation behavior.
- KDE Wayland: same portal matrix and actual keysym/text behavior under non-US layouts.
- wlroots: Global Shortcuts support, `ext-data-control-v1`, legacy data control, `zwp_virtual_keyboard_v1`, custom XKB keymap behavior, and compositor-specific limitations.
- evdev/uinput: helper-local cancellation, virtual-device exclusion, active layout mismatch, lock/switch revocation, and compositor acceptance.

Gate:

- Produce `docs/engineering/linux-capability-matrix.md` with versioned, tested claims.
- Portal denial or revocation is terminal for that capability during the current request; never silently bypass a user's denial with a more privileged fallback.
- If a compositor has no exact text path, report unsupported text classes or unsupported backend. Do not label uinput universal.

## Phase 4: macOS Reference Adapter

### Task 4.1: Native event-loop shell

Files:

- Implement `crates/platform-macos/src/runtime.rs`.
- Implement `crates/app/src/macos.rs`.

Actions:

1. Run AppKit on the main thread.
2. Own `NSStatusItem`, settings-window lifecycle, and `RegisterEventHotKey` callbacks there.
3. Send bounded commands to the core worker.
4. Keep the event-tap callback limited to classification, timestamp capture, and atomic/channel notification.
5. Handle event-tap disabled-by-timeout/user-input events by re-enabling once, then fail readiness if recurrence exceeds policy.

### Task 4.2: Clipboard, permission, and notification services

Files:

- Implement `clipboard.rs`, `permissions.rs`, `notification.rs`, and `startup.rs`.

Requirements:

- Read `NSPasteboard.general` only on activation.
- Prefer the standard string representation and reject unavailable/malformed/oversized content.
- Reflect current pasteboard access behavior where available.
- Check listen and post permissions independently.
- Detect Secure Event Input and block activation/injection.
- Use a non-activating system notification or panel fallback; do not steal focus.
- Use `SMAppService.mainApp` for launch at login.

### Task 4.3: Injector

Files:

- Implement `injector.rs` and `observer.rs`.

Requirements:

- Use a dedicated `CGEventSource` and random per-process 64-bit user-data tag.
- Post to the global event stream, not a remembered PID.
- Snapshot frontmost PID at commit and cancel if it changes before or during a batch.
- Use spike-selected Unicode event sizing.
- Emit explicit chords as balanced down/up sequences.
- Preserve user modifier state and never synthesize lock-key toggles for literal text.
- Keep in-flight atoms below the measured cancellation suffix bound.

Verification:

- Shared adapter contracts.
- Native test-target matrix.
- TCC clean-state manual test.
- Secure Input and focus-change cancellation.
- Sleep/wake and fast-user-switch test.

## Phase 5: Windows Adapter

### Task 5.1: Message-loop and tray runtime

Files:

- Implement `crates/platform-windows/src/runtime.rs`.
- Implement a hidden top-level `HWND` and dedicated message-loop thread.

Requirements:

- Handle `WM_HOTKEY`, `WM_INPUT`, device changes, tray callbacks, and `TaskbarCreated` promptly.
- Restore the tray icon after Explorer restart.
- Register the shortcut transactionally: register new, then remove old only after success.

### Task 5.2: Strict clipboard reader

Requirements:

- Open `CF_UNICODETEXT` with bounded retry for temporary clipboard contention.
- Use `GlobalSize` and a bounded NUL search.
- Reject odd/truncated storage, missing terminator, malformed UTF-16, embedded NUL tail ambiguity, and limits.
- Use `String::from_utf16`, never lossy decoding.

### Task 5.3: Observer and injector

Requirements:

- Implement the spike-selected Raw Input or low-level-hook path.
- Track per-device make/break state to ignore autorepeat and identify a new external down transition.
- Tag every `SendInput` event through `dwExtraInfo` even if Raw Input is selected.
- Encode each Unicode scalar to one UTF-16 unit pair or one surrogate-pair atom.
- Send each scalar atom and chord atom in one native call when practical.
- Verify the returned inserted-event count; partial insertion triggers balanced cleanup and partial-output failure.
- Compare target process integrity level before starting; fail closed if higher or indeterminate.
- Keep `asInvoker`, `uiAccess=false`, and never request administrator rights.

Verification:

- Notepad, Chromium, Firefox, VS Code/Electron, Windows Terminal, conhost, and an RDP client.
- US, international, and AltGr layouts.
- Touch keyboard and RDP-originated external input classification.
- Normal and elevated target behavior.
- 100% CPU stress and hook/Raw Input health.

## Phase 6: Linux X11 Adapter

### Task 6.1: X11 transport and clipboard

Files:

- Implement `crates/platform-linux/src/x11/`.

Requirements:

- Use `x11rb` for connection, events, selections, and XKB where supported.
- Strictly decode `UTF8_STRING`; use legacy `STRING` only when exact Latin-1 conversion is possible and explicitly tested.
- Handle incremental (`INCR`) transfers, owner disappearance, timeout, and size bounds.

### Task 6.2: Shortcut and observer

Requirements:

- Use XI2 passive key grabs or the minimal compatible X grab path for configured shortcuts.
- Consume the activation chord.
- Use XI2 2.1+ raw key events for release tracking and cancellation because raw events continue through grabs.
- Track source device IDs and hierarchy changes; exclude known self-generated events through run state and expected atom matching because XI2 has no general injected-key marker.
- Define cancellation as external/unexpected input, not proven physical input.

### Task 6.3: XKB/XTest injection

Requirements:

- Resolve keysyms through the live XKB keymap and state.
- For a missing keysym, use the xdotool-style temporary mapping only on a fully unused keycode; restore it through an RAII guard after an X server round trip.
- Serialize temporary keymap mutations process-wide and detect external keymap changes.
- Use XTest for key down/up with explicit flush/round-trip boundaries chosen by benchmarks.
- Do not use uinput on X11 unless the user explicitly selects an unsupported experimental path later.

Verification:

- US, Dvorak, German, and layout switching.
- XWayland excluded from native-X11 readiness detection.
- Terminal and remote-desktop targets where synthetic handling differs.
- Grab conflicts and keymap restoration after induced failure.

## Phase 7: Wayland Capability Router

### Task 7.1: Capability model

Files:

- Implement `crates/platform-linux/src/wayland/capabilities.rs`.

Probe independently:

- Activation source.
- Clipboard source.
- Text injection source.
- Chord injection source.
- External-key observer.
- Persistence/restore capability.

Do not infer one from another. Store a diagnostic reason and version for each probe.

Backend priority:

1. User-authorized portals/libei.
2. Direct compositor-advertised protocols with explicit protocol capability.
3. Hardened helper for external-key observation and only those keycode actions whose exact mapping has been established.
4. Unsupported.

An explicit portal denial or revocation blocks automatic fallback for the denied capability until the user chooses a clearly labeled alternative in settings.

### Task 7.2: Portal stack

Files:

- Implement `portal_shortcut.rs`, `portal_clipboard.rs`, `portal_remote_desktop.rs`, and `libei.rs`.

Requirements:

- Use `ashpd` for portal request/session handling where its API exposes the required semantics; use `zbus` directly for missing interfaces rather than shelling out.
- Use `reis` only after the spike confirms protocol coverage and version compatibility.
- Treat the portal-returned shortcut trigger as the source of truth; it may differ from the preferred shortcut.
- Use `Activated`/`Deactivated` as opaque shortcut state rather than assuming key identities.
- Request Clipboard integration before starting the Remote Desktop session.
- Persist restore tokens only when granted, rotate them after use, and clear them on revocation.
- Close sessions and zero in-memory clipboard data on lock, switch, suspend, or app exit.

### Task 7.3: Direct Wayland stack

Files:

- Implement generated bindings for `ext-data-control-v1`, legacy wlroots data control, and `zwp_virtual_keyboard_v1` behind separate features.

Requirements:

- Prefer `ext-data-control-v1` over deprecated wlroots data control.
- Handle MIME offers, strict UTF-8, transfer timeout, source disappearance, and limits.
- For virtual keyboard, supply a per-run XKB keymap generated from required keysyms, inspired by wtype/wrtype, rather than assuming the user's physical layout.
- Verify compositor handling of the virtual keyboard's keymap; known compositor regressions must fail readiness.
- Do not claim GNOME/KDE support for direct virtual keyboard where the protocol is absent or unauthorized.

### Task 7.4: Activation on desktops without Global Shortcuts

Use the approved degraded behavior:

- The helper may observe the configured chord and the chord may also reach the target.
- Clearly display this in backend status.
- If helper authorization is unavailable, offer documented compositor-binding setup that invokes a narrow app activation endpoint; do not silently edit compositor configuration.

## Phase 8: Hardened Linux Helper

This helper is mandatory for the Linux version 1 any-key cancellation guarantee. Portal/direct injection may work without it, but Linux readiness is partial until cancellation observation is authorized.

### Task 8.1: Threat model and protocol

Files:

- Create `docs/security/linux-helper-threat-model.md`.
- Create `crates/linux-helper-protocol/` as a no-unsafe parser crate.
- Fuzz every decoder and state transition.

Threats:

- Another process under the same UID requesting arbitrary injection.
- PID reuse or credential races.
- Session lock/switch after authorization.
- Stalled or disconnected client leaving keys held.
- Malformed or oversized messages.
- Virtual-device feedback loops.
- Device hotplug and `SYN_DROPPED`.

Protocol:

- System D-Bus service, not an ad hoc world-accessible Unix socket.
- One short-lived polkit-authorized lease per app connection.
- Authenticate the D-Bus unique name and resolve credentials through the bus.
- Resolve the caller PID to a concrete logind session with `GetSessionByPID`; never trust a caller-supplied PID.
- Require matching UID, local non-remote user session, active seat/session, non-greeter class, and unlocked hint.
- Bind authorization to the D-Bus connection lifetime and logind session.
- Use privacy-preserving events: `ActivationObserved`, `TriggerReleased`, `ExternalKeyDown`, `ShortcutRearmed`, and health/revocation signals; do not expose arbitrary key identities.
- Helper-local cancellation stops helper injection before notifying the app.

### Task 8.2: Device leases and session revocation

Prefer logind session control and `TakeDevice` file descriptors where practical, because they are paused/revoked with session activity. If distro/session constraints require direct opens, document and test the alternative separately.

Monitor:

- `Session.Active`, `Session.State`, `Session.LockedHint`, and class/type.
- `Seat.ActiveSession`.
- `SessionRemoved`.
- `PrepareForSleep`.
- `PauseDevice`/`ResumeDevice` when using logind leases.
- D-Bus client disconnect.

On any revocation:

- Stop locally.
- Release all synthetic state.
- Close device FDs.
- Destroy virtual devices.
- Revoke the app lease.

### Task 8.3: evdev observer and uinput fallback

Requirements:

- Use the maintained Rust `evdev` crate or libevdev FFI only after comparison; ensure `SYN_DROPPED` recovery.
- Enumerate keyboard-capable devices and monitor hotplug.
- Exclude the helper's stable vendor/product/name/phys identity and known virtual devices where policy demands it.
- Do not claim remaining devices are physically genuine.
- Keep the uinput device persistent for the lease to avoid desktop-recognition delay.
- Every acknowledged chunk ends in neutral key state; no open chord crosses IPC boundaries.
- Add a run lease deadline, heartbeat, chunk timeout, and watchdog cleanup.
- Never grant the app `/dev/input` or `/dev/uinput` directly and never add the user to the `input` group.
- Do not use uinput for literal Unicode unless the capability probe has a verified exact mapping; portal or virtual-keyboard keymap paths remain preferred.

### Task 8.4: systemd and polkit hardening

Files:

- Add D-Bus service activation, systemd service, polkit action, tmpfiles/sysusers only if needed, and package assets.

Use:

- `NoNewPrivileges=yes`.
- `ProtectSystem=strict`.
- `ProtectHome=yes`.
- `PrivateTmp=yes`.
- Restrictive `DevicePolicy`/`DeviceAllow` compatible with hotplug or logind FD passing.
- Empty capability bounding set unless empirical setup proves a capability is required.
- `RestrictAddressFamilies=AF_UNIX`.
- `RestrictNamespaces=yes`.
- Tight syscall filter validated on both supported distributions.
- `WatchdogSec` and bounded restart policy.

Do not install permissive polkit JavaScript rules. The action policy requires active-local user authentication/authorization according to the final threat model.

Verification:

- Unauthorized same-UID process.
- PID reuse attempt.
- Lock, switch, suspend, logout, helper crash, app crash, bus restart.
- Device removal during held modifier.
- Malformed/fuzzed protocol.
- Stalled client and watchdog.
- No key identities or typed text in journal output.

## Phase 9: Settings, Status, and Accessibility

### Task 9.1: UI framework decision spike

Compare a minimal native shell using `winit + tray-icon + muda` with a small accessible settings window. Do not commit to egui solely for convenience because override editing and permission remediation need keyboard and screen-reader support.

Decision criteria:

- Accessible labels, focus order, high contrast, keyboard-only use.
- Native event-loop compatibility on all platforms.
- Stock GNOME fallback when no tray host exists.
- Binary/RSS measured on release builds, not web estimates.
- No JavaScript runtime unless it demonstrably improves accessibility enough to justify Tauri/WebView overhead.

### Task 9.2: Implement settings and persistence

Files:

- Create versioned settings types in `crates/app/src/settings/`.

Requirements:

- Atomic write, file sync, directory sync where supported, and backup/recovery of one previous valid version.
- Transactional shortcut changes.
- Defer shortcut/backend-affecting changes while a run is committed.
- Validate overrides before saving and preflight again per run.
- Never persist pending approvals, source text, output plans, or clipboard fingerprints.
- Bound diagnostic history and exclude content.

### Task 9.3: Tray-independent recovery

- Use native tray/menu bar where available.
- On stock GNOME without an AppIndicator host, expose a normal launcher-visible settings/status window and desktop action.
- Notifications are transient hints; every actionable failure also appears in persistent status UI.
- Add About, diagnostics export with privacy filtering, permission remediation, launch-at-login, enable/disable, and Quit.

## Phase 10: Packaging and Release Engineering

### Task 10.1: Packaging tool validation

Spike `cargo-packager` against the real workspace before standardizing it. Use platform-specific tools when unified packaging cannot express privileged assets safely.

- macOS: app bundle plus DMG through cargo-packager or native `hdiutil`; no helper package.
- Windows: WiX v4 MSI; stable upgrade code, per-user install unless native constraints require otherwise.
- Debian: `cargo-deb` or explicit package build with systemd/D-Bus/polkit assets and maintainer scripts.
- RPM: `cargo-generate-rpm` or explicit rpmbuild spec with equivalent assets and scriptlets.

Do not use abandoned `cargo-bundle`, old `cargo-wix`, or runtime installer shell scripts.

### Task 10.2: Installer lifecycle tests

Test in clean VMs:

- Install, first launch, permission flow, launch at login.
- Upgrade with settings migration and helper restart.
- Disable/uninstall while idle and while helper is running.
- Remove services, D-Bus activation, polkit assets, virtual devices, startup entries, and app files.
- Preserve user settings on ordinary uninstall only if documented; provide purge instructions.
- Verify unsigned Gatekeeper and SmartScreen instructions and checksums.

### Task 10.3: Supported release matrix

Pin versions at release time instead of using “current”:

- macOS: exact latest two major versions, Apple Silicon runtime tested.
- Windows: exact supported Windows 11 releases, x86-64.
- Debian family: Ubuntu 24.04 LTS GNOME X11/Wayland where capabilities exist.
- RPM family: a supported Fedora release at release time, not Fedora 42.
- KDE Plasma: one supported distro with exact Plasma/KWin/portal versions.
- wlroots: one exact compositor/version with direct-protocol path.

Intel macOS and Linux arm64 remain developer artifacts only until native runtime hosts validate them.

## Phase 11: Release Validation

### Task 11.1: Shared correctness gate

Every supported backend must demonstrate:

- Zero emission on every preflight failure.
- Exact controlled-target output for its declared Unicode classes.
- Deterministic overrides.
- One-run second-hotkey confirmation.
- No held synthetic key after any exit path.
- External-key cancellation without suppressing that key.
- Session/backend revocation fail-closed behavior.

### Task 11.2: Cancellation SLO

The 50 ms requirement is an SLO measured from the backend's external-key callback to the last subsequently submitted native atom.

Release gate:

- p99 <= 25 ms under normal load.
- maximum <= 50 ms across the release test sample under normal and defined stress load.
- Maximum trailing accepted output is reported separately per backend and must not exceed the measured, documented batch bound.
- Linux helper cancellation occurs locally; it must not wait for an IPC round trip.
- Observer health loss cancels immediately and marks the backend unready.

### Task 11.3: Throughput tuning

Do not optimize for one universal character rate. For each backend/target pair:

1. Binary-search the highest zero-error rate over repeated 10,000-scalar corpora.
2. Record first-failure and sustained-safe rates.
3. Set conservative paced presets from measured target classes.
4. Keep Unthrottled as requested, with explicit warning that target applications may drop input.
5. Validate batching changes against cancellation suffix and CPU, not throughput alone.

### Task 11.4: Long-run and lifecycle validation

- 10,000 activation/cancel cycles.
- One-hour continuous paced run in the controlled target.
- Overnight idle with periodic health probes.
- Repeated sleep/wake and lock/unlock.
- Device hotplug and layout changes.
- Explorer restart, WindowServer event-tap disable/re-enable, X server reconnect behavior, portal backend restart, D-Bus/logind restart, and helper restart.
- Memory growth, thread count, handle/FD count, event-tap count, and virtual-device count must return to a stable baseline.

## Documentation Deliverables

Create as implementation proceeds:

- `docs/engineering/platform-capability-matrix.md`
- `docs/engineering/benchmark-methodology.md`
- `docs/engineering/benchmark-results/<release>.md`
- `docs/security/linux-helper-threat-model.md`
- `docs/security/privacy.md`
- `docs/troubleshooting/macos-permissions.md`
- `docs/troubleshooting/windows-uipi.md`
- `docs/troubleshooting/linux-backends.md`
- `docs/releasing.md`

Every compatibility claim in user documentation must name the tested backend and version. Avoid statements such as “works on all Wayland compositors.”

## Commit Sequence

Use small, reviewable commits aligned with verified milestones:

1. `chore: initialize rust workspace and quality gates`
2. `feat: add deterministic text planner`
3. `feat: add typing lifecycle state machine`
4. `test: add native input benchmark harness`
5. `docs: record platform feasibility results`
6. `feat: add macos input adapter`
7. `feat: add windows input adapter`
8. `feat: add x11 input adapter`
9. `feat: add wayland portal and protocol adapters`
10. `feat: add hardened linux input helper`
11. `feat: add settings and status interface`
12. `build: add native installers and release matrix`
13. `test: add release compatibility and performance gates`

Do not combine helper security, Wayland routing, and packaging into one commit.

## Definition of Done

The implementation is done only when:

- Every platform claim is backed by a recorded native test.
- The pure crates pass unit, property, fuzz, and contract tests.
- Each native adapter passes the controlled-target and real-application matrix.
- Cancellation meets the measured SLO and trailing-suffix bound.
- Linux helper authorization and revocation tests pass.
- Clipboard and typed contents never appear in logs, diagnostics, crash data, or persisted settings.
- Clean install, upgrade, and uninstall pass for DMG, MSI, DEB, and RPM artifacts.
- Benchmark results contain raw artifacts and no invented or borrowed performance claims.
