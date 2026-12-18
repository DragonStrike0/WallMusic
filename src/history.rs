//! Recently played tracks (history.json next to the exe), shown in the island.
use serde::{Deserialize, Serialize};
use windows::core::{w, HSTRING};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

pub const MAX: usize = 10;

#[derive(Serialize, Deserialize, Clone, PartialEq)]
pub struct Entry {
    pub title: String,
    pub artist: String,
    /// Player that played it (media session app id), to search in the same place.
    pub app: String,
    /// Unix time, seconds.
    pub at: u64,
}

fn path() -> std::path::PathBuf { crate::config::exe_dir().join("history.json") }

pub fn now() -> u64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs()) }

pub fn load() -> Vec<Entry> {
    std::fs::read_to_string(path()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

/// Puts the track first (once), keeps the MAX most recent and saves.
pub fn add(list: &mut Vec<Entry>, e: Entry) {
    list.retain(|x| !(x.title == e.title && x.artist == e.artist));
    list.insert(0, e);
    list.truncate(MAX);
    if let Ok(s) = serde_json::to_string_pretty(list) { let _ = std::fs::write(path(), s); }
}

/// "à l'instant", "il y a 12 min", "il y a 3 h", "hier", "il y a 4 j".
pub fn ago(at: u64) -> String {
    let s = now().saturating_sub(at);
    match s {
        0..=59 => "à l'instant".into(),
        60..=3599 => format!("il y a {} min", s / 60),
        3600..=86399 => format!("il y a {} h", s / 3600),
        86400..=172799 => "hier".into(),
        _ => format!("il y a {} j", s / 86400),
    }
}

fn encode(s: &str) -> String {
    s.bytes().map(|b| match b {
        b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
        _ => format!("%{b:02X}"),
    }).collect()
}

/// Windows can't replay a past track in another app: open a search for it, in the player it came from when possible.
pub fn open_search(e: &Entry) {
    let q = encode(&format!("{} {}", e.title, e.artist).trim().to_string());
    let app = e.app.to_lowercase();
    let url = if app.contains("spotify") { format!("spotify:search:{q}") }
              else if app.contains("deezer") { format!("https://www.deezer.com/search/{q}") }
              else { format!("https://www.youtube.com/results?search_query={q}") };
    crate::info!("Recherche : {} - {}", e.artist, e.title);
    unsafe { ShellExecuteW(None, w!("open"), &HSTRING::from(url), None, None, SW_SHOWNORMAL); }
}
