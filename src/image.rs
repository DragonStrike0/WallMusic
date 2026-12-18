//! Cover decoding (WIC), blur and palette extraction.
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::*;

/// Premultiplied BGRA pixels.
pub struct Image {
    pub w: u32,
    pub h: u32,
    pub px: Vec<u8>,
}

/// Decodes and resizes to exactly `size` x `size` (centre crop, "cover" fit). COM must be initialised.
pub fn decode_square(data: &[u8], size: u32) -> Option<Image> {
    unsafe {
        let f: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let stream = f.CreateStream().ok()?;
        stream.InitializeFromMemory(data).ok()?;
        let dec = f.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand).ok()?;
        let frame = dec.GetFrame(0).ok()?;
        let (mut w, mut h) = (0u32, 0u32);
        frame.GetSize(&mut w, &mut h).ok()?;
        if w == 0 || h == 0 { return None; }
        // Centre crop to a square, then scale.
        let side = w.min(h);
        let clip = f.CreateBitmapClipper().ok()?;
        let rect = WICRect { X: ((w - side) / 2) as i32, Y: ((h - side) / 2) as i32, Width: side as i32, Height: side as i32 };
        clip.Initialize(&frame, &rect).ok()?;
        let scaler = f.CreateBitmapScaler().ok()?;
        scaler.Initialize(&clip, size, size, WICBitmapInterpolationModeHighQualityCubic).ok()?;
        let conv = f.CreateFormatConverter().ok()?;
        conv.Initialize(&scaler, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom).ok()?;
        let mut px = vec![0u8; (size * size * 4) as usize];
        conv.CopyPixels(std::ptr::null(), size * 4, &mut px).ok()?;
        Some(Image { w: size, h: size, px })
    }
}

/// Separable box blur, repeated (approximates a gaussian). In place on BGRA.
pub fn blur(img: &mut Image, radius: usize, passes: usize) {
    let (w, h) = (img.w as usize, img.h as usize);
    let mut tmp = vec![0u8; img.px.len()];
    for _ in 0..passes {
        for (src_is_px, horizontal) in [(true, true), (false, false)] {
            let (src, dst): (&[u8], &mut [u8]) = if src_is_px { (&img.px, &mut tmp) } else { (&tmp, &mut img.px) };
            let (outer, inner) = if horizontal { (h, w) } else { (w, h) };
            for o in 0..outer {
                for c in 0..4 {
                    let at = |i: usize| -> usize { if horizontal { (o * w + i) * 4 + c } else { (i * w + o) * 4 + c } };
                    let mut acc: u32 = 0;
                    let r = radius as isize;
                    for k in -r..=r { acc += src[at(k.clamp(0, inner as isize - 1) as usize)] as u32; }
                    for i in 0..inner {
                        dst[at(i)] = (acc / (2 * radius as u32 + 1)) as u8;
                        let add = (i as isize + r + 1).min(inner as isize - 1) as usize;
                        let sub = (i as isize - r).max(0) as usize;
                        acc = acc + src[at(add)] as u32 - src[at(sub)] as u32;
                    }
                }
            }
        }
    }
}

pub type Rgb = [f32; 3];

#[derive(Clone)]
pub struct Palette {
    pub bg: Rgb,
    pub main: Rgb,
    pub highlight: Rgb,
    pub shadow: Rgb,
    pub accent: Rgb,
}

impl Default for Palette {
    fn default() -> Self {
        let c = |r: u8, g: u8, b: u8| [r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0];
        Palette { bg: c(15, 20, 30), main: c(30, 30, 40), highlight: c(255, 255, 255), shadow: c(0, 20, 50), accent: c(80, 120, 200) }
    }
}

impl Palette {
    pub fn lerp(&mut self, to: &Palette, t: f32) {
        for (a, b) in [(&mut self.bg, &to.bg), (&mut self.main, &to.main), (&mut self.highlight, &to.highlight),
                       (&mut self.shadow, &to.shadow), (&mut self.accent, &to.accent)] {
            for i in 0..3 { a[i] += (b[i] - a[i]) * t; }
        }
    }
}

fn to_hsv(c: Rgb) -> (f32, f32, f32) {
    let (mx, mn) = (c[0].max(c[1]).max(c[2]), c[0].min(c[1]).min(c[2]));
    let d = mx - mn;
    let h = if d == 0.0 { -1.0 } else if mx == c[0] { ((c[1] - c[2]) / d).rem_euclid(6.0) / 6.0 }
            else if mx == c[1] { ((c[2] - c[0]) / d + 2.0) / 6.0 } else { ((c[0] - c[1]) / d + 4.0) / 6.0 };
    (h, if mx == 0.0 { 0.0 } else { d / mx }, mx)
}

fn from_hsv(h: f32, s: f32, v: f32) -> Rgb {
    let h = h.max(0.0) * 6.0;
    let i = h.floor() as i32 % 6;
    let f = h - h.floor();
    let (p, q, t) = (v * (1.0 - s), v * (1.0 - s * f), v * (1.0 - s * (1.0 - f)));
    match i { 0 => [v, t, p], 1 => [q, v, p], 2 => [p, v, t], 3 => [p, q, v], 4 => [t, p, v], _ => [v, p, q] }
}

fn scale(c: Rgb, k: f32) -> Rgb { [(c[0] * k).min(1.0), (c[1] * k).min(1.0), (c[2] * k).min(1.0)] }

/// Qt-like lighter(): scales the HSV value (and lowers saturation when it would overflow).
fn lighter(c: Rgb, k: f32) -> Rgb {
    let (h, s, v) = to_hsv(c);
    let nv = v * k;
    if nv <= 1.0 { from_hsv(h, s, nv) } else { from_hsv(h, (s - (nv - 1.0)).max(0.0), 1.0) }
}

fn vivid(c: Rgb, min_s: f32, min_v: f32) -> Rgb {
    let (h, s, v) = to_hsv(c);
    from_hsv(h, if s > 0.05 { s.max(min_s) } else { s }, v.max(min_v))
}

/// Dominant colour + contrasting accent, by median cut on a 32x32 version of the cover.
pub fn palette(img: &Image) -> Palette {
    let mut px: Vec<Rgb> = img.px.chunks_exact(4)
        .map(|p| [p[2] as f32 / 255.0, p[1] as f32 / 255.0, p[0] as f32 / 255.0]).collect();
    let mut boxes: Vec<std::ops::Range<usize>> = vec![0..px.len()];
    while boxes.len() < 6 {
        // Split the box with the widest channel range at its median.
        let mut best = (0usize, 0usize, -1.0f32);
        for (bi, r) in boxes.iter().enumerate() {
            if r.len() < 2 { continue; }
            for ch in 0..3 {
                let (mn, mx) = px[r.clone()].iter().fold((1f32, 0f32), |(a, b), p| (a.min(p[ch]), b.max(p[ch])));
                if mx - mn > best.2 { best = (bi, ch, mx - mn); }
            }
        }
        if best.2 <= 0.0 { break; }
        let r = boxes.remove(best.0);
        px[r.clone()].sort_by(|a, b| a[best.1].partial_cmp(&b[best.1]).unwrap());
        let mid = r.start + r.len() / 2;
        boxes.push(r.start..mid);
        boxes.push(mid..r.end);
    }
    let colors: Vec<(usize, Rgb)> = boxes.iter().filter(|r| !r.is_empty()).map(|r| {
        let n = r.len() as f32;
        let s = px[r.clone()].iter().fold([0f32; 3], |a, p| [a[0] + p[0], a[1] + p[1], a[2] + p[2]]);
        (r.len(), [s[0] / n, s[1] / n, s[2] / n])
    }).collect();
    let score = |(n, c): &(usize, Rgb)| { let (_, s, v) = to_hsv(*c); *n as f32 * (0.25 + s) * (0.3 + v) };
    let main_i = (0..colors.len()).max_by(|&a, &b| score(&colors[a]).partial_cmp(&score(&colors[b])).unwrap()).unwrap_or(0);
    let main = colors[main_i].1;
    let (mh, _, _) = to_hsv(main);
    let accent = colors.iter().enumerate().filter(|(i, _)| *i != main_i).map(|(_, c)| c.1)
        .max_by(|a, b| {
            let d = |c: &Rgb| { let (h, s, _) = to_hsv(*c); if h < 0.0 || mh < 0.0 { s * 0.5 } else { let d = (h - mh).abs(); d.min(1.0 - d) + s * 0.3 } };
            d(a).partial_cmp(&d(b)).unwrap()
        })
        .unwrap_or_else(|| lighter(main, 1.3));
    let main = vivid(main, 0.35, 0.45);
    let accent = vivid(accent, 0.4, 0.6);
    from_colors(main, accent)
}

/// Colour themes: (key, menu label, main, accent).
pub const PRESETS: [(&str, &str, u32, u32); 6] = [
    ("neon", "Néon", 0x7b2ff7, 0x00e5ff),
    ("sunset", "Coucher de soleil", 0xff5e62, 0xffb347),
    ("ocean", "Océan", 0x1565c0, 0x26e0c8),
    ("pastel", "Pastel", 0xb39ddb, 0xffc1d6),
    ("forest", "Forêt", 0x2e7d32, 0xc6e377),
    ("mono", "Monochrome", 0x8a8f98, 0xffffff),
];

fn hex(v: u32) -> Rgb { [((v >> 16) & 255) as f32 / 255.0, ((v >> 8) & 255) as f32 / 255.0, (v & 255) as f32 / 255.0] }

pub fn parse_hex(s: &str) -> Option<Rgb> {
    let s = s.trim().trim_start_matches('#');
    (s.len() == 6).then(|| u32::from_str_radix(s, 16).ok()).flatten().map(hex)
}

fn from_colors(main: Rgb, accent: Rgb) -> Palette {
    Palette { bg: scale(main, 1.0 / 4.5), main, highlight: lighter(main, 1.7), shadow: scale(main, 1.0 / 1.5), accent }
}

/// Final palette: the cover's (or a fixed colour, or a preset), then saturation and brightness.
pub fn themed(cover: Option<&Palette>, t: &crate::config::Theme) -> Palette {
    let base = match t.mode.as_str() {
        "fixed" => {
            let m = parse_hex(&t.color).unwrap_or(hex(0x4f78c8));
            let (h, s, v) = to_hsv(m);
            from_colors(m, from_hsv((h.max(0.0) + 0.12).fract(), s, (v * 1.3).min(1.0)))
        }
        "preset" => {
            let p = PRESETS.iter().find(|p| p.0 == t.preset).unwrap_or(&PRESETS[0]);
            from_colors(hex(p.2), hex(p.3))
        }
        _ => cover.cloned().unwrap_or_default(),
    };
    let (sat, bri) = (t.saturation.clamp(0.0, 2.0), t.brightness.clamp(0.2, 2.0));
    if (sat - 1.0).abs() < 1e-3 && (bri - 1.0).abs() < 1e-3 { return base; }
    let adj = |c: Rgb| { let (h, s, v) = to_hsv(c); from_hsv(h, (s * sat).min(1.0), (v * bri).min(1.0)) };
    Palette { bg: adj(base.bg), main: adj(base.main), highlight: adj(base.highlight), shadow: adj(base.shadow), accent: adj(base.accent) }
}

/// Card background: the main colour, kept dark enough for white text.
pub fn card_color(main: Rgb) -> Rgb {
    let (h, s, v) = to_hsv(main);
    from_hsv(h, s, v.min(0.42))
}
