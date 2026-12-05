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
#![cfg(target_os = "windows")]
#![allow(non_snake_case)]
use std::ffi::c_void;
use std::sync::Mutex;
use windows::core::{Interface, GUID, HRESULT};
use windows::Win32::Foundation::HWND;
use windows_core::BOOL;
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_USE_HOSTBACKDROPBRUSH};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::System::WinRT::{
    CreateDispatcherQueueController, RoInitialize, DispatcherQueueOptions,
    DISPATCHERQUEUE_THREAD_APARTMENTTYPE, DISPATCHERQUEUE_THREAD_TYPE, DQTAT_COM_ASTA,
    DQTAT_COM_NONE, DQTYPE_THREAD_CURRENT, RO_INIT_MULTITHREADED,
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
}
// SAFETY: see above — composition objects are thread-agile once created;
// updates are single idempotent property sets.
unsafe impl Send for Backdrop {}
unsafe impl Sync for Backdrop {}
static BACKDROP: Mutex<Option<Backdrop>> = Mutex::new(None);
/// One-time overlay setup. Must be called on the thread that owns the
/// window's message loop (Tauri's main thread) — the DispatcherQueue binds
/// to it. Applies the non-activating/click-through exstyle first, then the
/// composition backdrop.
pub fn init_overlay(w: &tauri::WebviewWindow) {
    let Ok(raw) = w.hwnd() else { return };
    let hwnd = HWND(raw.0 as *mut std::ffi::c_void);
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowLongPtrW, SetWindowLongPtrW, GWL_EXSTYLE, WS_EX_NOACTIVATE,
        WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
    };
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
        let raw2 = hwnd.0 as isize;
        std::thread::spawn(move || {
            use windows::Win32::Foundation::{HWND as HW2, LPARAM};
            use windows_core::BOOL;
            use windows::Win32::UI::WindowsAndMessaging::{
                EnumChildWindows, GetWindowLongPtrW as GL2, SetWindowLongPtrW as SL2,
                GWL_EXSTYLE as G2, WS_EX_TRANSPARENT as WT2,
            };
            unsafe extern "system" fn walk(child: HW2, _: LPARAM) -> BOOL {
                unsafe {
                    let cur = GL2(child, G2);
                    if cur & WT2.0 as isize == 0 {
                        SL2(child, G2, cur | WT2.0 as isize);
                    }
                    let _ = EnumChildWindows(Some(child), Some(walk), LPARAM(0));
                }
                BOOL(1)
            }
            let parent = HW2(raw2 as *mut std::ffi::c_void);
            for _ in 0..24 {
                unsafe {
                    let cur = GL2(parent, G2);
                    if cur & WT2.0 as isize == 0 {
                        SL2(parent, G2, cur | WT2.0 as isize);
                    }
                    let _ = EnumChildWindows(Some(parent), Some(walk), LPARAM(0));
                }
                std::thread::sleep(std::time::Duration::from_millis(500));
            }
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
            *BACKDROP.lock().unwrap() = Some(Backdrop {
                _dq_controller: controller,
                _compositor: compositor,
                _target: target,
                _root: root,
                sprite,
                geometry,
            });
            Ok(())
        })();
        if let Err(e) = build {
            eprintln!("[winfx] composition ağacı kurulamadı: {e}");
        } else {
            eprintln!("[winfx] şekilli blur aktif");
        }
    }
}
/// Resize/reshape the blur sprite to the capsule's rounded silhouette.
/// All inputs are logical (CSS) pixels; `scale` is the window's DPI factor —
/// composition units are physical pixels in a DPI-aware process.
/// (x, y) is the capsule's offset inside the window.
pub fn set_shape(x: f32, y: f32, width: f32, height: f32, radius: f32, scale: f32) {
    let guard = BACKDROP.lock().unwrap();
    let Some(b) = guard.as_ref() else { return };
    let s = scale.max(0.5);
    let size = Vector2 { x: width * s, y: height * s };
    let half = (width.min(height) * s) / 2.0;
    let r = (radius * s).max(0.0).min(half);
    let cr = Vector2 { x: r, y: r };
    let _ = b.sprite.SetSize(size);
    let _ = b.sprite.SetOffset(Vector3 { x: x * s, y: y * s, z: 0.0 });
    let _ = b.geometry.SetSize(size);
    let _ = b.geometry.SetOffset(Vector2 { x: 0.0, y: 0.0 });
    let _ = b.geometry.SetCornerRadius(cr);
}
/// Hide/show the blur sprite without touching the window itself.
pub fn set_visible(visible: bool) {
    let guard = BACKDROP.lock().unwrap();
    if let Some(b) = guard.as_ref() {
        let _ = b.sprite.SetIsVisible(visible);
    }
}
/// Cross-fade the blur with the capsule's own CSS fade — otherwise the
/// glass outlives the capsule and ghosts on screen during close.
pub fn set_opacity(opacity: f32) {
    let guard = BACKDROP.lock().unwrap();
    if let Some(b) = guard.as_ref() {
        let _ = b.sprite.SetOpacity(opacity.clamp(0.0, 1.0));
    }
}
