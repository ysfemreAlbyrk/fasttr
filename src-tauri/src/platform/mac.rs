//! macOS backend — ~/Library/Application Support, NSWorkspace frontmost
//! app, LaunchAgent plist for login-start, Quartz display queries.
//!
//! Thread-safety: every call here is either a plain file/process op or a
//! thread-safe CoreGraphics/AppKit read. The only AppKit reads used
//! (frontmostApplication, pasteboard) are documented main-thread-only by
//! Apple but are de-facto safe for snapshot reads; anything stricter goes
//! through CoreGraphics, which is fully thread-safe.

use std::path::PathBuf;

/// Per-user state: ~/Library/Application Support/fasttr
pub fn config_dir() -> PathBuf {
    let base = std::env::var("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("."));
    base.join("Library/Application Support/fasttr")
}

/// Process name of the frontmost app, lowercase — the macOS analogue of
/// the Windows exe name, feeding the same per-app profiles. Pure C FFI:
/// GetFrontProcess (still exported by HIServices) → pid → proc_name.
/// No Objective-C, no AppKit — callable from any thread.
pub fn foreground_app() -> String {
    #[repr(C)]
    struct ProcessSerialNumber {
        high_long_of_psn: u32,
        low_long_of_psn: u32,
    }
    #[link(name = "ApplicationServices", kind = "framework")]
    unsafe extern "C" {
        fn GetFrontProcess(psn: *mut ProcessSerialNumber) -> i32;
        fn GetProcessPID(psn: *const ProcessSerialNumber, pid: *mut i32) -> i32;
    }
    unsafe extern "C" {
        // libproc — part of libSystem, no explicit link needed.
        fn proc_name(pid: i32, buffer: *mut std::ffi::c_char, buffersize: u32) -> i32;
    }

    unsafe {
        let mut psn = ProcessSerialNumber {
            high_long_of_psn: 0,
            low_long_of_psn: 0,
        };
        if GetFrontProcess(&mut psn) != 0 {
            return String::new();
        }
        let mut pid: i32 = 0;
        if GetProcessPID(&psn, &mut pid) != 0 || pid <= 0 {
            return String::new();
        }
        let mut buf = [0i8; 256];
        let len = proc_name(pid, buf.as_mut_ptr(), buf.len() as u32);
        if len <= 0 {
            return String::new();
        }
        let bytes = std::slice::from_raw_parts(buf.as_ptr() as *const u8, len.min(255) as usize);
        String::from_utf8_lossy(bytes).to_lowercase()
    }
}

/// Register/unregister a LaunchAgent that runs the binary at login.
/// Inside an .app bundle the agent launches the bundled binary directly —
/// LaunchAgents need no signing to work for the installing user.
pub fn set_launch_at_startup(enable: bool) {
    let home = match std::env::var("HOME") {
        Ok(h) => PathBuf::from(h),
        Err(_) => return,
    };
    let dir = home.join("Library/LaunchAgents");
    let plist = dir.join("dev.fasttr.plist");
    if !enable {
        let _ = std::fs::remove_file(&plist);
        return;
    }
    let exe = match std::env::current_exe() {
        Ok(p) => p,
        Err(_) => return,
    };
    let content = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>dev.fasttr</string>
    <key>ProgramArguments</key>
    <array>
        <string>{}</string>
    </array>
    <key>RunAtLoad</key>
    <true/>
</dict>
</plist>
"#,
        exe.display()
    );
    if std::fs::create_dir_all(&dir).is_ok() {
        let _ = std::fs::write(&plist, content);
    }
}

pub fn curl_cmd() -> &'static str {
    "curl"
}

pub fn open_url(url: &str) {
    if !url.starts_with("https://") {
        return;
    }
    let _ = std::process::Command::new("open").arg(url).spawn();
}

/// Physical work area of the display under the cursor in global display
/// coordinates (top-left origin — the same space Tauri positions in).
///
/// `CGDisplay::bounds` returns the full frame; the menu bar strip (~24pt,
/// on every display since Mavericks) is subtracted so "top" positioning
/// doesn't slide under it. The Dock isn't queryable without AppKit —
/// the configurable overlay margin absorbs it.
pub fn cursor_work_area() -> Option<(i32, i32, i32, i32)> {
    use core_graphics::display::CGDisplay;
    use core_graphics::event::CGEvent;
    use core_graphics::event_source::{CGEventSource, CGEventSourceStateID};

    const MENU_BAR_PT: f64 = 24.0;

    // A fresh CGEvent carries the current mouse location.
    let src = CGEventSource::new(CGEventSourceStateID::HIDSystemState).ok()?;
    let pt = CGEvent::new(src).ok()?.location();

    for id in CGDisplay::active_displays().ok()? {
        let display = CGDisplay::new(id);
        let b = display.bounds();
        if b.contains(&pt) {
            let top_inset = MENU_BAR_PT;
            return Some((
                b.origin.x as i32,
                (b.origin.y + top_inset) as i32,
                b.size.width as i32,
                (b.size.height - top_inset) as i32,
            ));
        }
    }
    None
}

// --- Permissions -----------------------------------------------------------
// Accessibility trust covers everything we need on macOS: CGEventTap
// (observing keys globally) AND CGEventPost (the Cmd+V injection).
// Input Monitoring alone would cover the tap but not the injection —
// so Accessibility is the permission we surface.

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXIsProcessTrusted() -> bool;
    fn AXIsProcessTrustedWithOptions(options: core_foundation::base::CFTypeRef) -> bool;
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGRequestListenEventAccess() -> bool;
}

pub fn input_capture_permitted() -> bool {
    unsafe { AXIsProcessTrusted() }
}

/// Trigger the macOS grant flow: Accessibility prompt (with the "open
/// System Settings" dialog) plus a ListenEventAccess nudge so the tap is
/// also covered on systems that gate it separately.
pub fn request_input_capture_permission() {
    use core_foundation::base::TCFType;
    use core_foundation::boolean::CFBoolean;
    use core_foundation::dictionary::CFDictionary;
    use core_foundation::string::CFString;

    unsafe {
        let key = CFString::from_static_string("AXTrustedCheckOptionPrompt");
        let value = CFBoolean::true_value();
        let pairs = [(key.as_CFType(), value.as_CFType())];
        let dict = CFDictionary::from_CFType_pairs(&pairs);
        AXIsProcessTrustedWithOptions(
            dict.as_concrete_TypeRef() as core_foundation::base::CFTypeRef
        );
        CGRequestListenEventAccess();
    }
}
