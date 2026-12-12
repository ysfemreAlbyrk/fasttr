//! macOS backend — CGEventTap on a dedicated CFRunLoop thread.
//!
//! The tap speaks macOS `CGKeyCode`s; at the event boundary we translate
//! into the shared Windows-VK key space (config, bindings and the settings
//! UI all live in VK space, so one translation table keeps the whole
//! higher stack platform-blind).
//!
//! Accessibility permission is required — unlike WH_KEYBOARD_LL, the tap
//! cannot be installed unprivileged. `platform::request_input_capture_permission`
//! opens the System Settings flow; without it `CGEventTap::new` fails and
//! we log once instead of spinning.
//!
//! DefaultTap (not ListenOnly) so the trigger key is *consumed* — matching
//! the Windows behaviour where a dictation keypress never reaches the
//! target app. Everything else passes through untouched.

use super::{HotkeyBinding, HotkeyEvent, SESSION_ACTIVE};
use once_cell::sync::OnceCell;
use std::sync::Mutex;
use std::sync::atomic::Ordering;
use std::sync::mpsc::Sender;
use std::thread;

const VK_ESCAPE_U16: u16 = 0x1B;

pub fn default_binding() -> HotkeyBinding {
    // Right Option (Alt) — Right Control exists on Mac keyboards too but
    // Option-right is the least-contended key on macOS. Both work; the
    // settings UI lets the user rebind.
    HotkeyBinding {
        primary: 0xA5, // VK_RMENU — mapped to kVK_RightOption
        modifiers: vec![],
    }
}

/// Curated keys that make sense as a global dictation hotkey (VK space).
pub fn vk_catalog() -> &'static [u16] {
    &[
        0xA5, 0xA4, 0xA3, 0xA2, 0x5C, 0x5B, 0x14, 0x20, 0x78, 0x79, 0x77, 0x76, 0x75, 0x74, 0x73,
        0x72, 0x71, 0x70, 0x7A, 0x7B, 0x13,
    ]
}

pub fn vk_label(vk: u16) -> &'static str {
    match vk {
        0xA5 => "Right Option",
        0xA4 => "Left Option",
        0xA3 => "Right Ctrl",
        0xA2 => "Left Ctrl",
        0xA0 => "Left Shift",
        0xA1 => "Right Shift",
        0x10 => "Shift",
        0x12 => "Option",
        0x11 => "Ctrl",
        0x5B => "Left Cmd",
        0x5C => "Right Cmd",
        0x20 => "Space",
        0x14 => "CapsLock",
        0x70 => "F1",
        0x71 => "F2",
        0x72 => "F3",
        0x73 => "F4",
        0x74 => "F5",
        0x75 => "F6",
        0x76 => "F7",
        0x77 => "F8",
        0x78 => "F9",
        0x79 => "F10",
        0x7A => "F11",
        0x7B => "F12",
        0x13 => "F15",
        _ => "?",
    }
}

// ---------------------------------------------------------------------------
// CGKeyCode → VK translation (event boundary only; internals stay in VK space)
// ---------------------------------------------------------------------------

fn keycode_to_vk(kc: u16) -> u16 {
    match kc {
        // Letters — ANSI positions map to the same letter VKs.
        0x00 => 0x41, // A
        0x0B => 0x42, // B
        0x08 => 0x43, // C
        0x02 => 0x44, // D
        0x0E => 0x45, // E
        0x03 => 0x46, // F
        0x05 => 0x47, // G
        0x04 => 0x48, // H
        0x22 => 0x49, // I
        0x26 => 0x4A, // J
        0x28 => 0x4B, // K
        0x25 => 0x4C, // L
        0x2E => 0x4D, // M
        0x2D => 0x4E, // N
        0x1F => 0x4F, // O
        0x23 => 0x50, // P
        0x0C => 0x51, // Q
        0x0F => 0x52, // R
        0x01 => 0x53, // S
        0x11 => 0x54, // T
        0x20 => 0x55, // U
        0x09 => 0x56, // V
        0x0D => 0x57, // W
        0x07 => 0x58, // X
        0x10 => 0x59, // Y
        0x06 => 0x5A, // Z
        // Digits
        0x1D => 0x30,
        0x12 => 0x31,
        0x13 => 0x32,
        0x14 => 0x33,
        0x15 => 0x34,
        0x17 => 0x35,
        0x16 => 0x36,
        0x1A => 0x37,
        0x1C => 0x38,
        0x19 => 0x39,
        // Whitespace / editing
        0x24 => 0x0D, // Return
        0x30 => 0x09, // Tab
        0x31 => 0x20, // Space
        0x33 => 0x08, // Delete (backspace)
        0x35 => 0x1B, // Escape
        0x75 => 0x2E, // Forward delete
        // Modifiers — Command maps into the VK_LWIN/RWIN slot.
        0x37 => 0x5B, // Left Command
        0x36 => 0x5C, // Right Command
        0x38 => 0xA0, // Left Shift
        0x3C => 0xA1, // Right Shift
        0x3A => 0xA4, // Left Option
        0x3D => 0xA5, // Right Option
        0x3B => 0xA2, // Left Control
        0x3E => 0xA3, // Right Control
        0x39 => 0x14, // CapsLock
        // Function row
        0x7A => 0x70, // F1
        0x78 => 0x71, // F2
        0x63 => 0x72, // F3
        0x76 => 0x73, // F4
        0x60 => 0x74, // F5
        0x61 => 0x75, // F6
        0x62 => 0x76, // F7
        0x64 => 0x77, // F8
        0x65 => 0x78, // F9
        0x6D => 0x79, // F10
        0x67 => 0x7A, // F11
        0x6F => 0x7B, // F12
        0x6A => 0x7C, // F13
        0x40 => 0x7D, // F14
        0x69 => 0x13, // F15 → VK_PAUSE slot (spare binding)
        // Arrows
        0x7B => 0x25, // Left
        0x7C => 0x27, // Right
        0x7D => 0x28, // Down
        0x7E => 0x26, // Up
        _ => 0,
    }
}

/// Which CGEventFlags bit a modifier keycode controls (FlagsChanged events
/// report the key that flipped + the post-change mask).
fn flag_for_keycode(kc: u16) -> Option<core_graphics::event::CGEventFlags> {
    use core_graphics::event::CGEventFlags as F;
    Some(match kc {
        0x38 | 0x3C => F::CGEventFlagShift,
        0x3B | 0x3E => F::CGEventFlagControl,
        0x3A | 0x3D => F::CGEventFlagAlternate,
        0x37 | 0x36 => F::CGEventFlagCommand,
        0x39 => F::CGEventFlagAlphaShift,
        _ => return None,
    })
}

/// Modifier-down check from the event's flag mask — the FlagsChanged stream
/// can't distinguish left/right, but neither can it lie: the mask bit is set
/// while *any* key in that family is held. Mirrors `modifier_down` on Windows.
fn modifier_down(vk: u16, flags: core_graphics::event::CGEventFlags) -> bool {
    use core_graphics::event::CGEventFlags as F;
    match vk {
        // Generic or either-side variants collapse onto the family bit.
        0x10 | 0xA0 | 0xA1 => flags.contains(F::CGEventFlagShift),
        0x11 | 0xA2 | 0xA3 => flags.contains(F::CGEventFlagControl),
        0x12 | 0xA4 | 0xA5 => flags.contains(F::CGEventFlagAlternate),
        0x5B | 0x5C => flags.contains(F::CGEventFlagCommand),
        0x14 => flags.contains(F::CGEventFlagAlphaShift),
        // Non-modifier "modifiers" are tracked explicitly below.
        _ => false,
    }
}

// ---------------------------------------------------------------------------
// Tap state — mirrors hotkey/win.rs exactly, same event contract.
// ---------------------------------------------------------------------------

struct TapState {
    binding: HotkeyBinding,
    tx: Sender<HotkeyEvent>,
    active: bool,
    primary_down: bool,
    /// Held non-modifier keys — covers bindings like "F5 + Space".
    held: std::collections::HashSet<u16>,
}

static STATE: OnceCell<Mutex<TapState>> = OnceCell::new();

/// Raw tap port for re-enabling after the system disables us (timeout).
static TAP_PORT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGEventTapEnable(tap: *mut std::ffi::c_void, enable: bool);
}

/// Shared state machine for both KeyDown/Up and FlagsChanged paths.
/// `vk` is already translated; `down` is the edge direction; `flags` is the
/// post-change modifier mask. Returns true when the event was consumed.
fn feed(st: &mut TapState, vk: u16, down: bool, flags: core_graphics::event::CGEventFlags) -> bool {
    if down {
        st.held.insert(vk);
    } else {
        st.held.remove(&vk);
    }

    // Escape cancels an active session and is swallowed.
    if down && vk == VK_ESCAPE_U16 && SESSION_ACTIVE.load(Ordering::SeqCst) {
        let _ = st.tx.send(HotkeyEvent::CancelPressed);
        return true;
    }

    let binding = st.binding.clone();
    if down && vk == binding.primary {
        if st.primary_down {
            return true; // auto-repeat — swallow, don't re-emit
        }
        st.primary_down = true;
        let mods_ok = binding
            .modifiers
            .iter()
            .all(|m| modifier_down(*m, flags) || st.held.contains(m));
        if !st.active && mods_ok {
            st.active = true;
            let _ = st.tx.send(HotkeyEvent::Pressed(std::time::Instant::now()));
        }
        true // trigger is ours — never reach the target app
    } else if !down && vk == binding.primary {
        st.primary_down = false;
        if st.active {
            st.active = false;
            let _ = st.tx.send(HotkeyEvent::Released);
        }
        false // release passes through, matching Windows
    } else {
        false
    }
}

pub struct HotkeyHandle {
    thread_handle: Option<thread::JoinHandle<()>>,
}

impl Drop for HotkeyHandle {
    fn drop(&mut self) {
        // The runloop thread is daemon-like; the process owns it.
        let _ = self.thread_handle.take();
    }
}

/// Start the listener thread. `tx` receives Pressed/Released events.
pub fn start(binding: HotkeyBinding, tx: Sender<HotkeyEvent>) -> HotkeyHandle {
    let _ = STATE.set(Mutex::new(TapState {
        binding,
        tx,
        active: false,
        primary_down: false,
        held: std::collections::HashSet::new(),
    }));

    let handle = thread::spawn(|| {
        use core_foundation::base::TCFType;
        use core_foundation::runloop::{CFRunLoop, kCFRunLoopCommonModes};
        use core_graphics::event::{
            CGEventTap, CGEventTapLocation, CGEventTapOptions, CGEventTapPlacement, CGEventType,
            EventField,
        };

        let tap = CGEventTap::new(
            CGEventTapLocation::HID,
            CGEventTapPlacement::HeadInsertEventTap,
            CGEventTapOptions::Default,
            vec![
                CGEventType::KeyDown,
                CGEventType::KeyUp,
                CGEventType::FlagsChanged,
                CGEventType::TapDisabledByTimeout,
                CGEventType::TapDisabledByUserInput,
            ],
            |_proxy, etype, event| {
                // System disabled the tap (runloop stall or user revocation)
                // — re-enable instead of silently losing the hotkey.
                if matches!(
                    etype,
                    CGEventType::TapDisabledByTimeout | CGEventType::TapDisabledByUserInput
                ) {
                    let port = TAP_PORT.load(Ordering::SeqCst);
                    if port != 0 {
                        unsafe { CGEventTapEnable(port as *mut std::ffi::c_void, true) };
                    }
                    return Some(event.clone());
                }

                let keycode =
                    event.get_integer_value_field(EventField::KEYBOARD_EVENT_KEYCODE) as u16;
                let flags = event.get_flags();
                let vk = keycode_to_vk(keycode);
                if vk == 0 {
                    return Some(event.clone());
                }

                let down = match etype {
                    CGEventType::KeyDown => true,
                    CGEventType::KeyUp => false,
                    CGEventType::FlagsChanged => {
                        // Edge direction from the flag bit this key controls.
                        match flag_for_keycode(keycode) {
                            Some(bit) => flags.contains(bit),
                            None => return Some(event.clone()),
                        }
                    }
                    _ => return Some(event.clone()),
                };

                let consumed = match STATE.get() {
                    Some(lock) => {
                        let mut st = lock.lock().unwrap();
                        feed(&mut st, vk, down, flags)
                    }
                    None => false,
                };
                if consumed { None } else { Some(event.clone()) }
            },
        );

        let Ok(tap) = tap else {
            eprintln!(
                "[hotkey] CGEventTap failed — grant Accessibility access \
                 (System Settings → Privacy & Security → Accessibility)"
            );
            return;
        };

        TAP_PORT.store(
            tap.mach_port.as_concrete_TypeRef() as usize,
            Ordering::SeqCst,
        );

        let Ok(source) = tap.mach_port.create_runloop_source(0) else {
            eprintln!("[hotkey] runloop source creation failed");
            return;
        };
        let run_loop = CFRunLoop::get_current();
        run_loop.add_source(&source, unsafe { kCFRunLoopCommonModes });
        tap.enable();
        CFRunLoop::run_current();
    });

    HotkeyHandle {
        thread_handle: Some(handle),
    }
}

/// Update the binding at runtime.
pub fn update_binding(binding: HotkeyBinding) {
    if let Some(lock) = STATE.get() {
        lock.lock().unwrap().binding = binding;
    }
}

/// Read the current binding.
pub fn current_binding() -> HotkeyBinding {
    STATE
        .get()
        .map(|l| l.lock().unwrap().binding.clone())
        .unwrap_or_default()
}
/// Physical state of the bound primary key — the event tap is reliable, so
/// the tracked flag is the truth here (API parity with the Windows poll).
pub fn primary_down() -> bool {
    STATE
        .get()
        .map(|l| l.lock().unwrap().primary_down)
        .unwrap_or(false)
}
