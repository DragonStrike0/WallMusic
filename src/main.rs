// WallMusic: a live wallpaper that follows the music playing on Windows.
#![windows_subsystem = "windows"]
mod app;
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
mod power;
mod render;

fn main() {
    app::run();
}
