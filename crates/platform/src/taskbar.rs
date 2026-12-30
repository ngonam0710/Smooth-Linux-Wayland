//! Safe COSMIC Panel + Dock (top bar & bottom dock) backup, hide, boot-race sync, and crash-proof restoration.
use crate::util::{config_root, data_dir, thread};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

static SHOULD_HIDE: AtomicBool = AtomicBool::new(false);
static HIDE_GEN: AtomicU64 = AtomicU64::new(0);

fn backup_marker() -> PathBuf {
    data_dir().join("cosmic_panel_backup.json")
}

fn cosmic_panels_file() -> PathBuf {
    config_root().join("cosmic/com.system76.CosmicPanel/v1/entries")
}

fn system_default_entries() -> String {
    std::fs::read_to_string("/usr/share/cosmic/com.system76.CosmicPanel/v1/entries")
        .ok()
        .filter(|s| !s.trim().is_empty() && s.trim() != "[]")
        .unwrap_or_else(|| "[\"Panel\",\"Dock\"]\n".to_string())
}

pub fn toggle_desktop() -> bool {
    crate::wins::toggle_all_minimized()
}

pub fn run_dialog() -> bool {
    false
}

pub fn hidden() -> bool {
    backup_marker().exists()
}

fn write_empty_entries_atomic() {
    let entries_path = cosmic_panels_file();
    if let Some(parent) = entries_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = smooth_core::store::write_atomic(&entries_path, b"[]\n");
}

fn is_cosmic_desktop() -> bool {
    std::path::Path::new("/usr/share/cosmic").exists()
        || config_root().join("cosmic").exists()
        || std::env::var("XDG_CURRENT_DESKTOP")
            .unwrap_or_default()
            .to_ascii_uppercase()
            .contains("COSMIC")
}

/// Safely record current `cosmic-panel` configuration (both Top `Panel` and Bottom `Dock`) and hide all COSMIC bars while Smooth Pop runs.
pub fn hide() {
    if !is_cosmic_desktop() {
        return;
    }
    SHOULD_HIDE.store(true, Ordering::SeqCst);
    let turn = HIDE_GEN.fetch_add(1, Ordering::SeqCst) + 1;

    let entries_path = cosmic_panels_file();
    if !hidden() {
        let prev = std::fs::read_to_string(&entries_path)
            .ok()
            .filter(|s| !s.trim().is_empty() && s.trim() != "[]");
        let payload = serde_json::json!({
            "had_entries": prev.is_some(),
            "entries": prev.unwrap_or_default(),
        });
        let _ = std::fs::create_dir_all(data_dir());
        let _ = smooth_core::store::write_atomic(&backup_marker(), payload.to_string().as_bytes());
    }

    // Always enforce `[]` atomically so `cosmic-panel` hides BOTH top `Panel` and bottom `Dock` immediately,
    // even if `cosmic_panel_backup.json` remained on disk across a reboot!
    write_empty_entries_atomic();

    // At login boot, `cosmic-session` may finish initializing `cosmic-panel` ~0.5–2.5s after XDG autostart launches Smooth Pop.
    // Re-assert `[]` gently after startup if Smooth Pop is still hiding the panels.
    thread("cosmic-panel-hide-sync", move || {
        for delay_ms in [850u64, 2400] {
            std::thread::sleep(Duration::from_millis(delay_ms));
            if !SHOULD_HIDE.load(Ordering::SeqCst) || HIDE_GEN.load(Ordering::SeqCst) != turn {
                return;
            }
            let cur = std::fs::read_to_string(cosmic_panels_file()).unwrap_or_default();
            if cur.trim() != "[]" || delay_ms == 850 {
                write_empty_entries_atomic();
            }
        }
    });
}

pub fn cover() {
    hide();
}

pub fn cover_again() {
    if SHOULD_HIDE.load(Ordering::SeqCst) {
        write_empty_entries_atomic();
    }
}

pub fn give_back(_time: Duration) {
    restore();
}

pub fn restore() {
    SHOULD_HIDE.store(false, Ordering::SeqCst);
    HIDE_GEN.fetch_add(1, Ordering::SeqCst);

    let marker = backup_marker();
    let Ok(raw) = std::fs::read_to_string(&marker) else { return };
    let entries_path = cosmic_panels_file();
    if let Some(parent) = entries_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(&raw) {
        let had = v.get("had_entries").and_then(|b| b.as_bool()) == Some(true);
        let saved = v.get("entries").and_then(|s| s.as_str()).unwrap_or("").trim();
        if had && !saved.is_empty() && saved != "[]" {
            let _ = smooth_core::store::write_atomic(&entries_path, format!("{saved}\n").as_bytes());
        } else {
            // Write system default (`["Panel","Dock"]`) atomically first so `cosmic-panel`'s inotify immediately
            // restores BOTH top Panel and bottom Dock without needing a session restart!
            let def = system_default_entries();
            let _ = smooth_core::store::write_atomic(&entries_path, def.as_bytes());
        }
    }
    let _ = std::fs::remove_file(&marker);
}

pub fn restart_panel() {
    restore();
    let _ = Command::new("systemctl")
        .args(["--user", "restart", "cosmic-panel"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

pub fn settle() {}
