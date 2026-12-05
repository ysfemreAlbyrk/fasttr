//! Global hotkey listener built on a low-level keyboard hook (WH_KEYBOARD_LL).
//!
//! Unlike RegisterHotKey this supports bare modifier keys (e.g. Right Ctrl)
//! and gives us real press/release events — the foundation of push-to-talk.
//! Runs on a dedicated thread with its own message loop.

use std::sync::atomic::{AtomicBool, Ordering};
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotkeyEvent {
    Pressed,
    Released,
    /// Escape while a session is active — cancel the dictation.
    CancelPressed,
}

/// Set by the app while a recording session is live; gates Escape-cancel.
pub static SESSION_ACTIVE: AtomicBool = AtomicBool::new(false);

const VK_ESCAPE_U16: u16 = 0x1B;

#[derive(Debug, Clone)]
pub struct HotkeyBinding {
    /// Virtual-key code that triggers the hotkey.
    pub primary: u16,
    /// Modifier virtual-key codes that must be held (any of left/right variants).
    pub modifiers: Vec<u16>,
}

impl Default for HotkeyBinding {
    fn default() -> Self {
        // Right Ctrl — rarely used, no conflicts with Turkish AltGr layout.
        Self {
            primary: 0xA3, // VK_RCONTROL
            modifiers: vec![],
        }
    }
}

impl HotkeyBinding {
    /// Human-readable label for the settings UI.
    pub fn label(&self) -> String {
        let mut parts: Vec<String> = self
            .modifiers
            .iter()
            .map(|m| vk_label(*m).to_string())
            .collect();
        parts.push(vk_label(self.primary).to_string());
        parts.join(" + ")
    }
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
                    let _ = st.tx.send(HotkeyEvent::Pressed);
                }
                swallow = true;
            }
        } else if is_up && vk == binding.primary {
            st.primary_down = false;
            if st.active {
                st.active = false;
                let _ = st.tx.send(HotkeyEvent::Released);
                swallow = true;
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

/// Placeholder to keep VIRTUAL_KEY import visible for future key capture UI.
#[allow(dead_code)]
type Vk = VIRTUAL_KEY;
