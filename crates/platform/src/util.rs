//! Linux / Pop!_OS / COSMIC environment utilities: paths, time, theme, monitors, session actions, SHA-256.
use chrono::{Local, Offset, TimeZone, Utc};
use std::ffi::CStr;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock};

pub fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp"))
}

pub fn runtime_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("XDG_RUNTIME_DIR").filter(|s| !s.is_empty()) {
        return PathBuf::from(d);
    }
    let uid = unsafe { libc::getuid() };
    let p = PathBuf::from(format!("/run/user/{uid}"));
    if p.exists() {
        p
    } else {
        std::env::temp_dir()
    }
}

/// Guarantee `XDG_RUNTIME_DIR` and `WAYLAND_DISPLAY` are populated before connecting to Wayland.
pub fn ensure_wayland_env() {
    if std::env::var_os("XDG_RUNTIME_DIR").map_or(true, |v| v.is_empty()) {
        let rt = runtime_dir();
        std::env::set_var("XDG_RUNTIME_DIR", &rt);
    }
    if std::env::var_os("WAYLAND_DISPLAY").map_or(true, |v| v.is_empty()) {
        let rt = runtime_dir();
        for cand in ["wayland-1", "wayland-0"] {
            if rt.join(cand).exists() {
                std::env::set_var("WAYLAND_DISPLAY", cand);
                break;
            }
        }
    }
}

pub fn data_dir() -> PathBuf {
    if let Some(p) = std::env::var_os("SMOOTH_HOME").filter(|p| !p.is_empty()) {
        return PathBuf::from(p);
    }
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir().join(".local/share"))
        .join("smooth")
}

pub fn config_root() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir().join(".config"))
}

pub fn now() -> i64 {
    Utc::now().timestamp()
}

pub fn to_local(utc: i64) -> i64 {
    let dt = Utc.timestamp_opt(utc, 0).single().unwrap_or_else(Utc::now);
    let local = dt.with_timezone(&Local);
    utc + local.offset().fix().local_minus_utc() as i64
}

pub fn local_now() -> i64 {
    to_local(now())
}

pub fn short_path(p: &Path) -> String {
    let s = p.to_string_lossy();
    let home = home_dir().to_string_lossy().into_owned();
    if !home.is_empty() && s.starts_with(&home) {
        format!("~{}", &s[home.len()..])
    } else {
        s.into_owned()
    }
}

pub fn decimal_comma() -> bool {
    let loc = std::env::var("LC_NUMERIC")
        .or_else(|_| std::env::var("LANG"))
        .unwrap_or_default()
        .to_lowercase();
    ["vi", "de", "fr", "es", "it", "pl", "pt", "cs", "hu", "tr", "ru"]
        .iter()
        .any(|p| loc.starts_with(p))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SystemLook {
    pub dark: bool,
    pub transparency: bool,
    pub animations: bool,
    pub h24: bool,
    pub language: &'static str,
    pub accent: Option<u32>,
}

pub fn typed_languages() -> Vec<String> {
    let lang = std::env::var("LANG").unwrap_or_else(|_| "en_US.UTF-8".into());
    vec![lang.split('.').next().unwrap_or("en_US").replace('_', "-")]
}

fn read_cosmic_dark() -> Option<bool> {
    let p = config_root().join("cosmic/com.system76.CosmicTheme.Mode/v1/is_dark");
    let s = std::fs::read_to_string(p).ok()?;
    Some(!s.trim().eq_ignore_ascii_case("false"))
}

fn read_cosmic_accent(dark: bool) -> Option<u32> {
    let folder = if dark { "com.system76.CosmicTheme.Dark" } else { "com.system76.CosmicTheme.Light" };
    let p = config_root().join(format!("cosmic/{folder}/v1/accent"));
    let s = std::fs::read_to_string(p).ok()?;
    // COSMIC stores RON floats like `(red: 0.38, green: 0.75, blue: 0.88, ...)`
    let grab = |key: &str| -> Option<f32> {
        let rest = s.split(key).nth(1)?;
        let colon = rest.split(':').nth(1)?;
        let num: String = colon
            .trim()
            .chars()
            .take_while(|c| c.is_ascii_digit() || *c == '.' || *c == '-')
            .collect();
        num.parse().ok()
    };
    let (r, g, b) = (grab("red")?, grab("green")?, grab("blue")?);
    let qb = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
    Some((qb(r) << 16) | (qb(g) << 8) | qb(b))
}

pub fn system_look() -> SystemLook {
    let lang_env = std::env::var("LANGUAGE")
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(|| std::env::var("LC_MESSAGES").ok().filter(|s| !s.is_empty()))
        .or_else(|| std::env::var("LANG").ok())
        .unwrap_or_else(|| "en_US".into());
    let clean_tag = lang_env
        .split(':')
        .next()
        .unwrap_or("en")
        .split('.')
        .next()
        .unwrap_or("en")
        .replace('_', "-");
    let dark = read_cosmic_dark().unwrap_or_else(|| {
        Command::new("gsettings")
            .args(["get", "org.gnome.desktop.interface", "color-scheme"])
            .output()
            .ok()
            .map(|o| !String::from_utf8_lossy(&o.stdout).contains("prefer-light"))
            .unwrap_or(true)
    });
    let accent = read_cosmic_accent(dark);
    SystemLook {
        dark,
        transparency: true,
        animations: true,
        h24: true,
        language: smooth_core::i18n::detect(&clean_tag),
        accent,
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Monitor {
    pub id: isize,
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub scale: f32,
    pub primary: bool,
}

static LIVE_MONITORS: OnceLock<Mutex<Vec<Monitor>>> = OnceLock::new();

pub fn set_live_monitors(list: Vec<Monitor>) {
    if let Ok(mut m) = LIVE_MONITORS.get_or_init(|| Mutex::new(Vec::new())).lock() {
        *m = list;
    }
}

pub fn monitors() -> Vec<Monitor> {
    if let Some(lock) = LIVE_MONITORS.get() {
        if let Ok(m) = lock.lock() {
            if !m.is_empty() {
                return m.clone();
            }
        }
    }
    if let Some(parsed) = parse_cosmic_randr() {
        if !parsed.is_empty() {
            return parsed;
        }
    }
    // Fallback to DRM sysfs mode inspection or standard 1920x1080
    if let Ok(entries) = std::fs::read_dir("/sys/class/drm") {
        let mut out = Vec::new();
        for e in entries.flatten() {
            let p = e.path();
            if std::fs::read_to_string(p.join("status")).ok().is_some_and(|s| s.trim() == "connected") {
                if let Ok(modes) = std::fs::read_to_string(p.join("modes")) {
                    if let Some(first) = modes.lines().next() {
                        if let Some((w, h)) = first.split_once('x') {
                            if let (Ok(w), Ok(h)) = (w.parse::<i32>(), h.parse::<i32>()) {
                                let id = (out.len() + 1) as isize;
                                let name = e.file_name().to_string_lossy().into_owned();
                                out.push(Monitor { id, name, x: 0, y: 0, w, h, scale: 1.0, primary: id == 1 });
                            }
                        }
                    }
                }
            }
        }
        if !out.is_empty() {
            return out;
        }
    }
    vec![Monitor { id: 1, name: "eDP-1".into(), x: 0, y: 0, w: 1920, h: 1080, scale: 1.0, primary: true }]
}

fn parse_cosmic_randr() -> Option<Vec<Monitor>> {
    ensure_wayland_env();
    let out = Command::new("cosmic-randr").arg("list").output().ok()?;
    if !out.status.success() {
        return None;
    }
    // Strip ANSI escape sequences
    let raw = String::from_utf8_lossy(&out.stdout);
    let mut clean = String::with_capacity(raw.len());
    let mut in_esc = false;
    for ch in raw.chars() {
        if ch == '\x1b' {
            in_esc = true;
        } else if in_esc {
            if ch.is_ascii_alphabetic() {
                in_esc = false;
            }
        } else {
            clean.push(ch);
        }
    }
    let mut monitors = Vec::new();
    let mut cur: Option<Monitor> = None;
    for line in clean.lines() {
        let trimmed = line.trim();
        if !line.starts_with(' ') && !line.starts_with('\t') && !trimmed.is_empty() {
            if let Some(m) = cur.take() {
                if m.w > 0 && m.h > 0 {
                    monitors.push(m);
                }
            }
            let name = trimmed.split_whitespace().next().unwrap_or("Output").to_string();
            let id = (monitors.len() + 1) as isize;
            cur = Some(Monitor { id, name, x: 0, y: 0, w: 1920, h: 1080, scale: 1.0, primary: id == 1 });
        } else if let Some(m) = cur.as_mut() {
            if let Some(rest) = trimmed.strip_prefix("Scale:") {
                if let Ok(sc) = rest.trim().parse::<f32>() {
                    m.scale = sc.clamp(0.5, 4.0);
                }
            } else if let Some(rest) = trimmed.strip_prefix("Position:") {
                let mut parts = rest.trim().split(',');
                if let (Some(x), Some(y)) = (parts.next(), parts.next()) {
                    m.x = x.trim().parse().unwrap_or(0);
                    m.y = y.trim().parse().unwrap_or(0);
                }
            } else if trimmed.contains("(current)") || trimmed.starts_with("Physical:") {
                for tok in trimmed.split_whitespace() {
                    if let Some((w, h)) = tok.split_once('x') {
                        if let (Ok(pw), Ok(ph)) = (w.parse::<i32>(), h.trim_end_matches(',').parse::<i32>()) {
                            if pw >= 320 && ph >= 240 {
                                m.w = pw;
                                m.h = ph;
                                break;
                            }
                        }
                    }
                }
            }
        }
    }
    if let Some(m) = cur.take() {
        if m.w > 0 && m.h > 0 {
            monitors.push(m);
        }
    }
    Some(monitors)
}

pub fn monitor_at(x: i32, y: i32) -> isize {
    let ms = monitors();
    ms.iter()
        .find(|m| x >= m.x && x < m.x + m.w && y >= m.y && y < m.y + m.h)
        .or_else(|| ms.first())
        .map_or(1, |m| m.id)
}

fn spawn_detached(prog: &str, args: &[&str]) -> bool {
    Command::new(prog)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .is_ok()
}

/// Open a URL, file path, or Smooth settings shortcut mapped natively onto COSMIC / KDE / GNOME / Linux tools.
pub fn open(target: &str) -> bool {
    if target == "ms-screenclip:" {
        return spawn_detached("cosmic-screenshot", &[])
            || spawn_detached("spectacle", &["-r"])
            || spawn_detached("gnome-screenshot", &["-i"])
            || spawn_detached("hyprshot", &["-m", "region"]);
    }
    if target.eq_ignore_ascii_case("taskmgr.exe") {
        return spawn_detached("cosmic-system-monitor", &[])
            || spawn_detached("plasma-systemmonitor", &[])
            || spawn_detached("gnome-system-monitor", &[])
            || spawn_detached("cosmic-term", &["-e", "btop"])
            || spawn_detached("konsole", &["-e", "btop"]);
    }
    if target.starts_with("ms-settings-connectabledevices:") {
        return spawn_detached("cosmic-settings", &["sound"])
            || spawn_detached("cosmic-settings", &[])
            || spawn_detached("systemsettings", &[])
            || spawn_detached("gnome-control-center", &[]);
    }
    if let Some(page) = target.strip_prefix("ms-settings:") {
        let cosmic_arg = match page {
            "display" | "nightlight" => Some("display"),
            "sound" => Some("sound"),
            "bluetooth" => Some("bluetooth"),
            "network" | "network-wifi" => Some("network"),
            "personalization-background" | "personalization-colors" => Some("wallpaper"),
            "powersleep" => Some("power"),
            "dateandtime" => Some("time"),
            "regionlanguage" => Some("region-language"),
            "mousetouchpad" => Some("input"),
            "easeofaccess" | "easeofaccess-keyboard" => Some("accessibility"),
            "about" => Some("about"),
            "taskbar" => Some("panel"),
            _ => None,
        };
        if let Some(sub) = cosmic_arg {
            if spawn_detached("cosmic-settings", &[sub]) {
                return true;
            }
        }
        return spawn_detached("cosmic-settings", &[])
            || spawn_detached("systemsettings", &[])
            || spawn_detached("gnome-control-center", &[]);
    }
    if target == "windowsdefender:" {
        return spawn_detached("cosmic-settings", &[])
            || spawn_detached("systemsettings", &[])
            || spawn_detached("gnome-control-center", &[]);
    }
    spawn_detached("xdg-open", &[target])
}

pub fn run(target: &str, args: &str, admin: bool) -> bool {
    let cmdline = if args.is_empty() {
        target.to_string()
    } else {
        format!("{target} {args}")
    };
    if admin {
        spawn_detached("pkexec", &["sh", "-c", &cmdline])
    } else {
        spawn_detached("sh", &["-c", &cmdline])
    }
}

pub fn edit(path: &str) -> bool {
    open(path)
}

pub fn reveal(path: &str) {
    let p = Path::new(path);
    let dir = if p.is_dir() {
        path.to_string()
    } else {
        p.parent().map(|d| d.to_string_lossy().into_owned()).unwrap_or_else(|| path.to_string())
    };
    if !spawn_detached("cosmic-files", &[&dir]) {
        let _ = spawn_detached("xdg-open", &[&dir]);
    }
}

pub fn thread(name: &str, f: impl FnOnce() + Send + 'static) {
    let _ = std::thread::Builder::new().name(name.into()).spawn(f);
}

pub fn process_path(pid: u32) -> Option<String> {
    std::fs::read_link(format!("/proc/{pid}/exe"))
        .ok()
        .map(|p| p.to_string_lossy().into_owned())
}

pub fn file_stem(path: &str) -> String {
    Path::new(path)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(path)
        .to_string()
}

pub fn idle_seconds() -> u32 {
    0
}

pub fn user_name() -> String {
    unsafe {
        let pw = libc::getpwuid(libc::getuid());
        if !pw.is_null() {
            if !(*pw).pw_gecos.is_null() {
                let gecos = CStr::from_ptr((*pw).pw_gecos).to_string_lossy();
                let full = gecos.split(',').next().unwrap_or("").trim();
                if !full.is_empty() {
                    return full.to_string();
                }
            }
            if !(*pw).pw_name.is_null() {
                let login = CStr::from_ptr((*pw).pw_name).to_string_lossy().trim().to_string();
                if !login.is_empty() {
                    return login;
                }
            }
        }
    }
    std::env::var("USER").unwrap_or_else(|_| "User".into())
}

pub mod session {
    use super::spawn_detached;

    pub fn lock() {
        let _ = spawn_detached("loginctl", &["lock-session"]);
    }
    pub fn sleep() {
        let _ = spawn_detached("systemctl", &["suspend"]);
    }
    pub fn sign_out() {
        if !spawn_detached("cosmic-osd", &["log-out"]) {
            if let Ok(user) = std::env::var("USER") {
                let _ = spawn_detached("loginctl", &["terminate-user", &user]);
            }
        }
    }
    pub fn restart() {
        if !spawn_detached("cosmic-osd", &["restart"]) {
            let _ = spawn_detached("systemctl", &["reboot"]);
        }
    }
    pub fn shut_down() {
        if !spawn_detached("cosmic-osd", &["shutdown"]) {
            let _ = spawn_detached("systemctl", &["poweroff"]);
        }
    }
}

pub fn give_back() {}

/// Pure-Rust SHA-256 digest in lowercase hex.
pub fn sha256(data: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
        0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
        0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
        0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
        0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
        0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
        0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
        0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
    ];
    let bit_len = (data.len() as u64) * 8;
    let mut msg = data.to_vec();
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());
    for chunk in msg.chunks_exact(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([chunk[i * 4], chunk[i * 4 + 1], chunk[i * 4 + 2], chunk[i * 4 + 3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh.wrapping_add(s1).wrapping_add(ch).wrapping_add(K[i]).wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        for (dst, add) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *dst = dst.wrapping_add(add);
        }
    }
    h.iter().map(|x| format!("{x:08x}")).collect()
}
