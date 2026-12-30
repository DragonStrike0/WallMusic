//! The music island: a thin coloured line hanging from the top edge of the main screen that "pops" into a
//! player when the mouse rests on it, and briefly shows the new track or the volume when they change.
//!
//! It is a per-pixel-alpha layered window resized every frame to the exact shape: transparent pixels let the
//! clicks through, and at rest it is only a few pixels big.
//!
//! Motion: one continuous shape. Its size follows springs that can be redirected at any time, and everything
//! inside is derived from that shape: the cover is a single element that grows from the pill to the player,
//! the texts scale with the body and come into focus (or blur away) as it moves.
use crate::config::Config;
use crate::image::Rgb;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::core::{implement, w, Interface, HSTRING};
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
use windows::Win32::UI::HiDpi::GetDpiForSystem;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const WM_MOUSELEAVE: u32 = 0x02A3;

#[derive(Clone, Copy)]
struct Shape { w: f32, h: f32, r: f32, s: f32 }

// Logical sizes (multiplied by the DPI scale).
const OPEN: Shape = Shape { w: 520.0, h: 168.0, r: 34.0, s: 14.0 };
const PEEK: Shape = Shape { w: 340.0, h: 54.0, r: 24.0, s: 10.0 };
const VOLUME: Shape = Shape { w: 230.0, h: 44.0, r: 20.0, s: 10.0 };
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

fn rest(playing: bool) -> Shape { Shape { w: if playing { 80.0 } else { 44.0 }, h: REST_H, r: 2.5, s: 0.0 } }

#[derive(Clone, Copy, PartialEq, Debug)]
enum Mode { Rest, Peek, Volume, Open }

#[derive(Clone, Copy, PartialEq, Hash)]
enum Hit { None, Prev, Play, Next, Volume, Bar, Body, Line, History, Row(u8) }

pub enum Action { Prev, PlayPause, Next, Seek(f32), Search(usize) }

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
    fn settled(&self, target: f32) -> bool { (self.x - target).abs() < 0.05 && self.v.abs() < 0.5 }
}

fn ease(cur: &mut f32, target: f32, dt: f32, tau: f32) { *cur += (target - *cur) * (1.0 - (-dt / tau).exp()); }
fn sm(a: f32, b: f32, x: f32) -> f32 { let t = ((x - a) / (b - a)).clamp(0.0, 1.0); t * t * (3.0 - 2.0 * t) }
fn mix(a: f32, b: f32, t: f32) -> f32 { a + (b - a) * t }
fn lerp3(a: Rgb, b: Rgb, t: f32) -> Rgb { [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t] }
fn pt(x: f32, y: f32) -> D2D_POINT_2F { D2D_POINT_2F { x, y } }
fn rect(l: f32, t: f32, r: f32, b: f32) -> D2D_RECT_F { D2D_RECT_F { left: l, top: t, right: r, bottom: b } }
fn rrect(l: f32, t: f32, r: f32, b: f32, rad: f32) -> D2D1_ROUNDED_RECT { D2D1_ROUNDED_RECT { rect: rect(l, t, r, b), radiusX: rad, radiusY: rad } }

fn time_str(s: f64) -> String {
    let s = s.max(0.0) as u64;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

// ---------------------------------------------------------------- volume notifications

#[implement(IAudioEndpointVolumeCallback)]
struct VolumeWatch { changes: Arc<AtomicU32> }

impl IAudioEndpointVolumeCallback_Impl for VolumeWatch_Impl {
    fn OnNotify(&self, _data: *mut AUDIO_VOLUME_NOTIFICATION_DATA) -> windows::core::Result<()> {
        self.changes.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }
}

struct Volume {
    ep: IAudioEndpointVolume,
    cb: IAudioEndpointVolumeCallback,
    device: String,
}

impl Volume {
    fn open(changes: &Arc<AtomicU32>) -> Option<Volume> {
        unsafe {
            let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
            let dev = en.GetDefaultAudioEndpoint(eRender, eConsole).ok()?;
            let id = dev.GetId().ok()?;
            let device = id.to_string().unwrap_or_default();
            CoTaskMemFree(Some(id.0 as _));
            let ep: IAudioEndpointVolume = dev.Activate(CLSCTX_ALL, None).ok()?;
            let cb: IAudioEndpointVolumeCallback = VolumeWatch { changes: changes.clone() }.into();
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

// ---------------------------------------------------------------- fonts

/// Bundled fonts (Fonts\*.ttf next to the exe), visible to DirectWrite only for this app.
fn bundled_fonts(dw: &IDWriteFactory) -> Option<IDWriteFontCollection> {
    let dir = crate::config::exe_dir().join("Fonts");
    let files: Vec<_> = std::fs::read_dir(&dir).ok()?.flatten().map(|e| e.path())
        .filter(|p| p.extension().map_or(false, |x| x.eq_ignore_ascii_case("ttf") || x.eq_ignore_ascii_case("otf"))).collect();
    if files.is_empty() { return None; }
    unsafe {
        let f5: IDWriteFactory5 = dw.cast().ok()?;
        let builder: IDWriteFontSetBuilder1 = f5.CreateFontSetBuilder().ok()?.cast().ok()?;
        let f3: IDWriteFactory3 = dw.cast().ok()?;
        if let Ok(sys) = f3.GetSystemFontSet() { let _ = builder.AddFontSet(&sys); }
        for p in &files {
            if let Ok(file) = dw.CreateFontFileReference(&HSTRING::from(p.as_os_str()), None) {
                let _ = builder.AddFontFile(&file);
            }
        }
        let set = builder.CreateFontSet().ok()?;
        let coll: IDWriteFontCollection1 = f5.CreateFontCollectionFromFontSet(&set).ok()?;
        coll.cast().ok()
    }
}

struct Fonts {
    title: IDWriteTextFormat,
    artist: IDWriteTextFormat,
    lyric: IDWriteTextFormat,
    small: IDWriteTextFormat,
    small_r: IDWriteTextFormat,
    peek_title: IDWriteTextFormat,
    peek_artist: IDWriteTextFormat,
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
    volume: Option<Volume>,
    pub vol: f32,
    scale: f32,
    mon: RECT,
    /// Work area of that monitor: the island hangs from its top (or bottom) edge.
    area: RECT,
    opts: crate::config::IslandCfg,
    /// Height of the last painted window, logical px (to map mouse positions when anchored at the bottom).
    last_th: f32,
    // look
    line: Rgb,
    line_t: Rgb,
    bg: Rgb,
    bg_t: Rgb,
    // state
    mode: Mode,
    mode_until: Option<Instant>,
    dwell: Option<Instant>,
    leave: Option<Instant>,
    gw: Spring,
    /// The shape is growing rather than retracting; and the height it heads to.
    grow: bool,
    tgt_h: f32,
    gh: Spring,
    gr: Spring,
    gs: Spring,
    open_a: f32,
    peek_a: f32,
    vol_a: f32,
    /// Cover opacity: shared by the pill and the player, so it never blinks between them.
    cov_a: f32,
    hover: Hit,
    press: Hit,
    shown: bool,
    last: Instant,
    pending_actions: Vec<Action>,
    // data
    pub enabled: bool,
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
    painted: u64,
}

unsafe extern "system" fn island_proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP | WM_MOUSELEAVE | WM_MOUSEWHEEL | WM_SETCURSOR | WM_MBUTTONUP => {
            if crate::app::island_event(msg, wp, lp) { return LRESULT(1); }
            DefWindowProcW(h, msg, wp, lp)
        }
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        _ => DefWindowProcW(h, msg, wp, lp),
    }
}

impl Island {
    pub fn new(cfg: &Config) -> windows::core::Result<Island> {
        unsafe {
            let inst: HINSTANCE = GetModuleHandleW(None)?.into();
            let wc = WNDCLASSW { lpfnWndProc: Some(island_proc), hInstance: inst, lpszClassName: w!("WallMusicIsland"),
                                 hCursor: LoadCursorW(None, IDC_ARROW)?, ..Default::default() };
            RegisterClassW(&wc);
            let hwnd = CreateWindowExW(WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST, w!("WallMusicIsland"),
                                       w!("WallMusic"), WS_POPUP, 0, 0, 1, 1, None, None, inst, None)?;
            let scale = (GetDpiForSystem() as f32 / 96.0).max(1.0) * cfg.island.scale.clamp(0.6, 1.6);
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
            let fonts = Self::make_fonts(&dwrite, fonts_coll.as_ref(), cfg);

            let vol_changes = Arc::new(AtomicU32::new(0));
            let volume = Volume::open(&vol_changes);
            let vol = volume.as_ref().and_then(|v| v.ep.GetMasterVolumeLevelScalar().ok()).unwrap_or(0.0);
            let r = rest(false);
            let dark = [0.07, 0.07, 0.09];
            let accent = [0.31, 0.47, 0.78];
            Ok(Island {
                hwnd, dc, dib, old_bmp, rt, factory, dwrite, fonts_coll, fonts, cover: None,
                vol_seen: vol_changes.load(Ordering::Relaxed), vol_changes, volume, vol, scale, mon: pick_monitor(&cfg.island).0, area: pick_monitor(&cfg.island).1, opts: cfg.island.clone(), last_th: 0.0,
                line: accent, line_t: accent, bg: dark, bg_t: dark,
                mode: Mode::Rest, mode_until: None, dwell: None, leave: None,
                gw: Spring::new(r.w), gh: Spring::new(r.h), gr: Spring::new(r.r), gs: Spring::new(r.s),
                open_a: 0.0, peek_a: 0.0, vol_a: 0.0, cov_a: 0.0, hover: Hit::None, press: Hit::None, shown: false, last: Instant::now(),
                pending_actions: Vec::new(), enabled: cfg.card.visible,
                title: String::new(), artist: String::new(), lyric: String::new(), lyric_old: String::new(),
                lyric_shown: String::new(), lyric_t: 1.0, playing: false, pos: 0.0, dur: 0.0, bass: 0.0, spectrum: [0.0; 4],
                seek_preview: None, history: crate::history::load(), view_hist: false, hist_t: 0.0, demo: None, painted: 0, grow: false, tgt_h: REST_H,
            })
        }
    }

    fn make_fonts(dw: &IDWriteFactory, coll: Option<&IDWriteFontCollection>, cfg: &Config) -> Fonts {
        let t = &cfg.text;
        let mk = |fam: &str, size: f32, weight: DWRITE_FONT_WEIGHT, style: DWRITE_FONT_STYLE, align: DWRITE_TEXT_ALIGNMENT| unsafe {
            let f = dw.CreateTextFormat(&HSTRING::from(fam), coll, weight, style, DWRITE_FONT_STRETCH_NORMAL, size, w!("fr-fr"))
                .or_else(|_| dw.CreateTextFormat(w!("Segoe UI"), None, weight, style, DWRITE_FONT_STRETCH_NORMAL, size, w!("fr-fr")))
                .unwrap();
            let _ = f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            let _ = f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = f.SetTextAlignment(align);
            let sign = dw.CreateEllipsisTrimmingSign(&f).ok();
            let trim = DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, delimiter: 0, delimiterCount: 0 };
            let _ = f.SetTrimming(&trim, sign.as_ref());
            f
        };
        let (n, l, r) = (DWRITE_FONT_STYLE_NORMAL, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING);
        Fonts {
            title: mk(&t.font_family_title, 19.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, n, l),
            artist: mk(&t.font_family_artist, 14.0, DWRITE_FONT_WEIGHT_NORMAL, n, l),
            lyric: mk(&t.font_family_lyrics, 13.0, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STYLE_ITALIC, l),
            small: mk("Segoe UI", 11.0, DWRITE_FONT_WEIGHT_NORMAL, n, l),
            small_r: mk("Segoe UI", 11.0, DWRITE_FONT_WEIGHT_NORMAL, n, r),
            peek_title: mk(&t.font_family_title, 14.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, n, l),
            peek_artist: mk(&t.font_family_artist, 12.0, DWRITE_FONT_WEIGHT_NORMAL, n, l),
        }
    }

    pub fn apply_text(&mut self, cfg: &Config) {
        self.fonts = Self::make_fonts(&self.dwrite, self.fonts_coll.as_ref(), cfg);
    }

    pub fn set_cover(&mut self, data: Option<&[u8]>) {
        let px = (COVER * self.scale).round() as u32;
        self.cover = data.and_then(|d| crate::image::decode_square(d, px)).and_then(|img| unsafe {
            let props = D2D1_BITMAP_PROPERTIES { pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED }, dpiX: 96.0 * self.scale, dpiY: 96.0 * self.scale };
            self.rt.CreateBitmap(D2D_SIZE_U { width: img.w, height: img.h }, Some(img.px.as_ptr() as _), img.w * 4, &props).ok()
        });
    }

    /// Colours from the cover palette: the line takes the accent, the bubble a dark version of the main colour.
    pub fn set_palette(&mut self, main: Rgb, accent: Rgb) {
        self.line_t = accent;
        let c = crate::image::card_color(main);
        self.bg_t = [c[0] * 0.55, c[1] * 0.55, c[2] * 0.55];
    }

    /// New track: show it for 3 s (unless the player is open).
    pub fn peek_track(&mut self) {
        if !self.opts.pop_on_track { return; }
        if !self.title.is_empty() && matches!(self.mode, Mode::Rest | Mode::Peek | Mode::Volume) {
            self.mode = Mode::Peek;
            self.mode_until = Some(Instant::now() + Duration::from_secs(3));
        }
    }

    /// Every 2 s: default output changed? Keep on top of other topmost windows.
    pub fn watchdog(&mut self) {
        let cur = Volume::default_device();
        if cur.is_some() && cur != self.volume.as_ref().map(|v| v.device.clone()) {
            self.volume = None;
            self.volume = Volume::open(&self.vol_changes);
            self.vol_seen = self.vol_changes.load(Ordering::Relaxed);
            if let Some(v) = &self.volume { self.vol = unsafe { v.ep.GetMasterVolumeLevelScalar() }.unwrap_or(self.vol); }
        }
        if self.mode == Mode::Rest { (self.mon, self.area) = pick_monitor(&self.opts); }
        if self.shown {
            unsafe { let _ = SetWindowPos(self.hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE); }
        }
    }

    fn set_volume(&mut self, x: f32) {
        self.vol = x.clamp(0.0, 1.0);
        if let Some(v) = &self.volume { unsafe { let _ = v.ep.SetMasterVolumeLevelScalar(self.vol, std::ptr::null()); } }
    }

    pub fn take_actions(&mut self) -> Vec<Action> { std::mem::take(&mut self.pending_actions) }

    // ---- geometry ----
    /// Window left edge and width (screen px), and the body's x inside the window (logical px). The body keeps
    /// its exact sub-pixel position: rounding it with the window would make the edges tremble as it grows.
    fn frame_x(&self) -> (i32, i32, f32) {
        let half = ((self.gw.x / 2.0 + self.gs.x.max(0.0) + 2.0 + PAD) * self.scale).ceil();
        let cx = self.anchor_cx();
        let left = (cx - half).floor();
        (left as i32, 2 * half as i32 + 1, (cx - left) / self.scale - self.gw.x / 2.0)
    }
    fn body_x(&self) -> f32 { self.frame_x().2 }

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

    fn hit(&self, x: f32, y: f32) -> Hit {
        // x, y in body coordinates
        if self.mode != Mode::Open || self.open_a < 0.6 {
            return if x >= 0.0 && x <= self.gw.x && y <= self.gh.x + 2.0 { Hit::Line } else { Hit::None };
        }
        if self.history.len() > 1 && (x - (OPEN.w - 30.0)).abs() <= 14.0 && (y - 26.0).abs() <= 14.0 { return Hit::History; }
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
        if x >= 0.0 && x <= self.gw.x && y <= self.gh.x { Hit::Body } else { Hit::None }
    }

    // ---- mouse (window messages) ----
    pub fn mouse(&mut self, msg: u32, wp: WPARAM, lp: LPARAM) -> bool {
        let (px, py) = ((lp.0 & 0xffff) as i16 as f32, ((lp.0 >> 16) & 0xffff) as i16 as f32);
        let y = if self.bottom() { py / self.scale - (self.last_th - self.gh.x) } else { py / self.scale };
        let x = px / self.scale - self.body_x();
        unsafe {
            match msg {
                WM_SETCURSOR => {
                    let hand = matches!(self.hover, Hit::Prev | Hit::Play | Hit::Next | Hit::Bar | Hit::Volume | Hit::Line | Hit::History | Hit::Row(_));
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
                        _ => self.hover = self.hit(x, y),
                    }
                    true
                }
                WM_MOUSELEAVE => { if self.press == Hit::None { self.hover = Hit::None; } true }
                WM_LBUTTONDOWN => {
                    let h = self.hit(x, y);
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
                    match pressed {
                        Hit::Bar => {
                            let f = ((x - X0) / COL_W).clamp(0.0, 1.0);
                            self.seek_preview = Some((f, Instant::now()));
                            self.pending_actions.push(Action::Seek(f));
                        }
                        h if h == self.hit(x, y) => match h {
                            Hit::Prev => self.pending_actions.push(Action::Prev),
                            Hit::Next => self.pending_actions.push(Action::Next),
                            Hit::Play | Hit::Line => self.pending_actions.push(Action::PlayPause),
                            Hit::History => self.view_hist = !self.view_hist,
                            Hit::Row(i) => self.pending_actions.push(Action::Search(i as usize + 1)),
                            _ => {}
                        },
                        _ => {}
                    }
                    true
                }
                WM_MBUTTONUP => { self.pending_actions.push(Action::Next); true }
                WM_MOUSEWHEEL => {
                    let delta = ((wp.0 >> 16) & 0xffff) as i16 as f32 / 120.0;
                    self.set_volume(self.vol + delta * 0.02);
                    true
                }
                _ => false,
            }
        }
    }

    // ---- per tick ----
    /// Advances the animation and repaints if needed. Returns the delay before the next tick.
    pub fn tick(&mut self) -> Duration {
        let now = Instant::now();
        let dt = now.duration_since(self.last).as_secs_f32().clamp(0.001, 0.05);
        self.last = now;

        let full = crate::desktop::foreground_fullscreen(&self.mon, self.hwnd);
        if !self.enabled || full {
            if self.shown { unsafe { let _ = ShowWindow(self.hwnd, SW_HIDE); } self.shown = false; }
            self.mode = Mode::Rest;
            return Duration::from_millis(100);
        }

        // Volume changed (keyboard, Windows, another app or us)
        let n = self.vol_changes.load(Ordering::Relaxed);
        if n != self.vol_seen {
            self.vol_seen = n;
            if let Some(v) = &self.volume { self.vol = unsafe { v.ep.GetMasterVolumeLevelScalar() }.unwrap_or(self.vol); }
            if self.opts.pop_on_volume && self.mode != Mode::Open && self.press == Hit::None {
                self.mode = Mode::Volume;
                self.mode_until = Some(now + Duration::from_millis(1500));
            }
        }

        if let Some(t0) = self.demo {
            let t = t0.elapsed().as_secs_f32();
            if self.title.is_empty() { self.title = "Titre du morceau".into(); self.artist = "Nom de l'artiste".into(); }
            self.mode = if t < 3.5 { Mode::Peek } else if t < 4.5 { Mode::Rest } else if t < 6.0 { Mode::Volume }
                        else if t < 6.6 { Mode::Rest } else if t < 12.0 { Mode::Open }
                        else if t < 13.0 { Mode::Rest } else if t < 14.5 { Mode::Peek } else if t < 16.0 { Mode::Open } else { Mode::Rest };
            self.view_hist = (10.4..12.0).contains(&t);
            self.mode_until = None;
        } else {
        // Hover: open after a short rest on the line, or when the mouse presses against the top edge above it.
        let mut p = POINT::default();
        unsafe { let _ = GetCursorPos(&mut p); }
        let cx = self.anchor_cx();
        // distance from the edge the island hangs from
        let fy = if self.bottom() { (self.area.bottom - 1 - p.y) as f32 } else { (p.y - self.area.top) as f32 };
        let fx = p.x as f32;
        let near = |half: f32, below: f32| (fx - cx).abs() <= half * self.scale && fy >= -1.0 && fy <= below * self.scale;
        let window_hover = {
            let half = self.gw.x / 2.0 + 12.0;
            near(half, self.gh.x + 12.0)
        };
        if self.mode == Mode::Open {
            if window_hover || self.press != Hit::None {
                self.leave = None;
            } else if now.duration_since(*self.leave.get_or_insert(now)) > Duration::from_millis(400) {
                self.mode = Mode::Rest;
                self.leave = None;
                self.hover = Hit::None;
                self.view_hist = false;
            }
        } else {
            let edge = near(130.0, 1.0);
            let on_shape = near(self.gw.x / 2.0 + 8.0, self.gh.x.max(REST_H) + 6.0);
            if edge || on_shape {
                let od = self.opts.open_delay_ms.clamp(0, 2000) as u64;
                let d = if edge { od * 4 / 5 } else { od };
                if now.duration_since(*self.dwell.get_or_insert(now)) >= Duration::from_millis(d) {
                    self.mode = Mode::Open;
                    self.dwell = None;
                    self.leave = None;
                }
            } else {
                self.dwell = None;
            }
            if self.mode_until.map_or(false, |t| now >= t) && !on_shape {
                self.mode = Mode::Rest;
                self.mode_until = None;
            }
        }
        }

        let mut target = match self.mode { Mode::Open => OPEN, Mode::Peek => PEEK, Mode::Volume => VOLUME, Mode::Rest => rest(self.playing) };
        // The mouse is on it but it isn't open yet: it swells a little, as if it felt the touch.
        if self.dwell.is_some() && self.mode != Mode::Open {
            if self.mode == Mode::Rest { target.w += 26.0; target.h += 5.0; target.r = 5.0; target.s = 4.0; }
            else { target.w += 10.0; target.h += 4.0; }
        }
        // Growing: a soft bounce, the width slightly ahead. Shrinking: longer and almost without bounce, the
        // height slightly ahead so that it goes through a pill. Speeds carry over when the target changes.
        if (target.h - self.tgt_h).abs() > 0.1 { self.grow = target.h > self.tgt_h; self.tgt_h = target.h; }
        let ((rw, zw), (rh, zh)) = if self.grow { ((0.56, 0.80), (0.64, 0.78)) } else { ((0.66, 0.90), (0.58, 0.92)) };
        self.gw.to(target.w, dt, rw, zw);
        self.gh.to(target.h, dt, rh, zh);
        self.gr.to(target.r, dt, rh, 0.95);
        let neck = target.s + (self.gh.v.abs() * 0.008).min(6.0);
        self.gs.to(neck, dt, rh, 0.95);
        self.gh.x = self.gh.x.max(2.0);
        self.gw.x = self.gw.x.max(20.0);
        let fade = |v: &mut f32, on: bool| ease(v, if on { 1.0 } else { 0.0 }, dt, if on { 0.12 } else { 0.085 });
        fade(&mut self.open_a, self.mode == Mode::Open);
        fade(&mut self.peek_a, self.mode == Mode::Peek);
        fade(&mut self.vol_a, self.mode == Mode::Volume);
        fade(&mut self.cov_a, matches!(self.mode, Mode::Open | Mode::Peek));
        for i in 0..3 {
            self.line[i] += (self.line_t[i] - self.line[i]) * (1.0 - (-dt / 0.5).exp());
            self.bg[i] += (self.bg_t[i] - self.bg[i]) * (1.0 - (-dt / 0.5).exp());
        }
        if self.lyric != self.lyric_shown {
            self.lyric_old = std::mem::replace(&mut self.lyric_shown, self.lyric.clone());
            self.lyric_t = 0.0;
        }
        // While it closes, the view on screen stays as it is and leaves with the bubble.
        if self.mode == Mode::Open { ease(&mut self.hist_t, if self.view_hist { 1.0 } else { 0.0 }, dt, 0.09); }
        else if self.open_a < 0.01 { self.hist_t = 0.0; }
        if self.lyric_t < 1.0 { self.lyric_t = (self.lyric_t + dt / 0.3).min(1.0); }

        // Repaint only when something visible changed (software rendering + window update cost).
        let key = self.visual_key();
        if key != self.painted || !self.shown {
            self.painted = key;
            self.paint();
        }

        let moving = !(self.gw.settled(target.w) && self.gh.settled(target.h) && self.gs.settled(target.s))
            || [self.open_a, self.peek_a, self.vol_a, self.cov_a].iter().any(|a| *a > 0.002 && *a < 0.998)
            || self.lyric_t < 1.0 || self.dwell.is_some() || (self.hist_t > 0.002 && self.hist_t < 0.998);
        if moving { Duration::from_millis(8) }
        else if self.mode != Mode::Rest || self.playing { Duration::from_millis(33) } // the line breathes with the bass
        else { Duration::from_millis(50) }
    }

    /// Hash of everything that changes the picture, quantised to what can be seen.
    fn visual_key(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        let q = |v: f32, k: f32| (v * k).round() as i32;
        for v in [q(self.gw.x, 8.0), q(self.gh.x, 8.0), q(self.gr.x, 4.0), q(self.gs.x, 8.0), q(self.gh.v, 0.05), q(self.open_a, 255.0), q(self.cov_a, 255.0),
                  q(self.peek_a, 255.0), q(self.vol_a, 255.0), q(self.vol, 1000.0), q(self.lyric_t, 60.0),
                  q(self.line[0], 255.0), q(self.line[1], 255.0), q(self.line[2], 255.0),
                  q(self.bg[0], 255.0), q(self.bg[1], 255.0), q(self.bg[2], 255.0)] { v.hash(&mut h); }
        (self.hover, self.press, self.playing, self.cover.is_some(), q(self.hist_t, 255.0)).hash(&mut h);
        if self.hist_t > 0.004 { for e in self.history.iter().take(HIST_ROWS + 1) { (&e.title, crate::history::ago(e.at)).hash(&mut h); } }
        if self.open_a > 0.004 {
            (&self.title, &self.artist, &self.lyric_shown, &self.lyric_old).hash(&mut h);
            self.progress().map(|p| q(p, COL_W * self.scale)).hash(&mut h);
            (self.pos as i64, self.dur as i64).hash(&mut h); // time labels
        }
        if self.peek_a > 0.004 {
            (&self.title, &self.artist).hash(&mut h);
            for v in self.spectrum { q(v, 34.0).hash(&mut h); }
        }
        if self.gh.x < 30.0 && self.playing { q(self.bass, 40.0).hash(&mut h); } // breathing line
        h.finish()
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
        let th = h.max(REST_H) + belly.max(0.0) + 3.0;
        let rt: ID2D1RenderTarget = self.rt.cast().unwrap();
        let f = &self.fonts;
        unsafe {
            rt.BeginDraw();
            let bottom = self.bottom();
            let ident = Matrix3x2::identity();
            // At the bottom of the screen the drop rises from the edge: the shape is mirrored, the content is not.
            if bottom { rt.SetTransform(&Matrix3x2 { M11: 1.0, M12: 0.0, M21: 0.0, M22: -1.0, M31: 0.0, M32: th }); }
            else { rt.SetTransform(&ident); }
            rt.Clear(Some(&D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.0 }));
            let solid = |c: Rgb, a: f32| rt.CreateSolidColorBrush(&D2D1_COLOR_F { r: c[0], g: c[1], b: c[2], a }, None).unwrap();
            let white = |a: f32| solid([1.0, 1.0, 1.0], a);

            // Body colour: the bright line at rest, a dark glassy bubble once it grows.
            let k = sm(6.0, 40.0, h);
            let breath = if self.playing { 0.7 + 0.3 * self.bass.min(1.0) } else { 0.35 };
            let col = lerp3(self.line, self.bg, k);
            let alpha = (breath + (0.975 - breath) * k) * self.opts.opacity.clamp(0.3, 1.0);
            if let Some(g) = self.shape_path(l, w, h, r, s, belly) {
                rt.FillGeometry(&g, &solid(col, alpha), None);
                // soft light on the upper part of the drop
                if k > 0.05 {
                    let stops = [D2D1_GRADIENT_STOP { position: 0.0, color: D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: 0.09 * k } },
                                 D2D1_GRADIENT_STOP { position: 1.0, color: D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: 0.0 } }];
                    if let Ok(coll) = rt.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP) {
                        let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES { startPoint: pt(0.0, 0.0), endPoint: pt(0.0, h * 0.5) };
                        if let Ok(b) = rt.CreateLinearGradientBrush(&props, None, &coll) { rt.FillGeometry(&g, &b, None); }
                    }
                }
                if k > 0.0 {
                    // thin accent rim
                    rt.DrawGeometry(&g, &solid(self.line, 0.22 * k), 1.0, None);
                }
            }
            let top = if bottom { th - h } else { 0.0 };
            rt.SetTransform(&Matrix3x2::translation(l, top));
            rt.PushAxisAlignedClip(&rect(0.0, 0.0, w, h), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            let text = |rt: &ID2D1RenderTarget, s: &str, fmt: &IDWriteTextFormat, x: f32, y: f32, wd: f32, hh: f32, a: f32| {
                if s.is_empty() || a <= 0.004 { return; }
                let t: Vec<u16> = s.encode_utf16().collect();
                rt.DrawText(&t, fmt, &rect(x, y, x + wd, y + hh), &white(a), D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL);
            };

            // ---- cover: one element from the pill to the player ----
            let (cx, cy, cs, cr) = self.cover_rect();
            let ca = self.cov_a * sm(8.0, 40.0, h);
            if ca > 0.004 {
                let rr = rrect(cx, cy, cx + cs, cy + cs, cr);
                match &self.cover {
                    Some(bmp) => {
                        let bb = rt.CreateBitmapBrush(bmp, None, None).unwrap();
                        let sc = cs / bmp.GetSize().width;
                        bb.SetTransform(&Matrix3x2 { M11: sc, M12: 0.0, M21: 0.0, M22: sc, M31: cx, M32: cy });
                        bb.SetOpacity(ca);
                        rt.FillRoundedRectangle(&rr, &bb);
                    }
                    None => rt.FillRoundedRectangle(&rr, &solid(self.line, 0.5 * ca)),
                }
            }
            // The texts follow the body's size and stay attached to the cover's right edge (`edge` in their layout).
            let place = |size: Shape, edge: f32, lo: f32, hi: f32| {
                let k = (w / size.w).min(h / size.h).clamp(lo, hi);
                (l + cx + cs - edge * k, top + (h - size.h * k) / 2.0, k)
            };

            // ---- open player ----
            let openness = ((h - REST_H) / (OPEN.h - REST_H)).min(w / OPEN.w).clamp(0.0, 1.0);
            let oa = self.open_a;
            if oa > 0.004 {
                // Texts first, then the controls; the recent tracks crossfade with both.
                let (a_txt, a_ctl) = (oa * sm(0.25, 0.80, openness), oa * sm(0.40, 0.92, openness));
                let hv = self.hist_t;
                let a_btn = a_txt;
                let oo = a_txt * hv;
                let (a_txt, a_ctl) = (a_txt * (1.0 - hv), a_ctl * (1.0 - hv));
                let blur = 1.0 - sm(0.1, 0.9, oa) * sm(0.35, 0.95, openness);
                self.group(&rt, OPEN, place(OPEN, 18.0 + COVER, 0.45, 1.05), blur, |rt| {
                text(rt, &self.title, &f.title, X0, 20.0, COL_W, 26.0, a_txt);
                text(rt, &self.artist, &f.artist, X0, 46.0, COL_W, 20.0, 0.7 * a_txt);
                // lyric line crossfade
                let lt = self.lyric_t * self.lyric_t * (3.0 - 2.0 * self.lyric_t);
                let show_ly = self.opts.show_lyrics;
                if show_ly && lt < 1.0 { text(rt, &self.lyric_old, &f.lyric, X0, 68.0 - 6.0 * lt, COL_W, 20.0, 0.8 * a_txt * (1.0 - lt)); }
                if show_ly { text(rt, &self.lyric_shown, &f.lyric, X0, 68.0 + 6.0 * (1.0 - lt), COL_W, 20.0, 0.8 * a_txt * lt); }

                // controls
                let cy = 112.0;
                let hov = |hh: Hit| if self.hover == hh { 1.0 } else { 0.82 };
                draw_icon(rt, &self.factory, Icon::Prev, X0 + 17.0, cy, 15.0, &white(a_ctl * hov(Hit::Prev)));
                let pr = if self.hover == Hit::Play { 20.5 } else { 19.0 };
                rt.FillEllipse(&D2D1_ELLIPSE { point: pt(X0 + 62.0, cy), radiusX: pr, radiusY: pr }, &white(a_ctl));
                let ic = solid([0.06, 0.06, 0.08], a_ctl);
                draw_icon(rt, &self.factory, if self.playing { Icon::Pause } else { Icon::Play }, X0 + 62.0 + if self.playing { 0.0 } else { 1.5 }, cy, 15.0, &ic);
                draw_icon(rt, &self.factory, Icon::Next, X0 + 107.0, cy, 15.0, &white(a_ctl * hov(Hit::Next)));
                if self.volume.is_some() && self.opts.show_volume {
                    draw_icon(rt, &self.factory, Icon::Speaker(self.vol), X0 + 168.0, cy, 13.0, &white(0.8 * a_ctl));
                    let (vx, vw) = (X0 + 182.0, COL_W - 182.0);
                    let th2 = if matches!(self.hover, Hit::Volume) || self.press == Hit::Volume { 3.0 } else { 2.0 };
                    rt.FillRoundedRectangle(&rrect(vx, cy - th2, vx + vw, cy + th2, th2), &white(0.22 * a_ctl));
                    rt.FillRoundedRectangle(&rrect(vx, cy - th2, vx + vw * self.vol, cy + th2, th2), &white(a_ctl));
                    if matches!(self.hover, Hit::Volume) || self.press == Hit::Volume {
                        rt.FillEllipse(&D2D1_ELLIPSE { point: pt(vx + vw * self.vol, cy), radiusX: 6.0, radiusY: 6.0 }, &white(a_ctl));
                    }
                }
                // progress + times
                if let Some(p) = self.progress() {
                    let by = 140.0;
                    let hb = matches!(self.hover, Hit::Bar) || self.press == Hit::Bar;
                    let th2 = if hb { 3.0 } else { 2.0 };
                    rt.FillRoundedRectangle(&rrect(X0, by - th2, X0 + COL_W, by + th2, th2), &white(0.22 * a_ctl));
                    rt.FillRoundedRectangle(&rrect(X0, by - th2, X0 + COL_W * p, by + th2, th2), &solid(if hb { self.line } else { [1.0, 1.0, 1.0] }, a_ctl));
                    if hb { rt.FillEllipse(&D2D1_ELLIPSE { point: pt(X0 + COL_W * p, by), radiusX: 6.0, radiusY: 6.0 }, &white(a_ctl)); }
                    let cur = p as f64 * self.dur;
                    if self.opts.show_times {
                        text(rt, &time_str(cur), &f.small, X0, 146.0, 80.0, 16.0, 0.6 * a_ctl);
                        text(rt, &format!("-{}", time_str(self.dur - cur)), &f.small_r, X0 + COL_W - 80.0, 146.0, 80.0, 16.0, 0.6 * a_ctl);
                    }
                }

            // ---- recent tracks ----
            if self.history.len() > 1 {
                let on = self.view_hist || self.hover == Hit::History;
                let (bx, by) = (OPEN.w - 30.0, 26.0);
                if on { rt.FillEllipse(&D2D1_ELLIPSE { point: pt(bx, by), radiusX: 13.0, radiusY: 13.0 }, &white(0.12 * a_btn)); }
                let b = white(if on { 0.95 } else { 0.55 } * a_btn);
                rt.DrawEllipse(&D2D1_ELLIPSE { point: pt(bx, by), radiusX: 7.0, radiusY: 7.0 }, &b, 1.5, None);
                rt.DrawLine(pt(bx, by), pt(bx, by - 4.0), &b, 1.5, None);
                rt.DrawLine(pt(bx, by), pt(bx + 3.0, by + 1.5), &b, 1.5, None);
                if oo > 0.004 {
                    text(rt, "Récemment joués", &f.small, X0, 18.0, COL_W - 40.0, 16.0, 0.6 * oo);
                    for (i, e) in self.history.iter().skip(1).take(HIST_ROWS).enumerate() {
                        let y = HIST_Y + i as f32 * HIST_ROW;
                        if self.hover == Hit::Row(i as u8) {
                            rt.FillRoundedRectangle(&rrect(X0 - 6.0, y, X0 + COL_W + 6.0, y + HIST_ROW - 2.0, 7.0), &white(0.10 * oo));
                        }
                        text(rt, &e.title, &f.peek_title, X0, y + 2.0, COL_W * 0.5, 20.0, oo);
                        text(rt, &e.artist, &f.peek_artist, X0 + COL_W * 0.52, y + 4.0, COL_W * 0.28, 18.0, 0.7 * oo);
                        text(rt, &crate::history::ago(e.at), &f.small_r, X0 + COL_W - 64.0, y + 5.0, 64.0, 16.0, 0.5 * oo);
                    }
                }
            }
                });
            }

            // ---- new track ----
            let pa = self.peek_a * sm(16.0, 48.0, h) * sm(0.35, 0.85, w / PEEK.w) * (1.0 - oa).powi(3);
            if pa > 0.004 {
                // when it opens, the title grows towards the player's
                self.group(&rt, PEEK, place(PEEK, 47.0, 0.4, 1.35), 1.0 - sm(0.1, 0.9, pa), |rt| {
                    text(rt, &self.title, &f.peek_title, 56.0, 7.0, PEEK.w - 56.0 - 52.0, 20.0, pa);
                    text(rt, &self.artist, &f.peek_artist, 56.0, 27.0, PEEK.w - 56.0 - 52.0, 18.0, 0.7 * pa);
                    // small equaliser
                    let b = solid(self.line, pa);
                    for (i, v) in self.spectrum.iter().enumerate() {
                        let bh = 5.0 + 17.0 * v.min(1.0);
                        let x = PEEK.w - 42.0 + i as f32 * 7.0;
                        rt.FillRoundedRectangle(&rrect(x, 27.0 - bh / 2.0, x + 4.0, 27.0 + bh / 2.0, 2.0), &b);
                    }
                });
            }

            // ---- volume ----
            let va = self.vol_a * sm(14.0, 40.0, h) * sm(0.35, 0.85, w / VOLUME.w) * (1.0 - oa);
            if va > 0.004 {
                let k = (w / VOLUME.w).min(h / VOLUME.h).clamp(0.4, 1.2);
                let at = (l + (w - VOLUME.w * k) / 2.0, top + (h - VOLUME.h * k) / 2.0, k);
                self.group(&rt, VOLUME, at, 1.0 - sm(0.1, 0.9, va), |rt| {
                    draw_icon(rt, &self.factory, Icon::Speaker(self.vol), 22.0, 22.0, 14.0, &white(va));
                    let (vx, vw) = (42.0, 136.0);
                    rt.FillRoundedRectangle(&rrect(vx, 19.0, vx + vw, 25.0, 3.0), &white(0.22 * va));
                    rt.FillRoundedRectangle(&rrect(vx, 19.0, vx + vw * self.vol, 25.0, 3.0), &solid(self.line, va));
                    text(rt, &format!("{}", (self.vol * 100.0).round() as i32), &f.small_r, 182.0, 14.0, 34.0, 16.0, 0.85 * va);
                });
            }
            rt.PopAxisAlignedClip();
            if rt.EndDraw(None, None).is_err() { return; }

            // Resize the window to the shape and centre it on the top edge, in one call.
            let pw = pw.min((MAX_W * self.scale) as i32);
            let ph = (th.min(MAX_H) * self.scale).ceil() as i32;
            rt.SetTransform(&ident);
            let dst = POINT { x: left, y: if bottom { self.area.bottom - ph } else { self.area.top } };
            self.last_th = th.min(MAX_H);
            let src = POINT::default();
            let size = SIZE { cx: pw, cy: ph };
            let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 };
            let _ = UpdateLayeredWindow(self.hwnd, None, Some(&dst), Some(&size), self.dc, Some(&src), COLORREF(0), Some(&blend), ULW_ALPHA);
            if !self.shown {
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
                let _ = SetWindowPos(self.hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
                self.shown = true;
            }
        }
    }
}

enum Icon { Play, Pause, Prev, Next, Speaker(f32) }

/// Media icons centred on (cx, cy), `size` high.
fn draw_icon(rt: &ID2D1RenderTarget, fac: &ID2D1Factory, icon: Icon, cx: f32, cy: f32, size: f32, b: &ID2D1SolidColorBrush) {
    unsafe {
        let poly = |pts: &[(f32, f32)]| {
            let Ok(g) = fac.CreatePathGeometry() else { return };
            let Ok(s) = g.Open() else { return };
            s.BeginFigure(pt(cx + pts[0].0, cy + pts[0].1), D2D1_FIGURE_BEGIN_FILLED);
            for p in &pts[1..] { s.AddLine(pt(cx + p.0, cy + p.1)); }
            s.EndFigure(D2D1_FIGURE_END_CLOSED);
            let _ = s.Close();
            rt.FillGeometry(&g, b, None);
        };
        let h = size / 2.0;
        let bar = |x: f32, wd: f32| rt.FillRoundedRectangle(&rrect(cx + x, cy - h, cx + x + wd, cy + h, wd / 2.0), b);
        match icon {
            Icon::Play => poly(&[(-h * 0.75, -h), (h, 0.0), (-h * 0.75, h)]),
            Icon::Pause => { bar(-h * 0.8, h * 0.55); bar(h * 0.25, h * 0.55); }
            Icon::Next => { poly(&[(-h * 0.85, -h), (h * 0.45, 0.0), (-h * 0.85, h)]); bar(h * 0.5, h * 0.3); }
            Icon::Prev => { poly(&[(h * 0.85, -h), (-h * 0.45, 0.0), (h * 0.85, h)]); bar(-h * 0.8, h * 0.3); }
            Icon::Speaker(v) => {
                poly(&[(-h, -h * 0.35), (-h * 0.45, -h * 0.35), (h * 0.1, -h), (h * 0.1, h), (-h * 0.45, h * 0.35), (-h, h * 0.35)]);
                // level bars instead of sound waves
                for i in 0..3 {
                    let on = v > i as f32 / 3.0 + 0.01;
                    let bh = h * (0.35 + 0.3 * i as f32);
                    let x = cx + h * 0.4 + i as f32 * h * 0.42;
                    let a = b.GetOpacity();
                    b.SetOpacity(if on { a } else { a * 0.3 });
                    rt.FillRectangle(&rect(x, cy - bh, x + h * 0.22, cy + bh), b);
                    b.SetOpacity(a);
                }
            }
        }
    }
}

/// Monitor (full rectangle, work area) the island lives on: the primary one, or the one under the mouse.
fn pick_monitor(o: &crate::config::IslandCfg) -> (RECT, RECT) {
    unsafe {
        let mut p = POINT::default();
        if o.screen == "mouse" { let _ = GetCursorPos(&mut p); }
        let m = MonitorFromPoint(p, if o.screen == "mouse" { MONITOR_DEFAULTTONEAREST } else { MONITOR_DEFAULTTOPRIMARY });
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if GetMonitorInfoW(m, &mut mi).as_bool() { (mi.rcMonitor, mi.rcWork) } else { let r = primary_monitor(); (r, r) }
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
