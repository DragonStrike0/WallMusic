//! config.json next to the exe. Missing keys take their default, unknown keys are ignored,
//! and the file is reloaded automatically when it changes.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct General {
    pub active_effect: String,
    pub wallpaper_mode: String, // "desktop" | "window"
    pub intensity: f32,
    /// Frames per second; 0 = the refresh rate of the screen
    pub fps: u32,
    pub render_scale: serde_json::Value, // "auto" or 0.25..1.0
    /// Animation speed of every effect (multiplies the effect's own "speed")
    pub speed: f32,
    /// Look the cover up online in high resolution (title and artist are sent to Deezer / iTunes)
    pub hd_covers: bool,
    /// OLED screens: pure blacks (pixels off) and a slow shift of a few pixels against burn-in
    pub oled: bool,
}
impl Default for General {
    fn default() -> Self {
        Self { active_effect: "ribbon".into(), wallpaper_mode: "desktop".into(), intensity: 1.0, fps: 30,
               render_scale: serde_json::Value::String("auto".into()), speed: 1.0, hd_covers: true, oled: false }
    }
}

/// Colours: from the cover, one fixed colour, or a preset palette; then saturation / brightness.
#[derive(Serialize, Deserialize, Clone, PartialEq)]
#[serde(default)]
pub struct Theme {
    pub mode: String,   // "cover" | "fixed" | "preset"
    pub color: String,  // "#RRGGBB" for "fixed"
    pub preset: String, // see image::PRESETS
    pub saturation: f32,
    pub brightness: f32,
}
impl Default for Theme {
    fn default() -> Self {
        Self { mode: "cover".into(), color: "#4f78c8".into(), preset: "neon".into(), saturation: 1.0, brightness: 1.0 }
    }
}

/// The music island at the screen edge.
#[derive(Serialize, Deserialize, Clone, PartialEq)]
#[serde(default)]
pub struct IslandCfg {
    pub position: String, // "top" | "top-left" | "top-right" | "bottom"
    pub screen: String,   // "primary" | "mouse"
    pub scale: f32,
    pub opacity: f32,
    pub open_delay_ms: u32,
    pub show_lyrics: bool,
    pub show_times: bool,
    pub show_volume: bool,
    pub pop_on_track: bool,
    pub pop_on_volume: bool,
    /// Hide Windows' own volume popup while the island shows the volume
    pub hide_windows_volume: bool,
    /// Keep the pill (cover and equaliser) while music plays, instead of the thin line
    pub compact: bool,
    /// The wallpaper answers the island (waves, light): 0 = off, 1 = normal, up to 2
    pub link: f32,
    /// Sound at the end of the timer
    pub timer_sound: bool,
    pub events: Events,
}

/// What Windows is doing, shown for a moment in the island.
#[derive(Serialize, Deserialize, Clone, PartialEq)]
#[serde(default)]
pub struct Events {
    pub battery: bool,
    pub audio: bool,
    /// Microphone and camera in use (alert and dot)
    pub privacy: bool,
    pub network: bool,
    pub drives: bool,
    pub downloads: bool,
    pub caps_lock: bool,
    /// Windows notifications (off: Windows already shows them)
    pub notifications: bool,
}
impl Default for Events {
    fn default() -> Self {
        Self { battery: true, audio: true, privacy: true, network: true, drives: true, downloads: true, caps_lock: false, notifications: false }
    }
}
impl Default for IslandCfg {
    fn default() -> Self {
        Self { position: "top".into(), screen: "primary".into(), scale: 1.0, opacity: 1.0, open_delay_ms: 150,
               show_lyrics: true, show_times: true, show_volume: true, pop_on_track: true, pop_on_volume: true, hide_windows_volume: true,
               compact: false, link: 1.0, timer_sound: true, events: Events::default() }
    }
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct Power {
    /// Lower the frame rate on battery (15 fps with the Windows battery saver)
    pub battery_saver: bool,
    pub battery_fps: u32,
    /// Executable names (e.g. "obs64.exe") that pause the wallpaper and hide the island
    pub pause_when: Vec<String>,
    pub pause_mode: String, // "foreground" | "running"
}
impl Default for Power {
    fn default() -> Self { Self { battery_saver: true, battery_fps: 30, pause_when: Vec::new(), pause_mode: "foreground".into() } }
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct Updates {
    pub enabled: bool,
    /// GitHub repository "owner/name" whose releases hold WallMusic.exe (empty: the official one)
    pub repo: String,
}
impl Default for Updates {
    fn default() -> Self { Self { enabled: true, repo: String::new() } }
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

#[derive(Serialize, Deserialize, Clone, PartialEq)]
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
    pub theme: Theme,
    pub island: IslandCfg,
    /// Per-effect settings, e.g. "ribbon": { "count": 15, "speed": 1.2 } (see render::EFFECT_PARAMS)
    pub effects: BTreeMap<String, BTreeMap<String, f32>>,
    pub power: Power,
    pub updates: Updates,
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

    /// Last modification time of config.json (to notice edits made by hand).
    pub fn mtime() -> Option<std::time::SystemTime> { std::fs::metadata(path()).and_then(|m| m.modified()).ok() }

    pub fn save(&self) {
        if let Ok(s) = serde_json::to_string_pretty(self) {
            if let Err(e) = std::fs::write(path(), s) { crate::warn!("Impossible d'enregistrer config.json : {e}"); }
        }
    }

    pub fn effect_key(&self) -> &str {
        match self.general.active_effect.as_str() {
            "ribbons" => "ribbon",
            "spectrum" => "vinyl", // replaced by the vinyl in 3.2
            k => k,
        }
    }

    pub fn render_scale(&self, w: i32, h: i32) -> f32 {
        match &self.general.render_scale {
            serde_json::Value::Number(n) => (n.as_f64().unwrap_or(1.0) as f32).clamp(0.25, 1.0),
            _ => if (w as i64) * (h as i64) > 3_000_000 { 0.5 } else { 1.0 },
        }
    }
}
