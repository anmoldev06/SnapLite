<div align="center">

  <img src="assets/logo.png" alt="SnapLite Logo" width="140" />

  # SnapLite

  **Ultra-Lightweight Native Windows Screenshot & Annotation Tool in Rust**  
  *0% idle CPU, <10 MB idle RAM, ~850 KB single portable executable — zero Electron, zero .NET, zero telemetry.*

  [![Platform](https://img.shields.io/badge/Platform-Windows%2010%20%7C%2011-black?style=for-the-badge&logo=windows)](https://github.com/anmoldev06/SnapLite)
  [![Language](https://img.shields.io/badge/Rust-Native%20Win32-orange?style=for-the-badge&logo=rust)](https://www.rust-lang.org/)
  [![Release](https://img.shields.io/badge/Release-v0.1.0-0070F3?style=for-the-badge)](https://github.com/anmoldev06/SnapLite/releases)
  [![License](https://img.shields.io/badge/License-MIT-10B981?style=for-the-badge)](LICENSE)

  <br />

  [**Download Latest Release**](https://github.com/anmoldev06/SnapLite/releases) • [**Features**](#-features) • [**Quick Start**](#-quick-start) • [**Shortcuts**](#-controls--shortcuts) • [**Architecture**](#-architecture--tech-stack)

</div>

---

## ⚡ Overview

**SnapLite** is a native Windows 10/11 screenshot, annotation, and color-picker utility built from the ground up in Rust for extreme speed and minimal memory footprint. Pressing `PrintScreen` freezes the screen instantly with a crisp, high-DPI overlay inspired by Lightshot's workflow—without cloud bloat, background services, or runtime dependencies.

When idle in the system tray, SnapLite blocks on Win32 `GetMessageW` at **0% CPU** and frees all screen-sized pixel buffers the moment you copy, save, or press `Escape`.

---

## ✨ Features

- **⚡ Instant & Ultra-Light**: Single portable static-CRT `.exe` (~850 KB), ~0% idle CPU, <10 MB idle RAM.
- **🖥️ Multi-Monitor & High-DPI**: Per-Monitor V2 DPI awareness across all connected displays.
- **🎯 Smart Capture Modes**: Region (`PrintScreen`), Fullscreen (`Ctrl+PrintScreen`), and Active Window (`Alt+PrintScreen`).
- **✏️ Full Annotation Suite**: Arrow, Line, Rectangle, Filled Rectangle, Circle, Filled Circle, Freehand Pen, Highlighter, ClearType Text, Number Markers, and adjustable Box Blur.
- **🎨 Smart Color Picker**: Right-click anywhere in capture mode to copy pixel HEX (`#4A8BFF`) / RGB (`RGB(74,139,255)`) directly to clipboard and exit cleanly.
- **📋 Instant Clipboard & Async Save**: `Ctrl+C` copies `CF_DIB` directly to clipboard; `Enter` copies & auto-saves; `Ctrl+S` / `Ctrl+Shift+S` saves PNG, JPG, or WEBP asynchronously on a background thread.
- **✨ Clean Light UI**: Minimal white floating toolbar with procedural vector icons and portable `snaplite.ini` settings.
- **🔒 100% Private**: Zero telemetry, zero analytics, zero ads, zero internet access.

---

## 🚀 Quick Start

1. **Download** `SnapLite-Setup-v0.1.0.exe` from the [Latest Release](https://github.com/anmoldev06/SnapLite/releases).
2. **Install** and launch SnapLite (per-user installer with optional Windows Startup & Desktop shortcut).
3. **Press `PrintScreen`** to freeze the screen, drag to select a region, annotate, and press `Enter` or `Ctrl+C` to copy/save.

---

## 🎮 Controls & Shortcuts

| Shortcut / Action | Function |
|---|---|
| `PrintScreen` | Start region capture (click a window to snap, or drag) |
| `Ctrl + PrintScreen` | Capture entire virtual desktop |
| `Alt + PrintScreen` | Capture active window's monitor & pre-select window |
| `Right-Click` | Smart Color Picker — copies HEX (or `Shift+Right-Click` for HEX + RGB) and closes |
| `Enter` | Copy selection + annotations to clipboard and auto-save to `Pictures` |
| `Ctrl + C` | Copy selection + annotations to clipboard (`CF_DIB`) and close |
| `Ctrl + S` | Quick Save asynchronously to `Pictures` (`SnapLite_YYYYMMDD_HHMMSS.png`) |
| `Ctrl + Shift + S` | Native Save As dialog (PNG / JPG / WEBP) |
| `Ctrl + Shift + C` | Copy saved file path to clipboard |
| `Ctrl + Z` / `Ctrl + Y` | Undo / Redo (`O(1)` arena, zero bitmap copies) |
| `A` `L` `R` `F` `C` `O` | Arrow, Line, Rect, Filled Rect, Circle, Filled Circle |
| `P` `H` `T` `N` `B` `K` `V` | Pen, Highlight, Text, Number Marker, Blur, Eyedropper, Select |
| `Scroll` / `[` `]` (in Blur) | Adjust Blur strength (`4`–`24`) |
| `Esc` | Cancel & free all capture buffers |

---

## 🛠️ Architecture & Tech Stack

```text
SnapLite/
├── .cargo/config.toml   # Static CRT (+crt-static) for single-file portability
├── Cargo.toml           # Release LTO, panic=abort, strip=true
├── installer/
│   └── SnapLite.iss     # Inno Setup 6 Windows installer script
└── src/
    ├── main.rs          # EventLoop (ControlFlow::Wait), overlay lifecycle, input
    ├── capture.rs       # Win32 BitBlt, virtual/monitor bounds, DIBSection surface
    ├── annotations.rs   # O(1) undo/redo arena, SDF rasterizer, ClearType GDI text, box blur
    ├── clipboard.rs     # Zero-copy GlobalAlloc CF_DIB & CF_UNICODETEXT
    ├── storage.rs       # Background thread PNG/JPG/WEBP encoding + GetSaveFileNameW
    ├── ui.rs            # Dark/Light palette, floating toolbar, procedural vector icons
    ├── tray.rs          # Dedicated GetMessageW thread for Shell_NotifyIconW & RegisterHotKey
    └── config.rs        # Portable snaplite.ini parser/writer
```

- **Language**: Rust (2021 edition)
- **Windowing & Input**: `winit` (0.30) + native `windows` (0.58) Win32 APIs
- **Rendering**: Top-down 32-bit BGRA `CreateDIBSection` + `BitBlt` (zero GPU context overhead)
- **Image Encoding**: `image` crate (`png`, `jpeg`, `webp`)

---

## 💻 Building From Source

### Prerequisites
- Rust toolchain (`rustc` / `cargo` 1.75+) on Windows 10 or 11 (MSVC target)

### Commands
```powershell
git clone https://github.com/anmoldev06/SnapLite.git
cd SnapLite
cargo test
cargo build --release
.\target\release\snaplite.exe
```

---

## 📄 License

Licensed under the [MIT License](LICENSE).
