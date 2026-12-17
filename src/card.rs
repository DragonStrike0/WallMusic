//! Floating card: cover, title, artist, lyric line, media buttons, volume, seekable progress bar.
//! A per-pixel-alpha layered window drawn with Direct2D into a small DIB, repainted only when something changed.
use crate::config::Config;
use crate::image::Rgb;
use windows::core::{w, Interface, HSTRING};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;
const WM_MOUSELEAVE: u32 = 0x02A3;

pub const W: i32 = 840;
pub const H: i32 = 250;
const BAR_MARGIN: f32 = 40.0;
const BAR_ZONE: f32 = 22.0;
const COVER: f32 = 180.0;
const TEXT_X: f32 = 30.0 + COVER + 30.0;
const TEXT_W: f32 = W as f32 - TEXT_X - 40.0;
const BTN: f32 = 64.0;

#[derive(Clone, Copy, PartialEq)]
pub enum Hit { None, Prev, Play, Next, Volume, Bar, Body }

pub enum Action { Prev, PlayPause, Next, Seek(f32), Moved(i32, i32) }

pub struct Card {
    pub hwnd: HWND,
    dc: HDC,
    dib: HBITMAP,
    old_bmp: HGDIOBJ,
    rt: ID2D1DCRenderTarget,
    dwrite: IDWriteFactory,
    fonts: Option<IDWriteFontCollection>,
    fmt: Option<[IDWriteTextFormat; 3]>,
    cover: Option<ID2D1Bitmap>,
    volume: Option<IAudioEndpointVolume>,
    pub vol: f32,
    bg: Rgb,
    pub target_bg: Rgb,
    opacity: f32,
    shown: bool,
    hover: Hit,
    press: Hit,
    drag_from: Option<(i32, i32)>,
    dragged: bool,
    painted: Option<(u32, u8, i32, i32, String, bool, String, String, u8)>,
    pub title: String,
    pub artist: String,
    pub lyric: String,
    /// Previous lyric line and crossfade progress (0 -> 1) towards `lyric`
    lyric_old: String,
    lyric_shown: String,
    lyric_t: f32,
    pub playing: bool,
    pub progress: Option<f32>,
    pub dur: f64,
    pub on_top: bool,
    dirty: bool,
}

unsafe extern "system" fn card_proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP | WM_MOUSELEAVE | WM_MOUSEWHEEL | WM_SETCURSOR => {
            if crate::app::card_event(msg, wp, lp) { return LRESULT(1); }
            DefWindowProcW(h, msg, wp, lp)
        }
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        _ => DefWindowProcW(h, msg, wp, lp),
    }
}

fn brush(rt: &ID2D1DCRenderTarget, r: f32, g: f32, b: f32, a: f32) -> ID2D1SolidColorBrush {
    unsafe { rt.CreateSolidColorBrush(&D2D1_COLOR_F { r, g, b, a }, None).unwrap() }
}

fn rrect(l: f32, t: f32, r: f32, b: f32, rad: f32) -> D2D1_ROUNDED_RECT {
    D2D1_ROUNDED_RECT { rect: D2D_RECT_F { left: l, top: t, right: r, bottom: b }, radiusX: rad, radiusY: rad }
}

/// Bundled fonts (Fonts\*.ttf next to the exe), visible to DirectWrite only for this app.
fn bundled_fonts(dw: &IDWriteFactory) -> Option<IDWriteFontCollection> {
    let dir = crate::config::exe_dir().join("Fonts");
    let files: Vec<_> = std::fs::read_dir(&dir).ok()?.flatten().map(|e| e.path())
        .filter(|p| p.extension().map_or(false, |x| x.eq_ignore_ascii_case("ttf") || x.eq_ignore_ascii_case("otf"))).collect();
    if files.is_empty() { return None; }
    unsafe {
        let f5: IDWriteFactory5 = dw.cast().ok()?;
        let builder: IDWriteFontSetBuilder1 = f5.CreateFontSetBuilder().ok()?.cast().ok()?;
        // System fonts first, so one collection serves every family.
        let f3: IDWriteFactory3 = dw.cast().ok()?;
        if let Ok(sys) = f3.GetSystemFontSet() { let _ = builder.AddFontSet(&sys); }
        for p in &files {
            if let Ok(file) = dw.CreateFontFileReference(&HSTRING::from(p.as_os_str()), None) {
                if builder.AddFontFile(&file).is_ok() { crate::info!("Police chargée : {}", p.display()); }
            }
        }
        let set = builder.CreateFontSet().ok()?;
        let coll: IDWriteFontCollection1 = f5.CreateFontCollectionFromFontSet(&set).ok()?;
        coll.cast().ok()
    }
}

impl Card {
    pub fn new(cfg: &Config) -> windows::core::Result<Card> {
        unsafe {
            let inst: HINSTANCE = GetModuleHandleW(None)?.into();
            let wc = WNDCLASSW { lpfnWndProc: Some(card_proc), hInstance: inst, lpszClassName: w!("WallMusicCard"),
                                 hCursor: LoadCursorW(None, IDC_ARROW)?, ..Default::default() };
            RegisterClassW(&wc);
            let ex = WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | if cfg.card.always_on_top { WS_EX_TOPMOST } else { Default::default() };
            let (x, y) = Self::position(cfg);
            let hwnd = CreateWindowExW(ex, w!("WallMusicCard"), w!("WallMusic"), WS_POPUP, x, y, W, H, None, None, inst, None)?;

            let screen = GetDC(None);
            let dc = CreateCompatibleDC(screen);
            ReleaseDC(None, screen);
            let bi = BITMAPINFO { bmiHeader: BITMAPINFOHEADER { biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: W,
                biHeight: -H, biPlanes: 1, biBitCount: 32, biCompression: BI_RGB.0, ..Default::default() }, ..Default::default() };
            let mut bits = std::ptr::null_mut();
            let dib = CreateDIBSection(dc, &bi, DIB_RGB_COLORS, &mut bits, None, 0)?;
            let old_bmp = SelectObject(dc, dib);

            let f: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let props = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE, // tiny surface: no GPU memory needed
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
                dpiX: 96.0, dpiY: 96.0, ..Default::default() };
            let rt = f.CreateDCRenderTarget(&props)?;
            rt.BindDC(dc, &RECT { left: 0, top: 0, right: W, bottom: H })?;
            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let fonts = bundled_fonts(&dwrite);

            let volume = (|| -> windows::core::Result<IAudioEndpointVolume> {
                let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
                en.GetDefaultAudioEndpoint(eRender, eConsole)?.Activate(CLSCTX_ALL, None)
            })().ok();

            let mut c = Card {
                hwnd, dc, dib, old_bmp, rt, dwrite, fonts, fmt: None, cover: None, volume, vol: 0.0,
                bg: [30.0 / 255.0, 30.0 / 255.0, 40.0 / 255.0], target_bg: [30.0 / 255.0, 30.0 / 255.0, 40.0 / 255.0],
                opacity: if cfg.card.visible { 1.0 } else { 0.0 }, shown: false, hover: Hit::None, press: Hit::None,
                drag_from: None, dragged: false, painted: None, title: "En attente".into(), artist: String::new(),
                lyric: String::new(), lyric_old: String::new(), lyric_shown: String::new(), lyric_t: 1.0, playing: false, progress: None, dur: 0.0, on_top: cfg.card.always_on_top, dirty: true,
            };
            c.apply_text(cfg);
            c.sync_volume();
            Ok(c)
        }
    }

    fn position(cfg: &Config) -> (i32, i32) {
        let wa = crate::desktop::primary_work_area();
        let def = (wa.right - W - 40, wa.bottom - H - 40);
        match (cfg.card.x, cfg.card.y) {
            (Some(x), Some(y)) => {
                let visible = crate::desktop::monitors().iter().any(|m| x < m.right && x + W > m.left && y < m.bottom && y + H > m.top);
                if visible { (x, y) } else { def }
            }
            _ => def,
        }
    }

    pub fn restore_position(&mut self, cfg: &Config) {
        let (x, y) = Self::position(cfg);
        unsafe { let _ = SetWindowPos(self.hwnd, None, x, y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE); }
    }

    pub fn set_on_top(&mut self, on: bool) {
        self.on_top = on;
        unsafe { let _ = SetWindowPos(self.hwnd, if on { HWND_TOPMOST } else { HWND_NOTOPMOST }, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE); }
    }

    pub fn apply_text(&mut self, cfg: &Config) {
        let t = &cfg.text;
        let mk = |fam: &str, size: f32, weight: DWRITE_FONT_WEIGHT, style: DWRITE_FONT_STYLE| unsafe {
            let f = self.dwrite.CreateTextFormat(&HSTRING::from(fam), self.fonts.as_ref(), weight, style, DWRITE_FONT_STRETCH_NORMAL,
                                                 size, &HSTRING::from("fr-fr"))
                .or_else(|_| self.dwrite.CreateTextFormat(w!("Segoe UI"), None, weight, style, DWRITE_FONT_STRETCH_NORMAL, size, w!("fr-fr")))
                .unwrap();
            let _ = f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            let _ = f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let sign = self.dwrite.CreateEllipsisTrimmingSign(&f).ok();
            let trim = DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, delimiter: 0, delimiterCount: 0 };
            let _ = f.SetTrimming(&trim, sign.as_ref());
            f
        };
        self.fmt = Some([
            mk(&t.font_family_title, t.title_size, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_FONT_STYLE_NORMAL),
            mk(&t.font_family_artist, t.artist_size, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STYLE_NORMAL),
            mk(&t.font_family_lyrics, t.lyrics_size, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STYLE_ITALIC),
        ]);
        self.dirty = true;
    }

    pub fn set_cover(&mut self, data: Option<&[u8]>) {
        self.cover = data.and_then(|d| crate::image::decode_square(d, COVER as u32)).and_then(|img| unsafe {
            let props = D2D1_BITMAP_PROPERTIES { pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED }, dpiX: 96.0, dpiY: 96.0 };
            self.rt.CreateBitmap(D2D_SIZE_U { width: img.w, height: img.h }, Some(img.px.as_ptr() as _), img.w * 4, &props).ok()
        });
        self.dirty = true;
    }

    pub fn sync_volume(&mut self) {
        if self.press == Hit::Volume { return; }
        if let Some(v) = &self.volume {
            if let Ok(x) = unsafe { v.GetMasterVolumeLevelScalar() } {
                if (x - self.vol).abs() > 0.004 { self.vol = x; self.dirty = true; }
            }
        }
    }

    fn set_volume(&mut self, x: f32) {
        self.vol = x.clamp(0.0, 1.0);
        if let Some(v) = &self.volume { unsafe { let _ = v.SetMasterVolumeLevelScalar(self.vol, std::ptr::null()); } }
        self.dirty = true;
    }

    // ---- layout ----
    fn rows(&self) -> (f32, f32, f32, f32, f32) {
        // title, artist, lyric heights, controls top, block top (vertically centred like the Qt layout)
        let f = self.fmt.as_ref().unwrap();
        let (th, ah) = unsafe { (f[0].GetFontSize() * 1.35, f[1].GetFontSize() * 1.35) };
        let lh = if self.lyric_shown.is_empty() && self.lyric_old.is_empty() { 0.0 } else { unsafe { f[2].GetFontSize() * 1.35 } };
        let spacing = 6.0;
        let total = th + spacing + ah + if lh > 0.0 { spacing + lh } else { 0.0 } + 8.0 + spacing + BTN;
        let top = 20.0 + ((H as f32 - 20.0 - 26.0) - total).max(0.0) / 2.0;
        let ctl = top + total - BTN;
        (th, ah, lh, ctl, top)
    }

    fn buttons(&self) -> [(Hit, f32); 3] {
        let x0 = TEXT_X;
        [(Hit::Prev, x0), (Hit::Play, x0 + BTN + 20.0), (Hit::Next, x0 + 2.0 * (BTN + 20.0))]
    }

    fn vol_rect(&self) -> (f32, f32, f32) {
        let (_, _, _, ctl, _) = self.rows();
        (TEXT_X + 3.0 * BTN + 2.0 * 20.0 + 20.0 + 30.0, ctl + BTN / 2.0, 160.0) // x, centre y, width
    }

    fn hit(&self, x: f32, y: f32) -> Hit {
        if self.dur > 0.0 && x >= BAR_MARGIN && x <= W as f32 - BAR_MARGIN && y >= H as f32 - BAR_ZONE { return Hit::Bar; }
        let (_, _, _, ctl, _) = self.rows();
        if y >= ctl && y <= ctl + BTN {
            for (h, bx) in self.buttons() { if x >= bx && x <= bx + BTN { return h; } }
            let (vx, _, vw) = self.vol_rect();
            if self.volume.is_some() && x >= vx - 10.0 && x <= vx + vw + 10.0 { return Hit::Volume; }
        }
        Hit::Body
    }

    // ---- mouse ----
    /// Returns an action for the app, or None.
    pub fn mouse(&mut self, msg: u32, wp: WPARAM, lp: LPARAM) -> (bool, Option<Action>) {
        let (x, y) = ((lp.0 & 0xffff) as i16 as f32, ((lp.0 >> 16) & 0xffff) as i16 as f32);
        unsafe {
            match msg {
                WM_SETCURSOR => {
                    let hand = matches!(self.hover, Hit::Prev | Hit::Play | Hit::Next | Hit::Bar | Hit::Volume);
                    SetCursor(LoadCursorW(None, if hand { IDC_HAND } else { IDC_ARROW }).unwrap_or_default());
                    (true, None)
                }
                WM_MOUSEMOVE => {
                    let mut tme = windows::Win32::UI::Input::KeyboardAndMouse::TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<windows::Win32::UI::Input::KeyboardAndMouse::TRACKMOUSEEVENT>() as u32,
                        dwFlags: windows::Win32::UI::Input::KeyboardAndMouse::TME_LEAVE, hwndTrack: self.hwnd, dwHoverTime: 0 };
                    let _ = windows::Win32::UI::Input::KeyboardAndMouse::TrackMouseEvent(&mut tme);
                    if self.press == Hit::Volume {
                        let (vx, _, vw) = self.vol_rect();
                        self.set_volume((x - vx) / vw);
                        return (true, None);
                    }
                    if let Some((dx, dy)) = self.drag_from {
                        let mut p = POINT::default();
                        let _ = GetCursorPos(&mut p);
                        let _ = SetWindowPos(self.hwnd, None, p.x - dx, p.y - dy, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
                        self.dragged = true;
                        return (true, None);
                    }
                    let h = self.hit(x, y);
                    if h != self.hover { self.hover = h; self.dirty = true; }
                    (true, None)
                }
                WM_MOUSELEAVE => {
                    if self.drag_from.is_none() && self.press != Hit::Volume && self.hover != Hit::None { self.hover = Hit::None; self.dirty = true; }
                    (true, None)
                }
                WM_LBUTTONDOWN => {
                    let h = self.hit(x, y);
                    self.press = h;
                    let _ = windows::Win32::UI::Input::KeyboardAndMouse::SetCapture(self.hwnd);
                    match h {
                        Hit::Bar => {
                            let frac = ((x - BAR_MARGIN) / (W as f32 - 2.0 * BAR_MARGIN)).clamp(0.0, 1.0);
                            self.progress = Some(frac);
                            self.dirty = true;
                            return (true, Some(Action::Seek(frac)));
                        }
                        Hit::Volume => { let (vx, _, vw) = self.vol_rect(); self.set_volume((x - vx) / vw); }
                        Hit::Body => {
                            let mut r = RECT::default();
                            let _ = GetWindowRect(self.hwnd, &mut r);
                            let mut p = POINT::default();
                            let _ = GetCursorPos(&mut p);
                            self.drag_from = Some((p.x - r.left, p.y - r.top));
                            self.dragged = false;
                        }
                        _ => {}
                    }
                    (true, None)
                }
                WM_LBUTTONUP => {
                    let _ = windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture();
                    let pressed = std::mem::replace(&mut self.press, Hit::None);
                    let mut act = None;
                    if let Some(_) = self.drag_from.take() {
                        if self.dragged {
                            let mut r = RECT::default();
                            let _ = GetWindowRect(self.hwnd, &mut r);
                            act = Some(Action::Moved(r.left, r.top));
                        }
                    } else if pressed == self.hit(x, y) {
                        act = match pressed { Hit::Prev => Some(Action::Prev), Hit::Play => Some(Action::PlayPause), Hit::Next => Some(Action::Next), _ => None };
                    }
                    (true, act)
                }
                WM_MOUSEWHEEL => {
                    let delta = ((wp.0 >> 16) & 0xffff) as i16 as f32 / 120.0;
                    self.set_volume(self.vol + delta * 0.02);
                    (true, None)
                }
                _ => (false, None),
            }
        }
    }

    // ---- per tick ----
    /// `wanted`: should the card be visible (setting + auto-hide). Called ~30 times per second.
    pub fn tick(&mut self, wanted: bool) {
        if self.lyric != self.lyric_shown {
            self.lyric_old = std::mem::replace(&mut self.lyric_shown, self.lyric.clone());
            self.lyric_t = 0.0;
        }
        if self.lyric_t < 1.0 { self.lyric_t = (self.lyric_t + 0.033 / 0.3).min(1.0); }
        if self.lyric_t >= 1.0 { self.lyric_old.clear(); }
        for i in 0..3 { self.bg[i] = self.bg[i] * 0.9 + self.target_bg[i] * 0.1; }
        let hovering = self.hover != Hit::None || self.drag_from.is_some();
        let target = if wanted || hovering { 1.0 } else { 0.0 };
        let mut alpha_changed = false;
        if (target - self.opacity).abs() > 0.001 {
            self.opacity += (target - self.opacity) * 0.12;
            if (target - self.opacity).abs() < 0.02 { self.opacity = target; }
            alpha_changed = true;
        }
        let state = (
            ((self.bg[0] * 255.0) as u32) << 16 | ((self.bg[1] * 255.0) as u32) << 8 | (self.bg[2] * 255.0) as u32,
            self.hover as u8,
            self.progress.map_or(-1, |p| (p * (W as f32 - 2.0 * BAR_MARGIN)) as i32),
            (self.vol * 160.0) as i32,
            format!("{}{}", self.lyric_shown, (self.lyric_t * 12.0) as u32), self.playing, self.title.clone(), self.artist.clone(), self.press as u8,
        );
        if self.opacity <= 0.0 {
            if self.shown { unsafe { let _ = ShowWindow(self.hwnd, SW_HIDE); } self.shown = false; }
            return;
        }
        if self.dirty || alpha_changed || self.painted.as_ref() != Some(&state) || !self.shown {
            self.dirty = false;
            self.painted = Some(state);
            self.paint();
            if !self.shown {
                unsafe { let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE); }
                self.shown = true;
                if self.on_top { self.set_on_top(true); }
            }
        }
    }

    fn paint(&mut self) {
        let rt = self.rt.clone();
        let f = self.fmt.clone().unwrap();
        unsafe {
            rt.BeginDraw();
            rt.Clear(Some(&D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.0 }));
            let (w, h) = (W as f32, H as f32);
            let bg = rrect(1.0, 1.0, w - 1.0, h - 1.0, 40.0);
            rt.FillRoundedRectangle(&bg, &brush(&rt, self.bg[0], self.bg[1], self.bg[2], 200.0 / 255.0));
            rt.DrawRoundedRectangle(&bg, &brush(&rt, 1.0, 1.0, 1.0, 40.0 / 255.0), 2.0, None);

            // cover with rounded corners
            let cy = (h - COVER) / 2.0;
            if let Some(cov) = &self.cover {
                let bb = rt.CreateBitmapBrush(cov, None, None).unwrap();
                let m = windows::Foundation::Numerics::Matrix3x2::translation(30.0, cy);
                bb.SetTransform(&m);
                rt.FillRoundedRectangle(&rrect(30.0, cy, 30.0 + COVER, cy + COVER, 24.0), &bb);
            }

            // texts
            let (th, ah, lh, ctl, top) = self.rows();
            let white = brush(&rt, 1.0, 1.0, 1.0, 1.0);
            let text = |s: &str, fmt: &IDWriteTextFormat, y: f32, hh: f32, a: f32| {
                if s.is_empty() { return; }
                let t: Vec<u16> = s.encode_utf16().collect();
                let b = brush(&rt, 1.0, 1.0, 1.0, a);
                rt.DrawText(&t, fmt, &D2D_RECT_F { left: TEXT_X, top: y, right: TEXT_X + TEXT_W, bottom: y + hh }, &b,
                            D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL);
            };
            text(&self.title, &f[0], top, th, 1.0);
            text(&self.artist, &f[1], top + th + 6.0, ah, 180.0 / 255.0);
            if lh > 0.0 {
                // Crossfade: the old line slides up and fades out while the new one rises in.
                let y = top + th + 6.0 + ah + 6.0;
                let t = self.lyric_t * self.lyric_t * (3.0 - 2.0 * self.lyric_t);
                if t < 1.0 { text(&self.lyric_old, &f[2], y - 8.0 * t, lh, 210.0 / 255.0 * (1.0 - t)); }
                text(&self.lyric_shown, &f[2], y + 8.0 * (1.0 - t), lh, 210.0 / 255.0 * t);
            }

            // buttons
            let fac: ID2D1Factory = rt.GetFactory().unwrap();
            for (hit, bx) in self.buttons() {
                if self.hover == hit {
                    rt.FillEllipse(&D2D1_ELLIPSE { point: D2D_POINT_2F { x: bx + 32.0, y: ctl + 32.0 }, radiusX: 32.0, radiusY: 32.0 },
                                   &brush(&rt, 1.0, 1.0, 1.0, 40.0 / 255.0));
                }
                let tri = |pts: [(f32, f32); 3]| {
                    let g = fac.CreatePathGeometry().unwrap();
                    let s = g.Open().unwrap();
                    s.BeginFigure(D2D_POINT_2F { x: bx + pts[0].0, y: ctl + pts[0].1 }, D2D1_FIGURE_BEGIN_FILLED);
                    for p in &pts[1..] { s.AddLine(D2D_POINT_2F { x: bx + p.0, y: ctl + p.1 }); }
                    s.EndFigure(D2D1_FIGURE_END_CLOSED);
                    let _ = s.Close();
                    rt.FillGeometry(&g, &white, None);
                };
                let rect = |l: f32, t: f32, ww: f32, hh: f32| rt.FillRectangle(&D2D_RECT_F { left: bx + l, top: ctl + t, right: bx + l + ww, bottom: ctl + t + hh }, &white);
                match hit {
                    Hit::Play if self.playing => { rect(20.0, 16.0, 8.0, 32.0); rect(36.0, 16.0, 8.0, 32.0); }
                    Hit::Play => tri([(24.0, 16.0), (48.0, 32.0), (24.0, 48.0)]),
                    Hit::Next => { tri([(20.0, 16.0), (40.0, 32.0), (20.0, 48.0)]); rect(42.0, 16.0, 5.0, 32.0); }
                    Hit::Prev => { tri([(44.0, 16.0), (24.0, 32.0), (44.0, 48.0)]); rect(18.0, 16.0, 5.0, 32.0); }
                    _ => {}
                }
            }

            // volume slider
            if self.volume.is_some() {
                let (vx, vy, vw) = self.vol_rect();
                rt.FillRoundedRectangle(&rrect(vx, vy - 4.0, vx + vw, vy + 4.0, 4.0), &brush(&rt, 1.0, 1.0, 1.0, 50.0 / 255.0));
                rt.FillRoundedRectangle(&rrect(vx, vy - 4.0, vx + vw * self.vol, vy + 4.0, 4.0), &white);
                rt.FillEllipse(&D2D1_ELLIPSE { point: D2D_POINT_2F { x: vx + vw * self.vol, y: vy }, radiusX: 10.0, radiusY: 10.0 }, &white);
            }

            // progress bar
            if let Some(p) = self.progress {
                let hover = self.hover == Hit::Bar;
                let thick = if hover { 6.0 } else { 3.0 };
                let y = h - 8.0 - thick / 2.0;
                let bw = w - 2.0 * BAR_MARGIN;
                rt.FillRoundedRectangle(&rrect(BAR_MARGIN, y, BAR_MARGIN + bw, y + thick, thick / 2.0), &brush(&rt, 1.0, 1.0, 1.0, 50.0 / 255.0));
                rt.FillRoundedRectangle(&rrect(BAR_MARGIN, y, BAR_MARGIN + bw * p, y + thick, thick / 2.0), &white);
                if hover {
                    rt.FillEllipse(&D2D1_ELLIPSE { point: D2D_POINT_2F { x: BAR_MARGIN + bw * p, y: y + thick / 2.0 }, radiusX: 7.0, radiusY: 7.0 }, &white);
                }
            }
            if rt.EndDraw(None, None).is_err() { return; }

            let src = POINT::default();
            let size = SIZE { cx: W, cy: H };
            let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: (self.opacity * 255.0) as u8,
                                        AlphaFormat: AC_SRC_ALPHA as u8 };
            let _ = UpdateLayeredWindow(self.hwnd, None, None, Some(&size), self.dc, Some(&src), COLORREF(0), Some(&blend), ULW_ALPHA);
        }
    }

    pub fn under_mouse(&self) -> bool { self.hover != Hit::None }
}

impl Drop for Card {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old_bmp);
            let _ = DeleteObject(self.dib);
            let _ = DeleteDC(self.dc);
            let _ = DestroyWindow(self.hwnd);
        }
    }
}
