//! COSMIC Desktop & Linux wallpaper reader, accent palette extractor, and live wallpaper switcher.
use crate::image::{self, Pixels};
use crate::util::{config_root, home_dir};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq)]
pub enum Picture {
    File(String),
    Solid([u8; 3]),
}

fn cosmic_bg_file() -> PathBuf {
    config_root().join("cosmic/com.system76.CosmicBackground/v1/all")
}

pub fn current(_x: i32, _y: i32) -> Picture {
    // 1. COSMIC Background RON config: `source: Path("/usr/share/backgrounds/cosmic/...")`
    if let Ok(s) = std::fs::read_to_string(cosmic_bg_file()) {
        if let Some(after) = s.split("Path(\"").nth(1) {
            if let Some(end) = after.find('"') {
                let path = &after[..end];
                if Path::new(path).is_file() {
                    return Picture::File(path.to_string());
                }
            }
        }
    }
    // 2. Pop!_OS COSMIC default wallpapers on disk
    let dark = crate::util::system_look().dark;
    let defaults = if dark {
        [
            "/usr/share/backgrounds/cosmic/system76-cosmic-dark.png",
            "/usr/share/backgrounds/cosmic/webb-inspired-wallpaper-system76.jpg",
            "/usr/share/backgrounds/cosmic/orion_nebula_nasa_heic0601a.jpg",
        ]
    } else {
        [
            "/usr/share/backgrounds/cosmic/system76-cosmic-light.png",
            "/usr/share/backgrounds/cosmic/system76-mirror-grove-light.png",
            "/usr/share/backgrounds/cosmic/system76-dunes.png",
        ]
    };
    for p in defaults {
        if Path::new(p).is_file() {
            return Picture::File(p.to_string());
        }
    }
    if let Some(first) = choices(1).into_iter().next() {
        return Picture::File(first);
    }
    Picture::Solid(if dark { [38, 52, 92] } else { [224, 214, 238] })
}

pub fn pixels(p: &Picture, w: u32, h: u32) -> Pixels {
    match p {
        Picture::File(path) => {
            if let Ok(loaded) = image::load(path, w.max(h).max(64)) {
                return loaded.shrink(w.min(loaded.w).max(1), h.min(loaded.h).max(1));
            }
            solid_pixels([38, 52, 92], w.max(1), h.max(1))
        }
        Picture::Solid(rgb) => solid_pixels(*rgb, w.max(1), h.max(1)),
    }
}

fn solid_pixels(rgb: [u8; 3], w: u32, h: u32) -> Pixels {
    let mut bgra = Vec::with_capacity((w * h * 4) as usize);
    for _ in 0..(w * h) {
        bgra.extend_from_slice(&[rgb[2], rgb[1], rgb[0], 255]);
    }
    Pixels { w, h, bgra }
}

pub fn set(path: &str) -> bool {
    if !Path::new(path).is_file() {
        return false;
    }
    let cfg = cosmic_bg_file();
    if let Some(parent) = cfg.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    // Preserve existing RON settings if present, or write standard COSMIC `Entry` RON:
    let updated = if let Ok(existing) = std::fs::read_to_string(&cfg) {
        if let (Some(start), Some(rest)) = (existing.find("Path(\""), existing.split("Path(\"").nth(1)) {
            if let Some(end) = rest.find("\")") {
                let prefix = &existing[..start];
                let suffix = &rest[end + 2..];
                format!("{prefix}Path(\"{path}\"){suffix}")
            } else {
                cosmic_ron_entry(path)
            }
        } else {
            cosmic_ron_entry(path)
        }
    } else {
        cosmic_ron_entry(path)
    };
    let same_on_all = config_root().join("cosmic/com.system76.CosmicBackground/v1/same-on-all");
    let _ = std::fs::write(same_on_all, "true\n");
    std::fs::write(cfg, updated).is_ok()
}

fn cosmic_ron_entry(path: &str) -> String {
    format!(
        "(\n    output: \"all\",\n    source: Path(\"{path}\"),\n    filter_by_theme: true,\n    rotation_frequency: 300,\n    filter_method: Lanczos,\n    scaling_mode: Zoom,\n    sampling_method: Alphanumeric,\n)\n"
    )
}

pub fn choices(max: usize) -> Vec<String> {
    let home = home_dir();
    let dirs = [
        PathBuf::from("/usr/share/backgrounds/cosmic"),
        PathBuf::from("/usr/share/backgrounds"),
        PathBuf::from("/usr/share/backgrounds/gnome"),
        PathBuf::from("/usr/share/backgrounds/fedora-workstation"),
        PathBuf::from("/usr/share/wallpapers"),
        home.join("Pictures/Wallpapers"),
        home.join("Pictures"),
    ];
    let mut out = Vec::new();
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(dir) else { continue };
        let mut files: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.is_file()
                    && !p.file_name().and_then(|n| n.to_str()).unwrap_or("").contains("logo")
                    && matches!(
                        p.extension().and_then(|e| e.to_str()).map(|s| s.to_lowercase()).as_deref(),
                        Some("png" | "jpg" | "jpeg" | "webp")
                    )
            })
            .collect();
        files.sort();
        for f in files {
            let s = f.to_string_lossy().into_owned();
            if !out.contains(&s) {
                out.push(s);
                if out.len() >= max {
                    return out;
                }
            }
        }
    }
    out
}
