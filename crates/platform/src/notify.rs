//! Freedesktop `org.freedesktop.Notifications` listener via `dbus-monitor`.
use crate::Post;
use smooth_core::toast::Face;
use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};

#[derive(Clone, Debug, PartialEq)]
pub struct Note {
    pub id: u32,
    pub app: String,
    pub aumid: String,
    pub title: String,
    pub body: String,
    pub at: i64,
    pub face: Option<Face>,
    pub link: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Denied,
    All(Vec<Note>, Vec<u32>),
}

#[derive(Clone, Copy, Debug)]
pub enum Cmd {
    Look,
    Remove(u32),
    Clear,
}

pub fn start(post: Post<Event>) -> Sender<Cmd> {
    let (tx, rx) = channel::<Cmd>();
    let list: Arc<Mutex<Vec<Note>>> = Arc::new(Mutex::new(Vec::new()));
    post(Event::All(Vec::new(), Vec::new()));

    // Command handler thread
    {
        let list = list.clone();
        let post = post.clone();
        crate::util::thread("notify-cmd", move || {
            while let Ok(cmd) = rx.recv() {
                let snapshot = {
                    let mut notes = list.lock().unwrap();
                    match cmd {
                        Cmd::Look => {}
                        Cmd::Remove(id) => notes.retain(|n| n.id != id),
                        Cmd::Clear => notes.clear(),
                    }
                    notes.clone()
                };
                post(Event::All(snapshot, Vec::new()));
            }
        });
    }

    // D-Bus notification stream monitor
    crate::util::thread("notify-dbus", move || {
        let Ok(mut child) = Command::new("dbus-monitor")
            .args(["--session", "interface='org.freedesktop.Notifications',member='Notify'"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
        else {
            return;
        };
        let Some(stdout) = child.stdout.take() else { return };
        let reader = BufReader::new(stdout);
        let mut strings: Vec<String> = Vec::new();
        let mut in_notify = false;
        let mut next_id = 1u32;

        for line in reader.lines().map_while(Result::ok) {
            let t = line.trim();
            if t.contains("member=Notify") {
                in_notify = true;
                strings.clear();
            } else if in_notify {
                if let Some(rest) = t.strip_prefix("string \"") {
                    if let Some(val) = rest.strip_suffix('"') {
                        strings.push(val.to_string());
                    }
                } else if t.starts_with("int32 ") && strings.len() >= 4 {
                    // Notify signature: (app_name: s, replaces_id: u, app_icon: s, summary: s, body: s, actions: as, hints: a{sv}, expire_timeout: i)
                    let app = strings.first().cloned().unwrap_or_default();
                    let icon = strings.get(1).cloned().unwrap_or_default();
                    let title = strings.get(2).cloned().unwrap_or_default();
                    let body = strings.get(3).cloned().unwrap_or_default();
                    in_notify = false;
                    if !title.is_empty() || !body.is_empty() {
                        let id = next_id;
                        next_id = next_id.wrapping_add(1).max(1);
                        let note = Note {
                            id,
                            aumid: if icon.is_empty() { app.clone() } else { icon },
                            app,
                            title,
                            body,
                            at: crate::util::now(),
                            face: None,
                            link: None,
                        };
                        let snapshot = {
                            let mut notes = list.lock().unwrap();
                            notes.insert(0, note);
                            notes.truncate(50);
                            notes.clone()
                        };
                        post(Event::All(snapshot, vec![id]));
                    }
                }
            }
        }
    });

    tx
}
