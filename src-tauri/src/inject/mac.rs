//! macOS backend — HIServices Pasteboard C API for clipboard text,
//! CGEventPost for the Cmd+V keystroke. No Objective-C: the pasteboard
//! C API is process-agnostic, thread-safe, and needs no runloop.
//! Accessibility trust is required for the event posts.

use core_foundation::base::{CFTypeRef, TCFType};
use core_foundation::string::CFString;
use core_graphics::event::{CGEvent, CGEventFlags, CGEventTapLocation};
use core_graphics::event_source::{CGEventSource, CGEventSourceStateID};

type PasteboardRef = *mut std::ffi::c_void;
type CFDataRef = *const std::ffi::c_void;
type CFStringRef = *const std::ffi::c_void;

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn PasteboardCreate(name: CFStringRef, out: *mut PasteboardRef) -> i32;
    fn PasteboardClear(pb: PasteboardRef) -> i32;
    fn PasteboardPutItemFlavor(
        pb: PasteboardRef,
        item: usize,
        flavor: CFStringRef,
        data: CFDataRef,
        flags: u32,
    ) -> i32;
    fn PasteboardGetItemCount(pb: PasteboardRef) -> u64;
    fn PasteboardGetItemIdentifier(pb: PasteboardRef, index: u64, out: *mut usize) -> i32;
    fn PasteboardCopyItemFlavorData(
        pb: PasteboardRef,
        item: usize,
        flavor: CFStringRef,
        out: *mut CFDataRef,
    ) -> i32;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(cf: CFTypeRef);
    fn CFDataCreate(allocator: *const std::ffi::c_void, bytes: *const u8, len: isize) -> CFDataRef;
    fn CFDataGetLength(data: CFDataRef) -> isize;
    fn CFDataGetBytePtr(data: CFDataRef) -> *const u8;
}

fn clipboard_pasteboard() -> Option<PasteboardRef> {
    let name = CFString::from_static_string("com.apple.pasteboard.clipboard");
    let mut pb: PasteboardRef = std::ptr::null_mut();
    unsafe {
        if PasteboardCreate(name.as_concrete_TypeRef() as CFStringRef, &mut pb) != 0 || pb.is_null() {
            return None;
        }
    }
    Some(pb)
}

fn utf8_flavor() -> CFString {
    CFString::from_static_string("public.utf8-plain-text")
}

/// Read the current clipboard string (used for paste-restore).
pub fn read_clipboard_text() -> Option<String> {
    let pb = clipboard_pasteboard()?;
    unsafe {
        if PasteboardGetItemCount(pb) == 0 {
            CFRelease(pb as CFTypeRef);
            return None;
        }
        let mut item: usize = 0;
        if PasteboardGetItemIdentifier(pb, 1, &mut item) != 0 || item == 0 {
            CFRelease(pb as CFTypeRef);
            return None;
        }
        let flavor = utf8_flavor();
        let mut data: CFDataRef = std::ptr::null();
        if PasteboardCopyItemFlavorData(
            pb,
            item,
            flavor.as_concrete_TypeRef() as CFStringRef,
            &mut data,
        ) != 0
            || data.is_null()
        {
            CFRelease(pb as CFTypeRef);
            return None;
        }
        let len = CFDataGetLength(data);
        let ptr = CFDataGetBytePtr(data);
        let out = if len > 0 && !ptr.is_null() {
            let bytes = std::slice::from_raw_parts(ptr, len as usize);
            String::from_utf8(bytes.to_vec()).ok()
        } else {
            None
        };
        CFRelease(data as CFTypeRef);
        CFRelease(pb as CFTypeRef);
        out
    }
}

/// Write text onto the general pasteboard, replacing its contents.
pub fn write_clipboard_text(text: &str) -> bool {
    let Some(pb) = clipboard_pasteboard() else {
        return false;
    };
    unsafe {
        let ok = PasteboardClear(pb) == 0;
        let data = CFDataCreate(std::ptr::null(), text.as_ptr(), text.len() as isize);
        let flavor = utf8_flavor();
        let ok = ok
            && !data.is_null()
            && PasteboardPutItemFlavor(
                pb,
                1,
                flavor.as_concrete_TypeRef() as CFStringRef,
                data,
                0,
            ) == 0;
        if !data.is_null() {
            CFRelease(data as CFTypeRef);
        }
        CFRelease(pb as CFTypeRef);
        ok
    }
}

/// Post a Cmd+<key> chord into the HID stream — the focused app handles it
/// exactly like a real keypress.
fn post_chord(keycode: u16) {
    let Ok(source) = CGEventSource::new(CGEventSourceStateID::HIDSystemState) else {
        return;
    };
    if let Ok(down) = CGEvent::new_keyboard_event(source.clone(), keycode, true) {
        down.set_flags(CGEventFlags::CGEventFlagCommand);
        down.post(CGEventTapLocation::HID);
    }
    if let Ok(up) = CGEvent::new_keyboard_event(source, keycode, false) {
        up.set_flags(CGEventFlags::CGEventFlagCommand);
        up.post(CGEventTapLocation::HID);
    }
}

/// Cmd+V — paste into the foreground app.
pub fn send_paste() {
    post_chord(0x09); // kVK_ANSI_V
}

/// Cmd+Z — undo in the foreground app.
pub fn send_undo() {
    post_chord(0x06); // kVK_ANSI_Z
}

/// Direct Unicode typing via CGEventKeyboardSetUnicodeString — no clipboard.
pub fn type_text(text: &str) {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let Ok(source) = CGEventSource::new(CGEventSourceStateID::HIDSystemState) else {
        return;
    };
    for ch in normalized.chars() {
        if ch == '\n' {
            let Ok(down) = CGEvent::new_keyboard_event(source.clone(), 0x24, true) else {
                continue;
            };
            down.post(CGEventTapLocation::HID);
            if let Ok(up) = CGEvent::new_keyboard_event(source.clone(), 0x24, false) {
                up.post(CGEventTapLocation::HID);
            }
        } else {
            let s = ch.to_string();
            let Ok(down) = CGEvent::new_keyboard_event(source.clone(), 0, true) else {
                continue;
            };
            down.set_string(&s);
            down.post(CGEventTapLocation::HID);
            if let Ok(up) = CGEvent::new_keyboard_event(source.clone(), 0, false) {
                up.set_string(&s);
                up.post(CGEventTapLocation::HID);
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}
