//! Application state machine, message processor, keyboard/pointer controller, and persistence.
use crate::acts::At;
use crate::jobs::{self, Link, Loader, Msg, StatsAsk};
use crate::overlay::{Overlay, Panel, Shown, Slot};
use crate::search;
use crate::state::*;
use crate::ui::Role;
use crate::views::topic;
use crate::xkb::ModState;
use smooth_compose::{Bitmap, Gfx};
use smooth_core::color::{Color, Palette};
use smooth_core::config::{Bar, Config, Island, MotionSpeed, MotionStyle, Theme};
use smooth_core::date::Date;
use smooth_core::edit::TextBox;
use smooth_core::i18n::tr;
use smooth_core::stash::StashKind;
use smooth_core::store;
use smooth_core::{rect, Rect};
use smooth_motion::{Motion, Speed, Style};
use smooth_platform as os;
use smooth_platform::util::{data_dir, Monitor};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc::{Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub fn file(name: &str) -> PathBuf {
    data_dir().join(name)
}

#[derive(Clone)]
struct ActiveSlide {
    monitor: isize,
    rect: Rect,
    slide: Slide,
}

#[derive(Clone)]
struct PendingTake {
    monitor: isize,
    serial: u32,
    start_x: f32,
    start_y: f32,
    take_id: u64,
    act: Act,
    at: At,
}

pub struct App {
    pub gfx: Rc<Gfx>,
    pub st: State,
    pub shown: Shown,
    pub overlays: Vec<Overlay>,
    pub dirty: u32,
    pub trial: bool,
    pub hands_off: bool,
    pub should_quit: bool,

    pub link: Link,
    rx: Receiver<Msg>,
    loader: Loader,
    pub to_audio: Sender<os::audio::Cmd>,
    pub to_media: Sender<os::media::Cmd>,
    pub to_net: Sender<os::net::Cmd>,
    pub to_power: Sender<os::power::Pick>,
    pub to_bright: Sender<os::power::Cmd>,
    pub to_notify: Sender<os::notify::Cmd>,
    pub to_stats: Sender<StatsAsk>,
    pub to_clips: Sender<()>,

    wall_blurs: HashMap<isize, Rc<Bitmap>>,
    active_slide: Option<ActiveSlide>,
    pending_take: Option<PendingTake>,
    last_stats: Instant,
    last_clock: Instant,
    last_screen_tick: Instant,
    last_limits: Instant,
}

impl App {
    pub fn new(
        gfx: Rc<Gfx>,
        trial: bool,
        hands_off: bool,
        wake_fn: Arc<dyn Fn() + Send + Sync>,
    ) -> Self {
        let _ = std::fs::create_dir_all(data_dir());
        let first_run = !file("config.toml").exists();
        let cfg = Config::load(&file("config.toml"));
        let look = os::util::system_look();
        let chosen_lang = if cfg.general.language == smooth_core::i18n::AUTO {
            look.language
        } else {
            smooth_core::i18n::find(&cfg.general.language).map_or(look.language, |l| l.code)
        };
        smooth_core::i18n::set_language(chosen_lang);
        gfx.shared.set_locale(smooth_core::i18n::tag());
        if !cfg.look.font.is_empty() {
            gfx.shared.set_family(&cfg.look.font);
        }

        let mut st = State::new(cfg, look);
        st.user = os::util::user_name();
        st.todos = store::load(&file("todos.json"));
        st.own = store::load(&file("events.json"));
        st.stash = store::load(&file("stash.json"));
        st.screen = store::load(&file("screen.json"));
        st.autostart = crate::install::autostart();
        st.claude_ready = crate::install::claude_ready();
        st.battery = os::power::battery();
        st.mode = os::power::mode();
        st.plans = os::power::plans();

        let (link, rx) = Link::new(std::process::id() as isize, wake_fn);
        let loader = Loader::new(&link);
        let to_audio = os::audio::start(link.post(Msg::Sound));
        let to_media = os::media::start(link.post(Msg::Track), link.post(Msg::Players));
        let to_net = os::net::start(link.post(Msg::Net));
        let to_power = os::power::schemes(link.post(Msg::Schemes));
        let to_bright = os::power::brightness(link.post(Msg::Screens));
        let _ = to_bright.send(os::power::Cmd::Refresh);
        let to_notify = os::notify::start(link.post(Msg::Notes));
        let to_stats = jobs::stats(&link);
        let to_clips = jobs::clips(&link);

        let tx_clip_watch = to_clips.clone();
        os::clipboard::watch(Arc::new(move |()| {
            let _ = tx_clip_watch.send(());
        }));
        jobs::watch_screenshots(&link);
        os::privacy::watch(link.post(Msg::InUse));
        os::apps::watch(link.post(|()| Msg::AppsChanged));
        os::wins::watch(link.post(Msg::Windows));
        os::tray::start(link.post(Msg::Tray));

        jobs::apps(&link);
        jobs::recent(&link);
        jobs::wallpapers(&link);
        jobs::limits(&link, &st.cfg.ai);
        if let Some(town) = &st.cfg.weather.town {
            jobs::weather(&link, town);
        }
        if !st.cfg.feeds.calendars.is_empty() {
            jobs::calendars(&link, st.cfg.feeds.calendars.clone());
        }
        if !st.cfg.feeds.github.is_empty() {
            jobs::github(&link, &st.cfg.feeds.github);
        }

        let mut app = App {
            gfx,
            st,
            shown: Shown::default(),
            overlays: Vec::new(),
            dirty: topic::ALL,
            trial,
            hands_off,
            should_quit: false,
            link,
            rx,
            loader,
            to_audio,
            to_media,
            to_net,
            to_power,
            to_bright,
            to_notify,
            to_stats,
            to_clips,
            wall_blurs: HashMap::new(),
            active_slide: None,
            pending_take: None,
            last_stats: Instant::now() - Duration::from_secs(10),
            last_clock: Instant::now(),
            last_screen_tick: Instant::now(),
            last_limits: Instant::now(),
        };
        app.recompute_palette();
        if first_run && !trial && !hands_off {
            app.open(What::Welcome(0), None, None);
        }
        if !trial && app.st.cfg.general.replace_taskbar {
            os::taskbar::hide();
        }
        app
    }

    pub fn motion(&self) -> Motion {
        let style = match self.st.cfg.look.style {
            MotionStyle::Springy => Style::Springy,
            MotionStyle::Calm => Style::Calm,
        };
        let speed = match self.st.cfg.look.speed {
            MotionSpeed::Relaxed => Speed::Relaxed,
            MotionSpeed::Normal => Speed::Normal,
            MotionSpeed::Snappy => Speed::Snappy,
        };
        Motion {
            style,
            speed,
            reduced: !self.st.look.animations,
        }
    }

    pub fn recompute_palette(&mut self) {
        let dark = match self.st.cfg.look.theme {
            Theme::Dark => true,
            Theme::Light => false,
            Theme::Auto => self.st.look.dark,
        };
        let accent = match self.st.cfg.look.accent.as_str() {
            "" => self.st.accent,
            "windows" => self
                .st
                .look
                .accent
                .map(smooth_core::color::rgb)
                .unwrap_or(self.st.accent),
            hex => Color::parse(hex).unwrap_or(self.st.accent),
        };
        self.st.pal = Palette::new(dark, accent, self.st.cfg.look.tint);
    }

    pub fn set_monitors(&mut self, monitors: Vec<Monitor>) {
        os::util::set_live_monitors(monitors.clone());
        let primary_id = monitors.iter().find(|m| m.primary).or_else(|| monitors.first()).map_or(1, |m| m.id);
        self.st.main = primary_id;
        if self.st.monitor == 0 {
            self.st.monitor = primary_id;
        }
        let wanted_monitors: Vec<Monitor> = if self.st.cfg.bar.all_screens {
            monitors
        } else {
            monitors.into_iter().filter(|m| m.id == primary_id).collect()
        };
        let screens_for_wall: Vec<_> = wanted_monitors.iter().map(|m| (m.id, m.x, m.y, m.w, m.h)).collect();
        self.overlays.retain(|o| wanted_monitors.iter().any(|m| m.id == o.m.id));
        for m in wanted_monitors {
            if let Some(existing) = self.overlays.iter_mut().find(|o| o.m.id == m.id) {
                existing.m = m;
            } else {
                let blur = self.wall_blurs.get(&m.id).cloned();
                self.overlays.push(Overlay::new(&self.gfx, &self.st, m, blur));
            }
        }
        let _ = self.to_bright.send(os::power::Cmd::Refresh);
        jobs::wallpaper(&self.link, (0, 0), screens_for_wall);
        self.dirty |= topic::ALL;
    }

    pub fn panel(&self) -> Option<&What> {
        self.shown.panel.as_ref().map(|p| &p.what)
    }

    pub fn is_open(&self, w: &What, monitor: isize) -> bool {
        self.shown.panel.as_ref().is_some_and(|p| p.monitor == monitor && p.what == *w)
    }

    pub fn open(&mut self, what: What, monitor: Option<isize>, from: Option<Rect>) {
        let mon = monitor.unwrap_or(self.st.main.max(1));
        self.st.monitor = mon;
        self.shown.menu = None;
        self.shown.tip = None;

        match &what {
            What::Start => {
                self.st.drafts.insert(Field::Search, TextBox::default());
                self.st.results.clear();
                self.st.selected = 0;
                self.set_field(Some(Field::Search));
            }
            What::Clips => {
                self.st.drafts.insert(Field::Clips, TextBox::default());
                self.refresh_clips();
                self.set_field(Some(Field::Clips));
            }
            What::Switcher => {
                self.st.drafts.insert(Field::Filter, TextBox::default());
                self.st.switch = self.st.wins.iter().map(|w| w.hwnd).collect();
                self.st.selected = usize::from(self.st.switch.len() > 1);
                self.set_field(Some(Field::Filter));
            }
            What::Quick(Quick::Wifi) => {
                let _ = self.to_net.send(os::net::Cmd::Scan);
                self.set_field(None);
            }
            What::Quick(Quick::Bluetooth) => {
                let _ = self.to_net.send(os::net::Cmd::Devices);
                self.set_field(None);
            }
            What::Quick(Quick::Sound) => {
                let _ = self.to_audio.send(os::audio::Cmd::Watch(true));
                self.set_field(None);
            }
            What::Settings(_) => {
                self.st.drafts.insert(Field::Name, TextBox::new(&self.st.cfg.general.name));
                self.st.drafts.insert(Field::Font, TextBox::new(&self.st.cfg.look.font));
                self.st.drafts.insert(Field::Github, TextBox::new(&self.st.cfg.feeds.github));
                self.set_field(None);
            }
            _ => {
                self.set_field(None);
            }
        }

        self.shown.panel = Some(Panel {
            what,
            monitor: mon,
            from: from.unwrap_or_default(),
        });
        self.dirty |= topic::VIEW;
    }

    pub fn open_menu(&mut self, what: What, monitor: isize, x: f32, y: f32) {
        self.shown.tip = None;
        self.shown.menu = Some(Panel {
            what,
            monitor,
            from: rect(x, y, 0.0, 0.0),
        });
        self.dirty |= topic::VIEW;
    }

    pub fn close_menu(&mut self) {
        if self.shown.menu.take().is_some() {
            self.dirty |= topic::VIEW;
        }
    }

    pub fn close(&mut self, _restore_focus: bool) {
        if self.shown.menu.take().is_some() || self.shown.panel.take().is_some() {
            self.commit_field();
            self.set_field(None);
            if !self.st.mixer {
                let _ = self.to_audio.send(os::audio::Cmd::Watch(false));
            }
            self.dirty |= topic::VIEW;
        }
    }

    pub fn set_field(&mut self, f: Option<Field>) {
        if self.st.field != f {
            self.st.field = f;
            if let Some(field) = f {
                self.st.drafts.entry(field).or_default();
            }
            self.dirty |= topic::EDIT | topic::VIEW;
        }
    }

    pub fn set(&mut self, f: impl FnOnce(&mut Config)) {
        let old_replace = self.st.cfg.general.replace_taskbar;
        let old_lang = self.st.cfg.general.language.clone();
        let old_ai = (
            self.st.cfg.ai.antigravity,
            self.st.cfg.ai.t3,
            self.st.cfg.ai.claude,
            self.st.cfg.ai.codex,
            self.st.cfg.ai.sources.clone(),
        );
        f(&mut self.st.cfg);
        self.st.cfg.repair();
        let new_ai = (
            self.st.cfg.ai.antigravity,
            self.st.cfg.ai.t3,
            self.st.cfg.ai.claude,
            self.st.cfg.ai.codex,
            self.st.cfg.ai.sources.clone(),
        );
        if old_ai != new_ai {
            jobs::limits(&self.link, &self.st.cfg.ai);
        }
        if self.st.cfg.general.language != old_lang {
            let code = if self.st.cfg.general.language == smooth_core::i18n::AUTO {
                self.st.look.language
            } else {
                smooth_core::i18n::find(&self.st.cfg.general.language).map_or(self.st.look.language, |l| l.code)
            };
            smooth_core::i18n::set_language(code);
            self.gfx.shared.set_locale(smooth_core::i18n::tag());
        }
        if !self.trial && self.st.cfg.general.replace_taskbar != old_replace {
            if self.st.cfg.general.replace_taskbar {
                os::taskbar::hide();
            } else {
                os::taskbar::restore();
            }
        }
        self.recompute_palette();
        self.rebuild_tasks();
        let _ = self.st.cfg.save(&file("config.toml"));
        self.dirty |= topic::ALL;
    }

    pub fn say(&mut self, title: &str, body: &str) {
        let note = os::notify::Note {
            id: 0,
            app: smooth_core::APP.into(),
            aumid: String::new(),
            title: title.into(),
            body: body.into(),
            at: os::util::now(),
            face: None,
            link: None,
        };
        self.st.toast = Some(Toast {
            note,
            until: Instant::now() + Duration::from_secs(self.st.cfg.alerts.seconds as u64),
            to: To::Sender,
        });
        self.dirty |= topic::PILL | topic::NOTES;
    }

    pub fn copy_text(&self, text: &str) -> bool {
        if self.hands_off {
            return true;
        }
        os::clipboard::write(self.link.host, &os::clipboard::Clip::Text(text.to_string()))
    }

    pub fn copy_stash_item(&mut self, id: u64) {
        let Some(item) = self.st.stash.get(id).cloned() else { return };
        let clip = match &item.kind {
            StashKind::Text(t) => os::clipboard::Clip::Text(t.clone()),
            StashKind::Code { code, .. } => os::clipboard::Clip::Text(code.clone()),
            StashKind::Files(f) => os::clipboard::Clip::Files(f.clone()),
            StashKind::Image(path) => match std::fs::read(path) {
                Ok(bytes) => os::clipboard::Clip::Png(bytes),
                Err(_) => return,
            },
        };
        if !self.hands_off {
            os::clipboard::write(self.link.host, &clip);
        }
        self.say(tr("Copied"), &crate::views::clips::title(&item));
    }

    pub fn refresh_clips(&mut self) {
        let q = self.st.draft(Field::Clips).to_string();
        self.st.clips = self.st.stash.find(&q, self.st.sort);
        self.st.selected = self.st.newest().min(self.st.clips.len().saturating_sub(1));
    }

    pub fn ingest_copied(&mut self, c: jobs::Copied, from_drop: bool) {
        let img_path = match &c.kind {
            StashKind::Image(p) => Some(p.clone()),
            _ => None,
        };
        if let (Some(p), Some(px)) = (&img_path, c.small) {
            let bmp = Bitmap::new(px.w, px.h, px.bgra);
            let mut icons = self.st.icons.borrow_mut();
            icons.insert(format!("{}{p}", crate::icons::BIG), Some(bmp.clone()));
            icons.insert(format!("preview:{p}"), Some(bmp));
        }

        let is_pic = c.picture.is_some();
        let is_shot = c.picture.is_some_and(|p| p.shot) || (from_drop && is_pic);
        let gone = self.st.stash.push(c.kind, os::util::now(), c.picture);
        for path in gone {
            let _ = std::fs::remove_file(&path);
        }
        self.refresh_clips();
        self.save_stash();

        let mon = self.st.monitor.max(self.st.main).max(1);
        if is_shot && (from_drop || self.st.cfg.alerts.shots) {
            if let Some(first) = self.st.stash.items.first() {
                self.st.shot = Some(Shot {
                    id: first.id,
                    until: Instant::now() + Duration::from_secs(22),
                    away: false,
                });
                if !matches!(self.panel(), Some(What::Settings(_) | What::Welcome(_) | What::Switcher)) {
                    self.open(What::Shot, Some(mon), None);
                }
            }
        } else if from_drop {
            self.st.tab = Tab::Stash;
            if !matches!(self.panel(), Some(What::Home | What::Clips)) {
                self.open(What::Home, Some(mon), None);
            }
        }
        self.dirty |= topic::LISTS | topic::PILL | topic::VIEW;
    }

    pub fn set_drop_hover(&mut self, on: bool) {
        if self.st.drop_hover != on {
            self.st.drop_hover = on;
            self.dirty |= topic::PILL | topic::VIEW | topic::LISTS;
        }
    }

    pub fn take_drag_threshold(&mut self, monitor: isize, lx: f32, ly: f32) -> Option<(u64, u32)> {
        let pt = self.pending_take.as_ref()?;
        if pt.monitor != monitor {
            return None;
        }
        if (lx - pt.start_x).hypot(ly - pt.start_y) >= 6.0 {
            let pt = self.pending_take.take()?;
            return Some((pt.take_id, pt.serial));
        }
        None
    }

    pub fn build_drag_payload(&mut self, id: u64) -> Option<(Vec<(String, Vec<u8>)>, Option<Rc<Bitmap>>)> {
        let item = self.st.stash.get(id)?.clone();
        let mut thumb: Option<Rc<Bitmap>> = None;
        let mimes = match &item.kind {
            StashKind::Image(path) => {
                thumb = self
                    .st
                    .icons
                    .borrow()
                    .get(&format!("preview:{path}"))
                    .and_then(|b| b.clone())
                    .or_else(|| {
                        self.st
                            .icons
                            .borrow()
                            .get(&format!("{}{path}", crate::icons::BIG))
                            .and_then(|b| b.clone())
                    });
                let uri = format!("file://{}\r\n", os::clipboard::encode_uri_path(path));
                let mut v = vec![("text/uri-list".into(), uri.into_bytes())];
                if let Ok(png_bytes) = std::fs::read(path) {
                    v.push(("image/png".into(), png_bytes));
                }
                let plain = path.as_bytes().to_vec();
                v.push(("text/plain;charset=utf-8".into(), plain.clone()));
                v.push(("UTF8_STRING".into(), plain.clone()));
                v.push(("text/plain".into(), plain));
                v
            }
            StashKind::Files(files) => {
                let uris: String = files
                    .iter()
                    .map(|f| format!("file://{}\r\n", os::clipboard::encode_uri_path(f)))
                    .collect();
                let plain = files.join("\n").into_bytes();
                vec![
                    ("text/uri-list".into(), uris.into_bytes()),
                    ("text/plain;charset=utf-8".into(), plain.clone()),
                    ("UTF8_STRING".into(), plain),
                ]
            }
            StashKind::Text(t) => {
                let b = t.as_bytes().to_vec();
                vec![
                    ("text/plain;charset=utf-8".into(), b.clone()),
                    ("UTF8_STRING".into(), b.clone()),
                    ("text/plain".into(), b),
                ]
            }
            StashKind::Code { code, .. } => {
                let b = code.as_bytes().to_vec();
                vec![
                    ("text/plain;charset=utf-8".into(), b.clone()),
                    ("UTF8_STRING".into(), b.clone()),
                    ("text/plain".into(), b),
                ]
            }
        };
        if matches!(self.panel(), Some(What::Shot | What::Clips | What::Home)) {
            self.close(false);
        }
        Some((mimes, thumb))
    }

    pub fn rebuild_tasks(&mut self) {
        let app_pairs: Vec<(&str, &str)> = self
            .st
            .apps
            .iter()
            .map(|a| (a.id.as_str(), a.target.as_str()))
            .collect();
        self.st.taskbar_pins = smooth_core::tasks::mend(
            &self.st.shortcuts.iter().map(|s| s.id.clone()).collect::<Vec<_>>(),
            &self.st.shortcuts,
            &app_pairs,
        );

        let pins_snapshot = self.st.pins().to_vec();
        self.st.owner.clear();
        let mut win_pairs = Vec::new();
        for w in &self.st.wins {
            let owner_id = smooth_core::tasks::match_app(&w.aumid, &w.exe, &app_pairs)
                .map(|idx| self.st.apps[idx].id.clone())
                .or_else(|| os::apps::match_window(&w.aumid, &w.title))
                .or_else(|| {
                    let wa = w.aumid.strip_suffix(".desktop").unwrap_or(&w.aumid);
                    (!wa.is_empty()).then(|| {
                        pins_snapshot
                            .iter()
                            .find(|p| p.strip_suffix(".desktop").unwrap_or(p).eq_ignore_ascii_case(wa))
                            .cloned()
                    })?
                })
                .unwrap_or_else(|| {
                    if !w.aumid.is_empty() {
                        w.aumid.clone()
                    } else if !w.exe.is_empty() {
                        w.exe.clone()
                    } else {
                        format!("win:{}", w.hwnd)
                    }
                });
            if !self.st.apps.iter().any(|a| a.id == owner_id) && !self.st.names.contains_key(&owner_id) {
                jobs::describe(&self.link, owner_id.clone());
            }
            self.st.owner.insert(w.hwnd, owner_id.clone());
            win_pairs.push((w.hwnd, owner_id));
        }

        let pins = self.st.pins().to_vec();
        self.st.tasks = smooth_core::tasks::arrange(
            &mut self.st.order,
            &pins,
            &win_pairs,
            &self.st.cfg.bar.hidden_apps,
        );
    }

    /// Process all queued background messages and periodic timers.
    pub fn process_messages(&mut self) {
        self.link.awake();
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Ipc(cmd) => self.handle_ipc(&cmd),
                Msg::Key(k) => self.handle_hotkey(k),
                Msg::Track(t) => {
                    let playing = t.as_ref().is_some_and(|x| x.playing);
                    if playing {
                        os::audio::listen(String::new(), self.link.post(Msg::Levels));
                    } else {
                        os::audio::stop_listening();
                    }
                    self.st.cover = t.as_ref().and_then(|tr| {
                        let px = tr.cover.as_ref()?;
                        let tint = smooth_core::color::accent(&px.rgba());
                        Some((px.clone(), Bitmap::new(px.w, px.h, px.bgra.clone()), tint))
                    });
                    self.st.track = t;
                    self.dirty |= topic::MEDIA | topic::PILL;
                }
                Msg::Players(p) => {
                    self.st.players = p;
                    self.dirty |= topic::PLAYERS;
                }
                Msg::Levels(lv) => {
                    self.st.levels = lv;
                    self.dirty |= topic::MEDIA;
                }
                Msg::Sound(s) => {
                    let vol_changed = (self.st.sound.volume - s.volume).abs() > 0.01 || self.st.sound.muted != s.muted;
                    let had_device = !self.st.sound.device.is_empty();
                    self.st.sound = s;
                    if vol_changed && had_device && self.active_slide.is_none() && self.panel().is_none() {
                        self.st.volume_until = Some(Instant::now() + Duration::from_millis(1800));
                    }
                    self.dirty |= topic::SOUND | topic::PILL;
                }
                Msg::Net(n) => {
                    self.st.net = n;
                    self.dirty |= topic::NET;
                }
                Msg::Screens(s) => {
                    self.st.screens = s;
                    self.dirty |= topic::POWER;
                }
                Msg::Schemes((m, p)) => {
                    self.st.mode = m;
                    self.st.plans = p;
                    self.st.battery = os::power::battery();
                    self.dirty |= topic::POWER;
                }
                Msg::InUse(u) => {
                    self.st.in_use = u;
                    self.dirty |= topic::PRIVACY;
                }
                Msg::Notes(ev) => match ev {
                    os::notify::Event::Denied => {
                        self.st.notes_denied = true;
                        self.dirty |= topic::NOTES;
                    }
                    os::notify::Event::All(notes, new_ids) => {
                        self.st.notes_denied = false;
                        for nid in &new_ids {
                            if let Some(note) = notes.iter().find(|n| n.id == *nid) {
                                if self.st.cfg.alerts.codes {
                                    if let Some(digits) = smooth_core::codes::find(&format!("{} {}", note.title, note.body)) {
                                        self.st.code = Some(Code {
                                            digits: digits.clone(),
                                            from: note.app.clone(),
                                            copied: false,
                                            until: Instant::now() + Duration::from_secs(45),
                                        });
                                        self.st.stash.push(
                                            StashKind::Code { code: digits, from: note.app.clone() },
                                            os::util::now(),
                                            None,
                                        );
                                        self.save_stash();
                                    }
                                }
                                if self.st.cfg.alerts.in_pill && !self.st.cfg.alerts.do_not_disturb {
                                    self.st.toast = Some(Toast {
                                        note: note.clone(),
                                        until: Instant::now() + Duration::from_secs(self.st.cfg.alerts.seconds as u64),
                                        to: To::Sender,
                                    });
                                }
                            }
                        }
                        self.st.notes = notes;
                        self.dirty |= topic::NOTES | topic::PILL | topic::LISTS;
                    }
                },
                Msg::Tray(os::tray::Event::Icons(icons)) => {
                    self.st.icons.borrow_mut().retain(|k, _| !k.starts_with("tray:"));
                    for (idx, ic) in icons.iter().enumerate() {
                        if let Some(px) = &ic.image {
                            self.st
                                .icons
                                .borrow_mut()
                                .insert(format!("tray:{idx}"), Some(Bitmap::new(px.w, px.h, px.bgra.clone())));
                        }
                    }
                    self.st.tray = icons;
                    self.dirty |= topic::TRAY | topic::VIEW;
                }
                Msg::Tray(os::tray::Event::Balloon { title, body, .. }) => {
                    self.say(&title, &body);
                }
                Msg::Windows(_) => {
                    self.st.wins = os::wins::Lister.list();
                    self.st.active = os::wins::foreground();
                    self.rebuild_tasks();
                    self.dirty |= topic::APPS | topic::VIEW;
                }
                Msg::Stats(s, top) => {
                    if self.st.cpu.len() >= 60 {
                        self.st.cpu.pop_front();
                    }
                    self.st.cpu.push_back(s.cpu);
                    if self.st.traffic.len() >= 60 {
                        self.st.traffic.pop_front();
                    }
                    self.st.traffic.push_back((s.down as f32, s.up as f32));
                    self.st.stats = s;
                    if let Some(t) = top {
                        self.st.top = t;
                    }
                    self.dirty |= topic::STATS;
                }
                Msg::Copied(c) => {
                    if self.st.cfg.feeds.clipboard {
                        self.ingest_copied(c, false);
                    }
                }
                Msg::Dropped(c) => {
                    self.ingest_copied(c, true);
                }
                Msg::Icon(key, px) => {
                    let bmp = px.map(|p| Bitmap::new(p.w, p.h, p.bgra));
                    self.st.icons.borrow_mut().insert(key, bmp);
                    self.dirty |= topic::ICONS;
                }
                Msg::Uninstalled(id, name, res) => {
                    match res {
                        Ok(()) => {
                            self.st.apps.retain(|a| a.id != id);
                            self.st.icons.borrow_mut().remove(&id);
                            self.say(&tr("{} is uninstalled").replace("{}", &name), "");
                            jobs::apps(&self.link);
                        }
                        Err(e) => self.say(&format!("{}: {name}", tr("That did not work")), &e),
                    }
                }
                Msg::Apps(apps) => {
                    self.st.apps = apps;
                    // Retry any icon keys that failed before `.desktop` metadata finished loading
                    self.st.icons.borrow_mut().retain(|_, v| v.is_some());
                    self.rebuild_tasks();
                    if self.panel() == Some(&What::Start) {
                        let q = self.st.draft(Field::Search).to_string();
                        self.st.results = search::refresh(&self.st, &q, &self.st.results);
                    }
                    self.dirty |= topic::APPS | topic::ICONS | topic::SEARCH;
                }
                Msg::AppsChanged => jobs::apps(&self.link),
                Msg::Pins(pins) => {
                    self.st.shortcuts = pins;
                    self.rebuild_tasks();
                    self.dirty |= topic::APPS;
                }
                Msg::Name(exe, name) => {
                    self.st.names.insert(exe, name);
                    self.dirty |= topic::APPS;
                }
                Msg::Recent(r) => {
                    self.st.recent = r;
                    self.dirty |= topic::SEARCH;
                }
                Msg::Files(query, hits) => {
                    if self.st.draft(Field::Search).trim() == query.trim() {
                        self.st.results.retain(|h| !matches!(h.icon, IconRef::File(_)));
                        self.st.results.extend(hits.iter().map(search::file_hit));
                        search::sort(&mut self.st.results);
                        self.dirty |= topic::SEARCH;
                    }
                }
                Msg::Weather(w) => {
                    self.st.weather = w;
                    self.dirty |= topic::WEATHER;
                }
                Msg::Towns(t) => {
                    self.st.towns = t;
                    self.dirty |= topic::VIEW;
                }
                Msg::Events(ev) => {
                    self.st.events = ev;
                    self.dirty |= topic::AGENDA | topic::PILL;
                }
                Msg::Github(g) => {
                    self.st.github = g;
                    self.dirty |= topic::GITHUB;
                }
                Msg::Limits(plans, found) => {
                    self.st.accounts = plans;
                    self.st.found = found;
                    self.dirty |= topic::LIMITS;
                }
                Msg::Release(ans) => {
                    self.st.update.looked = Some(os::util::local_now());
                    match ans {
                        crate::update::Answer::Release(r) => {
                            self.st.update.release = Some(r);
                            self.st.update.stage = Stage::Rest;
                        }
                        crate::update::Answer::Current => {
                            self.st.update.stage = Stage::Rest;
                        }
                        crate::update::Answer::Failed => {
                            self.st.update.stage = Stage::Failed(tr("That did not work").into());
                        }
                    }
                    self.dirty |= topic::UPDATE | topic::VIEW;
                }
                Msg::Fetched(p) => {
                    self.st.update.stage = Stage::Fetching(p);
                    self.dirty |= topic::UPDATE;
                }
                Msg::Updated(res) => {
                    self.st.update.stage = match res {
                        Ok(()) => Stage::Rest,
                        Err(e) => Stage::Failed(e),
                    };
                    self.dirty |= topic::UPDATE;
                }
                Msg::Agents(a) => {
                    self.st.agents = a;
                    self.dirty |= topic::PILL | topic::NOTES;
                }
                Msg::Wallpaper(small, accent, blurred) => {
                    if let Some(a) = accent {
                        self.st.accent = a;
                    }
                    self.st.wallpaper = Some(Bitmap::new(small.w, small.h, small.bgra));
                    self.recompute_palette();
                    for (id, px) in blurred {
                        let bmp = Bitmap::new(px.w, px.h, px.bgra);
                        self.wall_blurs.insert(id, bmp.clone());
                        if let Some(o) = self.overlays.iter_mut().find(|o| o.m.id == id) {
                            o.set_wallpaper(&self.st, Some(bmp));
                        }
                    }
                    self.dirty |= topic::ALL;
                }
                Msg::Wallpapers(w) => {
                    self.st.wallpapers = w;
                    self.dirty |= topic::WALL;
                }
                Msg::ChosenIcon(id, path) => {
                    self.set(|c| {
                        c.bar.icons.insert(id, path);
                    });
                }
                Msg::Picked(Some((col, _, _, _))) => {
                    let hex = col.hex();
                    self.copy_text(&hex);
                    self.st.stash.push(StashKind::Text(hex.clone()), os::util::now(), None);
                    self.save_stash();
                    self.say(tr("Copied"), &hex);
                }
                Msg::Picked(None) => {}
            }
        }

        // Request any missing icons discovered during last paint
        let wanted: Vec<String> = self.st.wanted.borrow_mut().drain().collect();
        for key in wanted {
            if !self.st.icons.borrow().contains_key(&key) {
                self.st.icons.borrow_mut().insert(key.clone(), None);
                self.loader.load(key, None);
            }
        }

        // Periodic ticks (clock, timer countdown, pill expirations, stats sampling, screen time)
        let now_inst = Instant::now();
        let cur_local = os::util::local_now();
        if cur_local / 60 != self.st.now / 60 || now_inst.duration_since(self.last_clock) >= Duration::from_secs(15) {
            self.st.now = cur_local;
            self.st.day = Date::of(cur_local);
            self.st.battery = os::power::battery();
            self.last_clock = now_inst;
            self.dirty |= topic::CLOCK | topic::POWER;
        }

        if let Some(t) = &self.st.timer {
            if t.paused.is_none() {
                if t.left().is_zero() {
                    let focus = t.focus;
                    self.st.timer = None;
                    self.say(if focus { tr("Focus") } else { tr("Timer") }, tr("Time is up"));
                }
                self.dirty |= topic::TIMER | topic::PILL;
            }
        }

        if self.st.volume_until.is_some_and(|u| now_inst >= u) {
            self.st.volume_until = None;
            self.dirty |= topic::PILL;
        }
        if self.st.toast.as_ref().is_some_and(|t| now_inst >= t.until) {
            self.st.toast = None;
            self.dirty |= topic::PILL;
        }
        if self.st.shot.is_some_and(|s| now_inst >= s.until) {
            self.st.shot = None;
            self.dirty |= topic::PILL;
        }
        if self.st.code.as_ref().is_some_and(|c| now_inst >= c.until) {
            self.st.code = None;
            self.dirty |= topic::PILL;
        }

        // Poll stats only when a stats island or widget is shown!
        let wants_stats = self.st.cfg.bar.order.iter().any(|i| matches!(i, Island::Cpu | Island::Memory | Island::Disk | Island::Network))
            || matches!(self.panel(), Some(What::Widget(Island::Cpu | Island::Memory | Island::Disk | Island::Network)));
        if wants_stats && now_inst.duration_since(self.last_stats) >= Duration::from_secs(2) {
            self.last_stats = now_inst;
            let top = match self.panel() {
                Some(What::Widget(Island::Memory)) => Some(true),
                Some(What::Widget(Island::Cpu)) => Some(false),
                _ => None,
            };
            let disks = self.st.cfg.bar.order.contains(&Island::Disk) || self.panel() == Some(&What::Widget(Island::Disk));
            let _ = self.to_stats.send(StatsAsk {
                disks,
                disk_activity: disks,
                top,
            });
        }

        if now_inst.duration_since(self.last_limits) >= Duration::from_secs(90) {
            self.last_limits = now_inst;
            jobs::limits(&self.link, &self.st.cfg.ai);
        }

        // Screen time tracking for active foreground app
        if self.st.cfg.bar.order.contains(&Island::ScreenTime) && now_inst.duration_since(self.last_screen_tick) >= Duration::from_secs(30) {
            let secs = now_inst.duration_since(self.last_screen_tick).as_secs() as i64;
            self.last_screen_tick = now_inst;
            if let Some(app_id) = self.st.owner.get(&self.st.active).cloned() {
                self.st.screen.add(self.st.today(), &app_id, secs);
                let _ = store::save(&file("screen.json"), &self.st.screen);
                self.dirty |= topic::SCREEN;
            }
        }
    }

    pub fn sync_overlays(&mut self) {
        if self.dirty == 0 {
            return;
        }
        let motion = self.motion();
        let dirty = std::mem::take(&mut self.dirty);
        for o in &mut self.overlays {
            o.sync(&self.st, &self.shown, dirty, motion);
        }
    }

    pub fn handle_ipc(&mut self, cmd: &str) {
        let mon = self.st.monitor.max(self.st.main).max(1);
        match cmd {
            "quit" => self.should_quit = true,
            "show" | "settings" => self.open(What::Settings(Page::General), Some(mon), None),
            "toggle:start" | "start" => self.toggle_panel(What::Start, mon),
            "toggle:home" | "home" => self.toggle_panel(What::Home, mon),
            "toggle:quick" | "quick" => self.toggle_panel(What::Quick(Quick::Main), mon),
            "toggle:clips" | "clips" => self.toggle_panel(What::Clips, mon),
            "toggle:switcher" | "switcher" => self.toggle_panel(What::Switcher, mon),
            "toggle:weather" | "weather" => self.toggle_panel(What::Weather, mon),
            "toggle:notes" | "notes" => {
                self.st.tab = Tab::Notes;
                self.toggle_panel(What::Home, mon);
            }
            _ => {}
        }
    }

    fn toggle_panel(&mut self, what: What, mon: isize) {
        if self.is_open(&what, mon) {
            self.close(true);
        } else {
            self.open(what, Some(mon), None);
        }
    }

    fn handle_hotkey(&mut self, k: os::keys::Key) {
        let mon = self.st.monitor.max(self.st.main).max(1);
        match k {
            os::keys::Key::Start => self.toggle_panel(What::Start, mon),
            os::keys::Key::Quick => self.toggle_panel(What::Quick(Quick::Main), mon),
            os::keys::Key::Notes => {
                self.st.tab = Tab::Notes;
                self.toggle_panel(What::Home, mon);
            }
            os::keys::Key::Volume => self.toggle_panel(What::Quick(Quick::Sound), mon),
            os::keys::Key::Clips => self.toggle_panel(What::Clips, mon),
            os::keys::Key::Tray => self.toggle_panel(What::Quick(Quick::Main), mon),
            os::keys::Key::Tab(_) => self.toggle_panel(What::Switcher, mon),
            os::keys::Key::VolumeStep(d) => {
                let _ = self.to_audio.send(os::audio::Cmd::Step(d));
            }
            os::keys::Key::Mute => {
                let _ = self.to_audio.send(os::audio::Cmd::ToggleMute);
            }
            _ => {}
        }
    }

    pub fn pointer_moved(&mut self, monitor: isize, lx: f32, ly: f32) -> bool {
        self.st.monitor = monitor;
        if let Some(sl) = self.active_slide.clone() {
            if sl.monitor == monitor {
                let v = ((lx - sl.rect.x) / sl.rect.w.max(1.0)).clamp(0.0, 1.0);
                self.apply_slide(&sl.slide, v);
                return true;
            }
        }

        let motion = self.motion();
        let prev_side = self.overlays.iter().find(|o| o.m.id == monitor).map(|o| (o.side, o.revealed));
        let mut new_tip = None;
        let mut changed = false;
        if let Some(o) = self.overlays.iter_mut().find(|o| o.m.id == monitor) {
            let (tip, visual_changed) = o.update_pointer(&self.st, lx, ly, motion);
            new_tip = tip;
            changed |= visual_changed;
            if prev_side != Some((o.side, o.revealed)) {
                self.dirty |= topic::VIEW;
                changed = true;
            }
        }
        let next_panel = new_tip.map(|(text, from)| Panel {
            what: What::Tip(text),
            monitor,
            from,
        });
        if self.shown.tip != next_panel {
            self.shown.tip = next_panel;
            self.dirty |= topic::VIEW;
            changed = true;
        }
        changed
    }

    pub fn pointer_left(&mut self, monitor: isize) {
        let motion = self.motion();
        if let Some(o) = self.overlays.iter_mut().find(|o| o.m.id == monitor) {
            o.leave_pointer(motion);
        }
        if self.shown.tip.as_ref().is_some_and(|t| t.monitor == monitor) {
            self.shown.tip = None;
            self.dirty |= topic::VIEW;
        }
    }

    pub fn pointer_button(&mut self, monitor: isize, lx: f32, ly: f32, button: u32, pressed: bool) {
        self.pointer_button_serial(monitor, lx, ly, button, pressed, 0);
    }

    pub fn pointer_button_serial(
        &mut self,
        monitor: isize,
        lx: f32,
        ly: f32,
        button: u32,
        pressed: bool,
        serial: u32,
    ) {
        // Linux input-event-codes: BTN_LEFT = 0x110 (272), BTN_RIGHT = 0x111 (273), BTN_MIDDLE = 0x112 (274)
        if !pressed {
            self.active_slide = None;
            if let Some(o) = self.overlays.iter_mut().find(|o| o.m.id == monitor) {
                for (_, s, _) in &mut o.bar {
                    s.release_press();
                }
                for s in [&mut o.pop, &mut o.sheet, &mut o.menu] {
                    if let Some(s) = s {
                        s.release_press();
                    }
                }
            }
            if button == 0x110 {
                if let Some(pt) = self.pending_take.take() {
                    self.act(pt.act, pt.at);
                }
            }
            return;
        }

        self.shown.tip = None;
        let hit = self.overlays.iter().find(|o| o.m.id == monitor).and_then(|o| o.hit(lx, ly));
        let inside_slot = self.overlays.iter().find(|o| o.m.id == monitor).and_then(|o| o.contains_surface(lx, ly));

        let Some((slot, place, spot, screen_r)) = hit else {
            // Clicked outside any clickable spot: if outside open menu/panel, dismiss it!
            if inside_slot.is_none() {
                if self.shown.menu.is_some() {
                    self.close_menu();
                } else if self.shown.panel.is_some() {
                    self.close(true);
                }
            }
            return;
        };

        // Trigger bloom & press animation
        let motion = self.motion();
        let bloom_col = self.st.pal.raised;
        if let Some(o) = self.overlays.iter_mut().find(|o| o.m.id == monitor) {
            let scale = o.scale;
            if let Some(surf) = o.surface_mut(slot) {
                surf.press_spot(Some(place), lx, ly, scale, bloom_col, motion);
            }
        }

        let at = At {
            monitor,
            slot,
            from: screen_r,
            x: lx,
            y: ly,
        };

        match button {
            0x110 => {
                // Left click
                if spot.role == Role::Slider {
                    if let Act::Slide(sl) = spot.act {
                        let v = ((lx - screen_r.x) / screen_r.w.max(1.0)).clamp(0.0, 1.0);
                        self.apply_slide(&sl, v);
                        self.active_slide = Some(ActiveSlide {
                            monitor,
                            rect: screen_r,
                            slide: sl,
                        });
                        return;
                    }
                }
                if let Some(take_id) = spot.take {
                    self.pending_take = Some(PendingTake {
                        monitor,
                        serial,
                        start_x: lx,
                        start_y: ly,
                        take_id,
                        act: spot.act,
                        at,
                    });
                    return;
                }
                self.act(spot.act, at);
            }
            0x111 => {
                // Right click
                if !matches!(spot.alt, Act::None) {
                    self.act(spot.alt, at);
                }
            }
            0x112 => {
                // Middle click on app icon: launch new window or close app
                if let Act::App(id) = spot.act {
                    if self.st.cfg.bar.middle_click_closes {
                        self.act(Act::CloseApp(id), at);
                    } else {
                        self.act(Act::NewWindow(id), at);
                    }
                }
            }
            _ => {}
        }
    }

    pub fn pointer_scroll(&mut self, monitor: isize, lx: f32, ly: f32, dy: f32) -> bool {
        let motion = self.motion();
        let no_panel = self.panel().is_none();
        if let Some(o) = self.overlays.iter_mut().find(|o| o.m.id == monitor) {
            if let Some(slot) = o.contains_surface(lx, ly) {
                if matches!(slot, Slot::Bar(Island::Status)) && no_panel {
                    // Scroll over Status island adjusts system volume smoothly!
                    let step = if dy < 0.0 { 4 } else { -4 };
                    let _ = self.to_audio.send(os::audio::Cmd::Step(step));
                    return true;
                }
                if let Some(surf) = o.surface_mut(slot) {
                    return surf.scroll_by(dy, motion);
                }
            }
        }
        false
    }

    fn apply_slide(&mut self, slide: &Slide, v: f32) {
        let v = v.clamp(0.0, 1.0);
        match slide {
            Slide::Volume => {
                self.st.sound.volume = v;
                self.st.sound.muted = false;
                let _ = self.to_audio.send(os::audio::Cmd::Volume(v));
                self.dirty |= topic::SOUND | topic::PILL;
            }
            Slide::Brightness(mon) => {
                for s in &mut self.st.screens {
                    if s.monitor == *mon {
                        s.level = v;
                    }
                }
                let _ = self.to_bright.send(os::power::Cmd::Set(*mon, v));
                self.dirty |= topic::POWER;
            }
            Slide::App(exe) => {
                for s in &mut self.st.sound.sessions {
                    if s.exe == *exe {
                        s.volume = v;
                    }
                }
                let _ = self.to_audio.send(os::audio::Cmd::Session(exe.clone(), v));
                self.dirty |= topic::SOUND;
            }
            Slide::Seek => {
                if let Some(t) = &mut self.st.track {
                    let pos = t.duration * v as f64;
                    t.position = pos;
                    t.at = Instant::now();
                    let _ = self.to_media.send(os::media::Cmd::Seek(pos));
                    self.dirty |= topic::MEDIA;
                }
            }
            Slide::Tint => {
                let tint = 0.3 + v * 0.65;
                self.set(|c| c.look.tint = tint);
            }
            Slide::IconSize => {
                let sz = (Bar::ICON_SIZE_MIN + v * (Bar::ICON_SIZE_MAX - Bar::ICON_SIZE_MIN)).round();
                self.set(|c| c.bar.icon_size = sz);
            }
            Slide::AntigravityWeek
            | Slide::AntigravitySession
            | Slide::AntigravityPartnerWeek
            | Slide::AntigravityPartnerSession => {
                let used = match self.st.cfg.ai.count {
                    smooth_core::config::Count::Left => ((1.0 - v) * 100.0).round(),
                    smooth_core::config::Count::Used => (v * 100.0).round(),
                }
                .clamp(0.0, 100.0);
                let now = os::util::now();
                let mut sync = jobs::read_antigravity_sync().unwrap_or_default();
                let target_id = if matches!(slide, Slide::AntigravityWeek | Slide::AntigravitySession) {
                    "antigravity"
                } else {
                    "antigravity_partner"
                };
                let is_week = matches!(slide, Slide::AntigravityWeek | Slide::AntigravityPartnerWeek);

                for p in &mut self.st.accounts {
                    if p.id == "antigravity" || p.id == "antigravity_partner" {
                        p.seen = now;
                        for w in &mut p.windows {
                            let win_is_week = w.length >= 2 * smooth_core::date::DAY;
                            if p.id == target_id && win_is_week == is_week {
                                w.used = used;
                            }
                            match (p.id.as_str(), win_is_week) {
                                ("antigravity", true) => {
                                    sync.weekly_used = w.used;
                                    sync.weekly_resets_at = w.resets_at;
                                }
                                ("antigravity", false) => {
                                    sync.five_hour_used = w.used;
                                    sync.five_hour_resets_at = w.resets_at;
                                }
                                ("antigravity_partner", true) => {
                                    sync.partner_weekly_used = w.used;
                                    sync.partner_weekly_resets_at = w.resets_at;
                                }
                                ("antigravity_partner", false) => {
                                    sync.partner_five_hour_used = w.used;
                                    sync.partner_five_hour_resets_at = w.resets_at;
                                }
                                _ => {}
                            }
                        }
                    }
                }
                sync.synced_at = now;
                if let Ok(json) = serde_json::to_string(&sync) {
                    let _ = smooth_core::store::write_atomic(&jobs::antigravity_sync_file(), json.as_bytes());
                }
                self.dirty |= topic::LIMITS | topic::VIEW;
            }
        }
    }

    pub fn key_pressed(&mut self, sym: u32, utf8: &str, mods: ModState) {
        use xkeysym::key;
        let mon = self.st.monitor.max(self.st.main).max(1);
        let at = At {
            monitor: mon,
            slot: Slot::Pop,
            from: Rect::default(),
            x: 0.0,
            y: 0.0,
        };

        // 1. Escape closes menu first, then panel
        if sym == key::Escape {
            if self.shown.menu.is_some() {
                self.close_menu();
            } else {
                self.close(true);
            }
            return;
        }

        // 2. Panel-level list navigation (Start search, Clipboard, Switcher)
        match self.panel().cloned() {
            Some(What::Start) => {
                if sym == key::Down {
                    if !self.st.results.is_empty() {
                        self.st.selected = (self.st.selected + 1).min(self.st.results.len().min(crate::views::start::ROWS) - 1);
                        self.dirty |= topic::SEARCH;
                    }
                    return;
                }
                if sym == key::Up {
                    self.st.selected = self.st.selected.saturating_sub(1);
                    self.dirty |= topic::SEARCH;
                    return;
                }
                if sym == key::Return || sym == key::KP_Enter {
                    if let Some(hit) = self.st.results.get(self.st.selected).cloned() {
                        if mods.ctrl {
                            if let Act::Launch(id) = hit.act {
                                self.act(Act::Admin(id), at);
                                return;
                            }
                        }
                        self.act(hit.act, at);
                    }
                    return;
                }
            }
            Some(What::Clips) => {
                if sym == key::Down {
                    if !self.st.clips.is_empty() {
                        self.st.selected = (self.st.selected + 1).min(self.st.clips.len() - 1);
                        self.dirty |= topic::VIEW;
                    }
                    return;
                }
                if sym == key::Up {
                    self.st.selected = self.st.selected.saturating_sub(1);
                    self.dirty |= topic::VIEW;
                    return;
                }
                if sym == key::Tab && mods.ctrl {
                    let all = smooth_core::stash::Sort::ALL;
                    let idx = all.iter().position(|s| *s == self.st.sort).unwrap_or(0);
                    let next = all[(idx + 1) % all.len()];
                    self.act(Act::Sort(next), at);
                    return;
                }
                if let Some(&id) = self.st.clips.get(self.st.selected) {
                    if sym == key::Return || sym == key::KP_Enter {
                        if mods.ctrl {
                            self.act(Act::StashCopy(id), at);
                        } else {
                            self.act(Act::Paste(id), at);
                        }
                        return;
                    }
                    if mods.ctrl && (sym == key::p || sym == key::P) {
                        self.act(Act::StashPin(id), at);
                        return;
                    }
                    if sym == key::Delete && self.st.draft(Field::Clips).is_empty() {
                        self.act(Act::StashDelete(id), at);
                        return;
                    }
                }
            }
            Some(What::Switcher) => {
                if sym == key::Tab || sym == key::Right || sym == key::Down {
                    if !self.st.switch.is_empty() {
                        self.st.selected = (self.st.selected + 1) % self.st.switch.len();
                        self.dirty |= topic::VIEW;
                    }
                    return;
                }
                if sym == key::Left || sym == key::Up || sym == key::ISO_Left_Tab {
                    if !self.st.switch.is_empty() {
                        self.st.selected = (self.st.selected + self.st.switch.len() - 1) % self.st.switch.len();
                        self.dirty |= topic::VIEW;
                    }
                    return;
                }
                if sym == key::Return || sym == key::KP_Enter {
                    if let Some(&hwnd) = self.st.switch.get(self.st.selected) {
                        self.act(Act::Window(hwnd), at);
                    }
                    return;
                }
                if sym == key::Delete && self.st.draft(Field::Filter).is_empty() {
                    if let Some(&hwnd) = self.st.switch.get(self.st.selected) {
                        self.act(Act::CloseWindow(hwnd), at);
                    }
                    return;
                }
                if self.st.draft(Field::Filter).is_empty() && (key::_1..=key::_9).contains(&sym) {
                    let idx = (sym - key::_1) as usize;
                    if let Some(&hwnd) = self.st.switch.get(idx) {
                        self.act(Act::Window(hwnd), at);
                        return;
                    }
                }
            }
            _ => {}
        }

        // 3. Active TextBox editing
        let Some(field) = self.st.field else { return };
        if sym == key::Return || sym == key::KP_Enter {
            self.submit(field);
            return;
        }
        let tb = self.st.drafts.entry(field).or_default();
        let mut edited = true;
        use smooth_core::edit::Move;
        match sym {
            key::BackSpace => {
                tb.delete(if mods.ctrl { Move::WordLeft } else { Move::Left });
            }
            key::Delete => tb.delete(if mods.ctrl { Move::WordRight } else { Move::Right }),
            key::Left => tb.go(if mods.ctrl { Move::WordLeft } else { Move::Left }, mods.shift),
            key::Right => tb.go(if mods.ctrl { Move::WordRight } else { Move::Right }, mods.shift),
            key::Home => tb.go(Move::Start, mods.shift),
            key::End => tb.go(Move::End, mods.shift),
            key::a | key::A if mods.ctrl => tb.select_all(),
            key::c | key::C if mods.ctrl => {
                let sel = tb.selected().to_string();
                if !sel.is_empty() {
                    self.copy_text(&sel);
                }
                edited = false;
            }
            key::x | key::X if mods.ctrl => {
                let sel = tb.selected().to_string();
                if !sel.is_empty() {
                    self.copy_text(&sel);
                    let tb = self.st.drafts.entry(field).or_default();
                    tb.insert("");
                }
            }
            key::v | key::V if mods.ctrl => {
                if let Some(os::clipboard::Clip::Text(pasted)) = os::clipboard::read(0) {
                    let clean: String = pasted.chars().filter(|c| *c != '\n' && *c != '\r').collect();
                    tb.insert(&clean);
                }
            }
            _ if !mods.ctrl && !mods.alt && !utf8.is_empty() => {
                tb.insert(utf8);
            }
            _ => {
                edited = false;
            }
        }

        if edited {
            self.on_field_edited(field);
            self.dirty |= topic::EDIT | topic::VIEW;
        }
    }

    fn on_field_edited(&mut self, field: Field) {
        match field {
            Field::Search => {
                let q = self.st.draft(Field::Search).to_string();
                self.st.results = search::results(&self.st, &q);
                self.st.selected = 0;
                if q.trim().chars().count() >= 2 {
                    jobs::files(&self.link, q);
                }
                self.dirty |= topic::SEARCH;
            }
            Field::Clips => {
                self.refresh_clips();
                self.dirty |= topic::LISTS;
            }
            Field::Filter => {
                let q = self.st.draft(Field::Filter).trim().to_lowercase();
                self.st.switch = self
                    .st
                    .wins
                    .iter()
                    .filter(|w| {
                        q.is_empty()
                            || w.title.to_lowercase().contains(&q)
                            || self.st.owner.get(&w.hwnd).is_some_and(|id| self.st.app_name(id).to_lowercase().contains(&q))
                    })
                    .map(|w| w.hwnd)
                    .collect();
                self.st.selected = 0;
            }
            Field::Town => {
                let q = self.st.draft(Field::Town).trim().to_string();
                if q.chars().count() >= 2 {
                    jobs::towns(&self.link, &q);
                } else {
                    self.st.towns.clear();
                }
            }
            _ => {}
        }
    }

    pub fn wants_keyboard(&self) -> bool {
        self.shown.menu.is_some() || self.shown.panel.is_some() || self.st.field.is_some()
    }

    pub fn save_todos(&self) {
        let _ = store::save(&file("todos.json"), &self.st.todos);
    }
    pub fn save_events(&self) {
        let _ = store::save(&file("events.json"), &self.st.own);
    }
    pub fn save_stash(&self) {
        let _ = store::save(&file("stash.json"), &self.st.stash);
    }
    pub fn save_all(&self) {
        let _ = self.st.cfg.save(&file("config.toml"));
        self.save_todos();
        self.save_events();
        self.save_stash();
        let _ = store::save(&file("screen.json"), &self.st.screen);
    }
}

impl Drop for App {
    fn drop(&mut self) {
        self.save_all();
        if !self.trial {
            os::taskbar::restore();
        }
    }
}
