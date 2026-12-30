// WallMusic: a live wallpaper that follows the music playing on Windows.
#![windows_subsystem = "windows"]
mod app;
mod artwork;
mod audio;
mod autostart;
mod config;
mod desktop;
mod fft;
mod history;
mod image;
mod island;
mod log;
mod lyrics;
mod lyrics_view;
mod media;
mod memory;
mod power;
mod render;
mod settings;
mod update;
mod world;

fn main() {
    app::run();
}
