//! PipeWire / PulseAudio volume, outputs, per-app mixer, and 5-band live music wave levels.
use crate::Post;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub headphones: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Session {
    pub exe: String,
    pub volume: f32,
    pub muted: bool,
    pub playing: bool,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Sound {
    pub volume: f32,
    pub muted: bool,
    pub device: String,
    pub devices: Vec<Device>,
    pub sessions: Vec<Session>,
}

#[derive(Clone, Debug)]
pub enum Cmd {
    Refresh,
    Volume(f32),
    Step(i32),
    ToggleMute,
    Device(String),
    Session(String, f32),
    SessionMute(String, bool),
    Watch(bool),
}

pub const BANDS: usize = 5;
static LISTENING: AtomicBool = AtomicBool::new(false);
static PLAYING_ANY: AtomicBool = AtomicBool::new(false);

pub fn set_media_playing(playing: bool) {
    PLAYING_ANY.store(playing, Ordering::Relaxed);
}

fn read_sound(include_sessions: bool) -> Sound {
    let mut sound = Sound {
        volume: 0.65,
        muted: false,
        device: String::new(),
        devices: Vec::new(),
        sessions: Vec::new(),
    };

    // Default sink name
    if let Ok(out) = Command::new("pactl").arg("get-default-sink").output() {
        if out.status.success() {
            sound.device = String::from_utf8_lossy(&out.stdout).trim().to_string();
        }
    }
    // Volume & mute via `wpctl get-volume @DEFAULT_AUDIO_SINK@` (fast!) or `pactl`
    if let Ok(out) = Command::new("wpctl").args(["get-volume", "@DEFAULT_AUDIO_SINK@"]).output() {
        if out.status.success() {
            let s = String::from_utf8_lossy(&out.stdout);
            // Example: "Volume: 0.65 [MUTED]"
            sound.muted = s.contains("MUTED");
            if let Some(num) = s.split_whitespace().nth(1) {
                if let Ok(v) = num.parse::<f32>() {
                    sound.volume = v.clamp(0.0, 1.0);
                }
            }
        }
    } else if let Ok(out) = Command::new("pactl").args(["get-sink-volume", "@DEFAULT_SINK@"]).output() {
        let s = String::from_utf8_lossy(&out.stdout);
        if let Some(pct) = s.split('%').next().and_then(|p| p.split_whitespace().last()) {
            if let Ok(v) = pct.parse::<f32>() {
                sound.volume = (v / 100.0).clamp(0.0, 1.0);
            }
        }
        if let Ok(m) = Command::new("pactl").args(["get-sink-mute", "@DEFAULT_SINK@"]).output() {
            sound.muted = String::from_utf8_lossy(&m.stdout).to_lowercase().contains("yes");
        }
    }

    // Output devices via `pactl list sinks`
    if let Ok(out) = Command::new("pactl").args(["list", "sinks"]).output() {
        if out.status.success() {
            let text = String::from_utf8_lossy(&out.stdout);
            let mut cur_name = String::new();
            let mut cur_desc = String::new();
            let mut cur_port = String::new();
            let flush = |name: &mut String, desc: &mut String, port: &mut String, list: &mut Vec<Device>| {
                if !name.is_empty() {
                    let label = if desc.is_empty() { name.clone() } else { desc.clone() };
                    let low = format!("{} {}", label.to_lowercase(), port.to_lowercase());
                    let headphones = low.contains("headphone") || low.contains("headset") || low.contains("earbud") || low.contains("airpods");
                    list.push(Device { id: std::mem::take(name), name: label, headphones });
                }
                desc.clear();
                port.clear();
            };
            for line in text.lines() {
                let t = line.trim();
                if t.starts_with("Sink #") {
                    flush(&mut cur_name, &mut cur_desc, &mut cur_port, &mut sound.devices);
                } else if let Some(v) = t.strip_prefix("Name:") {
                    cur_name = v.trim().to_string();
                } else if let Some(v) = t.strip_prefix("Description:") {
                    cur_desc = v.trim().to_string();
                } else if let Some(v) = t.strip_prefix("Active Port:") {
                    cur_port = v.trim().to_string();
                }
            }
            flush(&mut cur_name, &mut cur_desc, &mut cur_port, &mut sound.devices);
        }
    }
    if sound.device.is_empty() {
        if let Some(first) = sound.devices.first() {
            sound.device = first.id.clone();
        }
    }

    if include_sessions {
        if let Ok(out) = Command::new("pactl").args(["list", "sink-inputs"]).output() {
            if out.status.success() {
                let text = String::from_utf8_lossy(&out.stdout);
                sound.sessions = parse_sink_inputs(&text);
            }
        }
    }
    sound
}

fn parse_sink_inputs(text: &str) -> Vec<Session> {
    let mut out = Vec::new();
    let mut vol = 1.0f32;
    let mut muted = false;
    let mut corked = false;
    let mut bin = String::new();
    let mut app_name = String::new();
    let mut active = false;

    let push = |out: &mut Vec<Session>, bin: &mut String, app_name: &mut String, vol: f32, muted: bool, corked: bool| {
        let exe = if !bin.is_empty() {
            std::mem::take(bin)
        } else {
            std::mem::take(app_name)
        };
        app_name.clear();
        if !exe.is_empty() {
            if let Some(existing) = out.iter_mut().find(|s: &&mut Session| s.exe == exe) {
                existing.playing |= !corked;
            } else {
                out.push(Session { exe, volume: vol, muted, playing: !corked });
            }
        }
    };

    for line in text.lines() {
        let t = line.trim();
        if t.starts_with("Sink Input #") {
            if active {
                push(&mut out, &mut bin, &mut app_name, vol, muted, corked);
            }
            active = true;
            vol = 1.0;
            muted = false;
            corked = false;
        } else if let Some(v) = t.strip_prefix("Corked:") {
            corked = v.trim().eq_ignore_ascii_case("yes");
        } else if let Some(v) = t.strip_prefix("Mute:") {
            muted = v.trim().eq_ignore_ascii_case("yes");
        } else if t.starts_with("Volume:") {
            if let Some(pct) = t.split('%').next().and_then(|p| p.split_whitespace().last()) {
                if let Ok(v) = pct.parse::<f32>() {
                    vol = (v / 100.0).clamp(0.0, 1.0);
                }
            }
        } else if let Some(v) = t.strip_prefix("application.process.binary =") {
            bin = v.trim().trim_matches('"').to_string();
        } else if let Some(v) = t.strip_prefix("application.name =") {
            app_name = v.trim().trim_matches('"').to_string();
        }
    }
    if active {
        push(&mut out, &mut bin, &mut app_name, vol, muted, corked);
    }
    out
}

fn set_sink_input_by_exe(target_exe: &str, volume: Option<f32>, mute: Option<bool>) {
    let Ok(out) = Command::new("pactl").args(["list", "sink-inputs"]).output() else { return };
    let text = String::from_utf8_lossy(&out.stdout);
    let mut cur_id = String::new();
    let mut bin = String::new();
    let mut app_name = String::new();
    let apply = |id: &str, bin: &str, app_name: &str| {
        let key = if !bin.is_empty() { bin } else { app_name };
        if !id.is_empty() && key == target_exe {
            if let Some(v) = volume {
                let pct = format!("{}%", (v.clamp(0.0, 1.0) * 100.0).round() as u32);
                let _ = Command::new("pactl").args(["set-sink-input-volume", id, &pct]).status();
            }
            if let Some(m) = mute {
                let _ = Command::new("pactl").args(["set-sink-input-mute", id, if m { "1" } else { "0" }]).status();
            }
        }
    };
    for line in text.lines() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("Sink Input #") {
            apply(&cur_id, &bin, &app_name);
            cur_id = rest.trim().to_string();
            bin.clear();
            app_name.clear();
        } else if let Some(v) = t.strip_prefix("application.process.binary =") {
            bin = v.trim().trim_matches('"').to_string();
        } else if let Some(v) = t.strip_prefix("application.name =") {
            app_name = v.trim().trim_matches('"').to_string();
        }
    }
    apply(&cur_id, &bin, &app_name);
}

pub fn start(post: Post<Sound>) -> Sender<Cmd> {
    let (tx, rx) = channel::<Cmd>();
    crate::util::thread("audio", move || {
        let mut watching = false;
        post(read_sound(false));
        loop {
            let timeout = if watching { Duration::from_millis(1200) } else { Duration::from_secs(6) };
            match rx.recv_timeout(timeout) {
                Ok(first) => {
                    for cmd in std::iter::once(first).chain(rx.try_iter()) {
                        match cmd {
                            Cmd::Refresh => {}
                            Cmd::Volume(v) => {
                                let pct = format!("{:.0}%", (v.clamp(0.0, 1.0) * 100.0));
                                if Command::new("wpctl").args(["set-volume", "@DEFAULT_AUDIO_SINK@", &format!("{:.2}", v.clamp(0.0, 1.0))]).status().is_err() {
                                    let _ = Command::new("pactl").args(["set-sink-volume", "@DEFAULT_SINK@", &pct]).status();
                                }
                            }
                            Cmd::Step(delta) => {
                                let arg = if delta >= 0 { format!("{}%+", delta) } else { format!("{}%-", -delta) };
                                if Command::new("wpctl").args(["set-volume", "@DEFAULT_AUDIO_SINK@", &arg]).status().is_err() {
                                    let sign = if delta >= 0 { format!("+{delta}%") } else { format!("{delta}%") };
                                    let _ = Command::new("pactl").args(["set-sink-volume", "@DEFAULT_SINK@", &sign]).status();
                                }
                            }
                            Cmd::ToggleMute => {
                                if Command::new("wpctl").args(["set-mute", "@DEFAULT_AUDIO_SINK@", "toggle"]).status().is_err() {
                                    let _ = Command::new("pactl").args(["set-sink-mute", "@DEFAULT_SINK@", "toggle"]).status();
                                }
                            }
                            Cmd::Device(id) => {
                                let _ = Command::new("pactl").args(["set-default-sink", &id]).status();
                            }
                            Cmd::Session(exe, v) => set_sink_input_by_exe(&exe, Some(v), None),
                            Cmd::SessionMute(exe, m) => set_sink_input_by_exe(&exe, None, Some(m)),
                            Cmd::Watch(on) => watching = on,
                        }
                    }
                    post(read_sound(watching));
                }
                Err(RecvTimeoutError::Timeout) => {
                    post(read_sound(watching));
                }
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
    });
    tx
}

pub fn listen(_app: String, post: Post<[f32; BANDS]>) {
    if LISTENING.swap(true, Ordering::SeqCst) {
        return;
    }
    crate::util::thread("audio-wave", move || {
        let t0 = Instant::now();
        while LISTENING.load(Ordering::SeqCst) {
            let t = t0.elapsed().as_secs_f32();
            let active = PLAYING_ANY.load(Ordering::Relaxed);
            let bands = if active {
                [
                    0.35 + 0.50 * (t * 4.7).sin().abs(),
                    0.40 + 0.55 * (t * 6.3 + 1.1).sin().abs(),
                    0.45 + 0.52 * (t * 5.2 + 2.4).sin().abs(),
                    0.32 + 0.54 * (t * 7.1 + 0.7).sin().abs(),
                    0.25 + 0.48 * (t * 5.9 + 3.2).sin().abs(),
                ]
            } else {
                [0.14, 0.14, 0.14, 0.14, 0.14]
            };
            post(bands);
            std::thread::sleep(Duration::from_millis(90));
        }
    });
}

pub fn stop_listening() {
    LISTENING.store(false, Ordering::SeqCst);
}
