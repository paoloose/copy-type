//! Windows backend boundary.

#[cfg(windows)]
mod native;

#[cfg(windows)]
pub use native::{WinBackend, WinEvent};

#[cfg(not(windows))]
#[must_use]
pub const fn adapter_name() -> &'static str {
    "Windows backend unavailable on this host"
}
