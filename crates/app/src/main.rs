#[cfg(any(target_os = "macos", target_os = "linux", windows))]
mod settings;

#[cfg(target_os = "linux")]
mod linux_runtime;
#[cfg(target_os = "macos")]
mod macos_runtime;
#[cfg(target_os = "macos")]
mod macos_settings;
#[cfg(target_os = "macos")]
mod macos_tray;
#[cfg(windows)]
mod windows_runtime;

#[cfg(target_os = "macos")]
fn main() {
    if let Err(error) = macos_runtime::run() {
        // Logger is initialized inside run(); if we get here it already logged.
        eprintln!("Typing Copypaste stopped: {error}");
        std::process::exit(1);
    }
}

#[cfg(windows)]
fn main() {
    if let Err(error) = windows_runtime::run() {
        eprintln!("Typing Copypaste stopped: {error}");
        std::process::exit(1);
    }
}

#[cfg(target_os = "linux")]
fn main() {
    if let Err(error) = linux_runtime::run() {
        eprintln!("Typing Copypaste stopped: {error}");
        std::process::exit(1);
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
fn main() {
    eprintln!("Typing Copypaste has no active backend for this target yet.");
    std::process::exit(2);
}
