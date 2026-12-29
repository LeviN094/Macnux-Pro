# Macnux Pro

**Macnux Pro** is a lightweight, GPU-accelerated **macOS Tahoe × Pop!_OS COSMIC Desktop Shell & Workspace Manager** for **Windows 10 (1903/22H2+)** and **Windows 11**, written in Pure Rust.

It brings an authentic macOS Menu Bar, Dynamic Island, Liquid Glass Dock, Mission Control Exposé, Launchpad, and Pop!_OS Hybrid Auto-Tiling natively to Windows — without replacing `explorer.exe`, without DLL injection, and with crash-safe recovery via a standalone Watchdog.

---

## Key Features (v1.1.0)

### 1. macOS Top Menu Bar & Dynamic Island
- **Authentic macOS Menu Bar Glyphs:** Crisp Wi-Fi, Volume (scroll-to-adjust), Battery, Spotlight Search, Mission Control, Control Center, and Clock at any DPI (`100%`–`200%`).
- **Dynamic Island:** Real-time **Now Playing** media controls (Spotify, YouTube, Chrome, VLC via WinRT SMTC) + live CPU/RAM ambient dashboard with asymmetric Apple spring physics.
- **Native System Tray Drawer & IME Indicator:** Live EVKey / UniKey (`V ↔ E`) toggle directly on the Top Bar + Liquid Glass System Tray popover (left & right click) for background apps (Zalo, VPN, Dropbox...).
- **Refined Liquid Glass Popovers:** Native Wi-Fi scanner/connector, Calendar & Clock popover, redesigned 2×2 Control Center (dedicated Sound & System Monitor cards), Apple Menu, and Battery popover — all adapting automatically to behind-window luminance without waking the Windows Taskbar.

### 2. macOS Tahoe Liquid Glass Dock
- **256px Continuous Superellipse Squircle Icon Engine:** Built-in macOS icon theme for system apps (*Finder, Terminal, Activity Monitor, Notes, Music, Calculator, Downloads, Trash, Launchpad, Mission Control, Settings*) plus 1-click toggle to **Windows Native 256px** in Settings.
- **Custom Icon Pack Support:** Drop any custom `.png` icon (e.g., from *macosicons.com*) into `%APPDATA%\MacnuxPro\icons\` (`finder.png`, `chrome.png`, `terminal.png`, `trash.png`...) — Macnux Pro loads it automatically.
- **Daily-Driver Ergonomics:** Drag-and-drop reorder across all icons, Pin/Unpin, Bottom / Left / Right positioning with zero-flash `DeferWindowPos` work-area reflow, Fish-Eye hover magnification, directional macOS tooltips, middle-click new window, scroll-to-cycle, and multi-window right-click menu.

### 3. Mission Control, Launchpad & Pop!_OS COSMIC Auto-Tiling
- **Mission Control (`Alt + ↑` / Hot Corner):** Responsive Proportional Exposé across multiple monitors, horizontally scrollable Top Spaces Shelf (`All Spaces`, `Desktop 1/2/3`, aligned `Add Desktop`), Liquid Glass fallback cards for minimized windows, hover-reveal workspace/close controls, cross-space search, and keyboard navigation.
- **Launchpad (`Alt + A`):** Aligned 7-column app grid with right-click Pin to Dock + **Quick Actions** tab.
- **Per-Monitor Dynamic Workspaces (`Alt + 1..9` / `Alt + ←/→`):** Zero-flicker `IApplicationView::SetCloak` switching (keeps YouTube/Electron/games alive) with per-workspace focus memory.
- **COSMIC Hybrid Auto-Tiling (`Alt + T`):** Master-Stack tiling per workspace with automatic Auto-Float exclusions for compact utilities (Sticky Notes, Calculator, Settings, dialogs).
- **OS Resilience & Crash-Safe Watchdog:** Optional **Hide Windows Desktop Icons** toggle (auto-restored on exit), fullscreen game/video auto-hide, Explorer restart recovery (`TaskbarCreated`), DPI/wallpaper live reload, Single-Instance guard, and `Macnux-Pro-watchdog.exe` guaranteeing full restoration of Windows Taskbar and all windows on exit or crash.

---

## Keyboard Shortcuts

| Shortcut | Action |
|---|---|
| `Alt + ↑` / Hot Corner | Toggle **Mission Control** |
| `Alt + ↓` | Toggle **App Exposé** (Active App Windows) |
| `Alt + A` | Toggle **Launchpad (All Applications)** |
| `Alt + ,` | Open **Macnux Pro Settings** |
| `Alt + 1` .. `Alt + 9` | Switch to **Desktop 1..9** |
| `Alt + Shift + 1` .. `Alt + Shift + 9` | Move active window to **Desktop 1..9** |
| `Alt + ←` / `Alt + →` | Cycle previous / next Desktop |
| `Alt + T` | Toggle **COSMIC Auto-Tiling** on active Desktop |
| `Esc` | Close Mission Control / Launchpad / Popovers |

---

## Quick Install (Windows 10 & 11)

### Option 1: Windows Installer `.exe` (Recommended)
Download **`Macnux-Pro-Setup-v1.1.0.exe`** from [GitHub Releases](https://github.com/LeviN094/Macnux-Pro/releases), double-click, and follow **Next → Finish**.
- Installs cleanly to `%LOCALAPPDATA%\MacnuxPro` (no Administrator prompt required).
- Includes Start Menu shortcut, optional Windows Startup, Custom Icons folder, and standard Windows **Settings → Apps** uninstaller.
- *Note:* If Windows SmartScreen appears on first launch (unsigned open-source binary), click **More info → Run anyway**.

### Option 2: Portable ZIP (No Install Required)
Download **`Macnux-Pro-v1.1.0-win64.zip`** from [GitHub Releases](https://github.com/LeviN094/Macnux-Pro/releases), extract anywhere, and double-click **`Macnux-Pro.exe`**.

### Option 3: Build & Run from Source
Requires [Rust](https://rustup.rs/) (stable MSVC toolchain on Windows 10/11):

```powershell
cargo test --release --workspace
cargo build --release --workspace
.\target\release\Macnux-Pro.exe
```

---

## Workspace Architecture

- `crates/win32-platform`: Win10/Win11 capability detection, `PerMonitorV2` DPI, `IApplicationView::SetCloak`, `SHAppBarMessage` + `DeferWindowPos` work area, `256px` Superellipse Squircle & custom icon pack engine, WinRT SMTC, System Tray reader, and live blurred backdrop capture.
- `crates/wm-core`: Platform-agnostic Multi-Monitor Workspace state machine, Master-Stack Auto-Tiling engine, and TOML settings persistence (`%APPDATA%\MacnuxPro\settings.toml`).
- `crates/watchdog`: Standalone crash-safe watchdog (`Macnux-Pro-watchdog.exe`) that guarantees uncloaking all managed windows and restoring the native Windows Taskbar on exit or crash.
- `crates/shell-ui`: Unified GPU-accelerated (`Iced` + `wgpu` DX12/DX11) Desktop Shell Compositor, Top Menu Bar, Dynamic Island, Liquid Glass Dock, Mission Control, Launchpad, and macOS System Settings.

---

## Support Macnux Pro

If **Macnux Pro** improves your daily Windows workflow and you'd like to support ongoing development (v1.2 Auto-Updater, Spotlight Search, Desktop Widgets, Precision Touchpad Gestures, and more):

> **Buy Me a Coffee:** *(Link coming soon — add your Buy Me a Coffee / Ko-fi / GitHub Sponsors URL here)*

[![Buy Me A Coffee](https://img.shields.io/badge/Buy%20Me%20a%20Coffee-Support%20Macnux%20Pro-FFDD00?style=for-the-badge&logo=buy-me-a-coffee&logoColor=black)](#support-macnux-pro)

---

## License

Copyright © 2026 Macnux Pro Contributors. All rights reserved.
