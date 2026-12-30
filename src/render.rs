//! Direct3D 11 renderer: full-screen pixel shaders, one small swap chain per screen, lyrics with Direct2D.
use crate::audio::{AudioState, N_BANDS};
use crate::image::{self, Palette};
use crate::lyrics_view::LyricsView;
use windows::core::{s, Interface, PCSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::System::LibraryLoader::*;

const HLSL: &str = concat!(include_str!("shaders/effects.hlsl"), include_str!("shaders/world.hlsl"));

pub const EFFECTS: [(&str, &str); 9] = [
    ("world", "Mon île"),
    ("ribbon", "Rubans"),
    ("lava", "Lave"),
    ("cover", "Pochette floutée"),
    ("vinyl", "Vinyle (pochette HD)"),
    ("starfield", "Champ d'étoiles"),
    ("aurora", "Aurore boréale"),
    ("nebula", "Nébuleuse liquide"),
    ("scope", "Oscilloscope néon"),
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
    params: [[f32; 4]; 2],
    wave: [[[f32; 4]; 32]; 4], // 128 x float4, .x used
}

/// Per-effect settings in config.json "effects": (name, default, min, max), sent to the shader in this
/// order (p0.xyzw, p1.xyzw). Every effect also takes "speed" (animation speed, with general.speed).
pub const EFFECT_PARAMS: [(&str, &[(&str, f32, f32, f32)]); 9] = [
    ("world", &[("distance", 1.0, 0.5, 1.8)]),
    ("ribbon", &[("count", 15.0, 3.0, 15.0), ("amplitude", 1.0, 0.2, 2.0), ("width", 1.0, 0.3, 2.0)]),
    ("lava", &[("size", 1.0, 0.4, 2.0), ("glow", 1.0, 0.3, 2.0)]),
    ("cover", &[("zoom", 1.0, 1.0, 2.0), ("vignette", 1.0, 0.0, 2.0)]),
    ("vinyl", &[("size", 1.0, 0.6, 1.2), ("sheen", 1.0, 0.0, 2.0)]),
    ("starfield", &[("density", 1.0, 0.3, 2.0), ("size", 1.0, 0.5, 2.0)]),
    ("aurora", &[("bands", 3.0, 1.0, 3.0), ("brightness", 1.0, 0.3, 2.0)]),
    ("nebula", &[("zoom", 1.0, 0.4, 3.0), ("swirl", 1.0, 0.2, 2.0), ("brightness", 1.0, 0.4, 1.6)]),
    ("scope", &[("thickness", 1.0, 0.3, 3.0), ("height", 1.0, 0.3, 1.6)]),
];

/// Shader parameters and animation speed of an effect, from the config (clamped, defaults when missing).
pub fn effect_params(cfg: &crate::config::Config, key: &str) -> ([f32; 8], f32) {
    let user = cfg.effects.get(key);
    let mut out = [1.0f32; 8];
    if let Some((_, list)) = EFFECT_PARAMS.iter().find(|(k, _)| *k == key) {
        for (i, (name, def, lo, hi)) in list.iter().enumerate().take(8) {
            out[i] = user.and_then(|m| m.get(*name)).copied().unwrap_or(*def).clamp(*lo, *hi);
        }
    }
    let speed = user.and_then(|m| m.get("speed")).copied().unwrap_or(1.0).clamp(0.1, 4.0) * cfg.general.speed.clamp(0.1, 4.0);
    (out, speed)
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

/// Compiled shaders of an effect: its pixel shader, then the mesh shaders (world only).
type Code = Vec<Vec<u8>>;

fn compile_effect(key: &str) -> windows::core::Result<Code> {
    let ps = format!("ps_{key}");
    let mut e = vec![(ps.as_str(), "ps_4_0")];
    if key == "world" { e.extend([("vs_mesh", "vs_4_0"), ("ps_mesh", "ps_4_0")]); }
    compile(&e)
}

/// GPU side of the "world" effect: exists only while it is the effect chosen.
struct World {
    vs: ID3D11VertexShader,
    ps: ID3D11PixelShader,
    layout: ID3D11InputLayout,
    cb: ID3D11Buffer,
    raster: ID3D11RasterizerState,
    depth_on: ID3D11DepthStencilState,
    /// Vertices of the island and their number; None: to rebuild
    mesh: Option<(ID3D11Buffer, u32)>,
    /// One set of multisampled targets per render size
    targets: Vec<Msaa>,
}

struct Msaa { w: u32, h: u32, tex: ID3D11Texture2D, rtv: ID3D11RenderTargetView, dsv: ID3D11DepthStencilView }

struct Effect { key: String, ps: ID3D11PixelShader, world: Option<World> }

pub struct Gpu {
    /// Plants of the world, the one of the artist playing, and a forced hour (tests)
    plants: Vec<crate::memory::Plant>,
    pub plant_playing: Option<usize>,
    pub hour: Option<f32>,
    /// OLED mode: pure blacks and a slow pixel shift (burn-in protection)
    pub oled: bool,
    born: std::time::Instant,
    pub device: ID3D11Device,
    ctx: ID3D11DeviceContext,
    factory: IDXGIFactory2,
    vs: ID3D11VertexShader,
    blend_ps: ID3D11PixelShader,
    blit_ps: ID3D11PixelShader,
    ps: Option<Effect>,
    next_ps: Option<Effect>,
    compiling: Option<(String, std::sync::mpsc::Receiver<Option<Code>>)>,
    cb: ID3D11Buffer,
    sampler: ID3D11SamplerState,
    alpha_blend: ID3D11BlendState,
    cover: Option<ID3D11ShaderResourceView>,
    cover_blur: Option<ID3D11ShaderResourceView>,
    d2d: ID2D1DeviceContext,
    pub dwrite: IDWriteFactory,
}

/// Back buffer and the views on it.
struct Back {
    tex: ID3D11Texture2D,
    rtv: ID3D11RenderTargetView,
    target: ID2D1Bitmap1,
}

/// Effect rendered at reduced resolution, upscaled into a full-resolution back buffer (only while lyrics are shown).
struct Scene {
    tex: ID3D11Texture2D,
    rtv: ID3D11RenderTargetView,
    srv: ID3D11ShaderResourceView,
}

pub struct Surface {
    swap: IDXGISwapChain1,
    back: Option<Back>,
    scene: Option<Scene>,
    /// Effect resolution
    pub w: u32,
    pub h: u32,
    /// Screen resolution
    sw: u32,
    sh: u32,
    /// Back buffer at screen resolution (crisp text)
    full: bool,
    snap: Option<ID3D11ShaderResourceView>,
    pub want_snapshot: bool,
    pub trans: f32,
    pub lyrics: LyricsView,
}

/// Lyrics to show this frame.
pub struct LyricsFrame<'a> {
    pub id: u64,
    pub lines: &'a [(f64, String)],
    /// Index of the current line, -1 before the first one.
    pub cur: isize,
    pub family: &'a str,
    pub size: f32,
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
    /// Vinyl: true while the player plays (the platter spins up and down)
    pub playing: bool,
    /// Vinyl: turns per second now
    spin: f32,
}

/// Side of the sharp cover texture (px)
const COVER_PX: u32 = 1024;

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

            let code = compile(&[("vs_main", "vs_4_0"), ("ps_blend", "ps_4_0"), ("ps_blit", "ps_4_0")])?;
            let mut vs = None;
            device.CreateVertexShader(&code[0], None, Some(&mut vs))?;
            let mut blend_ps = None;
            device.CreatePixelShader(&code[1], None, Some(&mut blend_ps))?;
            let mut blit_ps = None;
            device.CreatePixelShader(&code[2], None, Some(&mut blit_ps))?;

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
            d2d.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;

            Ok(Gpu { plants: Vec::new(), plant_playing: None, hour: None, device, ctx, factory, vs: vs.unwrap(), blend_ps: blend_ps.unwrap(), blit_ps: blit_ps.unwrap(), ps: None, next_ps: None, compiling: None,
                     cb: cb.unwrap(), sampler: sampler.unwrap(), alpha_blend: alpha_blend.unwrap(), oled: false, born: std::time::Instant::now(), cover: None, cover_blur: None,
                     d2d, dwrite })
        }
    }

    /// Compiles the effect's shader if it is not the current one (only one effect is kept in memory).
    pub fn set_effect(&mut self, key: &str) {
        if self.ps.as_ref().map_or(false, |e| e.key == key) { return; }
        let key = if EFFECTS.iter().any(|(k, _)| *k == key) { key } else { "ribbon" };
        match compile_effect(key).and_then(|c| self.make_effect(key, &c)) {
            Ok(e) => self.ps = Some(e),
            Err(e) => crate::warn!("Effet {key} indisponible : {e}"),
        }
    }

    fn make_effect(&self, key: &str, code: &Code) -> windows::core::Result<Effect> {
        unsafe {
            let mut ps = None;
            self.device.CreatePixelShader(&code[0], None, Some(&mut ps))?;
            let world = if key == "world" { Some(self.make_world(&code[1], &code[2])?) } else { None };
            Ok(Effect { key: key.to_string(), ps: ps.unwrap(), world })
        }
    }

    fn make_world(&self, vs_code: &[u8], ps_code: &[u8]) -> windows::core::Result<World> {
        unsafe {
            let d = &self.device;
            let (mut vs, mut ps, mut layout, mut cb, mut raster, mut depth_on) = (None, None, None, None, None, None);
            d.CreateVertexShader(vs_code, None, Some(&mut vs))?;
            d.CreatePixelShader(ps_code, None, Some(&mut ps))?;
            let el = |name: PCSTR, format, offset| D3D11_INPUT_ELEMENT_DESC { SemanticName: name, Format: format, AlignedByteOffset: offset,
                InputSlotClass: D3D11_INPUT_PER_VERTEX_DATA, ..Default::default() };
            d.CreateInputLayout(&[el(s!("POSITION"), DXGI_FORMAT_R32G32B32_FLOAT, 0), el(s!("NORMAL"), DXGI_FORMAT_R32G32B32_FLOAT, 12),
                                  el(s!("COLOR"), DXGI_FORMAT_R32G32B32_FLOAT, 24), el(s!("TEXCOORD"), DXGI_FORMAT_R32G32B32A32_FLOAT, 36)],
                                vs_code, Some(&mut layout))?;
            d.CreateBuffer(&D3D11_BUFFER_DESC { ByteWidth: std::mem::size_of::<crate::world::View>() as u32, Usage: D3D11_USAGE_DEFAULT,
                                                BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32, ..Default::default() }, None, Some(&mut cb))?;
            d.CreateRasterizerState(&D3D11_RASTERIZER_DESC { FillMode: D3D11_FILL_SOLID, CullMode: D3D11_CULL_NONE, DepthClipEnable: TRUE,
                                                             MultisampleEnable: TRUE, ..Default::default() }, Some(&mut raster))?;
            d.CreateDepthStencilState(&D3D11_DEPTH_STENCIL_DESC { DepthEnable: TRUE, DepthWriteMask: D3D11_DEPTH_WRITE_MASK_ALL,
                                                                  DepthFunc: D3D11_COMPARISON_LESS, ..Default::default() }, Some(&mut depth_on))?;
            Ok(World { vs: vs.unwrap(), ps: ps.unwrap(), layout: layout.unwrap(), cb: cb.unwrap(), raster: raster.unwrap(),
                       depth_on: depth_on.unwrap(), mesh: None, targets: Vec::new() })
        }
    }

    /// The memory changed: the island is rebuilt at the next frame that shows it.
    pub fn set_plants(&mut self, plants: Vec<crate::memory::Plant>, playing: Option<usize>) {
        self.plant_playing = playing;
        if plants == self.plants { return; }
        self.plants = plants;
        for e in [self.ps.as_mut(), self.next_ps.as_mut()].into_iter().flatten() {
            if let Some(w) = &mut e.world { w.mesh = None; }
        }
    }

    fn make_msaa(&self, w: u32, h: u32) -> windows::core::Result<Msaa> {
        unsafe {
            // 4x on both formats when the card offers it (always the case from feature level 10.1)
            let ok = |f| self.device.CheckMultisampleQualityLevels(f, 4).map_or(false, |q| q > 0);
            let count = if ok(DXGI_FORMAT_B8G8R8A8_UNORM) && ok(DXGI_FORMAT_D32_FLOAT) { 4 } else { 1 };
            let desc = |format, bind: D3D11_BIND_FLAG| D3D11_TEXTURE2D_DESC { Width: w, Height: h, MipLevels: 1, ArraySize: 1, Format: format,
                SampleDesc: DXGI_SAMPLE_DESC { Count: count, Quality: 0 }, Usage: D3D11_USAGE_DEFAULT, BindFlags: bind.0 as u32, ..Default::default() };
            let (mut tex, mut dep, mut rtv, mut dsv) = (None, None, None, None);
            self.device.CreateTexture2D(&desc(DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_BIND_RENDER_TARGET), None, Some(&mut tex))?;
            self.device.CreateTexture2D(&desc(DXGI_FORMAT_D32_FLOAT, D3D11_BIND_DEPTH_STENCIL), None, Some(&mut dep))?;
            let tex: ID3D11Texture2D = tex.unwrap();
            self.device.CreateRenderTargetView(&tex, None, Some(&mut rtv))?;
            self.device.CreateDepthStencilView(&dep.unwrap(), None, Some(&mut dsv))?;
            Ok(Msaa { w, h, tex, rtv: rtv.unwrap(), dsv: dsv.unwrap() })
        }
    }

    /// Gets the island and the targets ready. False: this effect has no world, or the card refused.
    fn prepare_world(&mut self, w: u32, h: u32) -> bool {
        let Some(world) = self.ps.as_ref().and_then(|e| e.world.as_ref()) else { return false };
        let mesh = if world.mesh.is_none() {
            let v = crate::world::build(&self.plants);
            let desc = D3D11_BUFFER_DESC { ByteWidth: std::mem::size_of_val(&v[..]) as u32, Usage: D3D11_USAGE_IMMUTABLE,
                                           BindFlags: D3D11_BIND_VERTEX_BUFFER.0 as u32, ..Default::default() };
            let init = D3D11_SUBRESOURCE_DATA { pSysMem: v.as_ptr() as _, ..Default::default() };
            let mut b = None;
            if let Err(e) = unsafe { self.device.CreateBuffer(&desc, Some(&init), Some(&mut b)) } { crate::warn!("Île : {e}"); return false; }
            crate::info!("Île : {} artistes, {} triangles", self.plants.len(), v.len() / 3);
            b.map(|b| (b, v.len() as u32))
        } else { None };
        let target = if world.targets.iter().any(|t| t.w == w && t.h == h) { None } else {
            match self.make_msaa(w, h) { Ok(t) => Some(t), Err(e) => { crate::warn!("Île : {e}"); return false; } }
        };
        let world = self.ps.as_mut().unwrap().world.as_mut().unwrap();
        if mesh.is_some() { world.mesh = mesh; }
        if let Some(t) = target {
            if world.targets.len() >= 4 { world.targets.clear(); } // sizes no longer used (screens changed)
            world.targets.push(t);
        }
        true
    }

    /// Starts compiling an effect on a worker thread, so the wallpaper keeps running meanwhile.
    pub fn request_effect(&mut self, key: &str) {
        let key = if EFFECTS.iter().any(|(k, _)| *k == key) { key } else { "ribbon" };
        if self.ps.as_ref().map_or(false, |e| e.key == key) { self.compiling = None; self.next_ps = None; return; }
        if self.compiling.as_ref().map_or(false, |(k, _)| k == key) { return; }
        let (tx, rx) = std::sync::mpsc::channel();
        let k = key.to_string();
        let _ = std::thread::Builder::new().name("shader".into()).stack_size(1 << 20).spawn(move || {
            let code = compile_effect(&k).ok();
            let _ = tx.send(code);
        });
        self.compiling = Some((key.to_string(), rx));
    }

    /// True once a requested effect is compiled and ready to be swapped in with `swap_effect`.
    pub fn effect_ready(&mut self) -> bool {
        let Some((k, rx)) = &self.compiling else { return false };
        match rx.try_recv() {
            Ok(Some(code)) => {
                let k = k.clone();
                self.compiling = None;
                match self.make_effect(&k, &code) {
                    Ok(e) => { self.next_ps = Some(e); true }
                    Err(e) => { crate::warn!("Effet {k} indisponible : {e}"); false }
                }
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => false,
            _ => { self.compiling = None; false }
        }
    }

    /// Effect on screen (a newly chosen one may still be compiling).
    pub fn current_effect(&self) -> String { self.ps.as_ref().map(|e| e.key.clone()).unwrap_or_default() }

    pub fn swap_effect(&mut self) {
        if let Some(n) = self.next_ps.take() { self.ps = Some(n); }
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

    /// High-resolution cover found online for the current track: replaces the sharp cover only.
    pub fn set_cover_hd(&mut self, data: &[u8]) {
        if let Some(img) = image::decode_square(data, COVER_PX) {
            if let Some(t) = self.texture_mips(&img) { self.cover = Some(t); }
        }
    }

    /// Texture with its mip chain, so a big cover stays smooth when it is drawn small.
    fn texture_mips(&self, img: &image::Image) -> Option<ID3D11ShaderResourceView> {
        unsafe {
            let desc = D3D11_TEXTURE2D_DESC { Width: img.w, Height: img.h, MipLevels: 0, ArraySize: 1, Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 }, Usage: D3D11_USAGE_DEFAULT,
                BindFlags: (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0) as u32,
                MiscFlags: D3D11_RESOURCE_MISC_GENERATE_MIPS.0 as u32, ..Default::default() };
            let mut tex = None;
            if self.device.CreateTexture2D(&desc, None, Some(&mut tex)).is_err() { return self.texture(img); }
            let tex = tex.unwrap();
            self.ctx.UpdateSubresource(&tex, 0, None, img.px.as_ptr() as _, img.w * 4, 0);
            let mut srv = None;
            self.device.CreateShaderResourceView(&tex, None, Some(&mut srv)).ok()?;
            let srv = srv?;
            self.ctx.GenerateMips(&srv);
            Some(srv)
        }
    }

    /// New track: upload the sharp + blurred cover. Returns the palette taken from it.
    pub fn set_cover(&mut self, data: Option<&[u8]>) -> Option<Palette> {
        self.cover = None;
        self.cover_blur = None;
        let data = data?;
        let sharp = image::decode_square(data, COVER_PX)?;
        self.cover = self.texture_mips(&sharp);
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
            let mut s = Surface { swap, back: None, scene: None, w: bw, h: bh, sw: w, sh: h, full: false, snap: None,
                                  want_snapshot: false, trans: 0.0, lyrics: LyricsView::default() };
            self.make_back(&mut s)?;
            Ok(s)
        }
    }

    fn make_back(&self, s: &mut Surface) -> windows::core::Result<()> {
        unsafe {
            let tex: ID3D11Texture2D = s.swap.GetBuffer(0)?;
            let mut rtv = None;
            self.device.CreateRenderTargetView(&tex, None, Some(&mut rtv))?;
            let surface: IDXGISurface = tex.cast()?;
            let props = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_IGNORE },
                dpiX: 96.0, dpiY: 96.0, bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW, ..Default::default() };
            let target = self.d2d.CreateBitmapFromDxgiSurface(&surface, Some(&props))?;
            s.back = Some(Back { tex, rtv: rtv.unwrap(), target });
            Ok(())
        }
    }

    /// Switches the back buffer between the effect resolution and the screen resolution.
    fn set_full(&self, s: &mut Surface, full: bool) {
        if s.full == full { return; }
        let (bw, bh) = if full { (s.sw, s.sh) } else { (s.w, s.h) };
        unsafe {
            s.back = None;
            self.ctx.ClearState();
            self.ctx.Flush();
            if s.swap.ResizeBuffers(1, bw, bh, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SWAP_CHAIN_FLAG(0)).is_err() || self.make_back(s).is_err() {
                crate::warn!("Changement de résolution du fond impossible");
                let _ = s.swap.ResizeBuffers(1, s.w, s.h, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SWAP_CHAIN_FLAG(0));
                let _ = self.make_back(s);
                s.full = false;
                s.scene = None;
                return;
            }
        }
        s.full = full;
        // The scene texture (effect resolution, upscaled) is made by render() when it is needed.
        s.scene = None;
    }

    fn make_scene(&self, w: u32, h: u32) -> Option<Scene> {
        unsafe {
            let desc = D3D11_TEXTURE2D_DESC { Width: w, Height: h, MipLevels: 1, ArraySize: 1, Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 }, Usage: D3D11_USAGE_DEFAULT,
                BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32, ..Default::default() };
            let mut tex = None;
            self.device.CreateTexture2D(&desc, None, Some(&mut tex)).ok()?;
            let tex = tex.unwrap();
            let (mut rtv, mut srv) = (None, None);
            self.device.CreateRenderTargetView(&tex, None, Some(&mut rtv)).ok()?;
            self.device.CreateShaderResourceView(&tex, None, Some(&mut srv)).ok()?;
            Some(Scene { tex, rtv: rtv?, srv: srv? })
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render(&mut self, s: &mut Surface, st: &EffectState, audio: &AudioState, intensity: f32, pal: &Palette,
                  params: [f32; 8], lyrics: Option<LyricsFrame>, dt: f32) {
        let Some(ps) = self.ps.as_ref().map(|e| e.ps.clone()) else { return };
        // Full-resolution back buffer while lyrics are on screen (crisp text), effect resolution otherwise.
        // The vinyl is always drawn at screen resolution: the cover must stay sharp.
        let hq = self.ps.as_ref().map_or(false, |e| e.key == "vinyl");
        let want_full = hq || lyrics.as_ref().map_or(false, |l| !l.lines.is_empty()) || s.lyrics.visible();
        self.set_full(s, want_full);
        let hq = hq && s.full;
        if hq { s.scene = None; }
        else if s.full && s.scene.is_none() && (s.sw != s.w || s.sh != s.h) { s.scene = self.make_scene(s.w, s.h); }
        let (rw, rh) = if hq { (s.sw, s.sh) } else { (s.w, s.h) };
        let has_world = self.prepare_world(rw, rh);
        let Some(back) = s.back.as_ref() else { return };
        let (scene_rtv, scene_tex) = match &s.scene {
            Some(sc) => (sc.rtv.clone(), sc.tex.clone()),
            None => (back.rtv.clone(), back.tex.clone()),
        };

        let k = intensity;
        let mut g = Globals {
            res: [rw as f32, rh as f32], time: st.time, trans: s.trans,
            bass: (audio.bass * k).min(1.0), mid: (audio.mid * k).min(1.0), treble: (audio.treble * k).min(1.0), level: (audio.level * k).min(1.0),
            bass_s: (audio.bass_s * k).min(1.0), mid_s: (audio.mid_s * k).min(1.0), pulse: (audio.pulse() * k).min(1.0), beat: (audio.beat * k).min(1.0),
            energy: audio.energy, mood: audio.mood(), cover_ok: if self.cover.is_some() { 1.0 } else { 0.0 }, angle: st.angle,
            c_bg: if self.oled { [0.0, 0.0, 0.0, 1.0] } else { rgba(pal.bg) }, c_main: rgba(pal.main), c_accent: rgba(pal.accent),
            c_high: rgba(pal.highlight), c_shadow: if self.oled { [0.0, 0.0, 0.0, 1.0] } else { rgba(pal.shadow) },
            extra: [st.cover_angle, st.star_z, st.star_speed, if self.oled { 1.0 } else { 0.0 }],
            params: [[params[0], params[1], params[2], params[3]], [params[4], params[5], params[6], params[7]]],
            ..Default::default()
        };
        for i in 0..N_BANDS { g.spec[i][0] = (audio.spectrum[i] * k).min(1.0); }
        for (i, b) in st.blobs.iter().enumerate().take(6) { g.blobs[i] = [b[0], b[1], b[2], 0.0]; }
        for i in 0..crate::audio::WAVE_N { g.wave[i / 32][i % 32][0] = audio.wave[i / 4][i % 4]; }
        unsafe {
            let c = self.ctx.clone();
            c.UpdateSubresource(&self.cb, 0, None, &g as *const _ as _, 0, 0);
            let world = if has_world { self.ps.as_ref().and_then(|e| e.world.as_ref()) } else { None };
            let msaa = world.and_then(|w| w.targets.iter().find(|t| t.w == rw && t.h == rh));
            // The world is drawn in its multisampled target, everything else straight into the scene.
            let first_rtv = msaa.map_or(&scene_rtv, |m| &m.rtv).clone();
            c.OMSetRenderTargets(Some(&[Some(first_rtv.clone())]), None);
            // OLED: the whole picture drifts by a few pixels over minutes, the uncovered edge stays black
            let (ox, oy) = if self.oled {
                let t = self.born.elapsed().as_secs_f32();
                let a = 3.0 * rw as f32 / 1920.0;
                c.ClearRenderTargetView(&first_rtv, &[0.0, 0.0, 0.0, 1.0]);
                ((a * (t * std::f32::consts::TAU / 240.0).sin()).round(), (a * (t * std::f32::consts::TAU / 310.0).sin()).round())
            } else { (0.0, 0.0) };
            c.RSSetViewports(Some(&[D3D11_VIEWPORT { TopLeftX: ox, TopLeftY: oy, Width: rw as f32, Height: rh as f32, MaxDepth: 1.0, ..Default::default() }]));
            c.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            c.VSSetShader(&self.vs, None);
            c.PSSetShader(&ps, None);
            c.PSSetConstantBuffers(0, Some(&[Some(self.cb.clone())]));
            c.PSSetSamplers(0, Some(&[Some(self.sampler.clone())]));
            c.PSSetShaderResources(0, Some(&[self.cover.clone(), self.cover_blur.clone(), None]));
            c.OMSetBlendState(None, None, 0xffffffff);
            if let Some(w) = world {
                let v = crate::world::view(st.time, rw as f32 / rh as f32, self.plants.len(), self.plant_playing, params[0], self.hour);
                c.UpdateSubresource(&w.cb, 0, None, &v as *const _ as _, 0, 0);
                c.PSSetConstantBuffers(1, Some(&[Some(w.cb.clone())]));
            }
            c.Draw(3, 0);
            if let (Some(w), Some(m), Some((vb, n))) = (world, msaa, world.and_then(|w| w.mesh.as_ref())) {
                c.ClearDepthStencilView(&m.dsv, D3D11_CLEAR_DEPTH.0 as u32, 1.0, 0);
                c.OMSetRenderTargets(Some(&[Some(m.rtv.clone())]), &m.dsv);
                c.OMSetDepthStencilState(&w.depth_on, 0);
                c.RSSetState(&w.raster);
                c.IASetInputLayout(&w.layout);
                let (stride, offset) = (std::mem::size_of::<crate::world::Vertex>() as u32, 0u32);
                c.IASetVertexBuffers(0, 1, Some(&Some(vb.clone())), Some(&stride), Some(&offset));
                c.VSSetShader(&w.vs, None);
                c.VSSetConstantBuffers(0, Some(&[Some(self.cb.clone()), Some(w.cb.clone())]));
                c.PSSetShader(&w.ps, None);
                c.Draw(*n, 0);
                // back to the state of the full-screen passes
                c.OMSetDepthStencilState(None, 0);
                c.RSSetState(None);
                c.IASetInputLayout(None);
                c.VSSetShader(&self.vs, None);
                c.OMSetRenderTargets(Some(&[Some(scene_rtv.clone())]), None);
                c.ResolveSubresource(&scene_tex, 0, &m.tex, 0, DXGI_FORMAT_B8G8R8A8_UNORM);
            }

            // Crossfade from the last frame of the previous track / effect
            if s.trans > 0.0 {
                if let Some(snap) = &s.snap {
                    c.PSSetShader(&self.blend_ps, None);
                    c.PSSetShaderResources(0, Some(&[None, None, Some(snap.clone())]));
                    c.OMSetBlendState(&self.alpha_blend, None, 0xffffffff);
                    c.Draw(3, 0);
                    c.OMSetBlendState(None, None, 0xffffffff);
                }
            } else {
                s.snap = None; // free the snapshot as soon as the transition is over
            }
            c.PSSetShaderResources(0, Some(&[None, None, None]));
            if s.want_snapshot {
                s.want_snapshot = false;
                s.snap = self.snapshot(&scene_tex);
                s.trans = 1.0;
            }

            // Upscale the effect into the full-resolution back buffer
            if let Some(sc) = &s.scene {
                g.res = [s.sw as f32, s.sh as f32];
                c.UpdateSubresource(&self.cb, 0, None, &g as *const _ as _, 0, 0);
                c.OMSetRenderTargets(Some(&[Some(back.rtv.clone())]), None);
                c.RSSetViewports(Some(&[D3D11_VIEWPORT { Width: s.sw as f32, Height: s.sh as f32, MaxDepth: 1.0, ..Default::default() }]));
                c.PSSetShader(&self.blit_ps, None);
                c.PSSetShaderResources(0, Some(&[Some(sc.srv.clone())]));
                c.Draw(3, 0);
                c.PSSetShaderResources(0, Some(&[None]));
            }

            if s.full {
                let (bw, bh) = (s.sw as f32, s.sh as f32);
                let target = back.target.clone();
                self.d2d.SetTarget(&target);
                self.d2d.BeginDraw();
                s.lyrics.draw(&self.d2d, &self.dwrite, lyrics.as_ref(), bw, bh, dt);
                let _ = self.d2d.EndDraw(None, None);
                self.d2d.SetTarget(None);
            }
            let _ = s.swap.Present(0, DXGI_PRESENT(0));
        }
    }

    fn snapshot(&self, src: &ID3D11Texture2D) -> Option<ID3D11ShaderResourceView> {
        unsafe {
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            src.GetDesc(&mut desc);
            desc.BindFlags = D3D11_BIND_SHADER_RESOURCE.0 as u32;
            desc.Usage = D3D11_USAGE_DEFAULT;
            desc.CPUAccessFlags = 0;
            desc.MiscFlags = 0;
            let mut tex = None;
            self.device.CreateTexture2D(&desc, None, Some(&mut tex)).ok()?;
            let tex = tex.unwrap();
            self.ctx.CopyResource(&tex, src);
            let mut srv = None;
            self.device.CreateShaderResourceView(&tex, None, Some(&mut srv)).ok()?;
            srv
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
            "vinyl" => {
                // 33 1/3 rpm, with the inertia of a real platter when it starts and stops
                let target = if self.playing { 100.0 / 3.0 / 60.0 } else { 0.0 };
                let tau = if self.playing { 0.6 } else { 1.4 };
                self.spin += (target - self.spin) * (1.0 - (-dt / tau).exp());
                self.cover_angle = (self.cover_angle + dt * self.spin * 360.0) % 360.0;
            }
            "starfield" => {
                let target = (0.003 * mood + 0.012 * a.bass + 0.03 * a.beat) * 50.0 * 0.12;
                self.star_speed += (target - self.star_speed) * (1.0 - (-dt / 0.13).exp());
                self.star_z = (self.star_z + dt * self.star_speed) % 1.0;
            }
            "scope" | "world" => self.time += dt,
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
