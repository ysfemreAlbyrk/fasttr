//! Persistent settings — JSON in %APPDATA%\fasttr\config.json.
use std::fs;
use std::path::PathBuf;
use serde::{Deserialize, Serialize};
/// Per-app overrides — matched by substring against the foreground exe name.
/// Empty strings mean "no override, use the global setting".
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppProfile {
    pub app: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub isolation_engine: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DictEntry {
    /// "hotword" (decoder biasing) | "replace" (post-processing)
    pub kind: String,
    pub phrase: String,
    #[serde(default)]
    pub replacement: String,
    /// Substring match on the foreground exe name; empty = global.
    #[serde(default)]
    pub app: String,
}
use crate::hotkey::HotkeyBinding;
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    /// VK code of the hotkey's primary key.
    pub hotkey_primary: u16,
    /// VK codes of required modifiers.
    pub hotkey_modifiers: Vec<u16>,
    /// Input device display name; empty = system default.
    pub microphone: String,
    /// Model directory name (e.g. "turkish-stt-devs"); empty = auto-pick.
    pub model: String,
    /// Play start/stop audio cues.
    pub sounds: bool,
    /// Restore the clipboard to its previous contents after pasting.
    pub restore_clipboard: bool,
    /// How finalized text reaches the foreground app: "paste" (clipboard +
    /// Ctrl+V/Cmd+V) or "type" (direct Unicode keystrokes, WhisperFlow-style;
    /// the clipboard is never touched).
    #[serde(default = "default_insertion_method")]
    pub insertion_method: String,
    /// Launch at Windows startup (registry Run key).
    pub launch_at_startup: bool,
    /// Overlay accent hue in degrees (0-360) — user theming.
    pub accent_hue: u16,
    /// Overlay presentation: "full" (capsule + live transcript) or
    /// "mini" (thin capsule, waveform only).
    pub overlay_mode: String,
    /// Idle visibility: "auto" (mini visible, full hidden), "always", "hidden".
    pub overlay_idle_visibility: String,
    /// VoxLock voice isolation before recognition — keeps the user's voice,
    /// removes other voices/noise. Costs roughly one CPU core while active.
    /// "off" | "voxlock" | "isolator"
    pub isolation_engine: String,
    /// Neutral accent override: "" | "white" | "black".
    pub accent_neutral: String,
    /// Waveform rendering theme: "bars" | "string".
    pub wave_theme: String,
    /// Overlay anchor: "<top|center|bottom>-<left|center|right>".
    pub overlay_position: String,
    /// Capsule backdrop: "glass" (shaped blur over desktop) | "solid" (opaque).
    #[serde(default = "default_capsule_bg")]
    pub capsule_bg: String,
    /// Inner bars' glow layer on/off.
    #[serde(default = "default_capsule_glow")]
    pub capsule_glow: bool,
    /// Hold-mode full-utterance voice commands ("geri al" etc).
    pub voice_commands: bool,
    /// Basılı tutup konuşma (hold-to-talk) — bırakınca metin yazılır.
    pub hold_to_talk: bool,
    /// Kısa dokunuşla kaydı kilitleme — durdurmak için tekrar basılır.
    pub tap_to_toggle: bool,
    /// Personal dictionary entries.
    pub dictionary: Vec<DictEntry>,
    /// Per-app override profiles.
    pub app_profiles: Vec<AppProfile>,
}
fn default_capsule_bg() -> String {
    "glass".to_string()
}
fn default_insertion_method() -> String {
    "paste".to_string()
}
fn default_capsule_glow() -> bool {
    true
}
impl Default for AppConfig {
    fn default() -> Self {
        Self {
            hotkey_primary: 0xA3, // VK_RCONTROL
            hotkey_modifiers: vec![],
            microphone: String::new(),
            model: String::new(),
            sounds: true,
            restore_clipboard: true,
            insertion_method: default_insertion_method(),
            launch_at_startup: false,
            accent_hue: 28, // warm amber
            overlay_mode: "full".to_string(),
            overlay_idle_visibility: "auto".to_string(),
            isolation_engine: "off".to_string(),
            accent_neutral: String::new(),
            wave_theme: "bars".to_string(),
            overlay_position: "bottom-center".to_string(),
            capsule_bg: default_capsule_bg(),
            capsule_glow: default_capsule_glow(),
            voice_commands: true,
            hold_to_talk: true,
            tap_to_toggle: true,
            dictionary: Vec::new(),
            app_profiles: Vec::new(),
        }
    }
}
impl AppConfig {
    pub fn binding(&self) -> HotkeyBinding {
        HotkeyBinding {
            primary: self.hotkey_primary,
            modifiers: self.hotkey_modifiers.clone(),
        }
    }
    pub fn config_dir() -> PathBuf {
        crate::platform::config_dir()
    }
    pub fn path() -> PathBuf {
        Self::config_dir().join("config.json")
    }
    pub fn load() -> Self {
        let path = Self::path();
        match fs::read_to_string(&path) {
            Ok(text) => {
                // Migration: the bool "voice_isolation" predates the engine
                // picker — true meant VoxLock.
                if let Ok(mut val) = serde_json::from_str::<serde_json::Value>(&text) {
                    if val.get("isolation_engine").is_none() {
                        if val.get("voice_isolation").and_then(|v| v.as_bool()) == Some(true) {
                            val["isolation_engine"] = serde_json::Value::String("voxlock".into());
                        }
                    }
                    return serde_json::from_value(val).unwrap_or_default();
                }
                serde_json::from_str(&text).unwrap_or_default()
            }
            Err(_) => Self::default(),
        }
    }
    pub fn save(&self) {
        let dir = Self::config_dir();
        let _ = fs::create_dir_all(&dir);
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let _ = fs::write(Self::path(), json);
        }
    }
}
