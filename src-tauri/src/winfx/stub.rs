//! No window effects on this platform.

pub fn init_overlay(_w: &tauri::WebviewWindow) {}
pub fn set_shape(_x: f32, _y: f32, _w: f32, _h: f32, _r: f32, _s: f32) {}
pub fn set_visible(_visible: bool) {}
pub fn set_opacity(_opacity: f32) {}
