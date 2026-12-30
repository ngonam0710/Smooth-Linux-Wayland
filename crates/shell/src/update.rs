//! Update checker & state stub for Linux builds.
use crate::jobs::{Link, Msg};
use smooth_core::release::{self, Release, Version};
use smooth_platform as os;

pub const REPO: &str = "fursonek/smooth";

pub enum Answer {
    Release(Release),
    Current,
    Failed,
}

pub fn look(link: &Link) {
    let link = link.clone();
    os::util::thread("update-check", move || {
        let url = format!("https://api.github.com/repos/{REPO}/releases/latest");
        let ans = match os::web::get(&url) {
            Ok(json) => match release::read(&json) {
                Some(r) if r.version > Version::own() => Answer::Release(r),
                _ => Answer::Current,
            },
            Err(_) => Answer::Failed,
        };
        link.send(Msg::Release(ans));
    });
}

pub fn fetch(link: &Link, r: Release, _trial: bool) {
    let _ = os::util::open(&r.page);
    link.send(Msg::Updated(Ok(())));
}
