# Typing Copypaste

Typing Copypaste types a validated clipboard snapshot through synthetic keyboard input. Copy text anywhere, press `Ctrl+Alt+V`, and it types the clipboard into the focused text field — character by character, with safety warnings and instant cancellation.

[Design specification](docs/superpowers/specs/2026-08-07-typing-copypaste-design.md) · [Capability matrix](docs/engineering/platform-capability-matrix.md)

## Quick start

```sh
cargo build --release -p typing-copypaste
./target/release/typing-copypaste
```

### macOS

Grant **Accessibility** permission in System Settings > Privacy & Security > Accessibility before launching. Without it the app prints an error and exits.

The app runs as a headless menu-bar agent — no dock icon, no window. You'll see a "TC" tray item in the menu bar. Click it for status and quit.

### Windows (cross-compile)

```sh
cargo build --release -p typing-copypaste --target x86_64-pc-windows-gnu
# Copy target/x86_64-pc-windows-gnu/release/typing-copypaste.exe to a Windows 11 machine
```

Run the `.exe` directly. No installer is needed yet. Administrator elevation is not required.

### Linux X11

```sh
cargo build --release -p typing-copypaste --target x86_64-unknown-linux-gnu
./target/release/typing-copypaste
```

Requires X11 with XTest >= 2.2 and XInput2 >= 2.1. Wayland sessions are not supported yet.

## How it works

1. Press `Ctrl+Alt+V`.
2. The clipboard is read, validated, and compiled into a typed action plan.
3. The shortcut trigger must be **released** before typing begins (no held-key leaking).
4. Typing runs at the configured pace. Any physical keypress **immediately cancels** it.
5. If the text is very long or contains newlines, a second `Ctrl+Alt+V` press is required to confirm.
6. Press the shortcut again during a long paste to cycle to the next speed tier.

## Configuration

Settings live at:

| Platform | Path |
|---|---|
| macOS | `~/Library/Application Support/Typing Copypaste/settings.json` |
| Linux | `$XDG_CONFIG_HOME/typing-copypaste/settings.json` (falls back to `~/.config/typing-copypaste/settings.json`) |
| Windows | `%APPDATA%\Typing Copypaste\settings.json` |

If the file is missing, defaults are used and written on first launch. The file looks like this:

```json
{
  "version": 1,
  "shortcut": {
    "modifiers": { "shift": false, "control": true, "alt": true, "meta": false },
    "key": { "Character": "v" }
  },
  "speed": "Unthrottled",
  "launch_at_login": false,
  "overrides": [
    {
      "id": "builtin-newline",
      "source": "\n",
      "replacement": [
        { "Chord": { "modifiers": { "shift": false, "control": false, "alt": false, "meta": false }, "key": "Enter" } }
      ]
    },
    {
      "id": "builtin-tab",
      "source": "\t",
      "replacement": [
        { "TextScalar": " " }
      ]
    }
  ]
}
```

### `shortcut`

A `Shortcut` with `modifiers` (bool flags for `shift`, `control`, `alt`, `meta`) and a `key` that is one of `{ "Character": "v" }` or a `Logical` variant (`"Enter"`, `"Space"`, `"Tab"`, etc.).

Default: `Ctrl+Alt+V`.

### `speed`

Either `"Unthrottled"` (as fast as possible) or `{ "Paced": <rate> }` where `rate` is `1..=1000` logical actions per second.

Default: `"Unthrottled"`.

### `overrides`

A list of token-to-action rules. Each rule maps an exact source `source` string to an ordered sequence of `LogicalAction` entries. Rules are matched longest-first; built-in defaults handle `\n` → `Enter` and `\t` → `Space`.

Default: the two built-in rules above. You can add, remove, or edit them.

### `launch_at_login`

When `true`, the app attempts to register itself as a login item (macOS only; Windows/Linux not yet implemented).

Default: `false`.

## Tray menu (macOS)

The "TC" menu bar item shows backend readiness and provides About and Quit. Click Quit or press `Cmd+Q` to stop.

On Windows and Linux the backend runs headless without a system tray; kill the process or close the console window to stop.

## Safety guarantees

- **NUL rejection**: Embedded NUL bytes in clipboard text are rejected at the domain boundary.
- **Full Unicode preflight**: Every character is verified against the live keymap before injection. Unsupported text emits nothing.
- **Held-key cleanup**: Interrupted injections release all synthetically-held modifier and chord keys.
- **Self-tag filtering**: Synthetic events are tagged (macOS HID tag, Windows `dwExtraInfo`) and ignored by cancellation observers — physical keypresses only cancel.
- **Size limits**: Clipboard text beyond configured limits is rejected; no unbounded memory reads.

## Development

```sh
cargo check --workspace --all-targets
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --all-targets
cargo build --release -p typing-copypaste
```

Cross-target checks:

```sh
cargo clippy -p typing-copypaste-platform-windows --target x86_64-pc-windows-gnu -- -D warnings
cargo check -p typing-copypaste --target x86_64-unknown-linux-gnu
```

`cargo deny` (install separately with `cargo install cargo-deny`):

```sh
cargo deny check
```

Prerequisites: Rust `1.97.1` via [rustup](https://rustup.rs/) with `clippy` and `rustfmt` components.

## Known limitations

- Wayland sessions are not supported.
- Windows and Linux cancellation paths are not yet runtime-verified against the 50 ms response target.
- The Linux helper (for uinput on Wayland) needs production polkit/logind/device-lease hardening.
- Tray/settings UI is minimal; full settings editor is not yet implemented.
- `launch_at_login` is macOS-only.
