//! Overlay window effects — platform facade.
//!
//! Windows: layered window + WS_EX transparency + composition blur +
//! region shaping. macOS: NSWindow vibrancy + ignoresMouseEvents —
//! the capsule silhouette comes free from the transparent window.

#[cfg(windows)]
mod win;
#[cfg(target_os = "macos")]
mod mac;
#[cfg(not(any(windows, target_os = "macos")))]
#[path = "winfx/stub.rs"]
mod stub;

#[cfg(windows)]
use win as imp;
#[cfg(target_os = "macos")]
use mac as imp;
#[cfg(not(any(windows, target_os = "macos")))]
use stub as imp;

/// One-time overlay setup: non-activating, click-through, blur/vibrancy.
/// Call right after the window is built; internals may retry child-window
/// styling asynchronously where the platform needs it.
pub fn init_overlay(w: &tauri::WebviewWindow) {
    imp::init_overlay(w)
}

/// Clip the overlay to the capsule silhouette (physical coords, pre-scale).
/// No-op on macOS — transparency + CSS radius already shape the capsule.
pub fn set_shape(x: f32, y: f32, width: f32, height: f32, radius: f32, scale: f32) {
    imp::set_shape(x, y, width, height, radius, scale)
}

pub fn set_visible(visible: bool) {
    imp::set_visible(visible)
}

/// Re-assert click-through — Windows show path rewrites the exstyle.
pub fn ensure_click_through(w: &tauri::WebviewWindow) {
    imp::ensure_click_through(w)
}

/// Glass backdrop on/off — "Düz" capsule mode disables the blur entirely.
pub fn set_glass(enabled: bool) {
    imp::set_glass(enabled)
}

/// 0.0–1.0 whole-window opacity — used by the hide fade.
pub fn set_opacity(opacity: f32) {
    imp::set_opacity(opacity)
}

/// Whether true shaped glass (host backdrop blur) is available on this
/// platform/OS version. Windows 10 has no host backdrop brush — the frontend
/// falls back to an opaque matte capsule there.
pub fn glass_available() -> bool {
    imp::glass_available()
}

/// Update only the blur sprite's animated box + opacity (cheap; called every
/// animation frame). The click-through region is left untouched.
#[allow(clippy::too_many_arguments)]
pub fn set_sprite(
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    radius: f32,
    opacity: f32,
    scale: f32,
) {
    imp::set_sprite(x, y, width, height, radius, opacity, scale)
}

/// Update only the window hit-test/paint region (coarse, throttled by the
/// frontend — SetWindowRgn on every animation frame causes Win10 flicker).
pub fn set_region(x: f32, y: f32, width: f32, height: f32, radius: f32, scale: f32) {
    imp::set_region(x, y, width, height, radius, scale)
}

/// Show/hide the overlay window. Windows keeps the HWND visible and uses DWM
/// cloak + an empty region (no ShowWindow white flash); other platforms use
/// the regular window show/hide.
pub fn set_window_visible(w: &tauri::WebviewWindow, visible: bool) {
    imp::set_window_visible(w, visible)
}
