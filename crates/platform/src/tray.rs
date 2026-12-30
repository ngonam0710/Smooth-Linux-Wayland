//! Linux background & system-tray applications:
//! 1. `org.kde.StatusNotifierWatcher` / `org.kde.StatusNotifierItem` (SNI / AppIndicator over D-Bus)
//! 2. Background running user desktop applications & input-method daemons in `/proc` without open windows.
use crate::apps::App;
use crate::image::Pixels;
use crate::Post;
use serde_json::Value;
use smooth_core::Rect;
use std::collections::{HashMap, HashSet};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Icon {
    pub hwnd: isize,
    pub uid: u32,
    pub pin_key: String,
    pub tip: String,
    pub image: Option<Arc<Pixels>>,
    pub hidden: bool,
    pub pid: u32,
    pub sni_service: String,
    pub sni_path: String,
    pub app_id: String,
}

impl Icon {
    pub fn available(&self) -> bool {
        !self.hidden && !self.of_windows() && self.image.is_some()
    }

    pub fn of_windows(&self) -> bool {
        false
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Icons(Vec<Icon>),
    Balloon {
        hwnd: isize,
        title: String,
        body: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Click {
    Left,
    Double,
    Right,
    Middle,
}

pub fn start(post: Post<Event>) {
    crate::util::thread("tray-watch", move || {
        crate::util::ensure_wayland_env();
        ensure_dbus_env();
        ensure_sni_watcher();

        let mut prev_sig = String::new();
        let mut cached_apps: Vec<App> = Vec::new();
        let mut last_apps_refresh = 0u64;
        let mut tick = 0u64;

        loop {
            if cached_apps.is_empty() || tick.saturating_sub(last_apps_refresh) >= 12 {
                cached_apps = crate::apps::installed();
                last_apps_refresh = tick;
            }
            let icons = scan_background_icons(&cached_apps);
            let sig: String = icons
                .iter()
                .map(|i| format!("{}:{}:{}:{};", i.pin_key, i.tip, i.pid, i.sni_service))
                .collect();
            if sig != prev_sig {
                prev_sig = sig;
                post(Event::Icons(icons));
            }
            tick += 1;
            std::thread::sleep(Duration::from_millis(2500));
        }
    });
}

pub fn stop() {}

pub fn click(icon: &Icon, c: Click, x: i32, y: i32, _place: Rect) {
    let icon = icon.clone();
    crate::util::thread("tray-click", move || {
        ensure_dbus_env();
        let sx = x.to_string();
        let sy = y.to_string();
        match c {
            Click::Left | Click::Double => {
                if !icon.sni_service.is_empty() {
                    let ok = busctl_call(&icon.sni_service, &icon.sni_path, "Activate", &["ii", &sx, &sy]);
                    if !ok {
                        let ok2 = busctl_call(&icon.sni_service, &icon.sni_path, "SecondaryActivate", &["ii", &sx, &sy]);
                        if !ok2 && !icon.app_id.is_empty() {
                            crate::apps::launch(&icon.app_id, false);
                        }
                    }
                } else if !icon.app_id.is_empty() {
                    crate::apps::launch(&icon.app_id, false);
                }
            }
            Click::Middle => {
                if !icon.sni_service.is_empty() {
                    let _ = busctl_call(&icon.sni_service, &icon.sni_path, "SecondaryActivate", &["ii", &sx, &sy]);
                }
            }
            Click::Right => {
                if !icon.sni_service.is_empty() {
                    let _ = busctl_call(&icon.sni_service, &icon.sni_path, "ContextMenu", &["ii", &sx, &sy]);
                }
            }
        }
    });
}

pub fn owner_pid(i: &Icon) -> u32 {
    i.pid
}

pub fn double_click_time() -> Duration {
    Duration::from_millis(400)
}

fn ensure_dbus_env() {
    if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").map_or(true, |v| v.is_empty()) {
        let bus = crate::util::runtime_dir().join("bus");
        if bus.exists() {
            std::env::set_var("DBUS_SESSION_BUS_ADDRESS", format!("unix:path={}", bus.display()));
        }
    }
}

fn ensure_sni_watcher() {
    if busctl_json(&[
        "--user",
        "--timeout=1",
        "get-property",
        "org.kde.StatusNotifierWatcher",
        "/StatusNotifierWatcher",
        "org.kde.StatusNotifierWatcher",
        "RegisteredStatusNotifierItems",
    ])
    .is_some()
    {
        return;
    }
    for (bin, args) in [
        ("/usr/bin/cosmic-applet-status-area", &["--status-notifier-watcher"][..]),
        ("/usr/lib/x86_64-linux-gnu/xapps/xapp-sn-watcher", &[][..]),
        ("/usr/libexec/xapps/xapp-sn-watcher", &[][..]),
    ] {
        if Path::new(bin).is_file() {
            if Command::new(bin)
                .args(args)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .is_ok()
            {
                std::thread::sleep(Duration::from_millis(250));
                break;
            }
        }
    }
}

fn busctl_json(args: &[&str]) -> Option<Value> {
    let mut full = vec!["--json=short"];
    full.extend_from_slice(args);
    let out = Command::new("busctl")
        .args(&full)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() || out.stdout.is_empty() {
        return None;
    }
    serde_json::from_slice(&out.stdout).ok()
}

fn busctl_call(service: &str, path: &str, method: &str, sig_and_args: &[&str]) -> bool {
    let mut args = vec![
        "--user",
        "--timeout=1",
        "-q",
        "call",
        service,
        path,
        "org.kde.StatusNotifierItem",
        method,
    ];
    args.extend_from_slice(sig_and_args);
    Command::new("busctl")
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

fn sni_prop_str(service: &str, path: &str, prop: &str) -> String {
    busctl_json(&[
        "--user",
        "--timeout=1",
        "get-property",
        service,
        path,
        "org.kde.StatusNotifierItem",
        prop,
    ])
    .and_then(|v| v.get("data")?.as_str().map(str::to_string))
    .unwrap_or_default()
}

fn sni_tooltip(service: &str, path: &str) -> String {
    // ToolTip signature is `(sa(iiay)ss)`: `[icon_name, pixmaps, title, description]`
    let Some(v) = busctl_json(&[
        "--user",
        "--timeout=1",
        "get-property",
        service,
        path,
        "org.kde.StatusNotifierItem",
        "ToolTip",
    ]) else {
        return String::new();
    };
    let Some(arr) = v.get("data").and_then(Value::as_array) else {
        return String::new();
    };
    let title = arr.get(2).and_then(Value::as_str).unwrap_or("").trim();
    let desc = arr.get(3).and_then(Value::as_str).unwrap_or("").trim();
    if !title.is_empty() {
        title.to_string()
    } else {
        desc.to_string()
    }
}

fn sni_pixmap(service: &str, path: &str) -> Option<Pixels> {
    // IconPixmap signature is `a(iiay)`: array of `[width, height, [ARGB32 network-order bytes]]`
    let v = busctl_json(&[
        "--user",
        "--timeout=1",
        "get-property",
        service,
        path,
        "org.kde.StatusNotifierItem",
        "IconPixmap",
    ])?;
    let frames = v.get("data")?.as_array()?;
    let mut best: Option<(u32, u32, &[Value])> = None;
    for f in frames {
        let arr = f.as_array()?;
        let w = arr.first()?.as_i64()? as u32;
        let h = arr.get(1)?.as_i64()? as u32;
        let bytes = arr.get(2)?.as_array()?;
        if w == 0 || h == 0 || w > 512 || h > 512 || bytes.len() < (w * h * 4) as usize {
            continue;
        }
        let replace = match best {
            None => true,
            Some((bw, _, _)) => (w <= 64 && w > bw) || (bw > 64 && w < bw),
        };
        if replace {
            best = Some((w, h, bytes));
        }
    }
    let (w, h, raw) = best?;
    let mut bgra = Vec::with_capacity((w * h * 4) as usize);
    for px in raw.chunks_exact(4).take((w * h) as usize) {
        let a = px[0].as_u64().unwrap_or(0) as u8;
        let r = px[1].as_u64().unwrap_or(0) as u8;
        let g = px[2].as_u64().unwrap_or(0) as u8;
        let b = px[3].as_u64().unwrap_or(0) as u8;
        let af = a as u16;
        bgra.push(((b as u16 * af + 127) / 255) as u8);
        bgra.push(((g as u16 * af + 127) / 255) as u8);
        bgra.push(((r as u16 * af + 127) / 255) as u8);
        bgra.push(a);
    }
    let px = Pixels { w, h, bgra };
    if w > 48 || h > 48 {
        Some(px.shrink(48, 48))
    } else {
        Some(px)
    }
}

fn dbus_owner_pid(service: &str) -> u32 {
    if let Some(rest) = service.strip_prefix("org.kde.StatusNotifierItem-") {
        if let Some(pid_s) = rest.split('-').next() {
            if let Ok(p) = pid_s.parse::<u32>() {
                return p;
            }
        }
    }
    busctl_json(&[
        "--user",
        "--timeout=1",
        "call",
        "org.freedesktop.DBus",
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
        "GetConnectionUnixProcessID",
        "s",
        service,
    ])
    .and_then(|v| v.get("data")?.as_array()?.first()?.as_u64())
    .unwrap_or(0) as u32
}

fn load_icon_from_theme_path(theme_dir: &str, icon_name: &str) -> Option<Pixels> {
    if theme_dir.is_empty() || icon_name.is_empty() {
        return None;
    }
    let p_direct = Path::new(icon_name);
    if p_direct.is_absolute() && p_direct.is_file() {
        return crate::image::load(icon_name, 48).ok();
    }
    let base = Path::new(theme_dir);
    if !base.is_dir() {
        return None;
    }
    for ext in ["png", "svg", "xpm", "ico"] {
        let cand = base.join(format!("{icon_name}.{ext}"));
        if cand.is_file() {
            if let Ok(px) = crate::image::load(&cand.to_string_lossy(), 48) {
                return Some(px);
            }
        }
    }
    for sub in ["hicolor/48x48/apps", "hicolor/32x32/apps", "hicolor/scalable/apps", "hicolor/24x24/apps", "hicolor/64x64/apps", "hicolor/128x128/apps"] {
        for ext in ["png", "svg"] {
            let cand = base.join(sub).join(format!("{icon_name}.{ext}"));
            if cand.is_file() {
                if let Ok(px) = crate::image::load(&cand.to_string_lossy(), 48) {
                    return Some(px);
                }
            }
        }
    }
    // Check 1 level of subdirectories inside temporary Electron/AppIndicator theme folders
    if let Ok(rd) = std::fs::read_dir(base) {
        for entry in rd.flatten().take(24) {
            let ep = entry.path();
            if ep.is_file() && ep.file_stem().is_some_and(|s| s.to_string_lossy() == icon_name) {
                if let Ok(px) = crate::image::load(&ep.to_string_lossy(), 48) {
                    return Some(px);
                }
            }
        }
    }
    None
}

fn monogram_badge(label: &str) -> Pixels {
    let sz = 48u32;
    let mut bgra = vec![0u8; (sz * sz * 4) as usize];
    let hash = label.bytes().fold(0x811c9dc5u32, |h, b| (h ^ b as u32).wrapping_mul(0x01000193));
    let palette: [(u8, u8, u8); 6] = [
        (0x7a, 0xa2, 0xf7),
        (0xa7, 0x8b, 0xfa),
        (0x2d, 0xd4, 0xbf),
        (0xf4, 0x72, 0xb6),
        (0xfb, 0x92, 0x3c),
        (0x4a, 0xde, 0x80),
    ];
    let (cr, cg, cb) = palette[(hash as usize) % palette.len()];
    let rad = 13.0f32;
    let half = sz as f32 * 0.5;
    for y in 0..sz {
        for x in 0..sz {
            let cx = (x as f32 + 0.5) - half;
            let cy = (y as f32 + 0.5) - half;
            let qx = cx.abs() - (half - 3.0 - rad);
            let qy = cy.abs() - (half - 3.0 - rad);
            let dist = qx.max(0.0).hypot(qy.max(0.0)) + qx.min(0.0).max(qy.min(0.0)) - rad;
            let cov = (0.5 - dist).clamp(0.0, 1.0);
            if cov > 0.0 {
                let i = ((y * sz + x) * 4) as usize;
                let a = (cov * 235.0) as u8;
                let af = a as u16;
                // Subtle center highlight dot
                let dot = (cx.hypot(cy) < 7.0) as u8;
                let (r, g, b) = if dot != 0 { (255, 255, 255) } else { (cr, cg, cb) };
                bgra[i] = ((b as u16 * af + 127) / 255) as u8;
                bgra[i + 1] = ((g as u16 * af + 127) / 255) as u8;
                bgra[i + 2] = ((r as u16 * af + 127) / 255) as u8;
                bgra[i + 3] = a;
            }
        }
    }
    Pixels { w: sz, h: sz, bgra }
}

fn discover_sni_endpoints() -> Vec<(String, String)> {
    let mut items: Vec<(String, String)> = Vec::new();
    let mut seen_services: HashSet<String> = HashSet::new();

    if let Some(v) = busctl_json(&[
        "--user",
        "--timeout=1",
        "get-property",
        "org.kde.StatusNotifierWatcher",
        "/StatusNotifierWatcher",
        "org.kde.StatusNotifierWatcher",
        "RegisteredStatusNotifierItems",
    ]) {
        if let Some(arr) = v.get("data").and_then(Value::as_array) {
            for raw in arr.iter().filter_map(Value::as_str) {
                let (svc, path) = match raw.find('/') {
                    Some(idx) if idx > 0 => (raw[..idx].to_string(), raw[idx..].to_string()),
                    _ => (raw.to_string(), "/StatusNotifierItem".to_string()),
                };
                if !svc.is_empty() && seen_services.insert(format!("{svc}{path}")) {
                    items.push((svc, path));
                }
            }
        }
    }

    if let Some(v) = busctl_json(&[
        "--user",
        "--timeout=1",
        "call",
        "org.freedesktop.DBus",
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
        "ListNames",
    ]) {
        if let Some(arr) = v.get("data").and_then(Value::as_array).and_then(|a| a.first()).and_then(Value::as_array) {
            for name in arr.iter().filter_map(Value::as_str) {
                if (name.starts_with("org.kde.StatusNotifierItem-") || name.starts_with("org.ayatana.NotificationItem"))
                    && !items.iter().any(|(s, _)| s == name)
                {
                    items.push((name.to_string(), "/StatusNotifierItem".to_string()));
                }
            }
        }
    }
    items
}

fn match_installed_app<'a>(exe_stem: &str, apps: &'a [App]) -> Option<&'a App> {
    if exe_stem.is_empty() {
        return None;
    }
    let el = exe_stem.to_ascii_lowercase();
    // Direct target basename match first
    for a in apps {
        if is_ignored_desktop_entry(&a.id) {
            continue;
        }
        let target_base = Path::new(&a.target)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(&a.target)
            .to_ascii_lowercase();
        if target_base == el || target_base.strip_suffix("-gui") == Some(el.as_str()) || el.strip_suffix("-gui") == Some(target_base.as_str()) {
            return Some(a);
        }
    }
    // Desktop ID stem match
    for a in apps {
        if is_ignored_desktop_entry(&a.id) {
            continue;
        }
        let id_stem = a.id.strip_suffix(".desktop").unwrap_or(&a.id).to_ascii_lowercase();
        let last_seg = id_stem.rsplit('.').next().unwrap_or(&id_stem);
        if id_stem == el || last_seg == el {
            return Some(a);
        }
    }
    None
}

fn is_ignored_desktop_entry(id: &str) -> bool {
    id.starts_with("com.system76.CosmicApplet")
        || id.starts_with("com.system76.CosmicPanel")
        || id.starts_with("com.system76.CosmicSettings.")
        || matches!(
            id,
            "com.system76.CosmicAppLibrary.desktop"
                | "com.system76.CosmicAppList.desktop"
                | "com.system76.CosmicInitialSetup.desktop"
                | "com.system76.CosmicLauncher.desktop"
                | "com.system76.CosmicWorkspaces.desktop"
                | "smooth-pop.desktop"
                | "smooth.desktop"
                | "io.snapcraft.SessionAgent.desktop"
                | "xdg-desktop-portal-gtk.desktop"
                | "user-dirs-update-gtk.desktop"
                | "im-config.desktop"
                | "gcr-prompter.desktop"
                | "gcr-viewer.desktop"
                | "org.freedesktop.Xwayland.desktop"
                | "crd-url-forwarder.desktop"
                | "snap-handle-link.desktop"
                | "fcitx5-wayland-launcher.desktop"
                | "org.fcitx.fcitx5-migrator.desktop"
                | "org.fcitx.fcitx5-qt5-gui-wrapper.desktop"
                | "org.fcitx.fcitx5-qt6-gui-wrapper.desktop"
        )
}

fn is_plumbing_exe(exe: &str) -> bool {
    let e = exe.to_ascii_lowercase();
    if e.starts_with("cosmic-applet")
        || e.starts_with("xdg-desktop-portal")
        || e.starts_with("xdg-document-portal")
        || e.starts_with("xdg-permission")
        || e.starts_with("gvfs")
        || e.starts_with("at-spi")
        || e.starts_with("gsd-")
        || e.starts_with("evolution-")
        || e.starts_with("tracker-")
        || e.starts_with("localsearch")
        || e.starts_with("tinysparql")
        || e.starts_with("dbus-")
        || e.starts_with("pipewire")
        || e.starts_with("language_server")
    {
        return true;
    }
    matches!(
        e.as_str(),
        "systemd"
            | "(sd-pam)"
            | "cosmic-comp"
            | "cosmic-session"
            | "cosmic-panel"
            | "cosmic-bg"
            | "cosmic-osd"
            | "cosmic-workspaces"
            | "cosmic-greeter"
            | "cosmic-launcher"
            | "cosmic-app-library"
            | "cosmic-settings-daemon"
            | "cosmic-files-applet"
            | "xapp-sn-watcher"
            | "smooth"
            | "smooth-pop"
            | "wireplumber"
            | "pulseaudio"
            | "dconf-service"
            | "gnome-keyring-daemon"
            | "ssh-agent"
            | "gpg-agent"
            | "dirmngr"
            | "gcr-ssh-agent"
            | "polkit-gnome-authentication-agent-1"
            | "polkit-agent-helper-1"
            | "goa-daemon"
            | "goa-identity-service"
            | "xwayland"
            | "bash"
            | "sh"
            | "dash"
            | "zsh"
            | "fish"
            | "sleep"
            | "cat"
            | "grep"
            | "ps"
            | "busctl"
            | "gdbus"
            | "dbus-send"
            | "git"
            | "cargo"
            | "rustc"
            | "rust-analyzer"
            | "cc"
            | "ld"
            | "node"
            | "python"
            | "python3"
            | "python3.12"
            | "python3.13"
            | "python3.14"
            | "btop"
            | "nvtop"
            | "vim"
            | "nvim"
    )
}

fn proc_exe_stem(pid: u32) -> String {
    if pid == 0 {
        return String::new();
    }
    if let Ok(link) = std::fs::read_link(format!("/proc/{pid}/exe")) {
        let s = link.to_string_lossy();
        let clean = s.strip_suffix(" (deleted)").unwrap_or(&s);
        if let Some(base) = Path::new(clean).file_name().and_then(|n| n.to_str()) {
            if !base.is_empty() {
                return base.to_string();
            }
        }
    }
    std::fs::read_to_string(format!("/proc/{pid}/comm"))
        .ok()
        .map(|s| s.trim().to_string())
        .unwrap_or_default()
}

fn scan_background_icons(apps: &[App]) -> Vec<Icon> {
    let mut out: Vec<Icon> = Vec::new();
    let mut covered_pids: HashSet<u32> = HashSet::new();
    let mut covered_keys: HashSet<String> = HashSet::new();

    // 1. Collect all StatusNotifierItem (SNI) system-tray icons over D-Bus
    for (idx, (svc, path)) in discover_sni_endpoints().into_iter().enumerate() {
        let status = sni_prop_str(&svc, &path, "Status");
        if status.eq_ignore_ascii_case("Passive") {
            continue;
        }
        let id = sni_prop_str(&svc, &path, "Id");
        let title = sni_prop_str(&svc, &path, "Title");
        let icon_name = sni_prop_str(&svc, &path, "IconName");
        let theme_path = sni_prop_str(&svc, &path, "IconThemePath");
        let pid = dbus_owner_pid(&svc);
        let exe_stem = proc_exe_stem(pid);
        let matched_app = match_installed_app(&exe_stem, apps)
            .or_else(|| match_installed_app(&id, apps));
        let app_id = matched_app.map(|a| a.id.clone()).unwrap_or_default();

        let tip = if !title.trim().is_empty() {
            title.trim().to_string()
        } else {
            let tt = sni_tooltip(&svc, &path);
            if !tt.is_empty() {
                tt
            } else if let Some(a) = matched_app {
                a.name.clone()
            } else if !id.trim().is_empty() {
                crate::apps::sender_name(id.trim())
            } else if !exe_stem.is_empty() {
                crate::apps::sender_name(&exe_stem)
            } else {
                "Tray App".into()
            }
        };

        let pin_key = if !app_id.is_empty() {
            format!("tray:{}", app_id)
        } else if !id.is_empty() {
            format!("tray:{}", id.to_ascii_lowercase())
        } else if !exe_stem.is_empty() {
            format!("tray:{}", exe_stem.to_ascii_lowercase())
        } else {
            format!("tray:{svc}")
        };

        if !covered_keys.insert(pin_key.clone()) {
            continue;
        }
        if pid > 0 {
            covered_pids.insert(pid);
        }

        let px = load_icon_from_theme_path(&theme_path, &icon_name)
            .or_else(|| (!icon_name.is_empty()).then(|| crate::apps::icon(&icon_name, 48)).flatten())
            .or_else(|| sni_pixmap(&svc, &path))
            .or_else(|| (!app_id.is_empty()).then(|| crate::apps::icon(&app_id, 48)).flatten())
            .or_else(|| (!id.is_empty()).then(|| crate::apps::icon(&id, 48)).flatten())
            .or_else(|| (!exe_stem.is_empty()).then(|| crate::apps::icon(&exe_stem, 48)).flatten())
            .unwrap_or_else(|| monogram_badge(&tip));

        out.push(Icon {
            hwnd: (idx + 1) as isize,
            uid: (idx + 1) as u32,
            pin_key,
            tip,
            image: Some(Arc::new(px)),
            hidden: false,
            pid,
            sni_service: svc,
            sni_path: path,
            app_id,
        });
    }

    // 2. Also discover background user apps running in `/proc` that have NO visible open Wayland window
    let open_wins = crate::wins::Lister.list();
    let app_pairs: Vec<(&str, &str)> = apps.iter().map(|a| (a.id.as_str(), a.target.as_str())).collect();
    let mut foreground_app_ids: HashSet<String> = HashSet::new();
    let mut foreground_stems: HashSet<String> = HashSet::new();
    for w in &open_wins {
        if !w.aumid.is_empty() {
            let low = w.aumid.to_ascii_lowercase();
            foreground_stems.insert(low.strip_suffix(".desktop").unwrap_or(&low).to_string());
            if let Some(seg) = low.strip_suffix(".desktop").unwrap_or(&low).rsplit('.').next() {
                foreground_stems.insert(seg.to_string());
            }
            if let Some(idx) = smooth_core::tasks::match_app(&w.aumid, &w.exe, &app_pairs) {
                foreground_app_ids.insert(apps[idx].id.clone());
            } else if let Some(mid) = crate::apps::match_window(&w.aumid, &w.title) {
                foreground_app_ids.insert(mid);
            }
        }
    }

    let my_uid = unsafe { libc::getuid() };
    let my_pid = std::process::id();
    let mut proc_candidates: HashMap<String, (u32, String, String)> = HashMap::new(); // pin_key -> (lowest_pid, tip, app_id_or_icon)

    if let Ok(rd) = std::fs::read_dir("/proc") {
        for entry in rd.flatten() {
            let fname = entry.file_name();
            let Some(pid) = fname.to_str().and_then(|s| s.parse::<u32>().ok()) else {
                continue;
            };
            if pid <= 1 || pid == my_pid || covered_pids.contains(&pid) {
                continue;
            }
            let Ok(meta) = entry.metadata() else { continue };
            if meta.uid() != my_uid {
                continue;
            }
            let stem = proc_exe_stem(pid);
            if stem.is_empty() || is_plumbing_exe(&stem) {
                continue;
            }
            let stem_low = stem.to_ascii_lowercase();
            if foreground_stems.contains(&stem_low) {
                continue;
            }

            // Match either a known background daemon/IME or an installed `.desktop` application
            let found: Option<(String, String, String)> = match stem_low.as_str() {
                "fcitx5" => Some(("tray:org.fcitx.Fcitx5.desktop".into(), "Fcitx 5".into(), "org.fcitx.Fcitx5.desktop".into())),
                "ibus-daemon" | "ibus-ui-gtk3" => Some(("tray:ibus".into(), "IBus Input Method".into(), "input-keyboard".into())),
                "velokey" | "velokey-gui" => Some(("tray:velokey-gui.desktop".into(), "VeloKey".into(), "velokey-gui.desktop".into())),
                "chrome-remote-desktop-host" => Some((
                    "tray:com.google.ChromeRemoteDesktop.desktop".into(),
                    "Chrome Remote Desktop".into(),
                    "com.google.ChromeRemoteDesktop.desktop".into(),
                )),
                _ => match_installed_app(&stem, apps).and_then(|a| {
                    if foreground_app_ids.contains(&a.id) {
                        return None;
                    }
                    let id_low = a.id.strip_suffix(".desktop").unwrap_or(&a.id).to_ascii_lowercase();
                    let last = id_low.rsplit('.').next().unwrap_or(&id_low);
                    if foreground_stems.contains(&id_low) || foreground_stems.contains(last) {
                        return None;
                    }
                    Some((format!("tray:{}", a.id), a.name.clone(), a.id.clone()))
                }),
            };

            if let Some((pin_key, tip, app_id)) = found {
                if covered_keys.contains(&pin_key) {
                    continue;
                }
                proc_candidates
                    .entry(pin_key)
                    .and_modify(|cur| {
                        if pid < cur.0 {
                            cur.0 = pid;
                        }
                    })
                    .or_insert((pid, tip, app_id));
            }
        }
    }

    let mut extra: Vec<(String, u32, String, String)> = proc_candidates
        .into_iter()
        .map(|(k, (pid, tip, app_id))| (k, pid, tip, app_id))
        .collect();
    extra.sort_by(|a, b| a.2.to_lowercase().cmp(&b.2.to_lowercase()));

    for (pin_key, pid, tip, app_id) in extra {
        if !covered_keys.insert(pin_key.clone()) {
            continue;
        }
        let idx = out.len() + 1;
        let px = crate::apps::icon(&app_id, 48).unwrap_or_else(|| monogram_badge(&tip));
        let launch_id = if app_id.ends_with(".desktop") { app_id } else { String::new() };
        out.push(Icon {
            hwnd: idx as isize,
            uid: idx as u32,
            pin_key,
            tip,
            image: Some(Arc::new(px)),
            hidden: false,
            pid,
            sni_service: String::new(),
            sni_path: String::new(),
            app_id: launch_id,
        });
    }

    out
}

#[allow(dead_code)]
fn _unused_pathbuf(_: PathBuf) {}
