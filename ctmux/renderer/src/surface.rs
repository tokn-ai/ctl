use crate::{Grid, Renderer, Viewport};

/// Owns the GPU resources for exactly one native window or texture producer.
pub struct Display {
  surface: wgpu::Surface<'static>,
  config: wgpu::SurfaceConfiguration,
  device: wgpu::Device,
  queue: wgpu::Queue,
  renderer: Renderer,
}

impl Display {
  /// # Errors
  /// Returns an error if this surface has no compatible adapter or format.
  pub async fn new(
    instance: &wgpu::Instance,
    surface: wgpu::Surface<'static>,
    width: u32,
    height: u32,
  ) -> Result<Self, String> {
    let adapter = instance
      .request_adapter(&wgpu::RequestAdapterOptions {
        compatible_surface: Some(&surface),
        ..Default::default()
      })
      .await
      .map_err(|e| e.to_string())?;
    let (device, queue) = adapter
      .request_device(&wgpu::DeviceDescriptor {
        // Only instanced vertices and a 2D mask are required. Do not require
        // compute or storage buffers on OpenGL ES 3.0 devices.
        required_limits: wgpu::Limits::downlevel_webgl2_defaults()
          .using_resolution(adapter.limits()),
        ..Default::default()
      })
      .await
      .map_err(|e| e.to_string())?;
    let config = surface
      .get_default_config(&adapter, width.max(1), height.max(1))
      .ok_or("Unsupported terminal surface")?;
    surface.configure(&device, &config);
    let renderer = Renderer::new(&device, config.format);
    Ok(Self {
      surface,
      config,
      device,
      queue,
      renderer,
    })
  }

  /// Returns false when a later frame needs to retry.
  ///
  /// # Errors
  /// A lost surface must be replaced by its native owner.
  pub fn draw(&mut self, view: Viewport, grid: &Grid) -> Result<bool, String> {
    use wgpu::CurrentSurfaceTexture as Frame;
    if (self.config.width, self.config.height) != (view.width, view.height) {
      self.config.width = view.width;
      self.config.height = view.height;
      self.surface.configure(&self.device, &self.config);
    }
    let (frame, reconfigure) = match self.surface.get_current_texture() {
      Frame::Success(frame) => (frame, false),
      Frame::Suboptimal(frame) => (frame, true),
      Frame::Timeout | Frame::Occluded => return Ok(false),
      Frame::Outdated => {
        self.surface.configure(&self.device, &self.config);
        return Ok(false);
      }
      failure => return Err(format!("Terminal surface unavailable: {failure:?}")),
    };
    let target = frame
      .texture
      .create_view(&wgpu::TextureViewDescriptor::default());
    self
      .renderer
      .render(&self.device, &self.queue, &target, view, grid);
    self.queue.present(frame);
    if reconfigure {
      self.surface.configure(&self.device, &self.config);
    }
    Ok(true)
  }
}
