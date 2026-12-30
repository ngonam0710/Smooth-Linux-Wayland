//! Print what `smooth-platform` sees on this Pop!_OS / COSMIC Linux machine.
use smooth_platform::*;
use std::time::{Duration, Instant};

fn show<T: std::fmt::Debug>(what: &'static str) -> Post<T> {
    std::sync::Arc::new(move |v| println!("{what}: {v:?}"))
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let targets = if args.is_empty() {
        vec!["sys".into(), "apps".into(), "icons".into(), "power".into(), "stats".into(), "wall".into()]
    } else {
        args
    };
    for a in targets {
        let t = Instant::now();
        println!("== {a}");
        match a.as_str() {
            "sys" => {
                println!("look: {:?}", util::system_look());
                println!("user: {}", util::user_name());
                for m in util::monitors() {
                    println!("monitor: {m:?}");
                }
            }
            "apps" => {
                let v = apps::installed();
                println!("{} apps found in {:?}", v.len(), t.elapsed());
                for app in v.iter().take(10) {
                    println!("  {} -> {} ({})", app.id, app.name, app.target);
                }
                println!("pins: {:?}", apps::taskbar_pins().iter().map(|s| &s.id).collect::<Vec<_>>());
            }
            "icons" => {
                for pin in apps::taskbar_pins().into_iter().take(8) {
                    let ti = Instant::now();
                    println!("  {}: {:?} ({:?})", pin.id, apps::icon(&pin.id, 64), ti.elapsed());
                }
            }
            "power" => {
                println!("battery: {:?}, mode: {:?}", power::battery(), power::mode());
                println!("plans: {:?}", power::plans());
                let tx = power::brightness(show("screens"));
                let _ = tx.send(power::Cmd::Refresh);
                std::thread::sleep(Duration::from_millis(120));
            }
            "stats" => {
                let mut s = stats::Sampler::default();
                s.sample(true, true);
                s.top(5, false);
                std::thread::sleep(Duration::from_millis(250));
                println!("stats: {:?}", s.sample(true, true));
                println!("top mem: {:?}", s.top(4, true));
            }
            "wall" => {
                let cur = wallpaper::current(0, 0);
                println!("current wallpaper: {cur:?}");
                let mut px = wallpaper::pixels(&cur, 320, 180);
                println!("accent: {:?}", smooth_core::color::accent(&px.rgba()).map(|c| c.hex()));
                px.blur(8);
                println!("choices: {} wallpapers", wallpaper::choices(12).len());
            }
            "audio" => {
                let _tx = audio::start(show("sound"));
                std::thread::sleep(Duration::from_millis(300));
            }
            "net" => {
                let _tx = net::start(show("net"));
                std::thread::sleep(Duration::from_millis(400));
            }
            _ => println!("unknown probe: {a}"),
        }
    }
}
