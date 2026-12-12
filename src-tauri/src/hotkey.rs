//! Global hotkey listener — platform facade.
//!
//! Windows backend: WH_KEYBOARD_LL low-level hook.
//! macOS backend: CGEventTap on a dedicated runloop thread.
//! Both emit the same `HotkeyEvent` stream into the dispatcher — the rest
//! of the app is indifferent to which OS produced it.

use std::sync::atomic::AtomicBool;
use std::sync::mpsc::Sender;

#[cfg(windows)]
mod win;
#[cfg(target_os = "macos")]
mod mac;
#[cfg(not(any(windows, target_os = "macos")))]
#[path = "hotkey/stub.rs"]
mod stub;

#[cfg(windows)]
use win as imp;
#[cfg(target_os = "macos")]
use mac as imp;
#[cfg(not(any(windows, target_os = "macos")))]
use stub as imp;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotkeyEvent {
    /// Physical press instant, captured at the hook — the dispatcher
    /// classifies tap-vs-hold from this, so overlay work can't skew it.
    Pressed(std::time::Instant),
    Released,
    /// Escape while a session is active — cancel the dictation.
    CancelPressed,
}

/// Set by the app while a recording session is live; gates Escape-cancel.
pub static SESSION_ACTIVE: AtomicBool = AtomicBool::new(false);

#[derive(Debug, Clone)]
pub struct HotkeyBinding {
    /// Platform key code that triggers the hotkey (VK on Windows,
    /// CGKeyCode on macOS — the settings UI gets labels via vk_label,
    /// so it never hard-codes a platform).
    pub primary: u16,
    /// Modifier key codes that must be held.
    pub modifiers: Vec<u16>,
}

impl Default for HotkeyBinding {
    fn default() -> Self {
        imp::default_binding()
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

pub use imp::HotkeyHandle;

pub fn start(binding: HotkeyBinding, tx: Sender<HotkeyEvent>) -> HotkeyHandle {
    imp::start(binding, tx)
}

pub fn update_binding(binding: HotkeyBinding) {
    imp::update_binding(binding)
}

pub fn current_binding() -> HotkeyBinding {
    imp::current_binding()
}

/// Physical state of the bound primary key — the dispatcher polls this as
/// a fallback for key-ups the OS never delivered to the hook.
pub fn primary_down() -> bool {
    imp::primary_down()
}

/// Human label for a platform key code (empty string when unknown).
pub fn vk_label(vk: u16) -> &'static str {
    imp::vk_label(vk)
}

/// Curated key codes that make sense as a dictation hotkey on this platform.
pub fn vk_catalog() -> &'static [u16] {
    imp::vk_catalog()
}
