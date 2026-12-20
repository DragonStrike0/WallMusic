//! Synced lyrics from LRCLIB (https://lrclib.net). Only the title, artist and duration are sent.
use std::sync::{Arc, Mutex};
use windows::core::HSTRING;
use windows::Foundation::Uri;
use windows::Web::Http::HttpClient;

pub type Lines = Vec<(f64, String)>;

/// Result slot: (track_id, lines) written by the fetch thread.
pub type Shared = Arc<Mutex<Option<(u64, Lines)>>>;

pub fn parse_lrc(text: &str) -> Lines {
    let mut out = Vec::new();
    for raw in text.lines() {
        let mut rest = raw;
        let mut stamps = Vec::new();
        while let Some(s) = rest.strip_prefix('[') {
            let Some(end) = s.find(']') else { break };
            let tag = &s[..end];
            if let Some((m, sec)) = tag.split_once(':') {
                if let (Ok(m), Ok(sec)) = (m.trim().parse::<f64>(), sec.trim().parse::<f64>()) {
                    stamps.push(m * 60.0 + sec);
                }
            }
            rest = &s[end + 1..];
        }
        let words = rest.trim().to_string();
        for t in stamps { out.push((t, words.clone())); }
    }
    out.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
    out
}

const NOISE: [&str; 13] = ["official", "video", "audio", "lyric", "clip", "remaster", "visualizer", "visualiser",
                            "live", "hd", "4k", "explicit", "paroles"];
const VERSION: [&str; 12] = ["remaster", "live", "version", "mix", "edit", "mono", "stereo", "radio", "bonus", "demo",
                              "acoustic", "instrumental"];

fn has_word(s: &str, words: &[&str]) -> bool {
    let l = s.to_lowercase();
    words.iter().any(|w| l.split(|c: char| !c.is_alphanumeric()).any(|t| t == *w || (w.len() > 4 && t.starts_with(w))))
}

/// Removes "(Official Video)"-like groups and "feat. X".
pub fn clean_title(t: &str) -> String {
    let mut s = String::new();
    let mut depth = 0;
    let mut group = String::new();
    for ch in t.chars() {
        match ch {
            '(' | '[' => { depth += 1; group.push(ch); }
            ')' | ']' if depth > 0 => {
                depth -= 1; group.push(ch);
                if depth == 0 {
                    let g = std::mem::take(&mut group);
                    if !has_word(&g, &NOISE) && !has_word(&g, &["feat", "ft", "featuring"]) { s.push_str(&g); }
                }
            }
            _ if depth > 0 => group.push(ch),
            _ => s.push(ch),
        }
    }
    s.push_str(&group);
    let lower = s.to_lowercase();
    for pat in [" feat. ", " feat ", " ft. ", " ft ", " featuring "] {
        if let Some(i) = lower.find(pat) { s.truncate(i); break; }
    }
    s.trim().trim_matches('-').trim().to_string()
}

pub fn main_artist(a: &str) -> String {
    let l = a.to_lowercase();
    let mut cut = a.len();
    for pat in [",", " & ", " x ", " feat. ", " feat ", " ft. ", " ft "] {
        if let Some(i) = l.find(pat) { cut = cut.min(i); }
    }
    a[..cut].trim().to_string()
}

fn norm(s: &str) -> String { s.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect() }

/// Likely (title, artist) pairs, best first. Handles YouTube-style "Artist - Title (Official Video)".
pub fn candidates(title: &str, artist: &str) -> Vec<(String, String)> {
    let title = title.trim();
    let mut artist = artist.trim().to_string();
    for suf in [" - Topic", "VEVO"] {
        if let Some(a) = artist.strip_suffix(suf) { artist = a.trim().to_string(); }
    }
    let mut out = Vec::new();
    if let Some((left, right)) = title.split_once(" - ") {
        let (left, right) = (left.trim(), right.trim());
        if has_word(right, &VERSION) {
            out.push((clean_title(left), main_artist(&artist)));
        } else {
            let split = (clean_title(right), main_artist(left));
            let as_is = (clean_title(title), main_artist(&artist));
            let (na, nl) = (norm(&artist), norm(left));
            if artist.is_empty() || nl.contains(&na) || na.contains(&nl) { out.push(split); out.push(as_is); }
            else { out.push(as_is); out.push(split); }
        }
    } else {
        out.push((clean_title(title), main_artist(&artist)));
    }
    let mut uniq: Vec<(String, String)> = Vec::new();
    for c in out { if !c.0.is_empty() && !uniq.contains(&c) { uniq.push(c); } }
    uniq
}

pub fn enc(s: &str) -> String {
    s.bytes().map(|b| match b {
        b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
        _ => format!("%{b:02X}"),
    }).collect()
}

fn get_json(client: &HttpClient, url: &str) -> Option<serde_json::Value> {
    let uri = Uri::CreateUri(&HSTRING::from(url)).ok()?;
    let body = client.GetStringAsync(&uri).ok()?.get().ok()?;
    serde_json::from_str(&body.to_string()).ok()
}

fn fetch_one(client: &HttpClient, t: &str, a: &str, dur: f64) -> Lines {
    let mut url = format!("https://lrclib.net/api/get?track_name={}&artist_name={}", enc(t), enc(a));
    if dur > 0.0 { url += &format!("&duration={}", dur.round() as i64); }
    if let Some(v) = get_json(client, &url) {
        if let Some(s) = v.get("syncedLyrics").and_then(|s| s.as_str()) { return parse_lrc(s); }
    }
    let mut url = format!("https://lrclib.net/api/search?track_name={}", enc(t));
    if !a.is_empty() { url += &format!("&artist_name={}", enc(a)); }
    if let Some(serde_json::Value::Array(list)) = get_json(client, &url) {
        let mut synced: Vec<&serde_json::Value> = list.iter()
            .filter(|r| r.get("syncedLyrics").and_then(|s| s.as_str()).is_some())
            .filter(|r| dur <= 0.0 || (r.get("duration").and_then(|d| d.as_f64()).unwrap_or(0.0) - dur).abs() < 15.0)
            .collect();
        synced.sort_by(|x, y| {
            let d = |r: &serde_json::Value| (r.get("duration").and_then(|d| d.as_f64()).unwrap_or(0.0) - dur).abs();
            d(x).partial_cmp(&d(y)).unwrap()
        });
        if let Some(r) = synced.first() { return parse_lrc(r["syncedLyrics"].as_str().unwrap_or("")); }
    }
    Vec::new()
}

/// Fetches in a background thread and stores the result in `slot` tagged with `track_id`.
pub fn fetch(slot: Shared, track_id: u64, title: String, artist: String, dur: f64) {
    std::thread::Builder::new().name("lyrics".into()).stack_size(256 * 1024).spawn(move || {
        unsafe { let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED); }
        let lines = (|| {
            let client = HttpClient::new().ok()?;
            if let Ok(h) = client.DefaultRequestHeaders() {
                if let Ok(ua) = h.UserAgent() { let _ = ua.TryParseAdd(&HSTRING::from("WallMusic/3.0")); }
            }
            for (t, a) in candidates(&title, &artist) {
                let l = fetch_one(&client, &t, &a, dur);
                if !l.is_empty() { return Some(l); }
            }
            None
        })().unwrap_or_default();
        crate::info!("Paroles {} : {} - {}", if lines.is_empty() { "introuvables" } else { "trouvées" }, artist, title);
        *slot.lock().unwrap() = Some((track_id, lines));
    }).ok();
}

/// (current line, next line, seconds into the current line)
pub fn current(lines: &Lines, pos: f64) -> Option<(&str, &str, f64)> {
    if lines.is_empty() { return None; }
    let i = lines.partition_point(|(t, _)| *t <= pos + 0.15);
    if i == 0 { return Some(("", &lines[0].1, 0.0)); }
    let nxt = lines.get(i).map(|l| l.1.as_str()).unwrap_or("");
    Some((&lines[i - 1].1, nxt, pos - lines[i - 1].0))
}

/// Index of the line being sung, -1 before the first one. Lines switch slightly early so the scroll
/// animation lands on time.
pub fn index(lines: &Lines, pos: f64) -> isize {
    lines.partition_point(|(t, _)| *t <= pos + 0.2) as isize - 1
}
