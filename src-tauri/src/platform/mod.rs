//! Platform facade — every OS-specific call the app needs, selected at
//! compile time. No trait objects, no runtime dispatch: `imp` resolves to a
//! different module per target, so the call paths stay identical to the
//! hand-written platform code (important for the hotkey/audio latency path).

use std::path::PathBuf;

#[cfg(windows)]
mod win;
#[cfg(target_os = "macos")]
mod mac;
#[cfg(not(any(windows, target_os = "macos")))]
mod stub;

#[cfg(windows)]
use win as imp;
#[cfg(target_os = "macos")]
use mac as imp;
#[cfg(not(any(windows, target_os = "macos")))]
use stub as imp;

/// Per-user writable state dir (config.json, models/, history, enrollment).
pub fn config_dir() -> PathBuf {
    imp::config_dir()
}

/// Identifier of the foreground app, lowercase — exe name on Windows,
/// bundle id on macOS. Empty string when undetermined.
pub fn foreground_app() -> String {
    imp::foreground_app()
}

/// Register/unregister launch-at-login.
pub fn set_launch_at_startup(enable: bool) {
    imp::set_launch_at_startup(enable)
}

/// curl binary name — Windows ships `curl.exe`, unixes have `curl`.
pub fn curl_cmd() -> &'static str {
    imp::curl_cmd()
}

/// Open an external URL in the user's browser. Scheme-allowlisted.
pub fn open_url(url: &str) {
    imp::open_url(url)
}

/// Physical-px work area (x, y, w, h) of the monitor under the cursor —
/// top-left-origin coordinates matching Tauri's positioning space.
/// None when undetermined (caller falls back to primary monitor).
pub fn cursor_work_area() -> Option<(i32, i32, i32, i32)> {
    imp::cursor_work_area()
}

/// Whether the app holds the OS permission needed for the global hotkey
/// (always true on Windows; Accessibility on macOS).
pub fn input_capture_permitted() -> bool {
    imp::input_capture_permitted()
}

/// Trigger the OS grant flow for input capture. No-op on Windows.
pub fn request_input_capture_permission() {
    imp::request_input_capture_permission()
}

/// Suppress the console window for a spawned helper process. Console tools
/// (curl, cmd) launched from a GUI-subsystem app would otherwise flash a
/// terminal on Windows; no-op on other platforms.
pub fn quiet(cmd: &mut std::process::Command) -> &mut std::process::Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    cmd
}
