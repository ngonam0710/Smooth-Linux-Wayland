//! T3 Code background agent thread status reader on Linux (`~/.config/T3 Code` / `~/.t3`).
use crate::util::{config_root, home_dir};
use smooth_core::agents::Row;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::SystemTime;

pub fn root() -> Option<PathBuf> {
    for cand in [
        home_dir().join(".t3"),
        config_root().join("t3code"),
        config_root().join("T3 Code"),
    ] {
        if cand.join("userdata/statev2.sqlite").is_file() {
            return Some(cand);
        }
    }
    None
}

pub fn stamp(root: &Path) -> Option<(u64, SystemTime)> {
    let db = root.join("userdata/statev2.sqlite");
    let wal = root.join("userdata/statev2.sqlite-wal");
    let f = File::open(&wal).or_else(|_| File::open(&db)).ok()?;
    let m = f.metadata().ok()?;
    Some((m.len(), m.modified().ok()?))
}

pub fn read(root: &Path) -> Option<Vec<Row>> {
    let db = root.join("userdata/statev2.sqlite");
    if !db.is_file() {
        return None;
    }
    let out = Command::new("sqlite3")
        .args([
            "-readonly",
            "-separator",
            "\t",
            &db.to_string_lossy(),
            "SELECT id, title, project_name, status, substatus FROM threads LIMIT 64;",
        ])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let mut rows = Vec::new();
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let c: Vec<&str> = line.split('\t').collect();
        if c.len() >= 4 {
            rows.push(Row {
                id: c[0].into(),
                parent: String::new(),
                title: c[1].into(),
                project: c[2].into(),
                run: String::new(),
                status: c[3].into(),
                queued: false,
                request: c.get(4).copied().unwrap_or("").into(),
                background: String::new(),
            });
        }
    }
    Some(rows)
}

pub fn link(_root: &Path, thread: &str) -> Option<String> {
    (!thread.is_empty()).then(|| format!("t3code://thread/{thread}"))
}
