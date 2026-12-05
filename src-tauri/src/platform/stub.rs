//! Fallback backend for unimplemented unixes — compiles everywhere;
//! features degrade gracefully (no hotkey source, no startup registration).

use std::path::PathBuf;

pub fn config_dir() -> PathBuf {
    let base = std::env::var("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            std::env::var("HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|_| PathBuf::from("."))
                .join(".config")
        });
    base.join("fasttr")
}

pub fn foreground_app() -> String {
    String::new()
}

pub fn set_launch_at_startup(_enable: bool) {}

pub fn curl_cmd() -> &'static str {
    "curl"
}

pub fn open_url(url: &str) {
    if !url.starts_with("https://") {
        return;
    }
    let _ = std::process::Command::new("xdg-open").arg(url).spawn();
}

pub fn cursor_work_area() -> Option<(i32, i32, i32, i32)> {
    None
}

pub fn input_capture_permitted() -> bool {
    false
}

pub fn request_input_capture_permission() {}
