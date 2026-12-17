//! Spotify-like synced lyrics on the wallpaper: several bold lines, the current one bright and slightly bigger,
//! the others dimmed, the list scrolling smoothly from line to line. Drawn at screen resolution with Direct2D.
use crate::render::LyricsFrame;
use windows::core::{w, HSTRING};
use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Foundation::BOOL;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;

struct Item {
    layout: IDWriteTextLayout,
    top: f32,
    h: f32,
    glow: f32,
}

#[derive(Default)]
pub struct LyricsView {
    key: Option<(u64, usize, String, u32, u32)>,
    items: Vec<Item>,
    /// List coordinate shown at the anchor (eased towards the current line)
    scroll: f32,
    alpha: f32,
    active: usize,
    unit: f32,
}

fn ease(cur: &mut f32, target: f32, dt: f32, tau: f32) { *cur += (target - *cur) * (1.0 - (-dt / tau).exp()); }

fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// A bold sans-serif like Spotify's: "Segoe UI Variable Display" on Windows 11, else the configured family.
fn family_for(dw: &IDWriteFactory, configured: &str) -> String {
    let base = configured.trim_end_matches(" Semibold").trim_end_matches(" Bold");
    if base != "Segoe UI" { return configured.to_string(); }
    unsafe {
        let mut coll = None;
        if dw.GetSystemFontCollection(&mut coll, false).is_ok() {
            if let Some(c) = coll {
                let (mut idx, mut exists) = (0u32, BOOL(0));
                if c.FindFamilyName(w!("Segoe UI Variable Display"), &mut idx, &mut exists).is_ok() && exists.as_bool() {
                    return "Segoe UI Variable Display".into();
                }
            }
        }
    }
    "Segoe UI".into()
}

impl LyricsView {
    pub fn visible(&self) -> bool { self.alpha > 0.004 }

    fn rebuild(&mut self, dw: &IDWriteFactory, f: &LyricsFrame, size: f32, width: f32) {
        self.items.clear();
        let fam = family_for(dw, f.family);
        let Ok(fmt) = (unsafe {
            dw.CreateTextFormat(&HSTRING::from(fam.as_str()), None, DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_STYLE_NORMAL,
                                DWRITE_FONT_STRETCH_NORMAL, size, w!("fr-fr"))
        }) else { return };
        unsafe {
            let _ = fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
            let _ = fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP);
            let _ = fmt.SetLineSpacing(DWRITE_LINE_SPACING_METHOD_UNIFORM, size * 1.18, size * 0.92);
        }
        let gap = size * 0.45;
        let mut top = 0.0;
        // Item 0 is the intro placeholder shown before the first line.
        let texts = std::iter::once("♪").chain(f.lines.iter().map(|l| if l.1.trim().is_empty() { "♪" } else { l.1.trim() }));
        for t in texts {
            let wide: Vec<u16> = t.encode_utf16().collect();
            let Ok(layout) = (unsafe { dw.CreateTextLayout(&wide, &fmt, width, 10_000.0) }) else { continue };
            let mut m = DWRITE_TEXT_METRICS::default();
            let h = if unsafe { layout.GetMetrics(&mut m) }.is_ok() { m.height } else { size * 1.2 };
            self.items.push(Item { layout, top, h, glow: 0.0 });
            top += h + gap;
        }
        self.unit = size * 1.18 + gap;
    }

    /// Draws into the current Direct2D target (screen size w x h). `frame` is None when lyrics are off or absent:
    /// the last lines then fade out.
    pub fn draw(&mut self, dc: &ID2D1DeviceContext, dw: &IDWriteFactory, frame: Option<&LyricsFrame>, w: f32, h: f32, dt: f32) {
        let frame = frame.filter(|f| !f.lines.is_empty());
        ease(&mut self.alpha, if frame.is_some() { 1.0 } else { 0.0 }, dt, 0.25);
        let mut snap = false;
        if let Some(f) = frame {
            let size = (f.size * h / 1800.0 * 1.6).max(14.0);
            let width = (w * 0.7).round();
            let key = (f.id, f.lines.len(), f.family.to_string(), size as u32, width as u32);
            if self.key.as_ref() != Some(&key) {
                self.rebuild(dw, f, size, width);
                self.key = Some(key);
                snap = true;
            }
            self.active = ((f.cur + 1).max(0) as usize).min(self.items.len().saturating_sub(1));
        }
        if self.items.is_empty() || !self.visible() {
            if frame.is_none() { self.items.clear(); self.key = None; }
            return;
        }
        let act = &self.items[self.active];
        let target = act.top + act.h / 2.0;
        // Ease to the current line (a seek far away jumps instead of scrolling through the whole song).
        if snap || (target - self.scroll).abs() > h * 0.6 {
            self.scroll = target;
            for (i, it) in self.items.iter_mut().enumerate() { it.glow = if i == self.active { 1.0 } else { 0.0 }; }
        } else {
            ease(&mut self.scroll, target, dt, 0.14);
        }

        let anchor = h * 0.68;
        let unit = self.unit;
        unsafe {
            // Soft dark scrim behind the text for contrast on bright backgrounds (no hard outline).
            let stops = [
                D2D1_GRADIENT_STOP { position: 0.0, color: D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.42 * self.alpha } },
                D2D1_GRADIENT_STOP { position: 0.55, color: D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.24 * self.alpha } },
                D2D1_GRADIENT_STOP { position: 1.0, color: D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.0 } },
            ];
            let rt: &ID2D1RenderTarget = dc;
            if let Ok(coll) = rt.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP) {
                let props = D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES {
                    center: D2D_POINT_2F { x: w / 2.0, y: anchor + unit * 0.4 }, gradientOriginOffset: D2D_POINT_2F::default(),
                    radiusX: w * 0.45, radiusY: unit * 3.6 };
                if let Ok(b) = dc.CreateRadialGradientBrush(&props, None, &coll) {
                    dc.FillRectangle(&D2D_RECT_F { left: 0.0, top: anchor - unit * 3.4, right: w, bottom: anchor + unit * 4.2 }, &b);
                }
            }
            let Ok(white) = dc.CreateSolidColorBrush(&D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: 1.0 }, None) else { return };
            let x0 = (w - w * 0.7) / 2.0;
            for (i, it) in self.items.iter_mut().enumerate() {
                ease(&mut it.glow, if i == self.active { 1.0 } else { 0.0 }, dt, 0.16);
                let center = anchor + (it.top + it.h / 2.0 - self.scroll);
                let d = (center - anchor) / unit; // in lines; negative = already sung
                let fade = if d < 0.0 { 1.0 - smoothstep(0.7, 2.1, -d) } else { 1.0 - smoothstep(1.9, 3.3, d) };
                if fade <= 0.0 { continue; }
                let a = self.alpha * fade * (0.34 + 0.66 * it.glow);
                let s = 0.93 + 0.07 * it.glow;
                dc.SetTransform(&Matrix3x2 { M11: s, M12: 0.0, M21: 0.0, M22: s, M31: w / 2.0 * (1.0 - s), M32: center * (1.0 - s) });
                white.SetOpacity(a);
                dc.DrawTextLayout(D2D_POINT_2F { x: x0, y: center - it.h / 2.0 }, &it.layout, &white, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT);
            }
            dc.SetTransform(&Matrix3x2 { M11: 1.0, M12: 0.0, M21: 0.0, M22: 1.0, M31: 0.0, M32: 0.0 });
        }
    }
}
