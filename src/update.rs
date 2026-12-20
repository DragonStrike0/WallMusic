//! Updates from the GitHub releases of `updates.repo` ("owner/name"): the latest release's .exe asset.
//! Installing renames the running exe to WallMusic.old.exe, puts the new one in its place and restarts.
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use windows::core::HSTRING;
use windows::Foundation::Uri;
use windows::Storage::Streams::DataReader;
use windows::Web::Http::HttpClient;

/// Official releases, used when `updates.repo` is empty.
pub const DEFAULT_REPO: &str = "DragonStrike0/WallMusic";

/// Repository to check: the configured one, or the official one.
pub fn repo(cfg: &crate::config::Config) -> String {
    let r = cfg.updates.repo.trim();
    if r.is_empty() { DEFAULT_REPO.to_string() } else { r.to_string() }
}

#[derive(Clone)]
pub struct Release { pub version: String, pub url: String }

#[derive(Default)]
pub struct State {
    pub busy: bool,
    pub latest: Option<Release>,
    pub downloaded: Option<PathBuf>,
}

pub type Shared = Arc<Mutex<State>>;

/// "3.1.0" > "3.0.12"? (a leading "v" is ignored)
pub fn newer(candidate: &str, current: &str) -> bool {
    let parse = |s: &str| -> Vec<u64> { s.trim().trim_start_matches(['v', 'V']).split(['.', '-']).map_while(|p| p.parse().ok()).collect() };
    let (a, b) = (parse(candidate), parse(current));
    for i in 0..a.len().max(b.len()) {
        let (x, y) = (a.get(i).copied().unwrap_or(0), b.get(i).copied().unwrap_or(0));
        if x != y { return x > y; }
    }
    false
}

fn client() -> Option<HttpClient> {
    let c = HttpClient::new().ok()?;
    if let Ok(h) = c.DefaultRequestHeaders() {
        if let Ok(ua) = h.UserAgent() { let _ = ua.TryParseAdd(&HSTRING::from(format!("WallMusic/{}", env!("CARGO_PKG_VERSION")))); }
    }
    Some(c)
}

fn spawn(name: &str, f: impl FnOnce() + Send + 'static) {
    let _ = std::thread::Builder::new().name(name.into()).stack_size(512 * 1024).spawn(move || {
        unsafe { let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED); }
        f();
    });
}

/// Looks for a newer release in the background.
pub fn check(repo: String, state: Shared) {
    if std::mem::replace(&mut state.lock().unwrap().busy, true) { return; }
    spawn("update-check", move || {
        let found = (|| -> Option<Release> {
            let c = client()?;
            let uri = Uri::CreateUri(&HSTRING::from(format!("https://api.github.com/repos/{repo}/releases/latest"))).ok()?;
            let body = c.GetStringAsync(&uri).ok()?.get().ok()?.to_string();
            let v: serde_json::Value = serde_json::from_str(&body).ok()?;
            let version = v["tag_name"].as_str()?.trim_start_matches(['v', 'V']).to_string();
            let url = v["assets"].as_array()?.iter()
                .find(|a| a["name"].as_str().map_or(false, |n| n.to_lowercase().ends_with(".exe")))?["browser_download_url"].as_str()?.to_string();
            Some(Release { version, url })
        })();
        let mut s = state.lock().unwrap();
        s.busy = false;
        match found {
            Some(r) if newer(&r.version, env!("CARGO_PKG_VERSION")) => {
                crate::info!("Mise à jour disponible : {}", r.version);
                s.latest = Some(r);
            }
            Some(_) => crate::info!("WallMusic est à jour"),
            None => crate::warn!("Vérification des mises à jour impossible ({repo})"),
        }
    });
}

/// Downloads the release next to the exe (WallMusic.new.exe); `downloaded` is set when it is ready.
pub fn download(rel: Release, state: Shared) {
    if std::mem::replace(&mut state.lock().unwrap().busy, true) { return; }
    spawn("update-download", move || {
        let path = crate::config::exe_dir().join("WallMusic.new.exe");
        let ok = (|| -> Option<()> {
            let c = client()?;
            let uri = Uri::CreateUri(&HSTRING::from(rel.url.as_str())).ok()?;
            let buf = c.GetBufferAsync(&uri).ok()?.get().ok()?;
            let n = buf.Length().ok()? as usize;
            let r = DataReader::FromBuffer(&buf).ok()?;
            let mut bytes = vec![0u8; n];
            r.ReadBytes(&mut bytes).ok()?;
            // a Windows program, not an error page
            if n < 100_000 || &bytes[..2] != b"MZ" { return None; }
            std::fs::write(&path, &bytes).ok()
        })();
        let mut s = state.lock().unwrap();
        s.busy = false;
        if ok.is_some() {
            crate::info!("Mise à jour {} téléchargée", rel.version);
            s.downloaded = Some(path);
        } else {
            crate::warn!("Téléchargement de la mise à jour impossible");
            let _ = std::fs::remove_file(&path);
        }
    });
}

/// Swaps the exe and starts the new version (which waits for this one to quit). True: quit now.
pub fn install(new: &PathBuf) -> bool {
    let Ok(cur) = std::env::current_exe() else { return false };
    let old = cur.with_file_name("WallMusic.old.exe");
    let _ = std::fs::remove_file(&old);
    if std::fs::rename(&cur, &old).is_err() { crate::warn!("Mise à jour : impossible de renommer l'exe"); return false; }
    if std::fs::rename(new, &cur).is_err() {
        let _ = std::fs::rename(&old, &cur);
        crate::warn!("Mise à jour : impossible de mettre le nouvel exe en place");
        return false;
    }
    match std::process::Command::new(&cur).arg("--updated").spawn() {
        Ok(_) => { crate::info!("Redémarrage sur la nouvelle version"); true }
        Err(e) => {
            let _ = std::fs::rename(&cur, new);
            let _ = std::fs::rename(&old, &cur);
            crate::warn!("Mise à jour : démarrage impossible ({e})");
            false
        }
    }
}

/// Removes the previous exe left by an update.
pub fn cleanup() { let _ = std::fs::remove_file(crate::config::exe_dir().join("WallMusic.old.exe")); }

#[cfg(test)]
mod tests {
    #[test]
    fn versions() {
        assert!(super::newer("v3.1.0", "3.0.0"));
        assert!(super::newer("3.0.10", "3.0.9"));
        assert!(!super::newer("3.0.0", "3.0.0"));
        assert!(!super::newer("2.9", "3.0.0"));
    }
}
