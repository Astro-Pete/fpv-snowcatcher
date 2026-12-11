//! Windows: the live picture drawn straight with Direct3D 11, the way PlayRX's low-latency window does it
//! (upstream src/lowlat/lowlat_win.cpp): a flip-model swap chain the size of the picture, stretched to the window
//! by DXGI, presented without waiting for the display (tearing allowed) and at most one frame queued. No shaders,
//! no UI: each new picture is copied into the back buffer and presented.
//!
//! A test so far (`fpv-snowcatcher d3d-test`): does this path disturb the USB stream less than the wgpu window?

#[cfg(windows)]
mod win;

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
