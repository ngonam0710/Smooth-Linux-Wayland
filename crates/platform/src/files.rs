//! Fast home-directory file search for Start & Search.
use crate::util::home_dir;
use crate::Result;
use std::path::Path;

#[derive(Clone, Debug)]
pub struct Hit {
    pub name: String,
    pub path: String,
    pub folder: bool,
}

pub fn search(query: &str, max: usize) -> Result<Vec<Hit>> {
    let q = query.trim().to_lowercase();
    if q.len() < 2 || max == 0 {
        return Ok(Vec::new());
    }
    let home = home_dir();
    let priority = ["Documents", "Downloads", "Desktop", "Pictures", "Music", "Videos", "Projects"];
    let mut out = Vec::new();
    for sub in priority {
        let dir = home.join(sub);
        if dir.is_dir() {
            walk(&dir, &q, 0, 3, max, &mut out);
            if out.len() >= max {
                break;
            }
        }
    }
    if out.len() < max {
        walk(&home, &q, 0, 2, max, &mut out);
    }
    Ok(out)
}

pub fn elsewhere(_query: &str, _max: usize) -> Vec<Hit> {
    Vec::new()
}

fn walk(dir: &Path, needle: &str, depth: usize, max_depth: usize, limit: usize, out: &mut Vec<Hit>) {
    if out.len() >= limit || depth > max_depth {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut subdirs = Vec::new();
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || matches!(name.as_str(), "target" | "node_modules" | "__pycache__" | ".git") {
            continue;
        }
        let path = e.path();
        let is_dir = path.is_dir();
        if name.to_lowercase().contains(needle) {
            let full = path.to_string_lossy().into_owned();
            if !out.iter().any(|h| h.path == full) {
                out.push(Hit { name, path: full, folder: is_dir });
                if out.len() >= limit {
                    return;
                }
            }
        }
        if is_dir && depth < max_depth {
            subdirs.push(path);
        }
    }
    for sub in subdirs {
        walk(&sub, needle, depth + 1, max_depth, limit, out);
        if out.len() >= limit {
            return;
        }
    }
}
