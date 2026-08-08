//! Native macOS backend for clipboard reads, global hotkeys, and Unicode input.

#[cfg(target_os = "macos")]
mod native;

#[cfg(target_os = "macos")]
pub use native::{MacBackend, MacEvent};

#[cfg(not(target_os = "macos"))]
#[must_use]
pub const fn adapter_name() -> &'static str {
    "macOS backend unavailable on this host"
}
