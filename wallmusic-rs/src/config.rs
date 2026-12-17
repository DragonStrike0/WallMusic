//! config.json next to the exe. Same layout as the Python version (unknown keys are ignored).
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct General {
    pub active_effect: String,
    pub wallpaper_mode: String, // "desktop" | "window"
    pub intensity: f32,
    pub fps: u32,
    pub render_scale: serde_json::Value, // "auto" or 0.25..1.0
}
impl Default for General {
    fn default() -> Self {
        Self { active_effect: "ribbon".into(), wallpaper_mode: "desktop".into(), intensity: 1.0, fps: 30,
               render_scale: serde_json::Value::String("auto".into()) }
    }
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct Card {
    pub visible: bool,
    pub always_on_top: bool,
    pub auto_hide_minutes: f32,
    pub x: Option<i32>,
    pub y: Option<i32>,
}
impl Default for Card {
    fn default() -> Self { Self { visible: true, always_on_top: true, auto_hide_minutes: 2.0, x: None, y: None } }
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct Lyrics {
    pub enabled: bool,
    pub on_wallpaper: bool,
}
impl Default for Lyrics {
    fn default() -> Self { Self { enabled: true, on_wallpaper: true } }
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct Text {
    pub title_size: f32,
    pub artist_size: f32,
    pub lyrics_size: f32,
    pub wallpaper_lyrics_size: f32,
    pub font_family_title: String,
    pub font_family_artist: String,
    pub font_family_lyrics: String,
}
impl Default for Text {
    fn default() -> Self {
        Self { title_size: 32.0, artist_size: 20.0, lyrics_size: 18.0, wallpaper_lyrics_size: 46.0,
               font_family_title: "Segoe UI Semibold".into(), font_family_artist: "Segoe UI".into(),
               font_family_lyrics: "Segoe UI Semibold".into() }
    }
}

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
pub struct Config {
    pub general: General,
    pub card: Card,
    pub lyrics: Lyrics,
    pub text: Text,
}

pub fn exe_dir() -> PathBuf {
    std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.to_path_buf())).unwrap_or_else(|| ".".into())
}

pub fn path() -> PathBuf { exe_dir().join("config.json") }

impl Config {
    pub fn load() -> Config {
        match std::fs::read_to_string(path()) {
            Ok(s) => match serde_json::from_str::<Config>(&s) {
                Ok(c) => c,
                Err(e) => { crate::warn!("config.json illisible, valeurs par défaut : {e}"); Config::default() }
            },
            Err(_) => { let c = Config::default(); c.save(); c }
        }
    }

    pub fn save(&self) {
        if let Ok(s) = serde_json::to_string_pretty(self) {
            if let Err(e) = std::fs::write(path(), s) { crate::warn!("Impossible d'enregistrer config.json : {e}"); }
        }
    }

    pub fn effect_key(&self) -> &str {
        if self.general.active_effect == "ribbons" { "ribbon" } else { &self.general.active_effect }
    }

    pub fn render_scale(&self, w: i32, h: i32) -> f32 {
        match &self.general.render_scale {
            serde_json::Value::Number(n) => (n.as_f64().unwrap_or(1.0) as f32).clamp(0.25, 1.0),
            _ => if (w as i64) * (h as i64) > 3_000_000 { 0.5 } else { 1.0 },
        }
    }
}
