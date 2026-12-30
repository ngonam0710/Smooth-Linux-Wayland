<p align="center">
  <img src="assets/smooth-pop.svg" width="136" alt="Smooth Pop Logo">
</p>

<h1 align="center">Smooth Pop</h1>

<p align="center">
  <b>Floating glass islands &amp; a dynamic pill shell for Pop!_OS COSMIC and Linux Wayland</b><br>
  <i>100% Native Rust · Zero Electron · Vblank-synced Wayland Layer-Shell · 16 Languages (EN / VI / …)</i>
</p>

---

## ✨ Features

- **Floating Glass Islands**: Live wallpaper-tinted frosted glass bar with spring physics, dock icon magnification, and drag-to-reorder islands (Apps, Dynamic Pill, CPU, Memory, Disk, Network, AI Limits, GitHub activity, Screen Time, Clock & Quick Status).
- **Dynamic Pill**: Morphs smoothly between live MPRIS2 music visualizer & controls, focus/countdown timers, one-click OTP login codes, clipboard screenshots, calendar reminders, and notifications.
- **Native COSMIC & Wayland Integration**:
  - Automatically hides **both** legacy COSMIC bars (Top `Panel` & Bottom `Dock`) on startup and restores them instantaneously on quit or crash.
  - Supports both COSMIC (`zcosmic_toplevel_info_v1` / `zcosmic_toplevel_manager_v1`) and standard wlroots Wayland compositors (`zwlr_foreign_toplevel_manager_v1` — Hyprland, Sway, Wayfire, Labwc, Niri).
- **Built-in AI Plan Monitor**: Live session & weekly usage tracking for **Google Antigravity**, **Claude / Claude Code**, **Codex**, **T3 Code**, and custom JSON endpoints.
- **Ultra-Light & Fast**: Vblank-throttled (`wl_surface::frame`) partial-damage software vector compositor (`tiny-skia` + `ab_glyph`), linking only to `libc` and `libxkbcommon`.

---

## 🐧 Linux Distro Compatibility

**Smooth Pop** uses the standard Wayland **`zwlr_layer_shell_v1`** protocol:

| Distro / OS | Desktop / Compositor | Support |
| :--- | :--- | :--- |
| **Pop!_OS 24.04 / 26.04+** | **COSMIC Desktop (Wayland)** | ✅ **Full native support** (auto-hides both Top Panel & Bottom Dock) |
| **Garuda Linux / Arch** | **Hyprland, Sway, Wayfire, COSMIC, KDE Plasma (Wayland)** | ✅ **Supported** (`zwlr_layer_shell_v1` + `zwlr_foreign_toplevel_manager_v1`) |
| **Fedora** | **Fedora COSMIC Spin, Fedora Sway, Hyprland, KDE Plasma (Wayland)** | ✅ **Supported** |
| **Ubuntu / Kubuntu** | **COSMIC, KDE Plasma (Wayland), Hyprland, Sway** | ✅ **Supported** |
| Ubuntu / Fedora *(default GNOME)* | *GNOME (Mutter) or X11-only sessions* | ❌ *Not supported by GNOME Mutter* (Mutter does not implement `zwlr_layer_shell_v1`; switch to a COSMIC, KDE Wayland, Hyprland, or Sway session) |

---

## 📦 Installation

### 1. Pop!_OS / Ubuntu / Debian (`.deb` package)
```bash
sudo dpkg -i smooth-pop_0.1.0_amd64.deb
```
*(Automatically installs `/usr/bin/smooth-pop`, desktop launcher, icons, and boot autostart).*

### 2. Universal Linux Portable Archive (Fedora, Garuda, Arch, Ubuntu)
```bash
tar -xzf smooth-pop-0.1.0-linux-x86_64.tar.gz
cd smooth-pop-0.1.0-linux-x86_64
./install.sh
```
*(Installs to `~/.local/bin/smooth-pop` without needing `sudo`).*

### 3. Garuda Linux / Arch Linux (`PKGBUILD`)
```bash
cd packaging/arch
makepkg -si
```

### 4. Build from Source (any Linux distro — recommended on older `glibc` systems)
```bash
# Ubuntu / Pop!_OS / Debian:
sudo apt install cargo rustc libxkbcommon-dev

# Fedora:
sudo dnf install cargo rust libxkbcommon-devel

# Garuda / Arch:
sudo pacman -S rust libxkbcommon

cargo build --release
./install-smooth-pop.sh
```

---

## ⌨️ CLI & Shortcuts

```bash
smooth-pop                     # Start Smooth Pop (or open Settings if already running)
smooth-pop --try               # Run alongside existing desktop panels without hiding them
smooth-pop --toggle start      # Toggle Start & App Launcher
smooth-pop --toggle home       # Toggle Home / Dynamic Pill panel
smooth-pop --toggle quick      # Toggle Quick Settings (Wi-Fi, Bluetooth, Audio, Power)
smooth-pop --toggle clips      # Toggle Clipboard History
smooth-pop --toggle switcher   # Toggle Live Window Switcher
smooth-pop --toggle settings   # Open Smooth Pop Settings
smooth-pop --quit              # Quit and immediately restore legacy panels
```

---

## 📄 License

Free and open-source software under the **GNU General Public License v3.0** ([LICENSE](LICENSE)). Based on the original [Smooth](https://github.com/fursonek/smooth) design architecture, ported natively to Linux & Wayland.
