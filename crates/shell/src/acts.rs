//! Executing UI actions (`Act`) dispatched by clicks, right-clicks, sliders, text fields, and shortcuts.
use crate::app::App;
use crate::jobs;
use crate::overlay::{grows_from, panel_owner, Slot};
use crate::state::*;
use crate::surface::{Poke, LEAP, STEP};
use crate::views::topic;
use smooth_core::edit::TextBox;
use smooth_core::i18n::tr;
use smooth_core::removal::Remove;
use smooth_core::store::{OwnEvent, Todo};
use smooth_core::{quickadd, Rect};
use smooth_platform::{apps, audio, media, net, notify, power, taskbar, util, wallpaper, wins};
use std::time::{Duration, Instant};

#[derive(Clone, Copy)]
pub struct At {
    pub monitor: isize,
    pub slot: Slot,
    pub from: Rect,
    pub x: f32,
    pub y: f32,
}

impl App {
    pub fn show_desktop(&mut self) {
        self.close(false);
        if !taskbar::toggle_desktop() {
            self.say(tr("Show desktop"), tr("That did not work"));
        }
    }

    pub fn act(&mut self, a: Act, at: At) {
        if at.slot == Slot::Menu {
            self.close_menu();
        }
        match a {
            Act::None | Act::Slide(_) => {}
            Act::Open(What::Menu(m)) => {
                if matches!(at.slot, Slot::Bar(i) if self.panel().is_some_and(|p| grows_from(&self.st, p) != Some(i))) {
                    self.close(false);
                }
                self.open_menu(What::Menu(m), at.monitor, at.x, at.y);
            }
            Act::Open(What::Shot) => self.open(What::Shot, Some(at.monitor), Some(at.from)),
            Act::Open(w) => {
                let from = matches!(w, What::Windows(_)).then_some(at.from);
                self.open(w, Some(at.monitor), from);
            }
            Act::Toggle(w) => {
                if self.is_open(&w, at.monitor) {
                    self.close(true);
                } else {
                    let from = (self.st.cfg.bar.floating_panels && panel_owner(&w).is_some()
                        || matches!(w, What::Widget(smooth_core::config::Island::Apps)))
                    .then_some(at.from);
                    self.open(w, Some(at.monitor), from);
                }
            }
            Act::Close => self.close(true),

            Act::App(id) => self.click_app(&id, at.monitor),
            Act::Windows(id) => self.open(What::Windows(id), Some(at.monitor), Some(at.from)),
            Act::Launch(id) => self.launch(id, false),
            Act::Admin(id) => self.launch(id, true),
            Act::NewWindow(id) => self.launch(id, false),
            Act::Pin(id) => {
                let mut v = self.st.pins().to_vec();
                if !v.contains(&id) {
                    v.push(id);
                }
                self.set(|c| c.bar.pins = Some(v));
            }
            Act::Unpin(id) => {
                let mut v = self.st.pins().to_vec();
                v.retain(|p| *p != id);
                self.set(|c| c.bar.pins = Some(v));
            }
            Act::StartPin(id, on) => {
                let mut v = crate::views::start::pinned(&self.st);
                v.retain(|p| *p != id);
                if on {
                    v.push(id);
                }
                self.set(|c| c.bar.start_pins = Some(v));
            }
            Act::Uninstall(id) => {
                self.close(false);
                if let Some(a) = self.st.app(&id).cloned() {
                    if matches!(a.remove, Remove::Package(_)) {
                        self.say(&tr("Uninstalling {}").replace("{}", &a.name), "");
                    }
                    jobs::uninstall(&self.link, a);
                }
            }
            Act::HideApp(id) => self.set(|c| c.bar.hidden_apps.push(id)),
            Act::ChooseIcon(id) => {
                self.close(false);
                jobs::choose_icon(&self.link, id);
            }
            Act::ResetIcon(id) => self.set(|c| {
                c.bar.icons.remove(&id);
            }),
            Act::CloseApp(id) => {
                for h in self.windows_of(&id, at.monitor) {
                    wins::close(h);
                }
            }
            Act::EndTask(id) => {
                let mut pids: Vec<u32> = self
                    .st
                    .wins
                    .iter()
                    .filter(|w| self.st.owner.get(&w.hwnd) == Some(&id))
                    .map(|w| w.pid)
                    .filter(|p| *p > 1)
                    .collect();
                pids.sort_unstable();
                pids.dedup();
                if pids.is_empty() {
                    for h in self.windows_of(&id, at.monitor) {
                        wins::close(h);
                    }
                } else {
                    for p in pids {
                        let _ = wins::end_task(p);
                    }
                }
            }
            Act::EndProcess(pid) => {
                let _ = wins::end_task(pid);
            }
            Act::Window(h) => {
                self.close(false);
                wins::activate(h);
            }
            Act::ShowDesktop => self.show_desktop(),
            Act::CloseWindow(h) => {
                wins::close(h);
                self.st.wins.retain(|x| x.hwnd != h);
                self.st.switch.retain(|x| *x != h);
                self.st.selected = self.st.selected.min(self.st.switch.len().saturating_sub(1));
                self.dirty |= topic::ALL;
            }

            Act::Media(c) => {
                if c == media::Cmd::Toggle {
                    if let Some(t) = &mut self.st.track {
                        (t.position, t.at, t.playing) = (t.now(), Instant::now(), !t.playing);
                        self.dirty |= topic::MEDIA;
                    }
                }
                let _ = self.to_media.send(c);
            }
            Act::Timer(s) => self.start_timer(s, false),
            Act::Focus => self.start_timer(self.st.cfg.home.focus_minutes * 60, true),
            Act::TimerPause => {
                if let Some(t) = &mut self.st.timer {
                    match t.paused.take() {
                        Some(left) => t.ends = Instant::now() + left,
                        None => t.paused = Some(t.left()),
                    }
                }
                self.dirty |= topic::TIMER;
            }
            Act::TimerStop => {
                self.st.timer = None;
                self.dirty |= topic::TIMER;
            }

            Act::Tab(t) => {
                self.set_field(None);
                self.st.tab = t;
                self.dirty |= topic::VIEW;
            }
            Act::Paste(id) => {
                self.copy_stash_item(id);
                self.close(true);
            }
            Act::StashCopy(id) => {
                self.copy_stash_item(id);
            }
            Act::Sort(s) => {
                self.st.sort = s;
                self.refresh_clips();
                self.dirty |= topic::VIEW | topic::LISTS;
            }
            Act::Edit(p) => {
                self.close(false);
                util::thread("draw-on", move || {
                    apps::draw_on(&p);
                });
            }
            Act::StashPin(id) => {
                if let Some(i) = self.st.stash.items.iter_mut().find(|i| i.id == id) {
                    i.pinned ^= true;
                }
                self.refresh_clips();
                self.save_stash();
                self.dirty |= topic::LISTS;
            }
            Act::StashDelete(id) => {
                let gone = self.st.stash.remove(id);
                for path in gone {
                    let _ = std::fs::remove_file(&path);
                }
                self.refresh_clips();
                self.save_stash();
                self.dirty |= topic::LISTS;
            }
            Act::StashClear => {
                let gone = self.st.stash.clear();
                for path in gone {
                    let _ = std::fs::remove_file(&path);
                }
                self.refresh_clips();
                self.save_stash();
                self.dirty |= topic::LISTS;
            }
            Act::TodoDone(i) => {
                if let Some(t) = self.st.todos.get_mut(i) {
                    t.done ^= true;
                }
                self.save_todos();
                self.dirty |= topic::LISTS;
            }
            Act::TodoDelete(i) => {
                if i < self.st.todos.len() {
                    self.st.todos.remove(i);
                }
                self.save_todos();
                self.dirty |= topic::LISTS;
            }
            Act::Agent(id) => {
                if let Some(link) = smooth_platform::agents::root().and_then(|r| smooth_platform::agents::link(&r, &id)) {
                    self.act(Act::Url(link), at);
                }
            }
            Act::NoteOpen(id) => {
                let note = self
                    .st
                    .notes
                    .iter()
                    .find(|n| n.id == id)
                    .or(self.st.toast.as_ref().map(|t| &t.note))
                    .cloned();
                self.dismiss_note(id);
                match note {
                    Some(notify::Note { link: Some(l), .. }) => self.act(Act::Url(l), at),
                    Some(n) if !n.aumid.is_empty() => {
                        let sender = self.st.sender(&n);
                        self.show_app(&sender);
                    }
                    _ => {}
                }
            }
            Act::NoteDismiss(id) => self.dismiss_note(id),
            Act::NotesClear => {
                let _ = self.to_notify.send(notify::Cmd::Clear);
                self.st.notes.clear();
                self.st.toast = None;
                self.dirty |= topic::NOTES;
            }
            Act::CopyCode => {
                if let Some(c) = self.st.code.clone() {
                    if self.copy_text(&c.digits) {
                        self.st.code = Some(Code {
                            copied: true,
                            until: Instant::now() + Duration::from_millis(1800),
                            ..c
                        });
                        self.dirty |= topic::PILL;
                    }
                }
            }
            Act::Day(d) => {
                self.st.day = d;
                self.dirty |= topic::VIEW;
            }
            Act::Month => {
                self.st.month ^= true;
                self.dirty |= topic::VIEW;
            }
            Act::EventDelete(i) => {
                if i < self.st.own.len() {
                    self.st.own.remove(i);
                }
                self.save_events();
                self.dirty |= topic::AGENDA;
            }
            Act::Field(f) => self.set_field(Some(f)),
            Act::Submit(f) => self.submit(f),
            Act::Result(i) => {
                if let Some(h) = self.st.results.get(i).cloned() {
                    self.act(h.act, at);
                }
            }

            Act::Session(s) => {
                self.close(false);
                self.save_all();
                match s {
                    Session::Lock => util::session::lock(),
                    Session::Sleep => util::session::sleep(),
                    Session::SignOut => util::session::sign_out(),
                    Session::Restart => util::session::restart(),
                    Session::ShutDown => util::session::shut_down(),
                }
            }
            Act::Wifi(on) => {
                self.st.net.wifi = Some(on);
                let _ = self.to_net.send(net::Cmd::WifiPower(on));
                if on {
                    let _ = self.to_net.send(net::Cmd::Scan);
                }
                self.dirty |= topic::NET;
            }
            Act::RefreshWifi => {
                let _ = self.to_net.send(net::Cmd::Scan);
            }
            Act::Bluetooth(on) => {
                self.st.net.bluetooth = Some(on);
                let _ = self.to_net.send(net::Cmd::BluetoothPower(on));
                self.dirty |= topic::NET;
            }
            Act::Connect(ssid, ask) => {
                if ask {
                    self.st.drafts.insert(Field::WifiPassword, TextBox::default());
                    self.st.wifi_ask = Some(ssid);
                    self.set_field(Some(Field::WifiPassword));
                    self.dirty |= topic::VIEW;
                } else {
                    self.st.wifi_ask = None;
                    let _ = self.to_net.send(net::Cmd::Connect(ssid, None));
                }
            }
            Act::Disconnect => {
                let _ = self.to_net.send(net::Cmd::Disconnect);
            }
            Act::Output(id) => {
                self.st.sound.device.clone_from(&id);
                let _ = self.to_audio.send(audio::Cmd::Device(id));
                self.dirty |= topic::SOUND;
            }
            Act::Mixer => {
                self.st.mixer ^= true;
                let _ = self.to_audio.send(audio::Cmd::Watch(self.st.mixer));
                self.dirty |= topic::SOUND;
            }
            Act::Mute => {
                self.st.sound.muted ^= true;
                let _ = self.to_audio.send(audio::Cmd::ToggleMute);
                self.dirty |= topic::SOUND;
            }
            Act::MuteApp(exe, on) => {
                for s in self.st.sound.sessions.iter_mut().filter(|s| s.exe == exe) {
                    s.muted = on;
                }
                let _ = self.to_audio.send(audio::Cmd::SessionMute(exe, on));
                self.dirty |= topic::SOUND;
            }
            Act::Mode(m) => {
                self.st.mode = Some(m);
                let _ = self.to_power.send(power::Pick::Mode(m));
                self.dirty |= topic::POWER;
            }
            Act::Plan(id) => {
                self.st.plans.iter_mut().for_each(|p| p.active = p.id == id);
                let _ = self.to_power.send(power::Pick::Plan(id));
                self.dirty |= topic::POWER;
            }
            Act::Tray(idx) => {
                if let Some(icon) = self.st.tray.get(idx).cloned() {
                    self.close(false);
                    smooth_platform::tray::click(
                        &icon,
                        smooth_platform::tray::Click::Left,
                        at.x.round() as i32,
                        at.y.round() as i32,
                        at.from,
                    );
                }
            }
            Act::TrayMenu(idx) => {
                if let Some(icon) = self.st.tray.get(idx).cloned() {
                    let pid = (icon.pid > 1).then_some(icon.pid);
                    self.open_menu(What::Menu(Menu::Tray(pid, icon.pin_key)), at.monitor, at.x, at.y);
                }
            }
            Act::Wallpaper(p) => {
                let link = self.link.clone();
                let screens: Vec<_> = self.overlays.iter().map(|o| (o.m.id, o.m.x, o.m.y, o.m.w, o.m.h)).collect();
                util::thread("set-wallpaper", move || {
                    if wallpaper::set(&p) {
                        jobs::wallpaper(&link, (0, 0), screens);
                    }
                });
            }
            Act::ScreenDay(d) => {
                self.st.screen_day = d.clamp(-59, 0);
                self.dirty |= topic::VIEW | topic::SCREEN;
            }
            Act::Url(u) => {
                self.close(false);
                let shot = u.starts_with("ms-screenclip:");
                if shot {
                    smooth_platform::keys::mark_snip();
                }
                util::thread("open", move || {
                    if shot {
                        std::thread::sleep(Duration::from_millis(320));
                    }
                    util::open(&u);
                });
            }
            Act::Reveal(p) => {
                self.close(false);
                util::thread("reveal", move || util::reveal(&p));
            }
            Act::Copy(t) => {
                if self.copy_text(&t) {
                    self.close(true);
                    self.say(tr("Copied"), &t);
                }
            }
            Act::Town(t) => {
                self.st.drafts.insert(Field::Town, TextBox::default());
                self.set_field(None);
                self.set(move |c| c.weather.town = Some(t.clone()));
                if let Some(town) = &self.st.cfg.weather.town {
                    jobs::weather(&self.link, town);
                }
            }
            Act::Set(f) => self.set(|c| f(c)),
            Act::Autostart(on) => {
                if let Err(e) = crate::install::set_autostart(on) {
                    self.say(tr("That did not work"), &e);
                }
                self.st.autostart = crate::install::autostart();
                self.dirty |= topic::VIEW;
            }
            Act::Claude(to) => {
                let done = if to == Claude::Code {
                    crate::install::claude_setup()
                } else {
                    crate::install::claude_undo()
                };
                match &done {
                    Ok(()) if to == Claude::Code => {
                        self.say("Claude Code", tr("Connected. The limits appear after its next answer."));
                    }
                    Ok(()) => {}
                    Err(e) => self.say(tr("That did not work"), e),
                }
                if done.is_ok() || to == Claude::Off {
                    self.set(|c| c.ai.claude = to != Claude::Off);
                }
                jobs::limits(&self.link, &self.st.cfg.ai);
                self.st.claude_ready = crate::install::claude_ready();
                self.dirty |= topic::VIEW | topic::LIMITS;
            }
            Act::LookForUpdate => {
                self.st.update.stage = Stage::Looking;
                self.dirty |= topic::UPDATE | topic::VIEW;
                crate::update::look(&self.link);
            }
            Act::Update => {
                if let (Some(r), false) = (self.st.update.newer().cloned(), self.st.update.busy()) {
                    crate::update::fetch(&self.link, r, self.trial);
                }
            }
            Act::ColorPicker => {
                self.close(false);
                crate::pick::colour(&self.link);
            }
            Act::NightLight(on) => {
                self.set(|c| c.look.night_light = on);
                // If running under GNOME, sync native GNOME Night Light gsetting as well
                if std::env::var("XDG_CURRENT_DESKTOP")
                    .unwrap_or_default()
                    .to_ascii_uppercase()
                    .contains("GNOME")
                {
                    util::thread("night-light-gsettings", move || {
                        let _ = std::process::Command::new("gsettings")
                            .args([
                                "set",
                                "org.gnome.settings-daemon.plugins.color",
                                "night-light-enabled",
                                if on { "true" } else { "false" },
                            ])
                            .status();
                    });
                }
            }
            Act::Quit => {
                self.should_quit = true;
            }
            Act::RestartExplorer => {
                taskbar::restart_panel();
            }
        }
    }

    pub fn windows_of(&self, id: &str, monitor: isize) -> Vec<isize> {
        self.st.windows_on(id, monitor).iter().map(|w| w.hwnd).collect()
    }

    fn click_app(&mut self, id: &str, monitor: isize) {
        let w = self.windows_of(id, monitor);
        let front = w.iter().position(|h| *h == self.st.active);
        let away = front.is_some_and(|i| self.st.wins.iter().any(|x| x.hwnd == w[i] && x.minimized));
        let Some(first) = w.first().copied() else {
            return self.launch(id.to_string(), false);
        };
        let motion = self.motion();
        match front.filter(|_| !away) {
            Some(i) if w.len() == 1 => {
                self.close(false);
                for o in &mut self.overlays {
                    o.poke_app(id, Poke::Dip, motion);
                }
                wins::minimize(w[i]);
            }
            Some(_) => {
                self.close(false);
                for o in &mut self.overlays {
                    o.poke_app(id, Poke::Hop(STEP), motion);
                }
                wins::activate(*w.last().unwrap());
            }
            None => {
                self.close(false);
                for o in &mut self.overlays {
                    o.poke_app(id, Poke::Hop(STEP), motion);
                }
                wins::activate(first);
            }
        }
    }

    fn show_app(&mut self, id: &str) {
        let all: Vec<isize> = self
            .st
            .wins
            .iter()
            .filter(|w| self.st.owner.get(&w.hwnd).is_some_and(|o| o == id))
            .map(|w| w.hwnd)
            .collect();
        let Some(w) = smooth_core::tasks::to_show(&all, self.st.active) else {
            return self.launch(id.to_string(), false);
        };
        self.close(false);
        let motion = self.motion();
        for o in &mut self.overlays {
            o.poke_app(id, Poke::Hop(STEP), motion);
        }
        wins::activate(w);
    }

    fn launch(&mut self, id: String, admin: bool) {
        self.close(false);
        let motion = self.motion();
        for o in &mut self.overlays {
            o.poke_app(&id, Poke::Hop(LEAP), motion);
        }
        util::thread("launch", move || {
            apps::launch(&id, admin);
        });
    }

    fn start_timer(&mut self, secs: i64, focus: bool) {
        self.st.timer = Some(Timer {
            total: secs,
            ends: Instant::now() + Duration::from_secs(secs.max(1) as u64),
            paused: None,
            focus,
        });
        self.dirty |= topic::TIMER;
        if self.panel() == Some(&What::Start) {
            self.close(true);
        }
    }

    fn dismiss_note(&mut self, id: u32) {
        if id != 0 {
            let _ = self.to_notify.send(notify::Cmd::Remove(id));
            self.st.notes.retain(|n| n.id != id);
        }
        if self.st.toast.as_ref().is_some_and(|t| t.note.id == id) {
            self.st.toast = None;
        }
        self.dirty |= topic::NOTES;
    }

    pub fn submit(&mut self, f: Field) {
        let text = self.st.draft(f).trim().to_string();
        let clear = |a: &mut App| {
            a.st.drafts.insert(f, TextBox::default());
            a.dirty |= topic::EDIT;
        };
        match f {
            Field::Search | Field::Filter | Field::Clips => {}
            Field::Todo | Field::Agenda => {
                let today = self.st.today();
                let page = if f == Field::Agenda { self.st.day } else { today };
                let Some(e) = quickadd::parse(&text, today, page) else { return };
                let day = e.day;
                match (f, e.minutes) {
                    (Field::Todo, None) => {
                        self.st.todos.push(Todo { text: e.title, done: false, day });
                        self.save_todos();
                        self.dirty |= topic::LISTS;
                    }
                    (_, m) => {
                        self.st.own.push(OwnEvent { title: e.title, start: day.at(m.unwrap_or(0)) });
                        self.save_events();
                        self.dirty |= topic::AGENDA;
                        if f == Field::Todo {
                            self.st.day = day;
                        }
                    }
                }
                clear(self);
            }
            Field::Timer => {
                if let Some(s) = quickadd::duration(&text) {
                    clear(self);
                    self.set_field(None);
                    self.start_timer(s, false);
                }
            }
            Field::WifiPassword => {
                if let Some(ssid) = self.st.wifi_ask.take() {
                    let _ = self.to_net.send(net::Cmd::Connect(ssid, Some(self.st.draft(f).to_string())));
                }
                clear(self);
                self.set_field(None);
                self.dirty |= topic::VIEW;
            }
            Field::Town => {
                if let Some(t) = self.st.towns.first().cloned() {
                    clear(self);
                    self.set_field(None);
                    self.set(|c| c.weather.town = Some(t.clone()));
                    if let Some(town) = &self.st.cfg.weather.town {
                        jobs::weather(&self.link, town);
                    }
                }
            }
            Field::Calendar => {
                let url = text.replacen("webcal://", "https://", 1);
                if url.starts_with("http://") {
                    self.say(tr("Only addresses that start with https:// work"), "");
                } else if url.starts_with("https://") {
                    clear(self);
                    self.set_field(None);
                    self.set(|c| {
                        if !c.feeds.calendars.contains(&url) {
                            c.feeds.calendars.push(url);
                        }
                    });
                    jobs::calendars(&self.link, self.st.cfg.feeds.calendars.clone());
                }
            }
            Field::Limits => {
                let from = text.trim().trim_matches('"').to_string();
                if from.starts_with("http://") {
                    self.say(tr("Only addresses that start with https:// work"), "");
                } else if from.starts_with("https://") || std::path::Path::new(&from).is_file() {
                    clear(self);
                    self.set_field(None);
                    self.set(|c| {
                        if !c.ai.sources.contains(&from) {
                            c.ai.sources.push(from);
                        }
                    });
                    jobs::limits(&self.link, &self.st.cfg.ai);
                } else if !from.is_empty() {
                    self.say(tr("There is no such file"), &from);
                }
            }
            Field::Name | Field::Font | Field::Github => {
                self.commit_field();
                self.set_field(None);
            }
        }
    }

    pub fn commit_field(&mut self) {
        let Some(f) = self.st.field else { return };
        let t = self.st.draft(f).trim().to_string();
        match f {
            Field::Name => self.set(|c| c.general.name = t),
            Field::Font => {
                self.gfx.shared.set_family(&t);
                self.set(|c| c.look.font = t);
            }
            Field::Github => {
                let name = t.trim_end_matches('/').rsplit(['/', '@']).next().unwrap_or("").to_string();
                self.set(|c| c.feeds.github = name.clone());
                jobs::github(&self.link, &self.st.cfg.feeds.github);
            }
            _ => {}
        }
    }
}
