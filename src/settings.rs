//! Settings window. Native Windows controls; every change is applied at once (the wallpaper itself is
//! the preview) and saved to config.json. It never touches the App directly: the main loop picks the
//! edited config up with `take_changed` and pushes its own changes here with `sync`.
use crate::config::Config;
use crate::render::{EFFECTS, EFFECT_PARAMS};
use std::cell::RefCell;
use std::time::{Duration, Instant};
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::Dialogs::*;
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::WindowsAndMessaging::*;

// Control ids
const ID_EFFECT: i32 = 10;
const ID_INTENSITY: i32 = 11;
const ID_SPEED: i32 = 12;
const ID_FPS: i32 = 13;
const ID_FX: i32 = 20; // 20..23 sliders, 30..33 their labels
const ID_FX_LABEL: i32 = 30;
const ID_THEME: i32 = 40;
const ID_PICK: i32 = 41;
const ID_SAT: i32 = 42;
const ID_BRI: i32 = 43;
const ID_ISL_SHOW: i32 = 50;
const ID_ISL_POS: i32 = 51;
const ID_ISL_SCALE: i32 = 52;
const ID_ISL_OPACITY: i32 = 53;
const ID_ISL_LINK: i32 = 55;
const ID_ISL_CHECKS: i32 = 90; // 90..97
const ID_LYR: i32 = 60;
const ID_LYR_WALL: i32 = 61;
const ID_LYR_SIZE: i32 = 62;
const ID_AUTOSTART: i32 = 70;
const ID_BATTERY: i32 = 71;
const ID_HD: i32 = 72;
const ID_UPDATES: i32 = 73;
const ID_OLED: i32 = 76;
const ID_EVENTS: i32 = 80; // 80..88
const ID_OPEN_CFG: i32 = 74;
const ID_CLOSE: i32 = 75;
const FX_ROWS: usize = 3;

// Raw control messages (comctl32 trackbar, combo box, button)
const TBM_GETPOS: u32 = WM_USER;
const TBM_SETPOS: u32 = WM_USER + 5;
const TBM_SETRANGE: u32 = WM_USER + 6;
const CB_ADDSTRING: u32 = 0x0143;
const CB_GETCURSEL: u32 = 0x0147;
const CB_SETCURSEL: u32 = 0x014E;
const CBN_SELCHANGE: u32 = 1;
const BM_GETCHECK: u32 = 0x00F0;
const BM_SETCHECK: u32 = 0x00F1;

const POSITIONS: [(&str, &str); 4] = [("top", "En haut au centre"), ("top-left", "En haut à gauche"), ("top-right", "En haut à droite"), ("bottom", "En bas au centre")];
const ISLAND_CHECKS: [&str; 8] = ["Paroles dans l'encoche", "Temps écoulé / restant", "Réglage du volume",
                                  "Montrer chaque nouveau morceau", "Montrer les changements de volume", "Suivre l'écran de la souris",
                                  "Garder la pastille pendant la musique", "Masquer la fenêtre de volume de Windows"];
const EVENT_CHECKS: [&str; 9] = ["Batterie et chargeur", "Casque et sortie audio", "Micro et caméra utilisés", "Connexion Internet",
                                 "Clés USB et disques", "Téléchargements terminés", "Verrouillage majuscules",
                                 "Notifications de Windows (texte affiché)", "Son à la fin du minuteur"];

/// Slider ranges: (id, min, max)
const RANGES: [(i32, f32, f32); 8] = [
    (ID_INTENSITY, 0.3, 2.0), (ID_SPEED, 0.3, 2.0), (ID_SAT, 0.0, 2.0), (ID_BRI, 0.5, 1.5),
    (ID_ISL_SCALE, 0.7, 1.5), (ID_ISL_OPACITY, 0.3, 1.0), (ID_LYR_SIZE, 24.0, 80.0), (ID_ISL_LINK, 0.0, 2.0),
];

fn param_label(name: &str) -> &'static str {
    match name {
        "count" => "Nombre", "amplitude" => "Amplitude", "width" => "Largeur", "size" => "Taille", "glow" => "Lueur",
        "zoom" => "Zoom", "vignette" => "Vignette", "density" => "Densité", "bands" => "Bandes", "brightness" => "Luminosité",
        "swirl" => "Tourbillon", "sheen" => "Reflets", "thickness" => "Épaisseur", "height" => "Hauteur",
        _ => "Réglage",
    }
}

struct State {
    hwnd: HWND,
    cfg: Config,
    changed: Option<Instant>,
    /// Controls are being filled from the config: ignore their notifications
    updating: bool,
    font: HFONT,
    /// Parameters shown in the "Réglages de l'effet" rows: (name, min, max)
    fx: Vec<(String, f32, f32)>,
    /// Frame-rate choices for this screen (0 = its maximum)
    fps: Vec<u32>,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

unsafe fn item(h: HWND, id: i32) -> HWND { GetDlgItem(h, id).unwrap_or_default() }
unsafe fn send(h: HWND, msg: u32, wp: usize, lp: isize) -> isize { SendMessageW(h, msg, WPARAM(wp), LPARAM(lp)).0 }

fn to_pos(v: f32, lo: f32, hi: f32) -> isize { (((v - lo) / (hi - lo)).clamp(0.0, 1.0) * 100.0).round() as isize }
fn from_pos(p: isize, lo: f32, hi: f32) -> f32 { lo + (hi - lo) * p as f32 / 100.0 }

/// Opens the window, or brings it to the front.
pub fn open(cfg: &Config, icon: HICON, max_hz: u32) {
    let existing = STATE.with(|s| s.borrow().as_ref().map(|st| st.hwnd));
    if let Some(h) = existing {
        unsafe { let _ = ShowWindow(h, SW_RESTORE); let _ = SetForegroundWindow(h); }
        return;
    }
    unsafe {
        let _ = InitCommonControlsEx(&INITCOMMONCONTROLSEX { dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
                                                            dwICC: ICC_BAR_CLASSES | ICC_STANDARD_CLASSES });
        let inst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
        let wc = WNDCLASSW { lpfnWndProc: Some(wnd_proc), hInstance: inst, hIcon: icon, lpszClassName: w!("WallMusicSettings"),
                             hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                             hbrBackground: GetSysColorBrush(COLOR_WINDOW), ..Default::default() };
        RegisterClassW(&wc); // fails harmlessly when already registered
        let dpi = GetDpiForSystem().max(96);
        let s = |v: i32| v * dpi as i32 / 96;
        let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
        let mut r = RECT { left: 0, top: 0, right: s(1072), bottom: s(536) };
        let _ = AdjustWindowRectExForDpi(&mut r, style, false, WINDOW_EX_STYLE(0), dpi);
        let (ww, wh) = (r.right - r.left, r.bottom - r.top);
        let (sw, sh) = (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN));
        let hwnd = match CreateWindowExW(WINDOW_EX_STYLE(0), w!("WallMusicSettings"), w!("Réglages de WallMusic"), style,
                                         (sw - ww) / 2, (sh - wh) / 2, ww, wh, None, None, inst, None) {
            Ok(h) => h,
            Err(e) => { crate::warn!("Fenêtre de réglages : {e}"); return; }
        };
        let mut face = [0u16; 32];
        for (i, c) in "Segoe UI".encode_utf16().enumerate() { face[i] = c; }
        let font = CreateFontIndirectW(&LOGFONTW { lfHeight: -(9 * dpi as i32 / 72), lfWeight: 400, lfQuality: CLEARTYPE_QUALITY,
                                                   lfFaceName: face, ..Default::default() });
        STATE.with(|st| *st.borrow_mut() = Some(State { hwnd, cfg: cfg.clone(), changed: None, updating: true, font, fx: Vec::new(), fps: crate::power::fps_choices(max_hz) }));
        build(hwnd, font, dpi, max_hz);
        fill(hwnd, cfg);
        STATE.with(|st| if let Some(st) = st.borrow_mut().as_mut() { st.updating = false; });
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        crate::info!("Fenêtre de réglages ouverte");
    }
}

/// Tab / arrow keys between the controls. True when the message was for the settings window.
pub fn dialog_msg(msg: &MSG) -> bool {
    let Some(h) = STATE.with(|s| s.try_borrow().ok().and_then(|b| b.as_ref().map(|st| st.hwnd))) else { return false };
    unsafe { IsDialogMessageW(h, msg).as_bool() }
}

/// The edited config, once the user has paused for a moment (sliders send many changes).
pub fn take_changed() -> Option<Config> {
    STATE.with(|s| {
        let mut b = s.try_borrow_mut().ok()?;
        let st = b.as_mut()?;
        if st.changed.map_or(false, |t| t.elapsed() >= Duration::from_millis(120)) {
            st.changed = None;
            Some(st.cfg.clone())
        } else { None }
    })
}

/// The config changed elsewhere (tray menu, config.json edited by hand): show it.
pub fn sync(cfg: &Config) {
    let h = STATE.with(|s| {
        let mut b = s.try_borrow_mut().ok()?;
        let st = b.as_mut()?;
        if st.changed.is_some() { return None; } // the user's own edit wins
        st.cfg = cfg.clone();
        st.updating = true;
        Some(st.hwnd)
    });
    let Some(h) = h else { return };
    unsafe { fill(h, cfg); }
    STATE.with(|s| if let Ok(mut b) = s.try_borrow_mut() { if let Some(st) = b.as_mut() { st.updating = false; } });
}

unsafe fn build(h: HWND, font: HFONT, dpi: u32, max_hz: u32) {
    let s = |v: i32| v * dpi as i32 / 96;
    let inst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
    let make = |class: PCWSTR, text: &str, style: u32, id: i32, x: i32, y: i32, w: i32, hh: i32| -> HWND {
        let c = CreateWindowExW(WINDOW_EX_STYLE(0), class, &HSTRING::from(text), WS_CHILD | WS_VISIBLE | WINDOW_STYLE(style),
                                s(x), s(y), s(w), s(hh), h, HMENU(id as isize as *mut _), inst, None).unwrap_or_default();
        send(c, WM_SETFONT, font.0 as usize, 1);
        c
    };
    const TAB: u32 = 0x0001_0000; // WS_TABSTOP
    let group = |text: &str, x: i32, y: i32, hh: i32| { make(w!("BUTTON"), text, 7, 0, x, y, 336, hh); };
    let label = |text: &str, id: i32, x: i32, y: i32| { make(w!("STATIC"), text, 0, id, x + 14, y + 4, 118, 20); };
    let slider = |id: i32, x: i32, y: i32| { make(w!("msctls_trackbar32"), "", TAB | 0x10, id, x + 132, y, 192, 28); };
    let combo = |id: i32, items: &[&str], x: i32, y: i32| {
        let c = make(w!("COMBOBOX"), "", TAB | 0x0020_0000 | 3, id, x + 132, y, 190, 300); // WS_VSCROLL | CBS_DROPDOWNLIST
        for it in items { send(c, CB_ADDSTRING, 0, HSTRING::from(*it).as_ptr() as isize); }
    };
    let check = |text: &str, id: i32, x: i32, y: i32| { make(w!("BUTTON"), text, TAB | 3, id, x + 14, y, 310, 22); };
    let button = |text: &str, id: i32, x: i32, y: i32, w: i32| { make(w!("BUTTON"), text, TAB, id, x, y, w, 28); };

    // Left column
    let x = 16;
    let mut y = 10;
    group("Fond d'écran", x, y, 160);
    let labels: Vec<&str> = EFFECTS.iter().map(|e| e.1).collect();
    label("Effet", 0, x, y + 24); combo(ID_EFFECT, &labels, x, y + 22);
    label("Intensité", 0, x, y + 56); slider(ID_INTENSITY, x, y + 54);
    label("Vitesse", 0, x, y + 88); slider(ID_SPEED, x, y + 86);
    let fps: Vec<String> = crate::power::fps_choices(max_hz).iter()
        .map(|f| if *f == 0 { format!("Maximum ({max_hz} Hz)") } else { format!("{f} images/s") }).collect();
    let fps: Vec<&str> = fps.iter().map(|s| s.as_str()).collect();
    label("Fluidité", 0, x, y + 122); combo(ID_FPS, &fps, x, y + 120);
    y += 170;
    group("Réglages de l'effet", x, y, 126);
    for i in 0..FX_ROWS as i32 {
        label("", ID_FX_LABEL + i, x, y + 24 + i * 32);
        slider(ID_FX + i, x, y + 22 + i * 32);
    }
    y += 136;
    let mut themes = vec!["Couleurs de la pochette"];
    themes.extend(crate::image::PRESETS.iter().map(|p| p.1));
    themes.push("Couleur fixe");
    group("Couleurs", x, y, 160);
    label("Palette", 0, x, y + 24); combo(ID_THEME, &themes, x, y + 22);
    button("Choisir la couleur fixe…", ID_PICK, x + 132, y + 54, 190);
    label("Saturation", 0, x, y + 90); slider(ID_SAT, x, y + 88);
    label("Luminosité", 0, x, y + 122); slider(ID_BRI, x, y + 120);

    // Middle column
    let x = 368;
    let mut y = 10;
    group("Encoche", x, y, 382);
    check("Afficher l'encoche", ID_ISL_SHOW, x, y + 22);
    let pos: Vec<&str> = POSITIONS.iter().map(|p| p.1).collect();
    label("Position", 0, x, y + 54); combo(ID_ISL_POS, &pos, x, y + 52);
    label("Taille", 0, x, y + 86); slider(ID_ISL_SCALE, x, y + 84);
    label("Opacité", 0, x, y + 118); slider(ID_ISL_OPACITY, x, y + 116);
    label("Effet sur le fond", 0, x, y + 150); slider(ID_ISL_LINK, x, y + 148);
    for (i, t) in ISLAND_CHECKS.iter().enumerate() { check(t, ID_ISL_CHECKS + i as i32, x, y + 180 + i as i32 * 24); }
    y += 392;
    group("Paroles", x, y, 118);
    check("Paroles synchronisées", ID_LYR, x, y + 22);
    check("Sur le fond d'écran", ID_LYR_WALL, x, y + 48);
    label("Taille sur le fond", 0, x, y + 80); slider(ID_LYR_SIZE, x, y + 78);

    // Right column
    let x = 720;
    let mut y = 10;
    group("Événements dans l'encoche", x, y, 248);
    for (i, t) in EVENT_CHECKS.iter().enumerate() { check(t, ID_EVENTS + i as i32, x, y + 22 + i as i32 * 24); }
    y += 258;
    group("Système", x, y, 152);
    check("Démarrer avec Windows", ID_AUTOSTART, x, y + 22);
    check("Économie sur batterie", ID_BATTERY, x, y + 46);
    check("Pochettes haute définition (Deezer, iTunes)", ID_HD, x, y + 70);
    check("Mises à jour automatiques", ID_UPDATES, x, y + 94);
    check("Mode OLED (noirs purs, anti-marquage)", ID_OLED, x, y + 118);
    button("Ouvrir config.json", ID_OPEN_CFG, x, 492, 160);
    button("Fermer", ID_CLOSE, x + 220, 492, 116);
}

/// Puts the config values into the controls (no notification is sent for these messages).
unsafe fn fill(h: HWND, cfg: &Config) {
    let set_check = |id: i32, on: bool| { send(item(h, id), BM_SETCHECK, on as usize, 0); };
    let set_sel = |id: i32, i: usize| { send(item(h, id), CB_SETCURSEL, i, 0); };
    let set_slider = |id: i32, v: f32| {
        let (_, lo, hi) = RANGES.iter().find(|r| r.0 == id).copied().unwrap_or((id, 0.0, 1.0));
        let c = item(h, id);
        send(c, TBM_SETRANGE, 1, 100 << 16);
        send(c, TBM_SETPOS, 1, to_pos(v, lo, hi));
    };
    let key = cfg.effect_key();
    set_sel(ID_EFFECT, EFFECTS.iter().position(|e| e.0 == key).unwrap_or(0));
    set_slider(ID_INTENSITY, cfg.general.intensity);
    set_slider(ID_SPEED, cfg.general.speed);
    let fps = STATE.with(|s| s.try_borrow().ok().and_then(|b| b.as_ref().map(|st| st.fps.clone()))).unwrap_or_default();
    set_sel(ID_FPS, fps.iter().position(|f| *f == cfg.general.fps).unwrap_or(fps.len().saturating_sub(1)));
    fill_fx(h, cfg);
    let th = &cfg.theme;
    let ti = match th.mode.as_str() {
        "preset" => 1 + crate::image::PRESETS.iter().position(|p| p.0 == th.preset).unwrap_or(0),
        "fixed" => 1 + crate::image::PRESETS.len(),
        _ => 0,
    };
    set_sel(ID_THEME, ti);
    set_slider(ID_SAT, th.saturation);
    set_slider(ID_BRI, th.brightness);
    set_check(ID_LYR, cfg.lyrics.enabled);
    set_check(ID_LYR_WALL, cfg.lyrics.on_wallpaper);
    set_slider(ID_LYR_SIZE, cfg.text.wallpaper_lyrics_size);
    let o = &cfg.island;
    set_check(ID_ISL_SHOW, cfg.card.visible);
    set_sel(ID_ISL_POS, POSITIONS.iter().position(|p| p.0 == o.position).unwrap_or(0));
    set_slider(ID_ISL_SCALE, o.scale);
    set_slider(ID_ISL_OPACITY, o.opacity);
    set_slider(ID_ISL_LINK, o.link);
    for (i, on) in [o.show_lyrics, o.show_times, o.show_volume, o.pop_on_track, o.pop_on_volume, o.screen == "mouse", o.compact, o.hide_windows_volume].into_iter().enumerate() {
        set_check(ID_ISL_CHECKS + i as i32, on);
    }
    let e = &o.events;
    for (i, on) in [e.battery, e.audio, e.privacy, e.network, e.drives, e.downloads, e.caps_lock, e.notifications, o.timer_sound].into_iter().enumerate() {
        set_check(ID_EVENTS + i as i32, on);
    }
    set_check(ID_AUTOSTART, crate::autostart::is_enabled());
    set_check(ID_BATTERY, cfg.power.battery_saver);
    set_check(ID_HD, cfg.general.hd_covers);
    set_check(ID_UPDATES, cfg.updates.enabled);
    set_check(ID_OLED, cfg.general.oled);
}

/// The sliders of the current effect's own settings.
unsafe fn fill_fx(h: HWND, cfg: &Config) {
    let key = cfg.effect_key();
    let params: &[(&str, f32, f32, f32)] = EFFECT_PARAMS.iter().find(|p| p.0 == key).map(|p| p.1).unwrap_or(&[]);
    let mut fx = Vec::new();
    for i in 0..FX_ROWS {
        let (lbl, sl) = (item(h, ID_FX_LABEL + i as i32), item(h, ID_FX + i as i32));
        if let Some(&(name, def, lo, hi)) = params.get(i) {
            let v = cfg.effects.get(key).and_then(|m| m.get(name)).copied().unwrap_or(def);
            let _ = SetWindowTextW(lbl, &HSTRING::from(param_label(name)));
            send(sl, TBM_SETRANGE, 1, 100 << 16);
            send(sl, TBM_SETPOS, 1, to_pos(v, lo, hi));
            let _ = ShowWindow(lbl, SW_SHOW);
            let _ = ShowWindow(sl, SW_SHOW);
            fx.push((name.to_string(), lo, hi));
        } else {
            let _ = ShowWindow(lbl, SW_HIDE);
            let _ = ShowWindow(sl, SW_HIDE);
        }
    }
    STATE.with(|s| if let Ok(mut b) = s.try_borrow_mut() { if let Some(st) = b.as_mut() { st.fx = fx; } });
}

/// A control changed: update the edited config.
unsafe fn on_change(h: HWND, id: i32) {
    let sel = |id: i32| send(item(h, id), CB_GETCURSEL, 0, 0).max(0) as usize;
    let checked = |id: i32| send(item(h, id), BM_GETCHECK, 0, 0) == 1;
    let slider = |id: i32| send(item(h, id), TBM_GETPOS, 0, 0);
    if id == ID_AUTOSTART { crate::autostart::set_enabled(checked(id)); return; }
    let mut refill_fx = false;
    let ok = STATE.with(|s| {
        let Ok(mut b) = s.try_borrow_mut() else { return false };
        let Some(st) = b.as_mut() else { return false };
        if st.updating { return false; }
        let c = &mut st.cfg;
        let range = |id: i32| RANGES.iter().find(|r| r.0 == id).map(|r| (r.1, r.2)).unwrap_or((0.0, 1.0));
        let val = |id: i32| { let (lo, hi) = range(id); (from_pos(slider(id), lo, hi) * 100.0).round() / 100.0 };
        match id {
            ID_EFFECT => { c.general.active_effect = EFFECTS[sel(id).min(EFFECTS.len() - 1)].0.to_string(); refill_fx = true; }
            ID_INTENSITY => c.general.intensity = val(id),
            ID_SPEED => c.general.speed = val(id),
            ID_FPS => if let Some(f) = st.fps.get(sel(id)) { c.general.fps = *f },
            i if (ID_FX..ID_FX + FX_ROWS as i32).contains(&i) => {
                let Some((name, lo, hi)) = st.fx.get((i - ID_FX) as usize).cloned() else { return false };
                let mut v = from_pos(slider(i), lo, hi);
                v = if name == "count" || name == "bands" { v.round() } else { (v * 100.0).round() / 100.0 };
                let key = c.effect_key().to_string();
                c.effects.entry(key).or_default().insert(name, v);
            }
            ID_THEME => {
                let i = sel(id);
                let n = crate::image::PRESETS.len();
                if i == 0 { c.theme.mode = "cover".into(); }
                else if i <= n { c.theme.mode = "preset".into(); c.theme.preset = crate::image::PRESETS[i - 1].0.into(); }
                else { c.theme.mode = "fixed".into(); }
            }
            ID_SAT => c.theme.saturation = val(id),
            ID_BRI => c.theme.brightness = val(id),
            ID_LYR => c.lyrics.enabled = checked(id),
            ID_LYR_WALL => c.lyrics.on_wallpaper = checked(id),
            ID_LYR_SIZE => c.text.wallpaper_lyrics_size = val(id).round(),
            ID_ISL_SHOW => c.card.visible = checked(id),
            ID_ISL_POS => c.island.position = POSITIONS[sel(id).min(POSITIONS.len() - 1)].0.into(),
            ID_ISL_SCALE => c.island.scale = val(id),
            ID_ISL_OPACITY => c.island.opacity = val(id),
            ID_ISL_LINK => c.island.link = val(id),
            i if (ID_ISL_CHECKS..ID_ISL_CHECKS + 8).contains(&i) => {
                let on = checked(i);
                let o = &mut c.island;
                match i - ID_ISL_CHECKS {
                    0 => o.show_lyrics = on,
                    1 => o.show_times = on,
                    2 => o.show_volume = on,
                    3 => o.pop_on_track = on,
                    4 => o.pop_on_volume = on,
                    6 => o.compact = on,
                    7 => o.hide_windows_volume = on,
                    _ => o.screen = if on { "mouse".into() } else { "primary".into() },
                }
            }
            i if (ID_EVENTS..ID_EVENTS + 9).contains(&i) => {
                let on = checked(i);
                let e = &mut c.island.events;
                match i - ID_EVENTS {
                    0 => e.battery = on,
                    1 => e.audio = on,
                    2 => e.privacy = on,
                    3 => e.network = on,
                    4 => e.drives = on,
                    5 => e.downloads = on,
                    6 => e.caps_lock = on,
                    7 => e.notifications = on,
                    _ => c.island.timer_sound = on,
                }
            }
            ID_BATTERY => c.power.battery_saver = checked(id),
            ID_HD => c.general.hd_covers = checked(id),
            ID_UPDATES => c.updates.enabled = checked(id),
            ID_OLED => c.general.oled = checked(id),
            _ => return false,
        }
        st.changed = Some(Instant::now());
        true
    });
    if ok && refill_fx {
        let cfg = STATE.with(|s| s.borrow().as_ref().map(|st| st.cfg.clone()));
        if let Some(cfg) = cfg { fill_fx(h, &cfg); }
    }
}

/// Windows colour picker for the fixed colour. The wallpaper keeps animating meanwhile (timer).
unsafe fn pick_color(h: HWND) {
    let Some(cur) = STATE.with(|s| s.borrow().as_ref().map(|st| st.cfg.theme.color.clone())) else { return };
    let rgb = crate::image::parse_hex(&cur).unwrap_or([0.31, 0.47, 0.78]);
    let to8 = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
    let mut custom = [COLORREF(0x00ff_ffff); 16];
    let mut cc = CHOOSECOLORW {
        lStructSize: std::mem::size_of::<CHOOSECOLORW>() as u32, hwndOwner: h,
        rgbResult: COLORREF(to8(rgb[0]) | to8(rgb[1]) << 8 | to8(rgb[2]) << 16),
        lpCustColors: custom.as_mut_ptr(), Flags: CC_RGBINIT | CC_FULLOPEN, ..Default::default()
    };
    SetTimer(h, 1, 16, None);
    let ok = ChooseColorW(&mut cc).as_bool();
    let _ = KillTimer(h, 1);
    if !ok { return; }
    let c = cc.rgbResult.0;
    let hex = format!("#{:02x}{:02x}{:02x}", c & 255, (c >> 8) & 255, (c >> 16) & 255);
    STATE.with(|s| if let Some(st) = s.borrow_mut().as_mut() {
        st.cfg.theme.color = hex;
        st.cfg.theme.mode = "fixed".into();
        st.changed = Some(Instant::now());
    });
    send(item(h, ID_THEME), CB_SETCURSEL, 1 + crate::image::PRESETS.len(), 0);
}

unsafe extern "system" fn wnd_proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_COMMAND => {
            let (id, code) = ((wp.0 & 0xffff) as i32, ((wp.0 >> 16) & 0xffff) as u32);
            match id {
                ID_CLOSE => { let _ = DestroyWindow(h); }
                ID_OPEN_CFG => {
                    let p = HSTRING::from(crate::config::path().as_os_str());
                    windows::Win32::UI::Shell::ShellExecuteW(None, w!("open"), w!("notepad.exe"), &p, PCWSTR::null(), SW_SHOWNORMAL);
                }
                ID_PICK => pick_color(h),
                _ if code == CBN_SELCHANGE || code == 0 => on_change(h, id),
                _ => {}
            }
            LRESULT(0)
        }
        WM_HSCROLL => {
            let id = GetDlgCtrlID(HWND(lp.0 as *mut _));
            on_change(h, id);
            LRESULT(0)
        }
        WM_CTLCOLORSTATIC => {
            let _ = SetBkColor(HDC(wp.0 as *mut _), COLORREF(GetSysColor(COLOR_WINDOW)));
            LRESULT(GetSysColorBrush(COLOR_WINDOW).0 as isize)
        }
        // Moving the window runs a modal loop instead of the main one: keep the wallpaper animating.
        WM_ENTERSIZEMOVE => { SetTimer(h, 1, 16, None); LRESULT(0) }
        WM_EXITSIZEMOVE => { let _ = KillTimer(h, 1); LRESULT(0) }
        WM_TIMER => { crate::app::tick(); LRESULT(0) }
        WM_DESTROY => {
            crate::info!("Fenêtre de réglages fermée");
            let st = STATE.with(|s| s.borrow_mut().take());
            if let Some(st) = st {
                // apply a last pending edit right away
                if st.changed.is_some() { PENDING.with(|p| *p.borrow_mut() = Some(st.cfg)); }
                let _ = DeleteObject(HGDIOBJ(st.font.0));
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(h, msg, wp, lp),
    }
}

thread_local! {
    /// Edit made just before the window closed
    static PENDING: RefCell<Option<Config>> = const { RefCell::new(None) };
}

/// Edit left when the window was closed (applied by the main loop like the others).
pub fn take_closed() -> Option<Config> { PENDING.with(|p| p.borrow_mut().take()) }
