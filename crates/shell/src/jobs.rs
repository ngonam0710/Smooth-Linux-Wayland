//! Background worker jobs: files, network feeds, Open-Meteo weather, `.ics` calendars, AI plan limits, icons, wallpapers.
use smooth_core::agents::Agent;
use smooth_core::color::Color;
use smooth_core::date::{self, Date};
use smooth_core::feeds::{self, Town, Weather};
use smooth_core::i18n::tr;
use smooth_core::ics::{self, Event};
use smooth_core::stash::{is_shot, Picture, StashKind};
use smooth_core::usage::{self, Plan};
use smooth_platform as os;
use smooth_platform::image::Pixels;
use smooth_platform::util::{config_root, data_dir, home_dir, thread, to_local};
use smooth_platform::Post;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Instant;

pub enum Msg {
    Key(os::keys::Key),
    Ipc(String),
    Track(Option<os::media::Track>),
    Players(Vec<os::media::Player>),
    Levels([f32; os::audio::BANDS]),
    Sound(os::audio::Sound),
    Net(os::net::Net),
    Screens(Vec<os::power::Screen>),
    Schemes((Option<os::power::Mode>, Vec<os::power::Plan>)),
    InUse(os::privacy::InUse),
    Notes(os::notify::Event),
    Tray(os::tray::Event),
    Windows(os::wins::Change),
    Stats(os::stats::Stats, Option<Vec<os::stats::Process>>),
    Copied(Copied),
    Dropped(Copied),
    Icon(String, Option<Pixels>),
    Uninstalled(String, String, Result<(), String>),
    Apps(Vec<os::apps::App>),
    AppsChanged,
    Pins(Vec<smooth_core::tasks::Shortcut>),
    Name(String, String),
    Recent(Vec<(String, String)>),
    Files(String, Vec<os::files::Hit>),
    Weather(Option<Weather>),
    Towns(Vec<Town>),
    Events(Vec<Event>),
    Github(Vec<(Date, u8, u32)>),
    Limits(Vec<Plan>, Found),
    Release(crate::update::Answer),
    Fetched(f32),
    Updated(Result<(), String>),
    Agents(Option<Vec<Agent>>),
    Wallpaper(Pixels, Option<Color>, Vec<(isize, Pixels)>),
    Wallpapers(Vec<String>),
    ChosenIcon(String, String),
    Picked(Option<(Color, i32, i32, bool)>),
}

#[derive(Clone)]
pub struct Link {
    tx: Sender<Msg>,
    pub host: isize,
    woken: Arc<AtomicBool>,
    wake_fn: Arc<dyn Fn() + Send + Sync>,
}

impl Link {
    pub fn new(host: isize, wake_fn: Arc<dyn Fn() + Send + Sync>) -> (Link, Receiver<Msg>) {
        let (tx, rx) = channel();
        (
            Link {
                tx,
                host,
                woken: Arc::new(AtomicBool::new(false)),
                wake_fn,
            },
            rx,
        )
    }

    pub fn send(&self, m: Msg) {
        let _ = self.tx.send(m);
        if !self.woken.swap(true, SeqCst) {
            (self.wake_fn)();
        }
    }

    pub fn awake(&self) {
        self.woken.store(false, SeqCst);
    }

    pub fn post<T: 'static>(&self, wrap: fn(T) -> Msg) -> Post<T> {
        let me = self.clone();
        Arc::new(move |v| me.send(wrap(v)))
    }
}

pub struct Loader(Sender<(String, Option<isize>)>);

impl Loader {
    pub fn new(link: &Link) -> Loader {
        let (tx, rx) = channel::<(String, Option<isize>)>();
        let rx = Arc::new(Mutex::new(rx));
        for _ in 0..3 {
            let (rx, link) = (rx.clone(), link.clone());
            thread("pictures", move || loop {
                let Ok((key, window)) = rx.lock().unwrap().recv() else { return };
                let p = crate::icons::load(&key, window);
                link.send(Msg::Icon(key, p));
            });
        }
        Loader(tx)
    }

    pub fn load(&self, key: String, window: Option<isize>) {
        let _ = self.0.send((key, window));
    }
}

pub struct Copied {
    pub kind: StashKind,
    pub picture: Option<Picture>,
    pub small: Option<Pixels>,
}

pub fn clips(link: &Link) -> Sender<()> {
    let (tx, rx) = channel::<()>();
    let link = link.clone();
    thread("clipboard", move || {
        let mut sequence = 0;
        while rx.recv().is_ok() {
            while rx.try_recv().is_ok() {}
            if os::clipboard::owner() == link.host {
                continue;
            }
            let from = os::clipboard::owner_program().unwrap_or_default();
            let plain = |kind| Some(Copied { kind, picture: None, small: None });
            let c = os::clipboard::read_changed(0, &mut sequence).and_then(|c| match c {
                os::clipboard::Clip::Text(t) => plain(StashKind::Text(t)),
                os::clipboard::Clip::Files(f) => plain(StashKind::Files(f)),
                os::clipboard::Clip::Image(p) => keep_picture(&p, None, &from),
                os::clipboard::Clip::Png(b) => keep_picture(&os::image::decode(&b, 0).ok()?, Some(&b), &from),
            });
            if let Some(c) = c {
                link.send(Msg::Copied(c));
            }
        }
    });
    tx
}

pub const BIG: u32 = 720;

fn keep_picture(p: &Pixels, png: Option<&[u8]>, from: &str) -> Option<Copied> {
    let shot = is_shot(from, os::keys::since_snip()) || from.is_empty() || from.eq_ignore_ascii_case("screenshot");
    keep_picture_mode(p, png, shot)
}

pub fn keep_picture_mode(p: &Pixels, png: Option<&[u8]>, shot: bool) -> Option<Copied> {
    let dir = data_dir().join("stash");
    let sum = p.bgra.chunks_exact(8).fold(p.w as u64 * 31 + p.h as u64, |h, c| {
        let mut arr = [0u8; 8];
        arr.copy_from_slice(c);
        (h.rotate_left(5) ^ u64::from_le_bytes(arr)).wrapping_mul(0x517c_c1b7_2722_0a95)
    });
    let own = dir.join(format!("{sum:016x}"));
    let there = || {
        std::fs::read_dir(&own)
            .ok()?
            .flatten()
            .map(|e| e.path())
            .find(|p| p.extension().is_some_and(|e| e == "png"))
    };
    let path = match there() {
        Some(existing) => existing,
        None => {
            std::fs::create_dir_all(&own).ok()?;
            let what = if shot { tr("Screenshot") } else { tr("Picture") };
            let path = own.join(format!("{what} {}.png", date::stamp(os::util::local_now())));
            match png {
                Some(b) => smooth_core::store::write_atomic(&path, b).ok()?,
                None => os::image::save_png(&path, p).ok()?,
            }
            path
        }
    };
    let k = (BIG as f32 / p.w.max(p.h).max(1) as f32).min(1.0);
    Some(Copied {
        picture: Some(Picture {
            w: p.w,
            h: p.h,
            bytes: path.metadata().map_or(0, |m| m.len()),
            shot,
        }),
        small: shot.then(|| p.shrink((p.w as f32 * k) as u32, (p.h as f32 * k) as u32)),
        kind: StashKind::Image(path.to_string_lossy().into_owned()),
    })
}

fn is_image_ext(path: &std::path::Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "png" | "jpg" | "jpeg" | "webp" | "bmp"))
}

fn looks_like_screenshot_name(name: &str) -> bool {
    let l = name.to_lowercase();
    l.contains("screenshot")
        || l.contains("ảnh chụp")
        || l.contains("anh chup")
        || l.contains("cosmic")
        || l.contains("spectacle")
        || l.contains("flameshot")
        || l.contains("grim")
        || l.contains("hyprshot")
        || l.contains("screen_")
        || l.contains("screen-")
        || l.starts_with("shot")
        || l.starts_with("202")
}

fn xdg_pictures_dir() -> PathBuf {
    let cfg = config_root().join("user-dirs.dirs");
    if let Ok(text) = std::fs::read_to_string(cfg) {
        for line in text.lines() {
            let line = line.trim();
            if let Some(rest) = line.strip_prefix("XDG_PICTURES_DIR=") {
                let raw = rest.trim().trim_matches('"');
                let home = home_dir().to_string_lossy().into_owned();
                let expanded = raw.replace("$HOME", &home).replace("${HOME}", &home);
                let pb = PathBuf::from(expanded);
                if !pb.as_os_str().is_empty() {
                    return pb;
                }
            }
        }
    }
    home_dir().join("Pictures")
}

/// Automatically watch `~/Pictures/Screenshots` and `XDG_PICTURES_DIR` for new screenshots saved by `cosmic-screenshot` / PrintScreen.
pub fn watch_screenshots(link: &Link) {
    let link = link.clone();
    thread("screenshot-watch", move || {
        use std::collections::HashSet;
        use std::time::Duration;

        let pics = xdg_pictures_dir();
        let fallback_pics = home_dir().join("Pictures");
        let mut dirs: Vec<(PathBuf, bool)> = vec![
            (pics.join("Screenshots"), true),
            (pics.clone(), false),
        ];
        if fallback_pics != pics {
            dirs.push((fallback_pics.join("Screenshots"), true));
            dirs.push((fallback_pics, false));
        }

        let mut seen: HashSet<PathBuf> = HashSet::new();
        for (dir, _) in &dirs {
            if let Ok(rd) = std::fs::read_dir(dir) {
                for entry in rd.flatten() {
                    seen.insert(entry.path());
                }
            }
        }

        loop {
            std::thread::sleep(Duration::from_millis(450));
            for (dir, dedicated_dir) in &dirs {
                let Ok(rd) = std::fs::read_dir(dir) else { continue };
                for entry in rd.flatten() {
                    let path = entry.path();
                    if seen.contains(&path) {
                        continue;
                    }
                    if !path.is_file() || !is_image_ext(&path) {
                        seen.insert(path);
                        continue;
                    }
                    let fname = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    if fname.starts_with('.') {
                        continue;
                    }
                    if !*dedicated_dir && !looks_like_screenshot_name(&fname) {
                        seen.insert(path);
                        continue;
                    }
                    // Wait briefly for the screenshot tool to finish flushing bytes to disk
                    let len1 = path.metadata().map_or(0, |m| m.len());
                    if len1 == 0 {
                        continue;
                    }
                    std::thread::sleep(Duration::from_millis(110));
                    let len2 = path.metadata().map_or(0, |m| m.len());
                    if len2 == 0 || len2 != len1 {
                        continue;
                    }
                    seen.insert(path.clone());
                    if let Ok(bytes) = std::fs::read(&path) {
                        if let Ok(px) = os::image::decode(&bytes, 0) {
                            let is_png = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("png"));
                            if let Some(copied) = keep_picture_mode(&px, is_png.then_some(bytes.as_slice()), true) {
                                link.send(Msg::Copied(copied));
                            }
                        }
                    }
                }
            }
        }
    });
}

/// Process a payload dropped directly onto Smooth Pop via Wayland drag-and-drop (`wl_data_device`).
pub fn handle_wayland_drop(link: &Link, mime: String, bytes: Vec<u8>) {
    let link = link.clone();
    thread("wayland-drop", move || {
        if bytes.is_empty() {
            return;
        }
        if mime == "text/uri-list" {
            let text = String::from_utf8_lossy(&bytes);
            let files = os::clipboard::parse_uri_list(&text);
            if files.len() == 1 {
                let p = std::path::Path::new(&files[0]);
                if p.is_file() && is_image_ext(p) {
                    if let Ok(img_bytes) = std::fs::read(p) {
                        if let Ok(px) = os::image::decode(&img_bytes, 0) {
                            let is_png = p.extension().is_some_and(|e| e.eq_ignore_ascii_case("png"));
                            if let Some(copied) = keep_picture_mode(&px, is_png.then_some(img_bytes.as_slice()), true) {
                                link.send(Msg::Dropped(copied));
                                return;
                            }
                        }
                    }
                }
            }
            if !files.is_empty() {
                link.send(Msg::Dropped(Copied {
                    kind: StashKind::Files(files),
                    picture: None,
                    small: None,
                }));
            }
            return;
        }
        if mime.starts_with("image/") {
            if let Ok(px) = os::image::decode(&bytes, 0) {
                let is_png = mime == "image/png";
                if let Some(copied) = keep_picture_mode(&px, is_png.then_some(bytes.as_slice()), true) {
                    link.send(Msg::Dropped(copied));
                }
            }
            return;
        }
        let s = String::from_utf8_lossy(&bytes).into_owned();
        if !s.trim().is_empty() {
            // If user dropped a plain path to an existing image file, import the image directly!
            let trimmed = s.trim();
            let p = std::path::Path::new(trimmed);
            if p.is_file() && is_image_ext(p) {
                if let Ok(img_bytes) = std::fs::read(p) {
                    if let Ok(px) = os::image::decode(&img_bytes, 0) {
                        let is_png = p.extension().is_some_and(|e| e.eq_ignore_ascii_case("png"));
                        if let Some(copied) = keep_picture_mode(&px, is_png.then_some(img_bytes.as_slice()), true) {
                            link.send(Msg::Dropped(copied));
                            return;
                        }
                    }
                }
            }
            link.send(Msg::Dropped(Copied {
                kind: StashKind::Text(s),
                picture: None,
                small: None,
            }));
        }
    });
}

#[derive(Clone, Copy)]
pub struct StatsAsk {
    pub disks: bool,
    pub disk_activity: bool,
    pub top: Option<bool>,
}

pub fn stats(link: &Link) -> Sender<StatsAsk> {
    let (tx, rx) = channel::<StatsAsk>();
    let link = link.clone();
    thread("stats", move || {
        let mut s = os::stats::Sampler::default();
        while let Ok(mut ask) = rx.recv() {
            while let Ok(next) = rx.try_recv() {
                ask = next;
            }
            let now = s.sample(ask.disks, ask.disk_activity);
            let list = match ask.top {
                Some(m) => Some(s.top(6, m)),
                None => {
                    s.clear_top();
                    None
                }
            };
            link.send(Msg::Stats(now, list));
        }
    });
    tx
}

static APPS: AtomicU64 = AtomicU64::new(0);

pub fn apps(link: &Link) {
    let link = link.clone();
    let turn = APPS.fetch_add(1, SeqCst) + 1;
    thread("apps", move || {
        link.send(Msg::Pins(os::apps::taskbar_pins()));
        let mut v = os::apps::installed();
        v.sort_by_key(|a| a.name.chars().flat_map(|c| smooth_core::search::fold(c).to_lowercase()).collect::<String>());
        if APPS.load(SeqCst) == turn {
            link.send(Msg::Apps(v));
        }
    });
}

pub fn uninstall(link: &Link, a: os::apps::App) {
    let link = link.clone();
    thread("uninstall", move || {
        let res = match os::apps::uninstall(&a.remove) {
            Ok(true) => Ok(()),
            Ok(false) => return,
            Err(e) => Err(e),
        };
        link.send(Msg::Uninstalled(a.id, a.name, res));
    });
}

pub fn describe(link: &Link, exe: String) {
    let link = link.clone();
    thread("name", move || {
        let name = os::wins::describe(&exe);
        link.send(Msg::Name(exe, name));
    });
}

pub fn recent(link: &Link) {
    let link = link.clone();
    thread("recent", move || link.send(Msg::Recent(os::apps::recent(6))));
}

pub fn wallpapers(link: &Link) {
    let link = link.clone();
    thread("wallpapers", move || link.send(Msg::Wallpapers(os::wallpaper::choices(60))));
}

static QUERY: AtomicU64 = AtomicU64::new(0);

pub fn files(link: &Link, query: String) {
    let link = link.clone();
    let turn = QUERY.fetch_add(1, SeqCst) + 1;
    thread("files", move || {
        let hits = os::files::search(&query, 8).unwrap_or_default();
        if QUERY.load(SeqCst) == turn {
            link.send(Msg::Files(query, hits));
        }
    });
}

pub fn weather(link: &Link, t: &Town) {
    let url = format!(
        "https://api.open-meteo.com/v1/forecast?latitude={:.3}&longitude={:.3}&current=temperature_2m,apparent_temperature,relative_humidity_2m,wind_speed_10m,weather_code,is_day&hourly=temperature_2m,weather_code,precipitation_probability&daily=weather_code,temperature_2m_max,temperature_2m_min&timezone=auto&forecast_days=7",
        t.lat, t.lon
    );
    let link = link.clone();
    thread("weather", move || {
        link.send(Msg::Weather(os::web::get(&url).ok().and_then(|j| feeds::weather(&j))));
    });
}

pub fn towns(link: &Link, name: &str) {
    let lang = smooth_core::i18n::language_code().split('-').next().unwrap_or("en");
    let url = format!(
        "https://geocoding-api.open-meteo.com/v1/search?count=6&language={lang}&name={}",
        smooth_core::search::encode(name)
    );
    let link = link.clone();
    thread("towns", move || {
        link.send(Msg::Towns(os::web::get(&url).map(|j| feeds::towns(&j)).unwrap_or_default()));
    });
}

pub fn calendars(link: &Link, urls: Vec<String>) {
    let link = link.clone();
    thread("calendars", move || {
        let today = Date::of(os::util::local_now());
        let dir = data_dir().join("calendars");
        let _ = std::fs::create_dir_all(&dir);
        let mut all = vec![];
        for u in &urls {
            let copy = dir.join(format!("{:016x}.ics", hash(u)));
            let text = match os::web::get(u) {
                Ok(t) if t.contains("BEGIN:VCALENDAR") => {
                    let _ = smooth_core::store::write_atomic(&copy, t.as_bytes());
                    t
                }
                _ => std::fs::read_to_string(&copy).unwrap_or_default(),
            };
            all.extend(ics::events(&text, today.add(-60), today.add(370), &to_local));
        }
        all.sort_by_key(|e| e.start);
        link.send(Msg::Events(all));
    });
}

fn hash(s: &str) -> u64 {
    s.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ b as u64).wrapping_mul(0x100_0000_01b3))
}

pub fn github(link: &Link, user: &str) {
    if user.is_empty() || !user.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return;
    }
    let url = format!("https://github.com/users/{user}/contributions");
    let link = link.clone();
    thread("github", move || {
        if let Ok(t) = os::web::get(&url) {
            link.send(Msg::Github(feeds::contributions(&t)));
        }
    });
}

pub fn claude_file() -> PathBuf {
    data_dir().join("claude.json")
}

fn age(p: &std::path::Path) -> Option<i64> {
    Some(p.metadata().ok()?.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs() as i64)
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Found {
    pub antigravity: bool,
    pub codex_since: Option<i64>,
    pub t3: Option<usize>,
    pub claude: bool,
    pub own: Vec<usize>,
}

fn antigravity_root() -> Option<PathBuf> {
    let dir = home_dir().join(".gemini/antigravity");
    if dir.is_dir() {
        return Some(dir);
    }
    let cli_dir = home_dir().join(".gemini/antigravity-cli");
    if cli_dir.is_dir() {
        return Some(cli_dir);
    }
    if std::path::Path::new("/snap/bin/antigravity").exists()
        || std::path::Path::new("/var/lib/snapd/desktop/applications/antigravity_antigravity.desktop").exists()
    {
        return Some(dir);
    }
    None
}

pub fn antigravity_sync_file() -> PathBuf {
    data_dir().join("antigravity_sync.json")
}

pub fn read_antigravity_sync() -> Option<usage::AntigravitySync> {
    let text = std::fs::read_to_string(antigravity_sync_file()).ok()?;
    serde_json::from_str(&text).ok()
}

fn read_antigravity_vscdb(now: i64) -> Vec<Plan> {
    let candidates = [
        home_dir().join("snap/antigravity/current/.config/Antigravity/User/globalStorage/state.vscdb"),
        config_root().join("Antigravity/User/globalStorage/state.vscdb"),
    ];
    for db in candidates {
        if !db.is_file() {
            continue;
        }
        let Ok(out) = std::process::Command::new("sqlite3")
            .arg("-readonly")
            .arg(&db)
            .arg("SELECT value FROM ItemTable WHERE key LIKE '%quota%' OR key LIKE '%userStatus%' OR key LIKE '%planInfo%' LIMIT 8;")
            .output()
        else {
            break;
        };
        if !out.status.success() || out.stdout.is_empty() {
            continue;
        }
        let stdout = String::from_utf8_lossy(&out.stdout);
        for line in stdout.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with('{') || trimmed.starts_with('[') {
                let plans = usage::antigravity_cached_quota(trimmed, now);
                if !plans.is_empty() {
                    return plans;
                }
            }
        }
    }
    vec![]
}

fn read_antigravity(now: i64) -> Vec<Plan> {
    for explicit in [
        data_dir().join("antigravity.json"),
        home_dir().join(".gemini/antigravity/usage.json"),
        home_dir().join(".gemini/antigravity-cli/usage.json"),
    ] {
        if let Ok(text) = std::fs::read_to_string(&explicit) {
            let plans = usage::antigravity_file(&text, age(&explicit).unwrap_or(now));
            if !plans.is_empty() {
                return plans;
            }
        }
    }

    let sync = read_antigravity_sync();
    if sync.is_none() {
        let cached = read_antigravity_vscdb(now);
        if !cached.is_empty() {
            return cached;
        }
    }

    let Some(root) = antigravity_root() else {
        return vec![];
    };
    let brain = root.join("brain");
    let cutoff = now - 15 * 86_400;
    let mut matching_lines = Vec::new();
    if let Ok(convs) = std::fs::read_dir(&brain) {
        for entry in convs.flatten() {
            let log_path = entry.path().join(".system_generated/logs/transcript.jsonl");
            if !log_path.is_file() {
                continue;
            }
            if age(&log_path).is_some_and(|t| t < cutoff) {
                continue;
            }
            if let Ok(text) = std::fs::read_to_string(&log_path) {
                for line in text.lines() {
                    if line.contains("PLANNER_RESPONSE") {
                        matching_lines.push(line.to_string());
                    }
                }
            }
        }
    }
    usage::antigravity_plans_calibrated(
        matching_lines.iter().map(String::as_str),
        now,
        sync,
    )
}

fn t3_files() -> Option<Vec<PathBuf>> {
    let dir = std::fs::read_dir(os::agents::root()?.join("caches")).ok()?;
    let mut v: Vec<_> = dir
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .collect();
    v.sort();
    Some(v)
}

pub fn agents(link: &Link) {
    let link = link.clone();
    thread("agents", move || {
        let rows = os::agents::root().and_then(|r| os::agents::read(&r));
        link.send(Msg::Agents(rows.map(|r| smooth_core::agents::agents(&r))));
    });
}

pub fn limits(link: &Link, cfg: &smooth_core::config::Ai) {
    let (link, cfg) = (link.clone(), cfg.clone());
    thread("limits", move || {
        let now = os::util::now();
        let agy_present = antigravity_root().is_some();
        let f = claude_file();
        let app = claude_app_file();
        let claude = app.is_some();
        let mut all = vec![];
        if cfg.antigravity {
            all.extend(read_antigravity(now));
        }
        if cfg.claude {
            all.extend(std::fs::read_to_string(&f).ok().and_then(|t| usage::claude(&t, age(&f)?)));
            all.extend(app.and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| usage::claude_app(&t, now)));
        }
        let home = cfg.codex.then(codex_home).flatten();
        let codex_since = home.as_ref().and_then(|p| age(&p.join("auth.json")));
        if let Some(home) = &home {
            all.extend(codex(home.join("sessions"), codex_since));
        }
        let files = t3_files();
        let mut t3: Vec<Plan> = files
            .iter()
            .flatten()
            .filter_map(|f| usage::t3(&std::fs::read_to_string(f).ok()?))
            .collect();
        let newest = t3.iter().map(|p| p.seen).max().unwrap_or(0);
        t3.retain(|p| p.seen > newest - 86400);
        let mut found = Found { antigravity: agy_present, codex_since, t3: files.map(|_| t3.len()), claude, own: vec![] };
        if cfg.t3 {
            all.extend(t3);
        }
        for s in &cfg.sources {
            let own = if s.starts_with("https://") {
                usage::own(&fetched(s), s, now)
            } else {
                std::fs::read_to_string(s)
                    .map(|t| usage::own(&t, s, age(s.as_ref()).unwrap_or(0)))
                    .unwrap_or_default()
            };
            found.own.push(own.len());
            all.extend(own);
        }
        all = usage::merge(all);
        let maker: Vec<String> = all.iter().map(|p| p.maker.clone()).collect();
        all.sort_by_key(|p| match p.id.as_str() {
            "antigravity" => 0,
            "antigravity_partner" => 1,
            "claude" => 2,
            "codex" => 3,
            _ => 4 + maker.iter().position(|m| *m == p.maker).unwrap_or(0),
        });
        link.send(Msg::Limits(all, found));
    });
}

fn fetched(url: &str) -> String {
    static KEPT: Mutex<Vec<(String, Instant, String)>> = Mutex::new(vec![]);
    let mut kept = KEPT.lock().unwrap();
    if let Some(k) = kept.iter().find(|k| k.0 == url && k.1.elapsed().as_secs() < 290) {
        return k.2.clone();
    }
    let text = os::web::get(url).unwrap_or_default();
    kept.retain(|k| k.0 != url);
    kept.push((url.into(), Instant::now(), text.clone()));
    text
}

fn claude_app_file() -> Option<PathBuf> {
    for cand in [
        config_root().join("Claude/plan-usage-history.json"),
        home_dir().join(".claude/plan-usage-history.json"),
    ] {
        if cand.is_file() {
            return Some(cand);
        }
    }
    None
}

fn codex_home() -> Option<PathBuf> {
    std::env::var_os("CODEX_HOME")
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            let p = home_dir().join(".codex");
            p.is_dir().then_some(p)
        })
}

fn codex(root: PathBuf, since: Option<i64>) -> Option<Plan> {
    use std::io::{Read, Seek, SeekFrom};
    let newest = |p: &PathBuf| {
        let mut v: Vec<PathBuf> = std::fs::read_dir(p).into_iter().flatten().flatten().map(|e| e.path()).collect();
        v.sort();
        v.reverse();
        v
    };
    let days = newest(&root)
        .into_iter()
        .take(2)
        .flat_map(|y| newest(&y).into_iter().take(2))
        .flat_map(|m| newest(&m).into_iter().take(4));
    let mut files: Vec<_> = days.take(6).flat_map(|d| newest(&d)).filter_map(|f| Some((age(&f)?, f))).collect();
    files.sort_by_key(|f| std::cmp::Reverse(f.0));
    files.truncate(5);
    usage::newest_codex(&files, since, |f| {
        let mut f = std::fs::File::open(f).ok()?;
        let len = f.metadata().ok()?.len();
        f.seek(SeekFrom::Start(len.saturating_sub(512 << 10))).ok()?;
        let mut b = vec![];
        f.read_to_end(&mut b).ok()?;
        Some(b)
    })
}

pub fn wallpaper(link: &Link, main: (i32, i32), screens: Vec<(isize, i32, i32, i32, i32)>) {
    let link = link.clone();
    thread("wallpaper", move || {
        let small = os::wallpaper::pixels(&os::wallpaper::current(main.0, main.1), 320, 180);
        let accent = smooth_core::color::accent(&small.rgba());
        let blurred = screens
            .into_iter()
            .map(|(id, x, y, w, h)| {
                let mut p = os::wallpaper::pixels(&os::wallpaper::current(x + w / 2, y + h / 2), (w / 6).max(64) as u32, (h / 6).max(64) as u32);
                p.blur(8);
                (id, p)
            })
            .collect();
        link.send(Msg::Wallpaper(small, accent, blurred));
    });
}

pub fn choose_icon(link: &Link, id: String) {
    let link = link.clone();
    thread("icon", move || {
        if let Some(p) = crate::pick::file() {
            link.send(Msg::ChosenIcon(id, p));
        }
    });
}
