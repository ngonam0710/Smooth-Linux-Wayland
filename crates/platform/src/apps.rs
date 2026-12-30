//! Freedesktop `.desktop` apps, Cosmic/Pop/hicolor SVG & PNG icon resolver, Steam games, pins, and recent files.
use crate::image::{self, Pixels};
use crate::util::{config_root, home_dir};
use crate::Post;
use smooth_core::removal::{Entry, Remove};
use smooth_core::tasks::Shortcut;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct App {
    pub id: String,
    pub name: String,
    pub target: String,
    pub place: String,
    pub remove: Remove,
}

#[derive(Clone, Default)]
struct DesktopMeta {
    app: App,
    exec: String,
    icon: String,
    wm_class: String,
    no_display: bool,
    is_url_handler: bool,
}

static META_CACHE: OnceLock<Mutex<HashMap<String, DesktopMeta>>> = OnceLock::new();
static ICON_PATH_CACHE: OnceLock<Mutex<HashMap<String, Option<String>>>> = OnceLock::new();

fn app_dirs() -> Vec<PathBuf> {
    let home = home_dir();
    let mut dirs = vec![
        home.join(".local/share/applications"),
        home.join(".local/share/flatpak/exports/share/applications"),
        PathBuf::from("/var/lib/flatpak/exports/share/applications"),
        PathBuf::from("/var/lib/snapd/desktop/applications"),
        PathBuf::from("/usr/local/share/applications"),
        PathBuf::from("/usr/share/applications"),
    ];
    if let Some(xdg_home) = std::env::var_os("XDG_DATA_HOME").filter(|s| !s.is_empty()) {
        let p = PathBuf::from(xdg_home).join("applications");
        if !dirs.contains(&p) {
            dirs.insert(0, p);
        }
    }
    if let Some(xdg_dirs) = std::env::var_os("XDG_DATA_DIRS") {
        for raw in std::env::split_paths(&xdg_dirs) {
            let p = raw.join("applications");
            if !dirs.contains(&p) {
                dirs.push(p);
            }
        }
    }
    dirs
}

fn parse_desktop_file(path: &Path, lang: &str) -> Option<DesktopMeta> {
    let content = std::fs::read_to_string(path).ok()?;
    let id = path.file_name()?.to_string_lossy().into_owned();
    let mut in_entry = false;
    let mut name = String::new();
    let mut name_loc = String::new();
    let mut exec = String::new();
    let mut icon = String::new();
    let mut wm_class = String::new();
    let mut no_display = false;
    let mut hidden = false;
    let mut kind = String::new();
    let lang_key = format!("Name[{lang}]");

    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_entry {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else { continue };
        let (k, v) = (k.trim(), v.trim());
        match k {
            "Type" => kind = v.to_string(),
            "Name" if name.is_empty() => name = v.to_string(),
            k if k == lang_key => name_loc = v.to_string(),
            "Exec" if exec.is_empty() => exec = v.to_string(),
            "Icon" if icon.is_empty() => icon = v.to_string(),
            "StartupWMClass" if wm_class.is_empty() => wm_class = v.to_string(),
            "NoDisplay" => no_display = v.eq_ignore_ascii_case("true"),
            "Hidden" => hidden = v.eq_ignore_ascii_case("true"),
            _ => {}
        }
    }

    if hidden || (!kind.is_empty() && kind != "Application") || exec.is_empty() {
        return None;
    }
    let display_name = if !name_loc.is_empty() { name_loc } else { name };
    if display_name.is_empty() {
        return None;
    }
    let id_low = id.to_lowercase();
    let is_url_handler = exec.contains("--open-url")
        || id_low.contains("urlhandler")
        || id_low.contains("url-handler");
    let target = extract_binary(&exec);
    let place = path.parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    let remove = if place.contains("flatpak") {
        let app_id = id.strip_suffix(".desktop").unwrap_or(&id).to_string();
        Remove::Package(format!("flatpak:{app_id}"))
    } else if path.starts_with(home_dir()) {
        Remove::Entry(Entry {
            key: id.clone(),
            name: display_name.clone(),
            place: place.clone(),
            icon: String::new(),
            command: format!("rm -f '{}'", path.display()),
        })
    } else {
        Remove::No
    };

    Some(DesktopMeta {
        app: App {
            id,
            name: display_name,
            target,
            place,
            remove,
        },
        exec,
        icon,
        wm_class,
        no_display,
        is_url_handler,
    })
}

fn extract_binary(exec: &str) -> String {
    let raw_tokens: Vec<&str> = exec.split_whitespace().collect();
    let mut idx = 0;
    while idx < raw_tokens.len() {
        let t = raw_tokens[idx].trim_matches('"').trim_matches('\'');
        if t == "env" || t.contains('=') {
            idx += 1;
            continue;
        }
        break;
    }
    let first = raw_tokens.get(idx).map(|s| s.trim_matches('"').trim_matches('\'')).unwrap_or("");
    let first_base = first.rsplit('/').next().unwrap_or(first);

    // Flatpak desktop launchers: `Exec=/usr/bin/flatpak run --branch=stable ... --command=foo app.id`
    if first_base == "flatpak" {
        let mut cmd_override = None;
        let mut last_app_id = None;
        for tok in raw_tokens.iter().skip(idx + 1) {
            let t = tok.trim_matches('"').trim_matches('\'');
            if t == "run" || t.starts_with('%') || t == "@@" || t == "@@u" {
                continue;
            }
            if let Some(c) = t.strip_prefix("--command=") {
                if !c.is_empty() {
                    cmd_override = Some(c.to_string());
                }
                continue;
            }
            if !t.starts_with('-') {
                last_app_id = Some(t.to_string());
            }
        }
        if let Some(app_id) = last_app_id.or(cmd_override) {
            return app_id;
        }
    }

    if first.starts_with('/') {
        first.to_string()
    } else if !first.is_empty() {
        for dir in ["/usr/bin", "/usr/local/bin", "/snap/bin", "/bin"] {
            let cand = format!("{dir}/{first}");
            if Path::new(&cand).exists() {
                return cand;
            }
        }
        first.to_string()
    } else {
        String::new()
    }
}

fn scan_all_metas() -> (Vec<App>, HashMap<String, DesktopMeta>) {
    let lang = smooth_core::i18n::tag().split('-').next().unwrap_or("en").to_string();
    let mut seen_ids = HashSet::new();
    let mut seen_names = HashSet::new();
    let mut metas = HashMap::new();
    let mut apps = Vec::new();

    for dir in app_dirs() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for e in entries.flatten() {
            let p = e.path();
            if p.extension().and_then(|x| x.to_str()) != Some("desktop") {
                continue;
            }
            let Some(meta) = parse_desktop_file(&p, &lang) else { continue };
            if !seen_ids.insert(meta.app.id.clone()) {
                continue;
            }
            let visible = !meta.no_display && !meta.is_url_handler;
            metas.insert(meta.app.id.clone(), meta.clone());
            if visible && seen_names.insert(meta.app.name.to_lowercase()) {
                apps.push(meta.app);
            }
        }
    }

    for g in steam() {
        if seen_ids.insert(g.id.clone()) {
            apps.push(g);
        }
    }

    apps.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    (apps, metas)
}

fn ensure_meta_cache() -> &'static Mutex<HashMap<String, DesktopMeta>> {
    META_CACHE.get_or_init(|| {
        let (_, metas) = scan_all_metas();
        Mutex::new(metas)
    })
}

pub fn installed() -> Vec<App> {
    let (apps, metas) = scan_all_metas();
    if let Ok(mut cache) = META_CACHE.get_or_init(|| Mutex::new(HashMap::new())).lock() {
        *cache = metas;
    }
    if let Ok(mut icache) = ICON_PATH_CACHE.get_or_init(|| Mutex::new(HashMap::new())).lock() {
        icache.retain(|_, v| v.is_some());
    }
    apps
}

pub fn steam() -> Vec<App> {
    let home = home_dir();
    let roots = [
        home.join(".steam/steam/steamapps"),
        home.join(".local/share/Steam/steamapps"),
    ];
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for root in roots {
        let Ok(entries) = std::fs::read_dir(&root) else { continue };
        for e in entries.flatten() {
            let fname = e.file_name().to_string_lossy().into_owned();
            if !fname.starts_with("appmanifest_") || !fname.ends_with(".acf") {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(e.path()) else { continue };
            let mut appid = String::new();
            let mut name = String::new();
            for line in text.lines() {
                let parts: Vec<&str> = line.split('"').collect();
                if parts.len() >= 4 {
                    match parts[1] {
                        "appid" => appid = parts[3].to_string(),
                        "name" => name = parts[3].to_string(),
                        _ => {}
                    }
                }
            }
            if appid.is_empty()
                || name.is_empty()
                || name.contains("Proton")
                || name.contains("Steam Linux Runtime")
                || name.contains("Steamworks Common")
            {
                continue;
            }
            let id = format!("steam://rungameid/{appid}");
            if seen.insert(id.clone()) {
                out.push(App {
                    id,
                    name,
                    target: String::new(),
                    place: root.to_string_lossy().into_owned(),
                    remove: Remove::Steam(appid),
                });
            }
        }
    }
    out
}

pub fn uninstall(r: &Remove) -> std::result::Result<bool, String> {
    match r {
        Remove::No => Ok(false),
        Remove::List => Ok(crate::util::open("cosmic-store")),
        Remove::Steam(id) => Ok(crate::util::open(&format!("steam://uninstall/{id}"))),
        Remove::Package(pkg) => {
            if let Some(flatpak_id) = pkg.strip_prefix("flatpak:") {
                let ok = Command::new("flatpak")
                    .args(["uninstall", "-y", flatpak_id])
                    .status()
                    .map_err(|e| e.to_string())?
                    .success();
                Ok(ok)
            } else {
                Ok(false)
            }
        }
        Remove::Entry(e) => {
            if e.command.is_empty() {
                return Ok(false);
            }
            let ok = Command::new("sh")
                .args(["-c", &e.command])
                .status()
                .map_err(|err| err.to_string())?
                .success();
            Ok(ok)
        }
    }
}

fn clean_token(s: &str) -> &str {
    let s = s.strip_suffix(".desktop").unwrap_or(s);
    let s = s.strip_suffix("-url-handler").unwrap_or(s);
    let s = s.strip_suffix(".bin").unwrap_or(s);
    s.strip_suffix("-bin").unwrap_or(s)
}

/// Match a Wayland `app_id` (and optional window `title`) to the canonical `.desktop` ID.
pub fn match_window(app_id: &str, title: &str) -> Option<String> {
    let raw = app_id.trim();
    if raw.is_empty() && title.trim().is_empty() {
        return None;
    }
    let lock = ensure_meta_cache();
    let Ok(map) = lock.lock() else { return None };

    if !raw.is_empty() {
        if let Some(m) = map.get(raw) {
            return Some(m.app.id.clone());
        }
        let with_ext = format!("{raw}.desktop");
        if let Some(m) = map.get(&with_ext) {
            return Some(m.app.id.clone());
        }
    }

    let ca = clean_token(raw.rsplit('/').next().unwrap_or(raw));
    let ca_tail = ca.rsplit('.').next().unwrap_or(ca);
    let ca_compact: String = ca.chars().filter(|c| c.is_ascii_alphanumeric()).map(|c| c.to_ascii_lowercase()).collect();

    let mut best: Option<(i32, &str)> = None;
    for m in map.values() {
        let bonus = (!m.no_display as i32) * 2 + (!m.is_url_handler as i32) * 3;
        let mid_clean = clean_token(&m.app.id);
        let mid_tail = mid_clean.rsplit('.').next().unwrap_or(mid_clean);
        let tbase = clean_token(m.app.target.rsplit('/').next().unwrap_or(&m.app.target));
        let tbase_tail = tbase.rsplit('.').next().unwrap_or(tbase);
        let wm = clean_token(&m.wm_class);

        let mut score = 0;
        if !ca.is_empty() {
            if mid_clean.eq_ignore_ascii_case(ca) {
                score = 100;
            } else if !wm.is_empty() && (wm.eq_ignore_ascii_case(ca) || wm.eq_ignore_ascii_case(raw)) {
                score = 95;
            } else if let Some((snap_pkg, snap_app)) = mid_clean.split_once('_') {
                if snap_pkg.eq_ignore_ascii_case(ca) || snap_app.eq_ignore_ascii_case(ca) {
                    score = 92;
                }
            }
            if score == 0 {
                if !tbase.is_empty() && (tbase.eq_ignore_ascii_case(ca) || tbase_tail.eq_ignore_ascii_case(ca)) {
                    score = 85;
                } else if ca_tail.len() >= 3 && (mid_tail.eq_ignore_ascii_case(ca_tail) || (!wm.is_empty() && wm.rsplit('.').next().unwrap_or(wm).eq_ignore_ascii_case(ca_tail))) {
                    score = 80;
                } else if m.app.name.eq_ignore_ascii_case(ca) || m.app.name.eq_ignore_ascii_case(raw) {
                    score = 75;
                } else if ca_compact.len() >= 4 {
                    let id_compact: String = mid_tail.chars().filter(|c| c.is_ascii_alphanumeric()).map(|c| c.to_ascii_lowercase()).collect();
                    let name_compact: String = m.app.name.chars().filter(|c| c.is_ascii_alphanumeric()).map(|c| c.to_ascii_lowercase()).collect();
                    if id_compact == ca_compact || name_compact == ca_compact {
                        score = 70;
                    }
                }
            }
        } else if !title.is_empty() && !m.no_display && !m.is_url_handler && m.app.name.len() >= 4 {
            let t_low = title.to_lowercase();
            let n_low = m.app.name.to_lowercase();
            if t_low == n_low || t_low.ends_with(&format!(" - {n_low}")) || t_low.ends_with(&format!(" — {n_low}")) {
                score = 60;
            }
        }

        if score > 0 {
            let total = score * 10 + bonus;
            if best.is_none_or(|(b, _)| total > b) {
                best = Some((total, m.app.id.as_str()));
            }
        }
    }
    best.map(|(_, id)| id.to_string())
}

fn resolve_icon_name(id: &str) -> String {
    if Path::new(id).is_file() && (id.ends_with(".svg") || id.ends_with(".png") || id.ends_with(".ico") || id.ends_with(".webp")) {
        return id.to_string();
    }
    let matched_id = match_window(id, "");
    let lock = ensure_meta_cache();
    if let Ok(map) = lock.lock() {
        for key in [Some(id), matched_id.as_deref()] {
            if let Some(k) = key {
                if let Some(m) = map.get(k).or_else(|| map.get(&format!("{k}.desktop"))) {
                    if !m.icon.is_empty() {
                        return m.icon.clone();
                    }
                }
            }
        }
    }
    id.strip_suffix(".desktop")
        .unwrap_or(id)
        .rsplit('/')
        .next()
        .unwrap_or(id)
        .to_string()
}

fn resolve_snap_icon(icon_path: &str) -> Option<String> {
    let rest = icon_path.strip_prefix("/snap/")?;
    let (pkg, after_pkg) = rest.split_once('/')?;
    let rel = after_pkg.split_once('/').map_or("", |(_, r)| r);
    let stem = Path::new(icon_path).file_stem().and_then(|s| s.to_str()).unwrap_or(pkg);

    let snap_pkg_dir = Path::new("/snap").join(pkg);
    let mut roots = vec![snap_pkg_dir.join("current")];
    if let Ok(entries) = std::fs::read_dir(&snap_pkg_dir) {
        let mut revs: Vec<(u64, PathBuf)> = entries
            .flatten()
            .filter_map(|e| {
                let n = e.file_name().to_str()?.parse::<u64>().ok()?;
                Some((n, e.path()))
            })
            .collect();
        revs.sort_by(|a, b| b.0.cmp(&a.0));
        for (_, p) in revs {
            roots.push(p);
        }
    }

    for root in &roots {
        let mut cands = Vec::new();
        if !rel.is_empty() {
            cands.push(root.join(rel));
            cands.push(root.join("usr").join(rel));
        }
        for ext in ["png", "svg"] {
            cands.push(root.join(format!("meta/gui/icon.{ext}")));
            cands.push(root.join(format!("meta/gui/{pkg}.{ext}")));
            cands.push(root.join(format!("meta/gui/{stem}.{ext}")));
            cands.push(root.join(format!("usr/share/icons/hicolor/256x256/apps/{stem}.{ext}")));
            cands.push(root.join(format!("usr/share/icons/hicolor/512x512/apps/{stem}.{ext}")));
            cands.push(root.join(format!("usr/share/icons/hicolor/scalable/apps/{stem}.{ext}")));
            cands.push(root.join(format!("usr/share/pixmaps/{stem}.{ext}")));
            cands.push(root.join(format!("opt/{pkg}/resources/app/resources/linux/{stem}.{ext}")));
            cands.push(root.join(format!("opt/{pkg}/resources/app/resources/linux/code.{ext}")));
        }
        for c in cands {
            if c.is_file() {
                return Some(c.to_string_lossy().into_owned());
            }
        }
        if let Ok(gui_entries) = std::fs::read_dir(root.join("meta/gui")) {
            for e in gui_entries.flatten() {
                let p = e.path();
                if matches!(p.extension().and_then(|x| x.to_str()), Some("png" | "svg")) && p.is_file() {
                    return Some(p.to_string_lossy().into_owned());
                }
            }
        }
    }
    None
}

fn active_icon_themes(bases: &[PathBuf]) -> Vec<String> {
    let mut themes = Vec::new();
    let mut push = |name: &str| {
        let t = name.trim().trim_matches('"').trim_matches('\'');
        if !t.is_empty() && t != "default" && !themes.iter().any(|x: &String| x == t) {
            themes.push(t.to_string());
        }
    };

    if let Ok(s) = std::fs::read_to_string(config_root().join("cosmic/com.system76.CosmicTk/v1/icon_theme")) {
        push(&s);
    }
    for gtk_ini in ["gtk-4.0/settings.ini", "gtk-3.0/settings.ini"] {
        if let Ok(s) = std::fs::read_to_string(config_root().join(gtk_ini)) {
            for line in s.lines() {
                if let Some(v) = line.trim().strip_prefix("gtk-icon-theme-name") {
                    if let Some((_, val)) = v.split_once('=') {
                        push(val);
                    }
                }
            }
        }
    }

    for std_theme in ["Cosmic", "Pop", "hicolor", "Adwaita", "breeze-dark", "breeze"] {
        push(std_theme);
    }
    for base in bases {
        if let Ok(entries) = std::fs::read_dir(base) {
            for e in entries.flatten() {
                if e.path().is_dir() {
                    if let Some(name) = e.file_name().to_str() {
                        push(name);
                    }
                }
            }
        }
    }
    themes
}

fn find_freedesktop_icon(icon_name: &str) -> Option<String> {
    if icon_name.is_empty() {
        return None;
    }
    if Path::new(icon_name).is_file() {
        return Some(icon_name.to_string());
    }
    if let Ok(cache) = ICON_PATH_CACHE.get_or_init(|| Mutex::new(HashMap::new())).lock() {
        if let Some(found) = cache.get(icon_name) {
            return found.clone();
        }
    }

    if icon_name.starts_with("/snap/") {
        if let Some(snap_found) = resolve_snap_icon(icon_name) {
            if let Ok(mut cache) = ICON_PATH_CACHE.get_or_init(|| Mutex::new(HashMap::new())).lock() {
                cache.insert(icon_name.to_string(), Some(snap_found.clone()));
            }
            return Some(snap_found);
        }
    }

    // If `icon_name` was a broken file path, fall back to searching icon themes by its stem!
    let query_name = if icon_name.contains('/') {
        Path::new(icon_name).file_stem().and_then(|s| s.to_str()).unwrap_or(icon_name)
    } else {
        icon_name
    };
    let query_name = query_name
        .strip_suffix(".png")
        .or_else(|| query_name.strip_suffix(".svg"))
        .or_else(|| query_name.strip_suffix(".xpm"))
        .unwrap_or(query_name);

    let home = home_dir();
    let mut bases = vec![
        home.join(".local/share/icons"),
        home.join(".icons"),
        home.join(".local/share/flatpak/exports/share/icons"),
        PathBuf::from("/var/lib/flatpak/exports/share/icons"),
        PathBuf::from("/var/lib/snapd/desktop/icons"),
        PathBuf::from("/usr/local/share/icons"),
        PathBuf::from("/usr/share/icons"),
    ];
    if let Some(xdg_dirs) = std::env::var_os("XDG_DATA_DIRS") {
        for raw in std::env::split_paths(&xdg_dirs) {
            let p = raw.join("icons");
            if !bases.contains(&p) {
                bases.push(p);
            }
        }
    }

    let themes = active_icon_themes(&bases);
    let sizes = [
        "scalable", "512x512", "256x256", "192x192", "128x128", "96x96", "64x64", "48x48", "32x32", "24x24",
        "512", "256", "128", "96", "64", "48", "32", "24",
    ];
    let cats = ["apps", "places", "devices", "mimetypes", "categories", "status", "actions", "panel"];
    let exts = ["svg", "png", "xpm"];

    let mut found = None;
    'search: for theme in &themes {
        for base in &bases {
            let tdir = base.join(theme);
            if !tdir.is_dir() {
                continue;
            }
            for sz in &sizes {
                for cat in &cats {
                    for ext in &exts {
                        // Both `<theme>/<size>/<cat>/icon.ext` and `<theme>/<cat>/<size>/icon.ext`
                        for cand in [
                            tdir.join(sz).join(cat).join(format!("{query_name}.{ext}")),
                            tdir.join(cat).join(sz).join(format!("{query_name}.{ext}")),
                        ] {
                            if cand.is_file() {
                                found = Some(cand.to_string_lossy().into_owned());
                                break 'search;
                            }
                        }
                    }
                }
            }
        }
    }

    if found.is_none() {
        for dir in [
            Path::new("/usr/share/pixmaps"),
            Path::new("/usr/share/icons"),
            Path::new("/var/lib/snapd/desktop/icons"),
            home.join(".local/share/icons").as_path(),
        ] {
            for ext in ["svg", "png", "ico", "xpm"] {
                let cand = dir.join(format!("{query_name}.{ext}"));
                if cand.is_file() {
                    found = Some(cand.to_string_lossy().into_owned());
                    break;
                }
            }
            if found.is_some() {
                break;
            }
        }
    }

    if let Ok(mut cache) = ICON_PATH_CACHE.get_or_init(|| Mutex::new(HashMap::new())).lock() {
        cache.insert(icon_name.to_string(), found.clone());
    }
    found
}

pub const SMOOTH_POP_SVG: &[u8] = include_bytes!("../../../assets/smooth-pop.svg");

pub fn smooth_pop_icon(target: u32) -> Option<Pixels> {
    image::decode_svg(SMOOTH_POP_SVG, target).ok()
}

fn antigravity_fallback_icon(target: u32) -> Option<Pixels> {
    const SVG: &[u8] = br##"<svg width="256" height="256" viewBox="0 0 256 256" fill="none" xmlns="http://www.w3.org/2000/svg">
<defs>
  <linearGradient id="bg" x1="24" y1="20" x2="232" y2="236" gradientUnits="userSpaceOnUse">
    <stop offset="0" stop-color="#1E1B3A"/>
    <stop offset="0.55" stop-color="#151828"/>
    <stop offset="1" stop-color="#0E101A"/>
  </linearGradient>
  <linearGradient id="g1" x1="60" y1="196" x2="196" y2="54" gradientUnits="userSpaceOnUse">
    <stop offset="0" stop-color="#60A5FA"/>
    <stop offset="0.5" stop-color="#A78BFA"/>
    <stop offset="1" stop-color="#F472B6"/>
  </linearGradient>
</defs>
<rect x="16" y="16" width="224" height="224" rx="54" fill="url(#bg)"/>
<rect x="18" y="18" width="220" height="220" rx="52" stroke="#FFFFFF" stroke-opacity="0.14" stroke-width="4"/>
<path d="M128 54L188 188H157L144 157H112L99 188H68L128 54ZM128 95L118 132H138L128 95Z" fill="url(#g1)"/>
<circle cx="182" cy="72" r="11" fill="#60A5FA"/>
</svg>"##;
    image::decode_svg(SVG, target).ok()
}

pub fn icon(id: &str, px: i32) -> Option<Pixels> {
    let target = px.max(32) as u32;
    let p = Path::new(id);
    if p.exists() {
        if p.is_dir() {
            if let Some(folder_icon) = find_freedesktop_icon("folder") {
                return image::load(&folder_icon, target).ok();
            }
        } else if matches!(p.extension().and_then(|e| e.to_str()), Some("png" | "jpg" | "jpeg" | "webp" | "svg" | "ico")) {
            if let Ok(img) = image::load(id, target) {
                return Some(img);
            }
        } else if p.extension().and_then(|e| e.to_str()) != Some("desktop") {
            let generic = find_freedesktop_icon("text-x-generic").or_else(|| find_freedesktop_icon("application-x-executable"))?;
            return image::load(&generic, target).ok();
        }
    }
    let low_id = id.to_ascii_lowercase();
    if matches!(
        low_id.as_str(),
        "smooth-pop" | "smooth-pop.desktop" | "smooth" | "smooth.desktop"
    ) {
        if let Some(img) = smooth_pop_icon(target) {
            return Some(img);
        }
    }
    let icon_name = resolve_icon_name(id);
    if icon_name.eq_ignore_ascii_case("smooth-pop") {
        if let Some(img) = smooth_pop_icon(target) {
            return Some(img);
        }
    }
    if let Some(path) = find_freedesktop_icon(&icon_name) {
        if let Ok(img) = image::load(&path, target) {
            return Some(img);
        }
    }
    if low_id.contains("smooth-pop") || icon_name.to_ascii_lowercase().contains("smooth-pop") {
        return smooth_pop_icon(target);
    }
    if low_id.contains("antigravity") || icon_name.to_ascii_lowercase().contains("antigravity") {
        return antigravity_fallback_icon(target);
    }
    None
}

pub fn has_icon(exe: &str) -> bool {
    let name = resolve_icon_name(exe);
    let low = exe.to_ascii_lowercase();
    find_freedesktop_icon(&name).is_some()
        || low.contains("antigravity")
        || low.contains("smooth-pop")
}

pub fn preview(path: &str, px: i32) -> Option<Pixels> {
    let p = Path::new(path);
    if p.is_file() {
        if let Ok(img) = image::load(path, px.max(64) as u32) {
            return Some(img);
        }
    }
    icon(path, px)
}

pub fn draw_on(path: &str) -> bool {
    for editor in ["drawing", "gimp", "kolourpaint", "krita", "pinta"] {
        if Command::new(editor)
            .arg(path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .is_ok()
        {
            return true;
        }
    }
    crate::util::open(path)
}

fn pretty_fallback_name(id: &str) -> String {
    let s = id.strip_suffix(".desktop").unwrap_or(id);
    let base = s.rsplit('/').next().unwrap_or(s);
    let seg = if base.contains('.') {
        base.rsplit('.').next().unwrap_or(base)
    } else if let Some((_, app)) = base.split_once('_') {
        app
    } else {
        base
    };
    let spaced = seg.replace(['-', '_'], " ");
    let mut chars = spaced.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => id.to_string(),
    }
}

pub fn sender_name(id: &str) -> String {
    let matched = match_window(id, "");
    let lock = ensure_meta_cache();
    if let Ok(map) = lock.lock() {
        for key in [Some(id), matched.as_deref()] {
            if let Some(k) = key {
                if let Some(m) = map.get(k).or_else(|| map.get(&format!("{k}.desktop"))) {
                    return m.app.name.clone();
                }
            }
        }
    }
    pretty_fallback_name(id)
}

pub fn sender_icon(id: &str) -> Option<Pixels> {
    icon(id, 64)
}

pub fn launch(id: &str, admin: bool) -> bool {
    if id.starts_with("steam://") {
        return crate::util::open(id);
    }
    let matched = match_window(id, "");
    let lock = ensure_meta_cache();
    let mut cmdline = None;
    if let Ok(map) = lock.lock() {
        for key in [Some(id), matched.as_deref()] {
            if let Some(k) = key {
                if let Some(m) = map.get(k).or_else(|| map.get(&format!("{k}.desktop"))) {
                    let cleaned: Vec<&str> = m
                        .exec
                        .split_whitespace()
                        .filter(|tok| !tok.starts_with('%'))
                        .collect();
                    cmdline = Some(cleaned.join(" "));
                    break;
                }
            }
        }
    }
    let cmd = cmdline.unwrap_or_else(|| id.to_string());
    if cmd.is_empty() {
        return false;
    }
    crate::util::run(&cmd, "", admin)
}

pub fn taskbar_pins() -> Vec<Shortcut> {
    // 1. Read COSMIC App List favorites (`~/.config/cosmic/com.system76.CosmicAppList/v1/favorites`)
    let fav_path = config_root().join("cosmic/com.system76.CosmicAppList/v1/favorites");
    let mut ids = Vec::new();
    if let Ok(s) = std::fs::read_to_string(fav_path) {
        // RON array of strings: `["com.system76.CosmicFiles", "firefox", ...]`
        for chunk in s.split('"').skip(1).step_by(2) {
            let trimmed = chunk.trim();
            if !trimmed.is_empty() {
                let id = match_window(trimmed, "").unwrap_or_else(|| {
                    if trimmed.ends_with(".desktop") {
                        trimmed.to_string()
                    } else {
                        format!("{trimmed}.desktop")
                    }
                });
                if !ids.contains(&id) {
                    ids.push(id);
                }
            }
        }
    }

    if ids.is_empty() {
        // Default Pop!_OS COSMIC starter pins (only those actually installed on this machine!)
        let all = installed();
        for candidate in [
            "com.system76.CosmicFiles.desktop",
            "org.gnome.Nautilus.desktop",
            "firefox.desktop",
            "com.google.Chrome.desktop",
            "chromium.desktop",
            "com.system76.CosmicTerm.desktop",
            "antigravity_antigravity.desktop",
            "com.microsoft.VSCode.desktop",
            "com.system76.CosmicEdit.desktop",
            "btop.desktop",
            "com.system76.CosmicStore.desktop",
            "com.system76.CosmicSettings.desktop",
        ] {
            if all.iter().any(|a| a.id.eq_ignore_ascii_case(candidate)) {
                ids.push(candidate.to_string());
            }
        }
    }

    ids.into_iter()
        .map(|id| Shortcut {
            program: String::new(),
            file: id.clone(),
            id,
        })
        .collect()
}

pub fn recent(max: usize) -> Vec<(String, String)> {
    let xbel = home_dir().join(".local/share/recently-used.xbel");
    let Ok(text) = std::fs::read_to_string(xbel) else { return Vec::new() };
    let mut items = Vec::new();
    for part in text.split("href=\"file://").skip(1) {
        let Some(end) = part.find('"') else { continue };
        let decoded = percent_decode(&part[..end]);
        let p = Path::new(&decoded);
        if p.exists() {
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or(&decoded).to_string();
            if !items.iter().any(|(_, existing)| existing == &decoded) {
                items.push((name, decoded));
            }
        }
    }
    items.reverse();
    items.truncate(max);
    items
}

fn percent_decode(s: &str) -> String {
    let mut out = Vec::with_capacity(s.len());
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).replace("&amp;", "&")
}

pub fn watch(post: Post<()>) {
    crate::util::thread("apps-watch", move || {
        let stamp = || -> u64 {
            app_dirs()
                .into_iter()
                .filter_map(|d| std::fs::metadata(d).ok()?.modified().ok())
                .filter_map(|t| t.duration_since(std::time::UNIX_EPOCH).ok().map(|d| d.as_secs()))
                .sum()
        };
        let mut last = stamp();
        loop {
            std::thread::sleep(Duration::from_secs(12));
            let cur = stamp();
            if cur != last {
                last = cur;
                post(());
            }
        }
    });
}
