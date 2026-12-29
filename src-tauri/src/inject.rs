//! Text injection into the foreground application via clipboard paste —
//! platform facade. The orchestration (snapshot → write → synthesize paste
//! → restore) is shared; only the four primitives differ per OS.
//!
//! Windows: SetClipboardData + SendInput Ctrl+V.
//! macOS: NSPasteboard + CGEventPost Cmd+V.

use std::thread;
use std::time::Duration;

#[cfg(windows)]
mod win;
#[cfg(target_os = "macos")]
mod mac;
#[cfg(not(any(windows, target_os = "macos")))]
#[path = "inject/stub.rs"]
mod stub;

#[cfg(windows)]
use win as imp;
#[cfg(target_os = "macos")]
use mac as imp;
#[cfg(not(any(windows, target_os = "macos")))]
use stub as imp;

/// Paste `text` into the foreground app. When `restore` is set, the user's
/// previous clipboard text is snapshotted and put back after the paste.
pub fn paste_text(text: &str, restore: bool) {
    if text.is_empty() {
        return;
    }
    let previous = if restore { imp::read_clipboard_text() } else { None };
    if !imp::write_clipboard_text(text) {
        eprintln!("[inject] clipboard write failed");
        return;
    }
    thread::sleep(Duration::from_millis(30));
    imp::send_paste();

    // Restore the previous clipboard once the target app has consumed the paste.
    if let Some(prev) = previous {
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(450));
            imp::write_clipboard_text(&prev);
        });
    }
}

/// Type `text` directly as Unicode keystrokes (no clipboard involvement).
/// WhisperFlow-style insertion for apps where pasting is blocked or when the
/// clipboard must not be touched at all.
pub fn type_text(text: &str) {
    if text.is_empty() {
        return;
    }
    imp::type_text(text);
}

/// Platform undo shortcut: Ctrl+Z on Windows, Cmd+Z on macOS.
pub fn send_ctrl_z() {
    imp::send_undo();
}

/// Direct clipboard write (no paste) — used for the copy action.
pub fn write_clipboard_text(text: &str) -> bool {
    imp::write_clipboard_text(text)
}
