//! Watches Windows for the island: battery, sound output, microphone and camera, network, drives, downloads
//! and (when asked) notifications. One thread that sleeps most of the time; it only reads, nothing leaves the PC.
use crate::activity::*;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::core::{w, GUID, HSTRING, PCWSTR, PWSTR};
use windows::Networking::Connectivity::{NetworkConnectivityLevel, NetworkInformation, NetworkStatusChangedEventHandler};
use windows::Win32::Devices::DeviceAndDriverInstallation::*;
use windows::Win32::Devices::Properties::{DEVPROPKEY, DEVPROPTYPE};
use windows::Win32::Foundation::*;
use windows::Win32::Media::Audio::*;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Diagnostics::Debug::{SetThreadErrorMode, SEM_FAILCRITICALERRORS};
use windows::Win32::System::Power::*;
use windows::Win32::System::Registry::*;
use windows::Win32::System::SystemInformation::{GetSystemTimeAsFileTime, GetTickCount64};
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Shell::PropertiesSystem::PROPERTYKEY;
use windows::Win32::UI::Shell::*;

/// State shown by the island besides the alerts.
#[derive(Default, Clone, PartialEq)]
pub struct Status {
    pub battery: Option<Power>,
    /// Apps using the microphone / the camera right now
    pub mic: Vec<String>,
    pub cam: Vec<String>,
    /// Battery of the headphones in use (%)
    pub headset: Option<u8>,
}

pub type Shared = Arc<Mutex<Status>>;

/// Drives that came and went (bit 0 = A:), noted by the tray window on WM_DEVICECHANGE.
pub static DRIVES_IN: AtomicU32 = AtomicU32::new(0);
pub static DRIVES_OUT: AtomicU32 = AtomicU32::new(0);
/// Read the Windows notifications (off unless the user asked for it).
pub static NOTIFICATIONS: AtomicBool = AtomicBool::new(false);

pub fn start(stop: Arc<AtomicBool>) -> (Receiver<Alert>, Shared) {
    let (tx, rx) = std::sync::mpsc::channel();
    let shared: Shared = Default::default();
    let s = shared.clone();
    let _ = std::thread::Builder::new().name("system".into()).stack_size(512 << 10).spawn(move || unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        run(&stop, &tx, &s);
    });
    (rx, shared)
}

unsafe fn run(stop: &AtomicBool, tx: &Sender<Alert>, shared: &Shared) {
    let _ = SetThreadErrorMode(SEM_FAILCRITICALERRORS, None); // no "insert a disk" boxes
    let mut battery = BatteryRule::default();
    let mut audio = Audio::new();
    let mut privacy = Privacy::new();
    let mut network = Network::new();
    let mut drives = Drives::default();
    let mut downloads = Downloads::new();
    let mut notifs = Notifs::default();
    let mut last = Instant::now();
    // Windows settles for a while after a start or a wake-up: devices and network come back by themselves.
    let mut quiet = last + Duration::from_secs(8);
    while !stop.load(Ordering::Relaxed) {
        let mut handles = privacy.events();
        handles.extend(downloads.handle);
        if handles.is_empty() { std::thread::sleep(Duration::from_millis(500)); }
        else { let _ = WaitForMultipleObjects(&handles, false, 500); }
        let now = Instant::now();
        if now.duration_since(last) > Duration::from_secs(20) { quiet = now + Duration::from_secs(12); }
        last = now;
        let calm = now >= quiet;

        let power = read_power();
        if let Some(a) = power.and_then(|p| battery.update(p, now)) { let _ = tx.send(a); }
        let mut out = audio.poll(now);
        out.extend(network.poll(now));
        out.extend(drives.poll(now));
        if calm { for a in out { let _ = tx.send(a); } }
        for a in privacy.poll(now).into_iter().chain(downloads.poll()).chain(notifs.poll(now)) { let _ = tx.send(a); }

        let st = Status { battery: power, mic: privacy.mic.now.clone(), cam: privacy.cam.now.clone(), headset: audio.battery };
        let mut g = shared.lock().unwrap();
        if *g != st { *g = st; }
    }
}

fn wide(s: &[u16]) -> String { String::from_utf16_lossy(&s[..s.iter().position(|c| *c == 0).unwrap_or(s.len())]) }

fn read_power() -> Option<Power> {
    let mut s = SYSTEM_POWER_STATUS::default();
    unsafe { GetSystemPowerStatus(&mut s).ok()?; }
    // 128: no battery; 255: unknown
    if s.BatteryFlag & 128 != 0 || s.BatteryLifePercent > 100 { return None; }
    Some(Power { pct: s.BatteryLifePercent, ac: s.ACLineStatus == 1, charging: s.ACLineStatus == 1 && s.BatteryFlag & 8 != 0 })
}

// ---------------------------------------------------------------- sound output

const FRIENDLY_NAME: PROPERTYKEY = PROPERTYKEY { fmtid: GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0), pid: 14 };
const INTERFACE_NAME: PROPERTYKEY = PROPERTYKEY { fmtid: GUID::from_u128(0x026e516e_b814_414b_83cd_856d6fef4822), pid: 2 };
const FORM_FACTOR: PROPERTYKEY = PROPERTYKEY { fmtid: GUID::from_u128(0x1da5d803_d492_4edd_8c23_e0c0ffee7f0e), pid: 0 };
const CONTAINER: PROPERTYKEY = PROPERTYKEY { fmtid: GUID::from_u128(0x8c7ed206_3f8a_4827_b3ab_ae9e1faefc6c), pid: 2 };
const BT_BATTERY: DEVPROPKEY = DEVPROPKEY { fmtid: GUID::from_u128(0x104ea319_6ee2_4701_bd47_8ddbf425bbe5), pid: 2 };

struct Audio {
    en: Option<IMMDeviceEnumerator>,
    id: String,
    /// New device seen since then: it must stay a moment (Bluetooth switches profiles while it connects)
    seen: Option<(String, Instant)>,
    container: String,
    name: String,
    battery: Option<u8>,
    next_battery: Instant,
    /// The battery level comes a few seconds after the connection
    announced: Option<Instant>,
    low: bool,
}

impl Audio {
    fn new() -> Audio {
        let en = unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok() };
        let mut a = Audio { en, id: String::new(), seen: None, container: String::new(), name: String::new(), battery: None,
                            next_battery: Instant::now(), announced: None, low: true };
        if let Some((id, dev)) = a.default() { a.id = id; a.describe(&dev); }
        a
    }

    fn default(&self) -> Option<(String, IMMDevice)> {
        unsafe {
            let dev = self.en.as_ref()?.GetDefaultAudioEndpoint(eRender, eMultimedia).ok()?;
            let p = dev.GetId().ok()?;
            let id = p.to_string().unwrap_or_default();
            CoTaskMemFree(Some(p.0 as _));
            Some((id, dev))
        }
    }

    /// Reads the name and the physical device behind the output; returns its form factor.
    fn describe(&mut self, dev: &IMMDevice) -> u32 {
        unsafe {
            let Ok(ps) = dev.OpenPropertyStore(STGM_READ) else { return 0 };
            let s = |k: &PROPERTYKEY| ps.GetValue(k).map(|v| v.to_string()).unwrap_or_default();
            self.name = output_name(&s(&INTERFACE_NAME), &s(&FRIENDLY_NAME));
            self.container = s(&CONTAINER).to_uppercase();
            self.battery = None;
            self.next_battery = Instant::now();
            ps.GetValue(&FORM_FACTOR).ok().and_then(|v| u32::try_from(&v).ok()).unwrap_or(0)
        }
    }

    fn poll(&mut self, now: Instant) -> Vec<Alert> {
        let mut out = Vec::new();
        if let Some((id, dev)) = self.default() {
            if id == self.id { self.seen = None; }
            else if self.seen.as_ref().map_or(true, |s| s.0 != id) { self.seen = Some((id, now)); }
            else if self.seen.as_ref().map_or(false, |s| now.duration_since(s.1) >= Duration::from_millis(700)) {
                self.seen = None;
                self.id = id;
                let form = self.describe(&dev);
                self.battery = bluetooth_battery(&self.container);
                self.low = self.battery.map_or(true, |b| b <= 15);
                let sym = match form { 3 | 5 => Sym::Headphones, 9 => Sym::Screen, _ => Sym::Speaker };
                let trail = self.battery.map_or(Trail::None, Trail::Ring);
                out.push(Alert::new(Kind::Audio, "audio", sym, WHITE, self.name.clone()).trail(trail).open(Target::Uri("ms-settings:sound")));
                self.announced = self.battery.is_none().then_some(now);
                self.next_battery = now + Duration::from_secs(1);
            }
        }
        if now >= self.next_battery {
            let old = self.battery;
            self.battery = bluetooth_battery(&self.container);
            // A headset without level yet is asked again every second for a few seconds, then every minute.
            let fresh = self.announced.map_or(false, |t| now.duration_since(t) < Duration::from_secs(6));
            self.next_battery = now + Duration::from_secs(if fresh && self.battery.is_none() { 1 } else { 60 });
            if let (None, Some(b), true) = (old, self.battery, fresh) {
                self.low = b <= 15;
                let mut a = Alert::new(Kind::Audio, "audio", Sym::Headphones, WHITE, self.name.clone()).trail(Trail::Ring(b)).open(Target::Uri("ms-settings:sound"));
                a.update = true;
                out.push(a);
            }
            if let Some(b) = self.battery {
                if b <= 15 && !self.low {
                    self.low = true;
                    out.push(Alert::new(Kind::Audio, "headset-low", Sym::Headphones, RED, self.name.clone()).trail(Trail::Ring(b)).secs(4.0));
                } else if b >= 30 { self.low = false; }
            }
        }
        out
    }
}

/// "WH-1000XM4" rather than "Casque (2- WH-1000XM4 Stereo)".
fn output_name(interface: &str, friendly: &str) -> String {
    let n = if interface.trim().is_empty() { friendly } else { interface };
    let n = n.trim();
    // Windows numbers the devices plugged in several ports: "2- USB Audio"
    let n = match n.split_once("- ") { Some((d, rest)) if !d.is_empty() && d.chars().all(|c| c.is_ascii_digit()) => rest, _ => n };
    let n = n.trim_end_matches(" Stereo").trim_end_matches(" Hands-Free AG Audio").trim_end_matches(" Hands-Free");
    let n = n.replace("(R)", "").replace("(TM)", "").replace("  ", " ");
    if n.trim().is_empty() { "Sortie audio".into() } else { n.trim().to_string() }
}

/// Battery level Windows knows for the Bluetooth device in this container (the physical object).
fn bluetooth_battery(container: &str) -> Option<u8> {
    if container.len() < 30 || container.starts_with("{00000000-0000-0000-") { return None; }
    let flags = CM_GETIDLIST_FILTER_ENUMERATOR | CM_GETIDLIST_FILTER_PRESENT;
    for bus in [w!("BTHENUM"), w!("BTHLE"), w!("BTHLEDevice"), w!("BTHHFENUM")] {
        unsafe {
            let mut n = 0u32;
            if CM_Get_Device_ID_List_SizeW(&mut n, bus, flags) != CR_SUCCESS || n < 2 { continue; }
            let mut buf = vec![0u16; n as usize];
            if CM_Get_Device_ID_ListW(bus, &mut buf, flags) != CR_SUCCESS { continue; }
            for id in buf.split(|c| *c == 0).filter(|s| !s.is_empty()) {
                let id: Vec<u16> = id.iter().copied().chain([0]).collect();
                let mut node = 0u32;
                if CM_Locate_DevNodeW(&mut node, PCWSTR(id.as_ptr()), CM_LOCATE_DEVNODE_NORMAL) != CR_SUCCESS { continue; }
                let mut level = [0u8; 4];
                if !dev_prop(node, &BT_BATTERY, &mut level) || level[0] > 100 { continue; }
                let mut g = GUID::zeroed();
                let bytes = std::slice::from_raw_parts_mut(&mut g as *mut GUID as *mut u8, 16);
                if dev_prop(node, &DEVPROPKEY { fmtid: CONTAINER.fmtid, pid: CONTAINER.pid }, bytes) && format!("{{{g:?}}}") == container { return Some(level[0]); }
            }
        }
    }
    None
}

unsafe fn dev_prop(node: u32, key: &DEVPROPKEY, out: &mut [u8]) -> bool {
    let (mut ty, mut n) = (DEVPROPTYPE(0), out.len() as u32);
    CM_Get_DevNode_PropertyW(node, key, &mut ty, Some(out.as_mut_ptr()), &mut n, 0) == CR_SUCCESS && n > 0
}

// ---------------------------------------------------------------- microphone and camera

/// One capability in the registry, where Windows notes who uses it and since when.
struct Usage { path: HSTRING, key: HKEY, event: HANDLE, raw: Vec<String>, now: Vec<String>, first: bool }

struct Privacy {
    mic: Usage,
    cam: Usage,
    /// Started just now: the camera and the microphone of a call are announced together
    fresh: Option<(Vec<String>, Vec<String>, Instant)>,
    said: HashMap<String, Instant>,
    names: HashMap<String, String>,
    next: Instant,
}

impl Usage {
    fn new(what: &str) -> Usage {
        let path = HSTRING::from(format!("Software\\Microsoft\\Windows\\CurrentVersion\\CapabilityAccessManager\\ConsentStore\\{what}"));
        let mut u = Usage { path, key: HKEY::default(), event: HANDLE::default(), raw: Vec::new(), now: Vec::new(), first: true };
        unsafe {
            let _ = RegOpenKeyExW(HKEY_CURRENT_USER, &u.path, 0, KEY_READ | KEY_NOTIFY, &mut u.key);
            u.event = CreateEventW(None, false, false, None).unwrap_or_default();
        }
        u.arm();
        u
    }
    fn arm(&self) {
        unsafe { let _ = RegNotifyChangeKeyValue(self.key, true, REG_NOTIFY_CHANGE_NAME | REG_NOTIFY_CHANGE_LAST_SET, self.event, true); }
    }
    /// Registry names of the apps using it now.
    fn users(&self) -> Vec<String> {
        let boot = unsafe { let f = GetSystemTimeAsFileTime(); (((f.dwHighDateTime as u64) << 32) | f.dwLowDateTime as u64).saturating_sub(GetTickCount64() * 10_000) };
        let mut out = Vec::new();
        for sub in ["", "NonPackaged"] {
            let mut k = HKEY::default();
            let p = if sub.is_empty() { self.path.clone() } else { HSTRING::from(format!("{}\\{sub}", self.path)) };
            unsafe {
                if RegOpenKeyExW(HKEY_CURRENT_USER, &p, 0, KEY_READ, &mut k).is_err() { continue; }
                for name in subkeys(k) {
                    if name == "NonPackaged" { continue; }
                    let s = HSTRING::from(&name);
                    // started, not stopped, and since the last start of Windows (a crash leaves old entries open)
                    let (Some(a), Some(b)) = (qword(k, &s, w!("LastUsedTimeStart")), qword(k, &s, w!("LastUsedTimeStop"))) else { continue };
                    if a > boot && b == 0 { out.push(name); }
                }
                let _ = RegCloseKey(k);
            }
        }
        out
    }
}

unsafe fn subkeys(k: HKEY) -> Vec<String> {
    let mut out = Vec::new();
    let mut buf = [0u16; 300];
    for i in 0.. {
        let mut n = buf.len() as u32;
        if RegEnumKeyExW(k, i, PWSTR(buf.as_mut_ptr()), &mut n, None, PWSTR::null(), None, None).is_err() { break; }
        out.push(String::from_utf16_lossy(&buf[..n as usize]));
    }
    out
}

unsafe fn qword(k: HKEY, sub: &HSTRING, name: PCWSTR) -> Option<u64> {
    let (mut v, mut n) = (0u64, 8u32);
    RegGetValueW(k, sub, name, RRF_RT_REG_QWORD, None, Some(&mut v as *mut u64 as _), Some(&mut n)).is_ok().then_some(v)
}

impl Privacy {
    fn new() -> Privacy {
        Privacy { mic: Usage::new("microphone"), cam: Usage::new("webcam"), fresh: None, said: HashMap::new(), names: HashMap::new(), next: Instant::now() }
    }
    fn events(&self) -> Vec<HANDLE> { [self.mic.event, self.cam.event].into_iter().filter(|h| !h.is_invalid()).collect() }

    fn poll(&mut self, now: Instant) -> Vec<Alert> {
        // The wait consumed the event, whichever it was: look again now, and every 5 s in case one was missed.
        // An app killed while it was using them never says it stopped, so the running processes are checked too.
        if now >= self.next || self.fresh.is_some() || self.changed() {
            self.next = now + Duration::from_secs(5);
            let running = crate::power::running_exes();
            let alive = |n: &String| match n.rsplit_once('#') { Some((_, exe)) => running.contains(&exe.to_lowercase()), None => true };
            let own = std::env::current_exe().ok().map(|p| p.to_string_lossy().replace('\\', "#")).unwrap_or_default();
            for mic in [true, false] {
                let u = if mic { &mut self.mic } else { &mut self.cam };
                u.arm();
                u.raw = u.users();
                let raw = u.raw.clone();
                let mut apps: Vec<String> = raw.iter().filter(|n| alive(n) && !n.eq_ignore_ascii_case(&own)).map(|n| self.names.entry(n.clone()).or_insert_with(|| app_name(n)).clone()).collect();
                apps.sort();
                apps.dedup();
                let u = if mic { &mut self.mic } else { &mut self.cam };
                let new: Vec<String> = apps.iter().filter(|a| !u.now.contains(a)).cloned().collect();
                let first = std::mem::take(&mut u.first);
                u.now = apps;
                if first || new.is_empty() { continue; }
                let f = self.fresh.get_or_insert((Vec::new(), Vec::new(), now));
                let l = if mic { &mut f.0 } else { &mut f.1 };
                for n in new { if !l.contains(&n) { l.push(n); } }
            }
        }
        let Some((mic, cam, t)) = &self.fresh else { return Vec::new() };
        if now.duration_since(*t) < Duration::from_millis(900) { return Vec::new(); }
        let (mic, cam) = (mic.clone(), cam.clone());
        self.fresh = None;
        let who = cam.first().or(mic.first()).cloned().unwrap_or_default();
        // Push-to-talk and voice detection start and stop all the time: once a minute per app is enough.
        self.said.retain(|_, t| now.duration_since(*t) < Duration::from_secs(60));
        if self.said.insert(format!("{who}{}", !cam.is_empty()), now).is_some() { return Vec::new(); }
        let (sym, tint, title, uri) = if cam.is_empty() { (Sym::Mic, ORANGE, "Micro utilisé", "ms-settings:privacy-microphone") }
            else if mic.is_empty() { (Sym::Camera, GREEN, "Caméra utilisée", "ms-settings:privacy-webcam") }
            else { (Sym::Camera, GREEN, "Caméra et micro utilisés", "ms-settings:privacy-webcam") };
        vec![Alert::new(Kind::Privacy, "privacy", sym, tint, title).sub(who).open(Target::Uri(uri))]
    }

    fn changed(&self) -> bool { self.mic.users() != self.mic.raw || self.cam.users() != self.cam.raw }
}

/// Name of the app behind a registry entry: "C:#Program Files#...#Discord.exe" or "MSTeams_8wekyb3d8bbwe".
fn app_name(entry: &str) -> String {
    if entry.contains('#') {
        let path = entry.replace('#', "\\");
        return file_description(&path).unwrap_or_else(|| Path::new(&path).file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default());
    }
    let shown = (|| {
        let pm = windows::Management::Deployment::PackageManager::new().ok()?;
        let it = pm.FindPackagesByUserSecurityIdPackageFamilyName(&HSTRING::new(), &HSTRING::from(entry)).ok()?;
        let n = it.First().ok()?.Current().ok()?.DisplayName().ok()?.to_string();
        (!n.is_empty() && !n.starts_with("ms-resource")).then_some(n)
    })();
    shown.unwrap_or_else(|| package_label(entry))
}

/// "Microsoft.WindowsCamera_8wekyb3d8bbwe" -> "Windows Camera"
fn package_label(family: &str) -> String {
    let name = family.split('_').next().unwrap_or(family);
    let name = name.rsplit('.').next().unwrap_or(name);
    let mut out = String::new();
    let mut prev = ' ';
    for c in name.chars() {
        if c.is_uppercase() && prev.is_lowercase() { out.push(' '); }
        out.push(c);
        prev = c;
    }
    out
}

/// "Discord" from the version information of Discord.exe.
fn file_description(path: &str) -> Option<String> {
    unsafe {
        let p = HSTRING::from(path);
        let n = GetFileVersionInfoSizeW(&p, None);
        if n == 0 { return None; }
        let mut buf = vec![0u8; n as usize];
        GetFileVersionInfoW(&p, 0, n, buf.as_mut_ptr() as _).ok()?;
        let query = |sub: &str| {
            let (mut v, mut len) = (std::ptr::null_mut(), 0u32);
            (VerQueryValueW(buf.as_ptr() as _, &HSTRING::from(sub), &mut v, &mut len).as_bool() && len > 0 && !v.is_null()).then_some((v, len as usize))
        };
        let (t, _) = query("\\VarFileInfo\\Translation")?;
        let t = std::slice::from_raw_parts(t as *const u16, 2);
        let (v, len) = query(&format!("\\StringFileInfo\\{:04x}{:04x}\\FileDescription", t[0], t[1]))?;
        let s = wide(std::slice::from_raw_parts(v as *const u16, len)).trim().to_string();
        (!s.is_empty() && s.chars().count() <= 40).then_some(s)
    }
}

// ---------------------------------------------------------------- network

struct Network { changed: Arc<AtomicBool>, online: bool, since: Option<Instant>, said: bool }

impl Network {
    fn new() -> Network {
        let changed = Arc::new(AtomicBool::new(false));
        let c = changed.clone();
        let _ = NetworkInformation::NetworkStatusChanged(&NetworkStatusChangedEventHandler::new(move |_| { c.store(true, Ordering::Relaxed); Ok(()) }));
        Network { changed, online: Self::read().is_some(), since: None, said: false }
    }

    /// Name of the connection when it reaches the Internet.
    fn read() -> Option<(String, bool)> {
        let p = NetworkInformation::GetInternetConnectionProfile().ok()?;
        if p.GetNetworkConnectivityLevel().ok()? != NetworkConnectivityLevel::InternetAccess { return None; }
        Some((p.ProfileName().map(|s| s.to_string()).unwrap_or_default(), p.IsWlanConnectionProfile().unwrap_or(false)))
    }

    fn poll(&mut self, now: Instant) -> Vec<Alert> {
        if !self.changed.swap(false, Ordering::Relaxed) && self.since.is_none() { return Vec::new(); }
        let net = Self::read();
        let settings = Target::Uri("ms-settings:network-status");
        match (self.online, net) {
            (true, None) => {
                // changing access point or waking up a VPN cuts the network for a second or two
                if now.duration_since(*self.since.get_or_insert(now)) < Duration::from_secs(4) { return Vec::new(); }
                (self.online, self.since, self.said) = (false, None, true);
                vec![Alert::new(Kind::Network, "network", Sym::NoNetwork, RED, "Pas de connexion").secs(3.0).open(settings)]
            }
            (false, Some((name, wlan))) => {
                (self.online, self.since) = (true, None);
                if !std::mem::take(&mut self.said) { return Vec::new(); }
                let trail = if wlan && !name.is_empty() { Trail::Text(name) } else { Trail::None };
                vec![Alert::new(Kind::Network, "network", Sym::Wifi, BLUE, "De nouveau en ligne").trail(trail).open(settings)]
            }
            _ => { self.since = None; Vec::new() }
        }
    }
}

// ---------------------------------------------------------------- drives

#[derive(Default)]
struct Drives { pending: Vec<(u8, Instant)>, names: HashMap<u8, String> }

impl Drives {
    fn poll(&mut self, now: Instant) -> Vec<Alert> {
        let mut out = Vec::new();
        let letters = |mask: u32| (0..26u8).filter(move |i| mask & (1 << i) != 0);
        for i in letters(DRIVES_IN.swap(0, Ordering::Relaxed)) { self.pending.push((i, now)); }
        for i in letters(DRIVES_OUT.swap(0, Ordering::Relaxed)) {
            self.pending.retain(|p| p.0 != i);
            // only those announced when they came
            if let Some(n) = self.names.remove(&i) { out.push(Alert::new(Kind::Drives, "drive", Sym::Eject, GREY, "Disque retiré").sub(n)); }
        }
        // The volume can be read a moment after it appears.
        let (ready, wait): (Vec<_>, Vec<_>) = self.pending.drain(..).partition(|p| now.duration_since(p.1) >= Duration::from_millis(800));
        self.pending = wait;
        for (i, _) in ready {
            let letter = (b'A' + i) as char;
            let root = format!("{letter}:\\");
            unsafe {
                if GetDriveTypeW(&HSTRING::from(&root)) == 4 { continue; } // network drive
                let mut label = [0u16; 64];
                let ok = GetVolumeInformationW(&HSTRING::from(&root), Some(&mut label), None, None, None, None).is_ok();
                let label = wide(&label);
                let name = if ok && !label.is_empty() { format!("{label} ({letter}:)") } else { format!("Lecteur {letter}:") };
                self.names.insert(i, name.clone());
                out.push(Alert::new(Kind::Drives, "drive", Sym::Drive, BLUE, name).sub("Cliquez pour ouvrir").secs(5.0).open(Target::Folder(root.into())));
            }
        }
        out
    }
}

// ---------------------------------------------------------------- downloads

struct Downloads { dir: PathBuf, handle: Option<HANDLE>, files: HashMap<String, u64>, again: bool }

fn is_partial(n: &str) -> bool {
    let n = n.to_lowercase();
    [".crdownload", ".part", ".partial", ".opdownload", ".download", ".tmp"].iter().any(|e| n.ends_with(e))
}

/// Files that finished downloading between two listings (name -> size) of the folder: a temporary file made way
/// for them, or Windows marked them as coming from the Internet.
fn finished(before: &HashMap<String, u64>, after: &HashMap<String, u64>, from_web: impl Fn(&str) -> bool) -> Vec<String> {
    let ended = before.keys().any(|n| is_partial(n) && !after.contains_key(n));
    let mut v: Vec<String> = after.iter()
        .filter(|(n, size)| !is_partial(n) && !n.eq_ignore_ascii_case("desktop.ini") && match before.get(*n) {
            None => **size > 0 && (ended || from_web(n)),
            Some(old) => *old == 0 && **size > 0 && (ended || from_web(n)), // Firefox reserves the final name with an empty file
        })
        .map(|(n, _)| n.clone()).collect();
    v.sort();
    v
}

impl Downloads {
    fn new() -> Downloads {
        unsafe {
            let dir = SHGetKnownFolderPath(&FOLDERID_Downloads, KF_FLAG_DEFAULT, None).map(|p| {
                let s = p.to_string().unwrap_or_default();
                CoTaskMemFree(Some(p.0 as _));
                PathBuf::from(s)
            }).unwrap_or_default();
            let handle = if dir.as_os_str().is_empty() { None } else {
                FindFirstChangeNotificationW(&HSTRING::from(dir.as_os_str()), false, FILE_NOTIFY_CHANGE_FILE_NAME).ok()
            };
            let files = if handle.is_some() { Self::list(&dir) } else { HashMap::new() };
            Downloads { dir, handle, files, again: false }
        }
    }

    fn list(dir: &Path) -> HashMap<String, u64> {
        std::fs::read_dir(dir).map(|d| d.flatten().filter_map(|e| {
            let m = e.metadata().ok()?;
            m.is_file().then(|| (e.file_name().to_string_lossy().to_string(), m.len()))
        }).collect()).unwrap_or_default()
    }

    fn poll(&mut self) -> Vec<Alert> {
        let Some(h) = self.handle else { return Vec::new() };
        unsafe {
            // Something appeared or was renamed: look now, once more half a second later (a file is created
            // empty, then written), and all along while a download is running.
            let event = WaitForSingleObject(h, 0) == WAIT_OBJECT_0;
            if event { let _ = FindNextChangeNotification(h); }
            if !event && !std::mem::take(&mut self.again) && !self.files.keys().any(|n| is_partial(n)) { return Vec::new(); }
            self.again |= event;
        }
        let now = Self::list(&self.dir);
        let new = finished(&self.files, &now, |n| std::fs::metadata(format!("{}:Zone.Identifier", self.dir.join(n).display())).is_ok());
        self.files = now;
        let (title, sub, target) = match new.as_slice() {
            [] => return Vec::new(),
            [n] => ("Téléchargement terminé".to_string(), n.clone(), Target::Reveal(self.dir.join(n))),
            l => (format!("{} téléchargements terminés", l.len()), l.join(", "), Target::Folder(self.dir.clone())),
        };
        vec![Alert::new(Kind::Downloads, "download", Sym::Download, BLUE, title).sub(sub).secs(4.5).open(target)]
    }
}

// ---------------------------------------------------------------- notifications

#[derive(Default)]
struct Notifs { seen: Option<HashSet<u32>>, next: Option<Instant>, refused: bool }

impl Notifs {
    fn poll(&mut self, now: Instant) -> Vec<Alert> {
        use windows::UI::Notifications::Management::*;
        use windows::UI::Notifications::*;
        if !NOTIFICATIONS.load(Ordering::Relaxed) { *self = Notifs::default(); return Vec::new(); }
        if self.refused || self.next.map_or(false, |t| now < t) { return Vec::new(); }
        self.next = Some(now + Duration::from_millis(1000));
        let read = || -> windows::core::Result<Vec<(u32, Alert)>> {
            let l = UserNotificationListener::Current()?;
            if l.GetAccessStatus()? != UserNotificationListenerAccessStatus::Allowed { return Err(E_ACCESSDENIED.into()); }
            let mut v = Vec::new();
            for n in l.GetNotificationsAsync(NotificationKinds::Toast)?.get()? {
                let id = n.Id()?;
                if self.seen.as_ref().map_or(true, |s| s.contains(&id)) { v.push((id, None)); continue; }
                let app = n.AppInfo().and_then(|a| a.DisplayInfo()).and_then(|d| d.DisplayName()).map(|s| s.to_string()).unwrap_or_default();
                let mut text = Vec::new();
                if let Ok(b) = n.Notification().and_then(|t| t.Visual()).and_then(|v| v.GetBinding(&KnownNotificationBindings::ToastGeneric()?)) {
                    for t in b.GetTextElements()? { text.push(t.Text()?.to_string().replace(['\r', '\n'], " ")); }
                }
                let title = text.first().cloned().filter(|t| !t.trim().is_empty()).unwrap_or(app.clone());
                let body = text.get(1).cloned().filter(|t| !t.trim().is_empty()).unwrap_or(app);
                v.push((id, Some(Alert::new(Kind::Notifications, "notification", Sym::Bell, BLUE, title).sub(body).secs(4.0))));
            }
            Ok(v.into_iter().map(|(id, a)| (id, a.unwrap_or_else(|| Alert::new(Kind::Notifications, "", Sym::Bell, BLUE, "")))).collect())
        };
        match read() {
            Ok(v) => {
                let first = self.seen.is_none();
                self.seen = Some(v.iter().map(|x| x.0).collect());
                let new: Vec<Alert> = v.into_iter().map(|x| x.1).filter(|a| !a.key.is_empty()).collect();
                // "Do not disturb" holds the banners back: so does the island
                if first || new.is_empty() || do_not_disturb() { Vec::new() } else { new }
            }
            Err(e) => {
                self.refused = true;
                crate::warn!("Notifications illisibles (Paramètres > Confidentialité > Notifications) : {e}");
                Vec::new()
            }
        }
    }
}

/// Windows has no official way to read "Do not disturb": its setting names the active profile. Unknown: no.
fn do_not_disturb() -> bool {
    unsafe {
        let base = "Software\\Microsoft\\Windows\\CurrentVersion\\CloudStore\\Store\\DefaultAccount\\Current";
        let mut k = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, &HSTRING::from(base), 0, KEY_READ, &mut k).is_err() { return false; }
        let name = subkeys(k).into_iter().find(|n| n.ends_with("windows.data.donotdisturb.quiethourssettings"));
        let mut buf = vec![0u8; 4096];
        let mut n = buf.len() as u32;
        let ok = name.map_or(false, |s| RegGetValueW(k, &HSTRING::from(format!("{s}\\windows.data.donotdisturb.quiethourssettings")), w!("Data"),
                                                     RRF_RT_REG_BINARY, None, Some(buf.as_mut_ptr() as _), Some(&mut n)).is_ok());
        let _ = RegCloseKey(k);
        ok && quiet_profile(&buf[..n as usize])
    }
}

fn quiet_profile(data: &[u8]) -> bool {
    ["PriorityOnly", "AlarmsOnly"].iter().any(|p| {
        let p: Vec<u8> = p.encode_utf16().flat_map(|c| c.to_le_bytes()).collect();
        data.windows(p.len()).any(|w| w == p)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(l: &[(&str, u64)]) -> HashMap<String, u64> { l.iter().map(|(n, s)| (n.to_string(), *s)).collect() }

    #[test]
    fn downloads() {
        let web = |_: &str| true;
        let local = |_: &str| false;
        // Chrome renames its temporary file; Firefox fills the name it reserved
        assert_eq!(finished(&dir(&[("a.txt", 1), ("Non confirmé 1.crdownload", 9)]), &dir(&[("a.txt", 1), ("jeu.zip", 9)]), local), ["jeu.zip"]);
        assert_eq!(finished(&dir(&[("jeu.zip", 0), ("x.part", 9)]), &dir(&[("jeu.zip", 9)]), local), ["jeu.zip"]);
        // cancelled, still running, copied by hand, small file seen only once it is there
        assert!(finished(&dir(&[("x.crdownload", 9)]), &dir(&[]), local).is_empty());
        assert!(finished(&dir(&[("x.crdownload", 1)]), &dir(&[("x.crdownload", 9)]), local).is_empty());
        assert!(finished(&dir(&[]), &dir(&[("copie.txt", 9)]), local).is_empty());
        assert_eq!(finished(&dir(&[]), &dir(&[("petit.pdf", 9)]), web), ["petit.pdf"]);
        assert!(finished(&dir(&[]), &dir(&[("reserve.zip", 0), ("y.part", 0)]), web).is_empty());
    }

    #[test]
    fn labels() {
        assert_eq!(output_name("2- USB Audio Device", ""), "USB Audio Device");
        assert_eq!(output_name("", "Haut-parleurs (Realtek(R) Audio)"), "Haut-parleurs (Realtek Audio)");
        assert_eq!(output_name("WH-1000XM4 Stereo", "x"), "WH-1000XM4");
        assert_eq!(output_name("WH-1000XM4", "x"), "WH-1000XM4");
        assert_eq!(package_label("Microsoft.WindowsCamera_8wekyb3d8bbwe"), "Windows Camera");
        let utf16 = |s: &str| s.encode_utf16().flat_map(|c| c.to_le_bytes()).collect::<Vec<u8>>();
        assert!(quiet_profile(&utf16("??Microsoft.QuietHoursProfile.PriorityOnly?")));
        assert!(!quiet_profile(&utf16("Microsoft.QuietHoursProfile.Unrestricted")));
    }
}
