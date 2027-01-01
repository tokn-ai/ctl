//! A GPU terminal renderer shared by native windows and Flutter surfaces.
//! The caller chooses the render target. Glyphs never travel through Dart.
#![allow(
  clippy::cast_precision_loss,
  clippy::cast_possible_truncation,
  clippy::cast_sign_loss
)]

mod atlas;
mod grid;
mod palette;
mod surface;

pub use grid::{Cell, Grid, Viewport};
pub use palette::BACKGROUND;
pub use surface::Display;
pub use wgpu;

use atlas::Atlas;
use palette::{CURSOR, Rgb, colors};
use wgpu::util::DeviceExt as _;

#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(C)]
struct Quad {
  rect: [f32; 4],
  uv: [f32; 4],
  color: [f32; 3],
  skew: f32,
}

const SOLID: [f32; 4] = [-1., 0., 0., 0.];

pub struct Renderer {
  pipeline: wgpu::RenderPipeline,
  atlas: Atlas,
  group: wgpu::BindGroup,
  quads: Vec<Quad>,
  buffer: Option<wgpu::Buffer>,
  channels: [f32; 256],
}

impl Renderer {
  #[must_use]
  pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
    let shader = device.create_shader_module(wgpu::include_wgsl!("terminal.wgsl"));
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
      label: Some("terminal quads"),
      layout: None,
      vertex: wgpu::VertexState {
        module: &shader,
        entry_point: Some("vertex"),
        compilation_options: wgpu::PipelineCompilationOptions::default(),
        buffers: &[Some(wgpu::VertexBufferLayout {
          array_stride: std::mem::size_of::<Quad>() as u64,
          step_mode: wgpu::VertexStepMode::Instance,
          attributes: &wgpu::vertex_attr_array![
            0 => Float32x4, 1 => Float32x4, 2 => Float32x3, 3 => Float32
          ],
        })],
      },
      primitive: wgpu::PrimitiveState::default(),
      depth_stencil: None,
      multisample: wgpu::MultisampleState::default(),
      fragment: Some(wgpu::FragmentState {
        module: &shader,
        entry_point: Some("fragment"),
        compilation_options: wgpu::PipelineCompilationOptions::default(),
        targets: &[Some(wgpu::ColorTargetState {
          format,
          blend: Some(wgpu::BlendState::ALPHA_BLENDING),
          write_mask: wgpu::ColorWrites::ALL,
        })],
      }),
      multiview_mask: None,
      cache: None,
    });
    let atlas = Atlas::new(device);
    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
      label: Some("terminal atlas"),
      layout: &pipeline.get_bind_group_layout(0),
      entries: &[wgpu::BindGroupEntry {
        binding: 0,
        resource: wgpu::BindingResource::TextureView(
          &atlas
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default()),
        ),
      }],
    });
    let channels = std::array::from_fn(|i| {
      let c = i as f32 / 255.;
      if !format.is_srgb() {
        c
      } else if c <= 0.04045 {
        c / 12.92
      } else {
        ((c + 0.055) / 1.055).powf(2.4)
      }
    });
    Self {
      pipeline,
      atlas,
      group,
      quads: Vec::new(),
      buffer: None,
      channels,
    }
  }

  fn push(&mut self, view: Viewport, rect: [f32; 4], uv: [f32; 4], color: Rgb, italic: bool) {
    let [x, y, w, h] = rect;
    let sx = 2. / view.width as f32;
    let sy = 2. / view.height as f32;
    self.quads.push(Quad {
      rect: [x * sx - 1., 1. - y * sy, w * sx, -h * sy],
      uv,
      color: color.map(|c| self.channels[usize::from(c)]),
      skew: if italic { h * 0.18 * sx } else { 0. },
    });
  }

  /// Submit one instanced draw per atlas page. Empty frames still clear the
  /// previous image, and glyphs remain cached between frames at the same size.
  pub fn render(
    &mut self,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    target: &wgpu::TextureView,
    view: Viewport,
    grid: &Grid,
  ) {
    let mut clear = true;
    self.quads.clear();
    self.atlas.begin(view.cell_height as u32);
    let height = view.cell_height;
    let stroke = (height / 16.).round().max(1.);
    // Backgrounds go first so adjacent cells never clip an italic overhang.
    for background in [true, false] {
      for cell in &grid.cells {
        let x = (cell.column as f32 * view.cell_width).round() - view.left;
        let y = cell.row as f32 * height - view.top;
        let end =
          ((cell.column as f32 + f32::from(cell.width)) * view.cell_width).round() - view.left;
        if end <= 0. || y + height <= 0. || x >= view.width as f32 || y >= view.height as f32 {
          continue;
        }
        let (fg, bg) = colors(cell.pen, cell.selected);
        if background {
          if bg != BACKGROUND {
            self.push(view, [x, y, end - x, height], SOLID, bg, false);
          }
          continue;
        }
        let mut glyph = None;
        if cell.ch != ' ' {
          let lookup =
            |atlas: &mut Atlas| atlas.glyph(queue, cell.ch, cell.width, cell.pen.is_bold());
          glyph = lookup(&mut self.atlas);
          if self.atlas.full() {
            // Queue the existing masks before recycling the page. Waiting for
            // a future frame would leave the rest of a static screen blank.
            self.submit(device, queue, target, clear);
            clear = false;
            self.quads.clear();
            self.atlas.begin(height as u32);
            glyph = lookup(&mut self.atlas);
          }
        }
        if let Some(glyph) = glyph {
          self.push(
            view,
            [
              x + glyph.offset[0],
              y + glyph.offset[1],
              glyph.uv[2],
              glyph.uv[3],
            ],
            glyph.uv,
            fg,
            cell.pen.is_italic(),
          );
        }
        if cell.pen.is_underline() {
          self.push(
            view,
            [x, y + height - stroke * 2., end - x, stroke],
            SOLID,
            fg,
            false,
          );
        }
        if cell.pen.is_strikethrough() {
          self.push(
            view,
            [x, y + (height * 0.5).round(), end - x, stroke],
            SOLID,
            fg,
            false,
          );
        }
      }
    }
    if let Some((column, row)) = grid.cursor {
      let x = (column as f32 * view.cell_width).round() - view.left;
      let y = (row + 1) as f32 * height - view.top - stroke * 2.;
      self.push(
        view,
        [x, y, view.cell_width, stroke * 2.],
        SOLID,
        CURSOR,
        false,
      );
    }
    self.submit(device, queue, target, clear);
  }

  fn submit(
    &mut self,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    target: &wgpu::TextureView,
    clear: bool,
  ) {
    let bytes = bytemuck::cast_slice(&self.quads);
    if !bytes.is_empty() {
      if let Some(buffer) = &self.buffer
        && buffer.size() >= bytes.len() as u64
      {
        queue.write_buffer(buffer, 0, bytes);
      } else {
        self.buffer = Some(
          device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("terminal instances"),
            contents: bytes,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
          }),
        );
      }
    }
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    let [r, g, b] = BACKGROUND.map(|c| f64::from(self.channels[usize::from(c)]));
    {
      let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("terminal"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
          view: target,
          resolve_target: None,
          depth_slice: None,
          ops: wgpu::Operations {
            load: if clear {
              wgpu::LoadOp::Clear(wgpu::Color { r, g, b, a: 1. })
            } else {
              wgpu::LoadOp::Load
            },
            store: wgpu::StoreOp::Store,
          },
        })],
        ..Default::default()
      });
      if let Some(buffer) = &self.buffer
        && !bytes.is_empty()
      {
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.group, &[]);
        pass.set_vertex_buffer(0, buffer.slice(..));
        pass.draw(0..6, 0..self.quads.len() as u32);
      }
    }
    queue.submit([encoder.finish()]);
  }
}
