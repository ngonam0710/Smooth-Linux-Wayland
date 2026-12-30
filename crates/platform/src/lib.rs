//! Everything Smooth asks of Linux / Pop!_OS / COSMIC Wayland, one module per feature.
pub mod agents;
pub mod apps;
pub mod audio;
pub mod clipboard;
pub mod files;
pub mod image;
pub mod keys;
pub mod media;
pub mod net;
pub mod notify;
pub mod power;
pub mod privacy;
pub mod stats;
pub mod taskbar;
pub mod tray;
pub mod util;
pub mod wallpaper;
pub mod web;
pub mod wins;

use std::sync::Arc;

pub type Post<T> = Arc<dyn Fn(T) + Send + Sync>;
pub type Error = String;
pub type Result<T> = std::result::Result<T, Error>;
