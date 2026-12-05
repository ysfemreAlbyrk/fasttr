//! Text injection into the foreground application via clipboard paste.
//!
//! Flow: snapshot the current clipboard text → place the transcript on the
//! clipboard → synthesize Ctrl+V with SendInput → restore the clipboard after
//! a short grace period so the user's previous clipboard contents survive.

use std::ffi::c_void;
use std::thread;
use std::time::Duration;

use windows::Win32::Foundation::{HGLOBAL, HANDLE};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, VIRTUAL_KEY, VK_LCONTROL, VK_V, VK_Z,
};

const CF_UNICODETEXT: u32 = 13;

/// Paste `text` into the foreground app. When `restore` is set, the user's
/// previous clipboard text is snapshotted and put back after the paste.
pub fn paste_text(text: &str, restore: bool) {
    if text.is_empty() {
        return;
    }
    let previous = if restore { read_clipboard_text() } else { None };
    if !write_clipboard_text(text) {
        log("clipboard write failed");
        return;
    }
    thread::sleep(Duration::from_millis(30));
    send_ctrl_v();

    // Restore the previous clipboard once the target app has consumed the paste.
    if let Some(prev) = previous {
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(450));
            write_clipboard_text(&prev);
        });
    }
}

fn log(msg: &str) {
    eprintln!("[inject] {msg}");
}

fn open_clipboard_retried() -> bool {
    for _ in 0..12 {
        if unsafe { OpenClipboard(None) }.is_ok() {
            return true;
        }
        thread::sleep(Duration::from_millis(8));
    }
    false
}

pub fn read_clipboard_text() -> Option<String> {
    if !open_clipboard_retried() {
        return None;
    }
    let result = unsafe {
        let handle = GetClipboardData(CF_UNICODETEXT);
        match handle {
            Ok(h) if !h.is_invalid() => {
                let hg = HGLOBAL(h.0);
                let ptr = GlobalLock(hg);
                if ptr.is_null() {
                    None
                } else {
                    let wide = ptr as *const u16;
                    let mut len = 0usize;
                    while *wide.add(len) != 0 {
                        len += 1;
                    }
                    let slice = std::slice::from_raw_parts(wide, len);
                    let s = String::from_utf16_lossy(slice);
                    let _ = GlobalUnlock(hg);
                    Some(s)
                }
            }
            _ => None,
        }
    };
    unsafe {
        let _ = CloseClipboard();
    }
    result
}

pub fn write_clipboard_text(text: &str) -> bool {
    if !open_clipboard_retried() {
        return false;
    }
    let ok = unsafe {
        let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
        let bytes = wide.len() * 2;
        let result = (|| {
            EmptyClipboard().ok()?;
            let hmem = GlobalAlloc(GMEM_MOVEABLE, bytes).ok()?;
            let ptr = GlobalLock(hmem);
            if ptr.is_null() {
                return None;
            }
            std::ptr::copy_nonoverlapping(wide.as_ptr() as *const c_void, ptr, bytes);
            let _ = GlobalUnlock(hmem);
            SetClipboardData(CF_UNICODETEXT, Some(HANDLE(hmem.0))).ok()?;
            Some(())
        })();
        result.is_some()
    };
    unsafe {
        let _ = CloseClipboard();
    }
    ok
}

fn key_input(vk: VIRTUAL_KEY, keyup: bool) -> INPUT {
    let mut ki = KEYBDINPUT::default();
    ki.wVk = vk;
    if keyup {
        ki.dwFlags |= KEYEVENTF_KEYUP;
    }
    let mut input = INPUT::default();
    input.r#type = INPUT_KEYBOARD;
    input.Anonymous.ki = ki;
    input
}

/// Ctrl+Z — used by the "geri al" voice command.
pub fn send_ctrl_z() {
    unsafe {
        let seq = [
            key_input(VK_LCONTROL, false),
            key_input(VK_Z, false),
            key_input(VK_Z, true),
            key_input(VK_LCONTROL, true),
        ];
        let _ = SendInput(&seq, std::mem::size_of::<INPUT>() as i32);
    }
}

fn send_ctrl_v() {
    unsafe {
        let events = [
            key_input(VK_LCONTROL, false),
            key_input(VK_V, false),
            key_input(VK_V, true),
            key_input(VK_LCONTROL, true),
        ];
        // Send individually with small delays — some apps drop instant chords.
        for ev in events {
            SendInput(&[ev], std::mem::size_of::<INPUT>() as i32);
            thread::sleep(Duration::from_millis(12));
        }
    }
}
