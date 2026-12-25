//! The picture on its way to the window: the rows as the decoder finishes them ([`Latest`]), and, for the wgpu
//! window (the Mac's), a texture they are copied into at the last moment ([`GpuPicture`]).
//!
//! egui sends its own textures to the graphics chip and only then waits for a free frame from the display, so a
//! picture handed to it that way is already old when it is drawn: on a MacBook Pro (120 Hz) a finished line took
//! 37 ms to reach the screen. A paint callback runs after that wait. Rows copied there go up before the frame's own
//! drawing (wgpu puts texture writes ahead of the next submission), so the frame shows the newest rows there are.

use std::sync::{Arc, Mutex};
use std::time::Instant;

use eframe::egui_wgpu::{self, CallbackResources, CallbackTrait, RenderState};
use eframe::{egui, wgpu};

/// The picture as the decoder builds it, row by row, and which rows changed since the last upload.
#[derive(Default)]
pub struct Latest {
    pub rgba: Vec<u8>,
    pub width: usize,
    pub height: usize,
    /// Rows written since the last upload (y0 >= y1: none).
    pub dirty: (usize, usize),
    /// When the newest row came.
    pub at: Option<Instant>,
    /// Whole pictures finished (for the fps readout).
    pub fields: u64,
    /// A repaint was asked for since the window last took rows (so the decoder asks once a frame, not for every
    /// batch of rows: thousands a second, each taking egui's lock).
    pub asked: bool,
    /// Newest row finished -> copied for the GPU, averaged (ms).
    pub age_ms: f32,
    /// Rows uploaded per repaint, averaged.
    pub rows_per_upload: f32,
}

impl Latest {
    /// Marks the new rows as taken for the GPU, now.
    pub fn taken(&mut self) {
        let avg = |a: f32, x: f32| if a == 0.0 { x } else { 0.95 * a + 0.05 * x };
        let age = self.at.map_or(0.0, |t| t.elapsed().as_secs_f32() * 1000.0);
        self.age_ms = avg(self.age_ms, age);
        self.rows_per_upload = avg(self.rows_per_upload, (self.dirty.1 - self.dirty.0) as f32);
        self.dirty = (0, 0);
    }
}

struct Tex {
    tex: wgpu::Texture,
    id: egui::TextureId,
    size: (usize, usize),
    smooth: bool,
}

pub struct GpuPicture {
    state: RenderState,
    tex: Option<Tex>,
}

impl GpuPicture {
    pub fn new(state: RenderState) -> Self {
        GpuPicture { state, tex: None }
    }

    /// The texture to draw, once there has been a picture.
    pub fn id(&self) -> Option<egui::TextureId> {
        self.tex.as_ref().map(|t| t.id)
    }

    /// Before each frame is laid out: a new texture if the picture's size or scaling changed.
    pub fn prepare(&mut self, latest: &Mutex<Latest>, smooth: bool) {
        let mut l = latest.lock().unwrap();
        let size = (l.width, l.height);
        if size.0 == 0
            || size.1 == 0
            || self
                .tex
                .as_ref()
                .is_some_and(|t| t.size == size && t.smooth == smooth)
        {
            return;
        }
        l.dirty = (0, l.height); // the new texture needs the whole picture
        drop(l);
        let tex = self.state.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("video"),
            size: wgpu::Extent3d {
                width: size.0 as u32,
                height: size.1 as u32,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm, // (as egui's own textures)
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
        let filter = if smooth {
            wgpu::FilterMode::Linear
        } else {
            wgpu::FilterMode::Nearest
        };
        let mut r = self.state.renderer.write();
        if let Some(old) = self.tex.take() {
            r.free_texture(&old.id);
        }
        let id = r.register_native_texture(&self.state.device, &view, filter);
        self.tex = Some(Tex {
            tex,
            id,
            size,
            smooth,
        });
    }

    /// Copies the newest rows when the frame is drawn, after the wait for the display. Added to a frame that shows
    /// the texture; `rect` only has to be on screen.
    pub fn copy_rows(&self, latest: &Arc<Mutex<Latest>>, rect: egui::Rect) -> Option<egui::Shape> {
        let t = self.tex.as_ref()?;
        Some(egui::Shape::Callback(
            egui_wgpu::Callback::new_paint_callback(
                rect,
                CopyRows {
                    latest: latest.clone(),
                    queue: self.state.queue.clone(),
                    tex: t.tex.clone(),
                    size: t.size,
                },
            ),
        ))
    }
}

struct CopyRows {
    latest: Arc<Mutex<Latest>>,
    queue: wgpu::Queue,
    tex: wgpu::Texture,
    size: (usize, usize),
}

impl CallbackTrait for CopyRows {
    fn paint(
        &self,
        _info: egui::PaintCallbackInfo,
        _pass: &mut wgpu::RenderPass<'static>,
        _resources: &CallbackResources,
    ) {
        let mut l = self.latest.lock().unwrap();
        let (y0, y1) = l.dirty;
        // (a picture of another size since the frame was laid out: the next frame makes its texture)
        if y0 >= y1 || (l.width, l.height) != self.size {
            return;
        }
        let rowb = l.width * 4;
        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.tex,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: 0,
                    y: y0 as u32,
                    z: 0,
                },
                aspect: wgpu::TextureAspect::All,
            },
            &l.rgba[y0 * rowb..y1 * rowb],
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(rowb as u32),
                rows_per_image: None,
            },
            wgpu::Extent3d {
                width: l.width as u32,
                height: (y1 - y0) as u32,
                depth_or_array_layers: 1,
            },
        );
        l.taken();
    }
}
