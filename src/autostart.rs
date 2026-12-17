//! Start with Windows: HKCU\...\Run (no admin rights needed).
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::System::Registry::*;

const RUN: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const NAME: PCWSTR = w!("WallMusic");

fn open(write: bool) -> Option<HKEY> {
    let mut k = HKEY::default();
    let access = if write { KEY_SET_VALUE } else { KEY_QUERY_VALUE };
    unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, RUN, 0, access, &mut k).ok().ok()?; }
    Some(k)
}

pub fn is_enabled() -> bool {
    let Some(k) = open(false) else { return false };
    let r = unsafe { RegQueryValueExW(k, NAME, None, None, None, None) };
    unsafe { let _ = RegCloseKey(k); }
    r.is_ok()
}

pub fn set_enabled(on: bool) {
    let Some(k) = open(true) else { return };
    unsafe {
        if on {
            let exe = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default();
            let v: Vec<u16> = format!("\"{exe}\"").encode_utf16().chain(Some(0)).collect();
            let bytes = std::slice::from_raw_parts(v.as_ptr() as *const u8, v.len() * 2);
            let _ = RegSetValueExW(k, NAME, 0, REG_SZ, Some(bytes));
        } else {
            let _ = RegDeleteValueW(k, NAME);
        }
        let _ = RegCloseKey(k);
    }
    crate::info!("Démarrage avec Windows : {}", if on { "activé" } else { "désactivé" });
    let _ = HSTRING::new();
}
