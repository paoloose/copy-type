//! Linux capability routing and X11 backend boundary.

#[cfg(target_os = "linux")]
mod native;

#[cfg(target_os = "linux")]
pub use native::{LinuxBackend, LinuxEvent, LinuxSession, WaylandCapabilities};

#[cfg(not(target_os = "linux"))]
#[must_use]
pub const fn adapter_name() -> &'static str {
    "Linux backend unavailable on this host"
}
