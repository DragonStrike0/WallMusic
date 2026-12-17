// WallMusic: a live wallpaper that follows the music playing on Windows.
#![windows_subsystem = "windows"]
mod app;
mod audio;
mod autostart;
mod card;
mod config;
mod desktop;
mod fft;
mod image;
mod log;
mod lyrics;
mod lyrics_view;
mod media;
mod render;

fn main() {
    app::run();
}
