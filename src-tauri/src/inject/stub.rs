//! No clipboard/paste injection on this platform.

pub fn read_clipboard_text() -> Option<String> { None }
pub fn write_clipboard_text(_text: &str) -> bool { false }
pub fn send_paste() {}
pub fn send_undo() {}
pub fn type_text(_text: &str) {}
