//! Main loop, tray icon and menu, screens, watchdog.
use crate::audio::{self, AudioState};
use crate::activity::{duration_label, Alert, Kind, Sym, Target, Trail, WHITE};
use crate::island::{Action, Island};
use crate::config::{self, Config};
use crate::desktop::{self, Placement};
use crate::image::Palette;
use crate::lyrics;
use crate::media::{self, Cmd};
use crate::render::{EffectState, Gpu, LyricsFrame, Surface, EFFECTS};
use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_FILENAME, SND_LOOP, SND_NODEFAULT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_CAPITAL};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const SPEEDS: [(&str, f32); 3] = [("Lente", 0.5), ("Normale", 1.0), ("Rapide", 1.7)];
const ISLAND_POS: [(&str, &str); 4] = [("top", "En haut au centre"), ("top-left", "En haut à gauche"), ("top-right", "En haut à droite"), ("bottom", "En bas au centre")];
const INTENSITIES: [(&str, f32); 3] = [("Douce", 0.6), ("Normale", 1.0), ("Forte", 1.6)];
const WM_TRAY: u32 = WM_APP + 1;
/// Timers offered in the menu (minutes)
const TIMERS: [u32; 8] = [1, 3, 5, 10, 15, 25, 45, 60];
/// The timer rings for this long at most
const RING: Duration = Duration::from_secs(25);

// Events from the hidden window, handled by the main loop (never re-entrantly).
const EV_MENU: u32 = 1;
const EV_TASKBAR: u32 = 2;
const EV_DISPLAY: u32 = 4;
const EV_QUIT: u32 = 8;

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
    static EVENTS: Cell<u32> = const { Cell::new(0) };
    static TASKBAR_CREATED: Cell<u32> = const { Cell::new(0) };
}

struct Screen {
    place: Placement,
    surf: Surface,
    rect: RECT,
    fx: EffectState,
}

enum Change { Effect, Track(Option<Arc<Vec<u8>>>) }

/// Drives in a WM_DEVICECHANGE message (dbt.h: a volume that is not a network one).
unsafe fn volumes(lp: LPARAM) -> u32 {
    let p = lp.0 as *const u32; // size, type, reserved, unit mask, flags
    if p.is_null() || *p < 18 || *p.add(1) != 2 || *(p.add(4) as *const u16) & 2 != 0 { 0 } else { *p.add(3) }
}

struct App {
    cfg: Config,
    events_rx: std::sync::mpsc::Receiver<Alert>,
    status: crate::system::Shared,
    caps: bool,
    /// The alarm is playing until then
    ringing: Option<Instant>,
    gpu: Gpu,
    screens: Vec<Screen>,
    island: Island,
    link: crate::link::Link,
    menu_pending: bool,
    /// Test/showcase: fake lyrics (--demo-lyrics), and a window of this size instead of the screen (--size WxH).
    fake_lyrics: bool,
    frame_size: Option<(i32, i32)>,
    upd: crate::update::Shared,
    next_update_check: Instant,
    upd_notified: bool,
    power: crate::power::Source,
    /// Highest refresh rate of the screens (Hz)
    max_hz: u32,
    /// An app from power.pause_when is in front (or running): no wallpaper frames, island hidden.
    paused: bool,
    /// Last app seen in front that is not WallMusic or the shell (for "pause for this app").
    last_app: Option<String>,
    cfg_mtime: Option<std::time::SystemTime>,
    audio_rx: audio::Shared,
    astate: AudioState,
    media: media::Shared,
    cmd: Sender<Cmd>,
    lyr_slot: lyrics::Shared,
    art_slot: crate::artwork::Shared,
    /// HD cover of the current track, waiting for the track transition to end
    art: Option<Vec<u8>>,
    lyr: (u64, lyrics::Lines),
    lyr_due: Option<(Instant, u64)>,
    pal: Palette,
    pal_target: Palette,
    cover_pal: Option<Palette>,
    track_seen: u64,
    last_playing: Instant,
    pending: Option<Change>,
    tray: HWND,
    waiting_desktop: u32,
    rebuild_at: Option<Instant>,
    last: Instant,
    next_frame: Instant,
    next_card: Instant,
    next_watch: Instant,
    stop: Arc<AtomicBool>,
    quit: bool,
    monitors: Vec<RECT>,
    frames: u64,
    started: Instant,
}

unsafe extern "system" fn tray_proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let add = |e: u32| EVENTS.with(|c| c.set(c.get() | e));
    match msg {
        WM_TRAY => {
            let ev = (lp.0 & 0xffff) as u32;
            if ev == WM_RBUTTONUP || ev == WM_CONTEXTMENU || ev == WM_LBUTTONUP { add(EV_MENU); }
            LRESULT(0)
        }
        WM_DISPLAYCHANGE => { add(EV_DISPLAY); LRESULT(0) }
        WM_DEVICECHANGE => {
            match wp.0 {
                0x8000 => { crate::system::DRIVES_IN.fetch_or(volumes(lp), Ordering::Relaxed); }
                0x8004 => { crate::system::DRIVES_OUT.fetch_or(volumes(lp), Ordering::Relaxed); }
                _ => {}
            }
            LRESULT(1)
        }
        // While the tray menu is open its modal loop runs instead of ours: keep animating from a timer.
        WM_TIMER => { tick(); LRESULT(0) }
        WM_QUERYENDSESSION => LRESULT(1),
        WM_ENDSESSION => { if wp.0 != 0 { add(EV_QUIT); } LRESULT(0) }
        WM_CLOSE => { add(EV_QUIT); LRESULT(0) }
        _ if msg != 0 && msg == TASKBAR_CREATED.with(|c| c.get()) => { add(EV_TASKBAR); LRESULT(0) }
        _ => DefWindowProcW(h, msg, wp, lp),
    }
}

/// One step of the main loop from a timer, while a modal loop (menu, dialog, window move) runs instead of ours.
pub fn tick() {
    APP.with(|a| if let Ok(mut g) = a.try_borrow_mut() { if let Some(app) = g.as_mut() { app.step(); } });
}

/// Something happened that the island shows: don't wait for its next tick.
pub fn wake_island() {
    APP.with(|a| if let Ok(mut g) = a.try_borrow_mut() { if let Some(app) = g.as_mut() { app.next_card = Instant::now(); } });
}

/// Mouse messages of the island window (called from its window procedure).
pub fn island_event(msg: u32, wp: WPARAM, lp: LPARAM) -> bool {
    APP.with(|a| {
        let Ok(mut g) = a.try_borrow_mut() else { return false };
        let Some(app) = g.as_mut() else { return false };
        let handled = app.island.mouse(msg, wp, lp);
        for act in app.island.take_actions() { app.island_action(act); }
        if handled { app.next_card = Instant::now(); } // immediate visual feedback
        handled
    })
}

/// The icon embedded in the exe (assets/wallmusic.ico, see build.rs), at the small-icon size.
fn app_icon() -> HICON {
    unsafe {
        let inst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
        let (cx, cy) = (GetSystemMetrics(SM_CXSMICON), GetSystemMetrics(SM_CYSMICON));
        LoadImageW(inst, PCWSTR(1 as _), IMAGE_ICON, cx, cy, LR_DEFAULTCOLOR).map(|h| HICON(h.0)).unwrap_or_else(|_| make_icon())
    }
}

fn make_icon() -> HICON {
    // Cyan disc with three white bars, 4x4 supersampled.
    const S: i32 = 32;
    let mut px = vec![0u32; (S * S) as usize];
    for y in 0..S {
        for x in 0..S {
            let (mut a_disc, mut a_bar) = (0u32, 0u32);
            for sy in 0..4 {
                for sx in 0..4 {
                    let (fx, fy) = (x as f32 + (sx as f32 + 0.5) / 4.0, y as f32 + (sy as f32 + 0.5) / 4.0);
                    let inside = (fx - 16.0).powi(2) + (fy - 16.0).powi(2) <= 14.0 * 14.0;
                    if !inside { continue; }
                    a_disc += 1;
                    for (i, hgt) in [8.0f32, 16.0, 11.0].iter().enumerate() {
                        let bx = 8.0 + i as f32 * 6.0;
                        if fx >= bx && fx < bx + 4.0 && (fy - 16.0).abs() < hgt / 2.0 { a_bar += 1; }
                    }
                }
            }
            let a = a_disc * 255 / 16;
            let wb = a_bar * 255 / 16; // white share (premultiplied)
            let mix = |c: u32| (c * (a - wb.min(a)) / 255 + wb).min(255);
            let (r, g, b) = (mix(0), mix(220), mix(255));
            px[(y * S + x) as usize] = (a << 24) | (r * a / 255) << 16 | (g * a / 255) << 8 | (b * a / 255);
        }
    }
    unsafe {
        let color = CreateBitmap(S, S, 1, 32, Some(px.as_ptr() as _));
        let mask = CreateBitmap(S, S, 1, 1, None);
        let info = ICONINFO { fIcon: TRUE, xHotspot: 0, yHotspot: 0, hbmMask: mask, hbmColor: color };
        let icon = CreateIconIndirect(&info).unwrap_or_default();
        let _ = DeleteObject(color);
        let _ = DeleteObject(mask);
        icon
    }
}

fn tray_data(hwnd: HWND) -> NOTIFYICONDATAW {
    let mut nid = NOTIFYICONDATAW { cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32, hWnd: hwnd, uID: 1,
        uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP, uCallbackMessage: WM_TRAY, ..Default::default() };
    let tip: Vec<u16> = "WallMusic".encode_utf16().collect();
    nid.szTip[..tip.len()].copy_from_slice(&tip);
    nid
}

/// Windows notification from the tray icon.
fn tray_balloon(hwnd: HWND, title: &str, text: &str) {
    let mut nid = tray_data(hwnd);
    nid.uFlags = NIF_INFO;
    nid.dwInfoFlags = NIIF_INFO;
    let t: Vec<u16> = title.encode_utf16().take(63).collect();
    nid.szInfoTitle[..t.len()].copy_from_slice(&t);
    let m: Vec<u16> = text.encode_utf16().take(255).collect();
    nid.szInfo[..m.len()].copy_from_slice(&m);
    unsafe { let _ = Shell_NotifyIconW(NIM_MODIFY, &nid); }
}

fn add_tray(hwnd: HWND, icon: HICON) {
    let mut nid = tray_data(hwnd);
    nid.hIcon = icon;
    unsafe { let _ = Shell_NotifyIconW(NIM_ADD, &nid); }
}

fn open(path: &std::path::Path, with: Option<&str>) {
    unsafe {
        let p = HSTRING::from(path.as_os_str());
        match with {
            Some(exe) => ShellExecuteW(None, w!("open"), &HSTRING::from(exe), &p, PCWSTR::null(), SW_SHOWNORMAL),
            None => ShellExecuteW(None, w!("open"), &p, PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL),
        };
    }
}

/// What a click on an alert opens.
fn open_target(t: &Target) {
    match t {
        Target::Folder(p) => open(p, None),
        Target::Uri(u) => open(std::path::Path::new(u), None),
        // selected in its folder; a path cannot contain quotes
        Target::Reveal(p) => unsafe {
            let args = HSTRING::from(format!("/select,\"{}\"", p.display()));
            ShellExecuteW(None, w!("open"), w!("explorer.exe"), &args, PCWSTR::null(), SW_SHOWNORMAL);
        },
    }
}

/// The events of the island and their switches, in the order of the menu.
fn event_list(e: &mut config::Events) -> [(&'static str, &mut bool); 8] {
    [("Batterie et chargeur", &mut e.battery), ("Casque et sortie audio", &mut e.audio), ("Micro et caméra utilisés", &mut e.privacy),
     ("Connexion Internet", &mut e.network), ("Clés USB et disques", &mut e.drives), ("Téléchargements terminés", &mut e.downloads),
     ("Verrouillage majuscules", &mut e.caps_lock), ("Notifications de Windows", &mut e.notifications)]
}

impl App {
    fn effect(&self) -> String {
        let k = self.cfg.effect_key();
        if EFFECTS.iter().any(|(e, _)| *e == k) { k.to_string() } else { "ribbon".into() }
    }

    fn create_screens(&mut self) {
        let desktop_mode = self.cfg.general.wallpaper_mode != "window";
        self.monitors = desktop::monitors();
        let mut rects = self.monitors.clone();
        if let (Some((w, h)), Some(m)) = (self.frame_size, rects.first().copied()) {
            // showcase: one window of the given size, centred at the top of the first monitor
            let (w, h) = (w.min(m.right - m.left), h.min(m.bottom - m.top));
            let left = (m.left + m.right) / 2 - w / 2;
            rects = vec![RECT { left, top: m.top, right: left + w, bottom: m.top + h }];
        }
        for rect in rects {
            let Some(place) = desktop::create_wallpaper_window(rect, desktop_mode) else { continue };
            let (w, h) = ((rect.right - rect.left) as u32, (rect.bottom - rect.top) as u32);
            let scale = self.cfg.render_scale(w as i32, h as i32);
            match self.gpu.create_surface(place.render, w, h, scale) {
                Ok(surf) => {
                    crate::info!("Écran {}x{} rendu en {}x{}", w, h, surf.w, surf.h);
                    self.screens.push(Screen { place, surf, rect, fx: EffectState::default() });
                }
                Err(e) => { crate::warn!("Swap chain : {e}"); desktop::destroy(&place); }
            }
        }
    }

    fn destroy_screens(&mut self) {
        for s in self.screens.drain(..) {
            drop(s.surf);
            desktop::destroy(&s.place);
        }
    }

    fn embedded(&self) -> bool { self.screens.iter().any(|s| s.place.host.is_some()) }

    fn island_action(&mut self, act: Action) {
        match act {
            Action::Prev => { let _ = self.cmd.send(Cmd::Prev); }
            Action::Next => { let _ = self.cmd.send(Cmd::Next); }
            Action::PlayPause => { let _ = self.cmd.send(Cmd::PlayPause); }
            // index 0 is the track playing now: the list in the island starts at 1
            Action::Search(i) => if let Some(e) = self.island.history.get(i) { crate::history::open_search(e); },
            Action::Seek(f) => {
                let mut m = self.media.lock().unwrap();
                let pos = f as f64 * m.dur;
                m.pos = pos;
                m.at = Some(Instant::now());
                let _ = self.cmd.send(Cmd::Seek(pos));
            }
            Action::Menu => self.menu_pending = true,
            Action::Open(t) => open_target(&t),
            Action::Silence => self.ring(false),
            Action::TimerDone => {
                crate::info!("Minuteur terminé");
                let late = self.island.timer().and_then(|t| t.done).map_or(0.0, |d| crate::activity::unix() - d);
                // it ended while the PC slept: no alarm long after the fact
                self.ring(self.cfg.island.timer_sound && late < 60.0);
                if !self.island.enabled {
                    let d = self.island.timer().map_or(String::new(), |t| duration_label(t.total));
                    tray_balloon(self.tray, "Minuteur terminé", &format!("Minuteur de {d}"));
                }
            }
        }
    }

    /// Alarm of the timer (a sound of Windows), or silence.
    fn ring(&mut self, on: bool) {
        if !on && self.ringing.is_none() { return; }
        self.ringing = on.then(|| Instant::now() + RING);
        unsafe {
            if on {
                let win = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into());
                let _ = PlaySoundW(&HSTRING::from(format!("{win}\\Media\\Alarm01.wav")), None, SND_FILENAME | SND_ASYNC | SND_LOOP | SND_NODEFAULT);
            } else { let _ = PlaySoundW(PCWSTR::null(), None, SND_ASYNC); }
        }
    }

    /// What Windows is doing (system.rs), filtered by the settings, to the island.
    fn system_events(&mut self) {
        let e = self.cfg.island.events.clone();
        crate::system::NOTIFICATIONS.store(e.notifications && self.cfg.card.visible, Ordering::Relaxed);
        while let Ok(a) = self.events_rx.try_recv() {
            let on = match a.kind {
                Kind::Battery => e.battery, Kind::Audio => e.audio, Kind::Privacy => e.privacy, Kind::Network => e.network,
                Kind::Drives => e.drives, Kind::Downloads => e.downloads, Kind::Caps => e.caps_lock, Kind::Notifications => e.notifications,
            };
            if on && self.island.demo.is_none() { self.island.notify(a); }
        }
        let caps = unsafe { GetKeyState(VK_CAPITAL.0 as i32) } & 1 != 0;
        if caps != self.caps {
            self.caps = caps;
            if e.caps_lock {
                let state = Trail::Text(if caps { "Activé" } else { "Désactivé" }.into());
                self.island.notify(Alert::new(Kind::Caps, "caps", Sym::Caps, if caps { WHITE } else { crate::activity::GREY }, "Verr. Maj").trail(state).secs(1.4));
            }
        }
        if self.ringing.map_or(false, |t| Instant::now() >= t) { self.ring(false); }
    }

    fn set_effect(&mut self, key: &str) {
        self.cfg.general.active_effect = key.to_string();
        self.save_cfg();
        // Compiled in the background; the crossfade starts when it is ready (no hitch).
        self.gpu.request_effect(key);
    }

    /// Snapshot the current frame, then apply the change after it (crossfade).
    fn begin_change(&mut self, c: Change) {
        if self.pending.is_some() { self.apply_change(); }
        for s in &mut self.screens { s.surf.want_snapshot = true; }
        self.pending = Some(c);
        self.next_frame = Instant::now();
    }

    /// Recomputes the target colours from the cover and the theme settings (they fade in).
    fn apply_theme(&mut self) {
        self.pal_target = crate::image::themed(self.cover_pal.as_ref(), &self.cfg.theme);
        self.island.set_palette(self.pal_target.accent);
    }

    fn apply_change(&mut self) {
        match self.pending.take() {
            Some(Change::Effect) => {
                self.gpu.swap_effect();
                for s in &mut self.screens { s.fx = EffectState::default(); }
            }
            Some(Change::Track(cover)) => {
                let pal = self.gpu.set_cover(cover.as_deref().map(|v| v.as_slice()));
                self.island.set_cover(cover.as_deref().map(|v| v.as_slice()));
                self.cover_pal = pal;
                self.apply_theme();
                // the new colours spread from the island: the picture under the old one has them at once
                if self.link.on() { self.pal = self.pal_target.clone(); }
            }
            None => {}
        }
    }

    fn build_menu(&self) -> HMENU {
        unsafe {
            let m = CreatePopupMenu().unwrap();
            let add = |menu: HMENU, id: usize, label: &str, checked: bool| {
                let flags = MF_STRING | if checked { MF_CHECKED } else { MF_UNCHECKED };
                let _ = AppendMenuW(menu, flags, id, &HSTRING::from(label));
            };
            add(m, 470, "Réglages…", false);
            let _ = SetMenuDefaultItem(m, 470, 0);
            let _ = AppendMenuW(m, MF_SEPARATOR, 0, PCWSTR::null());
            let sub = |label: &str| {
                let s = CreatePopupMenu().unwrap();
                let _ = AppendMenuW(m, MF_POPUP, s.0 as usize, &HSTRING::from(label));
                s
            };
            let eff = self.effect();
            let s = sub("Effet");
            for (i, (k, label)) in EFFECTS.iter().enumerate() { add(s, 100 + i, label, *k == eff); }
            let s = sub("Intensité");
            let cur = INTENSITIES.iter().map(|x| x.1).min_by(|a, b| (a - self.cfg.general.intensity).abs().partial_cmp(&(b - self.cfg.general.intensity).abs()).unwrap()).unwrap();
            for (i, (label, v)) in INTENSITIES.iter().enumerate() { add(s, 200 + i, label, *v == cur); }
            let s = sub("Vitesse");
            let cur = SPEEDS.iter().map(|x| x.1).min_by(|a, b| (a - self.cfg.general.speed).abs().partial_cmp(&(b - self.cfg.general.speed).abs()).unwrap()).unwrap();
            for (i, (label, v)) in SPEEDS.iter().enumerate() { add(s, 250 + i, label, *v == cur); }
            let s = sub("Images par seconde");
            for (i, n) in crate::power::fps_choices(self.max_hz).iter().enumerate() {
                let label = if *n == 0 { format!("Maximum de l'écran ({} Hz)", self.max_hz) } else { n.to_string() };
                add(s, 300 + i, &label, *n == self.cfg.general.fps);
            }
            let sep = || { let _ = AppendMenuW(m, MF_SEPARATOR, 0, PCWSTR::null()); };
            let s = sub("Couleurs");
            let th = &self.cfg.theme;
            add(s, 500, "Couleurs de la pochette", th.mode == "cover");
            let _ = AppendMenuW(s, MF_SEPARATOR, 0, PCWSTR::null());
            for (i, p) in crate::image::PRESETS.iter().enumerate() { add(s, 501 + i, p.1, th.mode == "preset" && th.preset == p.0); }
            if crate::image::parse_hex(&th.color).is_some() { add(s, 520, &format!("Couleur fixe ({})", th.color), th.mode == "fixed"); }
            sep();
            let s = sub("Minuteur");
            if let Some(t) = self.island.timer() {
                let left = if t.done.is_some() { "terminé".to_string() } else { t.text(crate::activity::unix()) };
                if t.done.is_none() { add(s, 630, &format!("{} ({left})", if t.is_paused() { "Reprendre" } else { "Mettre en pause" }), false); }
                add(s, 631, if t.done.is_some() { "Fermer" } else { "Annuler" }, false);
                let _ = AppendMenuW(s, MF_SEPARATOR, 0, PCWSTR::null());
            }
            for (i, m) in TIMERS.iter().enumerate() { add(s, 640 + i, &duration_label(*m as f64 * 60.0), false); }
            let _ = AppendMenuW(s, MF_SEPARATOR, 0, PCWSTR::null());
            add(s, 632, "Son à la fin", self.cfg.island.timer_sound);
            let s = sub("Encoche");
            add(s, 400, "Afficher l'encoche", self.cfg.card.visible);
            let _ = AppendMenuW(s, MF_SEPARATOR, 0, PCWSTR::null());
            for (i, (k, label)) in ISLAND_POS.iter().enumerate() { add(s, 600 + i, label, self.cfg.island.position == *k); }
            let _ = AppendMenuW(s, MF_SEPARATOR, 0, PCWSTR::null());
            let o = &self.cfg.island;
            add(s, 618, "Relier le fond d'écran à l'encoche", o.link > 0.0);
            add(s, 616, "Garder la pastille pendant la musique", o.compact);
            add(s, 610, "Paroles dans l'encoche", o.show_lyrics);
            add(s, 611, "Temps écoulé / restant", o.show_times);
            add(s, 612, "Réglage du volume", o.show_volume);
            add(s, 613, "Montrer chaque nouveau morceau", o.pop_on_track);
            add(s, 614, "Montrer les changements de volume", o.pop_on_volume);
            add(s, 617, "Masquer la fenêtre de volume de Windows", o.hide_windows_volume);
            add(s, 615, "Suivre l'écran de la souris", o.screen == "mouse");
            let s = sub("Événements de l'encoche");
            for (i, (label, on)) in event_list(&mut o.events.clone()).into_iter().enumerate() { add(s, 620 + i, label, *on); }
            sep();
            add(m, 410, "Paroles", self.cfg.lyrics.enabled);
            add(m, 411, "Paroles sur le fond d'écran", self.cfg.lyrics.on_wallpaper);
            sep();
            let label = match self.power {
                crate::power::Source::Mains => "Économie sur batterie".to_string(),
                crate::power::Source::Battery => format!("Économie sur batterie (active : {} i/s)", self.target_fps()),
                crate::power::Source::Saver => "Économie sur batterie (économiseur Windows : 15 i/s)".to_string(),
            };
            add(m, 450, &label, self.cfg.power.battery_saver);
            add(m, 452, "Mode OLED (noirs purs, anti-marquage)", self.cfg.general.oled);
            if let Some(app) = &self.last_app {
                let on = self.cfg.power.pause_when.iter().any(|e| e.eq_ignore_ascii_case(app));
                add(m, 451, &format!("Pause quand « {app} » est au premier plan"), on);
            }
            sep();
            if self.cfg.updates.enabled {
                let st = self.upd.lock().unwrap();
                match (&st.latest, st.busy) {
                    (Some(r), false) => add(m, 460, &format!("Installer la mise à jour {}", r.version), false),
                    (Some(_), true) => add(m, 0, "Téléchargement de la mise à jour…", false),
                    (None, true) => add(m, 0, "Recherche de mises à jour…", false),
                    (None, false) => add(m, 461, "Rechercher les mises à jour", false),
                }
            }
            add(m, 430, "Démarrer avec Windows", crate::autostart::is_enabled());
            add(m, 440, "Recharger la config", false);
            add(m, 441, "Éditer la config", false);
            add(m, 442, "Ouvrir le journal", false);
            sep();
            add(m, 499, "Quitter", false);
            m
        }
    }

    fn menu_command(&mut self, id: usize) {
        match id {
            100..=199 if id - 100 < EFFECTS.len() => self.set_effect(EFFECTS[id - 100].0),
            250..=259 if id - 250 < SPEEDS.len() => { self.cfg.general.speed = SPEEDS[id - 250].1; self.save_cfg(); }
            200..=249 if id - 200 < INTENSITIES.len() => { self.cfg.general.intensity = INTENSITIES[id - 200].1; self.save_cfg(); }
            300..=399 if id - 300 < crate::power::fps_choices(self.max_hz).len() => {
                self.cfg.general.fps = crate::power::fps_choices(self.max_hz)[id - 300];
                self.save_cfg();
            }
            452 => { self.cfg.general.oled = !self.cfg.general.oled; self.save_cfg(); }
            460 => { let r = self.upd.lock().unwrap().latest.clone(); if let Some(r) = r { crate::update::download(r, self.upd.clone()); } }
            461 => crate::update::check(crate::update::repo(&self.cfg), self.upd.clone()),
            450 => { self.cfg.power.battery_saver = !self.cfg.power.battery_saver; self.save_cfg(); }
            451 => if let Some(app) = self.last_app.clone() {
                let l = &mut self.cfg.power.pause_when;
                if let Some(i) = l.iter().position(|e| e.eq_ignore_ascii_case(&app)) { l.remove(i); } else { l.push(app); }
                self.save_cfg();
                self.check_power();
            },
            600..=609 if id - 600 < ISLAND_POS.len() => {
                self.cfg.island.position = ISLAND_POS[id - 600].0.into();
                self.save_cfg();
                self.island_opts();
            }
            620..=627 => {
                for (i, (_, on)) in event_list(&mut self.cfg.island.events).into_iter().enumerate() { if i == id - 620 { *on = !*on; } }
                self.save_cfg();
                self.island_opts();
            }
            630 => self.island.toggle_timer(),
            631 => self.island.cancel_timer(),
            632 => { self.cfg.island.timer_sound = !self.cfg.island.timer_sound; self.save_cfg(); }
            640..=649 if id - 640 < TIMERS.len() => self.island.start_timer(TIMERS[id - 640] as f64 * 60.0),
            610..=618 => {
                let o = &mut self.cfg.island;
                match id {
                    610 => o.show_lyrics = !o.show_lyrics,
                    611 => o.show_times = !o.show_times,
                    612 => o.show_volume = !o.show_volume,
                    613 => o.pop_on_track = !o.pop_on_track,
                    614 => o.pop_on_volume = !o.pop_on_volume,
                    616 => o.compact = !o.compact,
                    618 => o.link = if o.link > 0.0 { 0.0 } else { 1.0 },
                    617 => o.hide_windows_volume = !o.hide_windows_volume,
                    _ => o.screen = if o.screen == "mouse" { "primary".into() } else { "mouse".into() },
                }
                self.save_cfg();
                self.island_opts();
            }
            500 => { self.cfg.theme.mode = "cover".into(); self.save_cfg(); self.apply_theme(); }
            501..=519 if id - 501 < crate::image::PRESETS.len() => {
                self.cfg.theme.mode = "preset".into();
                self.cfg.theme.preset = crate::image::PRESETS[id - 501].0.into();
                self.save_cfg();
                self.apply_theme();
            }
            520 => { self.cfg.theme.mode = "fixed".into(); self.save_cfg(); self.apply_theme(); }
            400 => { self.cfg.card.visible = !self.cfg.card.visible; self.save_cfg(); }
            410 => {
                self.cfg.lyrics.enabled = !self.cfg.lyrics.enabled;
                self.save_cfg();
                self.lyr = (0, Vec::new());
                if self.cfg.lyrics.enabled { self.lyr_due = Some((Instant::now(), self.track_seen)); }
            }
            411 => { self.cfg.lyrics.on_wallpaper = !self.cfg.lyrics.on_wallpaper; self.save_cfg(); }
            430 => crate::autostart::set_enabled(!crate::autostart::is_enabled()),
            440 => self.reload(),
            470 => crate::settings::open(&self.cfg, app_icon(), self.max_hz),
            441 => open(&config::path(), Some("notepad.exe")),
            442 => open(&config::exe_dir().join("wallmusic.log"), None),
            499 => self.quit = true,
            _ => {}
        }
    }

    fn save_cfg(&mut self) {
        self.cfg.save();
        self.cfg_mtime = Config::mtime();
        crate::settings::sync(&self.cfg);
    }

    fn reload(&mut self) {
        let old = std::mem::replace(&mut self.cfg, Config::load());
        self.cfg_changed(&old);
        crate::settings::sync(&self.cfg);
        crate::info!("Configuration rechargée");
    }

    /// Settings window edit: apply and save it.
    fn apply_cfg(&mut self, new: Config) {
        let old = std::mem::replace(&mut self.cfg, new);
        self.cfg.save();
        self.cfg_mtime = Config::mtime();
        self.cfg_changed(&old);
    }

    /// Applies what differs from the previous config.
    fn cfg_changed(&mut self, old: &Config) {
        self.apply_theme();
        if self.cfg.island != old.island || self.cfg.text != old.text { self.island_opts(); }
        if self.cfg.general.wallpaper_mode != old.general.wallpaper_mode || self.cfg.general.render_scale != old.general.render_scale {
            crate::info!("Recréation du fond animé (mode ou résolution changés)");
            self.destroy_screens();
            self.rebuild_at = Some(Instant::now() + Duration::from_millis(500));
        }
        if self.cfg.lyrics.enabled && !old.lyrics.enabled { self.lyr_due = Some((Instant::now(), self.track_seen)); }
        if !self.cfg.lyrics.enabled && old.lyrics.enabled { self.lyr = (0, Vec::new()); }
        let eff = self.effect();
        self.gpu.request_effect(&eff);
    }

    /// Applies the island's settings; what it is showing goes on.
    fn island_opts(&mut self) { if !self.island.set_opts(&self.cfg) { self.rebuild_island(); } }

    /// The island's size or the screen's DPI changed: rebuild it with the current track.
    fn rebuild_island(&mut self) {
        match Island::new(&self.cfg) {
            Ok(mut isl) => {
                let snap = self.media.lock().unwrap().clone();
                if snap.has_session { (isl.title, isl.artist) = (snap.title.clone(), snap.artist.clone()); }
                isl.set_cover(snap.cover.as_deref().map(|v| v.as_slice()));
                isl.set_palette(self.pal_target.accent);
                isl.adopt(&mut self.island);
                self.island = isl;
            }
            Err(e) => crate::warn!("Encoche : {e}"),
        }
    }

    /// Power source and "pause for these apps", every 2 s.
    fn check_power(&mut self) {
        let src = crate::power::source();
        if src != self.power { crate::info!("Alimentation : {src:?}"); self.power = src; }
        let fg = crate::power::foreground_exe();
        if let Some(e) = &fg {
            if !matches!(e.as_str(), "wallmusic.exe" | "explorer.exe" | "searchhost.exe" | "shellexperiencehost.exe" | "startmenuexperiencehost.exe") {
                self.last_app = Some(e.clone());
            }
        }
        let list: Vec<String> = self.cfg.power.pause_when.iter().map(|s| s.trim().to_lowercase()).filter(|s| !s.is_empty()).collect();
        let paused = !list.is_empty() && if self.cfg.power.pause_mode == "running" {
            let run = crate::power::running_exes();
            list.iter().any(|e| run.contains(e))
        } else {
            fg.map_or(false, |e| list.contains(&e))
        };
        if paused != self.paused {
            self.paused = paused;
            crate::info!("{}", if paused { "Pause : une application de power.pause_when est active" } else { "Reprise du fond animé" });
        }
    }

    /// Frame rate after the power settings.
    fn target_fps(&self) -> f32 {
        // 0 = the screen's refresh rate; never above it (frames it cannot show)
        let hz = self.max_hz.max(30);
        let fps = if self.cfg.general.fps == 0 { hz } else { self.cfg.general.fps.clamp(5, hz) } as f32;
        if !self.cfg.power.battery_saver { return fps; }
        match self.power {
            crate::power::Source::Mains => fps,
            crate::power::Source::Battery => fps.min(self.cfg.power.battery_fps.clamp(5, 240) as f32),
            crate::power::Source::Saver => fps.min(15.0),
        }
    }

    /// Update check once a day (first one 30 s after start), notification, install when downloaded.
    fn check_updates(&mut self) {
        if !self.cfg.updates.enabled { return; }
        let repo = crate::update::repo(&self.cfg);
        let now = Instant::now();
        if now >= self.next_update_check {
            self.next_update_check = now + Duration::from_secs(24 * 3600);
            crate::update::check(repo, self.upd.clone());
        }
        let (latest, downloaded) = { let s = self.upd.lock().unwrap(); (s.latest.clone(), s.downloaded.clone()) };
        if let Some(r) = latest {
            if !self.upd_notified {
                self.upd_notified = true;
                tray_balloon(self.tray, &format!("WallMusic {} est disponible", r.version), "Installez-la depuis le menu de l'icône WallMusic.");
            }
        }
        if let Some(path) = downloaded {
            self.upd.lock().unwrap().downloaded = None;
            if crate::update::install(&path) { self.quit = true; }
        }
    }

    fn watchdog(&mut self) {
        if self.island.watchdog() { self.rebuild_island(); }
        self.check_power();
        self.check_updates();
        // config.json edited by hand: apply it without restarting
        let m = Config::mtime();
        if m.is_some() && m != self.cfg_mtime {
            self.cfg_mtime = m;
            self.reload();
        }
        if self.waiting_desktop > 0 {
            if desktop::desktop_ready() {
                self.waiting_desktop += 1;
                if self.waiting_desktop >= 3 { // give Explorer ~4 s to finish starting
                    self.waiting_desktop = 0;
                    crate::info!("Bureau de retour, recréation du fond animé");
                    self.create_screens();
                }
            }
            return;
        }
        let lost = self.screens.iter().any(|s| !desktop::alive(&s.place) || match s.place.host {
            Some(desktop::Host::Raised(p, _)) => unsafe { !IsWindow(p).as_bool() },
            Some(desktop::Host::Classic(w)) => unsafe { !IsWindow(w).as_bool() },
            None => false,
        });
        if lost {
            crate::warn!("L'Explorateur Windows a redémarré");
            self.destroy_screens();
            self.waiting_desktop = 1;
            return;
        }
        for s in &self.screens {
            if desktop::keep_embedded(&s.place) { crate::info!("Fond animé remis derrière les icônes"); }
            if s.place.host.is_none() { desktop::push_to_bottom(s.place.render); }
        }
        if desktop::monitors() != self.monitors { self.events(EV_DISPLAY); }
    }

    fn events(&mut self, ev: u32) {
        if ev & EV_QUIT != 0 { self.quit = true; }
        if ev & EV_TASKBAR != 0 {
            add_tray(self.tray, app_icon());
            if self.embedded() || self.waiting_desktop > 0 {
                // Explorer restarted: wait for the desktop before rebuilding.
                self.destroy_screens();
                self.waiting_desktop = 1;
            }
        }
        if ev & EV_DISPLAY != 0 { self.max_hz = crate::power::max_refresh(); }
        if ev & EV_DISPLAY != 0 && self.waiting_desktop == 0 {
            crate::info!("Recréation du fond animé (écrans modifiés)");
            self.destroy_screens();
            self.rebuild_at = Some(Instant::now() + Duration::from_millis(800));
        }
        if ev & EV_MENU != 0 { self.menu_pending = true; }
    }

    /// One iteration of the main loop. Returns how long to wait.
    fn step(&mut self) -> Duration {
        let ev = EVENTS.with(|c| c.replace(0));
        if ev != 0 { self.events(ev); }
        if let Some(c) = crate::settings::take_changed().or_else(crate::settings::take_closed) { self.apply_cfg(c); }
        let now = Instant::now();
        if self.rebuild_at.map_or(false, |t| now >= t) { self.rebuild_at = None; self.create_screens(); }
        let dt = now.duration_since(self.last).as_secs_f32().min(0.1);
        self.last = now;

        let a = *self.audio_rx.lock().unwrap();
        self.astate.tick(&a, dt);

        // media
        let snap = self.media.lock().unwrap().clone();
        if snap.playing { self.last_playing = now; }
        if snap.track_id != self.track_seen {
            self.track_seen = snap.track_id;
            if self.island.demo.is_none() {
                // no player: no track to show
                (self.island.title, self.island.artist) = if snap.has_session { (snap.title.clone(), snap.artist.clone()) } else { Default::default() };
                self.island.peek_track();
            }
            if snap.has_session && !snap.title.is_empty() && snap.title != "En attente" {
                crate::history::add(&mut self.island.history, crate::history::Entry {
                    title: snap.title.clone(), artist: snap.artist.clone(), app: snap.app.clone(), at: crate::history::now() });
            }
            self.lyr = (snap.track_id, Vec::new());
            self.art = None;
            if self.cfg.general.hd_covers && snap.has_session && !snap.title.is_empty() && snap.title != "En attente" {
                crate::artwork::fetch(self.art_slot.clone(), snap.track_id, snap.title.clone(), snap.artist.clone());
            }
            if self.cfg.lyrics.enabled && !snap.title.is_empty() {
                self.lyr_due = Some((now + Duration::from_millis(1200), snap.track_id)); // let the duration arrive
            }
            self.begin_change(Change::Track(snap.cover.clone()));
        }
        if let Some((t, id)) = self.lyr_due {
            if now >= t {
                self.lyr_due = None;
                if id == self.track_seen { lyrics::fetch(self.lyr_slot.clone(), id, snap.title.clone(), snap.artist.clone(), snap.dur); }
            }
        }
        if let Some((id, bytes)) = self.art_slot.lock().unwrap().take() {
            if id == self.track_seen { self.art = Some(bytes); }
        }
        if self.pending.is_none() {
            if let Some(b) = self.art.take() {
                self.gpu.set_cover_hd(&b);
                self.island.set_cover(Some(&b));
            }
        }
        if let Some((id, lines)) = self.lyr_slot.lock().unwrap().take() {
            if id == self.track_seen { self.lyr = (id, lines); }
        }
        let mut pos = snap.position();
        if self.fake_lyrics {
            // Test lyrics: a new line every 2.2 s.
            const DEMO: [&str; 8] = ["Les lumières de la ville s'allument doucement", "Et la musique remplit la nuit",
                "On danse encore sous les néons", "", "Chaque battement nous rapproche un peu plus",
                "Laisse le rythme te porter jusqu'au matin, sans jamais t'arrêter", "Encore une fois", "Jusqu'au lever du jour"];
            if self.lyr.1.len() != DEMO.len() {
                self.lyr = (self.track_seen, DEMO.iter().enumerate().map(|(i, t)| (1.5 + 2.2 * i as f64, t.to_string())).collect());
            }
            pos = self.started.elapsed().as_secs_f64();
        }
        let cur: Option<(String, String, f64)> = if self.cfg.lyrics.enabled {
            lyrics::current(&self.lyr.1, pos).map(|(a, b, t)| (a.to_string(), b.to_string(), t))
        } else { None };

        // island (fast while it animates, slow at rest)
        if now >= self.next_card {
            self.system_events();
            let isl = &mut self.island;
            isl.enabled = self.cfg.card.visible && !self.paused;
            if isl.demo.is_none() {
                isl.playing = snap.playing;
                isl.session = snap.has_session;
                let st = self.status.lock().unwrap();
                if isl.status != *st { isl.status = st.clone(); }
            }
            isl.dur = snap.dur;
            isl.pos = snap.position();
            isl.lyric = cur.as_ref().map(|c| if c.0.is_empty() { "♪".to_string() } else { c.0.clone() }).unwrap_or_default();
            isl.bass = self.astate.bass_s;
            for i in 0..4 { isl.spectrum[i] = self.astate.spectrum[i * 4..i * 4 + 4].iter().sum::<f32>() / 4.0; }
            let wait = isl.tick();
            self.next_card = now + wait;
            for act in self.island.take_actions() { self.island_action(act); }
        }
        let was = self.link.moving();
        self.link.strength = if self.cfg.card.visible { self.cfg.island.link.clamp(0.0, 2.0) } else { 0.0 };
        let (moments, body) = (self.island.take_moments(), self.island.body());
        self.link.update(dt, moments, &body, self.island.ringing(), self.island.is_calm());
        if !was && self.link.moving() { self.next_frame = now; } // the wallpaper may be idling

        // A newly chosen effect finished compiling in the background: crossfade to it.
        if self.gpu.effect_ready() { self.begin_change(Change::Effect); }

        if now >= self.next_watch {
            self.next_watch = now + Duration::from_secs(2);
            self.watchdog();
        }

        // wallpaper frame
        if now >= self.next_frame {
            let fps = self.target_fps();
            let own: Vec<HWND> = std::iter::once(self.island.hwnd).collect();
            let idle = !snap.playing && !self.astate.active();
            let k = 1.0 - (-dt / 0.6).exp();
            self.pal.lerp(&self.pal_target, k);
            self.gpu.oled = self.cfg.general.oled;
            let key = self.gpu.current_effect();
            let (params, speed) = crate::render::effect_params(&self.cfg, &key);
            let show = self.cfg.lyrics.enabled && self.cfg.lyrics.on_wallpaper && self.lyr.0 == self.track_seen;
            let cur_idx = lyrics::index(&self.lyr.1, pos);
            let mut drawn = false;
            let fdt = 1.0 / fps;
            for s in self.screens.iter_mut().filter(|_| !self.paused) {
                if desktop::foreground_covers(&s.rect, &own) { continue; } // hidden: don't draw at all
                let aspect = s.surf.w as f32 / s.surf.h as f32;
                s.fx.playing = snap.playing;
                s.fx.update(&key, fdt.max(dt) * speed, &self.astate, aspect);
                if s.surf.trans > 0.0 { s.surf.trans = (s.surf.trans - fdt.max(dt) / if self.link.on() { 1.2 } else { 0.8 }).max(0.0); }
                let frame = show.then(|| LyricsFrame { id: self.lyr.0, lines: &self.lyr.1, cur: cur_idx,
                    family: &self.cfg.text.font_family_lyrics, size: self.cfg.text.wallpaper_lyrics_size });
                let link = self.link.frame(&s.rect, &body, s.surf.trans);
                self.gpu.render(&mut s.surf, &s.fx, &self.astate, self.cfg.general.intensity, &self.pal, params, frame, link, fdt.max(dt));
                drawn = true;
                self.frames += 1;
            }
            if self.pending.is_some() { self.apply_change(); }
            let rate = if !drawn { 4.0 } else if idle && !self.link.moving() { fps.min(20.0) } else { fps };
            self.next_frame += Duration::from_secs_f32(1.0 / rate);
            if self.next_frame < now { self.next_frame = now + Duration::from_secs_f32(0.5 / rate); }
        }

        let next = self.next_frame.min(self.next_card).min(self.next_watch);
        next.saturating_duration_since(Instant::now())
    }

    fn shutdown(&mut self) {
        crate::info!("Arrêt... ({:.1} images/s en moyenne)", self.frames as f32 / self.started.elapsed().as_secs_f32());
        self.stop.store(true, Ordering::Relaxed);
        self.ring(false);
        let embedded = self.embedded();
        self.destroy_screens();
        unsafe { let _ = Shell_NotifyIconW(NIM_DELETE, &tray_data(self.tray)); }
        if embedded { desktop::refresh_wallpaper(); }
    }
}

pub fn run() {
    unsafe {
        // Only one WallMusic at a time (same name as the Python version). Checked before opening the log.
        // Test options: --multi (ignore a running instance), --quit-after N (seconds).
        let args: Vec<String> = std::env::args().collect();
        let multi = args.iter().any(|a| a == "--multi");
        let quit_after = args.iter().position(|a| a == "--quit-after").and_then(|i| args.get(i + 1)).and_then(|v| v.parse::<u64>().ok());
        // Right after an update the previous version is still quitting: wait for it (up to 10 s).
        let updated = args.iter().any(|a| a == "--updated");
        let mut _mutex = CreateMutexW(None, false, w!("WallMusic_single_instance"));
        let mut tries = 0;
        while updated && GetLastError() == ERROR_ALREADY_EXISTS && tries < 50 {
            if let Ok(h) = _mutex { let _ = CloseHandle(h); }
            std::thread::sleep(Duration::from_millis(200));
            tries += 1;
            _mutex = CreateMutexW(None, false, w!("WallMusic_single_instance"));
        }
        if GetLastError() == ERROR_ALREADY_EXISTS && !multi { return; }
        crate::log::init(&config::exe_dir().join("wallmusic.log"));
        crate::info!("WallMusic {} démarré", env!("CARGO_PKG_VERSION"));
        crate::update::cleanup();
        let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED);

        let mut cfg = Config::load();
        cfg.save(); // writes the new settings (with their defaults) so they can be edited
        // --showcase: the wallpaper in a window in front of everything (with the real lyrics), for screenshots
        if args.iter().any(|a| a == "--demo-lyrics" || a == "--showcase") {
            desktop::DEMO.store(true, Ordering::Relaxed);
            cfg.general.wallpaper_mode = "window".into();
            cfg.lyrics.enabled = true;
            cfg.lyrics.on_wallpaper = true;
        }
        desktop::register_classes();
        let inst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
        let wc = WNDCLASSW { lpfnWndProc: Some(tray_proc), hInstance: inst, lpszClassName: w!("WallMusicTray"), ..Default::default() };
        RegisterClassW(&wc);
        // A hidden top-level window (not message-only) so it receives TaskbarCreated and WM_DISPLAYCHANGE broadcasts.
        let tray = CreateWindowExW(WS_EX_TOOLWINDOW, w!("WallMusicTray"), w!("WallMusic"), WS_POPUP, 0, 0, 0, 0, None, None, inst, None).unwrap();
        TASKBAR_CREATED.with(|c| c.set(RegisterWindowMessageW(w!("TaskbarCreated"))));
        add_tray(tray, app_icon());

        let gpu = match Gpu::new() {
            Ok(g) => g,
            Err(e) => {
                crate::warn!("Direct3D indisponible : {e}");
                MessageBoxW(None, &HSTRING::from(format!("WallMusic : Direct3D 11 indisponible ({e})")), w!("WallMusic"), MB_ICONERROR);
                return;
            }
        };
        let stop = Arc::new(AtomicBool::new(false));
        let audio_rx = audio::start(stop.clone());
        let (tx, rx) = media::sender_pair();
        let media = media::start(stop.clone(), rx);
        let (events_rx, status) = crate::system::start(stop.clone());
        let mut island = Island::new(&cfg).expect("island");
        if args.iter().any(|a| a == "--test-mouse") { crate::island::TEST_MOUSE.store(900 << 16, Ordering::Relaxed); }
        if let Some(i) = args.iter().position(|a| a == "--demo-island") { island.start_demo(args.get(i + 1).and_then(|v| v.parse().ok()).unwrap_or(0.0)); }

        let now = Instant::now();
        let mut app = App {
            cfg, events_rx, status, caps: GetKeyState(VK_CAPITAL.0 as i32) & 1 != 0, ringing: None, gpu, screens: Vec::new(), island, link: Default::default(), menu_pending: false, fake_lyrics: args.iter().any(|a| a == "--demo-lyrics"),
            frame_size: args.iter().position(|a| a == "--size").and_then(|i| args.get(i + 1))
                .and_then(|v| v.split_once('x')).and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?))), upd: Default::default(), next_update_check: now + Duration::from_secs(30), upd_notified: false, power: crate::power::source(), max_hz: crate::power::max_refresh(), paused: false, last_app: None, cfg_mtime: Config::mtime(), audio_rx, astate: AudioState::default(), media, cmd: tx,
            lyr_slot: Arc::new(Mutex::new(None)), art_slot: Arc::new(Mutex::new(None)), art: None, lyr: (0, Vec::new()), lyr_due: None,
            pal: Palette::default(), pal_target: Palette::default(), cover_pal: None, track_seen: 0, last_playing: now, pending: None,
            tray, waiting_desktop: 0, rebuild_at: None, last: now, next_frame: now, next_card: now,
            next_watch: now + Duration::from_secs(2), stop, quit: false, monitors: Vec::new(), frames: 0, started: now,
        };
        crate::info!("Rafraîchissement de l'écran : {} Hz, cible {} i/s", app.max_hz, app.target_fps());
        let eff = app.effect();
        app.gpu.set_effect(&eff);
        app.create_screens();
        if args.iter().any(|a| a == "--settings") { crate::settings::open(&app.cfg, app_icon(), app.max_hz); }
        APP.with(|a| *a.borrow_mut() = Some(app));

        // High-resolution waitable timer: steady 60 fps without raising the system timer resolution.
        let timer = CreateWaitableTimerExW(None, PCWSTR::null(), CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, 0x1F0003)
            .or_else(|_| CreateWaitableTimerExW(None, PCWSTR::null(), 0, 0x1F0003)).unwrap();
        let mut msg = MSG::default();
        'main: loop {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                if msg.message == WM_QUIT { break 'main; }
                if crate::settings::dialog_msg(&msg) { continue; }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            let (wait, quit) = APP.with(|a| {
                let mut g = a.borrow_mut();
                let app = g.as_mut().unwrap();
                let w = app.step();
                (w, app.quit)
            });
            if quit || quit_after.map_or(false, |s| now.elapsed().as_secs() >= s) { break; }
            // Tray menu: shown outside of the App borrow; a timer keeps the wallpaper animating meanwhile.
            let menu = APP.with(|a| {
                let mut g = a.borrow_mut();
                let app = g.as_mut().unwrap();
                std::mem::take(&mut app.menu_pending).then(|| (app.build_menu(), app.tray))
            });
            if let Some((m, tray)) = menu {
                SetTimer(tray, 1, 10, None);
                let mut pt = POINT::default();
                let _ = GetCursorPos(&mut pt);
                let _ = SetForegroundWindow(tray);
                let id = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY, pt.x, pt.y, 0, tray, None).0 as usize;
                let _ = KillTimer(tray, 1);
                let _ = PostMessageW(tray, WM_NULL, WPARAM(0), LPARAM(0));
                let _ = DestroyMenu(m);
                APP.with(|a| if let Some(app) = a.borrow_mut().as_mut() { app.menu_command(id); });
                continue;
            }
            if wait > Duration::from_micros(200) {
                let due = -((wait.as_nanos() / 100) as i64);
                let _ = SetWaitableTimer(timer, &due, 0, None, None, false);
                MsgWaitForMultipleObjects(Some(&[timer]), false, INFINITE, QS_ALLINPUT);
            }
        }
        APP.with(|a| {
            if let Some(mut app) = a.borrow_mut().take() { app.shutdown(); }
        });
        let _ = CloseHandle(timer);
        let _ = DestroyWindow(tray);
    }
}
