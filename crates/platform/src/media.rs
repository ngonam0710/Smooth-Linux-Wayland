//! MPRIS2 media playback state and transport controls via `playerctl`.
use crate::image::{self, Pixels};
use crate::Post;
use std::collections::HashMap;
use std::process::Command;
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Clone, Debug)]
pub struct Track {
    pub app: String,
    pub title: String,
    pub artist: String,
    pub cover: Option<Arc<Pixels>>,
    pub playing: bool,
    pub position: f64,
    pub duration: f64,
    pub at: Instant,
    pub can_next: bool,
    pub can_prev: bool,
    pub can_seek: bool,
    pub sources: usize,
}

impl Track {
    pub fn now(&self) -> f64 {
        let p = self.position + if self.playing { self.at.elapsed().as_secs_f64() } else { 0.0 };
        if self.duration > 0.0 {
            p.min(self.duration)
        } else {
            p
        }
    }
}

impl PartialEq for Track {
    fn eq(&self, o: &Self) -> bool {
        let same_cover = match (&self.cover, &o.cover) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (a, b) => a.is_none() && b.is_none(),
        };
        same_cover
            && (&self.app, &self.title, &self.artist, self.playing, self.duration, self.can_next, self.can_prev, self.can_seek, self.sources)
                == (&o.app, &o.title, &o.artist, o.playing, o.duration, o.can_next, o.can_prev, o.can_seek, o.sources)
            && (self.now() - o.now()).abs() < 1.5
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Cmd {
    Sessions,
    Changed,
    Song,
    Toggle,
    Next,
    Prev,
    Seek(f64),
    Other,
    Players,
    Preview(u64, Button),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Button {
    Previous,
    Play,
    Pause,
    Next,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Player {
    pub key: u64,
    pub app: String,
    pub playing: bool,
    pub can_play_pause: bool,
    pub can_prev: bool,
    pub can_next: bool,
}

fn list_players() -> Vec<String> {
    let Ok(out) = Command::new("playerctl").arg("-l").output() else { return Vec::new() };
    if !out.status.success() {
        return Vec::new();
    }
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.contains("No players"))
        .map(String::from)
        .collect()
}

fn read_player(
    name: &str,
    sources: usize,
    art_cache: &mut HashMap<String, Option<Arc<Pixels>>>,
) -> Option<(Track, Player)> {
    let fmt = "{{status}}\t{{title}}\t{{artist}}\t{{position}}\t{{mpris:length}}\t{{mpris:artUrl}}";
    let out = Command::new("playerctl").args(["-p", name, "metadata", "--format", fmt]).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let line = String::from_utf8_lossy(&out.stdout);
    let parts: Vec<&str> = line.trim_end_matches(['\r', '\n']).split('\t').collect();
    if parts.len() < 2 {
        return None;
    }
    let status = parts[0].trim();
    let title = parts.get(1).copied().unwrap_or("").trim().to_string();
    if title.is_empty() {
        return None;
    }
    let artist = parts.get(2).copied().unwrap_or("").trim().to_string();
    let pos_us: f64 = parts.get(3).and_then(|s| s.trim().parse().ok()).unwrap_or(0.0);
    let len_us: f64 = parts.get(4).and_then(|s| s.trim().parse().ok()).unwrap_or(0.0);
    let art_url = parts.get(5).copied().unwrap_or("").trim();

    let cover = if art_url.is_empty() {
        None
    } else if let Some(cached) = art_cache.get(art_url) {
        cached.clone()
    } else {
        let loaded = load_art(art_url).map(Arc::new);
        if art_cache.len() > 24 {
            art_cache.clear();
        }
        art_cache.insert(art_url.to_string(), loaded.clone());
        loaded
    };

    let app = name.split('.').next().unwrap_or(name).to_string();
    let playing = status.eq_ignore_ascii_case("Playing");
    let key = name.bytes().fold(14695981039346656037u64, |h, b| (h ^ b as u64).wrapping_mul(1099511628211));

    let track = Track {
        app: app.clone(),
        title,
        artist,
        cover,
        playing,
        position: (pos_us / 1_000_000.0).max(0.0),
        duration: (len_us / 1_000_000.0).max(0.0),
        at: Instant::now(),
        can_next: true,
        can_prev: true,
        can_seek: len_us > 0.0,
        sources,
    };
    let player = Player {
        key,
        app,
        playing,
        can_play_pause: true,
        can_prev: true,
        can_next: true,
    };
    Some((track, player))
}

fn load_art(url: &str) -> Option<Pixels> {
    if let Some(path) = url.strip_prefix("file://") {
        let decoded = percent_decode(path);
        return image::load(&decoded, 256).ok();
    }
    if url.starts_with("https://") || url.starts_with("http://") {
        let bytes = crate::web::fetch(url, 4 * 1024 * 1024, |_| {}).ok()?;
        return image::decode(&bytes, 256).ok();
    }
    None
}

fn percent_decode(s: &str) -> String {
    let mut bytes = Vec::with_capacity(s.len());
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                bytes.push(v);
                i += 3;
                continue;
            }
        }
        bytes.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

pub fn start(post: Post<Option<Track>>, post_players: Post<Vec<Player>>) -> Sender<Cmd> {
    let (tx, rx) = channel::<Cmd>();
    crate::util::thread("media", move || {
        let mut chosen_idx: usize = 0;
        let mut art_cache: HashMap<String, Option<Arc<Pixels>>> = HashMap::new();
        let mut last_track: Option<Track> = None;
        let mut last_players: Vec<Player> = Vec::new();

        loop {
            let names = list_players();
            let mut tracks = Vec::new();
            let mut players = Vec::new();
            let mut name_by_key = HashMap::new();

            for n in &names {
                if let Some((t, p)) = read_player(n, names.len(), &mut art_cache) {
                    name_by_key.insert(p.key, n.clone());
                    tracks.push((n.clone(), t));
                    players.push(p);
                }
            }

            if chosen_idx >= tracks.len() {
                chosen_idx = 0;
            }
            // Prefer an actively playing source unless the user explicitly rotated with `Other`.
            if tracks.get(chosen_idx).is_some_and(|(_, t)| !t.playing) {
                if let Some(active) = tracks.iter().position(|(_, t)| t.playing) {
                    chosen_idx = active;
                }
            }

            let cur_name = tracks.get(chosen_idx).map(|(n, _)| n.clone());
            let cur_track = tracks.get(chosen_idx).map(|(_, t)| t.clone());
            crate::audio::set_media_playing(cur_track.as_ref().is_some_and(|t| t.playing));

            if cur_track != last_track {
                last_track = cur_track.clone();
                post(cur_track);
            }
            if players != last_players {
                last_players = players.clone();
                post_players(players);
            }

            match rx.recv_timeout(Duration::from_millis(1500)) {
                Ok(cmd) => match cmd {
                    Cmd::Toggle => {
                        if let Some(p) = &cur_name {
                            let _ = Command::new("playerctl").args(["-p", p, "play-pause"]).status();
                        }
                    }
                    Cmd::Next => {
                        if let Some(p) = &cur_name {
                            let _ = Command::new("playerctl").args(["-p", p, "next"]).status();
                        }
                    }
                    Cmd::Prev => {
                        if let Some(p) = &cur_name {
                            let _ = Command::new("playerctl").args(["-p", p, "previous"]).status();
                        }
                    }
                    Cmd::Seek(sec) => {
                        if let Some(p) = &cur_name {
                            let _ = Command::new("playerctl").args(["-p", p, "position", &format!("{sec:.2}")]).status();
                        }
                    }
                    Cmd::Other => {
                        if !tracks.is_empty() {
                            chosen_idx = (chosen_idx + 1) % tracks.len();
                        }
                    }
                    Cmd::Preview(key, btn) => {
                        if let Some(p) = name_by_key.get(&key) {
                            let action = match btn {
                                Button::Previous => "previous",
                                Button::Play => "play",
                                Button::Pause => "pause",
                                Button::Next => "next",
                            };
                            let _ = Command::new("playerctl").args(["-p", p, action]).status();
                        }
                    }
                    Cmd::Sessions | Cmd::Changed | Cmd::Song | Cmd::Players => {}
                },
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
    });
    tx
}
