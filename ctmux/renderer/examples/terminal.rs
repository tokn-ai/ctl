//! Display an optional ANSI recording, or a small sample, in a real window.
use ctmux_proto::TerminalSize;
use ctmux_renderer::{Display, Grid, Viewport, wgpu};
use ctmux_terminal::model::Model;
use std::sync::Arc;
use winit::{
  application::ApplicationHandler,
  dpi::LogicalSize,
  event::{ElementState, WindowEvent},
  event_loop::{ActiveEventLoop, EventLoop},
  keyboard::{Key, NamedKey},
  window::{Window, WindowId},
};

struct Preview {
  grid: Grid,
  window: Option<Arc<Window>>,
  display: Option<Display>,
}

impl ApplicationHandler for Preview {
  fn resumed(&mut self, event_loop: &ActiveEventLoop) {
    if self.window.is_some() {
      return;
    }
    let window = Arc::new(
      event_loop
        .create_window(
          Window::default_attributes()
            .with_title("ctmux · wgpu")
            .with_inner_size(LogicalSize::new(960, 576)),
        )
        .unwrap(),
    );
    let size = window.inner_size();
    let instance =
      wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
    let surface = instance.create_surface(window.clone()).unwrap();
    self.display =
      Some(pollster::block_on(Display::new(&instance, surface, size.width, size.height)).unwrap());
    window.request_redraw();
    self.window = Some(window);
  }

  fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
    let Some(window) = self.window.as_ref() else {
      return;
    };
    match event {
      WindowEvent::CloseRequested => event_loop.exit(),
      WindowEvent::KeyboardInput { event, .. }
        if event.logical_key == Key::Named(NamedKey::Escape)
          && event.state == ElementState::Pressed =>
      {
        event_loop.exit();
      }
      WindowEvent::Resized(_) => window.request_redraw(),
      WindowEvent::RedrawRequested => {
        let size = window.inner_size();
        if size.width == 0 || size.height == 0 {
          return;
        }
        let view = Viewport::fit(size.width, size.height, self.grid.columns, 1.).follow(&self.grid);
        if !self
          .display
          .as_mut()
          .unwrap()
          .draw(view, &self.grid)
          .unwrap()
        {
          window.request_redraw();
        } else if std::env::var_os("CTMUX_PREVIEW_ONCE").is_some() {
          event_loop.exit();
        }
      }
      _ => {}
    }
  }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
  let mut model = Model::new(&TerminalSize {
    columns: 80,
    rows: 24,
    ..Default::default()
  });
  if let Some(path) = std::env::args_os().nth(1) {
    model.feed(&std::fs::read(path)?);
  } else {
    model.feed(concat!(
      "\r\n  \x1b[1;36mctmux\x1b[0m    wgpu terminal preview\r\n\r\n",
      "  \x1b[32m✓\x1b[0m Live grid    \x1b[3mitalic\x1b[0m    \x1b[4munderline\x1b[0m    中文\r\n\r\n",
      "  \x1b[35m~/src\x1b[0m $ "
    ).as_bytes());
  }
  EventLoop::new()?.run_app(&mut Preview {
    grid: Grid::live(&model),
    window: None,
    display: None,
  })?;
  Ok(())
}
