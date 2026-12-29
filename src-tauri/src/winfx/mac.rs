//! macOS backend — the overlay is a transparent, borderless, always-on-top
//! window; clicks must fall through to the app underneath. Tauri's
//! `set_ignore_cursor_events` maps onto NSWindow.ignoresMouseEvents, so no
//! objc plumbing is needed here.
//!
//! The capsule silhouette and glass come free: macOS transparent windows
//! composite the rounded CSS directly. No region shaping, no composition
//! sprite — hence the empty set_shape/set_visible/set_opacity.

/// One-time overlay setup: click-through. Focus stealing is a non-issue —
/// a window that ignores mouse events can't be click-activated, and we
/// never order it front via AppKit.
pub fn init_overlay(w: &tauri::WebviewWindow) {
    let _ = w.set_ignore_cursor_events(true);
}

/// No-op — transparent window + CSS border-radius already clip the capsule.
pub fn set_shape(_x: f32, _y: f32, _w: f32, _h: f32, _r: f32, _s: f32) {}

/// No-op — the DOM fade owns visibility transitions.
pub fn set_visible(_visible: bool) {}

/// No-op — ignoresMouseEvents is set once and never reset by AppKit.
pub fn ensure_click_through(_w: &tauri::WebviewWindow) {}

/// No-op — the DOM fade owns opacity transitions.
pub fn set_glass(_enabled: bool) {}
pub fn set_opacity(_opacity: f32) {}

/// Transparent window + CSS capsule: the glass styling is purely DOM-side.
pub fn glass_available() -> bool {
    true
}

pub fn set_sprite(_x: f32, _y: f32, _w: f32, _h: f32, _r: f32, _o: f32, _s: f32) {}
pub fn set_region(_x: f32, _y: f32, _w: f32, _h: f32, _r: f32, _s: f32) {}

pub fn set_window_visible(w: &tauri::WebviewWindow, visible: bool) {
    if visible {
        let _ = w.show();
    } else {
        let _ = w.hide();
    }
}
