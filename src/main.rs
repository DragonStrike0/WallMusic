// WallMusic: a live wallpaper that follows the music playing on Windows.
#![windows_subsystem = "windows"]
mod activity;
mod app;
mod artwork;
mod audio;
mod autostart;
mod config;
mod desktop;
mod draw;
mod fft;
mod history;
mod image;
mod island;
mod link;
mod log;
mod lyrics;
mod lyrics_view;
mod media;
mod popups;
mod power;
mod render;
mod settings;
mod system;
mod update;

fn main() {
    app::run();
}
