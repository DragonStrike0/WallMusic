//! Direct3D 11 renderer: full-screen pixel shaders, one small swap chain per screen, lyrics with Direct2D.
use crate::audio::{AudioState, N_BANDS};
use crate::image::{self, Palette};
use windows::core::{s, Interface, HSTRING, PCSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::System::LibraryLoader::*;

const HLSL: &str = include_str!("shaders/effects.hlsl");

pub const EFFECTS: [(&str, &str); 7] = [
    ("ribbon", "Rubans"),
    ("lava", "Lave"),
    ("cover", "Pochette floutée"),
    ("spectrum", "Spectre circulaire"),
    ("starfield", "Champ d'étoiles"),
    ("aurora", "Aurore boréale"),
    ("nebula", "Nébuleuse liquide"),
];

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Globals {
    res: [f32; 2], time: f32, trans: f32,
    bass: f32, mid: f32, treble: f32, level: f32,
    bass_s: f32, mid_s: f32, pulse: f32, beat: f32,
    energy: f32, mood: f32, cover_ok: f32, angle: f32,
    c_bg: [f32; 4], c_main: [f32; 4], c_accent: [f32; 4], c_high: [f32; 4], c_shadow: [f32; 4],
    spec: [[f32; 4]; 16],
    blobs: [[f32; 4]; 6],
    extra: [f32; 4],
}

type D3DCompileFn = unsafe extern "system" fn(
    *const core::ffi::c_void, usize, PCSTR, *const core::ffi::c_void, *const core::ffi::c_void, PCSTR, PCSTR, u32, u32,
    *mut Option<ID3DBlob>, *mut Option<ID3DBlob>) -> windows::core::HRESULT;

/// Compiles entry points from the embedded HLSL. d3dcompiler_47.dll is loaded only for this, then freed.
fn compile(entries: &[(&str, &str)]) -> windows::core::Result<Vec<Vec<u8>>> {
    unsafe {
        let lib = LoadLibraryW(windows::core::w!("d3dcompiler_47.dll"))?;
        let f = GetProcAddress(lib, s!("D3DCompile")).ok_or_else(windows::core::Error::from_win32)?;
        let d3dcompile: D3DCompileFn = std::mem::transmute(f);
        let mut out = Vec::new();
        let mut err_msg = None;
        for (entry, target) in entries {
            let (e, t) = (format!("{entry}\0"), format!("{target}\0"));
            let mut code: Option<ID3DBlob> = None;
            let mut errs: Option<ID3DBlob> = None;
            let hr = d3dcompile(HLSL.as_ptr() as _, HLSL.len(), s!("effects.hlsl"), std::ptr::null(), std::ptr::null(),
                                PCSTR(e.as_ptr()), PCSTR(t.as_ptr()), 1 << 15 /* OPTIMIZATION_LEVEL3 */, 0, &mut code, &mut errs);
            if hr.is_err() {
                let msg = errs.map(|b| String::from_utf8_lossy(std::slice::from_raw_parts(b.GetBufferPointer() as *const u8, b.GetBufferSize())).to_string()).unwrap_or_default();
                err_msg = Some((hr, format!("{entry}: {msg}")));
                break;
            }
            let b = code.unwrap();
            out.push(std::slice::from_raw_parts(b.GetBufferPointer() as *const u8, b.GetBufferSize()).to_vec());
        }
        let _ = FreeLibrary(lib);
        if let Some((hr, msg)) = err_msg {
            crate::warn!("Shader : {msg}");
            return Err(windows::core::Error::new(hr, msg));
        }
        Ok(out)
    }
}

pub struct Gpu {
    pub device: ID3D11Device,
    ctx: ID3D11DeviceContext,
    factory: IDXGIFactory2,
    vs: ID3D11VertexShader,
    blend_ps: ID3D11PixelShader,
    ps: Option<(String, ID3D11PixelShader)>,
    cb: ID3D11Buffer,
    sampler: ID3D11SamplerState,
    alpha_blend: ID3D11BlendState,
    cover: Option<ID3D11ShaderResourceView>,
    cover_blur: Option<ID3D11ShaderResourceView>,
    d2d: ID2D1DeviceContext,
    dwrite: IDWriteFactory,
    fmt_cache: Option<(String, f32, IDWriteTextFormat, IDWriteTextFormat)>,
}

pub struct Surface {
    #[allow(dead_code)]
    pub hwnd: HWND,
    swap: IDXGISwapChain1,
    rtv: ID3D11RenderTargetView,
    back: ID3D11Texture2D,
    target: ID2D1Bitmap1,
    pub w: u32,
    pub h: u32,
    pub scale: f32,
    snap: Option<ID3D11ShaderResourceView>,
    pub want_snapshot: bool,
    pub trans: f32,
}

/// Per-screen simulation state (CPU side).
#[derive(Default)]
pub struct EffectState {
    pub time: f32,
    pub angle: f32,
    pub cover_angle: f32,
    pub star_z: f32,
    pub star_speed: f32,
    blobs: Vec<[f32; 5]>, // x, y, r, dx, dy (reference px)
}

fn rgba(c: [f32; 3]) -> [f32; 4] { [c[0], c[1], c[2], 1.0] }

impl Gpu {
    pub fn new() -> windows::core::Result<Gpu> {
        unsafe {
            let mut device = None;
            let mut ctx = None;
            D3D11CreateDevice(None, D3D_DRIVER_TYPE_HARDWARE, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                              Some(&[D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_10_1, D3D_FEATURE_LEVEL_10_0]),
                              D3D11_SDK_VERSION, Some(&mut device), None, Some(&mut ctx))?;
            let device: ID3D11Device = device.unwrap();
            let ctx = ctx.unwrap();
            let dxgi: IDXGIDevice = device.cast()?;
            let _ = dxgi.cast::<IDXGIDevice1>().map(|d| d.SetMaximumFrameLatency(1));
            let factory: IDXGIFactory2 = dxgi.GetAdapter()?.GetParent()?;

            let code = compile(&[("vs_main", "vs_4_0"), ("ps_blend", "ps_4_0")])?;
            let mut vs = None;
            device.CreateVertexShader(&code[0], None, Some(&mut vs))?;
            let mut blend_ps = None;
            device.CreatePixelShader(&code[1], None, Some(&mut blend_ps))?;

            let mut cb = None;
            device.CreateBuffer(&D3D11_BUFFER_DESC { ByteWidth: std::mem::size_of::<Globals>() as u32, Usage: D3D11_USAGE_DEFAULT,
                                                     BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32, ..Default::default() }, None, Some(&mut cb))?;
            let mut sampler = None;
            device.CreateSamplerState(&D3D11_SAMPLER_DESC { Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR, AddressU: D3D11_TEXTURE_ADDRESS_MIRROR,
                AddressV: D3D11_TEXTURE_ADDRESS_MIRROR, AddressW: D3D11_TEXTURE_ADDRESS_CLAMP, MaxLOD: f32::MAX, ..Default::default() }, Some(&mut sampler))?;
            let mut bd = D3D11_BLEND_DESC::default();
            bd.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
                BlendEnable: TRUE, SrcBlend: D3D11_BLEND_SRC_ALPHA, DestBlend: D3D11_BLEND_INV_SRC_ALPHA, BlendOp: D3D11_BLEND_OP_ADD,
                SrcBlendAlpha: D3D11_BLEND_ONE, DestBlendAlpha: D3D11_BLEND_ZERO, BlendOpAlpha: D3D11_BLEND_OP_ADD,
                RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8 };
            let mut alpha_blend = None;
            device.CreateBlendState(&bd, Some(&mut alpha_blend))?;

            let d2f: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let d2d = d2f.CreateDevice(&dxgi)?.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;

            Ok(Gpu { device, ctx, factory, vs: vs.unwrap(), blend_ps: blend_ps.unwrap(), ps: None, cb: cb.unwrap(),
                     sampler: sampler.unwrap(), alpha_blend: alpha_blend.unwrap(), cover: None, cover_blur: None, d2d, dwrite, fmt_cache: None })
        }
    }

    /// Compiles the effect's shader if it is not the current one (only one effect is kept in memory).
    pub fn set_effect(&mut self, key: &str) {
        if self.ps.as_ref().map_or(false, |(k, _)| k == key) { return; }
        let key = if EFFECTS.iter().any(|(k, _)| *k == key) { key } else { "ribbon" };
        match compile(&[(&format!("ps_{key}"), "ps_4_0")]) {
            Ok(code) => unsafe {
                let mut ps = None;
                if self.device.CreatePixelShader(&code[0], None, Some(&mut ps)).is_ok() {
                    self.ps = Some((key.to_string(), ps.unwrap()));
                }
            },
            Err(e) => crate::warn!("Effet {key} indisponible : {e}"),
        }
    }

    fn texture(&self, img: &image::Image) -> Option<ID3D11ShaderResourceView> {
        unsafe {
            let desc = D3D11_TEXTURE2D_DESC { Width: img.w, Height: img.h, MipLevels: 1, ArraySize: 1, Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 }, Usage: D3D11_USAGE_IMMUTABLE,
                BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32, ..Default::default() };
            let init = D3D11_SUBRESOURCE_DATA { pSysMem: img.px.as_ptr() as _, SysMemPitch: img.w * 4, SysMemSlicePitch: 0 };
            let mut tex = None;
            self.device.CreateTexture2D(&desc, Some(&init), Some(&mut tex)).ok()?;
            let mut srv = None;
            self.device.CreateShaderResourceView(&tex.unwrap(), None, Some(&mut srv)).ok()?;
            srv
        }
    }

    /// New track: upload the sharp + blurred cover. Returns the palette taken from it.
    pub fn set_cover(&mut self, data: Option<&[u8]>) -> Option<Palette> {
        self.cover = None;
        self.cover_blur = None;
        let data = data?;
        let sharp = image::decode_square(data, 256)?;
        self.cover = self.texture(&sharp);
        drop(sharp);
        let mut small = image::decode_square(data, 64)?;
        let pal = image::palette(&small);
        image::blur(&mut small, 3, 3);
        self.cover_blur = self.texture(&small);
        Some(pal)
    }

    pub fn create_surface(&self, hwnd: HWND, w: u32, h: u32, scale: f32) -> windows::core::Result<Surface> {
        unsafe {
            let (bw, bh) = (((w as f32 * scale) as u32).max(16), ((h as f32 * scale) as u32).max(16));
            // Blt model with a single buffer: lowest memory, and it is composed inside the layered holder.
            let desc = DXGI_SWAP_CHAIN_DESC1 { Width: bw, Height: bh, Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 }, BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 1, Scaling: DXGI_SCALING_STRETCH, SwapEffect: DXGI_SWAP_EFFECT_DISCARD,
                AlphaMode: DXGI_ALPHA_MODE_IGNORE, ..Default::default() };
            let swap = self.factory.CreateSwapChainForHwnd(&self.device, hwnd, &desc, None, None)?;
            let _ = self.factory.MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER | DXGI_MWA_NO_WINDOW_CHANGES);
            let back: ID3D11Texture2D = swap.GetBuffer(0)?;
            let mut rtv = None;
            self.device.CreateRenderTargetView(&back, None, Some(&mut rtv))?;
            let surface: IDXGISurface = back.cast()?;
            let props = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_IGNORE },
                dpiX: 96.0, dpiY: 96.0, bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW, ..Default::default() };
            let target = self.d2d.CreateBitmapFromDxgiSurface(&surface, Some(&props))?;
            Ok(Surface { hwnd, swap, rtv: rtv.unwrap(), back, target, w: bw, h: bh, scale, snap: None, want_snapshot: false, trans: 0.0 })
        }
    }

    fn text_formats(&mut self, family: &str, size: f32) -> (IDWriteTextFormat, IDWriteTextFormat) {
        if let Some((f, s, a, b)) = &self.fmt_cache {
            if f == family && *s == size { return (a.clone(), b.clone()); }
        }
        let mk = |sz: f32| unsafe {
            let f = self.dwrite.CreateTextFormat(&HSTRING::from(family), None, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_FONT_STYLE_NORMAL,
                                                 DWRITE_FONT_STRETCH_NORMAL, sz, &HSTRING::from("fr-fr")).unwrap();
            let _ = f.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
            let _ = f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            f
        };
        let (a, b) = (mk(size), mk((size * 0.55).max(10.0)));
        self.fmt_cache = Some((family.to_string(), size, a.clone(), b.clone()));
        (a, b)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render(&mut self, s: &mut Surface, st: &EffectState, audio: &AudioState, intensity: f32, pal: &Palette,
                  lyric: Option<(&str, &str, f64)>, lyric_font: (&str, f32)) {
        let Some((_, ps)) = self.ps.clone() else { return };
        let k = intensity;
        let mut g = Globals {
            res: [s.w as f32, s.h as f32], time: st.time, trans: s.trans,
            bass: (audio.bass * k).min(1.0), mid: (audio.mid * k).min(1.0), treble: (audio.treble * k).min(1.0), level: (audio.level * k).min(1.0),
            bass_s: (audio.bass_s * k).min(1.0), mid_s: (audio.mid_s * k).min(1.0), pulse: (audio.pulse() * k).min(1.0), beat: (audio.beat * k).min(1.0),
            energy: audio.energy, mood: audio.mood(), cover_ok: if self.cover.is_some() { 1.0 } else { 0.0 }, angle: st.angle,
            c_bg: rgba(pal.bg), c_main: rgba(pal.main), c_accent: rgba(pal.accent), c_high: rgba(pal.highlight), c_shadow: rgba(pal.shadow),
            extra: [st.cover_angle, st.star_z, st.star_speed, 0.0], ..Default::default()
        };
        for i in 0..N_BANDS { g.spec[i][0] = (audio.spectrum[i] * k).min(1.0); }
        for (i, b) in st.blobs.iter().enumerate().take(6) { g.blobs[i] = [b[0], b[1], b[2], 0.0]; }
        unsafe {
            let c = self.ctx.clone(); let c = &c;
            c.UpdateSubresource(&self.cb, 0, None, &g as *const _ as _, 0, 0);
            c.OMSetRenderTargets(Some(&[Some(s.rtv.clone())]), None);
            c.RSSetViewports(Some(&[D3D11_VIEWPORT { Width: s.w as f32, Height: s.h as f32, MaxDepth: 1.0, ..Default::default() }]));
            c.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            c.VSSetShader(&self.vs, None);
            c.PSSetShader(&ps, None);
            c.PSSetConstantBuffers(0, Some(&[Some(self.cb.clone())]));
            c.PSSetSamplers(0, Some(&[Some(self.sampler.clone())]));
            c.PSSetShaderResources(0, Some(&[self.cover.clone(), self.cover_blur.clone(), None]));
            c.OMSetBlendState(None, None, 0xffffffff);
            c.Draw(3, 0);

            if let Some((line, next, into)) = lyric { self.draw_lyrics(s, line, next, into, lyric_font, g.pulse); }

            // Crossfade from the last frame of the previous track / effect
            if s.trans > 0.0 {
                if let Some(snap) = &s.snap {
                    c.OMSetRenderTargets(Some(&[Some(s.rtv.clone())]), None);
                    c.PSSetShader(&self.blend_ps, None);
                    c.PSSetShaderResources(0, Some(&[None, None, Some(snap.clone())]));
                    c.OMSetBlendState(&self.alpha_blend, None, 0xffffffff);
                    c.Draw(3, 0);
                    c.OMSetBlendState(None, None, 0xffffffff);
                    c.PSSetShaderResources(0, Some(&[None, None, None]));
                }
            } else {
                s.snap = None; // free the snapshot as soon as the transition is over
            }

            if s.want_snapshot {
                s.want_snapshot = false;
                s.snap = self.snapshot(s);
                s.trans = 1.0;
            }
            let _ = s.swap.Present(0, DXGI_PRESENT(0));
        }
    }

    fn snapshot(&self, s: &Surface) -> Option<ID3D11ShaderResourceView> {
        unsafe {
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            s.back.GetDesc(&mut desc);
            desc.BindFlags = D3D11_BIND_SHADER_RESOURCE.0 as u32;
            desc.Usage = D3D11_USAGE_DEFAULT;
            desc.CPUAccessFlags = 0;
            desc.MiscFlags = 0;
            let mut tex = None;
            self.device.CreateTexture2D(&desc, None, Some(&mut tex)).ok()?;
            let tex = tex.unwrap();
            self.ctx.CopyResource(&tex, &s.back);
            let mut srv = None;
            self.device.CreateShaderResourceView(&tex, None, Some(&mut srv)).ok()?;
            srv
        }
    }

    fn draw_lyrics(&mut self, s: &Surface, line: &str, next: &str, into: f64, font: (&str, f32), pulse: f32) {
        let size = font.1 * s.scale * (s.h as f32 / s.scale / 1800.0).max(0.5) * 1.6;
        let (f1, f2) = self.text_formats(font.0, size.max(8.0));
        unsafe {
            let dc = self.d2d.clone(); let dc = &dc;
            dc.SetTarget(&s.target);
            dc.BeginDraw();
            let (w, h) = (s.w as f32, s.h as f32);
            let y = h * 0.84;
            let appear = (into as f32 / 0.35).clamp(0.0, 1.0);
            let draw = |text: &str, fmt: &IDWriteTextFormat, y: f32, alpha: f32| {
                if text.is_empty() { return; }
                let t: Vec<u16> = text.encode_utf16().collect();
                let fs = fmt.GetFontSize();
                let shadow = dc.CreateSolidColorBrush(&D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.35 * alpha }, None).unwrap();
                let white = dc.CreateSolidColorBrush(&D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: alpha }, None).unwrap();
                let o = (fs / 14.0).max(1.0);
                for (dx, dy) in [(-o, 0.0), (o, 0.0), (0.0, -o), (0.0, o), (o, o)] {
                    let r = D2D_RECT_F { left: w * 0.1 + dx, top: y - fs + dy, right: w * 0.9 + dx, bottom: y + fs + dy };
                    dc.DrawText(&t, fmt, &r, &shadow, D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL);
                }
                let r = D2D_RECT_F { left: w * 0.1, top: y - fs, right: w * 0.9, bottom: y + fs };
                dc.DrawText(&t, fmt, &r, &white, D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL);
            };
            let _ = pulse;
            draw(line, &f1, y - (1.0 - appear) * 12.0 * s.scale, appear);
            draw(next, &f2, y + f1.GetFontSize() * 1.15, 0.43);
            let _ = dc.EndDraw(None, None);
            dc.SetTarget(None);
        }
    }
}

impl EffectState {
    /// Advance the simulation (dt in seconds). Calm effects use the slow audio values.
    pub fn update(&mut self, key: &str, dt: f32, a: &AudioState, aspect: f32) {
        let mood = a.mood();
        match key {
            "ribbon" => self.time += dt * mood * (1.0 + 0.5 * a.mid_s),
            "nebula" => self.time += dt * mood * (1.0 + 0.3 * a.mid_s),
            "aurora" => self.time += dt * mood * (1.0 + 0.6 * a.mid_s),
            "cover" => self.time += dt * 0.5 * mood,
            "spectrum" => {
                self.angle = (self.angle + dt * 7.5 * mood * (1.0 + a.mid)) % 360.0;
                self.cover_angle = (self.cover_angle + dt * 2.5 * mood) % 360.0;
            }
            "starfield" => {
                let target = (0.003 * mood + 0.012 * a.bass + 0.03 * a.beat) * 50.0 * 0.12;
                self.star_speed += (target - self.star_speed) * (1.0 - (-dt / 0.13).exp());
                self.star_z = (self.star_z + dt * self.star_speed) % 1.0;
            }
            "lava" => {
                let (w, h) = (1080.0 * aspect, 1080.0);
                if self.blobs.is_empty() {
                    let mut seed = 0x2545F491u32;
                    let mut rnd = || { seed ^= seed << 13; seed ^= seed >> 17; seed ^= seed << 5; seed as f32 / u32::MAX as f32 };
                    for _ in 0..6 {
                        self.blobs.push([rnd() * w, rnd() * h, w / 5.0 + rnd() * w / 7.5, rnd() - 0.5, rnd() - 0.5]);
                    }
                }
                let speed = (1.0 + 0.5 * a.level + 1.5 * a.mid_s) * mood * 50.0 * dt;
                for b in &mut self.blobs {
                    b[0] += b[3] * speed;
                    b[1] += b[4] * speed;
                    if b[0] < -b[2] || b[0] > w + b[2] { b[3] = -b[3]; }
                    if b[1] < -b[2] || b[1] > h + b[2] { b[4] = -b[4]; }
                }
            }
            _ => {}
        }
    }
}
