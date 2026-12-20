//! Direct3D draws the liquid, Direct2D draws text and icons on top, DirectComposition puts it on screen.
use std::{cell::RefCell, collections::HashMap, ffi::c_void, mem::size_of};
use windows::{
    Win32::{
        Foundation::*,
        Graphics::{
            Direct2D::{Common::*, *}, Direct3D::{Fxc::*, *}, Direct3D11::*, DirectComposition::*, DirectWrite::*,
            Dxgi::{Common::*, *}, Imaging::*,
        },
        System::Com::*,
        UI::{Shell::SHCreateMemStream, WindowsAndMessaging::*},
    },
    core::*,
};
use windows_numerics::{Matrix3x2, Vector2};

#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct R { pub x: f32, pub y: f32, pub w: f32, pub h: f32 }
pub const fn r(x: f32, y: f32, w: f32, h: f32) -> R { R { x, y, w, h } }
impl R {
    pub fn has(&self, x: f32, y: f32) -> bool { x >= self.x && y >= self.y && x < self.x + self.w && y < self.y + self.h }
    pub fn grow(&self, d: f32) -> R { r(self.x - d, self.y - d, self.w + d * 2., self.h + d * 2.) }
    pub fn cx(&self) -> f32 { self.x + self.w / 2. }
    pub fn cy(&self) -> f32 { self.y + self.h / 2. }
    fn d2d(&self) -> D2D_RECT_F { D2D_RECT_F { left: self.x, top: self.y, right: self.x + self.w, bottom: self.y + self.h } }
}

pub type Col = [f32; 4];
pub const WHITE: Col = [0.97, 0.98, 1., 0.95];
pub const DIM: Col = [0.86, 0.90, 1., 0.60];
pub const INK: Col = [0.02, 0.02, 0.04, 0.95];
pub fn a(c: Col, k: f32) -> Col { [c[0], c[1], c[2], c[3] * k] }

#[repr(C)]
#[derive(Clone, Copy)]
struct Cb {
    off: [f32; 2], size: [f32; 2], origin: [f32; 2], screen: [f32; 2],
    time: f32, scale: f32, level: f32, agit: f32, accent: [f32; 4],
    n: f32, nr: f32, bevel: f32, morph: f32, sigma: f32, opacity: f32, calm: f32, gloss: f32,
    shape: [[f32; 4]; 40], extra: [[f32; 4]; 40], ripple: [[f32; 4]; 8],
}

#[derive(Clone)]
pub struct Scene {
    pub shapes: Vec<([f32; 4], [f32; 4])>, pub ripples: Vec<[f32; 4]>, pub time: f32, pub level: f32, pub agit: f32,
    pub bevel: f32, pub morph: f32, pub opacity: f32, pub calm: f32, pub gloss: f32, pub masks: Option<(Mask, Mask)>,
}
impl Default for Scene {
    fn default() -> Self {
        Scene { shapes: vec![], ripples: vec![], time: 0., level: -1., agit: 0., bevel: 20., morph: -1., opacity: 1., calm: 0., gloss: 0., masks: None }
    }
}
impl Scene {
    /// Add a rounded body. `k` is how softly it joins its neighbours, `tint` how much accent light it carries.
    pub fn add(&mut self, b: R, radius: f32, k: f32, tint: f32) {
        if b.w > 0.5 && b.h > 0.5 && self.shapes.len() < 40 {
            self.shapes.push(([b.cx(), b.cy(), b.w / 2., b.h / 2.], [radius, k, tint, 0.]));
        }
    }
}

#[derive(Clone)]
pub struct Mask(ID3D11ShaderResourceView);
pub const SIGMA: f32 = 5.5;

pub struct Target { rtv: ID3D11RenderTargetView, bmp: ID2D1Bitmap1, tex: ID3D11Texture2D, w: u32, h: u32 }

pub struct Gfx {
    d3d: ID3D11Device, ctx: ID3D11DeviceContext, factory: IDXGIFactory2, dcomp: IDCompositionDevice,
    pub dc: ID2D1DeviceContext5, brush: ID2D1SolidColorBrush, dw: IDWriteFactory6, fonts: IDWriteFontCollection2,
    cb: ID3D11Buffer, wall: ID3D11ShaderResourceView, wall_bmp: RefCell<Option<ID2D1Bitmap1>>, wic: IWICImagingFactory,
    formats: RefCell<HashMap<(u32, u32, u32, u8), IDWriteTextFormat3>>, icons: RefCell<HashMap<(usize, u32, u32), ID2D1Bitmap>>,
    texts: RefCell<HashMap<(String, (u32, u32, u32, u8), u32, u32), IDWriteTextLayout>>,
    pub images: RefCell<HashMap<String, ID2D1Bitmap1>>, pub accent: Col, pub screen: (f32, f32), pub scale: f32,
}

fn compile(entry: PCSTR, target: PCSTR) -> Result<Vec<u8>> {
    let src = include_str!("liquid.hlsl");
    let (mut blob, mut err) = (None, None);
    let hr = unsafe { D3DCompile(src.as_ptr() as *const c_void, src.len(), None, None, None, entry, target, D3DCOMPILE_OPTIMIZATION_LEVEL3, 0, &mut blob, Some(&mut err)) };
    if let (Err(_), Some(e)) = (&hr, &err) {
        let e: &ID3DBlob = e;
        let msg = unsafe { std::slice::from_raw_parts(e.GetBufferPointer() as *const u8, e.GetBufferSize()) };
        crate::log(&format!("shader: {}", String::from_utf8_lossy(msg)));
    }
    hr?;
    let b: ID3DBlob = blob.ok_or(Error::empty())?;
    Ok(unsafe { std::slice::from_raw_parts(b.GetBufferPointer() as *const u8, b.GetBufferSize()) }.to_vec())
}
const WALL: (u32, u32) = (512, 288);
fn wall_pixels(aspect: f32) -> Vec<u8> {
    let go = || wallpaper(&unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }?, aspect, WALL.0, WALL.1);
    go().unwrap_or_else(|e: Error| { crate::log(&format!("wallpaper: {e}")); vec![28; (WALL.0 * WALL.1 * 4) as usize] })
}

/// The desktop wallpaper as small BGRA pixels, cropped the way Windows shows it.
fn wallpaper(wic: &IWICImagingFactory, aspect: f32, w: u32, h: u32) -> Result<Vec<u8>> {
    unsafe {
        let cached = std::env::var("APPDATA").unwrap_or_default() + r"\Microsoft\Windows\Themes\TranscodedWallpaper";
        let mut buf = [0u16; 260];
        let _ = SystemParametersInfoW(SPI_GETDESKWALLPAPER, 260, Some(buf.as_mut_ptr() as *mut c_void), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0));
        let open = |p: &HSTRING| wic.CreateDecoderFromFilename(p, None, GENERIC_READ, WICDecodeMetadataCacheOnDemand);
        // PUDDLE_WALL stands in for the real wallpaper when making the pictures for the docs.
        let dec = open(&HSTRING::from(std::env::var("PUDDLE_WALL").unwrap_or(cached))).or_else(|_| open(&HSTRING::from_wide(&buf[..buf.iter().position(|c| *c == 0).unwrap_or(0)])))?;
        let frame = dec.GetFrame(0)?;
        let (mut fw, mut fh) = (0, 0);
        frame.GetSize(&mut fw, &mut fh)?;
        // ponytail: every style except Stretch is treated as Fill; Fit, Centre and Tile would need their own crops.
        let stretch = crate::sys::reg_string(r"Control Panel\Desktop", "WallpaperStyle").as_deref() == Some("2");
        let (mut cw, mut ch) = (fw, fh);
        if !stretch { if fw as f32 / fh as f32 > aspect { cw = (fh as f32 * aspect) as u32 } else { ch = (fw as f32 / aspect) as u32 } }
        let clip = wic.CreateBitmapClipper()?;
        clip.Initialize(&frame, &WICRect { X: ((fw - cw) / 2) as i32, Y: ((fh - ch) / 2) as i32, Width: cw as i32, Height: ch as i32 })?;
        let scaler = wic.CreateBitmapScaler()?;
        scaler.Initialize(&clip, w, h, WICBitmapInterpolationModeFant)?;
        let conv = wic.CreateFormatConverter()?;
        conv.Initialize(&scaler, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0., WICBitmapPaletteTypeCustom)?;
        let mut px = vec![0u8; (w * h * 4) as usize];
        conv.CopyPixels(std::ptr::null(), w * 4, &mut px)?;
        Ok(px)
    }
}

/// The liveliest colour in the picture, brightened so it works as light.
pub fn pick_accent(px: &[u8]) -> Col {
    let mut bins = [(0f32, 0f32, 0f32, 0f32); 24];
    for p in px.chunks_exact(4) {
        let (b, g, rr) = (p[0] as f32 / 255., p[1] as f32 / 255., p[2] as f32 / 255.);
        let (mx, mn) = (rr.max(g).max(b), rr.min(g).min(b));
        let s = mx - mn;
        if s < 0.10 { continue; }
        let hue = if mx == rr { ((g - b) / s).rem_euclid(6.) } else if mx == g { (b - rr) / s + 2. } else { (rr - g) / s + 4. };
        let q = &mut bins[((hue * 4.) as usize).min(23)];
        let w = s * s;
        q.0 += w; q.1 += rr * w; q.2 += g * w; q.3 += b * w;
    }
    let m = bins.iter().fold((0., 0., 0., 0.), |m, b| if b.0 > m.0 { *b } else { m });
    if m.0 < 1. { return [0.25, 0.86, 0.80, 1.]; }
    let c = [m.1 / m.0, m.2 / m.0, m.3 / m.0];
    let (mx, mn) = (c[0].max(c[1]).max(c[2]), c[0].min(c[1]).min(c[2]));
    let f = |v: f32| 1. - (mx - v) / (mx - mn).max(0.01) * 0.72;
    [f(c[0]), f(c[1]), f(c[2]), 1.]
}

impl Gfx {
    pub fn new(screen_px: (u32, u32), scale: f32) -> Result<Self> {
        let aspect = screen_px.0 as f32 / screen_px.1 as f32;
        // The graphics driver is slow to start, so everything that doesn't need it loads alongside.
        std::thread::scope(|t| unsafe {
            let shaders = t.spawn(|| Ok::<_, Error>((compile(s!("vs"), s!("vs_5_0"))?, compile(s!("ps"), s!("ps_5_0"))?)));
            let pixels = t.spawn(move || { let _ = CoInitializeEx(None, COINIT_MULTITHREADED); wall_pixels(aspect) });
            let (mut d3d, mut ctx) = (None, None);
            let kind = if std::env::var("PUDDLE_SOFT").is_ok_and(|v| v == "1") { D3D_DRIVER_TYPE_WARP } else { D3D_DRIVER_TYPE_HARDWARE };
            let make = |k, d: &mut Option<ID3D11Device>, c: &mut Option<ID3D11DeviceContext>| {
                D3D11CreateDevice(None, k, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT, None, D3D11_SDK_VERSION, Some(d), None, Some(c))
            };
            make(kind, &mut d3d, &mut ctx).or_else(|_| make(D3D_DRIVER_TYPE_WARP, &mut d3d, &mut ctx))?;
            let (d3d, ctx) = (d3d.unwrap(), ctx.unwrap());
            let dxgi: IDXGIDevice = d3d.cast()?;
            let adapter = dxgi.GetAdapter()?;
            crate::trace(&format!("  device: {}", adapter.GetDesc().map(|d| crate::sys::wide(&d.Description)).unwrap_or_default()));
            let factory: IDXGIFactory2 = adapter.GetParent()?;
            let dcomp: IDCompositionDevice = DCompositionCreateDevice(&dxgi)?;
            let dc: ID2D1DeviceContext5 = D2D1CreateDevice(&dxgi, None)?.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?.cast()?;
            dc.SetDpi(96. * scale, 96. * scale);
            dc.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let brush = dc.CreateSolidColorBrush(&D2D1_COLOR_F { r: 1., g: 1., b: 1., a: 1. }, None)?;

            let (vsb, psb) = shaders.join().expect("shader thread")?;
            crate::trace("  shaders");
            let (mut vs, mut ps, mut cb, mut samp, mut blend) = (None, None, None, None, None);
            d3d.CreateVertexShader(&vsb, None, Some(&mut vs))?;
            d3d.CreatePixelShader(&psb, None, Some(&mut ps))?;
            d3d.CreateBuffer(&D3D11_BUFFER_DESC { ByteWidth: size_of::<Cb>() as u32, Usage: D3D11_USAGE_DEFAULT, BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32, ..Default::default() }, None, Some(&mut cb))?;
            d3d.CreateSamplerState(&D3D11_SAMPLER_DESC { Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR, AddressU: D3D11_TEXTURE_ADDRESS_CLAMP, AddressV: D3D11_TEXTURE_ADDRESS_CLAMP, AddressW: D3D11_TEXTURE_ADDRESS_CLAMP, MaxLOD: 99., ..Default::default() }, Some(&mut samp))?;
            let mut bd = D3D11_BLEND_DESC::default();
            bd.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
                BlendEnable: true.into(), SrcBlend: D3D11_BLEND_ONE, DestBlend: D3D11_BLEND_INV_SRC_ALPHA, BlendOp: D3D11_BLEND_OP_ADD,
                SrcBlendAlpha: D3D11_BLEND_ONE, DestBlendAlpha: D3D11_BLEND_INV_SRC_ALPHA, BlendOpAlpha: D3D11_BLEND_OP_ADD, RenderTargetWriteMask: 15,
            };
            d3d.CreateBlendState(&bd, Some(&mut blend))?;
            ctx.VSSetShader(vs.as_ref(), None);
            ctx.PSSetShader(ps.as_ref(), None);
            ctx.VSSetConstantBuffers(0, Some(&[cb.clone()]));
            ctx.PSSetConstantBuffers(0, Some(&[cb.clone()]));
            ctx.PSSetSamplers(0, Some(&[samp]));
            ctx.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            ctx.OMSetBlendState(blend.as_ref(), None, u32::MAX);

            let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
            let (wall, accent) = Self::load_wall(&d3d, &ctx, &pixels.join().expect("wallpaper thread"))?;

            crate::trace("  wallpaper");
            let dw: IDWriteFactory6 = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let font: &'static [u8] = include_bytes!("../assets/Anybody.ttf");
            let loader = dw.CreateInMemoryFontFileLoader()?;
            dw.RegisterFontFileLoader(&loader)?;
            let file = loader.CreateInMemoryFontFileReference(&dw, font.as_ptr() as *const c_void, font.len() as u32, None)?;
            let set = dw.CreateFontSetBuilder()?;
            IDWriteFontSetBuilder1::AddFontFile(&set, &file)?;
            let fonts = dw.CreateFontCollectionFromFontSet(&set.CreateFontSet()?, DWRITE_FONT_FAMILY_MODEL_TYPOGRAPHIC)?;

            Ok(Gfx {
                d3d, ctx, factory, dcomp, dc, brush, dw, fonts, cb: cb.unwrap(), wall, wall_bmp: None.into(), wic,
                formats: Default::default(), icons: Default::default(), texts: Default::default(), images: Default::default(), accent,
                screen: (screen_px.0 as f32 / scale, screen_px.1 as f32 / scale), scale,
            })
        })
    }

    unsafe fn load_wall(d3d: &ID3D11Device, ctx: &ID3D11DeviceContext, px: &[u8]) -> Result<(ID3D11ShaderResourceView, Col)> {
        unsafe {
            let (w, h) = WALL;
            let desc = D3D11_TEXTURE2D_DESC {
                Width: w, Height: h, MipLevels: 0, ArraySize: 1, Format: DXGI_FORMAT_B8G8R8A8_UNORM, SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_DEFAULT, BindFlags: (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0) as u32, CPUAccessFlags: 0,
                MiscFlags: D3D11_RESOURCE_MISC_GENERATE_MIPS.0 as u32,
            };
            let (mut tex, mut srv) = (None, None);
            d3d.CreateTexture2D(&desc, None, Some(&mut tex))?;
            let tex: ID3D11Texture2D = tex.unwrap();
            ctx.UpdateSubresource(&tex, 0, None, px.as_ptr() as *const c_void, w * 4, 0);
            d3d.CreateShaderResourceView(&tex, None, Some(&mut srv))?;
            let srv: ID3D11ShaderResourceView = srv.unwrap();
            ctx.GenerateMips(&srv);
            Ok((srv, pick_accent(px)))
        }
    }
    pub fn reload_wall(&mut self) {
        let px = wall_pixels(self.screen.0 / self.screen.1);
        if let Ok((w, c)) = unsafe { Self::load_wall(&self.d3d, &self.ctx, &px) } { self.wall = w; self.accent = c; }
        self.icons.borrow_mut().clear();
    }

    fn wrap(&self, tex: ID3D11Texture2D, w: u32, h: u32, format: DXGI_FORMAT) -> Result<Target> {
        unsafe {
            let mut rtv = None;
            self.d3d.CreateRenderTargetView(&tex, None, Some(&mut rtv))?;
            let props = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT { format, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
                dpiX: 96. * self.scale, dpiY: 96. * self.scale, bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW, ..Default::default()
            };
            let bmp = self.dc.CreateBitmapFromDxgiSurface(&tex.cast::<IDXGISurface>()?, Some(&props))?;
            Ok(Target { rtv: rtv.unwrap(), bmp, tex, w, h })
        }
    }
    pub fn texture(&self, w: u32, h: u32, format: DXGI_FORMAT) -> Result<Target> {
        let mut tex = None;
        let desc = D3D11_TEXTURE2D_DESC {
            Width: w, Height: h, MipLevels: 1, ArraySize: 1, Format: format, SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT, BindFlags: (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0) as u32, ..Default::default()
        };
        unsafe { self.d3d.CreateTexture2D(&desc, None, Some(&mut tex))? };
        self.wrap(tex.unwrap(), w, h, format)
    }

    /// Text as a blurred mask. The shader reads the blur as distance, so letters get a bevel and can flow into each other.
    pub fn mask(&self, text: &str, w: f32, h: f32, size: f32) -> Result<Mask> {
        unsafe {
            let (pw, ph) = ((w * self.scale).ceil() as u32, (h * self.scale).ceil() as u32);
            // Half floats: with 8 bits the rounding shows up as cracks in the bevel.
            let soft = self.texture(pw, ph, DXGI_FORMAT_R16G16B16A16_FLOAT)?;
            // A target bitmap can't be drawn from, so the glyphs go through a command list instead.
            let list = self.dc.CreateCommandList()?;
            self.dc.SetTarget(&list);
            self.dc.BeginDraw();
            Painter { g: self }.text(text, r(0., 0., w, h), size, 900, 128, 1, [1.; 4]);
            self.dc.EndDraw(None, None)?;
            list.Close()?;
            let blur = self.dc.CreateEffect(&CLSID_D2D1GaussianBlur)?;
            blur.SetInput(0, &list, true);
            blur.SetValue(D2D1_GAUSSIANBLUR_PROP_STANDARD_DEVIATION.0 as u32, D2D1_PROPERTY_TYPE_UNKNOWN, &SIGMA.to_ne_bytes())?;
            blur.SetValue(D2D1_PROPERTY_PRECISION.0 as u32, D2D1_PROPERTY_TYPE_UNKNOWN, &(D2D1_BUFFER_PRECISION_16BPC_FLOAT.0 as u32).to_ne_bytes())?;
            self.dc.SetTarget(&soft.bmp);
            self.dc.BeginDraw();
            self.dc.Clear(None);
            self.dc.DrawImage(&blur.GetOutput()?, None, None, D2D1_INTERPOLATION_MODE_LINEAR, D2D1_COMPOSITE_MODE_SOURCE_OVER);
            self.dc.EndDraw(None, None)?;
            self.dc.SetTarget(None);
            let mut srv = None;
            self.d3d.CreateShaderResourceView(&soft.tex, None, Some(&mut srv))?;
            Ok(Mask(srv.unwrap()))
        }
    }

    /// Draw one liquid scene and then its text and icons. `view` is in target dips, `origin` is where it sits on the screen.
    pub fn draw(&self, t: &Target, clear: bool, view: R, origin: (f32, f32), sc: &Scene, paint: impl FnOnce(&Painter)) -> Result<()> {
        unsafe {
            let s = self.scale;
            let mut cb = Cb {
                off: [view.x * s, view.y * s], size: [view.w, view.h], origin: [origin.0, origin.1], screen: [self.screen.0, self.screen.1],
                time: sc.time, scale: s, level: sc.level, agit: sc.agit, accent: self.accent, n: sc.shapes.len() as f32,
                nr: sc.ripples.len().min(8) as f32, bevel: sc.bevel, morph: if sc.masks.is_some() { sc.morph } else { -1. }, sigma: SIGMA,
                opacity: sc.opacity, calm: sc.calm, gloss: sc.gloss, shape: [[0.; 4]; 40], extra: [[0.; 4]; 40], ripple: [[0.; 4]; 8],
            };
            for (i, (p, e)) in sc.shapes.iter().enumerate() { cb.shape[i] = *p; cb.extra[i] = *e; }
            for (i, p) in sc.ripples.iter().take(8).enumerate() { cb.ripple[i] = *p; }
            self.ctx.UpdateSubresource(&self.cb, 0, None, &cb as *const Cb as *const c_void, 0, 0);
            self.ctx.OMSetRenderTargets(Some(&[Some(t.rtv.clone())]), None);
            if clear { self.ctx.ClearRenderTargetView(&t.rtv, &[0.; 4]); }
            self.ctx.RSSetViewports(Some(&[D3D11_VIEWPORT { TopLeftX: view.x * s, TopLeftY: view.y * s, Width: view.w * s, Height: view.h * s, MinDepth: 0., MaxDepth: 1. }]));
            let m = sc.masks.as_ref();
            self.ctx.PSSetShaderResources(0, Some(&[Some(self.wall.clone()), m.map(|m| m.0.0.clone()), m.map(|m| m.1.0.clone())]));
            self.ctx.Draw(3, 0);
            self.ctx.OMSetRenderTargets(None, None);
            self.ctx.PSSetShaderResources(0, Some(&[None, None, None]));

            self.dc.SetTarget(&t.bmp);
            self.dc.BeginDraw();
            self.dc.SetTransform(&Matrix3x2::translation(view.x, view.y));
            paint(&Painter { g: self });
            self.dc.SetTransform(&Matrix3x2::identity());
            let out = self.dc.EndDraw(None, None);
            self.dc.SetTarget(None);
            out
        }
    }

    /// Premultiplied BGRA pixels to a drawable image.
    pub fn image(&self, key: &str, px: &[u8], w: u32, h: u32) {
        let props = D2D1_BITMAP_PROPERTIES1 { pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED }, dpiX: 96., dpiY: 96., ..Default::default() };
        if let Ok(b) = unsafe { self.dc.CreateBitmap(D2D_SIZE_U { width: w, height: h }, Some(px.as_ptr() as *const c_void), w * 4, &props) } {
            self.images.borrow_mut().insert(key.into(), b);
        }
    }

    /// Test pictures only: paint the wallpaper into a target, and save a target as PNG.
    pub fn paint_wall(&self, t: &Target) -> Result<()> {
        unsafe {
            if self.wall_bmp.borrow().is_none() {
                self.image("wall", &wallpaper(&self.wic, t.w as f32 / t.h as f32, t.w, t.h)?, t.w, t.h);
                *self.wall_bmp.borrow_mut() = self.images.borrow_mut().remove("wall");
            }
            self.dc.SetTarget(&t.bmp);
            self.dc.BeginDraw();
            self.dc.DrawBitmap(self.wall_bmp.borrow().as_ref().unwrap(), Some(&r(0., 0., t.w as f32 / self.scale, t.h as f32 / self.scale).d2d()), 1., D2D1_INTERPOLATION_MODE_LINEAR, None, None);
            self.dc.EndDraw(None, None)?;
            self.dc.SetTarget(None);
            Ok(())
        }
    }
    pub fn save(&self, t: &Target, path: &str) -> Result<()> {
        unsafe {
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            t.tex.GetDesc(&mut desc);
            desc.Usage = D3D11_USAGE_STAGING; desc.BindFlags = 0; desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32; desc.MiscFlags = 0;
            let mut st = None;
            self.d3d.CreateTexture2D(&desc, None, Some(&mut st))?;
            let st = st.unwrap();
            self.ctx.CopyResource(&st, &t.tex);
            let mut m = D3D11_MAPPED_SUBRESOURCE::default();
            self.ctx.Map(&st, 0, D3D11_MAP_READ, 0, Some(&mut m))?;
            let data = std::slice::from_raw_parts(m.pData as *const u8, (m.RowPitch * t.h) as usize);
            let stream = self.wic.CreateStream()?;
            stream.InitializeFromFilename(&HSTRING::from(path), GENERIC_WRITE.0)?;
            let enc = self.wic.CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null())?;
            enc.Initialize(&stream, WICBitmapEncoderNoCache)?;
            let mut frame = None;
            enc.CreateNewFrame(&mut frame, std::ptr::null_mut())?;
            let frame = frame.unwrap();
            frame.Initialize(None)?;
            frame.SetSize(t.w, t.h)?;
            let mut f = GUID_WICPixelFormat32bppBGRA;
            frame.SetPixelFormat(&mut f)?;
            frame.WritePixels(t.h, m.RowPitch, data)?;
            frame.Commit()?;
            enc.Commit()?;
            self.ctx.Unmap(&st, 0);
            Ok(())
        }
    }
}

pub struct Painter<'a> { pub g: &'a Gfx }
impl Painter<'_> {
    pub fn accent(&self) -> Col { self.g.accent }
    fn ink(&self, c: Col) -> &ID2D1SolidColorBrush {
        unsafe { self.g.brush.SetColor(&D2D1_COLOR_F { r: c[0], g: c[1], b: c[2], a: c[3] }) };
        &self.g.brush
    }
    fn format(&self, size: f32, weight: u32, width: u32, align: u8) -> IDWriteTextFormat3 {
        let key = ((size * 10.) as u32, weight, width, align);
        if let Some(f) = self.g.formats.borrow().get(&key) { return f.clone(); }
        let axes = [
            DWRITE_FONT_AXIS_VALUE { axisTag: DWRITE_FONT_AXIS_TAG_WEIGHT, value: weight as f32 },
            DWRITE_FONT_AXIS_VALUE { axisTag: DWRITE_FONT_AXIS_TAG_WIDTH, value: width as f32 },
        ];
        unsafe {
            let f = self.g.dw.CreateTextFormat(w!("Anybody"), &self.g.fonts, &axes, size, w!("en-us")).unwrap();
            let _ = f.SetTextAlignment([DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_TEXT_ALIGNMENT_CENTER][align as usize]);
            let _ = f.SetParagraphAlignment(if align == 3 { DWRITE_PARAGRAPH_ALIGNMENT_NEAR } else { DWRITE_PARAGRAPH_ALIGNMENT_CENTER });
            let _ = f.SetWordWrapping(if align == 3 { DWRITE_WORD_WRAPPING_WRAP } else { DWRITE_WORD_WRAPPING_NO_WRAP });
            if let Ok(dots) = self.g.dw.CreateEllipsisTrimmingSign(&f) {
                let _ = f.SetTrimming(&DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, ..Default::default() }, &dots);
            }
            self.g.formats.borrow_mut().insert(key, f.clone());
            f
        }
    }
    /// `align`: 0 left, 1 centre, 2 right, 3 centre and wrap from the top.
    pub fn text(&self, s: &str, b: R, size: f32, weight: u32, width: u32, align: u8, c: Col) {
        if let Some(l) = self.layout(s, b.w, b.h, size, weight, width, align) {
            unsafe { ID2D1RenderTarget::DrawTextLayout(&self.g.dc, Vector2 { X: b.x, Y: b.y }, &l, self.ink(c), D2D1_DRAW_TEXT_OPTIONS_CLIP) };
        }
    }
    /// Laying text out is the slow part, so finished layouts are kept between frames.
    fn layout(&self, s: &str, w: f32, h: f32, size: f32, weight: u32, width: u32, align: u8) -> Option<IDWriteTextLayout> {
        let key = (s.to_string(), ((size * 10.) as u32, weight, width, align), w.round() as u32, h.round() as u32);
        if let Some(l) = self.g.texts.borrow().get(&key) { return Some(l.clone()); }
        let wide: Vec<u16> = s.encode_utf16().collect();
        let l = unsafe { self.g.dw.CreateTextLayout(&wide, &self.format(size, weight, width, align), w.max(0.), h.max(0.)).ok()? };
        let mut all = self.g.texts.borrow_mut();
        if all.len() > 800 { all.clear(); }
        all.insert(key, l.clone());
        Some(l)
    }
    pub fn fill(&self, b: R, radius: f32, c: Col) {
        unsafe { self.g.dc.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: b.d2d(), radiusX: radius, radiusY: radius }, self.ink(c)) };
    }
    pub fn img(&self, key: &str, b: R, alpha: f32) -> bool {
        let images = self.g.images.borrow();
        let Some(i) = images.get(key) else { return false };
        unsafe { self.g.dc.DrawBitmap(i, Some(&b.d2d()), alpha, D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC, None, None) };
        true
    }
    /// A line icon drawn on a 24-unit grid.
    pub fn icon(&self, svg: &'static str, b: R, c: Col) {
        let rgba = c.iter().fold(0u32, |n, v| (n << 8) | (v * 255.) as u32);
        let px = (b.w * self.g.scale * 2.).round() as u32; // twice the size, so it stays sharp while it moves
        let key = (svg.as_ptr() as usize, rgba, px);
        if !self.g.icons.borrow().contains_key(&key) {
            let doc = format!("<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 24 24' fill='none' stroke='#{:06x}' stroke-opacity='{:.2}' stroke-width='2.1' stroke-linecap='round' stroke-linejoin='round'>{svg}</svg>", rgba >> 8, c[3]);
            let draw = || -> Result<ID2D1Bitmap> {
                unsafe {
                    let side = D2D_SIZE_F { width: 24., height: 24. };
                    let t = self.g.dc.CreateCompatibleRenderTarget(Some(&side), Some(&D2D_SIZE_U { width: px, height: px }), None, D2D1_COMPATIBLE_RENDER_TARGET_OPTIONS_NONE)?;
                    let dc: ID2D1DeviceContext5 = t.cast()?;
                    let svg = dc.CreateSvgDocument(&SHCreateMemStream(Some(doc.as_bytes())).ok_or(Error::empty())?, side)?;
                    dc.BeginDraw();
                    dc.Clear(None);
                    dc.DrawSvgDocument(&svg);
                    dc.EndDraw(None, None)?;
                    t.GetBitmap()
                }
            };
            match draw() { Ok(i) => { self.g.icons.borrow_mut().insert(key, i); } Err(e) => return crate::log(&format!("icon: {e}")) }
        }
        unsafe { self.g.dc.DrawBitmap(&self.g.icons.borrow()[&key], Some(&b.d2d()), 1., D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC, None, None) };
    }
    pub fn clip(&self, b: R, f: impl FnOnce()) {
        unsafe { self.g.dc.PushAxisAlignedClip(&b.d2d(), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE) };
        f();
        unsafe { self.g.dc.PopAxisAlignedClip() };
    }
    pub fn shift(&self, dy: f32, f: impl FnOnce()) {
        unsafe {
            let mut old = Matrix3x2::identity();
            self.g.dc.GetTransform(&mut old);
            self.g.dc.SetTransform(&(Matrix3x2::translation(0., dy) * old));
            f();
            self.g.dc.SetTransform(&old);
        }
    }
    pub fn fade(&self, alpha: f32, dy: f32, f: impl FnOnce()) {
        unsafe {
            let inf = D2D_RECT_F { left: -1e6, top: -1e6, right: 1e6, bottom: 1e6 };
            self.g.dc.PushLayer(&D2D1_LAYER_PARAMETERS1 { contentBounds: inf, maskTransform: Matrix3x2::identity(), opacity: alpha, ..Default::default() }, None);
            self.shift(dy, f);
            self.g.dc.PopLayer();
        }
    }
}
/// Width of a line of text in dips.
pub fn text_width(g: &Gfx, s: &str, size: f32, weight: u32, width: u32) -> f32 {
    let mut m = DWRITE_TEXT_METRICS::default();
    if let Some(l) = (Painter { g }).layout(s, 4000., 100., size, weight, width, 0) { unsafe { let _ = l.GetMetrics(&mut m); } }
    m.width
}

/// A window's liquid layer. The window itself stays one size; only this view grows, so opening the drawer can't flicker.
pub struct Surface { _target: IDCompositionTarget, visual: IDCompositionVisual, swap: Option<(IDXGISwapChain1, Target)>, pub view: R, fresh: bool }
impl Surface {
    pub fn new(g: &Gfx, hwnd: HWND, view: R) -> Result<Surface> {
        unsafe {
            let target = g.dcomp.CreateTargetForHwnd(hwnd, true)?;
            let visual = g.dcomp.CreateVisual()?;
            target.SetRoot(&visual)?;
            let mut s = Surface { _target: target, visual, swap: None, view: R::default(), fresh: false };
            s.resize(g, view)?;
            Ok(s)
        }
    }
    /// `view` is in dips, relative to the window.
    pub fn resize(&mut self, g: &Gfx, view: R) -> Result<()> {
        if view == self.view && self.swap.is_some() { return Ok(()); }
        let (w, h) = ((view.w * g.scale).round() as u32, (view.h * g.scale).round() as u32);
        let desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: w, Height: h, Format: DXGI_FORMAT_B8G8R8A8_UNORM, SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT, BufferCount: 2, Scaling: DXGI_SCALING_STRETCH, SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
            AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED, ..Default::default()
        };
        unsafe {
            let sc = g.factory.CreateSwapChainForComposition(&g.d3d, &desc, None)?;
            let t = g.wrap(sc.GetBuffer::<ID3D11Texture2D>(0)?, w, h, DXGI_FORMAT_B8G8R8A8_UNORM)?;
            self.swap = Some((sc, t));
        }
        self.view = view;
        self.fresh = true;
        Ok(())
    }
    pub fn draw(&mut self, g: &Gfx, window: (f32, f32), sc: &Scene, paint: impl FnOnce(&Painter)) -> Result<()> {
        let Some((chain, t)) = &self.swap else { return Ok(()) };
        g.draw(t, true, r(0., 0., self.view.w, self.view.h), (window.0 + self.view.x, window.1 + self.view.y), sc, paint)?;
        unsafe {
            chain.Present(0, DXGI_PRESENT(0)).ok()?;
            if self.fresh {
                self.visual.SetOffsetX2((self.view.x * g.scale).round())?;
                self.visual.SetOffsetY2((self.view.y * g.scale).round())?;
                self.visual.SetContent(chain)?;
                g.dcomp.Commit()?;
                self.fresh = false;
            }
        }
        Ok(())
    }
}
