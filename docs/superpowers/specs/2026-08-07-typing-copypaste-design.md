# Typing Copypaste Design

Date: 2026-08-07
Status: Approved design

## Summary

Typing Copypaste is a cross-platform Rust tray application that types an immutable clipboard snapshot into the currently focused application when the user presses a global shortcut. Its default shortcut is `Ctrl+Alt+V`.

The tool is intended for ordinary desktop applications that disable or do not support paste. It emits synthetic keyboard input rather than invoking a paste command. It validates the complete clipboard snapshot before emitting anything, warns before risky or unusually long runs, and stops silently when the user presses any physical key during a run.

The first release targets macOS, Windows 11, Linux X11, and Linux Wayland. Wayland support uses standard desktop portals where available and a narrowly privileged Linux helper as a compositor-independent fallback.

## Goals

- Start from a configurable global shortcut, defaulting to `Ctrl+Alt+V`.
- Read text from the clipboard once and type that immutable snapshot into the currently focused input.
- Emit input as quickly as the selected global speed allows; default to unthrottled output.
- Validate the complete output plan before typing and emit nothing when exact representation is not possible.
- Accept full Unicode clipboard text while allowing each platform backend to reject text it cannot reproduce exactly.
- Warn before typing source text that contains a newline.
- Warn before unusually long runs and require a second shortcut press to confirm.
- Cancel silently when any new physical key is pressed during typing, while allowing that key to reach the focused application.
- Stop submitting events within 50 ms of receiving the cancellation key event.
- Run as a tray or menu-bar application with essential settings and permission status.
- Support configurable exact-token-to-key-sequence overrides.
- Provide developer builds and unsigned DMG, MSI, DEB, and RPM installers.

## Non-Goals

- Circumvent operating-system security boundaries, secure/password fields, anti-cheat systems, or application privilege isolation.
- Guarantee input into elevated Windows applications from a non-elevated process.
- Guarantee that every target application consumes unthrottled events without dropping them.
- Read back or automatically verify text from arbitrary target applications.
- Detect application-specific reliability and maintain per-application speed profiles.
- Suppress the trigger chord on Wayland compositors that lack the Global Shortcuts portal.
- Support Linux multi-seat systems, inactive graphical sessions, or remote system sessions in version 1.
- Provide context-aware, regular-expression, or recursive macro rules.
- Ship signed, notarized, or app-store releases in version 1.

## Supported Environment

The compatibility guarantee covers normal, same-user desktop text inputs in current macOS, Windows 11, X11, and supported Linux Wayland sessions. Representative targets include standard editors, terminals, browsers, and remote-desktop clients.

Secure fields, higher-privilege targets, games with anti-cheat input handling, and applications that reject synthetic events are outside the guarantee. The app reports known permission and backend limitations, but it cannot determine every target application's policy before typing.

Linux packages require systemd, udev, and logind for the restricted helper and active-session authentication. A Wayland compositor without the relevant shortcut or injection portals can still use the helper fallback, but `Ctrl+Alt+V` also reaches the focused application because the helper observes rather than exclusively proxies the physical keyboard. Wayland clipboard access separately requires the Clipboard portal or an advertised `ext-data-control-v1`/legacy wlroots data-control protocol. Sessions with none of those clipboard paths are reported unsupported because evdev/uinput cannot access compositor-owned clipboard data.

## Architecture

The project is a Rust workspace. Product behavior lives in platform-neutral crates; native adapters perform operations that differ by operating system.

| Unit | Responsibility | Dependencies |
| --- | --- | --- |
| `core` | Activation state machine, approval lifecycle, cancellation coordination, run outcomes | Platform and planner interfaces only |
| `text-plan` | Clipboard text canonicalization, override matching, warning analysis, abstract action compilation | Unicode-aware Rust data structures only |
| `platform` | Traits and shared types for clipboard, hotkey, notification, input observation, capability checks, and injection | No concrete operating-system backend |
| `app` | Tray lifecycle, settings window, persistence, launch-at-login, permission guidance, orchestration | `core`, `text-plan`, `platform` |
| `platform-macos` | macOS clipboard, shortcut, event tap, Unicode injection, notification, and permission APIs | Native macOS APIs |
| `platform-windows` | Windows clipboard, shortcut, low-level hook, Unicode injection, notification, and startup APIs | Win32 APIs |
| `platform-linux` | X11 integration, desktop portals, libei integration, notifications, and helper client | X11, D-Bus portals, local IPC |
| `linux-helper` | Restricted physical-key observation and `uinput` injection fallback | evdev, uinput, logind, local IPC |

The settings window uses a lightweight Rust immediate-mode UI. Tray integration, notifications, global shortcuts, and timing-sensitive input operations remain native. The core does not depend on the UI toolkit, allowing the settings shell to change without changing typing behavior.

Each platform adapter presents the same conceptual interface:

- Read the current clipboard as optional Unicode text.
- Register or update the global activation shortcut.
- Report permission and backend readiness.
- Observe activation-key release and subsequent external physical key-downs.
- Determine whether a complete abstract output plan is exactly representable.
- Inject a validated plan while honoring a cancellation signal.
- Release every synthetic key and modifier owned by an interrupted run.
- Send focus-preserving system notifications.

## Core State Machine

The core has the following externally visible states:

| State | Meaning |
| --- | --- |
| `Idle` | No approval or run is active. |
| `PendingConfirmation` | A source snapshot requires confirmation and remains approved for a single future run. |
| `WaitingForTriggerRelease` | A validated run is committed but waits for all trigger keys to be released. |
| `Typing` | The injector is submitting the plan. |
| `Stopping` | Submission has stopped and owned synthetic keys are being released. |
| `WaitingForRearm` | Cleanup is complete, but activation remains disarmed until every key in the configured shortcut is up. |

An activation in `Idle` follows the full activation flow. An activation in `PendingConfirmation` compares the new clipboard text with the stored snapshot. Physical input in `WaitingForTriggerRelease` or `Typing` can cancel the committed run. No activation is queued while another run is active. Activations received in `Stopping` or `WaitingForRearm` are ignored.

The app keeps pending snapshots, validated plans, and active run data only in memory. Completion, cancellation, runtime failure, or application shutdown drops the active data. A pending approval is consumed when its run is committed and is never persisted across process restarts.

## Activation and Data Flow

### First shortcut press

1. The app receives the configured shortcut, which defaults to `Ctrl+Alt+V`, from the active shortcut backend.
2. It reads the clipboard exactly once and stores an immutable text snapshot.
3. It rejects an unreadable, empty, or non-text clipboard with a focus-preserving system notification.
4. It canonicalizes line endings, applies override rules, and builds an abstract output plan.
5. The selected platform backend preflights the entire plan.
6. If any action is not exactly representable, the app notifies the user and emits no input.
7. The app evaluates confirmation reasons.
8. If confirmation is required, it stores the source snapshot and displays one combined notification. It emits no input.
9. If confirmation is not required, it commits the plan and waits for the trigger keys to be released.
10. Once all trigger keys are up, the app arms cancellation and begins injection.

### Second shortcut confirmation

A pending confirmation has no timeout. It remains valid only for the exact canonical source text that caused the warning.

When the shortcut is pressed while confirmation is pending:

- The clipboard is read again.
- If the canonical text differs, the old approval is discarded and the new snapshot follows the normal first-press flow.
- If the canonical text is identical, the app recompiles and preflights it using the current settings and active backend.
- If recompilation fails, no input is emitted and the pending approval remains available while the user corrects settings or permissions.
- If recompilation succeeds, the approval is consumed, the run is committed, and typing starts after the trigger keys are released.

Changing focus, typing unrelated keys while approval is pending, or waiting does not expire approval. The confirmed run always targets whatever input is focused when injection starts.

### Clipboard changes during a run

Once a run is committed, later clipboard changes have no effect. The injector uses only the captured snapshot and its validated output plan.

## Text Semantics

Clipboard content must expose a text representation. Whitespace-only text is valid; zero-length text is not.

The planner performs these steps in order:

1. Convert `CRLF` and a lone `CR` to one logical newline token.
2. Preserve all other Unicode scalar values without NFC, NFD, case, or compatibility normalization.
3. Scan from left to right for exact override source tokens.
4. Choose the matching token with the greatest Unicode-scalar length.
5. Resolve equal-length matches by user-visible rule order.
6. Append the selected rule's replacement actions without scanning replacement output again.
7. Compile unmatched text into literal-text actions.

Replacement output is never recursively expanded. This prevents loops and makes a rule's behavior locally understandable.

### Default overrides

Version 1 ships with two editable, resettable built-in rules:

| Source token | Default output |
| --- | --- |
| Newline | Physical `Enter` key |
| Tab | One literal space |

The built-in source tokens cannot be duplicated. Users can change newline to a chord such as `Shift+Enter`, or change tab to the physical `Tab` key.

Additional rules can map any non-empty exact Unicode token to an ordered sequence of:

- Literal Unicode text.
- Portable logical key chords supported by the current platform adapter.

Version 1 portable logical keys are `Enter`, `Tab`, `Space`, `Backspace`, `Delete`, `Escape`, `Home`, `End`, `PageUp`, `PageDown`, the arrow keys, and `F1` through `F24`. A chord may add any combination of `Shift`, `Control`, `Alt`, and `Meta/Super`; the editor displays the platform-native modifier name but stores the portable logical value. Chords that consist only of modifiers are invalid.

The editor rejects empty source tokens, duplicate sources, empty output sequences, malformed chords, and keys outside that portable set. Current-backend representability is checked again during every run's preflight because layouts and permissions can change.

Custom overrides are trusted. Their output does not introduce an additional confirmation warning. Newline confirmation is based on the source clipboard text, even if the active newline override does not emit `Enter`.

## Preflight and Exactness

Preflight is atomic with respect to event emission: the app must validate the complete plan before calling any injection method.

The selected adapter expands abstract actions into backend-native emission units and verifies that each unit is supported. It returns either a complete native plan or a structured failure. A failure notification may show a small escaped sample of unsupported scalar values and their total count, but it never includes the full clipboard text.

"Exact" means that the app can submit an ordered native representation of every planned literal and key chord without substitution, omission, or best-effort fallback. It does not mean the app can prove that an arbitrary target consumed every submitted event. Applications that drop unthrottled events require the user to select a paced global speed.

On macOS and Windows, the literal-text path uses the operating system's Unicode-capable keyboard event facilities. On Linux, exactness depends on the selected portal, keysym, keymap, or virtual-keyboard capability. The helper's `uinput` path emits keycodes, so it accepts only text and chords that can be proven against the active layout information. If the active mapping cannot be determined, the fallback is not considered ready and the app blocks rather than assuming a US layout.

## Confirmation Rules

One combined confirmation is required when one or more of these conditions is true:

- Canonical source text contains at least one newline.
- Speed is unthrottled and source text contains more than 5,000 Unicode scalar values.
- Speed is paced and the expanded plan is estimated to take more than 10 seconds.

For paced output, the settings control represents logical output actions per second. The duration estimate is the backend-expanded logical action count divided by the configured rate. It is advisory because operating-system scheduling and target behavior vary.

The notification reports all applicable reasons, the source character count, newline count when nonzero, and estimated duration when paced. A newline warning tells the user that `Enter` may submit content in some applications and directs them to the tray's Override Keys settings. The only approval action is pressing the currently configured shortcut again with unchanged canonical clipboard text.

Approval is for one run. Completion, cancellation, or runtime failure does not leave the content approved for another run.

## Cancellation Semantics

The injector does not begin until every key in the configured shortcut is released. Releases and auto-repeat key-downs belonging to the original shortcut activation are ignored during this wait. Any other physical key-down cancels the committed run before output is submitted.

Once typing begins, any new physical keyboard key-down requests cancellation. Modifier keys count; mouse buttons, wheel events, and pointer motion do not. The cancellation key is not suppressed and continues to the focused application. Pressing the activation chord again therefore cancels on its first new physical key-down rather than starting or queuing another run.

The physical-input observer runs independently from the injection loop. It sets an atomic cancellation signal. The injector checks that signal between small bounded batches and never intentionally queues more than the cancellation-latency budget. On cancellation it stops adding events, completes only the releases needed for the currently open chord, and releases every synthetic modifier or key it owns. It then enters `WaitingForRearm` and returns to `Idle` without a notification only after every configured-shortcut key is up. This prevents a cancellation attempt from becoming a second activation.

The target is to stop submitting new text events within 50 ms of the backend receiving the physical cancellation key-down. Events already accepted by the operating system cannot be recalled, so a small trailing suffix may still arrive at the target. The 50 ms target excludes that operating-system queue drain.

Events emitted by Typing Copypaste are tagged or isolated by the backend and never trigger self-cancellation. Where the operating system exposes an injected-event flag, injected events from other processes are not treated as physical cancellation input either.

Preflight snapshots the active keyboard layout and lock state when the backend requires keycode mapping. The native plan must account for that state without leaving Caps Lock, Num Lock, or modifiers changed after the run. If the backend cannot prove the mapping or preserve state, preflight fails. A layout change after the run is committed is treated as a runtime failure.

## Speed and Batching

The default speed is `Unthrottled`, which adds no deliberate inter-action delay. The injector still uses bounded batches, checks cancellation between batches, and yields often enough for the physical-input observer to meet the cancellation target. Each batch represents at most 5 ms of configured paced output; unthrottled adapters start with at most 32 logical actions per batch and reduce that bound when native timing tests require it to satisfy the same 50 ms cancellation criterion.

The global manual speed control offers a nonlinear range from 1 to 1,000 logical actions per second plus `Unthrottled`. It applies to every target application. Version 1 has no application profiles and no automatic fallback based on inferred dropped input.

Each native adapter may further reduce a batch to satisfy an operating-system API limit, but it may not silently change the configured pacing or reorder actions. Benchmarks report achieved throughput; the release does not impose a universal minimum because target applications are the limiting factor.

## Platform Backends

### macOS

- Register the global shortcut using native system facilities.
- Read text through the native pasteboard API.
- Emit literal Unicode and explicit key chords with Core Graphics keyboard events.
- Use a global event tap to observe trigger releases and external physical key-downs.
- Mark this process's events and exclude them from cancellation.
- Require and surface Accessibility/Input Monitoring permissions as dictated by the installed macOS version.
- Use native notifications and the standard launch-at-login mechanism.

### Windows

- Register the global shortcut with `RegisterHotKey`.
- Read Unicode text through the Win32 clipboard API.
- Emit literal UTF-16 input and explicit scan-code chords with `SendInput`.
- Use a low-level keyboard hook to observe trigger releases and physical key-downs.
- Filter injected events and tag this process's events through `dwExtraInfo`.
- Respect User Interface Privilege Isolation; a normal process does not inject into elevated targets.
- Use native notifications and the standard per-user startup mechanism.

### Linux X11

- Grab the configured shortcut through X11 so it does not reach the focused application.
- Read the desktop clipboard through the X11 selection mechanism.
- Prefer a validated X11 injection path when it can represent the plan exactly.
- Use the restricted helper for physical-only cancellation observation and as an injection fallback.
- Report key-grab conflicts in persistent tray status.

### Linux Wayland

- Prefer the XDG Global Shortcuts portal for activation.
- Prefer a user-granted XDG Remote Desktop session with Clipboard integration and libei input when it exposes the capabilities needed by the plan.
- When portal clipboard integration is unavailable, read the regular clipboard through `ext-data-control-v1`, then the deprecated wlroots data-control protocol as a compatibility fallback, if the compositor advertises either protocol.
- If none of those clipboard paths is available, mark the Wayland backend unavailable; the system helper is not a clipboard bypass.
- Persist and rotate Remote Desktop restore tokens only when the portal grants persistent permission.
- Use the restricted helper for cancellation and compositor-independent `uinput` fallback.
- If Global Shortcuts is unavailable, let the helper observe the configured shortcut; the chord also reaches the focused application.
- Do not use the Input Capture portal for cancellation because it cannot begin immediate arbitrary keyboard capture.
- Do not rely on the unstable Wayland virtual-keyboard protocol as the general fallback because compositor availability and authorization differ.

## Restricted Linux Helper

The helper exists because Wayland deliberately prevents ordinary background clients from globally observing physical keys or injecting arbitrary input. It is installed by DEB/RPM packages as an on-demand systemd service with an associated local Unix socket.

The helper has a deliberately narrow protocol:

- Authenticate the connecting process with Unix peer credentials.
- Verify through logind that the peer belongs to the active local graphical session.
- Permit one active app client per graphical seat in version 1.
- Accept the configured activation chord while idle.
- Report only "activation chord observed" while idle, never raw keys.
- Report only "physical key-down occurred" while a run is committed, never the key identity.
- Accept bounded, precompiled key-action chunks and explicit start, finish, cancel, and cleanup commands.
- Create a dedicated, identifiable `uinput` virtual keyboard and exclude it from physical-key observation.
- Stop injection, release owned keys, and destroy active session state when the client disconnects.
- Expose no network listener and write no clipboard or key content to logs.

The service is sandboxed with systemd filesystem, device, syscall, namespace, and capability restrictions compatible with reading physical evdev keyboards and writing `/dev/uinput`. It validates message versions, lengths, action counts, key ranges, state transitions, and per-run size bounds before acting. Protocol payloads are limited to 64 KiB, each chunk to 4,096 actions, and each run to 10 million actions; larger valid plans are streamed as multiple acknowledged chunks without exceeding the per-run cap. Device hotplug is handled without widening the app-facing protocol.

The helper does not receive the original Unicode clipboard string. It receives only the key actions produced by successful Linux preflight. Although those actions can necessarily reveal typed keys to the helper process, they are neither persisted nor returned to the app as observed input.

## Tray and Settings

The tray or menu-bar menu exposes:

- Enabled/backend status.
- Current global shortcut.
- Current global speed.
- Launch at login.
- Permission or Linux-helper health and remediation action.
- Settings.
- About.
- Quit.

The settings window exposes only version 1 essentials:

- A validated global hotkey recorder, default `Ctrl+Alt+V`.
- A nonlinear global speed control from 1 to 1,000 logical actions per second plus default `Unthrottled`.
- Launch-at-login control.
- Platform permission and backend status.
- The Override Keys editor.

Warning thresholds, batch size, cancellation internals, backend selection, and per-application behavior are not user settings in version 1.

Settings are stored per user in the operating system's standard application-data location. Updates use atomic file replacement. The format is versioned for future migrations. Settings never contain clipboard text, pending approvals, or active plans.

## Notifications and Error Handling

Expected preflight failures use focus-preserving system notifications:

- Clipboard has no text representation.
- Clipboard text is empty.
- One or more planned characters or chords are unsupported.
- Required permissions or backend services are unavailable.

Long-text and newline confirmations also use one focus-preserving notification and never a modal dialog. If the desktop notification service is unavailable or denied, the app records the message in tray status and requests tray attention without stealing focus.

Persistent setup failures such as hotkey conflicts, missing Accessibility permission, unavailable portals, or an unhealthy Linux helper remain visible in tray status until resolved. Activating in that state shows a remediation notification and emits nothing.

Runtime injection failures cannot be atomic because earlier events may already have reached the target. The app stops, releases all owned keys, clears the run, and notifies the user that output may be partial. Physical-key cancellation is the only completely silent stop. App/helper disconnection follows the runtime-failure cleanup path.

The app does not police focus changes during typing. Like a physical keyboard, remaining events go to whichever input is focused at the moment they are delivered.

## Privacy and Diagnostics

- Clipboard text, clipboard fingerprints, output plans, target-window titles, and observed key identities are never logged.
- Clipboard snapshots and pending approvals are memory-only and are dropped promptly after their state ends.
- Diagnostics may include app version, backend name, permission state, error category, run action count, timing, and cancellation latency.
- Crash reports are opt-in if added later and must apply the same content exclusions.
- The helper has no network capability.

## Testing Strategy

### Unit tests

Unit tests cover:

- Every state transition and invalid transition.
- Immutable snapshot behavior after clipboard changes.
- Empty, non-text, whitespace-only, CRLF, lone-CR, and Unicode input.
- Longest-match override selection and tie ordering.
- Non-recursive replacement output and invalid-rule rejection.
- Built-in tab/newline defaults and custom `Shift+Enter`/physical-Tab rules.
- Warning thresholds at, below, and above 5,000 scalars and 10 seconds.
- Pending approval equality, replacement, recompilation, consumption, and restart behavior.
- Trigger-release filtering, early cancellation, active cancellation, and repeated activation.
- Cleanup after failure or cancellation with no synthetic key left down.

### Property and protocol tests

- Property tests prove that override compilation terminates and preserves ordered unmatched text.
- Fuzz tests exercise settings parsing, override parsing, and Linux IPC decoding.
- Helper protocol tests reject malformed lengths, illegal state transitions, unknown versions, excess actions, and unauthorized peers.

### Adapter contract tests

Every platform adapter runs a shared behavioral suite:

- No injection call occurs before complete preflight succeeds.
- Unsupported plans fail without partial output.
- Own injected events do not cause cancellation.
- A physical cancellation signal stops submission and releases held keys.
- Runtime errors return a partial-output outcome and perform cleanup.
- Clipboard and notifications respect the platform facade's contracts.

### Native integration tests

A controlled target field compares expected and actual output for:

- ASCII and punctuation.
- Accented and non-Latin scripts.
- Emoji where the backend declares support.
- Newlines, tabs, and custom overrides.
- Paced and unthrottled runs.
- Clipboard changes after activation.
- Cancellation at the beginning, middle, and end of a long plan.

Controlled cancellation tests measure from the backend observer callback to the final submitted text event. The maximum observed interval in the release test run must be at most 50 ms. Hardware/session-dependent tests run on dedicated native hosts or as documented manual tests rather than through unsafe privilege emulation.

### Compatibility and installer tests

The release matrix covers the latest two major macOS releases on Apple Silicon, Windows 11 x86-64, Ubuntu 24.04 LTS for DEB, and Fedora 42 for RPM on x86-64. Linux session coverage includes X11, GNOME Wayland with portals, KDE Plasma Wayland with portals, and one wlroots compositor using helper and data-control fallbacks. Intel macOS developer archives may be cross-built, but Intel is not part of the version 1 runtime guarantee unless a native test host is added.

Manual compatibility records include the active backend, permissions, target application, supported character classes, achieved throughput, cancellation behavior, and known limitations.

Installer tests cover clean install, permission setup, helper installation, launch at login, upgrade, disable/enable, and uninstall without leaving an active helper or startup entry.

## Toolchain and Delivery

Implementation uses stable Rust installed through `rustup`. The repository pins the selected stable release and required `rustfmt` and `clippy` components in `rust-toolchain.toml`. Native build prerequisites are documented per platform.

The first release produces:

- Developer archives for each supported target.
- An unsigned macOS DMG.
- An unsigned Windows MSI.
- Unsigned DEB and RPM packages that transactionally install and remove the app, helper, socket unit, service hardening, and required device integration.

CI builds on native platform runners. Secrets and signing hooks are not required for version 1. Signing, notarization, additional Linux package formats, and store distribution are future work.

## Acceptance Criteria

The first release is acceptable when all of the following are true:

- `Ctrl+Alt+V` activates the app on macOS, Windows, X11, portal-capable Wayland, and helper-fallback Wayland under the documented permissions.
- Helper-fallback Wayland clearly documents and exhibits trigger-chord pass-through.
- Wayland sessions without the Clipboard portal or a supported data-control protocol fail readiness checks and never claim clipboard support.
- Clipboard text is captured once per activation and later clipboard changes do not alter a committed run.
- Empty, non-text, and unrepresentable plans produce zero injected events.
- Supported plans produce exact expected output in the controlled integration targets.
- Source newlines and long-run thresholds use the specified second-hotkey confirmation flow.
- An approval has no timeout, requires identical canonical source text, and is consumed by one committed run.
- Default tab output is one space; default newline output is `Enter`; custom token-to-action rules behave deterministically.
- Any new physical key-down during a committed run cancels silently and still reaches the target.
- The injector stops submitting text within 50 ms of the cancellation callback and releases all owned keys.
- Runtime failures report possible partial output and never leave synthetic modifiers held.
- No clipboard content, target title, clipboard fingerprint, or observed key identity appears in logs.
- Tray status gives actionable remediation for hotkey, permission, portal, and helper failures.
- Developer artifacts and unsigned DMG, MSI, DEB, and RPM installers build successfully.

## Research Basis

The Linux design reflects the following platform constraints:

- [XDG Global Shortcuts](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.GlobalShortcuts.html) provides user-mediated global shortcuts only where the desktop portal backend implements it.
- [XDG Remote Desktop](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.RemoteDesktop.html) provides user-mediated keyboard injection and a `ConnectToEIS` path.
- [XDG Clipboard](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.Clipboard.html) provides session-bound clipboard access and can integrate with Remote Desktop.
- [XDG Input Capture](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.InputCapture.html) cannot immediately capture arbitrary input and therefore does not satisfy cancellation by itself.
- [libei](https://libinput.pages.freedesktop.org/libei/) is the compositor-mediated emulated-input transport used by current portal designs.
- [`ext-data-control-v1`](https://wayland.app/protocols/ext-data-control-v1) and the [legacy wlroots data-control protocol](https://wayland.app/protocols/wlr-data-control-unstable-v1) provide compositor-advertised clipboard-manager access on supporting Wayland compositors.
- [Wayland virtual keyboard](https://wayland.app/protocols/virtual-keyboard-unstable-v1) is compositor-specific and may reject untrusted clients, so it is not a universal fallback.
- [Linux uinput](https://www.kernel.org/doc/html/latest/input/uinput.html) creates a kernel virtual input device and works below X11 and Wayland, but requires restricted device access and emits key events rather than arbitrary Unicode text.
