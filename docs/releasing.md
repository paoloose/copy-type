# Releasing

Release artifacts require native CI and desktop-session gates. Cross-compilation proves source compatibility only; it does not prove permissions, event delivery, clipboard ownership, input consumption, or cancellation latency.

## Required Checks

- `cargo fmt --all -- --check`
- `cargo check --workspace --all-targets`
- `cargo test --workspace --all-targets`
- `cargo clippy --workspace --all-targets -- -D warnings`
- `cargo deny check`
- Native-session target checks for every declared platform.
- Controlled-target correctness and cancellation measurements.
- Installer lifecycle tests on clean VMs.

No release may claim Linux helper fallback until logind/polkit authorization, evdev observation, uinput injection, session revocation, and watchdog cleanup have all passed on supported distributions.
