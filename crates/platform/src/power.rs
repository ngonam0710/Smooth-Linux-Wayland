//! Linux battery (`/sys/class/power_supply`), Pop!_OS `system76-power` profiles, and backlight brightness.
use crate::Post;
use std::path::PathBuf;
use std::process::Command;
use std::sync::mpsc::{channel, Sender};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Battery {
    pub percent: u8,
    pub charging: bool,
    pub plugged: bool,
    pub saver: bool,
    pub minutes: Option<u32>,
}

pub fn battery() -> Option<Battery> {
    let entries = std::fs::read_dir("/sys/class/power_supply").ok()?;
    let mut bat_dir: Option<PathBuf> = None;
    let mut ac_online = false;

    for e in entries.flatten() {
        let p = e.path();
        let kind = std::fs::read_to_string(p.join("type")).unwrap_or_default();
        match kind.trim() {
            "Battery" => {
                if bat_dir.is_none() || e.file_name().to_string_lossy().starts_with("BAT") {
                    bat_dir = Some(p);
                }
            }
            "Mains" | "USB" => {
                if std::fs::read_to_string(p.join("online")).ok().is_some_and(|v| v.trim() == "1") {
                    ac_online = true;
                }
            }
            _ => {}
        }
    }

    let dir = bat_dir?;
    let read_u64 = |name: &str| -> Option<u64> {
        std::fs::read_to_string(dir.join(name)).ok()?.trim().parse().ok()
    };
    let percent = read_u64("capacity")?.min(100) as u8;
    let status = std::fs::read_to_string(dir.join("status")).unwrap_or_default();
    let status = status.trim();
    let charging = status.eq_ignore_ascii_case("Charging");
    let full = status.eq_ignore_ascii_case("Full") || status.eq_ignore_ascii_case("Not charging");
    let plugged = ac_online || charging || full;

    // Estimate remaining minutes when discharging
    let minutes = if !plugged {
        let energy_now = read_u64("energy_now").or_else(|| read_u64("charge_now"));
        let rate_now = read_u64("power_now").or_else(|| read_u64("current_now"));
        match (energy_now, rate_now) {
            (Some(e), Some(r)) if r > 10_000 => Some(((e * 60) / r).clamp(1, 2400) as u32),
            _ => None,
        }
    } else {
        None
    };

    let saver = mode() == Some(Mode::Efficiency);
    Some(Battery { percent, charging, plugged, saver, minutes })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Efficiency,
    Balanced,
    Performance,
}

pub fn mode() -> Option<Mode> {
    // 1. Pop!_OS native `system76-power profile`
    if let Ok(out) = Command::new("system76-power").arg("profile").output() {
        if out.status.success() {
            let text = String::from_utf8_lossy(&out.stdout).to_lowercase();
            if text.contains("battery") {
                return Some(Mode::Efficiency);
            } else if text.contains("performance") {
                return Some(Mode::Performance);
            } else if text.contains("balanced") {
                return Some(Mode::Balanced);
            }
        }
    }
    // 2. Fallback to `powerprofilesctl get`
    if let Ok(out) = Command::new("powerprofilesctl").arg("get").output() {
        if out.status.success() {
            return match String::from_utf8_lossy(&out.stdout).trim() {
                "power-saver" => Some(Mode::Efficiency),
                "performance" => Some(Mode::Performance),
                _ => Some(Mode::Balanced),
            };
        }
    }
    Some(Mode::Balanced)
}

fn set_mode(m: Mode) {
    let s76 = match m {
        Mode::Efficiency => "battery",
        Mode::Balanced => "balanced",
        Mode::Performance => "performance",
    };
    if Command::new("system76-power").args(["profile", s76]).status().is_ok_and(|s| s.success()) {
        return;
    }
    let ppd = match m {
        Mode::Efficiency => "power-saver",
        Mode::Balanced => "balanced",
        Mode::Performance => "performance",
    };
    let _ = Command::new("powerprofilesctl").args(["set", ppd]).status();
}

#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    pub id: u128,
    pub name: String,
    pub active: bool,
}

pub fn plans() -> Vec<Plan> {
    let cur = mode().unwrap_or(Mode::Balanced);
    vec![
        Plan { id: 1, name: "Battery Life".into(), active: cur == Mode::Efficiency },
        Plan { id: 2, name: "Balanced".into(), active: cur == Mode::Balanced },
        Plan { id: 3, name: "High Performance".into(), active: cur == Mode::Performance },
    ]
}

fn set_plan(id: u128) {
    let m = match id {
        1 => Mode::Efficiency,
        3 => Mode::Performance,
        _ => Mode::Balanced,
    };
    set_mode(m);
}

#[derive(Clone, Copy, Debug)]
pub enum Pick {
    Refresh,
    Mode(Mode),
    Plan(u128),
}

pub fn schemes(post: Post<(Option<Mode>, Vec<Plan>)>) -> Sender<Pick> {
    let (tx, rx) = channel::<Pick>();
    crate::util::thread("schemes", move || {
        while let Ok(first) = rx.recv() {
            for p in std::iter::once(first).chain(rx.try_iter()) {
                match p {
                    Pick::Refresh => {}
                    Pick::Mode(m) => set_mode(m),
                    Pick::Plan(id) => set_plan(id),
                }
            }
            post((mode(), plans()));
        }
    });
    tx
}

#[derive(Clone, Debug, PartialEq)]
pub struct Screen {
    pub monitor: isize,
    pub level: f32,
}

#[derive(Clone, Copy, Debug)]
pub enum Cmd {
    Refresh,
    Set(isize, f32),
}

fn backlight_device() -> Option<(String, PathBuf, u64)> {
    let entries = std::fs::read_dir("/sys/class/backlight").ok()?;
    for e in entries.flatten() {
        let p = e.path();
        let max: u64 = std::fs::read_to_string(p.join("max_brightness")).ok()?.trim().parse().ok()?;
        if max > 0 {
            let name = e.file_name().to_string_lossy().into_owned();
            return Some((name, p, max));
        }
    }
    None
}

fn read_screens() -> Vec<Screen> {
    let Some((_, dir, max)) = backlight_device() else { return Vec::new() };
    let cur: u64 = std::fs::read_to_string(dir.join("brightness"))
        .ok()
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(max);
    let level = (cur as f32 / max as f32).clamp(0.02, 1.0);
    let primary_id = crate::util::monitors().first().map_or(1, |m| m.id);
    vec![Screen { monitor: primary_id, level }]
}

fn write_brightness(level: f32) {
    let Some((dev_name, dir, max)) = backlight_device() else { return };
    let raw = ((level.clamp(0.03, 1.0) * max as f32).round() as u64).clamp(1, max);
    // 1. Direct sysfs write if user has udev video group permissions
    if std::fs::write(dir.join("brightness"), raw.to_string()).is_ok() {
        return;
    }
    // 2. Rootless systemd-logind SetBrightness D-Bus call (works out of the box on Pop!_OS!)
    let _ = Command::new("gdbus")
        .args([
            "call",
            "--system",
            "--dest",
            "org.freedesktop.login1",
            "--object-path",
            "/org/freedesktop/login1/session/auto",
            "--method",
            "org.freedesktop.login1.Session.SetBrightness",
            "backlight",
            &dev_name,
            &raw.to_string(),
        ])
        .output();
}

pub fn brightness(post: Post<Vec<Screen>>) -> Sender<Cmd> {
    let (tx, rx) = channel::<Cmd>();
    crate::util::thread("brightness", move || {
        while let Ok(first) = rx.recv() {
            let mut set_to = None;
            for cmd in std::iter::once(first).chain(rx.try_iter()) {
                match cmd {
                    Cmd::Refresh => {}
                    Cmd::Set(_, v) => set_to = Some(v),
                }
            }
            if let Some(v) = set_to {
                write_brightness(v);
            }
            post(read_screens());
        }
    });
    tx
}
