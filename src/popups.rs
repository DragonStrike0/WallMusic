//! Windows' own volume popup, when the island already shows the volume. It is hidden at the very moment it opens: a
//! thread of its own waits for it, because the next picture of the island would come too late (it would flash).
//! Nothing is changed in the system: it opens normally again as soon as the island hides or WallMusic quits.
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::Once;
use windows::Win32::Foundation::*;
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

static VOLUME: AtomicBool = AtomicBool::new(false);
static VOLUME_AT: AtomicU64 = AtomicU64::new(0);
static HIDDEN: AtomicU32 = AtomicU32::new(0);
static START: Once = Once::new();

/// Whether the island takes care of the volume now.
pub fn arm(volume: bool) {
    VOLUME.store(volume, Relaxed);
    if volume {
        START.call_once(|| { let _ = std::thread::Builder::new().name("popups".into()).stack_size(256 << 10).spawn(|| unsafe { watch() }); });
    }
}

pub fn volume_changed() { VOLUME_AT.store(unsafe { GetTickCount64() }, Relaxed); }

/// Grows when a popup was hidden: the island then shows the volume, even if it did not change (already at 100 %).
pub fn hidden() -> u32 { HIDDEN.load(Relaxed) }

unsafe fn watch() {
    let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL);
    let hook = SetWinEventHook(EVENT_OBJECT_SHOW, EVENT_OBJECT_SHOW, None, Some(shown), 0, 0, WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS);
    if hook.is_invalid() { crate::warn!("Fenêtre de volume de Windows : surveillance impossible"); return; }
    let mut m = MSG::default();
    while GetMessageW(&mut m, None, 0, 0).0 > 0 { DispatchMessageW(&m); }
}

/// A window opens somewhere.
unsafe extern "system" fn shown(_: HWINEVENTHOOK, _: u32, h: HWND, object: i32, child: i32, _: u32, _: u32) {
    if object != OBJID_WINDOW.0 || child != 0 || !VOLUME.load(Relaxed) || !crate::desktop::is_volume_popup(h) { return; }
    // The same popup serves the brightness, which is not ours.
    let key = [VK_VOLUME_UP, VK_VOLUME_DOWN, VK_VOLUME_MUTE].iter().fold(false, |k, v| (GetAsyncKeyState(v.0 as i32) as u16 & 0x8001 != 0) | k);
    if key || GetTickCount64().saturating_sub(VOLUME_AT.load(Relaxed)) < 3000 {
        let _ = ShowWindowAsync(h, SW_HIDE);
        HIDDEN.fetch_add(1, Relaxed);
    }
}
