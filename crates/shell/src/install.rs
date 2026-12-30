//! Linux `~/.local/bin/smooth-pop` installation, `.desktop` app launcher, custom multi-size icon installer, XDG autostart, and Claude Code statusline integration.
use smooth_platform::apps::{smooth_pop_icon, SMOOTH_POP_SVG};
use smooth_platform::image::save_png;
use smooth_platform::util::{config_root, data_dir, home_dir};
use std::io::Read;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn bin_path() -> PathBuf {
    home_dir().join(".local/bin/smooth-pop")
}

fn legacy_bin_path() -> PathBuf {
    home_dir().join(".local/bin/smooth")
}

fn desktop_entry_path() -> PathBuf {
    home_dir().join(".local/share/applications/smooth-pop.desktop")
}

fn legacy_desktop_entry_path() -> PathBuf {
    home_dir().join(".local/share/applications/smooth.desktop")
}

fn autostart_path() -> PathBuf {
    config_root().join("autostart/smooth-pop.desktop")
}

fn legacy_autostart_path() -> PathBuf {
    config_root().join("autostart/smooth.desktop")
}

fn system_autostart_path() -> PathBuf {
    PathBuf::from("/etc/xdg/autostart/smooth-pop.desktop")
}

pub fn autostart_desktop_content(exe: &str) -> String {
    format!(
        "[Desktop Entry]\n\
Type=Application\n\
Version=1.0\n\
Name=Smooth Pop\n\
Comment=Start Smooth Pop desktop shell on login and hide legacy panels\n\
Comment[vi]=Tự khởi động Smooth Pop khi mở máy và ẩn hai thanh dock cũ\n\
Exec={exe}\n\
Icon=smooth-pop\n\
Terminal=false\n\
Categories=System;Utility;DesktopSettings;\n\
StartupNotify=false\n\
X-GNOME-Autostart-enabled=true\n\
X-COSMIC-Autostart-enabled=true\n\
Hidden=false\n"
    )
}

pub fn desktop_content(exe: &str, args: &str, icon_ref: &str) -> String {
    let cmd = if args.is_empty() { exe.to_string() } else { format!("{exe} {args}") };
    format!(
        "[Desktop Entry]\n\
Type=Application\n\
Version=1.0\n\
Name=Smooth Pop\n\
GenericName=Desktop Shell & Dynamic Pill\n\
Comment=Floating glass islands and dynamic pill shell for Pop!_OS & Linux Wayland\n\
Comment[vi]=Thanh đảo kính nổi và nút trung tâm thông minh cho Pop!_OS & Linux Wayland\n\
Exec={cmd}\n\
TryExec={exe}\n\
Icon={icon_ref}\n\
Terminal=false\n\
Categories=System;Utility;DesktopSettings;\n\
Keywords=smooth;pop;cosmic;taskbar;dock;panel;pill;launcher;wayland;\n\
StartupNotify=false\n\
StartupWMClass=smooth-pop\n\
Actions=TryMode;Settings;Quit;\n\
\n\
[Desktop Action TryMode]\n\
Name=Run Alongside COSMIC Panel (--try)\n\
Name[vi]=Chạy song song với COSMIC Panel (--try)\n\
Exec={exe} --try\n\
\n\
[Desktop Action Settings]\n\
Name=Smooth Pop Settings\n\
Name[vi]=Cài đặt Smooth Pop\n\
Exec={exe} --toggle settings\n\
\n\
[Desktop Action Quit]\n\
Name=Quit Smooth Pop\n\
Name[vi]=Thoát Smooth Pop\n\
Exec={exe} --quit\n"
    )
}

/// Export `smooth-pop.svg` and crisp multi-resolution PNG icons (`48`..`512`) under `<icons_root>/hicolor/`.
pub fn export_icons(icons_root: &Path) -> Result<PathBuf, String> {
    let scalable_dir = icons_root.join("hicolor/scalable/apps");
    std::fs::create_dir_all(&scalable_dir).map_err(|e| e.to_string())?;
    let svg_path = scalable_dir.join("smooth-pop.svg");
    std::fs::write(&svg_path, SMOOTH_POP_SVG).map_err(|e| e.to_string())?;

    let mut png_256 = svg_path.clone();
    for sz in [48u32, 64, 128, 256, 512] {
        if let Some(px) = smooth_pop_icon(sz) {
            let dir = icons_root.join(format!("hicolor/{sz}x{sz}/apps"));
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            let out = dir.join("smooth-pop.png");
            save_png(&out, &px)?;
            if sz == 256 {
                png_256 = out;
            }
        }
    }
    Ok(png_256)
}

fn copy_executable(src: &Path, dst: &Path) -> Result<(), String> {
    if let Some(parent) = dst.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    if src != dst {
        let tmp = dst.with_extension("new");
        std::fs::copy(src, &tmp).map_err(|e| e.to_string())?;
        let mut perm = std::fs::metadata(&tmp).map_err(|e| e.to_string())?.permissions();
        perm.set_mode(0o755);
        std::fs::set_permissions(&tmp, perm).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, dst).map_err(|e| e.to_string())?;
    }
    Ok(())
}

pub fn install() -> Result<(), String> {
    let current = std::env::current_exe().map_err(|e| e.to_string())?;
    let dst = bin_path();
    copy_executable(&current, &dst)?;
    // Keep `smooth` alias updated as well so existing shortcuts/scripts continue to work
    let _ = copy_executable(&current, &legacy_bin_path());

    let icons_root = home_dir().join(".local/share/icons");
    let _ = export_icons(&icons_root)?;

    let desk = desktop_entry_path();
    if let Some(parent) = desk.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let _ = std::fs::remove_file(legacy_desktop_entry_path());

    let exe_str = dst.to_string_lossy();
    std::fs::write(&desk, desktop_content(&exe_str, "", "smooth-pop")).map_err(|e| e.to_string())?;

    // Enable boot autostart out of the box and ensure `replace_taskbar = true` so both top & bottom COSMIC docks hide on startup!
    set_autostart(true)?;
    let _ = std::fs::create_dir_all(data_dir());
    let cfg_path = data_dir().join("config.toml");
    let mut cfg = smooth_core::config::Config::load(&cfg_path);
    if !cfg.general.replace_taskbar {
        cfg.general.replace_taskbar = true;
        let _ = cfg.save(&cfg_path);
    }

    // Refresh desktop & icon caches quietly if tools exist
    let _ = Command::new("gtk-update-icon-cache")
        .args(["-f", "-t"])
        .arg(icons_root.join("hicolor"))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    if let Some(apps_dir) = desk.parent() {
        let _ = Command::new("update-desktop-database")
            .arg(apps_dir)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }

    println!("Installed Smooth Pop to {}", dst.display());
    println!("Icons installed under {}/hicolor", icons_root.display());
    println!("Application launcher written to {}", desk.display());
    Ok(())
}

pub fn uninstall() -> Result<(), String> {
    let _ = crate::guard::send_ipc("quit");
    smooth_platform::taskbar::restore();
    let _ = claude_undo();
    let _ = std::fs::remove_file(autostart_path());
    let _ = std::fs::remove_file(legacy_autostart_path());
    let _ = std::fs::remove_file(desktop_entry_path());
    let _ = std::fs::remove_file(legacy_desktop_entry_path());
    let _ = std::fs::remove_file(bin_path());
    let _ = std::fs::remove_file(legacy_bin_path());
    let icons_root = home_dir().join(".local/share/icons/hicolor");
    let _ = std::fs::remove_file(icons_root.join("scalable/apps/smooth-pop.svg"));
    for sz in [48u32, 64, 128, 256, 512] {
        let _ = std::fs::remove_file(icons_root.join(format!("{sz}x{sz}/apps/smooth-pop.png")));
    }
    println!("Uninstalled Smooth Pop.");
    Ok(())
}

fn is_autostart_enabled_file(p: &Path) -> Option<bool> {
    let text = std::fs::read_to_string(p).ok()?;
    for raw in text.lines() {
        let line = raw.trim();
        if let Some((k, v)) = line.split_once('=') {
            let (k, v) = (k.trim(), v.trim());
            if k == "Hidden" && v.eq_ignore_ascii_case("true") {
                return Some(false);
            }
            if (k == "X-GNOME-Autostart-enabled" || k == "X-COSMIC-Autostart-enabled")
                && v.eq_ignore_ascii_case("false")
            {
                return Some(false);
            }
        }
    }
    Some(true)
}

pub fn autostart() -> bool {
    if let Some(enabled) = is_autostart_enabled_file(&autostart_path()) {
        return enabled;
    }
    if let Some(enabled) = is_autostart_enabled_file(&legacy_autostart_path()) {
        return enabled;
    }
    is_autostart_enabled_file(&system_autostart_path()).unwrap_or(false)
}

pub fn set_autostart(on: bool) -> Result<(), String> {
    let p = autostart_path();
    let _ = std::fs::remove_file(legacy_autostart_path());
    if on {
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let exe = if bin_path().is_file() {
            bin_path()
        } else if Path::new("/usr/bin/smooth-pop").is_file() {
            PathBuf::from("/usr/bin/smooth-pop")
        } else {
            std::env::current_exe().map_err(|e| e.to_string())?
        };
        std::fs::write(&p, autostart_desktop_content(&exe.to_string_lossy())).map_err(|e| e.to_string())?;
    } else if system_autostart_path().is_file() {
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let disabled = "[Desktop Entry]\nType=Application\nName=Smooth Pop\nHidden=true\nX-GNOME-Autostart-enabled=false\nX-COSMIC-Autostart-enabled=false\n";
        std::fs::write(&p, disabled).map_err(|e| e.to_string())?;
    } else if p.exists() {
        std::fs::remove_file(&p).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn claude_settings_path() -> PathBuf {
    home_dir().join(".claude/settings.json")
}

pub fn claude_ready() -> bool {
    std::fs::read_to_string(claude_settings_path())
        .ok()
        .is_some_and(|s| s.contains("--claude-statusline"))
}

pub fn claude_setup() -> Result<(), String> {
    let p = claude_settings_path();
    if let Some(parent) = p.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let mut root: serde_json::Value = std::fs::read_to_string(&p)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_else(|| serde_json::json!({}));
    let exe = if bin_path().is_file() {
        bin_path()
    } else {
        std::env::current_exe().map_err(|e| e.to_string())?
    };
    let cmd = format!("'{}' --claude-statusline", exe.display());
    if let Some(obj) = root.as_object_mut() {
        obj.insert(
            "statusLine".into(),
            serde_json::json!({ "type": "command", "command": cmd }),
        );
    }
    let pretty = serde_json::to_string_pretty(&root).map_err(|e| e.to_string())?;
    smooth_core::store::write_atomic(&p, pretty.as_bytes()).map_err(|e| e.to_string())
}

pub fn claude_undo() -> Result<(), String> {
    let p = claude_settings_path();
    let Ok(text) = std::fs::read_to_string(&p) else { return Ok(()) };
    let Ok(mut root) = serde_json::from_str::<serde_json::Value>(&text) else { return Ok(()) };
    if let Some(obj) = root.as_object_mut() {
        if obj
            .get("statusLine")
            .and_then(|v| v.get("command"))
            .and_then(|c| c.as_str())
            .is_some_and(|c| c.contains("--claude-statusline"))
        {
            obj.remove("statusLine");
            let pretty = serde_json::to_string_pretty(&root).map_err(|e| e.to_string())?;
            smooth_core::store::write_atomic(&p, pretty.as_bytes()).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

pub fn claude_line() {
    let mut input = String::new();
    let _ = std::io::stdin().read_to_string(&mut input);
    if !input.trim().is_empty() {
        let _ = std::fs::create_dir_all(data_dir());
        let _ = smooth_core::store::write_atomic(&crate::jobs::claude_file(), input.as_bytes());
    }
}
