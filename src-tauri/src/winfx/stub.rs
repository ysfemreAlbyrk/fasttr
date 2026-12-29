//! No window effects on this platform.

pub fn init_overlay(_w: &tauri::WebviewWindow) {}
pub fn set_shape(_x: f32, _y: f32, _w: f32, _h: f32, _r: f32, _s: f32) {}
pub fn set_visible(_visible: bool) {}
pub fn ensure_click_through(_w: &tauri::WebviewWindow) {}
pub fn set_opacity(_opacity: f32) {}
pub fn set_glass(_enabled: bool) {}
pub fn glass_available() -> bool {
    false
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
