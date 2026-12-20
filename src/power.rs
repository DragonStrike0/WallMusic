//! Power source (mains, battery, battery saver) and the apps that pause the wallpaper.
use std::collections::HashSet;
use windows::core::PWSTR;
use windows::Win32::Foundation::*;
use windows::Win32::System::Diagnostics::ToolHelp::*;
use windows::Win32::System::Power::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::WindowsAndMessaging::*;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Source { Mains, Battery, Saver }

pub fn source() -> Source {
    let mut s = SYSTEM_POWER_STATUS::default();
    if unsafe { GetSystemPowerStatus(&mut s) }.is_err() { return Source::Mains; }
    if s.SystemStatusFlag == 1 { Source::Saver }       // Windows battery saver on
    else if s.ACLineStatus == 0 { Source::Battery }
    else { Source::Mains }
}

/// File name (lower case) of the app that owns the foreground window.
pub fn foreground_exe() -> Option<String> {
    unsafe {
        let w = GetForegroundWindow();
        if w.is_invalid() { return None; }
        let mut pid = 0u32;
        GetWindowThreadProcessId(w, Some(&mut pid));
        exe_of(pid)
    }
}

fn exe_of(pid: u32) -> Option<String> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 520];
        let mut n = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut n).is_ok();
        let _ = CloseHandle(h);
        if !ok { return None; }
        let path = String::from_utf16_lossy(&buf[..n as usize]);
        path.rsplit(['\\', '/']).next().map(|s| s.to_lowercase())
    }
}

/// Lower-case file names of all running processes.
pub fn running_exes() -> HashSet<String> {
    let mut out = HashSet::new();
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return out };
        let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        if Process32FirstW(snap, &mut e).is_ok() {
            loop {
                let len = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
                out.insert(String::from_utf16_lossy(&e.szExeFile[..len]).to_lowercase());
                if Process32NextW(snap, &mut e).is_err() { break; }
            }
        }
        let _ = CloseHandle(snap);
    }
    out
}

/// Highest refresh rate among the connected screens (Hz), 60 when it cannot be read.
pub fn max_refresh() -> u32 {
    use windows::Win32::Graphics::Gdi::*;
    let mut best = 0u32;
    unsafe {
        let mut i = 0;
        loop {
            let mut dev = DISPLAY_DEVICEW { cb: std::mem::size_of::<DISPLAY_DEVICEW>() as u32, ..Default::default() };
            if !EnumDisplayDevicesW(windows::core::PCWSTR::null(), i, &mut dev, 0).as_bool() { break; }
            i += 1;
            if dev.StateFlags & DISPLAY_DEVICE_ACTIVE == 0 { continue; }
            let mut dm = DEVMODEW { dmSize: std::mem::size_of::<DEVMODEW>() as u16, ..Default::default() };
            if EnumDisplaySettingsW(windows::core::PCWSTR(dev.DeviceName.as_ptr()), ENUM_CURRENT_SETTINGS, &mut dm).as_bool() {
                best = best.max(dm.dmDisplayFrequency);
            }
        }
    }
    if best < 24 || best > 1000 { 60 } else { best }
}

/// Frame-rate choices for a screen of `max_hz`; 0 means "the screen's maximum".
pub fn fps_choices(max_hz: u32) -> Vec<u32> {
    let mut v: Vec<u32> = [24, 30, 60, 90, 120, 144, 165, 240].into_iter().filter(|f| *f <= max_hz).collect();
    v.push(0);
    v
}
