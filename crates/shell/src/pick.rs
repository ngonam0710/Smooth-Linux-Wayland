//! File picker (`zenity` / `kdialog`) and Wayland screen colour picker (`xdg-desktop-portal` / `hyprpicker`).
use crate::jobs::{Link, Msg};
use smooth_core::color::Color;
use smooth_platform::util::thread;
use std::process::Command;

pub fn file() -> Option<String> {
    if let Ok(out) = Command::new("zenity")
        .args([
            "--file-selection",
            "--title=Choose Icon",
            "--file-filter=Images | *.png *.svg *.jpg *.jpeg *.webp *.ico",
        ])
        .output()
    {
        if out.status.success() {
            let p = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !p.is_empty() {
                return Some(p);
            }
        }
    }
    if let Ok(out) = Command::new("kdialog")
        .args(["--getopenfilename", ".", "Images (*.png *.svg *.jpg *.webp)"])
        .output()
    {
        if out.status.success() {
            let p = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !p.is_empty() {
                return Some(p);
            }
        }
    }
    None
}

pub fn colour(link: &Link) {
    let link = link.clone();
    thread("colour-picker", move || {
        // 1. Try hyprpicker or grabc if installed
        for (bin, args) in [("hyprpicker", &["-n"][..]), ("grabc", &[][..])] {
            if let Ok(out) = Command::new(bin).args(args).output() {
                if out.status.success() {
                    let s = String::from_utf8_lossy(&out.stdout);
                    if let Some(hex) = s.lines().find_map(|l| Color::parse(l.trim())) {
                        link.send(Msg::Picked(Some((hex, 0, 0, true))));
                        return;
                    }
                }
            }
        }
        // 2. Try zenity color-selection dialog (universal fallback on Linux desktops)
        if let Ok(out) = Command::new("zenity").args(["--color-selection"]).output() {
            if out.status.success() {
                let raw = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if let Some(c) = parse_gtk_rgb(&raw).or_else(|| Color::parse(&raw)) {
                    link.send(Msg::Picked(Some((c, 0, 0, true))));
                    return;
                }
            }
        }
        link.send(Msg::Picked(None));
    });
}

fn parse_gtk_rgb(s: &str) -> Option<Color> {
    let inner = s.strip_prefix("rgb(").or_else(|| s.strip_prefix("rgba("))?.strip_suffix(')')?;
    let nums: Vec<f32> = inner.split(',').filter_map(|x| x.trim().parse().ok()).collect();
    if nums.len() >= 3 {
        Some(Color {
            r: (nums[0] / 255.0).clamp(0.0, 1.0),
            g: (nums[1] / 255.0).clamp(0.0, 1.0),
            b: (nums[2] / 255.0).clamp(0.0, 1.0),
            a: 1.0,
        })
    } else {
        None
    }
}
