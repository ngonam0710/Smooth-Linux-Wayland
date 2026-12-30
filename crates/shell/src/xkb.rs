//! Direct `libxkbcommon` FFI for full Wayland keyboard layout, modifier, keysym, and UTF-8 composition support.
use std::ffi::c_char;
use std::os::unix::io::{AsRawFd, BorrowedFd};
use std::ptr;

#[repr(C)]
struct XkbContext([u8; 0]);
#[repr(C)]
struct XkbKeymap([u8; 0]);
#[repr(C)]
struct XkbState([u8; 0]);

#[link(name = "xkbcommon")]
extern "C" {
    fn xkb_context_new(flags: u32) -> *mut XkbContext;
    fn xkb_context_unref(ctx: *mut XkbContext);
    fn xkb_keymap_new_from_buffer(
        ctx: *mut XkbContext,
        buffer: *const c_char,
        length: usize,
        format: u32,
        flags: u32,
    ) -> *mut XkbKeymap;
    fn xkb_keymap_unref(keymap: *mut XkbKeymap);
    fn xkb_state_new(keymap: *mut XkbKeymap) -> *mut XkbState;
    fn xkb_state_unref(state: *mut XkbState);
    fn xkb_state_update_mask(
        state: *mut XkbState,
        depressed_mods: u32,
        latched_mods: u32,
        locked_mods: u32,
        depressed_layout: u32,
        latched_layout: u32,
        locked_layout: u32,
    ) -> u32;
    fn xkb_state_key_get_one_sym(state: *mut XkbState, key: u32) -> u32;
    fn xkb_state_key_get_utf8(state: *mut XkbState, key: u32, buffer: *mut c_char, size: usize) -> i32;
    fn xkb_state_mod_name_is_active(state: *mut XkbState, name: *const c_char, kind: u32) -> i32;
}

const XKB_KEYMAP_FORMAT_TEXT_V1: u32 = 1;
const XKB_STATE_MODS_EFFECTIVE: u32 = 1 << 3;

#[derive(Clone, Copy, Debug, Default)]
pub struct ModState {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub logo: bool,
}

pub struct Xkb {
    ctx: *mut XkbContext,
    keymap: *mut XkbKeymap,
    state: *mut XkbState,
    pub mods: ModState,
}

impl Xkb {
    pub fn new() -> Self {
        let ctx = unsafe { xkb_context_new(0) };
        Self {
            ctx,
            keymap: ptr::null_mut(),
            state: ptr::null_mut(),
            mods: ModState::default(),
        }
    }

    pub fn load_keymap(&mut self, fd: BorrowedFd<'_>, size: u32) {
        if self.ctx.is_null() || size == 0 {
            return;
        }
        unsafe {
            let addr = libc::mmap(
                ptr::null_mut(),
                size as usize,
                libc::PROT_READ,
                libc::MAP_PRIVATE,
                fd.as_raw_fd(),
                0,
            );
            if addr == libc::MAP_FAILED {
                return;
            }
            let slice = std::slice::from_raw_parts(addr as *const u8, size as usize);
            let len = slice.iter().position(|&b| b == 0).unwrap_or(size as usize);
            let km = xkb_keymap_new_from_buffer(
                self.ctx,
                addr as *const c_char,
                len,
                XKB_KEYMAP_FORMAT_TEXT_V1,
                0,
            );
            libc::munmap(addr, size as usize);
            if km.is_null() {
                return;
            }
            let st = xkb_state_new(km);
            if st.is_null() {
                xkb_keymap_unref(km);
                return;
            }
            if !self.state.is_null() {
                xkb_state_unref(self.state);
            }
            if !self.keymap.is_null() {
                xkb_keymap_unref(self.keymap);
            }
            self.keymap = km;
            self.state = st;
        }
    }

    pub fn update_modifiers(&mut self, depressed: u32, latched: u32, locked: u32, group: u32) {
        if self.state.is_null() {
            return;
        }
        unsafe {
            xkb_state_update_mask(self.state, depressed, latched, locked, 0, 0, group);
            self.mods = ModState {
                shift: xkb_state_mod_name_is_active(self.state, b"Shift\0".as_ptr() as _, XKB_STATE_MODS_EFFECTIVE) > 0,
                ctrl: xkb_state_mod_name_is_active(self.state, b"Control\0".as_ptr() as _, XKB_STATE_MODS_EFFECTIVE) > 0,
                alt: xkb_state_mod_name_is_active(self.state, b"Mod1\0".as_ptr() as _, XKB_STATE_MODS_EFFECTIVE) > 0,
                logo: xkb_state_mod_name_is_active(self.state, b"Mod4\0".as_ptr() as _, XKB_STATE_MODS_EFFECTIVE) > 0,
            };
        }
    }

    /// Translate a Wayland evdev keycode (`raw_key`) into `(keysym, utf8_text)`.
    pub fn translate(&self, raw_key: u32) -> (u32, String) {
        if self.state.is_null() {
            return (0, String::new());
        }
        let xkb_key = raw_key + 8;
        unsafe {
            let sym = xkb_state_key_get_one_sym(self.state, xkb_key);
            let mut buf = [0u8; 64];
            let n = xkb_state_key_get_utf8(self.state, xkb_key, buf.as_mut_ptr() as *mut c_char, buf.len());
            let text = if n > 0 && (n as usize) < buf.len() {
                String::from_utf8_lossy(&buf[..n as usize])
                    .chars()
                    .filter(|c| !c.is_control())
                    .collect()
            } else {
                String::new()
            };
            (sym, text)
        }
    }
}

impl Drop for Xkb {
    fn drop(&mut self) {
        unsafe {
            if !self.state.is_null() {
                xkb_state_unref(self.state);
            }
            if !self.keymap.is_null() {
                xkb_keymap_unref(self.keymap);
            }
            if !self.ctx.is_null() {
                xkb_context_unref(self.ctx);
            }
        }
    }
}
