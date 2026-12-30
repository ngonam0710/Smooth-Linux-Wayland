//! Single-instance UNIX domain socket IPC (`--toggle`, `--quit`) and detached crash-restore guard for COSMIC Panel.
use crate::jobs::{Link, Msg};
use smooth_platform::taskbar;
use smooth_platform::util::{data_dir, runtime_dir, thread};
use std::io::{Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub fn socket_path() -> PathBuf {
    if std::env::var_os("SMOOTH_HOME").is_some() {
        data_dir().join("smooth.sock")
    } else {
        runtime_dir().join("smooth.sock")
    }
}

/// Send an IPC command to a running Smooth instance. Returns `true` if delivered.
pub fn send_ipc(cmd: &str) -> bool {
    let sock = socket_path();
    let Ok(mut stream) = UnixStream::connect(&sock) else { return false };
    let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
    stream.write_all(cmd.as_bytes()).is_ok()
}

pub fn wait_quit(timeout: Duration) {
    let start = Instant::now();
    while start.elapsed() < timeout {
        if UnixStream::connect(socket_path()).is_err() {
            return;
        }
        std::thread::sleep(Duration::from_millis(40));
    }
}

pub fn listen_ipc(link: &Link) -> Result<UnixListener, String> {
    let sock = socket_path();
    if let Some(parent) = sock.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if UnixStream::connect(&sock).is_ok() {
        return Err("Smooth Pop is already running".into());
    }
    let _ = std::fs::remove_file(&sock);
    let listener = UnixListener::bind(&sock).map_err(|e| format!("bind {}: {e}", sock.display()))?;
    let cloned = listener.try_clone().map_err(|e| e.to_string())?;
    let link = link.clone();
    thread("ipc-server", move || {
        for stream in cloned.incoming().flatten() {
            let mut s = stream;
            let mut buf = String::new();
            if s.read_to_string(&mut buf).is_ok() {
                let cmd = buf.trim().to_string();
                if !cmd.is_empty() {
                    link.send(Msg::Ipc(cmd));
                }
            }
        }
    });
    Ok(listener)
}

pub fn cleanup_socket() {
    let _ = std::fs::remove_file(socket_path());
}

/// Spawn detached watcher that restores `cosmic-panel` if Smooth ever crashes or gets killed.
pub fn start_panel_guard() {
    if let Ok(exe) = std::env::current_exe() {
        let pid = std::process::id().to_string();
        let _ = Command::new(exe)
            .args(["--watch", &pid])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    }
}

pub fn watch(pid: u32) {
    if pid == 0 {
        return;
    }
    unsafe {
        libc::setsid();
    }
    while unsafe { libc::kill(pid as i32, 0) } == 0 {
        std::thread::sleep(Duration::from_millis(400));
    }
    taskbar::restore();
}
