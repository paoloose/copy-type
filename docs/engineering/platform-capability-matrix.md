# Platform Capability Matrix

This matrix records implementation status, not compatibility claims. A platform is supported only after native-session tests cover the required capability set.

| Platform/session | Activation | Clipboard | Literal injection | Chords | Cancellation | Status |
| --- | --- | --- | --- | --- | --- | --- |
| macOS host (`aarch64-apple-darwin`) | Carbon `RegisterEventHotKey` code exists | Native pasteboard reader exists with size bound | CoreGraphics Unicode events | CoreGraphics key events | Listen-only HID event tap with self-tag exists | Build-verified; runtime matrix pending |
| Windows 11 | `RegisterHotKey` boundary exists | Strict UTF-16 reader boundary exists | `SendInput` Unicode path exists | `SendInput` chord path exists | Low-level hook on independent worker thread with cancellation token | Build-verified; runtime matrix pending |
| Linux X11 | X11 grab and XInput2 raw observer exist | UTF-8 selection and INCR transfer exist | Live keymap preflight exists | XTest path exists | XInput2 observer wired to injector cancellation token | Native-session validation pending |
| Linux Wayland portals | Capability model exists | Portal integration not implemented | Remote Desktop/libei not implemented | Remote Desktop/libei not implemented | Helper not production-authorized | Not ready |
| Linux Wayland direct protocols | Capability model exists | Data-control integration not implemented | Virtual-keyboard integration not implemented | Virtual-keyboard integration not implemented | Helper not production-authorized | Not ready |
| Linux helper | Bounded framed protocol and peer-UID gate exist | Not applicable | `uinput` implementation not complete | Key-action model validated | logind/polkit/session revocation not complete | Not ready |

The repository must not describe Wayland or Linux helper paths as supported until the missing capability columns are implemented and tested on native sessions.
