//! No hotkey source on this platform — start() returns a dead handle so the
//! rest of the app compiles and runs (dictation just won't trigger).

use std::sync::mpsc::Sender;

use super::{HotkeyBinding, HotkeyEvent};

pub struct HotkeyHandle;

pub fn default_binding() -> HotkeyBinding {
    HotkeyBinding { primary: 0, modifiers: vec![] }
}

pub fn vk_catalog() -> &'static [u16] { &[] }

pub fn vk_label(_vk: u16) -> &'static str { "?" }

pub fn start(_binding: HotkeyBinding, _tx: Sender<HotkeyEvent>) -> HotkeyHandle {
    eprintln!("[hotkey] bu platformda global kısayol desteklenmiyor");
    HotkeyHandle
}

pub fn update_binding(_binding: HotkeyBinding) {}

pub fn current_binding() -> HotkeyBinding {
    default_binding()
}

pub fn primary_down() -> bool { false }
