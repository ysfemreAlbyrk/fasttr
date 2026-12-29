//! Windows desktop-composition effects for the overlay window.
//!
//! Why not plain acrylic: `SetWindowCompositionAttribute` with
//! ACCENT_ENABLE_ACRYLICBLURBEHIND blurs the *whole window rectangle* and
//! ignores regions entirely — a capsule-shaped overlay ends up looking like
//! a rectangular card. The same is true of Mica/system backdrops.
//!
//! The shaped-blur technique used here is the one documented by several
//! open-source projects (gpui's "frost", nook, haze):
//!   1. accent state 5 (ACCENT_ENABLE_HOSTBACKDROP) + the documented
//!      DWMWA_USE_HOSTBACKDROPBRUSH switch let a `HostBackdropBrush` see
//!      what sits behind the window;
//!   2. a Windows.UI.Composition visual tree is attached below the window's
//!      content (the WebView2 child window renders on top of it);
//!   3. one sprite painted with the host-backdrop brush is clipped by a
//!      rounded-rectangle geometric clip — the blur takes the capsule's
//!      shape exactly, anti-aliased, at any radius.
//!
//! The tint, border and shadows stay in CSS — the composition layer only
//! contributes the blur itself.
//!
//! The composition tree is attempted on every Windows version — host
//! backdrop is documented for Windows 11, but some Windows 10 builds expose
//! it too. Only when the tree actually fails to build does the frontend get
//! `glass_available() == false` and fall back to a clean matte capsule, so a
//! failed blur never leaves unreadable translucent glass behind.
//!
//! The window itself is always a bare WS_POPUP with DWM non-client rendering
//! disabled so neither Windows 10 nor 11 draws a frame around the overlay.
//! Visibility is controlled with DWM cloak + an empty window region instead
//! of ShowWindow: hiding and re-showing a transparent WebView2 window can
//! flash its white pre-paint surface for a frame.
#![cfg(target_os = "windows")]
#![allow(non_snake_case)]
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use windows::core::{Interface, HRESULT};
use windows::Win32::Foundation::{HWND, RECT};
use windows_core::BOOL;
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMNCRENDERINGPOLICY, DWMNCRP_DISABLED, DWMWA_BORDER_COLOR,
    DWMWA_CLOAK, DWMWA_COLOR_NONE, DWMWA_NCRENDERING_POLICY, DWMWA_USE_HOSTBACKDROPBRUSH,
    DWMWA_WINDOW_CORNER_PREFERENCE, DWM_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND,
};
use windows::Win32::Graphics::Gdi::{CreateRectRgn, CreateRoundRectRgn, SetWindowRgn};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::System::WinRT::{
    CreateDispatcherQueueController, RoInitialize, DispatcherQueueOptions, DQTAT_COM_ASTA,
    DQTAT_COM_NONE, DQTYPE_THREAD_CURRENT, RO_INIT_MULTITHREADED,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetClientRect, GetWindowLongPtrW, SetWindowLongPtrW, SetWindowPos, GWL_EXSTYLE, GWL_STYLE,
    SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, WS_BORDER, WS_CAPTION,
    WS_DLGFRAME, WS_EX_APPWINDOW, WS_EX_CLIENTEDGE, WS_EX_DLGMODALFRAME, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT, WS_EX_WINDOWEDGE, WS_MAXIMIZEBOX, WS_MINIMIZEBOX,
    WS_POPUP, WS_SYSMENU, WS_THICKFRAME,
};
use windows::UI::Composition::{
    Compositor, ContainerVisual, SpriteVisual, CompositionRoundedRectangleGeometry,
};
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::Foundation::Numerics::{Vector2, Vector3};
// ---------------------------------------------------------------------------
// ICompositorDesktopInterop — COM interop interface not shipped in the
// windows crate; declared with the crate's own macro. The first method is
// all we ever call.
// ---------------------------------------------------------------------------
windows_core::interface_decl! {
    unsafe trait ICompositorDesktopInterop(ICompositorDesktopInterop_Vtbl, ICompositorDesktopInterop_Impl) : windows_core::IUnknown
        = 0x29e691fa_4567_4dca_b319_d0f207eb6807
    {
        unsafe fn CreateDesktopWindowTarget(&self, hwnd: isize, istopmost: i32, result: *mut Option<DesktopWindowTarget>) -> HRESULT;
        unsafe fn EnsureOnThread(&self, threadid: u32) -> HRESULT;
        unsafe fn EnsureOnQueueThread(&self, threadid: u32) -> HRESULT;
    }
}
// ---------------------------------------------------------------------------
// Accent state 5 lets the host-backdrop brush sample what's behind us.
// ---------------------------------------------------------------------------
const ACCENT_ENABLE_HOSTBACKDROP: u32 = 5;
const WCA_ACCENT_POLICY: u32 = 19;
#[repr(C)]
struct AccentPolicy {
    accent_state: u32,
    accent_flags: u32,
    gradient_color: u32,
    animation_id: u32,
}
#[repr(C)]
struct WindowCompositionAttributeData {
    attribute: u32,
    data: *mut c_void,
    size: usize,
}
type SetWindowCompositionAttributeFn =
    unsafe extern "system" fn(HWND, *mut WindowCompositionAttributeData) -> i32;
fn set_accent(hwnd: HWND, state: u32) {
    unsafe {
        let Ok(user32) = GetModuleHandleW(windows::core::w!("user32.dll")) else {
            return;
        };
        let Some(proc_addr) =
            GetProcAddress(user32, windows::core::s!("SetWindowCompositionAttribute"))
        else {
            return;
        };
        let func: SetWindowCompositionAttributeFn = std::mem::transmute(proc_addr);
        let mut policy = AccentPolicy {
            accent_state: state,
            accent_flags: 0,
            gradient_color: 0,
            animation_id: 0,
        };
        let mut data = WindowCompositionAttributeData {
            attribute: WCA_ACCENT_POLICY,
            data: &mut policy as *mut _ as *mut c_void,
            size: std::mem::size_of::<AccentPolicy>(),
        };
        func(hwnd, &mut data);
    }
}
// ---------------------------------------------------------------------------
// Composition backdrop state. Composition objects are agile across threads
// (the visual layer serializes commits) — haze, gpui and others rely on the
// same behavior — so the wrapper below is safe to share.
// ---------------------------------------------------------------------------
struct Backdrop {
    _dq_controller: windows::System::DispatcherQueueController,
    _compositor: Compositor,
    _target: DesktopWindowTarget,
    _root: ContainerVisual,
    sprite: SpriteVisual,
    geometry: CompositionRoundedRectangleGeometry,
    /// "glass" backdrop on/off (config: capsule_bg) — when false the blur
    /// sprite never shows regardless of capsule visibility.
    glass: bool,
    /// Capsule currently painted (set_visible).
    shown: bool,
    /// Native hide fade multiplier (0..1).
    window_opacity: f32,
    /// CSS capsule opacity mirrored by the frontend each frame so the blur
    /// fades/scales in lockstep with the capsule's own transitions instead of
    /// popping in at full strength before the capsule appears.
    capsule_opacity: f32,
}
fn apply_sprite(b: &Backdrop) {
    let visible = b.glass && b.shown;
    let opacity = if visible {
        (b.window_opacity * b.capsule_opacity).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let _ = b.sprite.SetIsVisible(visible && opacity > 0.001);
    let _ = b.sprite.SetOpacity(opacity);
}
// SAFETY: see above — composition objects are thread-agile once created;
// updates are single idempotent property sets.
unsafe impl Send for Backdrop {}
unsafe impl Sync for Backdrop {}
static BACKDROP: Mutex<Option<Backdrop>> = Mutex::new(None);
/// True once the Win11 host-backdrop composition tree is actually live.
static GLASS_OK: AtomicBool = AtomicBool::new(false);
/// Overlay hwnd for the input region — set once in init_overlay.
static OVERLAY_HWND: std::sync::atomic::AtomicIsize =
    std::sync::atomic::AtomicIsize::new(0);
/// Last applied rounded-rect region (physical px) — skip redundant SetWindowRgn
/// calls, which on Win10 can flicker/re-clip the whole window.
static LAST_REGION: Mutex<Option<[i32; 5]>> = Mutex::new(None);
/// True while the overlay is logically hidden (DWM-cloaked, empty region).
static COLLAPSED: AtomicBool = AtomicBool::new(true);
const EMPTY_REGION_KEY: [i32; 5] = [0, 0, 0, 0, 0];
/// Windows 10+11: make the overlay a pure borderless WS_POPUP and strip the
/// caption/window-edge styles tao re-applies on every show. Without this DWM
/// draws a 1px frame around the transparent window on Windows 10.
fn apply_overlay_styles(hwnd: HWND) {
    use windows::Win32::Foundation::LPARAM;
    use windows::Win32::UI::WindowsAndMessaging::EnumChildWindows;
    unsafe extern "system" fn walk(child: HWND, _: LPARAM) -> BOOL {
        unsafe {
            let cur = GetWindowLongPtrW(child, GWL_EXSTYLE);
            if cur & WS_EX_TRANSPARENT.0 as isize == 0 {
                SetWindowLongPtrW(child, GWL_EXSTYLE, cur | WS_EX_TRANSPARENT.0 as isize);
            }
            let _ = EnumChildWindows(Some(child), Some(walk), LPARAM(0));
        }
        BOOL(1)
    }
    unsafe {
        let cur_style = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32;
        let mut want_style = cur_style
            & !(WS_CAPTION.0
                | WS_THICKFRAME.0
                | WS_BORDER.0
                | WS_DLGFRAME.0
                | WS_SYSMENU.0
                | WS_MINIMIZEBOX.0
                | WS_MAXIMIZEBOX.0);
        want_style |= WS_POPUP.0;

        let cur_ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        let mut want_ex = cur_ex
            & !(WS_EX_WINDOWEDGE.0
                | WS_EX_CLIENTEDGE.0
                | WS_EX_DLGMODALFRAME.0
                | WS_EX_APPWINDOW.0);
        want_ex |= WS_EX_NOACTIVATE.0 | WS_EX_TOOLWINDOW.0 | WS_EX_TRANSPARENT.0;

        if want_style != cur_style || want_ex != cur_ex {
            if want_style != cur_style {
                SetWindowLongPtrW(hwnd, GWL_STYLE, want_style as isize);
            }
            if want_ex != cur_ex {
                SetWindowLongPtrW(hwnd, GWL_EXSTYLE, want_ex as isize);
            }
            let _ = SetWindowPos(
                hwnd,
                None,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
        }
        let _ = EnumChildWindows(Some(hwnd), Some(walk), LPARAM(0));
    }
}
/// DWM frame suppression: no non-client rendering (works on Win10 too), no
/// Win11 rounded corners or 1px accent border around our transparent overlay.
/// Unsupported attributes on older builds simply return an error we ignore.
fn apply_dwm_frame(hwnd: HWND) {
    unsafe {
        let policy = DWMNCRP_DISABLED;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_NCRENDERING_POLICY,
            &policy as *const DWMNCRENDERINGPOLICY as *const c_void,
            std::mem::size_of::<DWMNCRENDERINGPOLICY>() as u32,
        );
        let corner = DWMWCP_DONOTROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &corner as *const DWM_WINDOW_CORNER_PREFERENCE as *const c_void,
            std::mem::size_of::<DWM_WINDOW_CORNER_PREFERENCE>() as u32,
        );
        let border: u32 = DWMWA_COLOR_NONE;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR,
            &border as *const u32 as *const c_void,
            std::mem::size_of::<u32>() as u32,
        );
    }
}
/// Re-assert the click-through/frameless styles — call after showing the overlay.
///
/// Tauri/tao posts the show to the event-loop thread and rewrites GWL_STYLE
/// from its own flag set (which keeps WS_CAPTION / WS_EX_WINDOWEDGE as base
/// style even for undecorated windows). Applying our clean style synchronously
/// can therefore race the actual ShowWindow and leave the Win10 1px frame
/// visible until the slow watchdog loop catches up, so also re-assert on the
/// next few frames while the show settles.
pub fn ensure_click_through(w: &tauri::WebviewWindow) {
    if let Ok(raw) = w.hwnd() {
        let hwnd = HWND(raw.0 as *mut std::ffi::c_void);
        apply_overlay_styles(hwnd);
        apply_dwm_frame(hwnd);
        let raw_addr = raw.0 as isize;
        std::thread::spawn(move || {
            for ms in [12u64, 28, 55, 95, 150] {
                std::thread::sleep(std::time::Duration::from_millis(ms));
                let h = HWND(raw_addr as *mut std::ffi::c_void);
                apply_overlay_styles(h);
                apply_dwm_frame(h);
            }
        });
    }
}
/// Whether the shaped host-backdrop blur is available on this machine.
pub fn glass_available() -> bool {
    GLASS_OK.load(Ordering::SeqCst)
}
/// One-time overlay setup. Must be called on the thread that owns the
/// window's message loop (Tauri's main thread) — the DispatcherQueue binds
/// to it. Applies the non-activating/click-through exstyle first, then the
/// composition backdrop (Windows 11 only).
pub fn init_overlay(w: &tauri::WebviewWindow) {
    let Ok(raw) = w.hwnd() else { return };
    let hwnd = HWND(raw.0 as *mut std::ffi::c_void);
    OVERLAY_HWND.store(raw.0 as isize, Ordering::SeqCst);
    apply_overlay_styles(hwnd);
    apply_dwm_frame(hwnd);
    // The overlay never takes input: clicks must land on the app
    // underneath even in the generous fixed window. The styles get
    // rewritten sporadically (see apply_overlay_styles), so keep a cheap
    // background loop re-asserting them for the window's whole lifetime.
    {
        let raw2 = hwnd.0 as isize;
        std::thread::spawn(move || loop {
            apply_overlay_styles(HWND(raw2 as *mut std::ffi::c_void));
            std::thread::sleep(std::time::Duration::from_millis(250));
        });
    }
    init(hwnd);
}
/// One-time setup. Must be called on the thread that owns the window's
/// message loop (Tauri's main thread) — the DispatcherQueue binds to it.
pub fn init(hwnd: HWND) {
    unsafe {
        // WinRT activation needs COM; S_FALSE / RPC_E_CHANGED_MODE are fine.
        let _ = RoInitialize(RO_INIT_MULTITHREADED);
        let options = DispatcherQueueOptions {
            dwSize: std::mem::size_of::<DispatcherQueueOptions>() as u32,
            threadType: DQTYPE_THREAD_CURRENT,
            apartmentType: DQTAT_COM_ASTA,
        };
        let controller = match CreateDispatcherQueueController(options) {
            Ok(c) => c,
            Err(_) => {
                // Fallback for threads that can't host an ASTA.
                let options2 = DispatcherQueueOptions {
                    apartmentType: DQTAT_COM_NONE,
                    ..options
                };
                match CreateDispatcherQueueController(options2) {
                    Ok(c) => c,
                    Err(e) => {
                        eprintln!("[winfx] dispatcher queue oluşturulamadı: {e}");
                        return;
                    }
                }
            }
        };
        let compositor = match Compositor::new() {
            Ok(c) => c,
            Err(e) => {
                eprintln!("[winfx] compositor oluşturulamadı: {e}");
                return;
            }
        };
        let interop: ICompositorDesktopInterop = match compositor.cast() {
            Ok(i) => i,
            Err(e) => {
                eprintln!("[winfx] desktop interop yok: {e}");
                return;
            }
        };
        let mut target: Option<DesktopWindowTarget> = None;
        let hr = interop.CreateDesktopWindowTarget(hwnd.0 as isize, 0, &mut target);
        if hr.is_err() || target.is_none() {
            eprintln!("[winfx] desktop window target alınamadı: {hr:?}");
            return;
        }
        let target = target.unwrap();
        // Host-backdrop enablement: documented DWM switch + undocumented
        // accent state, per the technique's public references.
        let on: BOOL = BOOL(1);
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_HOSTBACKDROPBRUSH,
            &on as *const BOOL as *const c_void,
            std::mem::size_of::<BOOL>() as u32,
        );
        set_accent(hwnd, ACCENT_ENABLE_HOSTBACKDROP);
        let build = (|| -> windows::core::Result<()> {
            let root = compositor.CreateContainerVisual()?;
            let brush = compositor.CreateHostBackdropBrush()?;
            let sprite = compositor.CreateSpriteVisual()?;
            sprite.SetBrush(&brush)?;
            let geometry = compositor.CreateRoundedRectangleGeometry()?;
            let clip = compositor.CreateGeometricClipWithGeometry(&geometry)?;
            sprite.SetClip(&clip)?;
            root.Children()?.InsertAtTop(&sprite)?;
            target.SetRoot(&root)?;
            let backdrop = Backdrop {
                _dq_controller: controller,
                _compositor: compositor,
                _target: target,
                _root: root,
                sprite,
                geometry,
                glass: true,
                shown: true,
                window_opacity: 1.0,
                // Frontend reports the real CSS opacity on the first frame.
                capsule_opacity: 0.0,
            };
            apply_sprite(&backdrop);
            *BACKDROP.lock().unwrap() = Some(backdrop);
            Ok(())
        })();
        if let Err(e) = build {
            eprintln!("[winfx] composition ağacı kurulamadı: {e}");
        } else {
            GLASS_OK.store(true, Ordering::SeqCst);
            eprintln!("[winfx] şekilli blur aktif");
        }
    }
}
/// Clip the window's hit-test/paint region to (roughly) the capsule
/// silhouette. WS_EX_TRANSPARENT only makes the window click-through for
/// same-thread siblings — clicks against foreign apps still land here. A
/// window region bounds hit-testing system-wide instead. It does however
/// clip child-window painting too, so it's inflated past the capsule — the
/// capsule's shadow/glow need room, the dead zone is what we're killing.
///
/// The region is clamped 2 physical px inside the window bounds so DWM's
/// 1px window border can never peek around the capsule (Win10).
fn apply_region(x: f32, y: f32, width: f32, height: f32, radius: f32, scale: f32) {
    let hwnd_raw = OVERLAY_HWND.load(Ordering::SeqCst);
    if hwnd_raw == 0 {
        return;
    }
    let hwnd = HWND(hwnd_raw as *mut c_void);
    if COLLAPSED.load(Ordering::SeqCst) {
        empty_region(hwnd);
        return;
    }
    let s = scale.max(0.5);
    unsafe {
        let mut rc = RECT::default();
        if GetClientRect(hwnd, &mut rc).is_err() || rc.right <= 0 || rc.bottom <= 0 {
            return;
        }
        let pad = 20.0 * s;
        let inset = 2.0f32;
        let l = ((x * s) - pad).max(inset).round() as i32;
        let t = ((y * s) - pad).max(inset).round() as i32;
        let rgt = ((x + width) * s + pad)
            .min(rc.right as f32 - inset)
            .ceil() as i32;
        let btm = ((y + height) * s + pad)
            .min(rc.bottom as f32 - inset)
            .ceil() as i32;
        let d = (((radius + 20.0) * 2.0) * s).max(1.0) as i32;
        let key = [l, t, rgt, btm, d];
        if *LAST_REGION.lock().unwrap() == Some(key) {
            return;
        }
        let rgn = if rgt > l && btm > t {
            CreateRoundRectRgn(l, t, rgt, btm, d, d)
        } else {
            CreateRectRgn(0, 0, 0, 0)
        };
        if !rgn.is_invalid() {
            // SetWindowRgn takes ownership of the region handle.
            let _ = SetWindowRgn(hwnd, Some(rgn), false);
            *LAST_REGION.lock().unwrap() = Some(key);
        }
    }
}
/// Update only the window hit-test/clip region (layout box, ignores CSS
/// transforms). Called less often than the blur sprite: CSS scale/translate
/// pops stay inside the padded region, so they don't need SetWindowRgn churn.
pub fn set_region(x: f32, y: f32, width: f32, height: f32, radius: f32, scale: f32) {
    apply_region(x, y, width, height, radius, scale);
}

fn set_cloaked(hwnd: HWND, cloaked: bool) {
    let value: BOOL = BOOL(cloaked as i32);
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_CLOAK,
            &value as *const BOOL as *const c_void,
            std::mem::size_of::<BOOL>() as u32,
        );
    }
}

/// Replace the window region with an empty one (no paint, no hit-test).
fn empty_region(hwnd: HWND) {
    let mut last = LAST_REGION.lock().unwrap();
    if *last == Some(EMPTY_REGION_KEY) {
        return;
    }
    unsafe {
        let rgn = CreateRectRgn(0, 0, 0, 0);
        if !rgn.is_invalid() {
            let _ = SetWindowRgn(hwnd, Some(rgn), false);
            *last = Some(EMPTY_REGION_KEY);
        }
    }
}

/// Show/hide the overlay without ShowWindow: the window stays WS_VISIBLE and
/// the WebView2 surface stays alive/painted, we only cloak it with DWM and
/// collapse its region. This removes the transient white frame that appears
/// when a transparent WebView2 window is re-shown from SW_HIDE.
/// macOS/stub keep using the normal window show/hide path.
pub fn set_window_visible(w: &tauri::WebviewWindow, visible: bool) {
    let Ok(raw) = w.hwnd() else { return };
    let hwnd = HWND(raw.0 as *mut c_void);
    if visible {
        COLLAPSED.store(false, Ordering::SeqCst);
        set_cloaked(hwnd, false);
    } else {
        COLLAPSED.store(true, Ordering::SeqCst);
        if let Some(b) = BACKDROP.lock().unwrap().as_mut() {
            b.shown = false;
            apply_sprite(b);
        }
        empty_region(hwnd);
        set_cloaked(hwnd, true);
    }
}
fn apply_geometry(
    b: &Backdrop,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    radius: f32,
    s: f32,
) {
    let size = Vector2 {
        x: width * s,
        y: height * s,
    };
    let half = (width.min(height) * s) / 2.0;
    let r = (radius * s).max(0.0).min(half);
    let cr = Vector2 { x: r, y: r };
    let _ = b.sprite.SetSize(size);
    let _ = b.sprite.SetOffset(Vector3 {
        x: x * s,
        y: y * s,
        z: 0.0,
    });
    let _ = b.geometry.SetSize(size);
    let _ = b.geometry.SetOffset(Vector2 { x: 0.0, y: 0.0 });
    let _ = b.geometry.SetCornerRadius(cr);
}
/// Set both the region and the blur sprite shape (first-paint/rough shape).
/// All inputs are logical (CSS) pixels; `scale` is the window's DPI factor —
/// composition units are physical pixels in a DPI-aware process.
pub fn set_shape(x: f32, y: f32, width: f32, height: f32, radius: f32, scale: f32) {
    apply_region(x, y, width, height, radius, scale);
    let s = scale.max(0.5);
    let guard = BACKDROP.lock().unwrap();
    let Some(b) = guard.as_ref() else { return };
    apply_geometry(b, x, y, width, height, radius, s);
}
/// Update the blur sprite's visual box (CSS-transformed getBoundingClientRect)
/// and its opacity, in lockstep with the capsule's own animation.
pub fn set_sprite(
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    radius: f32,
    opacity: f32,
    scale: f32,
) {
    let s = scale.max(0.5);
    let mut guard = BACKDROP.lock().unwrap();
    let Some(b) = guard.as_mut() else { return };
    apply_geometry(b, x, y, width, height, radius, s);
    b.capsule_opacity = opacity.clamp(0.0, 1.0);
    apply_sprite(b);
}
/// Hide/show the blur sprite without touching the window itself.
/// Effective visibility = glass-enabled AND capsule-shown.
pub fn set_visible(visible: bool) {
    let mut guard = BACKDROP.lock().unwrap();
    if let Some(b) = guard.as_mut() {
        b.shown = visible;
        apply_sprite(b);
    }
}
/// Glass backdrop on/off ("Düz" capsule mode kills the blur entirely).
pub fn set_glass(enabled: bool) {
    let mut guard = BACKDROP.lock().unwrap();
    if let Some(b) = guard.as_mut() {
        b.glass = enabled;
        apply_sprite(b);
    }
}
/// Cross-fade the blur with the capsule's own CSS fade-out (native window
/// hide loop multiplier).
pub fn set_opacity(opacity: f32) {
    let mut guard = BACKDROP.lock().unwrap();
    if let Some(b) = guard.as_mut() {
        b.window_opacity = opacity.clamp(0.0, 1.0);
        apply_sprite(b);
    }
}
