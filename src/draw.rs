//! Drawing vocabulary of the island: icons, rings, battery, rolling digits, round buttons.
use crate::activity::Sym;
use crate::image::Rgb;
use windows::core::{w, Interface, HSTRING};
use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Foundation::BOOL;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;

pub fn ease(cur: &mut f32, target: f32, dt: f32, tau: f32) { *cur += (target - *cur) * (1.0 - (-dt / tau).exp()); }
pub fn sm(a: f32, b: f32, x: f32) -> f32 { let t = ((x - a) / (b - a)).clamp(0.0, 1.0); t * t * (3.0 - 2.0 * t) }
pub fn mix(a: f32, b: f32, t: f32) -> f32 { a + (b - a) * t }
pub fn lerp3(a: Rgb, b: Rgb, t: f32) -> Rgb { [mix(a[0], b[0], t), mix(a[1], b[1], t), mix(a[2], b[2], t)] }
pub fn pt(x: f32, y: f32) -> D2D_POINT_2F { D2D_POINT_2F { x, y } }
pub fn rect(l: f32, t: f32, r: f32, b: f32) -> D2D_RECT_F { D2D_RECT_F { left: l, top: t, right: r, bottom: b } }
pub fn rrect(l: f32, t: f32, r: f32, b: f32, rad: f32) -> D2D1_ROUNDED_RECT { D2D1_ROUNDED_RECT { rect: rect(l, t, r, b), radiusX: rad, radiusY: rad } }

/// Digits of equal width, so that a running time does not shiver.
pub struct Digits { fmt: IDWriteTextFormat, digit: f32, colon: f32, size: f32 }

impl Digits {
    pub fn width(&self, s: &str) -> f32 { s.chars().map(|c| if c == ':' { self.colon } else { self.digit }).sum() }
}

pub struct Fonts {
    pub title: IDWriteTextFormat,
    pub artist: IDWriteTextFormat,
    pub lyric: IDWriteTextFormat,
    pub small: IDWriteTextFormat,
    pub small_r: IDWriteTextFormat,
    pub small_c: IDWriteTextFormat,
    pub peek_title: IDWriteTextFormat,
    pub peek_artist: IDWriteTextFormat,
    /// Alerts, buttons (the interface font, whatever the music fonts are)
    pub label: IDWriteTextFormat,
    pub label_r: IDWriteTextFormat,
    pub label_c: IDWriteTextFormat,
    pub sub: IDWriteTextFormat,
    pub sub_r: IDWriteTextFormat,
    pub clock: IDWriteTextFormat,
    pub big_r: IDWriteTextFormat,
    pub num: Digits,
    pub num_big: Digits,
    icon: Vec<IDWriteTextFormat>,
}

const ICON_SIZES: [f32; 3] = [13.0, 17.0, 20.0];

impl Fonts {
    pub fn new(dw: &IDWriteFactory, coll: Option<&IDWriteFontCollection>, t: &crate::config::Text) -> Fonts {
        let has = |fam: &str| unsafe {
            let mut sys = None;
            if coll.is_none() { let _ = dw.GetSystemFontCollection(&mut sys, false); }
            let Some(c) = coll.cloned().or(sys) else { return false };
            let (mut i, mut ok) = (0u32, BOOL(0));
            c.FindFamilyName(&HSTRING::from(fam), &mut i, &mut ok).is_ok() && ok.as_bool()
        };
        // Windows 11 fonts, with their Windows 10 equivalents
        let ui = if has("Segoe UI Variable Display") { "Segoe UI Variable Display" } else { "Segoe UI" };
        let icons = if has("Segoe Fluent Icons") { "Segoe Fluent Icons" } else { "Segoe MDL2 Assets" };
        let (n, it) = (DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STYLE_ITALIC);
        let (l, r, c) = (DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_TEXT_ALIGNMENT_CENTER);
        let mk = |fam: &str, size: f32, weight: i32, style: DWRITE_FONT_STYLE, align: DWRITE_TEXT_ALIGNMENT| unsafe {
            let weight = DWRITE_FONT_WEIGHT(weight);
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
        let digits = |size: f32, weight: i32| {
            let fmt = mk(ui, size, weight, n, c);
            Digits { digit: measure(dw, "0", &fmt), colon: measure(dw, ":", &fmt) + size * 0.03, fmt, size }
        };
        Fonts {
            title: mk(&t.font_family_title, 19.0, 600, n, l),
            artist: mk(&t.font_family_artist, 14.0, 400, n, l),
            lyric: mk(&t.font_family_lyrics, 13.0, 400, it, l),
            small: mk("Segoe UI", 11.0, 400, n, l),
            small_r: mk("Segoe UI", 11.0, 400, n, r),
            small_c: mk(ui, 9.5, 700, n, c),
            peek_title: mk(&t.font_family_title, 14.0, 600, n, l),
            peek_artist: mk(&t.font_family_artist, 12.0, 400, n, l),
            label: mk(ui, 14.0, 600, n, l),
            label_r: mk(ui, 14.0, 600, n, r),
            label_c: mk(ui, 13.0, 600, n, c),
            sub: mk(ui, 12.0, 400, n, l),
            sub_r: mk(ui, 12.0, 600, n, r),
            clock: mk(ui, 40.0, 350, n, l),
            big_r: mk(ui, 27.0, 600, n, r),
            num: digits(14.5, 600),
            num_big: digits(41.0, 350),
            icon: ICON_SIZES.iter().map(|s| mk(icons, *s, 400, n, c)).collect(),
        }
    }
}

pub fn measure(dw: &IDWriteFactory, s: &str, fmt: &IDWriteTextFormat) -> f32 {
    let t: Vec<u16> = s.encode_utf16().collect();
    let mut m = DWRITE_TEXT_METRICS::default();
    unsafe {
        let Ok(l) = dw.CreateTextLayout(&t, fmt, 4000.0, 100.0) else { return 0.0 };
        let _ = l.GetMetrics(&mut m);
    }
    m.widthIncludingTrailingWhitespace
}

pub enum Icon { Play, Pause, Prev, Next, Speaker(f32), Cross }

fn glyph(s: Sym) -> &'static str {
    match s {
        Sym::Headphones => "\u{E7F6}", Sym::Speaker => "\u{E7F5}", Sym::Screen => "\u{E7F4}", Sym::Mic => "\u{E720}", Sym::Camera => "\u{E714}",
        Sym::Wifi => "\u{E701}", Sym::NoNetwork => "\u{EB5E}", Sym::Drive => "\u{E88E}", Sym::Eject => "\u{F847}", Sym::Download => "\u{E896}",
        Sym::Bell => "\u{EA8F}", Sym::Caps | Sym::Battery => "",
    }
}
pub const TIMER: &str = "\u{E916}";
pub const HISTORY: &str = "\u{E81C}";
pub const REPEAT: &str = "\u{E72C}";
pub const MUTED: &str = "\u{E74F}";

/// Brushes and shapes on one render target.
#[derive(Clone, Copy)]
pub struct Pen<'a> { pub rt: &'a ID2D1RenderTarget, pub fac: &'a ID2D1Factory, pub f: &'a Fonts, pub dw: &'a IDWriteFactory }

impl Pen<'_> {
    pub fn solid(&self, c: Rgb, a: f32) -> ID2D1SolidColorBrush {
        unsafe { self.rt.CreateSolidColorBrush(&D2D1_COLOR_F { r: c[0], g: c[1], b: c[2], a }, None).unwrap() }
    }
    pub fn white(&self, a: f32) -> ID2D1SolidColorBrush { self.solid([1.0; 3], a) }

    pub fn text(&self, s: &str, fmt: &IDWriteTextFormat, x: f32, y: f32, wd: f32, h: f32, c: Rgb, a: f32) {
        if s.is_empty() || a <= 0.004 || wd <= 0.0 { return; }
        let t: Vec<u16> = s.encode_utf16().collect();
        unsafe { self.rt.DrawText(&t, fmt, &rect(x, y, x + wd, y + h), &self.solid(c, a), D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL); }
    }
    pub fn circle(&self, x: f32, y: f32, r: f32, c: Rgb, a: f32) {
        unsafe { self.rt.FillEllipse(&D2D1_ELLIPSE { point: pt(x, y), radiusX: r, radiusY: r }, &self.solid(c, a)); }
    }
    pub fn bar(&self, x: f32, y: f32, wd: f32, half: f32, c: Rgb, a: f32) {
        unsafe { self.rt.FillRoundedRectangle(&rrect(x, y - half, x + wd.max(0.0), y + half, half.min(wd / 2.0)), &self.solid(c, a)); }
    }

    /// Symbol from the Windows icon font, centred. `size`: 0 small, 1 medium, 2 large.
    pub fn glyph(&self, g: &str, size: usize, x: f32, y: f32, c: Rgb, a: f32) {
        self.text(g, &self.f.icon[size], x - 20.0, y - 20.0, 40.0, 40.0, c, a);
    }

    pub fn sym(&self, s: Sym, size: usize, x: f32, y: f32, c: Rgb, a: f32) {
        if s != Sym::Caps { self.glyph(glyph(s), size, x, y, c, a); return; }
        // Caps Lock: the arrow over a bar printed on the key
        let k = ICON_SIZES[size] / 17.0;
        let p = |dx: f32, dy: f32| pt(x + dx * k, y + dy * k);
        self.poly(&[p(0.0, -8.0), p(7.5, -0.5), p(3.4, -0.5), p(3.4, 3.8), p(-3.4, 3.8), p(-3.4, -0.5), p(-7.5, -0.5)], c, a);
        self.bar(x - 3.4 * k, y + 6.8 * k, 6.8 * k, 1.1 * k, c, a);
    }

    pub fn poly(&self, p: &[D2D_POINT_2F], c: Rgb, a: f32) {
        unsafe {
            let Ok(g) = self.fac.CreatePathGeometry() else { return };
            let Ok(s) = g.Open() else { return };
            s.BeginFigure(p[0], D2D1_FIGURE_BEGIN_FILLED);
            for q in &p[1..] { s.AddLine(*q); }
            s.EndFigure(D2D1_FIGURE_END_CLOSED);
            let _ = s.Close();
            self.rt.FillGeometry(&g, &self.solid(c, a), None);
        }
    }

    fn round_caps(&self) -> Option<ID2D1StrokeStyle> {
        let p = D2D1_STROKE_STYLE_PROPERTIES { startCap: D2D1_CAP_STYLE_ROUND, endCap: D2D1_CAP_STYLE_ROUND, dashCap: D2D1_CAP_STYLE_ROUND,
                                               lineJoin: D2D1_LINE_JOIN_ROUND, miterLimit: 1.0, ..Default::default() };
        unsafe { self.fac.CreateStrokeStyle(&p, None).ok() }
    }

    /// Ring filled clockwise from the top.
    pub fn ring(&self, x: f32, y: f32, r: f32, width: f32, frac: f32, c: Rgb, a: f32) {
        unsafe {
            self.rt.DrawEllipse(&D2D1_ELLIPSE { point: pt(x, y), radiusX: r, radiusY: r }, &self.solid(c, 0.28 * a), width, None);
            let f = frac.clamp(0.0, 1.0);
            if f < 0.004 { return; }
            if f > 0.996 { self.rt.DrawEllipse(&D2D1_ELLIPSE { point: pt(x, y), radiusX: r, radiusY: r }, &self.solid(c, a), width, None); return; }
            let Ok(g) = self.fac.CreatePathGeometry() else { return };
            let Ok(s) = g.Open() else { return };
            let ang = f * std::f32::consts::TAU;
            s.BeginFigure(pt(x, y - r), D2D1_FIGURE_BEGIN_HOLLOW);
            s.AddArc(&D2D1_ARC_SEGMENT { point: pt(x + r * ang.sin(), y - r * ang.cos()), size: D2D_SIZE_F { width: r, height: r }, rotationAngle: 0.0,
                                         sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE, arcSize: if f > 0.5 { D2D1_ARC_SIZE_LARGE } else { D2D1_ARC_SIZE_SMALL } });
            s.EndFigure(D2D1_FIGURE_END_OPEN);
            let _ = s.Close();
            self.rt.DrawGeometry(&g, &self.solid(c, a), width, self.round_caps().as_ref());
        }
    }

    /// Battery as on the iPhone, 27 x 13, with its left edge at x. `fill` is the level drawn (it rises when plugged in).
    pub fn battery(&self, x: f32, y: f32, fill: f32, charging: bool, c: Rgb, a: f32) {
        unsafe {
            let (w, h) = (24.0, 12.5);
            self.rt.DrawRoundedRectangle(&rrect(x + 0.5, y - h / 2.0, x + w, y + h / 2.0, 3.9), &self.white(0.42 * a), 1.0, None);
            self.rt.FillRoundedRectangle(&rrect(x + w + 1.4, y - 2.1, x + w + 3.0, y + 2.1, 1.0), &self.white(0.5 * a));
            let iw = (w - 4.5) * fill.clamp(0.0, 1.0);
            self.rt.FillRoundedRectangle(&rrect(x + 2.5, y - h / 2.0 + 2.0, x + 2.5 + iw.max(1.5), y + h / 2.0 - 2.0, 2.3_f32.min(iw.max(1.5) / 2.0)), &self.solid(c, a));
        }
        if charging {
            let (cx, k) = (x + 12.2, 1.0);
            let bolt = |k: f32| [(1.8, -6.6), (-3.6, 0.8), (-0.4, 0.8), (-1.8, 6.6), (3.6, -0.8), (0.4, -0.8)].map(|(dx, dy)| pt(cx + dx * k, y + dy * k));
            self.poly(&bolt(k * 1.32), [0.0; 3], a);
            self.poly(&bolt(k), [1.0; 3], a);
        }
    }

    /// Text of digits ending at `right`, each changed digit rolling from `old` (t: 0..1).
    #[allow(clippy::too_many_arguments)]
    pub fn digits(&self, d: &Digits, s: &str, old: &str, t: f32, right: f32, cy: f32, c: Rgb, a: f32) {
        let (n, o): (Vec<char>, Vec<char>) = (s.chars().rev().collect(), old.chars().rev().collect());
        let t = t * t * (3.0 - 2.0 * t);
        let mut x = right;
        for i in 0..n.len().max(o.len()) {
            let (new, prev) = (n.get(i), o.get(i));
            let w = if new.or(prev) == Some(&':') { d.colon } else { d.digit };
            x -= w;
            let put = |ch: Option<&char>, dy: f32, k: f32| if let Some(ch) = ch {
                let lift = if *ch == ':' { -d.size * 0.06 } else { 0.0 };
                self.text(&ch.to_string(), &d.fmt, x - 4.0, cy - d.size + dy + lift, w + 8.0, d.size * 2.0, c, a * k);
            };
            if new == prev || t >= 1.0 { put(new, 0.0, 1.0); }
            else { put(prev, -d.size * 0.45 * t, (1.0 - t * 1.6).max(0.0)); put(new, d.size * 0.45 * (1.0 - t), sm(0.25, 1.0, t)); }
        }
    }

    /// Draws `f` scaled by `k` around (x, y).
    pub fn scaled(&self, x: f32, y: f32, k: f32, f: impl Fn()) {
        unsafe {
            let mut m = Matrix3x2::default();
            self.rt.GetTransform(&mut m);
            // the transforms used here only scale and move
            self.rt.SetTransform(&matrix(m.M31 + m.M11 * x * (1.0 - k), m.M32 + m.M22 * y * (1.0 - k), m.M11 * k));
            f();
            self.rt.SetTransform(&m);
        }
    }

    /// Round button: tinted disc and its symbol.
    pub fn button(&self, icon: Icon, x: f32, y: f32, r: f32, c: Rgb, hover: bool, a: f32) {
        self.circle(x, y, r, c, (if hover { 0.36 } else { 0.24 }) * a);
        self.icon(icon, x, y, r * 0.78, c, a);
    }

    pub fn chip(&self, s: &str, x: f32, y: f32, w: f32, h: f32, hover: bool, a: f32) {
        unsafe { self.rt.FillRoundedRectangle(&rrect(x, y, x + w, y + h, h / 2.0), &self.white(if hover { 0.26 } else { 0.14 } * a)); }
        self.text(s, &self.f.label_c, x, y - 0.5, w, h, [1.0; 3], a);
    }

    /// Media icons centred on (cx, cy), `size` high.
    pub fn icon(&self, icon: Icon, cx: f32, cy: f32, size: f32, c: Rgb, a: f32) {
        let h = size / 2.0;
        let poly = |p: &[(f32, f32)]| self.poly(&p.iter().map(|q| pt(cx + q.0, cy + q.1)).collect::<Vec<_>>(), c, a);
        let bar = |x: f32, wd: f32| unsafe { self.rt.FillRoundedRectangle(&rrect(cx + x, cy - h, cx + x + wd, cy + h, wd / 2.0), &self.solid(c, a)) };
        match icon {
            Icon::Play => poly(&[(-h * 0.75, -h), (h, 0.0), (-h * 0.75, h)]),
            Icon::Pause => { bar(-h * 0.8, h * 0.55); bar(h * 0.25, h * 0.55); }
            Icon::Next => { poly(&[(-h * 0.85, -h), (h * 0.45, 0.0), (-h * 0.85, h)]); bar(h * 0.5, h * 0.3); }
            Icon::Prev => { poly(&[(h * 0.85, -h), (-h * 0.45, 0.0), (h * 0.85, h)]); bar(-h * 0.8, h * 0.3); }
            Icon::Cross => unsafe {
                let (k, b, st) = (h * 0.78, self.solid(c, a), self.round_caps());
                self.rt.DrawLine(pt(cx - k, cy - k), pt(cx + k, cy + k), &b, 2.4, st.as_ref());
                self.rt.DrawLine(pt(cx + k, cy - k), pt(cx - k, cy + k), &b, 2.4, st.as_ref());
            },
            Icon::Speaker(v) => {
                poly(&[(-h, -h * 0.35), (-h * 0.45, -h * 0.35), (h * 0.1, -h), (h * 0.1, h), (-h * 0.45, h * 0.35), (-h, h * 0.35)]);
                // level bars instead of sound waves
                for i in 0..3 {
                    let on = v > i as f32 / 3.0 + 0.01;
                    let bh = h * (0.35 + 0.3 * i as f32);
                    let x = cx + h * 0.4 + i as f32 * h * 0.42;
                    unsafe { self.rt.FillRectangle(&rect(x, cy - bh, x + h * 0.22, cy + bh), &self.solid(c, if on { a } else { a * 0.3 })); }
                }
            }
        }
    }
}

/// Bundled fonts (Fonts\*.ttf next to the exe), visible to DirectWrite only for this app.
pub fn bundled_fonts(dw: &IDWriteFactory) -> Option<IDWriteFontCollection> {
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

pub fn matrix(x: f32, y: f32, k: f32) -> Matrix3x2 { Matrix3x2 { M11: k, M12: 0.0, M21: 0.0, M22: k, M31: x, M32: y } }
