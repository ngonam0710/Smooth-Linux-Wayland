//! Smooth for Linux / Pop!_OS COSMIC Wayland entry point.
#![allow(dead_code)]
mod acts;
mod app;
mod guard;
mod icons;
mod install;
mod jobs;
mod layout;
mod overlay;
mod pick;
mod render;
mod search;
mod state;
mod surface;
mod ui;
mod update;
mod views;
mod wayland;
mod xkb;

use smooth_platform::{taskbar, util};
use std::time::Duration;

const HELP: &str = "smooth-pop [option]
  (nothing)              start Smooth Pop (or open Settings if already running)
  --try                  start alongside COSMIC Panel (changes nothing in system config)
  --toggle <panel>       toggle a panel via IPC: start | home | quick | clips | switcher | settings | weather | notes
  --quit                 end the running Smooth Pop instance
  --restore              restore COSMIC Panel immediately
  --install              install Smooth Pop to ~/.local/bin and create desktop app launcher
  --uninstall            uninstall Smooth Pop and restore COSMIC Panel
  --render <view> <png>  render any view offline to PNG (e.g. `smooth-pop --render home out.png vi`)
  --version              print version";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let arg = |i: usize| args.get(i).map_or("", |s| s.as_str());
    let first = arg(0);

    smooth_core::i18n::set_language(util::system_look().language);

    match first {
        "" | "--try" => {
            if guard::send_ipc("show") {
                return;
            }
            let trial = first == "--try";
            let hands_off = std::env::var_os("SMOOTH_TEST").is_some();
            let before = std::panic::take_hook();
            std::panic::set_hook(Box::new(move |p| {
                let text = format!(
                    "{} {}\n{p}\n{}\n",
                    smooth_core::APP,
                    env!("CARGO_PKG_VERSION"),
                    std::backtrace::Backtrace::force_capture()
                );
                let _ = std::fs::create_dir_all(util::data_dir());
                let _ = std::fs::write(util::data_dir().join("crash.txt"), text);
                taskbar::restore();
                before(p);
            }));
            if let Err(e) = wayland::run(trial, hands_off) {
                taskbar::restore();
                eprintln!("smooth: {e}");
                std::process::exit(1);
            }
        }
        "--toggle" => {
            let target = arg(1);
            if target.is_empty() {
                eprintln!("usage: smooth --toggle <start|home|quick|clips|switcher|settings|weather|notes>");
                std::process::exit(2);
            }
            if !guard::send_ipc(&format!("toggle:{target}")) {
                eprintln!("Smooth Pop is not running. Start it first with `smooth-pop --try` or `smooth-pop`.");
                std::process::exit(1);
            }
        }
        "--render" => {
            if let Err(e) = render::run(&args[1..]) {
                eprintln!("{e}");
                std::process::exit(1);
            }
        }
        "--watch" => guard::watch(arg(1).parse().unwrap_or(0)),
        "--restore" => taskbar::restore(),
        "--quit" => {
            if guard::send_ipc("quit") {
                guard::wait_quit(Duration::from_secs(5));
            }
        }
        "--install" => {
            if let Err(e) = install::install() {
                eprintln!("install failed: {e}");
                std::process::exit(1);
            }
        }
        "--uninstall" => {
            if let Err(e) = install::uninstall() {
                eprintln!("uninstall failed: {e}");
                std::process::exit(1);
            }
        }
        "--export-icons" => {
            let dir = arg(1);
            if dir.is_empty() {
                eprintln!("usage: smooth-pop --export-icons <icons-dir>");
                std::process::exit(2);
            }
            if let Err(e) = install::export_icons(std::path::Path::new(dir)) {
                eprintln!("export-icons failed: {e}");
                std::process::exit(1);
            }
        }
        "--claude-statusline" => install::claude_line(),
        "--sync-antigravity" => {
            let payload = arg(1);
            if payload.is_empty() {
                eprintln!("usage: smooth-pop --sync-antigravity '<json>'");
                std::process::exit(2);
            }
            match serde_json::from_str::<smooth_core::usage::AntigravitySync>(payload) {
                Ok(sync) => {
                    let _ = std::fs::create_dir_all(util::data_dir());
                    let out = serde_json::to_string_pretty(&sync).unwrap_or_default();
                    if let Err(e) = smooth_core::store::write_atomic(&jobs::antigravity_sync_file(), out.as_bytes()) {
                        eprintln!("write failed: {e}");
                        std::process::exit(1);
                    }
                }
                Err(e) => {
                    eprintln!("invalid sync json: {e}");
                    std::process::exit(2);
                }
            }
        }
        "--version" => println!("{} {}", smooth_core::APP, env!("CARGO_PKG_VERSION")),
        "--help" | "-h" => println!("{HELP}"),
        other => {
            eprintln!("unknown option: {other}\n{HELP}");
            std::process::exit(2);
        }
    }
}
