//! Native Wayland clipboard bridge (`zwlr_data_control_v1`) with `wl-paste` / `wl-copy` fallback.
use crate::image::Pixels;
use crate::Post;
use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

#[derive(Clone, Debug)]
pub enum Clip {
    Text(String),
    Files(Vec<String>),
    Image(Pixels),
    Png(Vec<u8>),
}

#[derive(Clone, Debug)]
pub struct NativeOffer {
    pub mimes: Vec<(String, Vec<u8>)>,
}

static SELF_OWNER: AtomicIsize = AtomicIsize::new(0);
static LAST_HASH: AtomicU32 = AtomicU32::new(0);
static NATIVE_ACTIVE: AtomicBool = AtomicBool::new(false);

static NATIVE_CLIP: OnceLock<Mutex<Option<(Clip, String)>>> = OnceLock::new();
static CLIP_WATCHERS: OnceLock<Mutex<Vec<Post<()>>>> = OnceLock::new();
static WAYLAND_WRITER: OnceLock<Mutex<Option<Box<dyn Fn(NativeOffer) + Send + Sync>>>> = OnceLock::new();

fn native_store() -> &'static Mutex<Option<(Clip, String)>> {
    NATIVE_CLIP.get_or_init(|| Mutex::new(None))
}

fn watchers() -> &'static Mutex<Vec<Post<()>>> {
    CLIP_WATCHERS.get_or_init(|| Mutex::new(Vec::new()))
}

fn writer_slot() -> &'static Mutex<Option<Box<dyn Fn(NativeOffer) + Send + Sync>>> {
    WAYLAND_WRITER.get_or_init(|| Mutex::new(None))
}

pub fn hash_bytes(b: &[u8]) -> u32 {
    b.iter().fold(2166136261u32, |h, &x| (h ^ x as u32).wrapping_mul(16777619)).max(1)
}

pub fn clip_signature(c: &Clip) -> u32 {
    match c {
        Clip::Text(t) => hash_bytes(t.as_bytes()),
        Clip::Files(f) => hash_bytes(f.join("\n").as_bytes()),
        Clip::Image(p) => hash_bytes(&p.bgra),
        Clip::Png(b) => hash_bytes(b),
    }
}

/// Register the live Wayland `zwlr_data_control_v1` selection writer from `WaylandRuntime`.
pub fn set_wayland_writer(f: impl Fn(NativeOffer) + Send + Sync + 'static) {
    NATIVE_ACTIVE.store(true, Ordering::Relaxed);
    if let Ok(mut slot) = writer_slot().lock() {
        *slot = Some(Box::new(f));
    }
}

/// Mark native Wayland `zwlr_data_control_v1` listener active so we don't poll missing `wl-paste`.
pub fn set_native_active(on: bool) {
    NATIVE_ACTIVE.store(on, Ordering::Relaxed);
}

/// Called by `WaylandRuntime` whenever `zwlr_data_control_device_v1::Event::Selection` delivers new clipboard content.
pub fn publish_wayland_clip(clip: Clip, from_program: &str) {
    let sig = clip_signature(&clip);
    if sig == LAST_HASH.load(Ordering::Relaxed) {
        return;
    }
    SELF_OWNER.store(0, Ordering::Relaxed);
    if let Ok(mut guard) = native_store().lock() {
        *guard = Some((clip, from_program.to_string()));
    }
    if let Ok(list) = watchers().lock() {
        for post in list.iter() {
            post(());
        }
    }
}

/// Decode `text/uri-list` payload into existing local file paths.
pub fn parse_uri_list(raw: &str) -> Vec<String> {
    raw.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(|l| l.strip_prefix("file://"))
        .map(|p| {
            let p = p.strip_prefix("localhost/").map(|rest| format!("/{rest}")).unwrap_or_else(|| p.to_string());
            percent_decode(&p)
        })
        .filter(|p| std::path::Path::new(p).exists())
        .collect()
}

pub fn encode_uri_path(path: &str) -> String {
    let mut out = String::with_capacity(path.len() + 16);
    for b in path.as_bytes() {
        match *b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' | b'~' => out.push(*b as char),
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(h), Some(l)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push((h << 4) | l);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

pub fn owner() -> isize {
    SELF_OWNER.load(Ordering::Relaxed)
}

pub fn owner_program() -> Option<String> {
    native_store()
        .lock()
        .ok()
        .and_then(|g| g.as_ref().map(|(_, from)| from.clone()))
        .filter(|s| !s.is_empty())
}

pub fn watch(post: Post<()>) {
    if let Ok(mut list) = watchers().lock() {
        list.push(post.clone());
    }
    crate::util::thread("clipboard-watch", move || {
        crate::util::ensure_wayland_env();
        let mut prev_sig = 0u32;
        loop {
            std::thread::sleep(Duration::from_millis(950));
            if NATIVE_ACTIVE.load(Ordering::Relaxed) {
                continue;
            }
            if let Some(sig) = probe_signature() {
                if sig != prev_sig {
                    prev_sig = sig;
                    if sig != LAST_HASH.load(Ordering::Relaxed) {
                        SELF_OWNER.store(0, Ordering::Relaxed);
                        post(());
                    }
                }
            }
        }
    });
}

fn probe_signature() -> Option<u32> {
    let out = Command::new("wl-paste").arg("--list-types").output().ok()?;
    if !out.status.success() {
        return None;
    }
    let types = String::from_utf8_lossy(&out.stdout);
    if types.contains("x-kde-passwordManagerHint") {
        return None;
    }
    if types.contains("image/png") {
        let img = Command::new("wl-paste").args(["--no-newline", "--type", "image/png"]).output().ok()?;
        if img.status.success() && !img.stdout.is_empty() {
            return Some(hash_bytes(&img.stdout));
        }
    }
    if types.contains("text/plain") || types.contains("UTF8_STRING") {
        let txt = Command::new("wl-paste").arg("--no-newline").output().ok()?;
        if txt.status.success() && !txt.stdout.is_empty() {
            return Some(hash_bytes(&txt.stdout));
        }
    }
    None
}

pub fn read(_owner: isize) -> Option<Clip> {
    if let Ok(guard) = native_store().lock() {
        if let Some((clip, _)) = guard.as_ref() {
            return Some(clip.clone());
        }
    }
    crate::util::ensure_wayland_env();
    let out = Command::new("wl-paste").arg("--list-types").output().ok()?;
    if !out.status.success() {
        return None;
    }
    let types = String::from_utf8_lossy(&out.stdout);
    if types.contains("x-kde-passwordManagerHint") {
        return None;
    }
    if types.contains("text/uri-list") {
        if let Ok(u) = Command::new("wl-paste").args(["--no-newline", "--type", "text/uri-list"]).output() {
            let files = parse_uri_list(&String::from_utf8_lossy(&u.stdout));
            if !files.is_empty() {
                return Some(Clip::Files(files));
            }
        }
    }
    if types.contains("image/png") {
        if let Ok(img) = Command::new("wl-paste").args(["--no-newline", "--type", "image/png"]).output() {
            if img.status.success() && !img.stdout.is_empty() {
                return Some(Clip::Png(img.stdout));
            }
        }
    }
    if let Ok(txt) = Command::new("wl-paste").arg("--no-newline").output() {
        if txt.status.success() {
            let s = String::from_utf8_lossy(&txt.stdout).into_owned();
            if !s.trim().is_empty() {
                return Some(Clip::Text(s));
            }
        }
    }
    None
}

pub fn read_changed(owner_id: isize, last: &mut u32) -> Option<Clip> {
    let c = read(owner_id)?;
    let sig = clip_signature(&c);
    if sig == *last {
        return None;
    }
    *last = sig;
    Some(c)
}

pub fn build_offer_mimes(c: &Clip) -> Option<Vec<(String, Vec<u8>)>> {
    match c {
        Clip::Text(t) => {
            let b = t.as_bytes().to_vec();
            Some(vec![
                ("text/plain;charset=utf-8".into(), b.clone()),
                ("UTF8_STRING".into(), b.clone()),
                ("text/plain".into(), b.clone()),
                ("STRING".into(), b),
            ])
        }
        Clip::Files(files) => {
            let uris: String = files.iter().map(|f| format!("file://{}\r\n", encode_uri_path(f))).collect();
            let plain = files.join("\n").into_bytes();
            Some(vec![
                ("text/uri-list".into(), uris.into_bytes()),
                ("text/plain;charset=utf-8".into(), plain.clone()),
                ("UTF8_STRING".into(), plain),
            ])
        }
        Clip::Png(b) => Some(vec![("image/png".into(), b.clone())]),
        Clip::Image(px) => {
            let tmp = std::env::temp_dir().join(format!("smooth-clip-{}.png", std::process::id()));
            crate::image::save_png(&tmp, px).ok()?;
            let b = std::fs::read(&tmp).ok()?;
            let _ = std::fs::remove_file(&tmp);
            Some(vec![("image/png".into(), b)])
        }
    }
}

pub fn write(owner_id: isize, c: &Clip) -> bool {
    let Some(mimes) = build_offer_mimes(c) else {
        return false;
    };
    let sig = clip_signature(c);
    LAST_HASH.store(sig, Ordering::Relaxed);
    SELF_OWNER.store(owner_id, Ordering::Relaxed);
    if let Ok(mut guard) = native_store().lock() {
        *guard = Some((c.clone(), String::new()));
    }

    if let Ok(slot) = writer_slot().lock() {
        if let Some(writer) = slot.as_ref() {
            writer(NativeOffer { mimes });
            return true;
        }
    }

    crate::util::ensure_wayland_env();
    let (mime, bytes) = &mimes[0];
    if let Ok(mut child) = Command::new("wl-copy")
        .args(["--type", mime.as_str()])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(bytes);
        }
        return true;
    }
    false
}
