//! COSMIC Wayland toplevel window registry and actions (`activate`, `close`, `minimize`, `maximize`).
use crate::image::Pixels;
use crate::Post;
use smooth_core::Rect;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{Mutex, OnceLock};

#[derive(Clone, Debug, PartialEq)]
pub struct Win {
    pub hwnd: isize,
    pub title: String,
    pub aumid: String,
    pub exe: String,
    pub pid: u32,
    pub minimized: bool,
    pub monitor: isize,
}

#[derive(Clone, Debug)]
pub enum WinCmd {
    Activate(isize),
    Close(isize),
    Minimize(isize, bool),
    Maximize(isize, bool),
    ToggleDesktop,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Landing {
    pub monitor: isize,
    pub area: Rect,
    pub maximize: bool,
}

#[derive(Clone, Copy, Debug)]
pub enum Change {
    List,
    Front(isize),
    Title(isize),
    Moved,
    Attention(isize),
    Bubble(isize),
}

pub static FOLLOW: AtomicBool = AtomicBool::new(false);
static FOREGROUND: AtomicIsize = AtomicIsize::new(0);

struct Registry {
    wins: Vec<Win>,
    fullscreen_by_win: Vec<(isize, isize)>,
    cmd_tx: Option<Box<dyn Fn(WinCmd) + Send + Sync>>,
    watcher: Option<Post<Change>>,
}

static REGISTRY: OnceLock<Mutex<Registry>> = OnceLock::new();

fn reg() -> &'static Mutex<Registry> {
    REGISTRY.get_or_init(|| {
        Mutex::new(Registry {
            wins: Vec::new(),
            fullscreen_by_win: Vec::new(),
            cmd_tx: None,
            watcher: None,
        })
    })
}

/// Called by the Wayland event loop when `zcosmic_toplevel_info_v1` updates window state.
pub fn publish_wayland_state(
    wins: Vec<Win>,
    active: isize,
    fullscreen_by_win: Vec<(isize, isize)>,
    change: Change,
) {
    FOREGROUND.store(active, Ordering::Relaxed);
    let watcher = if let Ok(mut r) = reg().lock() {
        r.wins = wins;
        r.fullscreen_by_win = fullscreen_by_win;
        r.watcher.clone()
    } else {
        None
    };
    if let Some(post) = watcher {
        post(change);
    }
}

pub fn set_command_sink(sink: impl Fn(WinCmd) + Send + Sync + 'static) {
    if let Ok(mut r) = reg().lock() {
        r.cmd_tx = Some(Box::new(sink));
    }
}

fn send_cmd(cmd: WinCmd) {
    if let Ok(r) = reg().lock() {
        if let Some(tx) = &r.cmd_tx {
            tx(cmd);
        }
    }
}

#[derive(Default)]
pub struct Lister;

impl Lister {
    pub fn list(&self) -> Vec<Win> {
        reg().lock().map(|r| r.wins.clone()).unwrap_or_default()
    }
}

pub fn title(h: isize) -> String {
    reg()
        .lock()
        .ok()
        .and_then(|r| r.wins.iter().find(|w| w.hwnd == h).map(|w| w.title.clone()))
        .unwrap_or_default()
}

pub fn icon(h: isize) -> Option<Pixels> {
    let aumid = reg()
        .lock()
        .ok()
        .and_then(|r| r.wins.iter().find(|w| w.hwnd == h).map(|w| w.aumid.clone()))?;
    crate::apps::icon(&aumid, 64)
}

pub fn foreground() -> isize {
    FOREGROUND.load(Ordering::Relaxed)
}

pub fn root_owner(h: isize) -> isize {
    h
}

pub fn exists(h: isize) -> bool {
    reg().lock().map(|r| r.wins.iter().any(|w| w.hwnd == h)).unwrap_or(false)
}

pub fn activate(h: isize) {
    send_cmd(WinCmd::Activate(h));
}

pub fn front(h: isize) {
    send_cmd(WinCmd::Activate(h));
}

pub fn let_forward() {}

pub fn landing(_h: isize, _x: i32, _y: i32) -> Option<Landing> {
    None
}

pub fn move_to(_h: isize, _l: &Landing) -> bool {
    false
}

pub fn minimize(h: isize) {
    send_cmd(WinCmd::Minimize(h, true));
}

pub fn resize(h: isize, up: bool) {
    send_cmd(WinCmd::Maximize(h, up));
}

pub fn close(h: isize) {
    send_cmd(WinCmd::Close(h));
}

pub fn toggle_all_minimized() -> bool {
    send_cmd(WinCmd::ToggleDesktop);
    true
}

pub fn hung(_h: isize) -> bool {
    false
}

pub fn is_shell(_pid: u32) -> bool {
    false
}

pub fn end_task(pid: u32) -> bool {
    if pid <= 1 {
        return false;
    }
    unsafe { libc::kill(pid as i32, libc::SIGTERM) == 0 }
}

pub fn end(pid: u32) -> bool {
    end_task(pid)
}

pub fn elevated(_pid: u32) -> bool {
    false
}

pub fn fullscreen(h: isize) -> Option<isize> {
    reg()
        .lock()
        .ok()
        .and_then(|r| r.fullscreen_by_win.iter().find(|(w, _)| *w == h).map(|(_, m)| *m))
}

pub fn reaches(_h: isize, _monitor: isize, _strip: (i32, i32, i32, i32)) -> bool {
    false
}

pub fn shell_overlay(_h: isize) -> bool {
    false
}

pub fn game_running() -> bool {
    false
}

pub fn listed_game(_exe: &str) -> bool {
    false
}

pub fn hide_bubble(_h: isize) {}

pub fn watch(post: Post<Change>) {
    if let Ok(mut r) = reg().lock() {
        r.watcher = Some(post);
    }
}

pub fn describe(exe: &str) -> String {
    crate::apps::sender_name(exe)
}
