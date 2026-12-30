//! The island: a thin coloured line hanging from the edge of the screen that becomes, in one supple motion, a
//! player, a timer, or a short alert (charger, headphones, download...), in the manner of the iPhone's.
//!
//! It is a per-pixel-alpha layered window resized every frame to the exact shape: transparent pixels let the
//! clicks through, and at rest it is only a few pixels big.
//!
//! What to show is a `View`. The order: the page opened with the mouse, then the alert on screen, then the
//! compact pill while a timer runs, then the line. All the views share one shape whose size follows springs that
//! can be redirected at any time; their contents scale with it and come into focus (or blur away) as it moves.
//! A second activity lives in a small drop that splits off the side of the first.
use crate::activity::*;
use crate::config::Config;
use crate::draw::*;
use crate::image::Rgb;
use crate::link::{Body, Moment};
use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::core::{implement, w, Interface};
use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Media::Audio::Endpoints::*;
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::{SHQueryUserNotificationState, QUNS_PRESENTATION_MODE};
use windows::Win32::UI::WindowsAndMessaging::*;

const WM_MOUSELEAVE: u32 = 0x02A3;

#[derive(Clone, Copy, PartialEq, Debug)]
struct Shape { w: f32, h: f32, r: f32, s: f32 }

// Logical sizes (multiplied by the DPI scale).
const OPEN: Shape = Shape { w: 520.0, h: 168.0, r: 34.0, s: 14.0 };
const PEEK: Shape = Shape { w: 340.0, h: 54.0, r: 24.0, s: 10.0 };
const VOLUME: Shape = Shape { w: 230.0, h: 44.0, r: 20.0, s: 10.0 };
const TIMER_S: Shape = Shape { w: 352.0, h: 84.0, r: 36.0, s: 13.0 };
const PICKER: Shape = Shape { w: 352.0, h: 144.0, r: 34.0, s: 14.0 };
const HOME: Shape = Shape { w: 408.0, h: 132.0, r: 34.0, s: 14.0 };
const COMPACT_H: f32 = 32.0;
const REST_H: f32 = 5.0;
const MAX_W: f32 = 760.0;
/// Room around the body for the overshoot of the neck.
const PAD: f32 = 10.0;
const MAX_H: f32 = 240.0;
const COVER: f32 = 124.0;
const X0: f32 = 160.0; // open layout: text column
const COL_W: f32 = 340.0;
const HIST_Y: f32 = 42.0; // recent tracks list: first row, row height, rows
const HIST_ROW: f32 = 24.0;
const HIST_ROWS: usize = 5;
/// Durations offered by the timer (minutes): the picker, then the home page
const CHIPS: [u32; 5] = [1, 5, 10, 25, 45];
const HOME_CHIPS: [u32; 3] = [5, 10, 25];

fn rest(playing: bool) -> Shape { Shape { w: if playing { 80.0 } else { 44.0 }, h: REST_H, r: 2.5, s: 0.0 } }

#[derive(Clone, Copy, PartialEq, Debug, Hash)]
enum View { Rest, Compact, Peek, Volume, Alert, Done, Player, Timer, Picker, Home }
const VIEWS: usize = 10;

#[derive(Clone, Copy, PartialEq, Hash, Debug)]
enum Hit { None, Prev, Play, Next, Volume, Bar, Body, Line, History, Row(u8), Clock, Alert, Drop, Main, Second, Chip(u8), Minus, Plus, Start, Other }

pub enum Action { Prev, PlayPause, Next, Seek(f32), Search(usize), Open(Target), TimerDone, Silence, Menu }

/// What the detached drop shows.
#[derive(Clone, Copy, PartialEq, Debug, Hash)]
enum Second { None, Cover, Timer, Mic, Cam }

struct Droplet { kind: Second, shown: Second, p: Spring, w: Spring, h: Spring, gap: f32, a: f32 }

struct AlertView { a: Alert, shape: Shape, at: Instant }

/// Timer as displayed (kept while it fades out).
#[derive(Default, Clone, PartialEq)]
struct TimerView { text: String, frac: f32, paused: bool, done: Option<f64>, total: f64 }

#[derive(Default, Clone, Copy)]
struct Spring { x: f32, v: f32 }

impl Spring {
    fn new(x: f32) -> Spring { Spring { x, v: 0.0 } }
    /// Damped spring; `zeta` < 1 overshoots a little.
    fn step(&mut self, target: f32, dt: f32, freq: f32, zeta: f32) {
        let k = freq * freq;
        let c = 2.0 * zeta * freq;
        // Sub-steps keep it stable when a frame is late.
        let n = ((dt / 0.004).ceil() as i32).clamp(1, 12);
        let h = dt / n as f32;
        for _ in 0..n {
            let a = k * (target - self.x) - c * self.v;
            self.v += a * h;
            self.x += self.v * h;
        }
    }
    /// Spring given by its period (s) and damping, which is easier to tune by eye than a stiffness.
    fn to(&mut self, target: f32, dt: f32, response: f32, damping: f32) { self.step(target, dt, std::f32::consts::TAU / response, damping); }
    /// Same, for a value between 0 and 1.
    fn settled_unit(&self) -> bool { (self.x < 0.003 || (self.x - 1.0).abs() < 0.003) && self.v.abs() < 0.03 }
    fn settled(&self, target: f32) -> bool { (self.x - target).abs() < 0.05 && self.v.abs() < 0.5 }
}

fn time_str(s: f64) -> String {
    let s = s.max(0.0) as u64;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

// ---------------------------------------------------------------- volume notifications

#[implement(IAudioEndpointVolumeCallback)]
struct VolumeWatch { changes: Arc<AtomicU32>, hwnd: isize }

impl IAudioEndpointVolumeCallback_Impl for VolumeWatch_Impl {
    fn OnNotify(&self, _data: *mut AUDIO_VOLUME_NOTIFICATION_DATA) -> windows::core::Result<()> {
        crate::popups::volume_changed();
        self.changes.fetch_add(1, Ordering::Relaxed);
        // react at once, even at rest
        unsafe { let _ = PostMessageW(HWND(self.hwnd as _), WM_APP + 3, WPARAM(0), LPARAM(0)); }
        Ok(())
    }
}

/// Changes of the volume, and keys pressed when it is already at the end of its range.
fn vol_count(changes: &AtomicU32) -> u32 { changes.load(Ordering::Relaxed).wrapping_add(crate::popups::hidden()) }

struct Volume {
    ep: IAudioEndpointVolume,
    cb: IAudioEndpointVolumeCallback,
    device: String,
}

impl Volume {
    fn open(changes: &Arc<AtomicU32>, hwnd: HWND) -> Option<Volume> {
        unsafe {
            let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
            let dev = en.GetDefaultAudioEndpoint(eRender, eConsole).ok()?;
            let id = dev.GetId().ok()?;
            let device = id.to_string().unwrap_or_default();
            CoTaskMemFree(Some(id.0 as _));
            let ep: IAudioEndpointVolume = dev.Activate(CLSCTX_ALL, None).ok()?;
            let cb: IAudioEndpointVolumeCallback = VolumeWatch { changes: changes.clone(), hwnd: hwnd.0 as isize }.into();
            ep.RegisterControlChangeNotify(&cb).ok()?;
            Some(Volume { ep, cb, device })
        }
    }

    fn default_device() -> Option<String> {
        unsafe {
            let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
            let id = en.GetDefaultAudioEndpoint(eRender, eConsole).ok()?.GetId().ok()?;
            let s = id.to_string().ok();
            CoTaskMemFree(Some(id.0 as _));
            s
        }
    }
}

impl Drop for Volume {
    fn drop(&mut self) { unsafe { let _ = self.ep.UnregisterControlChangeNotify(&self.cb); } }
}

// ---------------------------------------------------------------- the island

pub struct Island {
    pub hwnd: HWND,
    dc: HDC,
    dib: HBITMAP,
    old_bmp: HGDIOBJ,
    rt: ID2D1DCRenderTarget,
    factory: ID2D1Factory,
    dwrite: IDWriteFactory,
    fonts_coll: Option<IDWriteFontCollection>,
    fonts: Fonts,
    cover: Option<ID2D1Bitmap>,
    vol_changes: Arc<AtomicU32>,
    vol_seen: u32,
    /// Last volume change shown here: Windows' popup is hidden for a moment
    vol_at: Option<Instant>,
    volume: Option<Volume>,
    pub vol: f32,
    muted: bool,
    scale: f32,
    dpi: u32,
    mon: RECT,
    /// Work area of that monitor: the island hangs from its top (or bottom) edge.
    area: RECT,
    opts: crate::config::IslandCfg,
    /// Height of the last painted window, logical px (to map mouse positions when anchored at the bottom).
    last_th: f32,
    // look
    line: Rgb,
    line_t: Rgb,
    // state
    queue: Queue,
    /// Page opened with the mouse
    page: Option<View>,
    view: View,
    /// Windows' animations are turned off (Accessibility): no bounce
    calm: bool,
    /// A full-screen app is in front since then
    full_since: Option<Instant>,
    dwell: Option<Instant>,
    leave: Option<Instant>,
    /// Just changed page: the shape may have moved away from under the mouse, don't close yet
    grace: Option<Instant>,
    /// The mouse doesn't count until it leaves; `ghost`: an alert opened under it, clicks go through
    hover_off: bool,
    ghost: bool,
    /// The mouse asked for what is about to open
    invited: bool,
    through: bool,
    ghost_a: f32,
    gw: Spring,
    /// The shape is growing rather than retracting; and the height it heads to.
    grow: bool,
    tgt_h: f32,
    gh: Spring,
    gr: Spring,
    gs: Spring,
    /// Opacity of each view's content
    a: [f32; VIEWS],
    /// Cover opacity: shared by the pill and the player, so it never blinks between them.
    cov_a: f32,
    drop: Droplet,
    hover: Hit,
    press: Hit,
    shown: bool,
    last: Instant,
    pending_actions: Vec<Action>,
    /// For the wallpaper
    moments: Vec<Moment>,
    alert: Option<AlertView>,
    alert_old: Option<AlertView>,
    alert_t: f32,
    // timer
    timer: Option<Timer>,
    tv: TimerView,
    roll_old: String,
    roll_t: f32,
    /// The compact pill shows the timer (or the music)
    pill_timer: bool,
    pick: u32,
    // data
    pub enabled: bool,
    /// A player is open (even paused)
    pub session: bool,
    pub status: crate::system::Status,
    pub title: String,
    pub artist: String,
    pub lyric: String,
    lyric_old: String,
    lyric_shown: String,
    lyric_t: f32,
    pub playing: bool,
    pub pos: f64,
    pub dur: f64,
    pub bass: f32,
    pub spectrum: [f32; 4],
    /// Recently played (first = current track), and the "recent" view of the open island.
    pub history: Vec<crate::history::Entry>,
    view_hist: bool,
    hist_t: f32,
    seek_preview: Option<(f32, Instant)>,
    /// Test mode (--demo-island): scripted states instead of the mouse.
    pub demo: Option<Instant>,
    demo_step: usize,
    painted: u64,
}

/// Test mode (--test-mouse): the mouse position comes from WM_APP + 2 messages, the real one is ignored.
pub static TEST_MOUSE: AtomicIsize = AtomicIsize::new(-1);

/// Mouse position on the screen, and whether a button is down.
fn mouse_state() -> (POINT, bool) {
    let t = TEST_MOUSE.load(Ordering::Relaxed);
    if t >= 0 { return (POINT { x: (t & 0xffff) as i32, y: (t >> 16) as i32 }, false); }
    let mut p = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut p);
        (p, GetAsyncKeyState(VK_LBUTTON.0 as i32) < 0 || GetAsyncKeyState(VK_RBUTTON.0 as i32) < 0)
    }
}

unsafe extern "system" fn island_proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP | WM_MOUSELEAVE | WM_MOUSEWHEEL | WM_SETCURSOR | WM_MBUTTONUP | WM_RBUTTONUP => {
            if crate::app::island_event(msg, wp, lp) { return LRESULT(1); }
            DefWindowProcW(h, msg, wp, lp)
        }
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        m if m == WM_APP + 3 => { crate::app::wake_island(); LRESULT(0) }
        m if m == WM_APP + 2 && TEST_MOUSE.load(Ordering::Relaxed) >= 0 => { TEST_MOUSE.store(lp.0, Ordering::Relaxed); LRESULT(0) }
        _ => DefWindowProcW(h, msg, wp, lp),
    }
}

/// Text of a timer that rang, for the first minute then after.
fn done_label(since: f64, total: f64) -> String {
    if since < 60.0 { format!("Minuteur de {}", duration_label(total)) } else { format!("il y a {}", duration_label(since)) }
}

fn date_text() -> (String, String) {
    const D: [&str; 7] = ["Dimanche", "Lundi", "Mardi", "Mercredi", "Jeudi", "Vendredi", "Samedi"];
    const M: [&str; 12] = ["janvier", "février", "mars", "avril", "mai", "juin", "juillet", "août", "septembre", "octobre", "novembre", "décembre"];
    let t = unsafe { GetLocalTime() };
    (format!("{:02}:{:02}", t.wHour, t.wMinute),
     format!("{} {} {}", D[t.wDayOfWeek as usize % 7], t.wDay, M[(t.wMonth as usize).clamp(1, 12) - 1]))
}

fn calm() -> bool {
    let mut on = BOOL(1);
    unsafe { let _ = SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, Some(&mut on as *mut BOOL as _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0)); }
    !on.as_bool()
}

/// Someone is presenting on this screen: nothing pops up.
fn presenting() -> bool { unsafe { SHQueryUserNotificationState().map_or(false, |s| s == QUNS_PRESENTATION_MODE) } }

impl Island {
    pub fn new(cfg: &Config) -> windows::core::Result<Island> {
        unsafe {
            let inst: HINSTANCE = GetModuleHandleW(None)?.into();
            let wc = WNDCLASSW { lpfnWndProc: Some(island_proc), hInstance: inst, lpszClassName: w!("WallMusicIsland"),
                                 hCursor: LoadCursorW(None, IDC_ARROW)?, ..Default::default() };
            RegisterClassW(&wc);
            let hwnd = CreateWindowExW(WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST, w!("WallMusicIsland"),
                                       w!("WallMusic"), WS_POPUP, 0, 0, 1, 1, None, None, inst, None)?;
            let (mon, area, dpi) = pick_monitor(&cfg.island);
            let scale = (dpi as f32 / 96.0).max(1.0) * cfg.island.scale.clamp(0.6, 1.6);
            let (bw, bh) = ((MAX_W * scale).ceil() as i32, (MAX_H * scale).ceil() as i32);

            let screen = GetDC(None);
            let dc = CreateCompatibleDC(screen);
            ReleaseDC(None, screen);
            let bi = BITMAPINFO { bmiHeader: BITMAPINFOHEADER { biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: bw,
                biHeight: -bh, biPlanes: 1, biBitCount: 32, biCompression: BI_RGB.0, ..Default::default() }, ..Default::default() };
            let mut bits = std::ptr::null_mut();
            let dib = CreateDIBSection(dc, &bi, DIB_RGB_COLORS, &mut bits, None, 0)?;
            let old_bmp = SelectObject(dc, dib);

            let factory: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let props = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
                // Logical coordinates everywhere: Direct2D scales them to the screen DPI.
                dpiX: 96.0 * scale, dpiY: 96.0 * scale, ..Default::default() };
            let rt = factory.CreateDCRenderTarget(&props)?;
            rt.BindDC(dc, &RECT { left: 0, top: 0, right: bw, bottom: bh })?;
            rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let fonts_coll = bundled_fonts(&dwrite);
            let fonts = Fonts::new(&dwrite, fonts_coll.as_ref(), &cfg.text);

            let vol_changes = Arc::new(AtomicU32::new(0));
            let volume = Volume::open(&vol_changes, hwnd);
            let r = rest(false);
            let accent = [0.31, 0.47, 0.78];
            let mut isl = Island {
                hwnd, dc, dib, old_bmp, rt, factory, dwrite, fonts_coll, fonts, cover: None,
                vol_seen: vol_count(&vol_changes), vol_at: None, vol_changes, volume, vol: 0.0, muted: false, scale, dpi, mon, area, opts: cfg.island.clone(), last_th: 0.0,
                line: accent, line_t: accent,
                queue: Queue::default(), page: None, view: View::Rest, calm: calm(), full_since: None, dwell: None, leave: None, grace: None, hover_off: false, ghost: false, invited: false, through: false, ghost_a: 1.0,
                gw: Spring::new(r.w), gh: Spring::new(r.h), gr: Spring::new(r.r), gs: Spring::new(r.s), grow: false, tgt_h: REST_H,
                a: [0.0; VIEWS], cov_a: 0.0,
                drop: Droplet { kind: Second::None, shown: Second::None, p: Spring::new(0.0), w: Spring::new(12.0), h: Spring::new(REST_H), gap: 5.0, a: 0.0 },
                hover: Hit::None, press: Hit::None, shown: false, last: Instant::now(), pending_actions: Vec::new(), moments: Vec::new(),
                alert: None, alert_old: None, alert_t: 1.0,
                timer: load_timer(), tv: TimerView::default(), roll_old: String::new(), roll_t: 1.0, pill_timer: false, pick: 10,
                enabled: cfg.card.visible, session: false, status: Default::default(),
                title: String::new(), artist: String::new(), lyric: String::new(), lyric_old: String::new(),
                lyric_shown: String::new(), lyric_t: 1.0, playing: false, pos: 0.0, dur: 0.0, bass: 0.0, spectrum: [0.0; 4],
                seek_preview: None, history: crate::history::load(), view_hist: false, hist_t: 0.0, demo: None, demo_step: 0, painted: 0,
            };
            isl.read_volume();
            Ok(isl)
        }
    }

    /// Takes over what the previous island was showing (rebuilt after a change of size or screen).
    pub fn adopt(&mut self, old: &mut Island) {
        self.queue = std::mem::take(&mut old.queue);
        self.timer = old.timer.take();
        self.history = std::mem::take(&mut old.history);
        self.status = old.status.clone();
        self.lyric = old.lyric.clone();
        (self.enabled, self.session, self.playing, self.pos, self.dur, self.pick) = (old.enabled, old.session, old.playing, old.pos, old.dur, old.pick);
        (self.demo, self.demo_step) = (old.demo, old.demo_step);
    }

    /// The settings changed. False: the island must be rebuilt (its size changed).
    pub fn set_opts(&mut self, cfg: &Config) -> bool {
        self.fonts = Fonts::new(&self.dwrite, self.fonts_coll.as_ref(), &cfg.text);
        if cfg.island.scale != self.opts.scale { return false; }
        self.opts = cfg.island.clone();
        let (mon, area, dpi) = pick_monitor(&self.opts);
        (self.mon, self.area) = (mon, area);
        self.painted = 0;
        dpi == self.dpi
    }

    pub fn set_cover(&mut self, data: Option<&[u8]>) {
        let px = (COVER * self.scale).round() as u32;
        self.cover = data.and_then(|d| crate::image::decode_square(d, px)).and_then(|img| unsafe {
            let props = D2D1_BITMAP_PROPERTIES { pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED }, dpiX: 96.0 * self.scale, dpiY: 96.0 * self.scale };
            self.rt.CreateBitmap(D2D_SIZE_U { width: img.w, height: img.h }, Some(img.px.as_ptr() as _), img.w * 4, &props).ok()
        });
        self.painted = 0;
    }

    /// Accent of the cover: the line, the equaliser, the volume.
    pub fn set_palette(&mut self, accent: Rgb) { self.line_t = accent; }

    /// New track: show it for 3 s (unless a page is open).
    pub fn peek_track(&mut self) {
        if self.opts.pop_on_track && !self.title.is_empty() { self.queue.push(What::Track, Instant::now(), self.page.is_some()); }
    }

    pub fn notify(&mut self, a: Alert) {
        if self.enabled { self.queue.push(What::Event(a), Instant::now(), self.page.is_some()); }
    }

    /// Every 2 s: default output changed? Keep on top of other topmost windows. True: rebuild it (other DPI).
    pub fn watchdog(&mut self) -> bool {
        let cur = Volume::default_device();
        if cur.is_some() && cur != self.volume.as_ref().map(|v| v.device.clone()) {
            self.volume = None;
            self.volume = Volume::open(&self.vol_changes, self.hwnd);
            self.vol_seen = vol_count(&self.vol_changes);
            self.read_volume();
        }
        self.calm = calm();
        let mut rebuild = false;
        if matches!(self.view, View::Rest | View::Compact) && self.dwell.is_none() {
            let (mon, area, dpi) = pick_monitor(&self.opts);
            if area != self.area { self.painted = 0; }
            (self.mon, self.area) = (mon, area);
            rebuild = dpi != self.dpi;
        }
        if self.shown {
            unsafe { let _ = SetWindowPos(self.hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE); }
        }
        rebuild
    }

    fn read_volume(&mut self) {
        if let Some(v) = &self.volume {
            unsafe {
                self.vol = v.ep.GetMasterVolumeLevelScalar().unwrap_or(self.vol);
                self.muted = v.ep.GetMute().map_or(false, |m| m.as_bool());
            }
        }
    }

    fn set_volume(&mut self, x: f32) {
        self.vol = x.clamp(0.0, 1.0);
        if let Some(v) = &self.volume {
            unsafe {
                let _ = v.ep.SetMasterVolumeLevelScalar(self.vol, std::ptr::null());
                // like the Windows slider: moving it gives the sound back
                if self.muted && self.vol > 0.0 { let _ = v.ep.SetMute(false, std::ptr::null()); self.muted = false; }
            }
        }
    }

    /// What happened since the last call, for the wallpaper.
    pub fn take_moments(&mut self) -> Vec<Moment> { std::mem::take(&mut self.moments) }

    /// The shape on screen.
    pub fn body(&self) -> Body {
        let bottom = self.bottom();
        Body { cx: self.anchor_cx(), half: self.gw.x * self.scale / 2.0, h: if self.shown { self.gh.x * self.scale } else { 0.0 }, r: self.gr.x * self.scale,
               edge: if bottom { self.area.bottom } else { self.area.top } as f32, bottom, scale: self.dpi as f32 / 96.0 }
    }

    /// The timer rings and it shows: brightness of the blink.
    pub fn ringing(&self) -> Option<f32> {
        let since = unix() - self.tv.done.unwrap_or(0.0);
        (self.shown && self.view == View::Done && since < 25.0).then(|| self.pulse() as f32 / 16.0)
    }

    pub fn is_calm(&self) -> bool { self.calm }

    pub fn take_actions(&mut self) -> Vec<Action> { std::mem::take(&mut self.pending_actions) }

    // ---- timer ----
    pub fn timer(&self) -> Option<&Timer> { self.timer.as_ref() }

    pub fn start_timer(&mut self, secs: f64) {
        self.pending_actions.push(Action::Silence);
        if self.queue.done() { self.queue.cur = None; }
        self.timer = Some(Timer::start(secs, unix()));
        self.close_page();
        self.store_timer();
    }
    pub fn toggle_timer(&mut self) {
        if let Some(t) = self.timer.as_mut().filter(|t| t.done.is_none()) { t.toggle(unix()); self.store_timer(); }
    }
    pub fn cancel_timer(&mut self) {
        self.pending_actions.push(Action::Silence);
        if self.queue.done() { self.queue.cur = None; }
        self.timer = None;
        self.close_page();
        self.store_timer();
    }
    fn store_timer(&self) { if self.demo.is_none() { save_timer(self.timer.as_ref()); } }

    /// Back to the pill or the line; the mouse, still there, doesn't open it again.
    fn close_page(&mut self) {
        self.page = None;
        self.dwell = None;
        self.hover_off = true;
        self.hover = Hit::None;
    }

    fn go(&mut self, v: View) {
        self.page = Some(v);
        self.dwell = None;
        self.leave = None;
        self.hover = Hit::None;
        self.grace = Some(Instant::now() + Duration::from_millis(2500));
    }

    /// Page opened from the main shape or from the drop.
    fn page_for(&self, drop: bool) -> View {
        if drop && self.drop.kind == Second::Cover { return View::Player; }
        let timer = if self.timer.is_some() { View::Timer } else { View::Home };
        if drop && self.drop.kind == Second::Timer { return timer; }
        match self.view {
            View::Peek => View::Player,
            View::Compact if self.timer.is_some() => View::Timer,
            _ if self.session => View::Player,
            _ => timer,
        }
    }

    // ---- geometry ----
    fn shape(&self, v: View) -> Shape {
        match v {
            View::Rest => rest(self.playing),
            View::Compact => Shape { w: self.compact_w(), h: COMPACT_H, r: 15.0, s: 8.0 },
            View::Peek => PEEK,
            View::Volume => VOLUME,
            View::Alert => self.alert.as_ref().map_or(VOLUME, |a| a.shape),
            View::Done | View::Timer => TIMER_S,
            View::Player => OPEN,
            View::Picker => PICKER,
            View::Home => HOME,
        }
    }

    fn compact_w(&self) -> f32 {
        let dot = if self.privacy().is_some() { 11.0 } else { 0.0 };
        if !self.pill_timer { return 96.0 + dot; }
        let text = if self.tv.done.is_some() { measure(&self.dwrite, "Terminé", &self.fonts.label) } else { self.fonts.num.width(&self.tv.text) };
        56.0 + text + dot
    }

    /// Room taken by what ends an alert, with the gap before it.
    fn trail_w(&self, t: &Trail) -> f32 {
        let m = |s: &str| measure(&self.dwrite, s, &self.fonts.label).ceil() + 2.0;
        match t {
            Trail::None => 0.0,
            Trail::Text(t) => 20.0 + m(t).min(170.0),
            Trail::Battery { pct, .. } => 22.0 + m(&format!("{pct} %")) + 7.0 + 27.0,
            Trail::Ring(_) => 22.0 + 23.0,
        }
    }

    /// Size of an alert from its texts.
    fn alert_shape(&self, a: &Alert) -> Shape {
        let m = |s: &str, f: &IDWriteTextFormat| measure(&self.dwrite, s, f);
        let trail = self.trail_w(&a.trail);
        if a.sub.is_empty() {
            let left = if a.sym == Sym::Battery { 18.0 } else { 44.0 };
            Shape { w: (left + m(&a.title, &self.fonts.label).ceil() + 2.0 + trail + 18.0).clamp(150.0, 420.0), h: 42.0, r: 20.0, s: 10.0 }
        } else {
            let t = m(&a.title, &self.fonts.label).max(m(&a.sub, &self.fonts.sub)).ceil() + 2.0;
            Shape { w: (58.0 + t.min(290.0) + trail + 24.0).clamp(210.0, 440.0), h: 54.0, r: 25.0, s: 10.0 }
        }
    }

    /// Colour of the dot for the microphone or the camera, as on the iPhone.
    fn privacy(&self) -> Option<Rgb> {
        if !self.opts.events.privacy { None } else if !self.status.cam.is_empty() { Some(GREEN) } else if !self.status.mic.is_empty() { Some(ORANGE) } else { None }
    }

    /// Window left edge and width (screen px), and the body's x inside the window (logical px). The body keeps
    /// its exact sub-pixel position: rounding it with the window would make the edges tremble as it grows.
    fn frame_x(&self) -> (i32, i32, f32) {
        let mut m = self.gw.x / 2.0 + self.gs.x.max(0.0) + 2.0 + PAD;
        if self.drop.p.x > 0.01 { m = m.max(self.gw.x / 2.0 + self.drop.gap + self.drop.w.x + 14.0); }
        let half = (m * self.scale).ceil();
        let cx = self.anchor_cx();
        let left = (cx - half).floor();
        (left as i32, 2 * half as i32 + 1, (cx - left) / self.scale - self.gw.x / 2.0)
    }
    fn body_x(&self) -> f32 { self.frame_x().2 }

    /// Left edge of the drop, relative to the body's.
    fn drop_x(&self) -> f32 {
        let d = mix(-self.drop.w.x, self.drop.gap, self.drop.p.x);
        if self.opts.position == "top-right" { -d - self.drop.w.x } else { self.gw.x + d }
    }

    /// Cover rectangle in the body (x, y, size, corner radius), derived from the shape alone.
    fn cover_rect(&self) -> (f32, f32, f32, f32) {
        let (w, h) = (self.gw.x, self.gh.x);
        let t = (h - PEEK.h) / (OPEN.h - PEEK.h);
        let (x, size, r) = if t < 0.0 { let k = h / PEEK.h; (9.0 * k, 38.0 * k, 11.0 * k) }
                           else { (mix(9.0, 18.0, t), mix(38.0, COVER, t), mix(11.0, 16.0, t)) };
        let size = size.min(w - 2.0 * x).max(0.0);
        (x, (h - size) / 2.0, size, r.min(size / 2.0))
    }

    fn bottom(&self) -> bool { self.opts.position == "bottom" }

    /// Screen x of the body's centre.
    fn anchor_cx(&self) -> f32 {
        let m = 32.0 * self.scale;
        let half = self.gw.x * self.scale / 2.0;
        match self.opts.position.as_str() {
            "top-left" => self.area.left as f32 + m + half,
            "top-right" => self.area.right as f32 - m - half,
            _ => (self.area.left + self.area.right) as f32 / 2.0,
        }
    }

    fn progress(&self) -> Option<f32> {
        if let Some((p, t)) = self.seek_preview { if t.elapsed() < Duration::from_millis(900) { return Some(p); } }
        (self.dur > 0.0).then(|| (self.pos / self.dur).clamp(0.0, 1.0) as f32)
    }

    /// Buttons at the top right of the player: recent tracks, then timer.
    fn history_x(&self) -> f32 { OPEN.w - 30.0 }
    fn clock_x(&self) -> f32 { if self.history.len() > 1 { OPEN.w - 60.0 } else { OPEN.w - 30.0 } }

    /// What is at (x, y), in body coordinates; `yd`: y for the drop, which has its own height.
    fn hit(&self, x: f32, y: f32, yd: f32) -> Hit {
        let dx = x - self.drop_x();
        if self.drop.p.x > 0.5 && self.drop.kind != Second::None && dx >= -3.0 && dx <= self.drop.w.x + 3.0 && yd <= self.drop.h.x + 2.0 { return Hit::Drop; }
        let inside = x >= 0.0 && x <= self.gw.x && y >= 0.0 && y <= self.gh.x + 2.0;
        if !inside { return Hit::None; }
        let near = |cx: f32, cy: f32, r: f32| (x - cx).abs() <= r && (y - cy).abs() <= r;
        let ready = self.a[self.view as usize] > 0.6;
        match self.view {
            View::Alert => return Hit::Alert,
            View::Done | View::Timer if ready => {
                return if near(44.0, 42.0, 24.0) { Hit::Main } else if near(98.0, 42.0, 24.0) { Hit::Second } else { Hit::Body };
            }
            View::Picker if ready => {
                if near(38.0, 46.0, 20.0) { return Hit::Minus; }
                if near(222.0, 46.0, 20.0) { return Hit::Plus; }
                if near(306.0, 46.0, 25.0) { return Hit::Start; }
                if (94.0..=130.0).contains(&y) {
                    let i = ((x - 20.0) / 63.5).floor();
                    if i >= 0.0 && (i as usize) < CHIPS.len() { return Hit::Chip(i as u8); }
                }
                return Hit::Body;
            }
            View::Home if ready => {
                if self.history.len() > 1 && near(HOME.w - 30.0, 24.0, 14.0) { return Hit::History; }
                for i in 0..4 {
                    let (cx, cy) = home_chip(i);
                    if x >= cx && x <= cx + 80.0 && y >= cy && y <= cy + 32.0 { return if i < 3 { Hit::Chip(i as u8) } else { Hit::Other }; }
                }
                return Hit::Body;
            }
            View::Player if ready => {}
            v if v == View::Player || self.page.is_some() => return Hit::Body,
            _ => return Hit::Line,
        }
        if self.history.len() > 1 && near(self.history_x(), 26.0, 14.0) { return Hit::History; }
        if near(self.clock_x(), 26.0, 14.0) { return Hit::Clock; }
        if self.view_hist {
            if x >= X0 - 6.0 && x <= X0 + COL_W + 6.0 && y >= HIST_Y {
                let i = ((y - HIST_Y) / HIST_ROW) as usize;
                if i < HIST_ROWS && i + 1 < self.history.len() { return Hit::Row(i as u8); }
            }
            return Hit::Body;
        }
        let cy = 112.0;
        if (y - cy).abs() <= 20.0 {
            for (h, cx) in [(Hit::Prev, X0 + 17.0), (Hit::Play, X0 + 62.0), (Hit::Next, X0 + 107.0)] {
                if (x - cx).abs() <= 20.0 { return h; }
            }
            if self.volume.is_some() && self.opts.show_volume && x >= X0 + 160.0 && x <= X0 + COL_W + 6.0 { return Hit::Volume; }
        }
        if self.dur > 0.0 && x >= X0 - 4.0 && x <= X0 + COL_W + 4.0 && (y - 140.0).abs() <= 9.0 { return Hit::Bar; }
        Hit::Body
    }

    // ---- mouse (window messages) ----
    pub fn mouse(&mut self, msg: u32, wp: WPARAM, lp: LPARAM) -> bool {
        let (px, py) = ((lp.0 & 0xffff) as i16 as f32, ((lp.0 >> 16) & 0xffff) as i16 as f32);
        let from = |h: f32| if self.bottom() { py / self.scale - (self.last_th - h) } else { py / self.scale };
        let (y, yd) = (from(self.gh.x), from(self.drop.h.x));
        let x = px / self.scale - self.body_x();
        unsafe {
            match msg {
                WM_SETCURSOR => {
                    let hand = !matches!(self.hover, Hit::None | Hit::Body);
                    SetCursor(LoadCursorW(None, if hand { IDC_HAND } else { IDC_ARROW }).unwrap_or_default());
                    true
                }
                WM_MOUSEMOVE => {
                    let mut tme = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE,
                                                    hwndTrack: self.hwnd, dwHoverTime: 0 };
                    let _ = TrackMouseEvent(&mut tme);
                    match self.press {
                        Hit::Volume => self.set_volume((x - (X0 + 182.0)) / (COL_W - 182.0)),
                        Hit::Bar => self.seek_preview = Some((((x - X0) / COL_W).clamp(0.0, 1.0), Instant::now())),
                        _ => self.hover = if self.hover_off { Hit::None } else { self.hit(x, y, yd) },
                    }
                    true
                }
                WM_MOUSELEAVE => { if self.press == Hit::None { self.hover = Hit::None; } true }
                WM_LBUTTONDOWN => {
                    // a double click on "5 min" must not pause the timer it just started
                    let h = if self.hover_off { Hit::None } else { self.hit(x, y, yd) };
                    self.press = h;
                    let _ = SetCapture(self.hwnd);
                    match h {
                        Hit::Volume => self.set_volume((x - (X0 + 182.0)) / (COL_W - 182.0)),
                        Hit::Bar => self.seek_preview = Some((((x - X0) / COL_W).clamp(0.0, 1.0), Instant::now())),
                        _ => {}
                    }
                    true
                }
                WM_LBUTTONUP => {
                    let _ = ReleaseCapture();
                    let pressed = std::mem::replace(&mut self.press, Hit::None);
                    if pressed == Hit::Bar {
                        let f = ((x - X0) / COL_W).clamp(0.0, 1.0);
                        self.seek_preview = Some((f, Instant::now()));
                        self.pending_actions.push(Action::Seek(f));
                    } else if pressed != Hit::None && pressed == self.hit(x, y, yd) { self.click(pressed); }
                    true
                }
                WM_MBUTTONUP => { self.pending_actions.push(Action::Next); true }
                WM_RBUTTONUP => { self.pending_actions.push(Action::Menu); true }
                WM_MOUSEWHEEL => {
                    let delta = ((wp.0 >> 16) & 0xffff) as i16 as f32 / 120.0;
                    if self.view == View::Picker { self.step_pick(if delta > 0.0 { 1 } else { -1 }); }
                    else { self.set_volume(self.vol + delta * 0.02); }
                    true
                }
                _ => false,
            }
        }
    }

    /// One minute at a time up to 10, then five.
    fn step_pick(&mut self, d: i32) {
        let p = self.pick as i32;
        let n = if p + d.min(0) < 10 { p + d } else { (p + 5 * d) / 5 * 5 };
        self.pick = n.clamp(1, 180) as u32;
    }

    fn click(&mut self, h: Hit) {
        let act = &mut self.pending_actions;
        match (h, self.view) {
            (Hit::Prev, _) => act.push(Action::Prev),
            (Hit::Next, _) => act.push(Action::Next),
            (Hit::Play, _) => act.push(Action::PlayPause),
            (Hit::Line, View::Compact) if self.timer.is_some() => {
                if self.timer.as_ref().map_or(false, |t| t.done.is_some()) { self.cancel_timer(); } else { self.toggle_timer(); }
            }
            (Hit::Line, _) => act.push(Action::PlayPause),
            (Hit::Row(i), _) => act.push(Action::Search(i as usize + 1)),
            (Hit::History, View::Home) => { self.view_hist = true; self.go(View::Player); }
            (Hit::History, _) => self.view_hist = !self.view_hist,
            (Hit::Clock, _) => self.go(if self.timer.is_some() { View::Timer } else { View::Picker }),
            (Hit::Other, _) => self.go(View::Picker),
            (Hit::Drop, _) => { let v = self.page_for(true); self.go(v); }
            (Hit::Alert, _) => {
                if let Some(Target::Folder(_) | Target::Reveal(_) | Target::Uri(_)) = self.alert.as_ref().and_then(|a| a.a.open.as_ref()) {
                    let t = self.alert.as_ref().unwrap().a.open.clone().unwrap();
                    act.push(Action::Open(t));
                }
                self.queue.cur = None;
                self.hover_off = true;
            }
            (Hit::Main, View::Timer) => self.toggle_timer(),
            (Hit::Main, _) | (Hit::Second, View::Timer) => self.cancel_timer(),
            (Hit::Second, _) => { let t = self.tv.total; self.start_timer(t); }
            (Hit::Body, View::Done) => act.push(Action::Silence),
            (Hit::Chip(i), v) => {
                let m = if v == View::Home { HOME_CHIPS.get(i as usize) } else { CHIPS.get(i as usize) };
                if let Some(m) = m { self.start_timer(*m as f64 * 60.0); }
            }
            (Hit::Minus, _) => self.step_pick(-1),
            (Hit::Plus, _) => self.step_pick(1),
            (Hit::Start, _) => self.start_timer(self.pick as f64 * 60.0),
            _ => {}
        }
    }

    // ---- per tick ----
    /// Advances the animation and repaints if needed. Returns the delay before the next tick.
    pub fn tick(&mut self) -> Duration {
        let now = Instant::now();
        let dt = now.duration_since(self.last).as_secs_f32().clamp(0.001, 0.05);
        self.last = now;

        // The timer rings even when the island is hidden.
        let t = unix();
        if self.timer.as_mut().map_or(false, |x| x.ring(t)) {
            self.store_timer();
            self.pending_actions.push(Action::TimerDone);
            if self.press == Hit::None { self.page = None; }
            self.queue.push(What::Done, now, self.page.is_some());
        }

        // It must last a little: some windows cover the screen just while they open.
        if !crate::desktop::foreground_fullscreen(&self.mon, self.hwnd) { self.full_since = None; }
        else if self.full_since.is_none() { self.full_since = Some(now); }
        let full = self.full_since.map_or(false, |t| now.duration_since(t) >= Duration::from_millis(300));
        if full || !self.enabled { self.queue.only_urgent(); }
        if !self.enabled || (full && (!self.queue.urgent() || presenting())) {
            if self.shown {
                unsafe { let _ = ShowWindow(self.hwnd, SW_HIDE); }
                self.shown = false;
                // it will come back from the line
                let r = rest(self.playing);
                (self.gw, self.gh, self.gr, self.gs, self.drop.p) = (Spring::new(r.w), Spring::new(r.h), Spring::new(r.r), Spring::new(r.s), Spring::new(0.0));
                (self.a, self.cov_a) = ([0.0; VIEWS], 0.0);
            }
            crate::popups::arm(false);
            (self.page, self.view, self.dwell, self.press) = (None, View::Rest, None, Hit::None);
            return Duration::from_millis(100);
        }

        // Volume changed (keyboard, Windows, another app or us)
        let hide = self.opts.hide_windows_volume;
        crate::popups::arm(hide && self.opts.pop_on_volume);
        let n = vol_count(&self.vol_changes);
        if n != self.vol_seen {
            self.vol_seen = n;
            self.read_volume();
            if self.opts.pop_on_volume { self.vol_at = Some(now); }
            if self.opts.pop_on_volume && self.press == Hit::None { self.queue.push(What::Volume, now, self.page.is_some()); }
        }

        // It may be open already, for the brightness (popups.rs only sees it open).
        let since = self.vol_at.map_or(f32::MAX, |t| now.duration_since(t).as_secs_f32());
        if since < 3.0 && hide { crate::desktop::hide_volume_popup(); }

        let mut held = false;
        if self.demo.is_some() { self.play_demo(); } else { held = self.follow_mouse(now); }
        self.queue.tick(now, self.page.is_some(), held);
        self.choose_view(now, t);
        self.animate(dt, held);

        // Repaint only when something visible changed (software rendering + window update cost).
        let key = self.visual_key();
        if key != self.painted || !self.shown {
            self.painted = key;
            self.paint();
        }

        let target = self.shape(self.view);
        let moving = !(self.gw.settled(target.w) && self.gh.settled(target.h) && self.gs.settled(target.s))
            || self.a.iter().chain([&self.cov_a, &self.ghost_a, &self.drop.a, &self.hist_t]).any(|a| *a > 0.002 && *a < 0.998)
            || self.lyric_t < 1.0 || self.alert_t < 1.0 || self.dwell.is_some()
            || !self.drop.p.settled_unit() || self.alert.as_ref().map_or(false, |a| a.at.elapsed() < Duration::from_millis(1200));
        if moving || since < 0.3 { Duration::from_millis(8) }
        else if self.roll_t < 1.0 { Duration::from_millis(16) } // digits, every second: small, so cheaper
        else if self.view != View::Rest || self.playing { Duration::from_millis(33) } // the line breathes with the bass
        else { Duration::from_millis(50) }
    }

    /// Opens, closes and holds according to the mouse. True while it rests on an alert.
    fn follow_mouse(&mut self, now: Instant) -> bool {
        // A button held elsewhere: a window or a file is being dragged, stay out of the way.
        let (p, down) = mouse_state();
        let busy = down && self.press == Hit::None;
        let k = self.scale;
        let cx = self.anchor_cx();
        // distance from the edge the island hangs from
        let fy = if self.bottom() { (self.area.bottom - 1 - p.y) as f32 } else { (p.y - self.area.top) as f32 };
        let fx = p.x as f32;
        let near = |half: f32, below: f32| (fx - cx).abs() <= half * k && fy >= -1.0 && fy <= below * k;
        let (w, h) = (self.gw.x, self.gh.x.max(REST_H));
        let dl = cx + (self.drop_x() - w / 2.0) * k;
        let on_drop = self.drop.p.x > 0.5 && matches!(self.drop.kind, Second::Cover | Second::Timer)
            && fx >= dl - 5.0 * k && fx <= dl + (self.drop.w.x + 5.0) * k && fy >= -1.0 && fy <= (self.drop.h.x + 6.0) * k;

        // Something popped up under a mouse that was already there, probably on a tab or a title bar: it lets
        // the clicks through and turns translucent until the mouse moves away.
        let target = self.shape(self.view);
        if self.hover_off {
            if !near(w.max(target.w) / 2.0 + 8.0, h.max(target.h) + 6.0) && !on_drop { self.hover_off = false; self.ghost = false; }
            else if !matches!(self.view, View::Peek | View::Volume | View::Alert | View::Done) { self.ghost = false; }
            self.dwell = None;
            return false;
        }

        if let Some(page) = self.page {
            if near(w / 2.0 + 12.0, h + 12.0) || on_drop { self.leave = None; self.grace = None; }
            else if self.press != Hit::None || self.grace.map_or(false, |g| now < g) { self.leave = None; }
            else if now.duration_since(*self.leave.get_or_insert(now)) > Duration::from_millis(400) {
                (self.page, self.leave, self.hover) = (None, None, Hit::None);
            }
            if page == View::Timer && self.timer.is_none() { self.page = None; }
            return false;
        }

        let on_shape = near(w / 2.0 + 8.0, h + 6.0);
        let edge = near(130.0, 1.0);
        if matches!(self.view, View::Alert | View::Done) && !on_drop {
            self.dwell = None;
            return on_shape && !busy;
        }
        if (edge || on_shape || on_drop) && !busy {
            let od = self.opts.open_delay_ms.clamp(0, 2000) as u64;
            let d = if edge { od * 4 / 5 } else { od };
            if now.duration_since(*self.dwell.get_or_insert(now)) >= Duration::from_millis(d) {
                let page = self.page_for(on_drop);
                self.dwell = None;
                self.leave = None;
                if self.timer.as_ref().map_or(false, |t| t.done.is_some()) && page == View::Timer { self.queue.show_held(What::Done, now); self.invited = true; }
                else {
                    self.page = Some(page);
                    self.queue.cur = None;
                    self.view_hist = false;
                }
            }
        } else { self.dwell = None; }
        on_shape && !busy
    }

    fn choose_view(&mut self, now: Instant, t: f64) {
        // the timer, as displayed
        if let Some(x) = &self.timer {
            let text = if x.done.is_some() { "0:00".to_string() } else { x.text(t) };
            if text != self.tv.text {
                self.roll_old = std::mem::replace(&mut self.tv.text, text.clone());
                // a new timer appears at once; a running one rolls
                self.roll_t = if self.pill_timer && self.view != View::Rest { 0.0 } else { 1.0 };
            }
            self.tv = TimerView { text, frac: (x.left(t) / x.total) as f32, paused: x.is_paused(), done: x.done, total: x.total };
        }
        // an alert that changes while it is shown crossfades
        if let Some(Showing { what: What::Event(a), .. }) = &self.queue.cur {
            if self.alert.as_ref().map_or(true, |v| v.a != *a) || self.view != View::Alert {
                let same = self.view == View::Alert && self.alert.as_ref().map_or(false, |v| v.a.key == a.key && v.a.sym == a.sym && v.a.title == a.title);
                let shape = self.alert_shape(a);
                let new = AlertView { a: a.clone(), shape, at: if same { self.alert.as_ref().unwrap().at } else { now } };
                if !same { self.moments.push(Moment::Alert(a.clone())); }
                let old = self.alert.replace(new);
                if self.view == View::Alert && !same { self.alert_old = old; self.alert_t = 0.0; } else { self.alert_t = 1.0; self.alert_old = None; }
            }
        }
        let base = if self.timer.is_some() || (self.opts.compact && self.playing) { View::Compact } else { View::Rest };
        let view = match (self.page, &self.queue.cur) {
            (Some(p), _) => p,
            (None, Some(s)) => match s.what { What::Track => View::Peek, What::Volume => View::Volume, What::Event(_) => View::Alert, What::Done => View::Done },
            _ => base,
        };
        if view == View::Compact { self.pill_timer = self.timer.is_some(); }
        if view != self.view {
            // opened by itself under the mouse?
            if !std::mem::take(&mut self.invited) && self.page.is_none() && matches!(self.view, View::Rest | View::Compact) && !matches!(view, View::Rest | View::Compact)
                && self.dwell.is_none() && !self.hover_off && self.demo.is_none() {
                let s = self.shape(view);
                let p = mouse_state().0;
                let fy = if self.bottom() { (self.area.bottom - 1 - p.y) as f32 } else { (p.y - self.area.top) as f32 };
                if (p.x as f32 - self.anchor_cx()).abs() <= (s.w / 2.0 + 8.0) * self.scale && fy >= -1.0 && fy <= (s.h + 6.0) * self.scale {
                    self.hover_off = true;
                    self.ghost = true;
                }
            }
            // The wallpaper feels it (an alert has its own wave; the volume moves too often).
            if ![View::Alert, View::Volume].contains(&view) && self.view != View::Volume {
                self.moments.push(Moment::Shape(self.shape(view).h - self.shape(self.view).h));
            }
            self.view = view;
        }
        // the second activity
        let before = self.drop.kind;
        let timer = self.timer.is_some();
        self.drop.kind = match view {
            View::Compact | View::Timer | View::Done if timer && (self.playing || (view == View::Timer && self.session)) => Second::Cover,
            View::Peek | View::Volume | View::Alert if timer => Second::Timer,
            View::Rest => if !self.opts.events.privacy { Second::None } else if !self.status.cam.is_empty() { Second::Cam }
                          else if !self.status.mic.is_empty() { Second::Mic } else { Second::None },
            _ => Second::None,
        };
        if before == Second::None && matches!(self.drop.kind, Second::Cover | Second::Timer) {
            let side = if self.opts.position == "top-right" { -1.0 } else { 1.0 };
            self.moments.push(Moment::Drop(self.anchor_cx() + side * (self.shape(view).w / 2.0 + 29.0) * self.scale));
        }
    }

    fn animate(&mut self, dt: f32, held: bool) {
        let mut target = self.shape(self.view);
        // The mouse is on it but it isn't open yet: it swells a little, as if it felt the touch.
        if (self.dwell.is_some() || held) && self.page.is_none() {
            if self.view == View::Rest { target.w += 26.0; target.h += 5.0; target.r = 5.0; target.s = 4.0; }
            else { target.w += 8.0; target.h += 3.0; }
        }
        // Growing: a soft bounce, the width slightly ahead. Shrinking: longer and almost without bounce, the
        // height slightly ahead so that it goes through a pill. Speeds carry over when the target changes.
        if (target.h - self.tgt_h).abs() > 0.1 { self.grow = target.h > self.tgt_h; self.tgt_h = target.h; }
        let ((rw, zw), (rh, zh)) = if self.calm { ((0.40, 1.0), (0.40, 1.0)) } else if self.grow { ((0.47, 0.79), (0.54, 0.77)) } else { ((0.55, 0.90), (0.48, 0.92)) };
        self.gw.to(target.w, dt, rw, zw);
        self.gh.to(target.h, dt, rh, zh);
        self.gr.to(target.r, dt, rh, 0.95);
        let neck = target.s + (self.gh.v.abs() * 0.008).min(6.0);
        self.gs.to(neck, dt, rh, 0.95);
        self.gh.x = self.gh.x.max(2.0);
        self.gw.x = self.gw.x.max(20.0);
        let fade = |v: &mut f32, on: bool| ease(v, if on { 1.0 } else { 0.0 }, dt, if on { 0.10 } else { 0.07 });
        for i in 0..VIEWS { fade(&mut self.a[i], i == self.view as usize); }
        fade(&mut self.cov_a, matches!(self.view, View::Player | View::Peek) || (self.view == View::Compact && !self.pill_timer));

        // The drop comes out of the side, and goes back into it.
        let d = &mut self.drop;
        let (out, w, h) = match d.kind { Second::None => (0.0, d.w.x, d.h.x), Second::Mic | Second::Cam => (1.0, 12.0, REST_H), _ => (1.0, COMPACT_H, COMPACT_H) };
        if d.p.x < 0.05 && d.kind != Second::None { (d.w.x, d.h.x) = (w, h.min(self.gh.x)); }
        d.p.to(out, dt, if out > 0.5 { 0.52 } else { 0.40 }, if self.calm { 1.0 } else if out > 0.5 { 0.72 } else { 0.95 });
        d.w.to(w, dt, 0.45, 0.85);
        d.h.to(h, dt, 0.45, 0.85);
        ease(&mut d.gap, if h > 20.0 { 13.0 } else { 5.0 }, dt, 0.10);
        let round = matches!(d.kind, Second::Cover | Second::Timer);
        if d.shown != d.kind && d.a < 0.04 { d.shown = d.kind; }
        fade(&mut d.a, round && d.shown == d.kind);

        ease(&mut self.ghost_a, if self.ghost { 0.42 } else { 1.0 }, dt, 0.12);
        if (self.ghost_a - 1.0).abs() < 0.004 { self.ghost_a = 1.0; }
        if self.ghost && self.ghost_a < 0.424 { self.ghost_a = 0.42; }
        self.set_through(self.ghost);

        for i in 0..3 { self.line[i] += (self.line_t[i] - self.line[i]) * (1.0 - (-dt / 0.5).exp()); }
        if self.lyric != self.lyric_shown {
            self.lyric_old = std::mem::replace(&mut self.lyric_shown, self.lyric.clone());
            self.lyric_t = 0.0;
        }
        // While it closes, the page on screen stays as it is and leaves with the shape.
        if self.view == View::Player { ease(&mut self.hist_t, if self.view_hist { 1.0 } else { 0.0 }, dt, 0.09); }
        else if self.a[View::Player as usize] < 0.01 { self.hist_t = 0.0; self.view_hist = false; }
        if self.lyric_t < 1.0 { self.lyric_t = (self.lyric_t + dt / 0.3).min(1.0); }
        if self.roll_t < 1.0 { self.roll_t = (self.roll_t + dt / 0.28).min(1.0); }
        if self.alert_t < 1.0 { self.alert_t = (self.alert_t + dt / 0.25).min(1.0); if self.alert_t >= 1.0 { self.alert_old = None; } }
    }

    /// Lets the mouse through the whole window.
    fn set_through(&mut self, on: bool) {
        if on == self.through { return; }
        self.through = on;
        unsafe {
            let s = GetWindowLongPtrW(self.hwnd, GWL_EXSTYLE);
            let t = WS_EX_TRANSPARENT.0 as isize;
            SetWindowLongPtrW(self.hwnd, GWL_EXSTYLE, if on { s | t } else { s & !t });
        }
    }

    /// Starts the scripted tour at this time (s).
    pub fn start_demo(&mut self, from: f32) {
        self.demo = Instant::now().checked_sub(Duration::from_secs_f32(from));
        self.demo_step = DEMO_STEPS.iter().position(|s| *s >= from).unwrap_or(DEMO_STEPS.len());
        (self.playing, self.session, self.timer) = (from > 0.0, from > 0.0, None);
        self.status.battery = Some(Power { pct: 82, ac: true, charging: true });
        self.status.headset = Some(70);
    }

    /// Scripted tour of the island (--demo-island [from]).
    fn play_demo(&mut self) {
        let t = self.demo.map_or(0.0, |d| d.elapsed().as_secs_f32());
        if self.title.is_empty() { self.title = "Titre du morceau".into(); self.artist = "Nom de l'artiste".into(); }
        while self.demo_step < DEMO_STEPS.len() && t >= DEMO_STEPS[self.demo_step] {
            let bat = |pct, charging| Trail::Battery { pct, charging };
            let ev = |i: &mut Island, a: Alert| i.queue.push(What::Event(a), Instant::now(), false);
            match self.demo_step {
                0 => ev(self, Alert::new(Kind::Battery, "battery", Sym::Battery, GREEN, "En charge").trail(bat(82, true))),
                1 => ev(self, Alert::new(Kind::Audio, "audio", Sym::Headphones, WHITE, "WH-1000XM4").trail(Trail::Ring(70))),
                2 => ev(self, Alert::new(Kind::Downloads, "download", Sym::Download, BLUE, "Téléchargement terminé").sub("vacances-2026.zip")),
                3 => ev(self, Alert::new(Kind::Battery, "battery", Sym::Battery, RED, "Batterie faible").trail(bat(10, false))),
                4 => { ev(self, Alert::new(Kind::Privacy, "privacy", Sym::Camera, GREEN, "Caméra et micro utilisés").sub("Microsoft Teams"));
                       self.status.cam = vec!["Microsoft Teams".into()]; }
                5 => self.page = Some(View::Home),
                6 => { self.status.cam.clear(); self.page = Some(View::Picker); }
                7 => { self.playing = true; self.session = true; self.start_timer(12.4); }
                8 => self.page = Some(View::Timer),
                9 => self.page = None,
                10 => ev(self, Alert::new(Kind::Network, "network", Sym::Wifi, BLUE, "De nouveau en ligne").trail(Trail::Text("Maison".into()))),
                11 => self.page = Some(View::Player),
                12 => self.page = None,
                14 => self.cancel_timer(),
                15 => self.queue.push(What::Volume, Instant::now(), false),
                16 => self.status.mic = vec!["Discord".into()],
                17 => { self.status.mic.clear(); self.queue.push(What::Track, Instant::now(), false); }
                18 => self.opts.compact = true,
                19 => self.queue.push(What::Volume, Instant::now(), false),
                20 => self.page = Some(View::Player),
                21 => self.page = None,
                22 => self.opts.compact = false,
                _ => {}
            }
            self.demo_step += 1;
        }
        self.hover_off = false;
    }

    /// Hash of everything that changes the picture, quantised to what can be seen.
    fn visual_key(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        let q = |v: f32, k: f32| (v * k).round() as i32;
        let d = &self.drop;
        for v in [q(self.gw.x, 8.0), q(self.gh.x, 8.0), q(self.gr.x, 4.0), q(self.gs.x, 8.0), q(self.gh.v, 0.05), q(self.cov_a, 255.0),
                  q(self.vol, 1000.0), q(self.lyric_t, 60.0), q(self.ghost_a, 255.0), q(self.hist_t, 255.0), q(self.roll_t, 60.0), q(self.alert_t, 60.0),
                  q(d.p.x, 200.0), q(d.w.x, 8.0), q(d.h.x, 8.0), q(d.gap, 8.0), q(d.a, 255.0),
                  q(self.line[0], 255.0), q(self.line[1], 255.0), q(self.line[2], 255.0)] { v.hash(&mut h); }
        for a in self.a { q(a, 255.0).hash(&mut h); }
        let vis = |v: View| self.a[v as usize] > 0.004;
        (self.view, self.hover, self.press, self.playing, self.muted, self.cover.is_some(), d.shown, d.kind).hash(&mut h);
        self.privacy().map(|c| q(c[0], 255.0)).hash(&mut h);
        if self.hist_t > 0.004 { for e in self.history.iter().take(HIST_ROWS + 1) { (&e.title, crate::history::ago(e.at)).hash(&mut h); } }
        if vis(View::Player) {
            (&self.title, &self.artist, &self.lyric_shown, &self.lyric_old).hash(&mut h);
            self.progress().map(|p| q(p, COL_W * self.scale)).hash(&mut h);
            (self.pos as i64, self.dur as i64).hash(&mut h); // time labels
        }
        if vis(View::Peek) || (vis(View::Compact) && !self.pill_timer) {
            (&self.title, &self.artist).hash(&mut h);
            for v in self.spectrum { q(v, 34.0).hash(&mut h); }
        }
        if vis(View::Compact) || vis(View::Timer) || vis(View::Done) || vis(View::Player) || d.a > 0.004 {
            (&self.tv.text, self.tv.paused, self.tv.done.is_some(), q(self.tv.frac, 240.0)).hash(&mut h);
        }
        if vis(View::Done) { (self.pulse(), ((unix() - self.tv.done.unwrap_or(0.0)) / 60.0) as i64).hash(&mut h); }
        if vis(View::Picker) { self.pick.hash(&mut h); }
        if vis(View::Home) {
            date_text().hash(&mut h);
            (self.status.battery.map(|b| (b.pct, b.charging)), self.status.headset, &self.status.mic, &self.status.cam).hash(&mut h);
        }
        if let Some(a) = self.alert.as_ref().filter(|_| vis(View::Alert)) {
            (&a.a.title, &a.a.sub, q(a.at.elapsed().as_secs_f32().min(1.2), 90.0)).hash(&mut h);
            if let Trail::Ring(p) | Trail::Battery { pct: p, .. } = a.a.trail { p.hash(&mut h); }
        }
        if self.gh.x < 30.0 && self.playing { q(self.bass, 40.0).hash(&mut h); } // breathing line
        h.finish()
    }

    /// Blink of the timer that rings, in steps (0..=16); steady after a minute.
    fn pulse(&self) -> i32 {
        let t = unix() - self.tv.done.unwrap_or(0.0);
        if t > 60.0 { 16 } else { (8.0 + 8.0 * (t * std::f64::consts::TAU / 1.1).cos()).round() as i32 }
    }

    /// Outline: flows out of the screen edge through concave shoulders (`s`), down to corners whose curvature
    /// builds up progressively. `belly` bulges the bottom edge with the speed.
    fn shape_path(&self, l: f32, w: f32, h: f32, r: f32, s: f32, belly: f32) -> Option<ID2D1PathGeometry> {
        unsafe {
            let g = self.factory.CreatePathGeometry().ok()?;
            let sink = g.Open().ok()?;
            let r = r.min(h * 0.9).min(w / 2.0).max(0.1);
            // The corner starts at 1.4 r instead of r; `a` keeps its middle where the circle's would be.
            let e = (1.4 * r).min(w / 2.0).min(h * 0.95);
            let a = ((2.343 * r - e) / 3.0).clamp(0.0, e);
            let s = s.min(h - e).max(0.0);
            let rgt = l + w;
            let bez = |p1: (f32, f32), p2: (f32, f32), p3: (f32, f32)| {
                sink.AddBezier(&D2D1_BEZIER_SEGMENT { point1: pt(p1.0, p1.1), point2: pt(p2.0, p2.1), point3: pt(p3.0, p3.1) });
            };
            sink.BeginFigure(pt(l - s, -1.0), D2D1_FIGURE_BEGIN_FILLED);
            sink.AddLine(pt(l - s, 0.0));
            if s > 0.1 { bez((l - s * 0.45, 0.0), (l, s * 0.45), (l, s)); }
            sink.AddLine(pt(l, h - e));
            bez((l, h - a), (l + a, h), (l + e, h));
            let span = w - 2.0 * e;
            if belly.abs() > 0.05 && span > 1.0 {
                // flat where it meets the corners and in the middle: no visible joint
                let (mid, q) = (l + w / 2.0, span * 0.22);
                bez((l + e + q, h), (mid - q, h + belly), (mid, h + belly));
                bez((mid + q, h + belly), (rgt - e - q, h), (rgt - e, h));
            } else {
                sink.AddLine(pt(rgt - e, h));
            }
            bez((rgt - a, h), (rgt, h - a), (rgt, h - e));
            sink.AddLine(pt(rgt, s));
            if s > 0.1 { bez((rgt, s * 0.45), (rgt + s * 0.45, 0.0), (rgt + s, 0.0)); }
            sink.AddLine(pt(rgt + s, -1.0));
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            sink.Close().ok()?;
            Some(g)
        }
    }

    /// Draws a group of content laid out for a `size` body, scaled by `k` with its origin at (x, y). `blur`
    /// (0..1) puts it out of focus: it is drawn in a smaller bitmap, then enlarged.
    fn group(&self, rt: &ID2D1RenderTarget, size: Shape, (x, y, k): (f32, f32, f32), blur: f32, draw: impl Fn(&ID2D1RenderTarget)) {
        let m = Matrix3x2 { M11: k, M12: 0.0, M21: 0.0, M22: k, M31: x, M32: y };
        unsafe {
            if blur > 0.03 {
                let d = 1.0 + 5.0 * blur.min(1.0);
                let px = D2D_SIZE_U { width: (size.w * self.scale / d).ceil() as u32, height: (size.h * self.scale / d).ceil() as u32 };
                let dip = D2D_SIZE_F { width: size.w, height: size.h };
                if let Ok(layer) = rt.CreateCompatibleRenderTarget(Some(&dip), Some(&px), None, D2D1_COMPATIBLE_RENDER_TARGET_OPTIONS_NONE) {
                    layer.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
                    layer.BeginDraw();
                    layer.Clear(Some(&D2D1_COLOR_F::default()));
                    draw(&layer);
                    if layer.EndDraw(None, None).is_ok() {
                        if let Ok(bmp) = layer.GetBitmap() {
                            rt.SetTransform(&m);
                            rt.DrawBitmap(&bmp, Some(&rect(0.0, 0.0, size.w, size.h)), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None);
                        }
                    }
                    return;
                }
            }
            rt.SetTransform(&m);
            draw(rt);
        }
    }

    fn paint(&mut self) {
        let (w, h, r, s) = (self.gw.x, self.gh.x, self.gr.x, self.gs.x.max(0.0));
        let ripple = if h < 12.0 && self.playing { 1.5 * self.bass.min(1.0) } else { 0.0 }; // the line ripples on the bass
        let belly = (self.gh.v * 0.010).clamp(-2.5, 6.0) * sm(10.0, 60.0, h) + ripple;
        let (left, pw, l) = self.frame_x();
        let dropped = self.drop.p.x > 0.01;
        let dh = self.drop.h.x;
        let th = h.max(REST_H).max(if dropped { dh } else { 0.0 }) + belly.max(0.0) + 3.0;
        let rt: ID2D1RenderTarget = self.rt.cast().unwrap();
        unsafe {
            rt.BeginDraw();
            let bottom = self.bottom();
            let ident = Matrix3x2::identity();
            // only the part that goes to the screen
            rt.SetTransform(&ident);
            rt.PushAxisAlignedClip(&rect(0.0, 0.0, pw as f32 / self.scale + 1.0, th + 1.0), D2D1_ANTIALIAS_MODE_ALIASED);
            // At the bottom of the screen the drop rises from the edge: the shape is mirrored, the content is not.
            if bottom { rt.SetTransform(&Matrix3x2 { M11: 1.0, M12: 0.0, M21: 0.0, M22: -1.0, M31: 0.0, M32: th }); }
            else { rt.SetTransform(&ident); }
            rt.Clear(Some(&D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.0 }));
            let pen = Pen { rt: &rt, fac: &self.factory, f: &self.fonts, dw: &self.dwrite };
            let opacity = self.opts.opacity.clamp(0.3, 1.0);

            // The bodies: a bright line at rest, pure black once they grow, with a hair of light on the edge.
            let body = |g: &ID2D1Geometry, h: f32, line: Rgb, breath: f32| {
                let k = sm(6.0, 26.0, h);
                rt.FillGeometry(g, &pen.solid(lerp3(line, [0.0; 3], k), mix(breath, 1.0, k) * opacity), None);
                if k > 0.0 { rt.DrawGeometry(g, &pen.white(0.09 * k), 1.0, None); }
            };
            let dx = l + self.drop_x();
            let breath = if self.playing { 0.7 + 0.3 * self.bass.min(1.0) } else { 0.35 };
            let main: Option<ID2D1Geometry> = self.shape_path(l, w, h, r, s, belly).and_then(|g| g.cast().ok());
            let drop: Option<ID2D1Geometry> = if !dropped { None } else {
                self.shape_path(dx, self.drop.w.x, dh, (dh * 0.47).min(15.0), 8.0 * sm(8.0, 30.0, dh), 0.0).and_then(|g| g.cast().ok())
            };
            match (main, drop) {
                (Some(m), Some(d)) => {
                    let dash = match self.drop.kind { Second::Cam => Some(GREEN), Second::Mic => Some(ORANGE), _ => None };
                    // two drops of the same matter: one outline while they touch
                    let one = if dash.is_some() { None } else { union(&self.factory, &m, &d) };
                    match one {
                        Some(g) => body(&g, h.max(dh), self.line, breath),
                        None => { body(&d, dh, dash.unwrap_or(self.line), 1.0); body(&m, h, self.line, breath); }
                    }
                }
                (Some(m), None) => body(&m, h, self.line, breath),
                _ => {}
            }

            // ---- the drop's content ----
            if dropped && self.drop.a > 0.004 {
                let k = (dh / COMPACT_H).min(self.drop.w.x / COMPACT_H);
                let (cx, cy, a) = (dx + self.drop.w.x / 2.0, if bottom { th - dh / 2.0 } else { dh / 2.0 }, self.drop.a * sm(0.35, 0.9, self.drop.p.x));
                rt.SetTransform(&ident);
                if self.drop.shown == Second::Cover { self.paint_cover(&pen, cx - 11.0 * k, cy - 11.0 * k, 22.0 * k, 11.0 * k, a * if self.playing { 1.0 } else { 0.55 }); }
                else { pen.ring(cx, cy, 8.0 * k, 3.0 * k, self.tv.frac, ORANGE, a * if self.tv.paused { 0.55 } else { 1.0 }); }
            }

            let top = if bottom { th - h } else { 0.0 };
            rt.SetTransform(&Matrix3x2::translation(l, top));
            rt.PushAxisAlignedClip(&rect(0.0, 0.0, w, h), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);

            // ---- cover: one element from the pill to the player ----
            let (cx, cy, cs, cr) = self.cover_rect();
            let ca = self.cov_a * sm(8.0, 30.0, h);
            if ca > 0.004 { self.paint_cover(&pen, cx, cy, cs, cr, ca); }

            // The player's texts stay attached to the cover's right edge (`edge` in their layout).
            let place = |size: Shape, edge: f32, lo: f32, hi: f32| {
                let k = (w / size.w).min(h / size.h).clamp(lo, hi);
                (l + cx + cs - edge * k, top + (h - size.h * k) / 2.0, k)
            };
            let oa = self.a[View::Player as usize];
            let openness = ((h - REST_H) / (OPEN.h - REST_H)).min(w / OPEN.w).clamp(0.0, 1.0);
            if oa > 0.004 {
                let blur = 1.0 - sm(0.1, 0.9, oa) * sm(0.35, 0.95, openness);
                self.group(&rt, OPEN, place(OPEN, 18.0 + COVER, 0.45, 1.05), blur, |rt| self.paint_player(&Pen { rt, ..pen }, oa, openness));
            }
            let pa = self.a[View::Peek as usize] * sm(16.0, 48.0, h) * sm(0.35, 0.85, w / PEEK.w) * (1.0 - oa).powi(3);
            if pa > 0.004 {
                // when it opens, the title grows towards the player's
                self.group(&rt, PEEK, place(PEEK, 47.0, 0.4, 1.35), 1.0 - sm(0.1, 0.9, pa), |rt| self.paint_peek(&Pen { rt, ..pen }, pa));
            }

            // The other views are centred and scale with the shape.
            for v in [View::Compact, View::Volume, View::Alert, View::Done, View::Timer, View::Picker, View::Home] {
                let size = self.shape(v);
                // Their content waits until the shape is about their size, growing or shrinking.
                let a = self.a[v as usize] * sm(0.38, 0.90, (w / size.w).min(h / size.h)) * (1.0 - sm(1.3, 2.2, h / size.h));
                if a <= 0.004 { continue; }
                let k = (w / size.w).min(h / size.h).clamp(0.4, 1.12);
                let at = (l + (w - size.w * k) / 2.0, top + (h - size.h * k) / 2.0, k);
                self.group(&rt, size, at, 1.0 - sm(0.1, 0.9, a), |rt| {
                    let p = &Pen { rt, ..pen };
                    match v {
                        View::Compact => self.paint_compact(p, size.w, a),
                        View::Volume => self.paint_volume(p, a),
                        View::Alert => {
                            let t = sm(0.0, 1.0, self.alert_t);
                            if let Some(o) = &self.alert_old { self.paint_alert(p, o, o.shape, a * (1.0 - t * 1.5).max(0.0)); }
                            if let Some(n) = &self.alert { self.paint_alert(p, n, size, a * sm(0.3, 1.0, t)); }
                        }
                        View::Done => self.paint_done(p, a),
                        View::Timer => self.paint_timer(p, a),
                        View::Picker => self.paint_picker(p, a),
                        _ => self.paint_home(p, a),
                    }
                });
            }
            // the microphone or the camera is in use: a dot inside the shape once it is no longer the line
            let said = matches!(&self.alert, Some(v) if v.a.kind == Kind::Privacy) && self.view == View::Alert;
            if let Some(c) = self.privacy().filter(|_| !said) {
                let a = sm(20.0, 30.0, h) * if self.view == View::Rest { 0.0 } else { 1.0 };
                rt.SetTransform(&Matrix3x2::translation(l, top));
                let (x, y) = if self.view == View::Compact { (w - 13.0, h / 2.0) } else { (w - 15.0, 11.0) };
                pen.circle(x, y, 3.0, c, a);
            }
            rt.PopAxisAlignedClip();
            rt.PopAxisAlignedClip();
            if rt.EndDraw(None, None).is_err() { return; }

            // Resize the window to the shape and centre it on the edge, in one call.
            let pw = pw.min((MAX_W * self.scale) as i32);
            let ph = (th.min(MAX_H) * self.scale).ceil() as i32;
            rt.SetTransform(&ident);
            let dst = POINT { x: left, y: if bottom { self.area.bottom - ph } else { self.area.top } };
            self.last_th = th.min(MAX_H);
            let src = POINT::default();
            let size = SIZE { cx: pw, cy: ph };
            let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: (self.ghost_a * 255.0).round() as u8, AlphaFormat: AC_SRC_ALPHA as u8 };
            let _ = UpdateLayeredWindow(self.hwnd, None, Some(&dst), Some(&size), self.dc, Some(&src), COLORREF(0), Some(&blend), ULW_ALPHA);
            if !self.shown {
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
                let _ = SetWindowPos(self.hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
                self.shown = true;
            }
        }
    }

    // ---- contents, each laid out for its own size ----

    fn paint_cover(&self, p: &Pen, x: f32, y: f32, size: f32, r: f32, a: f32) {
        let rr = rrect(x, y, x + size, y + size, r);
        unsafe {
            match &self.cover {
                Some(bmp) => {
                    let Ok(b) = p.rt.CreateBitmapBrush(bmp, None, None) else { return };
                    b.SetTransform(&matrix(x, y, size / bmp.GetSize().width));
                    b.SetOpacity(a);
                    p.rt.FillRoundedRectangle(&rr, &b);
                }
                None => p.rt.FillRoundedRectangle(&rr, &p.solid(self.line, 0.5 * a)),
            }
        }
    }

    fn paint_player(&self, p: &Pen, oa: f32, openness: f32) {
        let f = p.f;
        // Texts first, then the controls; the recent tracks crossfade with both.
        let (a_txt, a_ctl) = (oa * sm(0.25, 0.80, openness), oa * sm(0.40, 0.92, openness));
        let hv = self.hist_t;
        let a_btn = a_txt;
        let oo = a_txt * hv;
        let (a_txt, a_ctl) = (a_txt * (1.0 - hv), a_ctl * (1.0 - hv));
        let running = self.timer.is_some();
        let free = self.clock_x() - 20.0 - X0 - if running { 52.0 } else { 0.0 };
        p.text(&self.title, &f.title, X0, 20.0, free, 26.0, WHITE, a_txt);
        p.text(&self.artist, &f.artist, X0, 46.0, COL_W, 20.0, WHITE, 0.7 * a_txt);
        // lyric line crossfade
        let lt = self.lyric_t * self.lyric_t * (3.0 - 2.0 * self.lyric_t);
        if self.opts.show_lyrics {
            if lt < 1.0 { p.text(&self.lyric_old, &f.lyric, X0, 68.0 - 6.0 * lt, COL_W, 20.0, WHITE, 0.8 * a_txt * (1.0 - lt)); }
            p.text(&self.lyric_shown, &f.lyric, X0, 68.0 + 6.0 * (1.0 - lt), COL_W, 20.0, WHITE, 0.8 * a_txt * lt);
        }

        // controls
        let cy = 112.0;
        let hov = |hh: Hit| if self.hover == hh { 1.0 } else { 0.82 };
        p.icon(Icon::Prev, X0 + 17.0, cy, 15.0, WHITE, a_ctl * hov(Hit::Prev));
        p.circle(X0 + 62.0, cy, if self.hover == Hit::Play { 20.5 } else { 19.0 }, WHITE, a_ctl);
        p.icon(if self.playing { Icon::Pause } else { Icon::Play }, X0 + 62.0 + if self.playing { 0.0 } else { 1.5 }, cy, 15.0, [0.0; 3], a_ctl);
        p.icon(Icon::Next, X0 + 107.0, cy, 15.0, WHITE, a_ctl * hov(Hit::Next));
        if self.volume.is_some() && self.opts.show_volume {
            if self.muted { p.glyph(MUTED, 1, X0 + 169.0, cy, RED, a_ctl); } else { p.icon(Icon::Speaker(self.vol), X0 + 168.0, cy, 13.0, WHITE, 0.8 * a_ctl); }
            let (vx, vw) = (X0 + 182.0, COL_W - 182.0);
            let on = self.hover == Hit::Volume || self.press == Hit::Volume;
            let half = if on { 3.0 } else { 2.0 };
            p.bar(vx, cy, vw, half, WHITE, 0.22 * a_ctl);
            p.bar(vx, cy, vw * self.vol, half, WHITE, a_ctl * if self.muted { 0.4 } else { 1.0 });
            if on { p.circle(vx + vw * self.vol, cy, 6.0, WHITE, a_ctl); }
        }
        // progress + times
        if let Some(pr) = self.progress() {
            let by = 140.0;
            let on = self.hover == Hit::Bar || self.press == Hit::Bar;
            let half = if on { 3.0 } else { 2.0 };
            p.bar(X0, by, COL_W, half, WHITE, 0.22 * a_ctl);
            p.bar(X0, by, COL_W * pr, half, if on { self.line } else { WHITE }, a_ctl);
            if on { p.circle(X0 + COL_W * pr, by, 6.0, WHITE, a_ctl); }
            let cur = pr as f64 * self.dur;
            if self.opts.show_times {
                p.text(&time_str(cur), &f.small, X0, 146.0, 80.0, 16.0, WHITE, 0.6 * a_ctl);
                p.text(&format!("-{}", time_str(self.dur - cur)), &f.small_r, X0 + COL_W - 80.0, 146.0, 80.0, 16.0, WHITE, 0.6 * a_ctl);
            }
        }

        // ---- top right: timer and recent tracks ----
        let button = |g: &str, x: f32, on: bool| {
            if on { p.circle(x, 26.0, 13.0, WHITE, 0.14 * a_btn); }
            p.glyph(g, 1, x, 26.0, WHITE, a_btn * if on { 0.95 } else { 0.6 });
        };
        if running {
            let x = self.clock_x();
            if self.hover == Hit::Clock { p.circle(x, 26.0, 13.0, WHITE, 0.14 * a_btn); }
            p.ring(x, 26.0, 7.0, 2.6, self.tv.frac, ORANGE, a_btn);
            p.digits(&f.num, &self.tv.text, &self.roll_old, self.roll_t, x - 14.0, 26.0, ORANGE, a_btn * (1.0 - hv));
        } else { button(TIMER, self.clock_x(), self.hover == Hit::Clock); }
        if self.history.len() > 1 {
            button(HISTORY, self.history_x(), self.view_hist || self.hover == Hit::History);
            if oo > 0.004 {
                p.text("Récemment joués", &f.small, X0, 18.0, COL_W - 80.0, 16.0, WHITE, 0.6 * oo);
                for (i, e) in self.history.iter().skip(1).take(HIST_ROWS).enumerate() {
                    let y = HIST_Y + i as f32 * HIST_ROW;
                    if self.hover == Hit::Row(i as u8) {
                        unsafe { p.rt.FillRoundedRectangle(&rrect(X0 - 6.0, y, X0 + COL_W + 6.0, y + HIST_ROW - 2.0, 7.0), &p.white(0.12 * oo)); }
                    }
                    p.text(&e.title, &f.peek_title, X0, y + 2.0, COL_W * 0.5, 20.0, WHITE, oo);
                    p.text(&e.artist, &f.peek_artist, X0 + COL_W * 0.52, y + 4.0, COL_W * 0.28, 18.0, WHITE, 0.7 * oo);
                    p.text(&crate::history::ago(e.at), &f.small_r, X0 + COL_W - 64.0, y + 5.0, 64.0, 16.0, WHITE, 0.5 * oo);
                }
            }
        }
    }

    fn equaliser(&self, p: &Pen, x: f32, y: f32, max: f32, step: f32, a: f32) {
        for (i, v) in self.spectrum.iter().enumerate() {
            let bh = max * (0.23 + 0.77 * v.min(1.0));
            let x = x + i as f32 * step;
            unsafe { p.rt.FillRoundedRectangle(&rrect(x, y - bh / 2.0, x + step * 0.57, y + bh / 2.0, step * 0.285), &p.solid(self.line, a)); }
        }
    }

    fn paint_peek(&self, p: &Pen, a: f32) {
        p.text(&self.title, &p.f.peek_title, 56.0, 7.0, PEEK.w - 56.0 - 52.0, 20.0, WHITE, a);
        p.text(&self.artist, &p.f.peek_artist, 56.0, 27.0, PEEK.w - 56.0 - 52.0, 18.0, WHITE, 0.7 * a);
        self.equaliser(p, PEEK.w - 42.0, 27.0, 22.0, 7.0, a);
    }

    fn paint_compact(&self, p: &Pen, w: f32, a: f32) {
        let right = w - 13.0 - if self.privacy().is_some() { 11.0 } else { 0.0 };
        let cy = COMPACT_H / 2.0;
        if !self.pill_timer { self.equaliser(p, right - 22.0, cy, 14.0, 5.6, a); return; }
        p.ring(20.0, cy, 7.8, 3.0, self.tv.frac, ORANGE, a * if self.tv.paused { 0.55 } else { 1.0 });
        if self.tv.done.is_some() { p.text("Terminé", &p.f.label_r, 20.0, 0.0, right - 20.0, COMPACT_H - 1.0, ORANGE, a); }
        else { p.digits(&p.f.num, &self.tv.text, &self.roll_old, self.roll_t, right, cy - 0.5, ORANGE, a * if self.tv.paused { 0.55 } else { 1.0 }); }
    }

    fn paint_volume(&self, p: &Pen, a: f32) {
        if self.muted { p.glyph(MUTED, 1, 22.0, 22.0, RED, a); } else { p.icon(Icon::Speaker(self.vol), 22.0, 22.0, 14.0, WHITE, a); }
        let (vx, vw) = (42.0, 132.0);
        p.bar(vx, 22.0, vw, 3.0, WHITE, 0.22 * a);
        p.bar(vx, 22.0, vw * self.vol, 3.0, WHITE, a * if self.muted { 0.35 } else { 1.0 });
        let t = if self.muted { "Muet".into() } else { format!("{}", (self.vol * 100.0).round() as i32) };
        p.text(&t, &p.f.sub_r, 176.0, 13.0, 38.0, 17.0, if self.muted { RED } else { WHITE }, 0.9 * a);
    }

    fn paint_alert(&self, p: &Pen, v: &AlertView, size: Shape, a: f32) {
        let (al, f) = (&v.a, p.f);
        let age = v.at.elapsed().as_secs_f32();
        // the symbol lands with a small bounce
        let pop = (1.0 - 0.55 * (-6.5 * age).exp() * (10.0 * age).cos()).max(0.1);
        let one = al.sub.is_empty();
        let cy = size.h / 2.0;
        let right = size.w - 18.0;
        let text_r = right - self.trail_w(&al.trail);
        match &al.trail {
            Trail::None => {}
            Trail::Text(t) => {
                let w = (measure(p.dw, t, &f.label).ceil() + 2.0).min(170.0);
                p.text(t, &f.label_r, right - w, cy - 11.0, w, 21.0, al.tint, a);
            }
            Trail::Battery { pct, charging } => {
                let c = if *charging || al.tint == GREEN { GREEN } else if *pct <= 20 { RED } else { WHITE };
                // plugged in: the level rises from empty
                let level = *pct as f32 / 100.0 * if *charging { sm(0.10, 0.95, age) } else { 1.0 };
                p.battery(right - 27.0, cy, level, *charging, c, a);
                p.text(&format!("{pct} %"), &f.label_r, right - 27.0 - 7.0 - 60.0, cy - 11.0, 60.0, 21.0, c, a);
            }
            Trail::Ring(pct) => {
                let c = if *pct <= 20 { RED } else { GREEN };
                p.ring(right - 11.0, cy, 10.0, 2.8, *pct as f32 / 100.0 * sm(0.10, 0.95, age), c, a);
                p.text(&pct.to_string(), &f.small_c, right - 23.0, cy - 8.5, 24.0, 16.0, WHITE, a);
            }
        }
        if one {
            let x = if al.sym == Sym::Battery { 18.0 } else {
                p.scaled(26.0, cy, pop, || p.sym(al.sym, 1, 26.0, cy, al.tint, a));
                44.0
            };
            p.text(&al.title, &f.label, x, cy - 11.0, text_r - x + 4.0, 21.0, WHITE, a);
        } else {
            p.scaled(31.0, cy, pop, || {
                p.circle(31.0, cy, 17.0, al.tint, a);
                p.sym(al.sym, 1, 31.0, cy, WHITE, a);
            });
            p.text(&al.title, &f.label, 58.0, 7.0, text_r - 52.0, 21.0, WHITE, a);
            p.text(&al.sub, &f.sub, 58.0, 26.0, text_r - 52.0, 19.0, WHITE, 0.62 * a);
        }
    }

    fn paint_timer(&self, p: &Pen, a: f32) {
        p.button(if self.tv.paused { Icon::Play } else { Icon::Pause }, 44.0, 42.0, 22.0, ORANGE, self.hover == Hit::Main, a);
        p.button(Icon::Cross, 98.0, 42.0, 22.0, [0.82, 0.82, 0.85], self.hover == Hit::Second, a);
        let right = TIMER_S.w - 24.0;
        let w = p.f.num_big.width(&self.tv.text);
        p.digits(&p.f.num_big, &self.tv.text, &self.roll_old, self.roll_t, right, 41.0, ORANGE, a * if self.tv.paused { 0.6 } else { 1.0 });
        let label = if self.tv.paused { "Pause" } else { "Minuteur" };
        p.text(label, &p.f.sub_r, 122.0, 41.0, right - w - 8.0 - 122.0, 18.0, ORANGE, a);
    }

    fn paint_done(&self, p: &Pen, a: f32) {
        p.button(Icon::Cross, 44.0, 42.0, 22.0, [0.82, 0.82, 0.85], self.hover == Hit::Main, a);
        p.circle(98.0, 42.0, 22.0, ORANGE, a * if self.hover == Hit::Second { 0.36 } else { 0.24 });
        p.glyph(REPEAT, 2, 98.0, 42.0, ORANGE, a);
        let since = unix() - self.tv.done.unwrap_or_else(unix);
        let blink = 0.35 + 0.65 * self.pulse() as f32 / 16.0;
        p.text("Terminé", &p.f.big_r, 130.0, 14.0, TIMER_S.w - 24.0 - 130.0, 36.0, ORANGE, a * blink);
        p.text(&done_label(since, self.tv.total), &p.f.sub_r, 130.0, 48.0, TIMER_S.w - 25.0 - 130.0, 18.0, WHITE, 0.6 * a);
    }

    fn paint_picker(&self, p: &Pen, a: f32) {
        let hov = |h: Hit| if self.hover == h { 0.28 } else { 0.15 };
        for (h, x) in [(Hit::Minus, 38.0), (Hit::Plus, 222.0)] {
            p.circle(x, 46.0, 17.0, WHITE, a * hov(h));
            p.bar(x - 6.5, 46.0, 13.0, 1.2, WHITE, a);
            if h == Hit::Plus { unsafe { p.rt.FillRoundedRectangle(&rrect(x - 1.2, 39.5, x + 1.2, 52.5, 1.2), &p.white(a)); } }
        }
        let t = Timer::start(self.pick as f64 * 60.0, 0.0).text(0.0);
        let big = &p.f.num_big;
        p.digits(big, &t, &t, 1.0, 130.0 + big.width(&t) / 2.0, 45.0, WHITE, a);
        p.circle(306.0, 46.0, if self.hover == Hit::Start { 24.5 } else { 23.0 }, ORANGE, a);
        p.icon(Icon::Play, 307.5, 46.0, 17.0, [0.0; 3], a);
        for (i, m) in CHIPS.iter().enumerate() {
            p.chip(&format!("{m} min"), 20.0 + i as f32 * 63.5, 97.0, 57.0, 30.0, self.hover == Hit::Chip(i as u8), a);
        }
    }

    fn paint_home(&self, p: &Pen, a: f32) {
        let (time, date) = date_text();
        p.text(&time, &p.f.clock, 24.0, 10.0, 160.0, 50.0, WHITE, a);
        p.text(&date, &p.f.sub, 26.0, 58.0, 170.0, 18.0, WHITE, 0.62 * a);
        let y = 102.0;
        let user = self.status.cam.first().map(|n| (n, GREEN)).or(self.status.mic.first().map(|n| (n, ORANGE)));
        if let Some((n, c)) = user.filter(|_| self.privacy().is_some()) {
            p.circle(30.0, y, 3.5, c, a);
            p.text(n, &p.f.sub, 40.0, y - 9.5, 150.0, 18.0, WHITE, 0.85 * a);
        } else {
            let mut x = 26.0;
            if let Some(b) = self.status.battery {
                let c = if b.charging { GREEN } else if b.pct <= 20 { RED } else { WHITE };
                p.battery(x, y, b.pct as f32 / 100.0, b.charging, c, a);
                p.text(&format!("{} %", b.pct), &p.f.sub, x + 34.0, y - 9.5, 50.0, 18.0, WHITE, 0.85 * a);
                x += 88.0;
            }
            if let Some(b) = self.status.headset {
                p.sym(Sym::Headphones, 0, x + 6.0, y, WHITE, 0.85 * a);
                p.text(&format!("{b} %"), &p.f.sub, x + 18.0, y - 9.5, 50.0, 18.0, WHITE, 0.85 * a);
            }
        }
        p.glyph(TIMER, 0, home_chip(0).0 + 7.0, 24.0, ORANGE, a);
        p.text("Minuteur", &p.f.sub, home_chip(0).0 + 19.0, 14.5, 90.0, 18.0, ORANGE, a);
        if self.history.len() > 1 {
            let on = self.hover == Hit::History;
            if on { p.circle(HOME.w - 30.0, 24.0, 13.0, WHITE, 0.14 * a); }
            p.glyph(HISTORY, 1, HOME.w - 30.0, 24.0, WHITE, a * if on { 0.95 } else { 0.6 });
        }
        for i in 0..4 {
            let (x, y) = home_chip(i);
            let (s, h) = if i < 3 { (format!("{} min", HOME_CHIPS[i]), Hit::Chip(i as u8)) } else { ("Autre…".into(), Hit::Other) };
            p.chip(&s, x, y, 80.0, 32.0, self.hover == h, a);
        }
    }
}

fn union(f: &ID2D1Factory, a: &ID2D1Geometry, b: &ID2D1Geometry) -> Option<ID2D1Geometry> {
    unsafe {
        let g = f.CreatePathGeometry().ok()?;
        let s = g.Open().ok()?;
        a.CombineWithGeometry(b, D2D1_COMBINE_MODE_UNION, None, 0.1, &s).ok()?;
        s.Close().ok()?;
        g.cast().ok()
    }
}

/// Times (s) of the scripted tour.
const DEMO_STEPS: [f32; 23] = [0.8, 3.4, 6.0, 8.6, 11.2, 13.8, 16.4, 18.4, 20.4, 22.4, 24.4, 26.8, 28.4, 30.0, 33.6, 35.0, 37.4, 39.0, 42.8, 45.0, 47.2, 49.2, 51.0];

/// Position of the timer buttons of the home page.
fn home_chip(i: usize) -> (f32, f32) { (222.0 + (i % 2) as f32 * 86.0, 42.0 + (i / 2) as f32 * 38.0) }

/// Monitor (full rectangle, work area, DPI) the island lives on: the primary one, or the one under the mouse.
fn pick_monitor(o: &crate::config::IslandCfg) -> (RECT, RECT, u32) {
    unsafe {
        let mut p = POINT::default();
        if o.screen == "mouse" { let _ = GetCursorPos(&mut p); }
        let m = MonitorFromPoint(p, if o.screen == "mouse" { MONITOR_DEFAULTTONEAREST } else { MONITOR_DEFAULTTOPRIMARY });
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let (mut dx, mut dy) = (96u32, 96u32);
        let _ = GetDpiForMonitor(m, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        if GetMonitorInfoW(m, &mut mi).as_bool() { (mi.rcMonitor, mi.rcWork, dx) } else { let r = primary_monitor(); (r, r, dx) }
    }
}

fn primary_monitor() -> RECT {
    unsafe {
        let m = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if GetMonitorInfoW(m, &mut mi).as_bool() { mi.rcMonitor } else {
            RECT { left: 0, top: 0, right: GetSystemMetrics(SM_CXSCREEN), bottom: GetSystemMetrics(SM_CYSCREEN) }
        }
    }
}

impl Drop for Island {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old_bmp);
            let _ = DeleteObject(self.dib);
            let _ = DeleteDC(self.dc);
            let _ = DestroyWindow(self.hwnd);
        }
    }
}
