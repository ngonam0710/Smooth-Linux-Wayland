//! Global shortcut flags and IPC key triggers on Wayland.
use crate::Post;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Start,
    Quick,
    Notes,
    Volume,
    Tray,
    Clips,
    Digit(u8, bool),
    Tab(bool),
    AltUp,
    VolumeStep(i32),
    Mute,
}

pub static WIN_ONLY: AtomicBool = AtomicBool::new(true);
pub static WIN: AtomicBool = AtomicBool::new(true);
pub static ALT_TAB: AtomicBool = AtomicBool::new(true);
pub static VOLUME: AtomicBool = AtomicBool::new(true);
pub static CLIPS: AtomicBool = AtomicBool::new(true);
pub static NOTES: AtomicBool = AtomicBool::new(true);
pub static SWITCHING: AtomicBool = AtomicBool::new(false);

static LAST_SNIP: AtomicU64 = AtomicU64::new(0);

pub fn mark_snip() {
    LAST_SNIP.store(crate::util::now().max(0) as u64, Ordering::Relaxed);
}

pub fn since_snip() -> Option<u64> {
    let t = LAST_SNIP.load(Ordering::Relaxed);
    if t == 0 {
        None
    } else {
        Some((crate::util::now().max(0) as u64).saturating_sub(t))
    }
}

pub fn paste() {}

pub fn busy() -> bool {
    false
}

pub fn start(_post: Post<Key>) {}

pub fn stop() {}
