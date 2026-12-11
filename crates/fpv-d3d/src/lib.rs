//! Windows: the live picture drawn straight with Direct3D 11, the way PlayRX's low-latency window does it
//! (upstream src/lowlat/lowlat_win.cpp): a flip-model swap chain the size of the picture, stretched to the window
//! by DXGI, presented without waiting for the display (tearing allowed) and at most one frame queued. No shaders,
//! no UI: each new picture is copied into the back buffer and presented.
//!
//! The window test on the AMD mini PC (data blocks lost a second while the picture shows): this path 2.2, the
//! wgpu window 8-13 with Vulkan and 25 with DirectX 12, no window at all 1.7. So on Windows the app's whole window
//! (picture and egui controls) is drawn here: [`run_egui`] runs egui on winit and paints it with Direct3D 11.

#[cfg(windows)]
mod host;
#[cfg(windows)]
mod painter;
#[cfg(windows)]
mod win;

#[cfg(windows)]
pub use host::{FrameApp, run_egui};

/// Run the live engine on `tx_mhz` for `seconds` with its picture in a Direct3D 11 window, then log the banks lost
/// ("window test: ..."). Windows only.
pub fn window_test(tx_mhz: u32, seconds: u64) -> anyhow::Result<()> {
    #[cfg(windows)]
    {
        win::window_test(tx_mhz, seconds)
    }
    #[cfg(not(windows))]
    {
        let _ = (tx_mhz, seconds);
        anyhow::bail!("the Direct3D 11 test window is Windows only")
    }
}
