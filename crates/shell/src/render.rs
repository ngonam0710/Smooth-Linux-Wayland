//! Offline PNG renderer for inspecting any Smooth view (`smooth --render home out.png [light] [vi|en|...] [scale=1.5] [wall=...]`).
use crate::state::*;
use crate::ui::*;
use crate::{layout, views};
use smooth_compose::{Bitmap, Gfx, Painter};
use smooth_core::agents::{Agent, Phase};
use smooth_core::color::{rgb, Color, Palette};
use smooth_core::config::{Agents, Config, Island};
use smooth_core::date::Date;
use smooth_core::edit::TextBox;
use smooth_core::feeds::{Sky, Town, Weather};
use smooth_core::i18n::tr;
use smooth_core::ics::Event;
use smooth_core::release::{Note, Release, Version};
use smooth_core::removal::{Entry, Remove};
use smooth_core::stash::{Picture, Sort, StashKind};
use smooth_core::store::{OwnEvent, Todo};
use smooth_core::tasks::Task;
use smooth_core::usage::{Plan, Window};
use smooth_core::{rect, Rect};
use smooth_platform as os;
use smooth_platform::image::Pixels;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

pub fn run(args: &[String]) -> Result<(), String> {
    let has = |f: &str| args.iter().any(|a| a == f);
    let val = |f: &str| args.iter().find_map(|a| a.strip_prefix(f)?.strip_prefix('='));
    smooth_core::i18n::set_language(
        args.iter()
            .find(|a| smooth_core::i18n::find(a).is_some())
            .map_or("en", |a| a.as_str()),
    );
    let gfx = Gfx::new()?;
    gfx.shared.set_locale(smooth_core::i18n::tag());
    let scale: f32 = val("scale").and_then(|s| s.parse().ok()).unwrap_or(1.0);
    let default_wall = if has("light") {
        "/usr/share/backgrounds/cosmic/system76-cosmic-light.png"
    } else {
        "/usr/share/backgrounds/cosmic/system76-cosmic-dark.png"
    };
    let chosen_wall = val("wall").or_else(|| std::path::Path::new(default_wall).exists().then_some(default_wall));
    let mut st = demo(!has("light"), chosen_wall, val("accent").and_then(Color::parse));
    if has("night") {
        st.cfg.look.night_light = true;
    }
    let name = args.first().map_or("bar", |s| s.as_str());
    let Some(list) = pick(&mut st, name) else {
        return Err(format!("unknown view: {name}"));
    };
    let out = args.get(1).cloned().unwrap_or_else(|| "out.png".into());
    for _ in 0..2 {
        gfx.shared.cut();
        let (w, h, px) = paint(&gfx, &st, &list, scale)?;
        let wanted: Vec<String> = st.wanted.borrow_mut().drain().collect();
        for k in wanted {
            let i = crate::icons::load(&k, None).map(|p| Bitmap::new(p.w, p.h, p.bgra));
            st.icons.borrow_mut().insert(k, i);
        }
        os::image::save_png(std::path::Path::new(&out), &Pixels { w, h, bgra: px })?;
    }
    for s in gfx.shared.cut() {
        eprintln!("note (trimmed): {s}");
    }
    Ok(())
}

fn pick(st: &mut State, name: &str) -> Option<Vec<What>> {
    let page = |s: &str| Page::ALL.into_iter().find(|p| format!("{p:?}").to_lowercase() == s);
    let island = |s: &str| Island::ALL.iter().copied().find(|i| format!("{i:?}").to_lowercase() == s);
    Some(vec![match name {
        "bar" => return Some(vec![]),
        "home" => What::Home,
        "month" => {
            st.month = true;
            st.tab = Tab::Todo;
            What::Home
        }
        "notes" => {
            st.tab = Tab::Notes;
            What::Home
        }
        "start" => What::Start,
        "search" => {
            st.drafts.insert(Field::Search, TextBox::new("co"));
            st.field = Some(Field::Search);
            st.results = crate::search::results(st, "co");
            What::Start
        }
        "code" => What::Code,
        "update" => {
            st.update = new_version(true);
            What::Update
        }
        "clips" | "clips-pictures" | "shot" | "pill-shot" => {
            copy(st);
            if name.ends_with("pictures") {
                st.sort = Sort::Pictures;
            }
            st.field = Some(Field::Clips);
            st.clips = st.stash.find(st.draft(Field::Clips), st.sort);
            st.selected = st.newest();
            match name {
                "shot" => What::Shot,
                "pill-shot" => {
                    (st.track, st.code) = (None, None);
                    What::Island(Island::Pill)
                }
                _ => What::Clips,
            }
        }
        "switcher" => What::Switcher,
        "quick" => What::Quick(Quick::Main),
        "wifi" => What::Quick(Quick::Wifi),
        "bluetooth" => What::Quick(Quick::Bluetooth),
        "sound" => What::Quick(Quick::Sound),
        "power" => What::Quick(Quick::Power),
        "weather" => What::Weather,
        "menu" => What::Menu(Menu::App("com.system76.CosmicTerm.desktop".into())),
        "welcome0" => What::Welcome(0),
        "welcome1" => What::Welcome(1),
        "welcome2" => What::Welcome(2),
        _ => match name.split_once('-') {
            Some(("settings", p)) => What::Settings(page(p)?),
            Some(("widget", i)) => What::Widget(island(i)?),
            Some(("pill", mode)) => {
                if mode != "music" {
                    st.track = None;
                }
                let soon = Instant::now() + Duration::from_secs(60);
                match mode {
                    "toast" => st.toast = st.notes.first().map(|n| Toast { note: n.clone(), until: soon, to: To::Sender }),
                    "agent" => st.agents = Some(vec![Agent {
                        id: "1".into(),
                        title: "Wayland layer-shell port".into(),
                        project: "smooth-linux".into(),
                        run: String::new(),
                        phase: Phase::Question,
                    }]),
                    "volume" => st.volume_until = Some(soon),
                    "timer" => st.timer = Some(Timer {
                        total: 1500,
                        ends: Instant::now() + Duration::from_secs(1112),
                        paused: None,
                        focus: true,
                    }),
                    _ => {}
                }
                st.cfg.alerts.agents = Agents::All;
                if mode != "code" {
                    st.code = None;
                }
                What::Island(Island::Pill)
            }
            _ => return None,
        },
    }])
}

fn copy(st: &mut State) {
    let utc = os::util::now();
    for (i, wall) in os::wallpaper::choices(4).into_iter().enumerate() {
        if let Ok(Pixels { w, h, .. }) = os::image::load(&wall, 1024) {
            let bytes = std::fs::metadata(&wall).map_or(0, |m| m.len());
            st.stash.push(StashKind::Image(wall), utc - 3600 * (4 - i as i64), Some(Picture { w, h, bytes, shot: i % 2 == 1 }));
        }
    }
    st.stash.push(StashKind::Text("#957ed9".into()), utc - 400, None);
    st.stash.push(
        StashKind::Text("The harbour office opens at eight. Bring the blue folder and both sets of keys.".into()),
        utc - 200,
        None,
    );
    st.stash.push(StashKind::Files(vec!["/usr/bin/cosmic-term".into(), "/etc/os-release".into()]), utc - 120, None);
    st.stash.push(StashKind::Text("https://www.rust-lang.org/learn".into()), utc - 50, None);
    if let Some(i) = st.stash.items.iter().find(|i| i.shot()) {
        st.shot = Some(Shot { id: i.id, until: Instant::now() + Duration::from_secs(60), away: false });
    }
}

fn new_version(newer: bool) -> Update {
    let own = Version::own();
    let notes = vec![
        Note::Head("New on Pop!_OS COSMIC".into()),
        Note::Item("Native Wayland layer-shell floating glass islands and dynamic pill.".into()),
        Note::Item("Direct integration with COSMIC toplevel management, PipeWire, MPRIS, and system76-power.".into()),
    ];
    let version = if newer { Version(own.0, own.1 + 1, 0) } else { own };
    let release = Release {
        version,
        notes,
        url: String::new(),
        api: String::new(),
        size: 1,
        sum: String::new(),
        page: String::new(),
    };
    Update {
        release: Some(release),
        stage: Stage::Rest,
        looked: Some(Date::new(2026, 12, 28).at(16 * 60)),
    }
}

fn glass(p: &mut Painter, st: &State, r: Rect, radius: f32) {
    for i in (1..=12).rev() {
        let g = i as f32 * 1.8;
        p.fill(
            rect(r.x - g, r.y - g + 5.0, r.w + 2.0 * g, r.h + 2.0 * g),
            radius + g,
            Color::BLACK.alpha(if st.pal.dark { 0.020 } else { 0.008 }),
        );
    }
    p.fill_gradient(r, radius, &[(0.0, st.pal.tint.0), (1.0, st.pal.tint.1)], false);
    p.stroke(r, radius, 1.0, st.pal.rim);
}

pub fn view(p: &mut Painter, st: &State, ctx: Ctx, w: &What, r: Rect) -> Out {
    let mut out = Out::default();
    p.inner(r, |p| {
        let mut ui = Ui::new(p, st, ctx);
        views::draw(&mut ui, w);
        out = ui.out;
        if let Some((r, q)) = out.ring {
            p.stroke(r, q, 2.0, st.pal.accent);
        }
        for s in &out.sprites {
            draw_sprite(p, &st.pal, &s.draw, s.r);
        }
        if let Some((r, c)) = out.wave {
            for i in 0..5 {
                let h = r.h * [0.45, 0.8, 1.0, 0.6, 0.3][i];
                p.fill(rect(r.x + i as f32 * 5.6, r.cy() - h / 2.0, 3.4, h), 1.7, c);
            }
        }
        if let Some((r, ref t, s)) = out.marquee {
            p.text(t, r, s);
        }
        if let Some(r) = out.caret {
            p.fill(r, 0.8, st.pal.accent);
        }
        for (hwnd, r) in &out.thumbs {
            p.fill_gradient(*r, 9.0, &[(0.0, rgb(0x2b3350)), (1.0, rgb(0x10131f))], false);
            if let Some(id) = st.owner.get(hwnd) {
                if let Some(bmp) = st.icon(id) {
                    p.image_fit(&bmp, r.center(44.0, 44.0), 1.0);
                }
            }
        }
        if let Some((r, h)) = out.body {
            p.clip(r);
            p.inner(rect(r.x, r.y, r.w, h), |p| {
                let mut ui = Ui::new(p, st, ctx);
                views::body(&mut ui, w);
                let o = ui.out;
                if let Some((r, q)) = o.ring {
                    p.stroke(r, q, 2.0, st.pal.accent);
                }
                if let Some(c) = o.caret {
                    p.fill(c, 0.8, st.pal.accent);
                }
            });
            p.unclip();
        }
    });
    out
}

fn paint(gfx: &Rc<Gfx>, st: &State, list: &[What], scale: f32) -> Result<(u32, u32, Vec<u8>), String> {
    let sh = &gfx.shared;
    let mut ctx = Ctx { apps: 10, monitor: 1, w: 1920.0, h: 1080.0 };
    let (w, h) = match list.first() {
        None => (1920.0, 120.0),
        Some(x) => {
            let s = views::size(st, sh, ctx, x);
            (s.0 + 80.0, s.1 + 80.0)
        }
    };
    let (pw, ph) = ((w * scale) as u32, (h * scale) as u32);
    let px = gfx.offscreen(pw, ph, scale, |p| {
        match &st.wallpaper {
            Some(b) => p.image(b, p.area(), 0.0, 1.0),
            None => p.fill_gradient(p.area(), 0.0, &[(0.0, rgb(0x3a4a7a)), (1.0, rgb(0xb0688c))], true),
        }
        match list.first() {
            None => {
                let all = layout::islands(st, sh, &mut ctx, None);
                for (i, r) in all {
                    let r = r.offset(0.0, h - ctx.h);
                    let what = What::Island(i);
                    glass(p, st, r, views::radius(&what, r.h));
                    view(p, st, ctx, &what, r);
                }
            }
            Some(x) => {
                let r = rect(40.0, 40.0, w - 80.0, h - 80.0);
                glass(p, st, r, views::radius(x, r.h));
                view(p, st, ctx, x, r);
            }
        }
    })?;
    Ok((pw, ph, px))
}

fn demo(dark: bool, wall: Option<&str>, accent: Option<Color>) -> State {
    let mut cfg = Config::default();
    let real_user = os::util::user_name();
    cfg.general.name = real_user.split_whitespace().next().unwrap_or("Nam").to_string();
    cfg.bar.order = vec![
        Island::Github,
        Island::Cpu,
        Island::Memory,
        Island::Status,
        Island::Pill,
        Island::Apps,
        Island::Ai,
        Island::Disk,
    ];
    cfg.weather.town = Some(Town {
        name: "Hà Nội".into(),
        region: "Việt Nam".into(),
        lat: 21.028,
        lon: 105.854,
    });
    cfg.feeds.github = "pop-os".into();
    let mut st = State::new(
        cfg,
        os::util::SystemLook {
            dark,
            transparency: true,
            animations: true,
            h24: true,
            language: smooth_core::i18n::language_code(),
            accent: None,
        },
    );
    let day = Date::new(2026, 12, 28);
    (st.now, st.day) = (day.at(16 * 60 + 29), day);
    st.user = real_user;

    let picture = wall.and_then(|f| os::image::load(f, 960).ok());
    if let Some(mut p) = picture {
        st.accent = accent
            .or_else(|| smooth_core::color::accent(&p.rgba()))
            .unwrap_or(st.accent);
        p.blur(8);
        st.wallpaper = Some(Bitmap::new(p.w, p.h, p.bgra));
    } else if let Some(a) = accent {
        st.accent = a;
    }
    st.pal = Palette::new(dark, st.accent, st.cfg.look.tint);

    // Use real Pop!_OS installed apps and SVG/PNG icons!
    let real_apps = os::apps::installed();
    let pins: Vec<String> = os::apps::taskbar_pins().into_iter().map(|s| s.id).collect();
    st.apps = real_apps;
    st.taskbar_pins = pins.clone();
    st.tasks = pins
        .iter()
        .enumerate()
        .map(|(i, id)| Task {
            id: id.clone(),
            windows: if i % 2 == 0 { vec![(i as isize + 1) * 10] } else { vec![] },
            pinned: true,
        })
        .collect();
    for t in &st.tasks {
        for &w in &t.windows {
            st.owner.insert(w, t.id.clone());
            st.wins.push(os::wins::Win {
                hwnd: w,
                title: format!("{} — Pop!_OS", st.app_name(&t.id)),
                aumid: t.id.clone(),
                exe: String::new(),
                pid: 1000 + w as u32,
                minimized: false,
                monitor: 1,
            });
        }
    }
    if let Some(first_w) = st.wins.first() {
        st.active = first_w.hwnd;
    }
    st.switch = st.wins.iter().map(|w| w.hwnd).collect();

    // Rich cover art
    let mut cover = Vec::with_capacity(96 * 96 * 4);
    for y in 0..96u32 {
        for x in 0..96u32 {
            let d = ((x as f32 - 58.0).hypot(y as f32 - 38.0) / 28.0).min(1.0);
            cover.extend_from_slice(&[
                (170.0 - 65.0 * d) as u8,
                (115.0 + 70.0 * (1.0 - d)) as u8,
                (245.0 - 55.0 * d - y as f32 * 0.5) as u8,
                255,
            ]);
        }
    }
    let cover = Arc::new(Pixels { w: 96, h: 96, bgra: cover });
    let tint = smooth_core::color::accent(&cover.rgba());
    st.cover = Some((cover.clone(), Bitmap::new(96, 96, cover.bgra.clone()), tint));
    st.track = Some(os::media::Track {
        app: "firefox.desktop".into(),
        title: "Northern Lights".into(),
        artist: "The Quiet Hours".into(),
        cover: Some(cover),
        playing: true,
        position: 83.0,
        duration: 214.0,
        at: Instant::now(),
        can_next: true,
        can_prev: true,
        can_seek: true,
        sources: 2,
    });

    st.sound = os::audio::Sound {
        volume: 0.68,
        muted: false,
        device: "alsa_output".into(),
        devices: vec![
            os::audio::Device { id: "alsa_output".into(), name: "PipeWire Headphones".into(), headphones: true },
            os::audio::Device { id: "speakers".into(), name: "Built-in Audio".into(), headphones: false },
        ],
        sessions: vec![
            os::audio::Session { exe: "firefox".into(), volume: 0.85, muted: false, playing: true },
            os::audio::Session { exe: "cosmic-player".into(), volume: 0.5, muted: false, playing: false },
        ],
    };
    st.net = os::net::Net {
        online: true,
        name: "Pop!_Mesh 5G".into(),
        wireless: true,
        bars: 4,
        wifi: Some(true),
        bluetooth: Some(true),
        networks: vec![
            os::net::Wifi { ssid: "Pop!_Mesh 5G".into(), signal: 92, secure: true, known: true, connected: true, profile: "Pop!_Mesh 5G".into() },
            os::net::Wifi { ssid: "Coffee Lab".into(), signal: 68, secure: true, known: false, connected: false, profile: "Coffee Lab".into() },
            os::net::Wifi { ssid: "Guest Wi-Fi".into(), signal: 44, secure: false, known: false, connected: false, profile: "Guest Wi-Fi".into() },
        ],
        scanning: false,
        blocked: false,
        failed: None,
        devices: vec![
            os::net::Bluetooth { name: "Sony WH-1000XM5".into(), connected: true, battery: Some(85) },
            os::net::Bluetooth { name: "Keychron K2".into(), connected: false, battery: None },
        ],
    };
    st.battery = os::power::battery().or(Some(os::power::Battery {
        percent: 83,
        charging: false,
        plugged: true,
        saver: false,
        minutes: Some(310),
    }));
    st.screens = vec![os::power::Screen { monitor: 1, level: 0.78 }];
    st.mode = Some(os::power::Mode::Balanced);
    st.plans = os::power::plans();

    for (app_id, label) in [
        ("org.fcitx.Fcitx5.desktop", "Fcitx 5"),
        ("velokey-gui.desktop", "VeloKey"),
        ("steam.desktop", "Steam"),
        ("com.google.ChromeRemoteDesktop.desktop", "Chrome Remote Desktop"),
    ] {
        if let Some(px) = os::apps::icon(app_id, 48) {
            let slot = st.tray.len();
            st.icons
                .borrow_mut()
                .insert(format!("tray:{slot}"), Some(Bitmap::new(px.w, px.h, px.bgra.clone())));
            st.tray.push(os::tray::Icon {
                hwnd: (slot + 1) as isize,
                uid: (slot + 1) as u32,
                pin_key: format!("tray:{app_id}"),
                tip: label.into(),
                image: Some(Arc::new(px)),
                hidden: false,
                pid: 2000 + slot as u32,
                sni_service: String::new(),
                sni_path: String::new(),
                app_id: app_id.into(),
            });
        }
    }

    let mut sampler = os::stats::Sampler::default();
    let _ = sampler.sample(true, false);
    let mut real_stats = sampler.sample(true, false);
    real_stats.cpu = 0.34;
    if real_stats.disks.is_empty() {
        real_stats.disks.push(os::stats::Disk {
            letter: '/',
            label: "Pop!_OS".into(),
            free: 80 << 30,
            total: 182 << 30,
            busy: 0.12,
        });
    }
    st.stats = real_stats;
    st.cpu = (0..60).map(|i| 0.22 + 0.2 * (i as f32 * 0.35).sin().abs()).collect();
    st.traffic = (0..60).map(|i| (6e5 + 4e5 * (i as f32 * 0.3).sin(), 1e5 + 6e4 * (i as f32 * 0.5).cos())).collect();
    st.top = sampler.top(6, true);

    let utc = os::util::now();
    st.notes = vec![
        os::notify::Note {
            id: 1,
            app: "COSMIC Term".into(),
            aumid: "com.system76.CosmicTerm.desktop".into(),
            title: "Build succeeded".into(),
            body: "smooth-linux compiled cleanly in release mode.".into(),
            at: utc - 180,
            face: None,
            link: None,
        },
        os::notify::Note {
            id: 2,
            app: "Calendar".into(),
            aumid: "firefox.desktop".into(),
            title: "Design review".into(),
            body: "Starts in 15 minutes".into(),
            at: utc - 1800,
            face: None,
            link: None,
        },
    ];
    st.code = Some(Code {
        digits: "482913".into(),
        from: "Messages".into(),
        copied: false,
        until: Instant::now() + Duration::from_secs(60),
    });
    st.stash.push(StashKind::Text("https://www.rust-lang.org/learn".into()), utc - 500, None);
    st.stash.push(StashKind::Files(vec!["/usr/bin/cosmic-files".into(), "/etc/os-release".into()]), utc - 90, None);
    st.stash.push(StashKind::Text("Meet at the north entrance, 13:00".into()), utc - 40, None);
    st.stash.push(StashKind::Code { code: "482913".into(), from: "Messages".into() }, utc - 5, None);
    st.stash.items[1].pinned = true;

    st.todos = [
        ("Review Wayland layer-shell PR", false),
        ("Backup Pop!_OS dotfiles", false),
        ("Update Rust toolchain", true),
    ]
    .iter()
    .map(|t| Todo { text: t.0.into(), done: t.1, day })
    .collect();

    st.events = vec![
        Event { title: "Design review".into(), place: "Room 3".into(), start: day.at(990), end: day.at(1035), all_day: false },
        Event { title: "Dinner".into(), place: String::new(), start: day.at(1140), end: day.at(1230), all_day: false },
    ];
    st.own = vec![OwnEvent { title: "Call the bank".into(), start: day.at(17 * 60 + 30) }];

    st.weather = Some(Weather {
        temp: 22.0,
        feels: 21.5,
        wind: 11.0,
        humidity: 64.0,
        sky: Sky::Partly,
        day: true,
        hours: (0..24)
            .map(|i| (((16 + i) % 24) as u8, 22.0 - (i as f32 * 0.25), if i % 6 == 4 { Sky::Rain } else { Sky::Partly }, (i * 8 % 55) as f32))
            .collect(),
        days: (0..7)
            .map(|i| (day.add(i), 16.0 + (i % 3) as f32, 24.0 + (i % 4) as f32, [Sky::Partly, Sky::Clear, Sky::Rain][i as usize % 3]))
            .collect(),
    });

    st.found.antigravity = true;
    st.accounts = vec![
        Plan {
            id: "antigravity".into(),
            name: "Gemini Models".into(),
            maker: "Antigravity".into(),
            windows: vec![
                Window { label: "Weekly limit".into(), used: 22.0, resets_at: utc + 5 * 86400 + 20 * 3600, length: 7 * 86400 },
                Window { label: "5h limit".into(), used: 88.0, resets_at: utc + 2 * 3600 + 45 * 60, length: 18000 },
            ],
            seen: utc,
            spare: 0,
        },
        Plan {
            id: "antigravity_partner".into(),
            name: "Claude and GPT models".into(),
            maker: "Antigravity".into(),
            windows: vec![
                Window { label: "Weekly limit".into(), used: 100.0, resets_at: utc + 86400, length: 7 * 86400 },
                Window { label: "5h limit".into(), used: 0.0, resets_at: 0, length: 18000 },
            ],
            seen: utc,
            spare: 0,
        },
        Plan {
            id: "claude".into(),
            name: "Claude".into(),
            maker: "Claude".into(),
            windows: vec![
                Window { label: String::new(), used: 42.0, resets_at: utc + 7200, length: 18000 },
                Window { label: String::new(), used: 28.0, resets_at: utc + 4 * 86400, length: 7 * 86400 },
            ],
            seen: utc,
            spare: 0,
        },
        Plan {
            id: "codex".into(),
            name: "Codex".into(),
            maker: "Codex".into(),
            windows: vec![Window { label: String::new(), used: 64.0, resets_at: utc + 9000, length: 18000 }],
            seen: utc - 1200,
            spare: 0,
        },
    ];
    st.github = (0..200)
        .map(|i| {
            let lv = [0, 2, 1, 3, 4, 0, 1][(i * i) as usize % 7];
            (day.add(i - 199), lv, if lv == 0 { 0 } else { (lv as u32) * 3 })
        })
        .collect();
    st.recent = vec![
        ("Cargo.toml".into(), "/home/nnambuonngu/Documents/smooth-main/smooth-linux/Cargo.toml".into()),
        ("os-release".into(), "/etc/os-release".into()),
    ];
    st.wallpapers = os::wallpaper::choices(12);
    let _ = Rc::new(0);
    let _ = Remove::No;
    let _ = Entry::default();
    let _ = tr("Home");
    st
}
