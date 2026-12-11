//! egui painted with Direct3D 11 into a flip-model swap chain: textured triangles, one shader pair, blending in
//! gamma space (egui's colours and textures are sRGB, premultiplied; the back buffer is plain UNORM, as egui_glow
//! and egui-wgpu do on a non-sRGB target).

use std::collections::HashMap;

use anyhow::{Context, Result, bail};
use egui::epaint::textures::TextureFilter;
use egui::epaint::{ClippedPrimitive, ImageData, ImageDelta, Primitive, TextureId};
use windows::Win32::Foundation::{HANDLE, HMODULE, HWND, RECT};
use windows::Win32::Graphics::Direct3D::Fxc::{D3DCOMPILE_OPTIMIZATION_LEVEL3, D3DCompile};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL, D3D_FEATURE_LEVEL_10_0, D3D_FEATURE_LEVEL_11_0,
    D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST, ID3DBlob,
};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_IGNORE, DXGI_FORMAT, DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_R32_UINT,
    DXGI_FORMAT_R32G32_FLOAT, DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    DXGI_FEATURE_PRESENT_ALLOW_TEARING, DXGI_MWA_NO_ALT_ENTER, DXGI_PRESENT,
    DXGI_PRESENT_ALLOW_TEARING, DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_CHAIN_FLAG,
    DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING, DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT,
    DXGI_SWAP_EFFECT_FLIP_DISCARD, DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGIAdapter, IDXGIDevice,
    IDXGIFactory2, IDXGIFactory5, IDXGISwapChain1, IDXGISwapChain2,
};
use windows::core::{BOOL, Interface, PCSTR, s};

/// The back buffer is at most this size, and DXGI stretches it to the window: on the mini PC with its screen at
/// 200% the app's window was 2048 x 1536 pixels and lost three times the data of the 720 x 480 picture-only test
/// window (graphics memory traffic on a chip that shares the PC's memory with the USB controller).
/// FPV_FULLRES=1 draws at the window's full size.
const MAX_BUFFER: [f32; 2] = [1280.0, 1080.0];

/// The back buffer for a window of `w` x `h` pixels.
pub fn buffer_for(w: u32, h: u32) -> [u32; 2] {
    if std::env::var_os("FPV_FULLRES").is_some() {
        return [w.max(1), h.max(1)];
    }
    let k = (MAX_BUFFER[0] / w.max(1) as f32)
        .min(MAX_BUFFER[1] / h.max(1) as f32)
        .min(1.0);
    [
        ((w as f32 * k).round() as u32).max(1),
        ((h as f32 * k).round() as u32).max(1),
    ]
}

const SHADER: &str = r"
cbuffer C : register(b0) { float2 screen; float2 pad; };
struct VI { float2 pos : POSITION; float2 uv : TEXCOORD; float4 col : COLOR; };
struct VO { float4 pos : SV_POSITION; float2 uv : TEXCOORD; float4 col : COLOR; };
VO vs(VI i) {
    VO o;
    o.pos = float4(2.0 * i.pos.x / screen.x - 1.0, 1.0 - 2.0 * i.pos.y / screen.y, 0.0, 1.0);
    o.uv = i.uv;
    o.col = i.col;
    return o;
}
Texture2D t : register(t0);
SamplerState s : register(s0);
float4 ps(VO i) : SV_TARGET { return i.col * t.Sample(s, i.uv); }
";

#[repr(C)]
#[derive(Clone, Copy)]
struct Vert {
    pos: [f32; 2],
    uv: [f32; 2],
    col: [u8; 4],
}

struct Tex {
    tex: ID3D11Texture2D,
    srv: ID3D11ShaderResourceView,
    size: [usize; 2],
    nearest: bool,
}

pub struct Painter {
    dev: ID3D11Device,
    ctx: ID3D11DeviceContext,
    sc: IDXGISwapChain1,
    /// Signalled when the swap chain can take another frame (at most one queued).
    pub wait: HANDLE,
    tearing: bool,
    flags: DXGI_SWAP_CHAIN_FLAG,
    size: [u32; 2],
    vs: ID3D11VertexShader,
    ps: ID3D11PixelShader,
    layout: ID3D11InputLayout,
    cb: ID3D11Buffer,
    blend: ID3D11BlendState,
    raster: ID3D11RasterizerState,
    linear: ID3D11SamplerState,
    nearest: ID3D11SamplerState,
    vb: Option<(ID3D11Buffer, usize)>,
    ib: Option<(ID3D11Buffer, usize)>,
    textures: HashMap<TextureId, Tex>,
    verts: Vec<Vert>,
    idx: Vec<u32>,
}

fn compile(entry: PCSTR, target: PCSTR) -> Result<ID3DBlob> {
    let mut code = None;
    let mut errs = None;
    let r = unsafe {
        D3DCompile(
            SHADER.as_ptr().cast(),
            SHADER.len(),
            s!("egui"),
            None,
            None,
            entry,
            target,
            D3DCOMPILE_OPTIMIZATION_LEVEL3,
            0,
            &mut code,
            Some(&mut errs),
        )
    };
    if let Err(e) = r {
        let msg = errs.map_or_else(String::new, |b: ID3DBlob| unsafe {
            String::from_utf8_lossy(std::slice::from_raw_parts(
                b.GetBufferPointer().cast::<u8>(),
                b.GetBufferSize(),
            ))
            .into_owned()
        });
        bail!("shader: {e} {msg}");
    }
    code.context("shader: no code")
}

fn blob(b: &ID3DBlob) -> &[u8] {
    unsafe { std::slice::from_raw_parts(b.GetBufferPointer().cast::<u8>(), b.GetBufferSize()) }
}

fn sampler(dev: &ID3D11Device, filter: D3D11_FILTER) -> Result<ID3D11SamplerState> {
    let d = D3D11_SAMPLER_DESC {
        Filter: filter,
        AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
        AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
        AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
        ComparisonFunc: D3D11_COMPARISON_NEVER,
        MaxLOD: f32::MAX,
        ..Default::default()
    };
    let mut s = None;
    unsafe { dev.CreateSamplerState(&d, Some(&mut s))? };
    s.context("sampler")
}

impl Painter {
    /// A Direct3D 11 device and a flip-discard swap chain on `hwnd`, `w` x `h` pixels.
    pub fn new(hwnd: HWND, w: u32, h: u32) -> Result<Self> {
        unsafe {
            let mut dev: Option<ID3D11Device> = None;
            let mut ctx: Option<ID3D11DeviceContext> = None;
            let levels: [D3D_FEATURE_LEVEL; 2] = [D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_10_0];
            D3D11CreateDevice(
                None::<&IDXGIAdapter>,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&levels),
                D3D11_SDK_VERSION,
                Some(&mut dev),
                None,
                Some(&mut ctx),
            )
            .context("D3D11CreateDevice")?;
            let dev = dev.context("no Direct3D 11 device")?;
            let ctx = ctx.context("no Direct3D 11 context")?;
            let adapter = dev.cast::<IDXGIDevice>()?.GetAdapter()?;
            let name = adapter
                .GetDesc()
                .map(|d| {
                    String::from_utf16_lossy(&d.Description)
                        .trim_end_matches('\0')
                        .to_string()
                })
                .unwrap_or_default();
            let factory: IDXGIFactory2 = adapter.GetParent()?;
            let mut allow = BOOL(0);
            let tearing = factory.cast::<IDXGIFactory5>().is_ok_and(|f5| {
                f5.CheckFeatureSupport(
                    DXGI_FEATURE_PRESENT_ALLOW_TEARING,
                    (&raw mut allow).cast(),
                    size_of::<BOOL>() as u32,
                )
                .is_ok()
                    && allow.as_bool()
            });
            let flags = DXGI_SWAP_CHAIN_FLAG(
                DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT.0
                    | if tearing {
                        DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING.0
                    } else {
                        0
                    },
            );
            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: w.max(1),
                Height: h.max(1),
                Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                Scaling: DXGI_SCALING_STRETCH,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                AlphaMode: DXGI_ALPHA_MODE_IGNORE,
                Flags: flags.0 as u32,
                ..Default::default()
            };
            let sc = factory
                .CreateSwapChainForHwnd(&dev, hwnd, &desc, None, None)
                .context("CreateSwapChainForHwnd")?;
            let _ = factory.MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER);
            let sc2 = sc.cast::<IDXGISwapChain2>()?;
            sc2.SetMaximumFrameLatency(1)?;
            let wait = sc2.GetFrameLatencyWaitableObject();

            let vsb = compile(s!("vs"), s!("vs_4_0"))?;
            let psb = compile(s!("ps"), s!("ps_4_0"))?;
            let mut vs = None;
            dev.CreateVertexShader(blob(&vsb), None, Some(&mut vs))?;
            let mut ps = None;
            dev.CreatePixelShader(blob(&psb), None, Some(&mut ps))?;
            let el = |name: PCSTR, format: DXGI_FORMAT, off: u32| D3D11_INPUT_ELEMENT_DESC {
                SemanticName: name,
                SemanticIndex: 0,
                Format: format,
                InputSlot: 0,
                AlignedByteOffset: off,
                InputSlotClass: D3D11_INPUT_PER_VERTEX_DATA,
                InstanceDataStepRate: 0,
            };
            let elements = [
                el(s!("POSITION"), DXGI_FORMAT_R32G32_FLOAT, 0),
                el(s!("TEXCOORD"), DXGI_FORMAT_R32G32_FLOAT, 8),
                el(s!("COLOR"), DXGI_FORMAT_R8G8B8A8_UNORM, 16),
            ];
            let mut layout = None;
            dev.CreateInputLayout(&elements, blob(&vsb), Some(&mut layout))?;
            let mut cb = None;
            dev.CreateBuffer(
                &D3D11_BUFFER_DESC {
                    ByteWidth: 16,
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                    ..Default::default()
                },
                None,
                Some(&mut cb),
            )?;
            let mut bd = D3D11_BLEND_DESC::default();
            bd.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
                BlendEnable: true.into(),
                SrcBlend: D3D11_BLEND_ONE,
                DestBlend: D3D11_BLEND_INV_SRC_ALPHA,
                BlendOp: D3D11_BLEND_OP_ADD,
                SrcBlendAlpha: D3D11_BLEND_INV_DEST_ALPHA,
                DestBlendAlpha: D3D11_BLEND_ONE,
                BlendOpAlpha: D3D11_BLEND_OP_ADD,
                RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
            };
            let mut blend = None;
            dev.CreateBlendState(&bd, Some(&mut blend))?;
            let mut raster = None;
            dev.CreateRasterizerState(
                &D3D11_RASTERIZER_DESC {
                    FillMode: D3D11_FILL_SOLID,
                    CullMode: D3D11_CULL_NONE,
                    ScissorEnable: true.into(),
                    DepthClipEnable: true.into(),
                    ..Default::default()
                },
                Some(&mut raster),
            )?;
            let linear = sampler(&dev, D3D11_FILTER_MIN_MAG_MIP_LINEAR)?;
            let nearest = sampler(&dev, D3D11_FILTER_MIN_MAG_MIP_POINT)?;
            log::info!(
                "graphics: Direct3D 11 on {name}, flip-discard swap chain, tearing {tearing}, one frame queued"
            );
            Ok(Self {
                dev,
                ctx,
                sc,
                wait,
                tearing,
                flags,
                size: [w.max(1), h.max(1)],
                vs: vs.context("vertex shader")?,
                ps: ps.context("pixel shader")?,
                layout: layout.context("input layout")?,
                cb: cb.context("constant buffer")?,
                blend: blend.context("blend state")?,
                raster: raster.context("rasterizer state")?,
                linear,
                nearest,
                vb: None,
                ib: None,
                textures: HashMap::new(),
                verts: Vec::new(),
                idx: Vec::new(),
            })
        }
    }

    pub fn max_texture_side(&self) -> usize {
        16384
    }

    pub fn resize(&mut self, w: u32, h: u32) -> Result<()> {
        if w == 0 || h == 0 || [w, h] == self.size {
            return Ok(());
        }
        unsafe {
            self.ctx.OMSetRenderTargets(None, None);
            self.sc
                .ResizeBuffers(0, w, h, DXGI_FORMAT_UNKNOWN, self.flags)?;
        }
        self.size = [w, h];
        Ok(())
    }

    pub fn set_texture(&mut self, id: TextureId, d: &ImageDelta) -> Result<()> {
        let ImageData::Color(img) = &d.image;
        let [w, h] = img.resolution();
        let bytes = img.as_raw();
        let nearest = d.options.magnification == TextureFilter::Nearest;
        if let Some([x, y]) = d.pos {
            let Some(t) = self.textures.get_mut(&id) else {
                return Ok(());
            };
            if x + w > t.size[0] || y + h > t.size[1] {
                return Ok(());
            }
            t.nearest = nearest;
            let b = D3D11_BOX {
                left: x as u32,
                top: y as u32,
                front: 0,
                right: (x + w) as u32,
                bottom: (y + h) as u32,
                back: 1,
            };
            unsafe {
                self.ctx.UpdateSubresource(
                    &t.tex,
                    0,
                    Some(&b),
                    bytes.as_ptr().cast(),
                    (w * 4) as u32,
                    0,
                );
            }
            return Ok(());
        }
        let desc = D3D11_TEXTURE2D_DESC {
            Width: w as u32,
            Height: h as u32,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
            ..Default::default()
        };
        let init = D3D11_SUBRESOURCE_DATA {
            pSysMem: bytes.as_ptr().cast(),
            SysMemPitch: (w * 4) as u32,
            SysMemSlicePitch: 0,
        };
        let mut tex = None;
        let mut srv = None;
        unsafe {
            self.dev
                .CreateTexture2D(&desc, Some(&init), Some(&mut tex))?;
            let tex = tex.as_ref().context("texture")?;
            self.dev
                .CreateShaderResourceView(tex, None, Some(&mut srv))?;
        }
        self.textures.insert(
            id,
            Tex {
                tex: tex.context("texture")?,
                srv: srv.context("texture view")?,
                size: [w, h],
                nearest,
            },
        );
        Ok(())
    }

    pub fn free_texture(&mut self, id: TextureId) {
        self.textures.remove(&id);
    }

    /// Ensure a dynamic buffer of at least `bytes`, then fill it with `data`.
    fn fill(
        dev: &ID3D11Device,
        ctx: &ID3D11DeviceContext,
        slot: &mut Option<(ID3D11Buffer, usize)>,
        bind: D3D11_BIND_FLAG,
        data: &[u8],
    ) -> Result<()> {
        if slot.as_ref().is_none_or(|(_, cap)| *cap < data.len()) {
            let cap = data.len().next_power_of_two().max(65536);
            let mut b = None;
            unsafe {
                dev.CreateBuffer(
                    &D3D11_BUFFER_DESC {
                        ByteWidth: cap as u32,
                        Usage: D3D11_USAGE_DYNAMIC,
                        BindFlags: bind.0 as u32,
                        CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
                        ..Default::default()
                    },
                    None,
                    Some(&mut b),
                )?;
            }
            *slot = Some((b.context("buffer")?, cap));
        }
        let (b, _) = slot.as_ref().unwrap();
        unsafe {
            let mut m = D3D11_MAPPED_SUBRESOURCE::default();
            ctx.Map(b, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut m))?;
            std::ptr::copy_nonoverlapping(data.as_ptr(), m.pData.cast::<u8>(), data.len());
            ctx.Unmap(b, 0);
        }
        Ok(())
    }

    pub fn buffer_size(&self) -> [u32; 2] {
        self.size
    }

    /// Draw `prims` (laid out for a window of `win` pixels at `ppp` pixels a point) over a black back buffer and
    /// present: at once (tearing allowed where the system has it), with at most one frame queued at the display.
    pub fn paint(&mut self, prims: &[ClippedPrimitive], ppp: f32, win: [u32; 2]) -> Result<()> {
        self.verts.clear();
        self.idx.clear();
        // (first index, index count, base vertex, scissor, texture)
        let mut draws: Vec<(u32, u32, i32, RECT, TextureId)> = Vec::new();
        let [sw, sh] = self.size;
        // the window in points, and the back buffer's pixels a point (below `ppp` when it is drawn smaller)
        let pts = [win[0].max(1) as f32 / ppp, win[1].max(1) as f32 / ppp];
        let (kx, ky) = (sw as f32 / pts[0], sh as f32 / pts[1]);
        for p in prims {
            let Primitive::Mesh(m) = &p.primitive else {
                continue;
            };
            if m.indices.is_empty() {
                continue;
            }
            let c = p.clip_rect;
            let r = RECT {
                left: ((c.min.x * kx).round().max(0.0) as i32).min(sw as i32),
                top: ((c.min.y * ky).round().max(0.0) as i32).min(sh as i32),
                right: ((c.max.x * kx).round().max(0.0) as i32).min(sw as i32),
                bottom: ((c.max.y * ky).round().max(0.0) as i32).min(sh as i32),
            };
            if r.right <= r.left || r.bottom <= r.top {
                continue;
            }
            draws.push((
                self.idx.len() as u32,
                m.indices.len() as u32,
                self.verts.len() as i32,
                r,
                m.texture_id,
            ));
            self.idx.extend_from_slice(&m.indices);
            self.verts.extend(m.vertices.iter().map(|v| Vert {
                pos: [v.pos.x, v.pos.y],
                uv: [v.uv.x, v.uv.y],
                col: v.color.to_array(),
            }));
        }
        unsafe {
            let bb: ID3D11Texture2D = self.sc.GetBuffer(0)?;
            let mut rtv = None;
            self.dev.CreateRenderTargetView(&bb, None, Some(&mut rtv))?;
            let rtv = rtv.context("render target")?;
            let ctx = &self.ctx;
            ctx.ClearRenderTargetView(&rtv, &[0.0, 0.0, 0.0, 1.0]);
            if !draws.is_empty() {
                let vbytes = std::slice::from_raw_parts(
                    self.verts.as_ptr().cast::<u8>(),
                    self.verts.len() * size_of::<Vert>(),
                );
                let ibytes =
                    std::slice::from_raw_parts(self.idx.as_ptr().cast::<u8>(), self.idx.len() * 4);
                Self::fill(
                    &self.dev,
                    ctx,
                    &mut self.vb,
                    D3D11_BIND_VERTEX_BUFFER,
                    vbytes,
                )?;
                Self::fill(
                    &self.dev,
                    ctx,
                    &mut self.ib,
                    D3D11_BIND_INDEX_BUFFER,
                    ibytes,
                )?;
                let screen = [pts[0], pts[1], 0.0, 0.0];
                ctx.UpdateSubresource(&self.cb, 0, None, screen.as_ptr().cast(), 0, 0);
                ctx.OMSetRenderTargets(Some(&[Some(rtv.clone())]), None);
                ctx.OMSetBlendState(&self.blend, Some(&[0.0; 4]), 0xffff_ffff);
                ctx.RSSetState(&self.raster);
                ctx.RSSetViewports(Some(&[D3D11_VIEWPORT {
                    TopLeftX: 0.0,
                    TopLeftY: 0.0,
                    Width: sw as f32,
                    Height: sh as f32,
                    MinDepth: 0.0,
                    MaxDepth: 1.0,
                }]));
                ctx.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
                ctx.IASetInputLayout(&self.layout);
                let stride = size_of::<Vert>() as u32;
                let offset = 0u32;
                let vb = self.vb.as_ref().map(|(b, _)| b.clone());
                ctx.IASetVertexBuffers(0, 1, Some(&vb), Some(&stride), Some(&offset));
                ctx.IASetIndexBuffer(self.ib.as_ref().map(|(b, _)| b), DXGI_FORMAT_R32_UINT, 0);
                ctx.VSSetShader(&self.vs, None);
                ctx.VSSetConstantBuffers(0, Some(&[Some(self.cb.clone())]));
                ctx.PSSetShader(&self.ps, None);
                for (first, count, base, r, tid) in &draws {
                    let Some(t) = self.textures.get(tid) else {
                        continue;
                    };
                    ctx.RSSetScissorRects(Some(&[*r]));
                    ctx.PSSetShaderResources(0, Some(&[Some(t.srv.clone())]));
                    let samp = if t.nearest {
                        &self.nearest
                    } else {
                        &self.linear
                    };
                    ctx.PSSetSamplers(0, Some(&[Some(samp.clone())]));
                    ctx.DrawIndexed(*count, *first, *base);
                }
                ctx.OMSetRenderTargets(None, None);
            }
            drop(rtv);
            drop(bb);
            let flags = if self.tearing {
                DXGI_PRESENT_ALLOW_TEARING
            } else {
                DXGI_PRESENT(0)
            };
            self.sc.Present(0, flags).ok()?;
        }
        Ok(())
    }
}
