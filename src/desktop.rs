//! Putting a window behind the desktop icons, monitors, full-screen detection.
use std::time::Duration;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;

pub const RENDER_CLASS: PCWSTR = w!("WallMusicRender");
const HOLDER_CLASS: PCWSTR = w!("WallMusicHolder");
/// Test mode (--demo-lyrics): the wallpaper is shown as a topmost window, over everything.
pub static DEMO: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
fn demo() -> bool { DEMO.load(std::sync::atomic::Ordering::Relaxed) }

const NOZ: SET_WINDOW_POS_FLAGS = SET_WINDOW_POS_FLAGS(SWP_NOMOVE.0 | SWP_NOSIZE.0 | SWP_NOACTIVATE.0);

unsafe extern "system" fn plain_proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_ERASEBKGND { return LRESULT(1); }
    DefWindowProcW(h, msg, wp, lp)
}

pub fn register_classes() {
    unsafe {
        let inst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
        for (name, brush) in [(RENDER_CLASS, HBRUSH::default()), (HOLDER_CLASS, HBRUSH(GetStockObject(BLACK_BRUSH).0))] {
            let wc = WNDCLASSW { lpfnWndProc: Some(plain_proc), hInstance: inst, lpszClassName: name, hbrBackground: brush,
                                 hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(), ..Default::default() };
            RegisterClassW(&wc);
        }
    }
}

pub fn class_name(h: HWND) -> String {
    let mut buf = [0u16; 64];
    let n = unsafe { GetClassNameW(h, &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

fn children(parent: HWND) -> Vec<HWND> {
    let mut out = Vec::new();
    unsafe {
        let mut c = GetWindow(parent, GW_CHILD).unwrap_or_default();
        while !c.is_invalid() {
            out.push(c);
            c = GetWindow(c, GW_HWNDNEXT).unwrap_or_default();
        }
    }
    out
}

fn find_child(parent: HWND, class: PCWSTR) -> HWND {
    unsafe { FindWindowExW(parent, HWND::default(), class, PCWSTR::null()).unwrap_or_default() }
}

fn classic_workerw() -> HWND {
    let mut found = HWND::default();
    unsafe extern "system" fn cb(h: HWND, lp: LPARAM) -> BOOL {
        if !find_child(h, w!("SHELLDLL_DefView")).is_invalid() {
            let w = FindWindowExW(HWND::default(), h, w!("WorkerW"), PCWSTR::null()).unwrap_or_default();
            if !w.is_invalid() { *(lp.0 as *mut HWND) = w; }
        }
        TRUE
    }
    unsafe { let _ = EnumWindows(Some(cb), LPARAM(&mut found as *mut HWND as isize)); }
    found
}

#[derive(Clone, Copy, PartialEq)]
pub enum Host {
    /// Windows 11 24H2+: (Progman, SHELLDLL_DefView)
    Raised(HWND, HWND),
    /// Classic: the WorkerW behind the icons
    Classic(HWND),
}

pub fn find_host() -> Option<Host> {
    unsafe {
        let progman = FindWindowW(w!("Progman"), PCWSTR::null()).ok()?;
        // A single (0xD, 1): Explorer reference-counts it, a following (0, 0) releases the layer it just made.
        SendMessageTimeoutW(progman, 0x052C, WPARAM(0xD), LPARAM(1), SMTO_NORMAL, 1000, None);
        for _ in 0..10 {
            let defview = find_child(progman, w!("SHELLDLL_DefView"));
            if !defview.is_invalid() && !find_child(progman, w!("WorkerW")).is_invalid() {
                return Some(Host::Raised(progman, defview));
            }
            let wk = classic_workerw();
            if !wk.is_invalid() { return Some(Host::Classic(wk)); }
            std::thread::sleep(Duration::from_millis(100));
        }
        None
    }
}

pub fn desktop_ready() -> bool {
    unsafe {
        FindWindowW(w!("Progman"), PCWSTR::null()).map_or(false, |p| {
            !find_child(p, w!("SHELLDLL_DefView")).is_invalid() || !classic_workerw().is_invalid()
        })
    }
}

/// A wallpaper window for one monitor: `render` is where we draw, `holder` the layered container (raised desktop).
pub struct Placement {
    pub render: HWND,
    pub holder: HWND,
    pub host: Option<Host>,
}

/// Creates the render window behind the icons (or as a bottom-most window in "window" mode).
pub fn create_wallpaper_window(rect: RECT, desktop_mode: bool) -> Option<Placement> {
    unsafe {
        let inst: HINSTANCE = GetModuleHandleW(None).ok()?.into();
        let (w, h) = (rect.right - rect.left, rect.bottom - rect.top);
        let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let host = if desktop_mode { find_host() } else { None };
        match host {
            Some(Host::Raised(progman, defview)) => {
                // Progman only composes LAYERED windows created as its children (tested on build 26300).
                let holder = CreateWindowExW(WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, HOLDER_CLASS, w!("WallMusic"),
                    WS_CHILD | WS_CLIPSIBLINGS | WS_CLIPCHILDREN, rect.left - vx, rect.top - vy, w, h, progman, None, inst, None).ok()?;
                let _ = SetLayeredWindowAttributes(holder, COLORREF(0), 255, LWA_ALPHA);
                let render = CreateWindowExW(WS_EX_NOACTIVATE, RENDER_CLASS, w!(""), WS_CHILD | WS_VISIBLE | WS_CLIPSIBLINGS,
                    0, 0, w, h, holder, None, inst, None).ok()?;
                let _ = SetWindowPos(holder, defview, 0, 0, 0, 0, NOZ);
                let _ = ShowWindow(holder, SW_SHOWNA);
                let p = Placement { render, holder, host };
                keep_embedded(&p);
                crate::info!("Fond animé placé derrière les icônes du bureau (24H2+)");
                Some(p)
            }
            Some(Host::Classic(worker)) => {
                let render = CreateWindowExW(WS_EX_NOACTIVATE, RENDER_CLASS, w!(""), WS_CHILD | WS_VISIBLE,
                    rect.left - vx, rect.top - vy, w, h, worker, None, inst, None).ok()?;
                crate::info!("Fond animé placé derrière les icônes du bureau (classique)");
                Some(Placement { render, holder: HWND::default(), host })
            }
            None => {
                if desktop_mode { crate::warn!("Bureau introuvable, mode fenêtre"); }
                let render = CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, RENDER_CLASS, w!("WallMusic"), WS_POPUP | WS_VISIBLE,
                    rect.left, rect.top, w, h, None, None, inst, None).ok()?;
                if demo() { let _ = SetWindowPos(render, HWND_TOPMOST, 0, 0, 0, 0, NOZ); } else { push_to_bottom(render); }
                Some(Placement { render, holder: HWND::default(), host: None })
            }
        }
    }
}

/// Raised desktop: keep the holder between the icons and the WorkerW (Explorer may raise it again).
pub fn keep_embedded(p: &Placement) -> bool {
    let Some(Host::Raised(progman, defview)) = p.host else { return false };
    let order = children(progman);
    let Some(hi) = order.iter().position(|&c| c == p.holder) else { return false };
    let mut fixed = false;
    unsafe {
        if let Some(di) = order.iter().position(|&c| c == defview) {
            if hi < di { let _ = SetWindowPos(p.holder, defview, 0, 0, 0, 0, NOZ); fixed = true; }
        }
        for (i, &c) in order.iter().enumerate() {
            if i < hi && class_name(c) == "WorkerW" { let _ = SetWindowPos(c, HWND_BOTTOM, 0, 0, 0, 0, NOZ); fixed = true; }
        }
    }
    fixed
}

pub fn alive(p: &Placement) -> bool { unsafe { IsWindow(p.render).as_bool() } }

pub fn destroy(p: &Placement) {
    unsafe {
        if IsWindow(p.render).as_bool() { let _ = DestroyWindow(p.render); }
        if !p.holder.is_invalid() && IsWindow(p.holder).as_bool() { let _ = DestroyWindow(p.holder); }
    }
}

pub fn push_to_bottom(h: HWND) {
    if demo() { return; }
    unsafe { let _ = SetWindowPos(h, HWND_BOTTOM, 0, 0, 0, 0, NOZ); }
}

pub fn monitors() -> Vec<RECT> {
    let mut out: Vec<RECT> = Vec::new();
    unsafe extern "system" fn cb(m: HMONITOR, _: HDC, _: *mut RECT, lp: LPARAM) -> BOOL {
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if GetMonitorInfoW(m, &mut mi).as_bool() { (*(lp.0 as *mut Vec<RECT>)).push(mi.rcMonitor); }
        TRUE
    }
    unsafe { let _ = EnumDisplayMonitors(None, None, Some(cb), LPARAM(&mut out as *mut _ as isize)); }
    out
}

/// The foreground window is maximised or full screen on this monitor (wallpaper hidden).
pub fn foreground_covers(m: &RECT, own: &[HWND]) -> bool {
    if demo() { return false; }
    unsafe {
        let fg = GetForegroundWindow();
        if fg.is_invalid() || own.contains(&fg) { return false; }
        if matches!(class_name(fg).as_str(), "Progman" | "WorkerW" | "Shell_TrayWnd") { return false; }
        let mut r = RECT::default();
        if GetWindowRect(fg, &mut r).is_err() { return false; }
        let (cx, cy) = ((r.left + r.right) / 2, (r.top + r.bottom) / 2);
        if cx < m.left || cx >= m.right || cy < m.top || cy >= m.bottom { return false; }
        IsZoomed(fg).as_bool() || (r.left <= m.left && r.top <= m.top && r.right >= m.right && r.bottom >= m.bottom)
    }
}

/// A full-screen app (game, video) is in front on this monitor: the island hides. Maximised windows don't count.
pub fn foreground_fullscreen(m: &RECT, own: HWND) -> bool {
    unsafe {
        let fg = GetForegroundWindow();
        if fg.is_invalid() || fg == own { return false; }
        // The desktop, and what Windows lays over the whole screen for a moment: Alt+Tab, the task view, Start.
        if matches!(class_name(fg).as_str(), "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" | "XamlExplorerHostIslandWindow"
                    | "MultitaskingViewFrame" | "TaskSwitcherWnd" | "ForegroundStaging" | "Windows.UI.Core.CoreWindow") { return false; }
        // A maximised window also covers the screen when the taskbar auto-hides: that is not full screen.
        if IsZoomed(fg).as_bool() { return false; }
        let mut r = RECT::default();
        if GetWindowRect(fg, &mut r).is_err() { return false; }
        r.left <= m.left && r.top <= m.top && r.right >= m.right && r.bottom >= m.bottom
    }
}

/// Windows' own volume (and brightness) popup: a small window of Explorer, of the same class as Alt+Tab, which
/// covers the screen.
pub fn is_volume_popup(h: HWND) -> bool {
    if class_name(h) != "XamlExplorerHostIslandWindow" { return false; }
    unsafe {
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let mut r = RECT::default();
        if GetWindowRect(h, &mut r).is_err() || !GetMonitorInfoW(MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST), &mut mi).as_bool() { return false; }
        let m = mi.rcMonitor;
        (r.right - r.left) * 2 < m.right - m.left && (r.bottom - r.top) * 4 < m.bottom - m.top
    }
}

/// Hides it if it is already open (see popups.rs for the moment it opens).
pub fn hide_volume_popup() {
    unsafe {
        let mut prev = HWND::default();
        for _ in 0..20 {
            let Ok(h) = FindWindowExW(None, prev, w!("XamlExplorerHostIslandWindow"), None) else { return };
            if h.is_invalid() { return; }
            prev = h;
            if IsWindowVisible(h).as_bool() && is_volume_popup(h) { let _ = ShowWindowAsync(h, SW_HIDE); }
        }
    }
}

/// Make Explorer redraw the normal wallpaper after we leave.
pub fn refresh_wallpaper() {
    unsafe {
        let mut buf = [0u16; 260];
        if SystemParametersInfoW(SPI_GETDESKWALLPAPER, buf.len() as u32, Some(buf.as_mut_ptr() as _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0)).is_ok() {
            let _ = SystemParametersInfoW(SPI_SETDESKWALLPAPER, 0, Some(buf.as_mut_ptr() as _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0));
        }
    }
}
