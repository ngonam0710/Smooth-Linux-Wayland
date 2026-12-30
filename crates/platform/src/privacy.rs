//! Active microphone (`pactl list source-outputs`) and camera (`/dev/video*` via `/proc/*/fd`) detection.
use crate::Post;
use std::collections::HashSet;
use std::process::Command;
use std::time::Duration;

#[derive(Clone, Debug, PartialEq, Default)]
pub struct InUse {
    pub microphone: Vec<String>,
    pub camera: Vec<String>,
}

fn check_in_use() -> InUse {
    let mut mic = Vec::new();
    let mut seen_mic = HashSet::new();
    if let Ok(out) = Command::new("pactl").args(["list", "source-outputs"]).output() {
        if out.status.success() {
            let text = String::from_utf8_lossy(&out.stdout);
            let mut corked = false;
            let mut app = String::new();
            for line in text.lines() {
                let t = line.trim();
                if t.starts_with("Source Output #") {
                    if !app.is_empty() && !corked && seen_mic.insert(app.clone()) {
                        mic.push(std::mem::take(&mut app));
                    }
                    app.clear();
                    corked = false;
                } else if let Some(v) = t.strip_prefix("Corked:") {
                    corked = v.trim().eq_ignore_ascii_case("yes");
                } else if let Some(v) = t.strip_prefix("application.process.binary =") {
                    app = v.trim().trim_matches('"').to_string();
                } else if app.is_empty() {
                    if let Some(v) = t.strip_prefix("application.name =") {
                        app = v.trim().trim_matches('"').to_string();
                    }
                }
            }
            if !app.is_empty() && !corked && seen_mic.insert(app.clone()) {
                mic.push(app);
            }
        }
    }

    let mut cam = Vec::new();
    let mut seen_cam = HashSet::new();
    let has_video_dev = std::fs::read_dir("/dev")
        .ok()
        .is_some_and(|mut d| d.any(|e| e.ok().is_some_and(|f| f.file_name().to_string_lossy().starts_with("video"))));
    if has_video_dev {
        if let Ok(procs) = std::fs::read_dir("/proc") {
            for p in procs.flatten() {
                let Ok(pid) = p.file_name().to_string_lossy().parse::<u32>() else { continue };
                let Ok(fds) = std::fs::read_dir(format!("/proc/{pid}/fd")) else { continue };
                for fd in fds.flatten() {
                    if let Ok(target) = std::fs::read_link(fd.path()) {
                        if target.to_string_lossy().starts_with("/dev/video") {
                            if let Some(exe) = crate::util::process_path(pid) {
                                if seen_cam.insert(exe.clone()) {
                                    cam.push(exe);
                                }
                            }
                            break;
                        }
                    }
                }
            }
        }
    }

    InUse { microphone: mic, camera: cam }
}

pub fn watch(post: Post<InUse>) {
    crate::util::thread("privacy", move || {
        let mut prev = InUse::default();
        loop {
            let cur = check_in_use();
            if cur != prev {
                prev = cur.clone();
                post(cur);
            }
            std::thread::sleep(Duration::from_secs(4));
        }
    });
}
