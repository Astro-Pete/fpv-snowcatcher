use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use fpv_dsp::decoder::{DecoderOpts, Frame, Lines};
use fpv_dsp::frontend::FrontEndOpts;
use fpv_radio::{Live, LiveConfig, LiveStatus, RadioState};
use windows::Win32::Foundation::{HMODULE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL, D3D_FEATURE_LEVEL_10_0, D3D_FEATURE_LEVEL_11_0,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11CreateDevice, ID3D11Device,
    ID3D11DeviceContext, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_IGNORE, DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    DXGI_FEATURE_PRESENT_ALLOW_TEARING, DXGI_MWA_NO_ALT_ENTER, DXGI_PRESENT,
    DXGI_PRESENT_ALLOW_TEARING, DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_CHAIN_FLAG,
    DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING, DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT,
    DXGI_SWAP_EFFECT_FLIP_DISCARD, DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGIAdapter, IDXGIDevice,
    IDXGIFactory2, IDXGIFactory5, IDXGISwapChain1, IDXGISwapChain2,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::WaitForSingleObjectEx;
use windows::Win32::UI::WindowsAndMessaging::{
    AdjustWindowRect, CW_USEDEFAULT, CreateWindowExW, DefWindowProcW, DestroyWindow,
    DispatchMessageW, IDC_ARROW, LoadCursorW, MSG, PM_REMOVE, PeekMessageW, PostQuitMessage,
    RegisterClassW, TranslateMessage, WINDOW_EX_STYLE, WM_DESTROY, WM_QUIT, WNDCLASSW,
    WS_OVERLAPPEDWINDOW, WS_VISIBLE,
};
use windows::core::{Interface, w};

/// The newest picture, filled row by row by the decoder thread.
#[derive(Default)]
struct Picture {
    rgba: Vec<u8>,
    width: usize,
    height: usize,
    /// Rows came since the last present.
    new: bool,
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        if msg == WM_DESTROY {
            PostQuitMessage(0);
            return LRESULT(0);
        }
        DefWindowProcW(hwnd, msg, wp, lp)
    }
}

struct Gpu {
    ctx: ID3D11DeviceContext,
    sc: IDXGISwapChain1,
    wait: windows::Win32::Foundation::HANDLE,
    tearing: bool,
    flags: DXGI_SWAP_CHAIN_FLAG,
    size: (usize, usize),
}

impl Gpu {
    fn new(hwnd: HWND, w: usize, h: usize) -> Result<Self> {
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
            let factory: IDXGIFactory2 = adapter.GetParent()?;
            let mut allow = windows::core::BOOL(0);
            let tearing = factory.cast::<IDXGIFactory5>().is_ok_and(|f5| {
                f5.CheckFeatureSupport(
                    DXGI_FEATURE_PRESENT_ALLOW_TEARING,
                    (&raw mut allow).cast(),
                    size_of::<windows::core::BOOL>() as u32,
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
                Width: w as u32,
                Height: h as u32,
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
            log::info!(
                "d3d11: {w}x{h} flip-discard swap chain, tearing {tearing}, one frame queued"
            );
            Ok(Self {
                ctx,
                sc,
                wait,
                tearing,
                flags,
                size: (w, h),
            })
        }
    }

    /// Copy the picture into the back buffer and present it, not waiting for the display.
    fn present(&mut self, p: &Picture) -> Result<()> {
        unsafe {
            if (p.width, p.height) != self.size {
                self.sc.ResizeBuffers(
                    2,
                    p.width as u32,
                    p.height as u32,
                    DXGI_FORMAT_R8G8B8A8_UNORM,
                    self.flags,
                )?;
                self.size = (p.width, p.height);
            }
            let bb: ID3D11Texture2D = self.sc.GetBuffer(0)?;
            self.ctx.UpdateSubresource(
                &bb,
                0,
                None,
                p.rgba.as_ptr().cast(),
                (p.width * 4) as u32,
                0,
            );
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

pub fn window_test(tx_mhz: u32, seconds: u64) -> Result<()> {
    let pic = Arc::new(Mutex::new(Picture::default()));
    let on_lines = {
        let pic = pic.clone();
        Arc::new(move |l: &Lines| {
            let mut p = pic.lock().unwrap();
            let rowb = l.width * 4;
            if p.rgba.len() != l.data.len() || p.width != l.width {
                p.rgba = l.data.to_vec();
                (p.width, p.height) = (l.width, l.height);
            } else {
                p.rgba[l.y0 * rowb..l.y1 * rowb].copy_from_slice(&l.data[l.y0 * rowb..l.y1 * rowb]);
            }
            p.new = true;
        })
    };
    let mut live = Live::start(
        LiveConfig {
            tx_mhz,
            gain_db: 30,
            decoder: DecoderOpts {
                repair: true,
                smooth_lines: true,
                ..Default::default()
            },
            frontend: FrontEndOpts {
                channel_filter: true,
            },
            on_lines: Some(on_lines),
        },
        Arc::new(|_: &Frame| {}),
    );
    let r = run_window(&live, &pic, seconds);
    live.stop();
    r
}

fn run_window(live: &Live, pic: &Mutex<Picture>, seconds: u64) -> Result<()> {
    unsafe {
        let hinst = GetModuleHandleW(None)?;
        let class = w!("FpvSnowcatcherD3D11Test");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: hinst.into(),
            lpszClassName: class,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            ..Default::default()
        };
        RegisterClassW(&wc);
        let mut rc = RECT {
            left: 0,
            top: 0,
            right: 960,
            bottom: 720,
        };
        AdjustWindowRect(&mut rc, WS_OVERLAPPEDWINDOW, false)?;
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class,
            w!("FPV_Snowcatcher - Direct3D 11 test"),
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            rc.right - rc.left,
            rc.bottom - rc.top,
            None,
            None,
            Some(hinst.into()),
            None,
        )?;
        let mut gpu = Gpu::new(hwnd, 720, 480)?;
        let mut from: Option<(Instant, LiveStatus)> = None;
        let mut presents = 0u64;
        let mut next_log = Instant::now() + Duration::from_secs(10);
        let mut msg = MSG::default();
        'run: loop {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                if msg.message == WM_QUIT {
                    break 'run;
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            // a free back buffer (at most one frame queued), or 4 ms: then new rows, if any, go up
            WaitForSingleObjectEx(gpu.wait, 4, true);
            let st = live.status();
            if from.is_none() && st.state == RadioState::Streaming {
                from = Some((Instant::now(), st.clone()));
            }
            {
                let mut p = pic.lock().unwrap();
                if p.new && p.width > 0 {
                    p.new = false;
                    gpu.present(&p)?;
                    presents += 1;
                }
            }
            if Instant::now() >= next_log {
                next_log += Duration::from_secs(10);
                log::info!(
                    "d3d11 test: {} lock {:.2} | banks {} filled {} restarts {} | {} presents | DSP load {:.0}%",
                    st.std_name,
                    st.decoder.lock_recent,
                    st.banks,
                    st.filled,
                    st.restarts,
                    presents,
                    st.dsp_load * 100.0
                );
            }
            if let Some((t0, s0)) = &from
                && t0.elapsed() >= Duration::from_secs(seconds)
            {
                let s = t0.elapsed().as_secs_f64();
                log::info!(
                    "window test: {s:.1} s (d3d11, tearing {}): {} banks, {} lost ({:.1} a second), {} restarts, {:.0} presents a second, DSP load {:.0}%",
                    gpu.tearing,
                    st.banks - s0.banks,
                    st.filled - s0.filled,
                    (st.filled - s0.filled) as f64 / s,
                    st.restarts,
                    presents as f64 / s,
                    st.dsp_load * 100.0
                );
                let _ = DestroyWindow(hwnd);
                break;
            }
        }
    }
    Ok(())
}
