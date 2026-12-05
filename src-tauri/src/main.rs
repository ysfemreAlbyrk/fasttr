#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio;
mod config;
mod engine;
mod hotkey;
mod inject;
mod models;
mod selftest;
mod sherpa;
mod sounds;
mod update;
mod visolator;
mod winfx;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use parking_lot::Mutex as ParkingMutex;
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindowBuilder};

use config::AppConfig;
use engine::{EngineCommand, EngineEvent, EngineHandle};
use hotkey::HotkeyEvent;

// ---------------------------------------------------------------------------
// State machine
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RecState {
    Idle,
    /// Recording. `toggled` — user tapped quickly; stop on next press.
    Recording { started: Instant, toggled: bool },
    /// Key released; engine is flushing the tail and decoding the rest.
    Finalizing,
}

struct Shared {
    state: ParkingMutex<RecState>,
    config: ParkingMutex<AppConfig>,
    engine_cmd: ParkingMutex<Option<std::sync::mpsc::Sender<EngineCommand>>>,
    capture: ParkingMutex<Option<audio::AudioCapture>>,
    model_ready: AtomicBool,
    /// Whether the active/last session was toggle-locked (vs hold-to-talk).
    session_toggled: AtomicBool,
    /// Foreground exe name captured when the session started.
    session_app: ParkingMutex<String>,
    /// Sender into the hotkey dispatcher — lets the settings window inject
    /// Pressed/Released from its own key listeners (global hook cannot see
    /// keypresses while our own window is focused).
    hk_tx: ParkingMutex<Option<mpsc::Sender<HotkeyEvent>>>,
}

const HOLD_THRESHOLD_MS: u128 = 280;

fn main() {
    if std::env::args().any(|a| a == "--isotest") {
        std::process::exit(selftest::run_isolator_test());
    }

    if std::env::args().any(|a| a == "--dentest") {
        std::process::exit(selftest::run_denoiser_test());
    }
    // Headless pipeline validation: `fasttr --selftest [wav] [model_id]`
    if std::env::args().any(|a| a == "--selftest") {
        let rest: Vec<String> = std::env::args()
            .skip_while(|a| a != "--selftest")
            .skip(1)
            .collect();
        let wav = rest.first().map(std::path::PathBuf::from);
        let model = rest.get(1).cloned();
        std::process::exit(selftest::run(wav, model));
    }

    let config = AppConfig::load();

    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|_app, _args, _cwd| {}))
        .setup(move |app| {
            let app_handle = app.handle().clone();

            // --- shared state -------------------------------------------
            let shared = Arc::new(Shared {
                state: ParkingMutex::new(RecState::Idle),
                config: ParkingMutex::new(config.clone()),
                engine_cmd: ParkingMutex::new(None),
                capture: ParkingMutex::new(None),
                model_ready: AtomicBool::new(false),
                session_toggled: AtomicBool::new(false),
                session_app: ParkingMutex::new(String::new()),
                hk_tx: ParkingMutex::new(None),
            });
            app.manage(shared.clone());

            // --- overlay window ------------------------------------------
            build_overlay_window(&app_handle);
            build_tray(&app_handle)?;

            // Mini mode is persistent — show it right away, bottom-center.
            if config.overlay_mode == "mini" {
                place_overlay(&app_handle, true);
                let (w, h) = mode_window_size(true);
                rough_shape(&app_handle, w, h, true);
                if let Some(w) = overlay_window(&app_handle) {
                    let _ = w.show();
                }
            }

            // --- audio capture --------------------------------------------
            let mic = config.microphone.clone();
            match audio::start_capture(if mic.is_empty() { None } else { Some(&mic) }) {
                Ok((capture, cons)) => {
                    shared.capture.lock().replace(capture);
                    let input_rate = shared.capture.lock().as_ref().unwrap().input_sample_rate;
                    start_engine(&app_handle, &shared, cons, input_rate);
                }
                Err(e) => {
                    eprintln!("[audio] {e}");
                }
            }

            // --- hotkey listener ------------------------------------------
            let binding = shared.config.lock().binding();
            let (hk_tx, hk_rx) = mpsc::channel::<HotkeyEvent>();
            hotkey::start(binding, hk_tx.clone());
            *shared.hk_tx.lock() = Some(hk_tx);
            spawn_hotkey_dispatcher(app_handle.clone(), shared.clone(), hk_rx);
            spawn_app_watcher(shared.clone());
            spawn_update_check(app_handle.clone());

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            cmd_get_config,
            cmd_set_config,
            cmd_list_microphones,
            cmd_list_models,
            cmd_vk_label_list,
            cmd_overlay_resize,
            cmd_enrollment_status,
            cmd_history,
            cmd_copy_text,
            cmd_clear_history,
            cmd_start_calibration,
            cmd_clear_enrollment,
            cmd_test_session,
            cmd_model_catalog,
            cmd_download_model,
            cmd_cancel_download,
            cmd_delete_model,
            cmd_version,
            cmd_check_update,
            cmd_open_url,
            cmd_apply_update,
        ])
        .run(tauri::generate_context!())
        .expect("error while running fasttr");
}

/// Polls the foreground window; when the focused app changes (and we're idle),
/// resolves the per-app model override and asks the engine to pre-load it — so
/// the right model is already hot by the time the user dictates.
fn spawn_app_watcher(shared: Arc<Shared>) {
    thread::spawn(move || {
        let mut last_exe = String::new();
        loop {
            thread::sleep(Duration::from_millis(700));
            let exe = foreground_exe();
            if exe == last_exe {
                continue;
            }
            last_exe = exe.clone();
            if !matches!(*shared.state.lock(), RecState::Idle) {
                continue; // never swap mid-dictation; next poll re-evaluates
            }
            let (base, profiles) = {
                let c = shared.config.lock();
                (c.model.clone(), c.app_profiles.clone())
            };
            let exe_low = exe.to_lowercase();
            let effective = profiles
                .iter()
                .find(|p| !p.app.trim().is_empty() && exe_low.contains(&p.app.trim().to_lowercase()))
                .filter(|p| !p.model.trim().is_empty())
                .map(|p| p.model.trim().to_string())
                .unwrap_or(base);
            if let Some(m) = models::resolve_model(&effective) {
                if let Some(tx) = shared.engine_cmd.lock().as_ref() {
                    let _ = tx.send(EngineCommand::EnsureModel(m.path));
                }
            }
        }
    });
}

fn start_engine(
    app_handle: &AppHandle,
    shared: &Arc<Shared>,
    cons: ringbuf::HeapCons<f32>,
    input_rate: u32,
) {
    let configured = shared.config.lock().model.clone();
    let model_dir = match models::resolve_model(&configured) {
        Some(m) => {
            eprintln!("[engine] model: {} ({})", m.name, m.path.display());
            m.path
        }
        None => {
            eprintln!("[engine] model bulunamadı — turkish-stt klasörü exe'nin yakınında olmalı");
            return;
        }
    };
    let (ev_tx, ev_rx) = mpsc::channel::<EngineEvent>();
    let vi_setup = engine::VoiceIsolationSetup {
        engine: shared.config.lock().isolation_engine.clone(),
        voxlock_dir: models::find_voxlock_dir(),
        isolator_dir: models::find_isolator_dir(),
        enrollment_file: crate::config::AppConfig::config_dir().join("voice-enrollment.bin"),
    };
    if vi_setup.engine == "voxlock" && vi_setup.voxlock_dir.is_none() {
        eprintln!("[engine] voxlock-model bulunamadı — izolasyon devre dışı");
    }
    if vi_setup.engine == "isolator" && vi_setup.isolator_dir.is_none() {
        eprintln!("[engine] voice-isolator-model bulunamadı — izolasyon devre dışı");
    }
    let (dict_init, profiles_init) = {
        let c = shared.config.lock();
        (c.dictionary.clone(), c.app_profiles.clone())
    };
    let handle: EngineHandle = engine::spawn(
        model_dir,
        cons,
        input_rate,
        ev_tx,
        vi_setup,
        dict_init,
        profiles_init,
    );
    *shared.engine_cmd.lock() = Some(handle.cmd_tx.clone());

    // Engine event dispatcher.
    let app = app_handle.clone();
    let shared = shared.clone();
    thread::spawn(move || {
        for ev in ev_rx {
            match ev {
                EngineEvent::Partial(text) => {
                    emit_overlay(&app, "fasttr://partial", text);
                }
                EngineEvent::Level(v) => {
                    emit_overlay(&app, "fasttr://level", v);
                }
                EngineEvent::Final(text) => {
                    handle_final(&app, &shared, text);
                }
                EngineEvent::CalibrationDone(ok) => {
                    let _ = app.emit("fasttr://calibration", ok);
                }
                EngineEvent::ModelReady(res) => {
                    if res.is_ok() {
                        shared.model_ready.store(true, Ordering::SeqCst);
                        eprintln!("[engine] model hazır");
                    } else if let Err(e) = res {
                        eprintln!("[engine] model yüklenemedi: {e}");
                        emit_overlay(&app, "fasttr://error", format!("model yüklenemedi: {e}"));
                    }
                }
            }
        }
    });
}

fn spawn_hotkey_dispatcher(
    app: AppHandle,
    shared: Arc<Shared>,
    hk_rx: mpsc::Receiver<HotkeyEvent>,
) {
    thread::spawn(move || {
        for ev in hk_rx {
            let mut st = shared.state.lock();
            match (ev, *st) {
                (HotkeyEvent::Pressed, RecState::Idle) => {
                    *st = RecState::Recording {
                        started: Instant::now(),
                        toggled: false,
                    };
                    drop(st);
                    begin_recording(&app, &shared);
                }
                (HotkeyEvent::Released, RecState::Recording { started, toggled }) => {
                    if !toggled {
                        if started.elapsed().as_millis() < HOLD_THRESHOLD_MS {
                            // Quick tap → toggle mode; stop on next press.
                            *st = RecState::Recording {
                                started,
                                toggled: true,
                            };
                            drop(st);
                            emit_overlay(&app, "fasttr://hint", "durdurmak için tekrar bas".to_string());
                        } else {
                            *st = RecState::Finalizing;
                            shared.session_toggled.store(false, Ordering::SeqCst);
                            drop(st);
                            finish_recording(&app, &shared);
                        }
                    }
                }
                (HotkeyEvent::Pressed, RecState::Recording { toggled: true, .. }) => {
                    *st = RecState::Finalizing;
                    shared.session_toggled.store(true, Ordering::SeqCst);
                    drop(st);
                    finish_recording(&app, &shared);
                }
                (HotkeyEvent::CancelPressed, RecState::Recording { .. })
                | (HotkeyEvent::CancelPressed, RecState::Finalizing) => {
                    *st = RecState::Idle;
                    drop(st);
                    hotkey::SESSION_ACTIVE.store(false, Ordering::SeqCst);
                    if let Some(tx) = shared.engine_cmd.lock().as_ref() {
                        let _ = tx.send(EngineCommand::CancelSession);
                    }
                    emit_overlay(&app, "fasttr://state", "hidden".to_string());
                    hide_overlay(&app, &shared);
                }
                _ => {}
            }
        }
    });
}

/// One-shot background update check — fires once, ~15s after launch.
/// The settings window renders the result via fasttr://update when open.
fn spawn_update_check(app: AppHandle) {
    thread::spawn(move || {
        thread::sleep(Duration::from_secs(15));
        let info = update::check();
        let _ = app.emit("fasttr://update", info);
    });
}

/// Exe file name of the foreground window's process, lowercased — used for
/// app-scoped dictionary rules and history context.
#[cfg(target_os = "windows")]
fn foreground_exe() -> String {
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetWindowThreadProcessId,
    };
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.0.is_null() {
            return String::new();
        }
        let mut pid: u32 = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 {
            return String::new();
        }
        let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return String::new();
        };
        let mut buf = [0u16; 512];
        let mut len = buf.len() as u32;
        if QueryFullProcessImageNameW(
            handle,
            windows::Win32::System::Threading::PROCESS_NAME_FORMAT(0),
            windows::core::PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
        .is_ok()
        {
            let path = String::from_utf16_lossy(&buf[..len as usize]);
            let name = path.rsplit(['\\', '/']).next().unwrap_or(&path).to_lowercase();
            let _ = windows::Win32::Foundation::CloseHandle(handle);
            return name;
        }
        let _ = windows::Win32::Foundation::CloseHandle(handle);
    }
    String::new()
}

#[cfg(not(target_os = "windows"))]
fn foreground_exe() -> String {
    String::new()
}

fn begin_recording(app: &AppHandle, shared: &Arc<Shared>) {
    hotkey::SESSION_ACTIVE.store(true, Ordering::SeqCst);
    if shared.config.lock().sounds {
        sounds::play_start();
    }
    // Pre-position before showing so the capsule doesn't flash at a stale
    // spot; the frontend refines the size once it measures the capsule.
    let mini = shared.config.lock().overlay_mode == "mini";
    place_overlay(app, mini);
    let (w, h) = mode_window_size(mini);
    rough_shape(app, w, h, mini);
    winfx::set_opacity(1.0);
    winfx::set_visible(true);
    show_overlay(app);
    emit_overlay(app, "fasttr://state", "listening".to_string());
    emit_overlay(app, "fasttr://partial", String::new());
    let fg = foreground_exe();
    eprintln!("[fasttr] kayıt başladı — önplan: {}", if fg.is_empty() { "?" } else { &fg });
    *shared.session_app.lock() = fg.clone();
    shared.session_toggled.store(false, Ordering::SeqCst);
    if let Some(tx) = shared.engine_cmd.lock().as_ref() {
        let _ = tx.send(EngineCommand::StartSession { app: fg });
    }
}

fn finish_recording(app: &AppHandle, shared: &Arc<Shared>) {
    if shared.config.lock().sounds {
        sounds::play_stop();
    }
    emit_overlay(app, "fasttr://state", "finalizing".to_string());
    if let Some(tx) = shared.engine_cmd.lock().as_ref() {
        let _ = tx.send(EngineCommand::StopSession);
    }
}

fn handle_final(app: &AppHandle, shared: &Arc<Shared>, text: String) {
    eprintln!("[fasttr] final: {} → {}", text.chars().take(50).collect::<String>(), shared.session_app.lock());
    {
        let mut st = shared.state.lock();
        *st = RecState::Idle;
    }
    hotkey::SESSION_ACTIVE.store(false, Ordering::SeqCst);
    if text.trim().is_empty() {
        emit_overlay(app, "fasttr://state", "hidden".to_string());
        hide_overlay(app, shared);
        return;
    }
    if text.trim().is_empty() {
        // Empty final (session never produced text, e.g. recognizer was
        // mid-rebuild) — just settle back to idle, no paste, no flash.
        emit_overlay(app, "fasttr://state", "hidden".to_string());
        hide_overlay(app, shared);
        return;
    }
    emit_overlay(app, "fasttr://final", text.clone());
    emit_overlay(app, "fasttr://state", "inserting".to_string());

    // Voice commands: hold-mode utterances that ARE a command execute instead
    // of pasting. Normalised exact match — trim, lowercase, no trailing punct.
    let norm = text
        .trim()
        .trim_end_matches(['.', ',', '!', '?', '…'])
        .trim()
        .to_lowercase();
    let commands_on = shared.config.lock().voice_commands;
    let was_toggled = shared.session_toggled.load(Ordering::SeqCst);
    if commands_on && !was_toggled && norm == "geri al" {
        eprintln!("[fasttr] sesli komut: geri al");
        let app = app.clone();
        let shared = shared.clone();
        thread::spawn(move || {
            inject::send_ctrl_z();
            if shared.config.lock().sounds {
                sounds::play_done();
            }
            thread::sleep(Duration::from_millis(450));
            emit_overlay(&app, "fasttr://state", "hidden".to_string());
            hide_overlay(&app, &shared);
        });
        return;
    }

    let restore = shared.config.lock().restore_clipboard;
    let session_app = shared.session_app.lock().clone();
    log_history(&session_app, &text);
    if session_app == "fasttr.exe" {
        // Self-targeted session (settings test strip): the frontend inserts
        // the text itself via fasttr://test-final — a SendInput paste would
        // land on whatever element happens to be focused.
        let _ = app.emit("fasttr://test-final", text);
        if shared.config.lock().sounds {
            sounds::play_done();
        }
        emit_overlay(app, "fasttr://state", "hidden".to_string());
        hide_overlay(app, shared);
        return;
    }
    let app = app.clone();
    let shared = shared.clone();
    thread::spawn(move || {
        inject::paste_text(&text, restore);
        if shared.config.lock().sounds {
            sounds::play_done();
        }
        thread::sleep(Duration::from_millis(650));
        emit_overlay(&app, "fasttr://state", "hidden".to_string());
        hide_overlay(&app, &shared);
    });
}

// ---------------------------------------------------------------------------
// Transcription history — jsonl in the config dir, capped at 500 entries.
// ---------------------------------------------------------------------------

fn history_path() -> std::path::PathBuf {
    crate::config::AppConfig::config_dir().join("history.jsonl")
}

fn log_history(app: &str, text: &str) {
    if text.trim().is_empty() {
        return;
    }
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let line = serde_json::json!({"ts": ts, "app": app, "text": text}).to_string();
    let path = history_path();
    let mut existing = std::fs::read_to_string(&path).unwrap_or_default();
    existing.push_str(&line);
    existing.push('\n');
    // Cap: keep the newest 400 lines once past 500.
    let lines: Vec<&str> = existing.lines().collect();
    let kept = if lines.len() > 500 {
        lines[lines.len() - 400..].join("\n") + "\n"
    } else {
        existing
    };
    let _ = std::fs::write(&path, kept);
}

// ---------------------------------------------------------------------------
// Overlay window management
// ---------------------------------------------------------------------------

fn build_overlay_window(app: &AppHandle) {
    let win = WebviewWindowBuilder::new(app, "overlay", WebviewUrl::App("index.html".into()))
        .title("fasttr")
        .transparent(true)
        .decorations(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .resizable(false)
        .shadow(false)
        .focused(false)
        .visible(false)
        .inner_size(360.0, 90.0)
        .build();

    if let Ok(win) = win {
        #[cfg(target_os = "windows")]
        if let Ok(hwnd) = win.hwnd() {
            use windows::Win32::Foundation::HWND;
            use windows::Win32::UI::WindowsAndMessaging::{
                GetWindowLongPtrW, SetWindowLongPtrW, GWL_EXSTYLE, WS_EX_NOACTIVATE,
                WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
            };
            let hwnd = HWND(hwnd.0 as *mut std::ffi::c_void);
            unsafe {
                // Never steal keyboard focus — the target app keeps it, so the
                // paste lands exactly where the user was typing.
                let current = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
                let ex = current
                    | WS_EX_NOACTIVATE.0 as isize
                    | WS_EX_TOOLWINDOW.0 as isize
                    | WS_EX_TRANSPARENT.0 as isize;
                SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex);
            }
            // The overlay never takes input: clicks must land on the app
            // underneath even in the generous fixed window. WebView2 is a
            // child window covering the client area and hit-tests first, so
            // the whole child tree needs WS_EX_TRANSPARENT — and it spawns
            // its children asynchronously, hence the retries.
            {
                let raw = hwnd.0 as isize;
                std::thread::spawn(move || {
                    use windows::Win32::Foundation::{HWND, LPARAM};
                    use windows_core::BOOL;
                    use windows::Win32::UI::WindowsAndMessaging::{
                        EnumChildWindows, GetWindowLongPtrW, SetWindowLongPtrW, GWL_EXSTYLE,
                        WS_EX_TRANSPARENT,
                    };
                    unsafe extern "system" fn walk(child: HWND, _: LPARAM) -> BOOL {
                        let cur = GetWindowLongPtrW(child, GWL_EXSTYLE);
                        if cur & WS_EX_TRANSPARENT.0 as isize == 0 {
                            SetWindowLongPtrW(child, GWL_EXSTYLE, cur | WS_EX_TRANSPARENT.0 as isize);
                        }
                        let _ = EnumChildWindows(Some(child), Some(walk), LPARAM(0));
                        BOOL(1)
                    }
                    let parent = HWND(raw as *mut std::ffi::c_void);
                    for _ in 0..24 {
                        unsafe {
                            let cur = GetWindowLongPtrW(parent, GWL_EXSTYLE);
                            if cur & WS_EX_TRANSPARENT.0 as isize == 0 {
                                SetWindowLongPtrW(parent, GWL_EXSTYLE, cur | WS_EX_TRANSPARENT.0 as isize);
                            }
                            let _ = EnumChildWindows(Some(parent), Some(walk), LPARAM(0));
                        }
                        std::thread::sleep(std::time::Duration::from_millis(500));
                    }
                });
            }
            // Shaped glass: a composition sprite painted with the host-backdrop
            // brush, clipped to the capsule's rounded silhouette. Rectangular
            // acrylic is not usable — it ignores window regions entirely.
            winfx::init(hwnd);
        }
    }
}

fn overlay_window(app: &AppHandle) -> Option<tauri::WebviewWindow> {
    app.get_webview_window("overlay")
}

fn show_overlay(app: &AppHandle) {
    if let Some(w) = overlay_window(app) {
        let _ = w.show();
    }
}

fn hide_overlay(app: &AppHandle, shared: &Arc<Shared>) {
    // Mini mode is persistent — the capsule just relaxes back to idle size.
    if shared.config.lock().overlay_mode == "mini" {
        return;
    }
    let app = app.clone();
    let shared = shared.clone();
    // Let the fade-out animation play before hiding the native window.
    // Bail out if a new session started meanwhile — don't yank the overlay
    // away mid-recording.
    thread::spawn(move || {
        // Fade the blur in step with the capsule's own fade-out — a lingering
        // fully-opaque glass ghost was visible behind the closing capsule.
        for i in 1..=8 {
            thread::sleep(Duration::from_millis(30));
            if !matches!(*shared.state.lock(), RecState::Idle) {
                winfx::set_opacity(1.0);
                return;
            }
            winfx::set_opacity(1.0 - i as f32 / 8.0);
        }
        if !matches!(*shared.state.lock(), RecState::Idle) {
            winfx::set_opacity(1.0);
            return;
        }
        if let Some(w) = overlay_window(&app) {
            let _ = w.hide();
        }
    });
}

/// Resize + reposition the overlay so its bottom edge stays anchored
/// bottom-center on the monitor under the cursor. The window hugs the
/// capsule — that's what makes the acrylic blur follow its silhouette.
/// Fixed window size per mode: big enough for the capsule at its largest.
/// Never resizing the window is what keeps the composition blur in perfect
/// sync — sprite updates are free, window resizes race them.
fn mode_window_size(mini: bool) -> (f64, f64) {
    if mini { (300.0, 110.0) } else { (720.0, 250.0) }
}

fn place_overlay(app: &AppHandle, mini: bool) {
    let (w, h) = mode_window_size(mini);
    layout_overlay(app, w, h);
}

/// First-paint blur shape before the frontend reports exact measurements:
/// assume the capsule fills the window save for the standard padding.
fn rough_shape(app: &AppHandle, width: f64, height: f64, mini: bool) {
    if let Some(win) = overlay_window(app) {
        let scale = win.scale_factor().unwrap_or(1.0) as f32;
        let pad_x = 10.0f32;
        let pad_top = 6.0f32;
        let pad_bottom = 6.0f32;
        let cw = (width as f32 - pad_x).max(10.0);
        let ch = (height as f32 - pad_top - pad_bottom).max(10.0);
        let radius = if mini { ch / 2.0 } else { 22.0 };
        winfx::set_shape(pad_x / 2.0, pad_top, cw, ch, radius, scale);
    }
}

fn layout_overlay(app: &AppHandle, width: f64, height: f64) {
    let Some(w) = overlay_window(app) else { return };
    let scale = w.scale_factor().unwrap_or(1.0);

    #[cfg(target_os = "windows")]
    {
        use windows::Win32::Foundation::POINT;
        use windows::Win32::Graphics::Gdi::{
            GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONEAREST,
        };
        use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;

        unsafe {
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let hmon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
            let mut info = MONITORINFO::default();
            info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
            if GetMonitorInfoW(hmon, &mut info).as_bool() {
                let work = info.rcWork;
                let mon_w = work.right - work.left;
                let mon_h = work.bottom - work.top;
                let pos = app
                    .state::<Arc<Shared>>()
                    .config
                    .lock()
                    .overlay_position
                    .clone();
                let mut parts = pos.split('-');
                let vert = parts.next().unwrap_or("bottom");
                let horiz = parts.next().unwrap_or("center");
                let margin = 30.0 * scale;
                let x_phys = match horiz {
                    "left" => work.left as f64 + margin,
                    "right" => work.right as f64 - width * scale - margin,
                    _ => work.left as f64 + (mon_w as f64 - width * scale) / 2.0,
                };
                let y_phys = match vert {
                    "top" => work.top as f64 + margin,
                    "center" => work.top as f64 + (mon_h as f64 - height * scale) / 2.0,
                    _ => work.bottom as f64 - height * scale - margin,
                };
                let _ = w.set_size(tauri::LogicalSize::new(width, height));
                let _ = w.set_position(tauri::LogicalPosition::new(x_phys / scale, y_phys / scale));
                return;
            }
        }
    }

    // Fallback: primary monitor bottom-center.
    if let Ok(Some(mon)) = w.primary_monitor() {
        let size = mon.size();
        let pos = mon.position();
        let x = pos.x as f64 + (size.width as f64 - width * scale) / 2.0;
        let y = pos.y as f64 + size.height as f64 - (height + 30.0) * scale;
        let _ = w.set_size(tauri::LogicalSize::new(width, height));
        let _ = w.set_position(tauri::LogicalPosition::new(x / scale, y / scale));
    }
}

// ---------------------------------------------------------------------------
// Tray
// ---------------------------------------------------------------------------

fn build_tray(app: &AppHandle) -> Result<(), Box<dyn std::error::Error>> {
    use tauri::menu::{Menu, MenuItem};
    use tauri::tray::TrayIconBuilder;

    let settings = MenuItem::with_id(app, "settings", "Ayarlar", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Çıkış", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&settings, &quit])?;

    let icon = tauri::image::Image::from_bytes(include_bytes!("../icons/tray.png"))
        .unwrap_or_else(|_| app.default_window_icon().unwrap().clone());

    TrayIconBuilder::with_id("fasttr-tray")
        .icon(icon)
        .tooltip("fasttr — sesli yazma")
        .menu(&menu)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "settings" => open_settings(app),
            "quit" => std::process::exit(0),
            _ => {}
        })
        .build(app)?;
    Ok(())
}

fn open_settings(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("settings") {
        let _ = w.show();
        let _ = w.set_focus();
        return;
    }
    let _ = WebviewWindowBuilder::new(app, "settings", WebviewUrl::App("settings.html".into()))
        .title("fasttr ayarlar")
        .decorations(true)
        .resizable(true)
        .inner_size(780.0, 620.0)
        .visible(true)
        .build();
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn emit_overlay<S: Serialize + Clone>(app: &AppHandle, event: &str, payload: S) {
    let _ = app.emit(event, payload);
}

// ---------------------------------------------------------------------------
// Tauri commands (settings UI)
// ---------------------------------------------------------------------------

#[tauri::command]
fn cmd_get_config(shared: tauri::State<'_, Arc<Shared>>) -> AppConfig {
    shared.config.lock().clone()
}

#[tauri::command]
fn cmd_set_config(
    app: AppHandle,
    shared: tauri::State<'_, Arc<Shared>>,
    config: AppConfig,
) -> Result<(), String> {
    let (old_model, old_mode) = {
        let c = shared.config.lock();
        (c.model.clone(), c.overlay_mode.clone())
    };
    config.save();
    hotkey::update_binding(config.binding());
    apply_startup_registry(config.launch_at_startup);

    // Voice isolation toggle goes live without a restart.
    {
        let was = shared.config.lock().isolation_engine.clone();
        if config.isolation_engine != was {
            if let Some(tx) = shared.engine_cmd.lock().as_ref() {
                let _ = tx.send(EngineCommand::SetIsolationEngine(config.isolation_engine.clone()));
            }
        }
    }

    // Hot-swap the recognition model when the selection changes.
    if config.model != old_model {
        if let Some(m) = models::resolve_model(&config.model) {
            if let Some(tx) = shared.engine_cmd.lock().as_ref() {
                let _ = tx.send(EngineCommand::ReloadModel(m.path));
            }
        }
    }

    // Overlay mode switch: mini is persistent, full shows only while dictating.
    if config.overlay_mode != old_mode {
        if config.overlay_mode == "mini" {
            place_overlay(&app, true);
            let (w, h) = mode_window_size(true);
            rough_shape(&app, w, h, true);
            if let Some(w) = overlay_window(&app) {
                let _ = w.show();
            }
        } else {
            place_overlay(&app, false);
            if matches!(*shared.state.lock(), RecState::Idle) {
                if let Some(w) = overlay_window(&app) {
                    let _ = w.hide();
                }
            }
        }
    }

    // Dictionary changes apply live — hotwords may force a recognizer rebuild.
    if config.dictionary.iter().map(|e| serde_json::to_string(e).unwrap_or_default()).collect::<String>()
        != shared.config.lock().dictionary.iter().map(|e| serde_json::to_string(e).unwrap_or_default()).collect::<String>()
    {
        if let Some(tx) = shared.engine_cmd.lock().as_ref() {
            let _ = tx.send(EngineCommand::SetDictionary(config.dictionary.clone()));
        }
    }

    // App-profile changes apply live to the engine.
    if serde_json::to_string(&config.app_profiles).unwrap_or_default()
        != serde_json::to_string(&shared.config.lock().app_profiles).unwrap_or_default()
    {
        if let Some(tx) = shared.engine_cmd.lock().as_ref() {
            let _ = tx.send(EngineCommand::SetAppProfiles(config.app_profiles.clone()));
        }
    }

    // Overlay anchor changes reposition the persistent window right away —
    // deferred until after the config store below (layout reads shared state).
    let need_relayout = config.overlay_position != shared.config.lock().overlay_position;

    // Push the full config so overlay/any listener can restyle live.
    let _ = app.emit("fasttr://config", config.clone());

    let mini_now = config.overlay_mode == "mini";
    *shared.config.lock() = config;
    if need_relayout {
        place_overlay(&app, mini_now);
    }
    Ok(())
}

/// The capsule measures itself in the webview and asks the native side to
/// hug it — the acrylic blur only looks right when the window matches the
/// capsule's silhouette.
#[tauri::command]
fn cmd_overlay_resize(
    app: AppHandle,
    width: f64,
    height: f64,
    x: Option<f64>,
    y: Option<f64>,
    capsule_width: Option<f64>,
    capsule_height: Option<f64>,
    radius: Option<f64>,
) {
    let _ = (width, height); // window size is fixed per mode now
    if let (Some(cx), Some(cy), Some(cw), Some(ch)) = (x, y, capsule_width, capsule_height) {
        if let Some(win) = overlay_window(&app) {
            let scale = win.scale_factor().unwrap_or(1.0) as f32;
            winfx::set_shape(
                cx as f32,
                cy as f32,
                cw as f32,
                ch as f32,
                radius.unwrap_or(ch / 2.0) as f32,
                scale,
            );
        }
    }
}

#[tauri::command]
fn cmd_list_models() -> Vec<(String, String)> {
    models::discover_models()
        .into_iter()
        .map(|m| (m.id, m.name))
        .collect()
}

#[tauri::command]
fn cmd_list_microphones() -> Vec<String> {
    audio::list_input_devices()
}

#[tauri::command]
fn cmd_history(limit: Option<usize>) -> Vec<serde_json::Value> {
    let text = std::fs::read_to_string(history_path()).unwrap_or_default();
    let cap = limit.unwrap_or(100);
    let mut entries: Vec<serde_json::Value> = text
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();
    entries.reverse(); // newest first
    entries.truncate(cap);
    entries
}

#[tauri::command]
fn cmd_copy_text(text: String) {
    inject::write_clipboard_text(&text);
}

#[tauri::command]
fn cmd_clear_history() {
    let _ = std::fs::remove_file(history_path());
}

#[tauri::command]
fn cmd_start_calibration(
    shared: tauri::State<'_, Arc<Shared>>,
) -> Result<(), String> {
    if let Some(tx) = shared.engine_cmd.lock().as_ref() {
        let _ = tx.send(EngineCommand::StartCalibration);
    }
    Ok(())
}

#[tauri::command]
fn cmd_clear_enrollment(
    shared: tauri::State<'_, Arc<Shared>>,
) -> Result<(), String> {
    let path = crate::config::AppConfig::config_dir().join("voice-enrollment.bin");
    let _ = std::fs::remove_file(path);
    if let Some(tx) = shared.engine_cmd.lock().as_ref() {
        let _ = tx.send(EngineCommand::ClearEnrollment);
    }
    Ok(())
}

#[tauri::command]
fn cmd_enrollment_status() -> bool {
    crate::config::AppConfig::config_dir()
        .join("voice-enrollment.bin")
        .metadata()
        .map(|m| m.len() > 4096)
        .unwrap_or(false)
}

/// Settings-window dictation trigger: the global low-level hook never sees
/// keystrokes aimed at our own window, so the settings frontend tracks the
/// configured combo in JS and feeds events into the same dispatcher.
#[tauri::command]
fn cmd_test_session(shared: tauri::State<'_, Arc<Shared>>, start: bool) {
    if let Some(tx) = shared.hk_tx.lock().as_ref() {
        let _ = tx.send(if start {
            HotkeyEvent::Pressed
        } else {
            HotkeyEvent::Released
        });
    }
}

#[tauri::command]
fn cmd_model_catalog() -> Vec<serde_json::Value> {
    models::catalog()
        .iter()
        .map(|e| {
            serde_json::json!({
                "id": e.id,
                "kind": e.kind,
                "label": e.label,
                "desc": e.desc,
                "repo": e.repo,
                "approx_mb": e.approx_mb,
                "installed": models::entry_installed(e),
            })
        })
        .collect()
}

#[tauri::command]
fn cmd_download_model(app: AppHandle, id: String) -> Result<(), String> {
    models::download_model(app, &id)
}

#[tauri::command]
fn cmd_cancel_download() {
    models::cancel_download();
}

#[tauri::command]
fn cmd_delete_model(id: String) -> Result<(), String> {
    models::delete_model(&id)
}

#[tauri::command]
fn cmd_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

#[tauri::command]
fn cmd_check_update() -> update::UpdateInfo {
    update::check()
}

#[tauri::command]
fn cmd_open_url(url: String) {
    update::open_url(&url);
}

#[tauri::command]
fn cmd_apply_update(
    app: AppHandle,
    asset_url: Option<String>,
    asset_name: Option<String>,
    page_url: String,
) -> Result<(), String> {
    match (asset_url, asset_name) {
        (Some(u), Some(n)) => update::apply(app, u, n),
        _ => {
            update::open_url(&page_url);
            Ok(())
        }
    }
}

#[tauri::command]
fn cmd_vk_label_list() -> Vec<(u16, String)> {
    // Curated keys that make sense as a global dictation hotkey.
    let vks: &[u16] = &[
        0xA3, 0xA2, 0x14, 0x20, 0x78, 0x79, 0x77, 0x76, 0x75, 0x74, 0x73, 0x72, 0x71, 0x70, 0x7A,
        0x7B, 0x91, 0x13, 0xA5, 0xA4,
    ];
    vks.iter()
        .map(|vk| (*vk, hotkey::vk_label(*vk).to_string()))
        .collect()
}

#[cfg(target_os = "windows")]
fn apply_startup_registry(enable: bool) {
    use windows::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegSetValueExW, HKEY_CURRENT_USER,
        KEY_SET_VALUE, REG_SZ,
    };
    use windows::core::w;

    unsafe {
        let mut hkey = windows::Win32::System::Registry::HKEY::default();
        let subkey = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
        if RegCreateKeyExW(
            HKEY_CURRENT_USER,
            subkey,
            None,
            windows::core::PCWSTR::null(),
            windows::Win32::System::Registry::REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            None,
            &mut hkey,
            None,
        )
        .is_ok()
        {
            let value_name = w!("fasttr");
            if enable {
                if let Ok(exe) = std::env::current_exe() {
                    let path = exe.to_string_lossy().to_string();
                    let wide: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
                    let _ = RegSetValueExW(
                        hkey,
                        value_name,
                        None,
                        REG_SZ,
                        Some(std::slice::from_raw_parts(
                            wide.as_ptr() as *const u8,
                            wide.len() * 2,
                        )),
                    );
                }
            } else {
                let _ = RegDeleteValueW(hkey, value_name);
            }
            let _ = RegCloseKey(hkey);
        }
    }
}

#[cfg(not(target_os = "windows"))]
fn apply_startup_registry(_enable: bool) {}
