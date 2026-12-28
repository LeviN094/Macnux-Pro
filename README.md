# Aether Shell (Phase 0)

Spatial Hybrid Desktop Shell for **Windows 10 (1903/22H2+)** & **Windows 11** written in Pure Rust.

## Workspace Crates
- `crates/win32-platform`: Win10/Win11 capability detection, `PerMonitorV2` DPI, `EnumDisplayMonitors`, `EnumWindows` real-app filtering, `DWMWA_EXTENDED_FRAME_BOUNDS`, DWM Cloaking, `Shell_TrayWnd` / `SHAppBarMessage`, and RAII `DwmRegisterThumbnail`.
- `crates/wm-core`: Platform-agnostic Per-Monitor Workspace state machine (Dynamic N+1 & Pinned Workspaces, window routing).
- `crates/watchdog`: Standalone crash-safe watchdog (`aether-watchdog.exe`) that waits on the parent process handle and guarantees uncloaking all managed `HWND`s + restoring the native Windows Taskbar on exit or crash.
- `crates/shell-ui`: Phase 0 `Iced` (`wgpu` DX12/DX11) frameless translucent **Top Slim Bar** PoC with live Workspace Pills & real Windows 10/11 window discovery.

## Build & Run
```powershell
cargo test --workspace
cargo run -p shell-ui
```
