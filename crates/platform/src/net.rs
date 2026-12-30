//! NetworkManager (`nmcli`) Wi-Fi / Ethernet and BlueZ (`bluetoothctl`) integration for Pop!_OS.
use crate::Post;
use std::collections::HashSet;
use std::process::Command;
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Wifi {
    pub ssid: String,
    pub signal: u32,
    pub secure: bool,
    pub known: bool,
    pub connected: bool,
    pub profile: String,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Bluetooth {
    pub name: String,
    pub connected: bool,
    pub battery: Option<u8>,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Net {
    pub online: bool,
    pub name: String,
    pub wireless: bool,
    pub bars: u8,
    pub wifi: Option<bool>,
    pub bluetooth: Option<bool>,
    pub networks: Vec<Wifi>,
    pub scanning: bool,
    pub blocked: bool,
    pub failed: Option<String>,
    pub devices: Vec<Bluetooth>,
}

#[derive(Clone, Debug)]
pub enum Cmd {
    Refresh,
    Scan,
    Scanned(Instant),
    Devices,
    WifiPower(bool),
    BluetoothPower(bool),
    Connect(String, Option<String>),
    Check(String, u8, bool),
    Disconnect,
}

fn read_net(include_wifi_list: bool, include_bt_devices: bool, failed: Option<String>) -> Net {
    let mut net = Net {
        failed,
        ..Net::default()
    };

    // 1. Wi-Fi radio state
    if let Ok(out) = Command::new("nmcli").args(["radio", "wifi"]).output() {
        if out.status.success() {
            let s = String::from_utf8_lossy(&out.stdout).trim().to_lowercase();
            if s == "enabled" {
                net.wifi = Some(true);
            } else if s == "disabled" {
                net.wifi = Some(false);
            }
        }
    }

    // 2. Active connection(s)
    let mut saved_profiles = HashSet::new();
    if let Ok(out) = Command::new("nmcli").args(["-t", "-f", "NAME,TYPE,DEVICE", "connection", "show"]).output() {
        if out.status.success() {
            for line in String::from_utf8_lossy(&out.stdout).lines() {
                let cols: Vec<&str> = line.split(':').collect();
                if let Some(&name) = cols.first() {
                    saved_profiles.insert(name.to_string());
                }
            }
        }
    }

    if let Ok(out) = Command::new("nmcli").args(["-t", "-f", "NAME,TYPE,DEVICE", "connection", "show", "--active"]).output() {
        if out.status.success() {
            for line in String::from_utf8_lossy(&out.stdout).lines() {
                let cols: Vec<&str> = line.split(':').collect();
                if cols.len() >= 3 {
                    let (name, kind, dev) = (cols[0], cols[1], cols[2]);
                    if dev == "lo" || kind == "loopback" || kind == "bridge" {
                        continue;
                    }
                    net.online = true;
                    net.name = name.to_string();
                    net.wireless = kind.contains("wireless") || kind.contains("wifi");
                    net.bars = if net.wireless { 4 } else { 0 };
                    break;
                }
            }
        }
    }

    // 3. Available Wi-Fi networks
    if net.wifi == Some(true) && (include_wifi_list || net.wireless) {
        if let Ok(out) = Command::new("nmcli")
            .args(["-t", "-f", "IN-USE,SSID,SIGNAL,SECURITY", "device", "wifi", "list", "--rescan", "no"])
            .output()
        {
            if out.status.success() {
                let mut by_ssid: Vec<Wifi> = Vec::new();
                for line in String::from_utf8_lossy(&out.stdout).lines() {
                    // Note: SSID rarely has ':', split from ends for IN-USE, SIGNAL, SECURITY
                    let mut parts: Vec<&str> = line.split(':').collect();
                    if parts.len() < 4 {
                        continue;
                    }
                    let in_use = parts.remove(0).trim() == "*";
                    let security = parts.pop().unwrap_or("").trim();
                    let sig_str = parts.pop().unwrap_or("0").trim();
                    let ssid = parts.join(":").replace("\\:", ":");
                    if ssid.trim().is_empty() {
                        continue;
                    }
                    let signal: u32 = sig_str.parse().unwrap_or(0);
                    if in_use {
                        net.online = true;
                        net.wireless = true;
                        net.name = ssid.clone();
                        net.bars = match signal {
                            0..=20 => 1,
                            21..=45 => 2,
                            46..=72 => 3,
                            _ => 4,
                        };
                    }
                    let known = in_use || saved_profiles.contains(&ssid);
                    let secure = !security.is_empty() && security != "--";
                    if let Some(ex) = by_ssid.iter_mut().find(|w| w.ssid == ssid) {
                        ex.signal = ex.signal.max(signal);
                        ex.connected |= in_use;
                        ex.known |= known;
                    } else {
                        by_ssid.push(Wifi {
                            profile: ssid.clone(),
                            ssid,
                            signal,
                            secure,
                            known,
                            connected: in_use,
                        });
                    }
                }
                by_ssid.sort_by(|a, b| b.connected.cmp(&a.connected).then_with(|| b.signal.cmp(&a.signal)));
                net.networks = by_ssid;
            }
        }
    }

    // 4. Bluetooth status & paired devices
    if let Ok(out) = Command::new("bluetoothctl").arg("show").output() {
        if out.status.success() {
            let text = String::from_utf8_lossy(&out.stdout);
            if text.contains("Powered: yes") {
                net.bluetooth = Some(true);
            } else if text.contains("Powered: no") {
                net.bluetooth = Some(false);
            }
        }
    }
    if net.bluetooth == Some(true) && include_bt_devices {
        if let Ok(out) = Command::new("bluetoothctl").arg("devices").output() {
            if out.status.success() {
                for line in String::from_utf8_lossy(&out.stdout).lines() {
                    // Format: "Device AA:BB:CC:DD:EE:FF Headphones"
                    let mut it = line.splitn(3, ' ');
                    if it.next() != Some("Device") {
                        continue;
                    }
                    let Some(mac) = it.next() else { continue };
                    let name = it.next().unwrap_or(mac).trim().to_string();
                    let mut connected = false;
                    let mut battery = None;
                    if let Ok(info) = Command::new("bluetoothctl").args(["info", mac]).output() {
                        let s = String::from_utf8_lossy(&info.stdout);
                        connected = s.contains("Connected: yes");
                        for l in s.lines() {
                            if let Some(rest) = l.trim().strip_prefix("Battery Percentage:") {
                                if let Some(lp) = rest.find('(') {
                                    let num: String = rest[lp + 1..].chars().take_while(|c| c.is_ascii_digit()).collect();
                                    battery = num.parse().ok();
                                }
                            }
                        }
                    }
                    net.devices.push(Bluetooth { name, connected, battery });
                }
            }
        }
    }

    net
}

pub fn start(post: Post<Net>) -> Sender<Cmd> {
    let (tx, rx) = channel::<Cmd>();
    crate::util::thread("network", move || {
        let mut failed: Option<String> = None;
        let mut show_wifi = false;
        let mut show_bt = false;
        post(read_net(false, false, None));

        loop {
            match rx.recv_timeout(Duration::from_secs(8)) {
                Ok(cmd) => {
                    match cmd {
                        Cmd::Refresh => {}
                        Cmd::Scan | Cmd::Scanned(_) => {
                            show_wifi = true;
                            let mut scanning = read_net(true, show_bt, failed.clone());
                            scanning.scanning = true;
                            post(scanning);
                            let _ = Command::new("nmcli").args(["device", "wifi", "rescan"]).output();
                        }
                        Cmd::Devices => {
                            show_bt = true;
                        }
                        Cmd::WifiPower(on) => {
                            let _ = Command::new("nmcli").args(["radio", "wifi", if on { "on" } else { "off" }]).status();
                        }
                        Cmd::BluetoothPower(on) => {
                            let _ = Command::new("bluetoothctl").args(["power", if on { "on" } else { "off" }]).status();
                        }
                        Cmd::Connect(target, password) => {
                            // Could be a Wi-Fi SSID or a Bluetooth device name
                            let is_bt = Command::new("bluetoothctl")
                                .arg("devices")
                                .output()
                                .ok()
                                .and_then(|o| {
                                    String::from_utf8_lossy(&o.stdout)
                                        .lines()
                                        .find(|l| l.ends_with(&format!(" {target}")))
                                        .and_then(|l| l.split_whitespace().nth(1).map(String::from))
                                });
                            if let Some(mac) = is_bt {
                                let _ = Command::new("bluetoothctl").args(["connect", &mac]).status();
                            } else {
                                let ok = match password {
                                    Some(pw) if !pw.is_empty() => Command::new("nmcli")
                                        .args(["device", "wifi", "connect", &target, "password", &pw])
                                        .status()
                                        .is_ok_and(|s| s.success()),
                                    _ => Command::new("nmcli")
                                        .args(["connection", "up", &target])
                                        .status()
                                        .is_ok_and(|s| s.success())
                                        || Command::new("nmcli")
                                            .args(["device", "wifi", "connect", &target])
                                            .status()
                                            .is_ok_and(|s| s.success()),
                                };
                                failed = (!ok).then_some(target);
                            }
                        }
                        Cmd::Disconnect => {
                            if let Ok(out) = Command::new("nmcli").args(["-t", "-f", "NAME,TYPE", "connection", "show", "--active"]).output() {
                                for line in String::from_utf8_lossy(&out.stdout).lines() {
                                    if line.contains("wireless") || line.contains("wifi") {
                                        if let Some(name) = line.split(':').next() {
                                            let _ = Command::new("nmcli").args(["connection", "down", name]).status();
                                        }
                                    }
                                }
                            }
                        }
                        Cmd::Check(_, _, _) => {}
                    }
                    post(read_net(show_wifi, show_bt, failed.clone()));
                }
                Err(RecvTimeoutError::Timeout) => {
                    post(read_net(show_wifi, show_bt, failed.clone()));
                }
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
    });
    tx
}
