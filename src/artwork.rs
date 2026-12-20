//! High-resolution covers. Players only hand over a small thumbnail (often 300 px), so the cover is
//! looked up on Deezer, then in the iTunes Search API (title and artist only are sent), at 1000 px.
use std::sync::{Arc, Mutex};
use windows::core::HSTRING;
use windows::Foundation::Uri;
use windows::Storage::Streams::DataReader;
use windows::Web::Http::HttpClient;

/// Result slot: (track_id, image bytes) written by the fetch thread.
pub type Shared = Arc<Mutex<Option<(u64, Vec<u8>)>>>;

fn norm(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(|c| c.to_lowercase()).collect()
}

/// True when two names are the same once punctuation and case are ignored, or one contains the other.
fn same(a: &str, b: &str) -> bool {
    let (a, b) = (norm(a), norm(b));
    !a.is_empty() && !b.is_empty() && (a.contains(&b) || b.contains(&a))
}

fn get_bytes(client: &HttpClient, url: &str) -> Option<Vec<u8>> {
    let uri = Uri::CreateUri(&HSTRING::from(url)).ok()?;
    let buf = client.GetBufferAsync(&uri).ok()?.get().ok()?;
    let n = buf.Length().ok()? as usize;
    let r = DataReader::FromBuffer(&buf).ok()?;
    let mut bytes = vec![0u8; n];
    r.ReadBytes(&mut bytes).ok()?;
    Some(bytes)
}

fn image(client: &HttpClient, url: &str) -> Option<Vec<u8>> {
    let bytes = get_bytes(client, url)?;
    // a JPEG or a PNG, not an error page
    (bytes.len() > 10_000 && (bytes.starts_with(&[0xFF, 0xD8]) || bytes.starts_with(b"\x89PNG"))).then_some(bytes)
}

fn deezer(client: &HttpClient, title: &str, artist: &str) -> Option<Vec<u8>> {
    let q = crate::lyrics::enc(&format!("artist:\"{artist}\" track:\"{title}\""));
    let v: serde_json::Value = serde_json::from_slice(&get_bytes(client, &format!("https://api.deezer.com/search?q={q}&limit=10"))?).ok()?;
    let hit = v.get("data")?.as_array()?.iter().find(|r| {
        let artist_name = r.get("artist").and_then(|a| a.get("name")).and_then(|x| x.as_str()).unwrap_or("");
        same(artist_name, artist) && same(r.get("title").and_then(|x| x.as_str()).unwrap_or(""), title)
    })?;
    image(client, hit.get("album")?.get("cover_xl")?.as_str()?)
}

fn itunes(client: &HttpClient, title: &str, artist: &str) -> Option<Vec<u8>> {
    let term = crate::lyrics::enc(&format!("{artist} {title}"));
    let url = format!("https://itunes.apple.com/search?term={term}&media=music&entity=song&limit=10");
    let v: serde_json::Value = serde_json::from_slice(&get_bytes(client, &url)?).ok()?;
    let list = v.get("results")?.as_array()?;
    let hit = list.iter().find(|r| {
        let s = |k: &str| r.get(k).and_then(|x| x.as_str()).unwrap_or("");
        same(s("artistName"), artist) && same(s("trackName"), title)
    })?;
    let small = hit.get("artworkUrl100")?.as_str()?;
    image(client, &small.replace("100x100bb", "1000x1000bb"))
}

/// Looks the cover up in a background thread and stores it in `slot` tagged with `track_id`.
pub fn fetch(slot: Shared, track_id: u64, title: String, artist: String) {
    std::thread::Builder::new().name("artwork".into()).stack_size(256 * 1024).spawn(move || {
        unsafe { let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED); }
        let Ok(client) = HttpClient::new() else { return };
        if let Ok(h) = client.DefaultRequestHeaders() {
            if let Ok(ua) = h.UserAgent() { let _ = ua.TryParseAdd(&HSTRING::from("WallMusic/3.2")); }
        }
        let title = crate::lyrics::clean_title(&title);
        let artist = crate::lyrics::main_artist(&artist);
        match deezer(&client, &title, &artist).or_else(|| itunes(&client, &title, &artist)) {
            Some(b) => {
                crate::info!("Pochette HD trouvée : {} - {}", artist, title);
                *slot.lock().unwrap() = Some((track_id, b));
            }
            None => crate::info!("Pas de pochette HD : {} - {}", artist, title),
        }
    }).ok();
}

#[cfg(test)]
mod tests {
    #[test]
    fn names() {
        assert!(super::same("The Weeknd", "the weeknd"));
        assert!(super::same("Blinding Lights", "Blinding Lights (Remastered)"));
        assert!(!super::same("Daft Punk", "Justice"));
    }
}
