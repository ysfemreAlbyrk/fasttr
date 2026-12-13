//! WH_KEYBOARD_LL backend — see hotkey.rs for the shared API contract.

use std::sync::atomic::Ordering;
use std::sync::mpsc::Sender;
use std::sync::Mutex;
use std::thread;

use once_cell::sync::OnceCell;
use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VIRTUAL_KEY};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetMessageW, SetWindowsHookExW, UnhookWindowsHookEx, KBDLLHOOKSTRUCT, MSG,
    WH_KEYBOARD_LL, WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP,
};

use super::{HotkeyBinding, HotkeyEvent, SESSION_ACTIVE};

const VK_ESCAPE_U16: u16 = 0x1B;

pub fn default_binding() -> HotkeyBinding {
    // Right Ctrl — rarely used, no conflicts with Turkish AltGr layout.
    HotkeyBinding {
        primary: 0xA3, // VK_RCONTROL
        modifiers: vec![],
    }
}

/// Curated keys that make sense as a global dictation hotkey.
pub fn vk_catalog() -> &'static [u16] {
    &[
        0xA3, 0xA2, 0x14, 0x20, 0x78, 0x79, 0x77, 0x76, 0x75, 0x74, 0x73, 0x72, 0x71, 0x70, 0x7A,
        0x7B, 0x91, 0x13, 0xA5, 0xA4,
    ]
}

pub fn vk_label(vk: u16) -> &'static str {
    match vk {
        0xA3 => "Right Ctrl",
        0xA2 => "Left Ctrl",
        0x10 => "Shift",
        0xA0 => "Left Shift",
        0xA1 => "Right Shift",
        0x12 => "Alt",
        0xA5 => "Right Alt",
        0xA4 => "Left Alt",
        0x20 => "Space",
        0x5B => "Left Win",
        0x5C => "Right Win",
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
        0x2C => "PrintScreen",
        0x91 => "ScrollLock",
        0x13 => "Pause",
        _ => "?",
    }
}
struct HookState {
    binding: HotkeyBinding,
    tx: Sender<HotkeyEvent>,
    active: bool,
    primary_down: bool,
}
static STATE: OnceCell<Mutex<HookState>> = OnceCell::new();
const LLKHF_INJECTED: u32 = 0x10;
const LLKHF_LOWER_IL_INJECTED: u32 = 0x02;
unsafe extern "system" fn hook_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code < 0 {
        return unsafe { CallNextHookEx(None, code, wparam, lparam) };
    }
    let kb = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
    // Ignore injected keystrokes (including our own Ctrl+V paste simulation).
    if kb.flags.0 & (LLKHF_INJECTED | LLKHF_LOWER_IL_INJECTED) != 0 {
        return unsafe { CallNextHookEx(None, code, wparam, lparam) };
    }
    let vk = kb.vkCode as u16;
    let is_down = matches!(wparam.0 as u32, x if x == WM_KEYDOWN || x == WM_SYSKEYDOWN);
    let is_up = matches!(wparam.0 as u32, x if x == WM_KEYUP || x == WM_SYSKEYUP);
    let mut swallow = false;
    if let Some(lock) = STATE.get() {
        let mut st = lock.lock().unwrap();
        let binding = st.binding.clone();
        // Escape cancels an active dictation session (and is swallowed so it
        // doesn't reach the target app as a stray keypress).
        if is_down && vk == VK_ESCAPE_U16 && SESSION_ACTIVE.load(Ordering::SeqCst) {
            let _ = st.tx.send(HotkeyEvent::CancelPressed);
            return LRESULT(1);
        }
        if is_down && vk == binding.primary {
            if st.primary_down {
                // Auto-repeat while held — swallow but don't re-emit.
                swallow = true;
            } else {
                st.primary_down = true;
                let mods_ok = binding
                    .modifiers
                    .iter()
                    .all(|m| modifier_down(*m));
                if !st.active && mods_ok {
                    st.active = true;
                    let _ = st.tx.send(HotkeyEvent::Pressed(std::time::Instant::now()));
                }
                swallow = true;
            }
        } else if is_up && vk == binding.primary {
            st.primary_down = false;
            if st.active {
                st.active = false;
                let _ = st.tx.send(HotkeyEvent::Released);
            }
        }
    }
    if swallow {
        LRESULT(1)
    } else {
        unsafe { CallNextHookEx(None, code, wparam, lparam) }
    }
}
/// Modifier check tolerant to left/right variants.
fn modifier_down(vk: u16) -> bool {
    let down = |v: u16| unsafe { (GetAsyncKeyState(v as i32) as u16) & 0x8000 != 0 };
    match vk {
        0x10 => down(0xA0) || down(0xA1) || down(0x10), // Shift
        0x11 => down(0xA2) || down(0xA3) || down(0x11), // Ctrl
        0x12 => down(0xA4) || down(0xA5) || down(0x12), // Alt
        other => down(other),
    }
}
pub struct HotkeyHandle {
    thread_handle: Option<thread::JoinHandle<()>>,
}
/// Start the listener thread. `tx` receives Pressed/Released events.
pub fn start(binding: HotkeyBinding, tx: Sender<HotkeyEvent>) -> HotkeyHandle {
    let _ = STATE.set(Mutex::new(HookState {
        binding,
        tx,
        active: false,
        primary_down: false,
    }));
    let handle = thread::spawn(|| unsafe {
        // For low-level hooks the callback runs in this thread's context, so
        // no module handle is required — None is correct here.
        let hook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook_proc), None, 0);
        match hook {
            Ok(hhook) => {
                let mut msg = MSG::default();
                // Blocking message loop — required for low-level hooks.
                while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                    // No dispatch needed; the hook is invoked synchronously
                    // around message retrieval.
                }
                let _ = UnhookWindowsHookEx(hhook);
            }
            Err(e) => {
                eprintln!("[hotkey] SetWindowsHookExW failed: {e:?}");
            }
        }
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
/// Held state of the bound primary key — the dispatcher polls this as the
/// release path for hold-to-talk. Uses the hook's own flag, NOT
/// GetAsyncKeyState: a key swallowed by an LL hook never reaches the async
/// key-state table, so polling the OS would always read "up" while held.
pub fn primary_down() -> bool {
    STATE
        .get()
        .map(|l| l.lock().unwrap().primary_down)
        .unwrap_or(false)
}
/// Placeholder to keep VIRTUAL_KEY import visible for future key capture UI.
#[allow(dead_code)]
type Vk = VIRTUAL_KEY;
