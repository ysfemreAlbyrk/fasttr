# fastt — shaped blur state (continuation notes)

## Architecture (re-architected, user testing now)
- Blur = Windows.UI.Composition HostBackdropBrush sprite + rounded-rect geometric clip (winfx.rs)
- accent state 5 + DWMWA_USE_HOSTBACKDROPBRUSH; ICompositorDesktopInterop via windows_core::interface_decl! uuid 29e691fa-...
- KEY: window NEVER resizes — fixed per mode (mini 300x110, full 720x250, mode_window_size() in main.rs). Capsule grows inside freely; blur sprite tracks per-frame via cmd_overlay_resize (x,y,capsuleWidth,capsuleHeight,radius — window coords from getBoundingClientRect)
- overlay.js pumps measureAndReport every rAF; WS_EX_TRANSPARENT click-through added; rough_shape() = first paint

## If blur still wrong
1. DPI: unclear if composition units are physical px (we multiply scale in winfx::set_shape) or DIPs. If sprite misplaced/scaled wrong, remove the multiply. At 100% display scale irrelevant.
2. Blur dying at rest: re-apply accent state 5 inside set_shape as insurance; check gradient_color nonzero needed?
3. Screenshot debugging: PowerShell CopyFromScreen bottom-center, read PNG yourself.
4. References: github.com/spectrvm1337/Haze-blur src/lib.rs (MIT), nook docs/NOTES.md.

## Ops
- taskkill //F //PID xxx before rebuild (git bash eats /F)
- app: src-tauri/target/debug/fastt.exe log: /tmp/fastt-run.log
