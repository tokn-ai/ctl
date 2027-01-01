//! Run with `cargo test -p ctmux-renderer --test gpu -- --ignored` on a
//! machine with a physical adapter or a software Vulkan ICD.
use ctmux_proto::TerminalSize;
use ctmux_renderer::{BACKGROUND, Cell, Grid, Renderer, Viewport, wgpu};
use ctmux_terminal::model::Model;

const W: u32 = 768;
const H: u32 = 240;

fn gpu() -> (wgpu::Device, wgpu::Queue) {
  let instance = wgpu::Instance::default();
  let adapter =
    pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default())).unwrap();
  pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).unwrap()
}

#[test]
#[ignore = "requires a wgpu adapter"]
fn rasterizes_glyphs_rgb_backgrounds_and_cursor_then_clears() {
  let (device, queue) = gpu();
  let extent = wgpu::Extent3d {
    width: W,
    height: H,
    depth_or_array_layers: 1,
  };
  let format = wgpu::TextureFormat::Rgba8UnormSrgb;
  let target = device.create_texture(&wgpu::TextureDescriptor {
    label: None,
    size: extent,
    mip_level_count: 1,
    sample_count: 1,
    dimension: wgpu::TextureDimension::D2,
    format,
    usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    view_formats: &[],
  });
  let buffer = device.create_buffer(&wgpu::BufferDescriptor {
    label: None,
    size: u64::from(W * H * 4),
    usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
    mapped_at_creation: false,
  });
  let mut renderer = Renderer::new(&device, format);
  let view = Viewport::fit(W, H, 64, 1.);
  let mut capture = |grid: &Grid, view: Viewport| {
    renderer.render(
      &device,
      &queue,
      &target.create_view(&wgpu::TextureViewDescriptor::default()),
      view,
      grid,
    );
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    encoder.copy_texture_to_buffer(
      target.as_image_copy(),
      wgpu::TexelCopyBufferInfo {
        buffer: &buffer,
        layout: wgpu::TexelCopyBufferLayout {
          offset: 0,
          bytes_per_row: Some(W * 4),
          rows_per_image: None,
        },
      },
      extent,
    );
    queue.submit([encoder.finish()]);
    buffer
      .slice(..)
      .map_async(wgpu::MapMode::Read, |result| result.unwrap());
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    let bytes = buffer.slice(..).get_mapped_range().unwrap().to_vec();
    buffer.unmap();
    bytes
  };
  let mut model = Model::new(&TerminalSize {
    columns: 64,
    rows: 10,
    ..Default::default()
  });
  model.feed(
    concat!(
      "\x1b[48;2;32;128;192m  \x1b[0m \x1b[1mctmux\x1b[0m  /  mobile\r\n\r\n",
      "\x1b[36m~/src\x1b[0m  \x1b[32mmain\x1b[0m  $ cargo test\r\n",
      "  \x1b[32m✓\x1b[0m  \x1b[3mcheckpoint\x1b[0m    \x1b[4mhistory\x1b[0m    中文   🐈\r\n",
      "  \x1b[32m✓\x1b[0m  color   \x1b[31mred  \x1b[35mmagenta  \x1b[93myellow\x1b[0m\r\n\r\n",
      "\x1b[36m~/src\x1b[0m  \x1b[32mmain\x1b[0m  $ "
    )
    .as_bytes(),
  );
  let bytes = capture(&Grid::live(&model), view);
  let pixel = |x: usize, y: usize| {
    let i = (y * W as usize + x) * 4;
    &bytes[i..i + 3]
  };
  assert_eq!(pixel(5, 5), [32, 128, 192]);
  assert_eq!(pixel(700, 160), BACKGROUND);
  assert!((0..24).any(|y| (36..88).any(|x| pixel(x, y)[0] > 100)));
  let cursor = model.vt.cursor();
  assert_eq!(
    pixel(cursor.col * 12 + 5, cursor.row * 24 + 23),
    [115, 229, 192]
  );
  assert_eq!(
    capture(&Grid::live(&model), view),
    bytes,
    "warm atlas changed the frame"
  );
  save_frame(&bytes);
  model.feed(b"\x1b[2J\x1b[?25l");
  assert!(
    capture(&Grid::live(&model), view)
      .as_chunks::<4>()
      .0
      .iter()
      .all(|rgba| rgba[..3] == BACKGROUND)
  );
  check_page_reuse(&mut capture);
}

fn check_page_reuse(capture: &mut impl FnMut(&Grid, Viewport) -> Vec<u8>) {
  let view = Viewport::fit(W, H, 12, 1.);
  let cell = |column, ch| Cell {
    column,
    ch,
    row: 0,
    width: 1,
    pen: avt::Pen::default(),
    selected: false,
  };
  let mut grid = Grid {
    columns: 12,
    rows: 2,
    cursor: None,
    cells: vec![cell(0, 'A')],
  };
  // Overlay many distinct cache keys in the middle cell to force multiple
  // pages on a small render target. Both sides must survive in one frame.
  grid.cells.extend(
    (0xE000..0xF800)
      .filter_map(char::from_u32)
      .map(|ch| cell(1, ch)),
  );
  grid.cells.push(cell(2, 'Z'));
  let bytes = capture(&grid, view);
  for start in [0, 112] {
    assert!((0..112).any(|y| (start..start + 56).any(|x| bytes[(y * W as usize + x) * 4] > 100)));
  }
}

fn save_frame(bytes: &[u8]) {
  if let Ok(path) = std::env::var("CTMUX_RENDER_PNG") {
    let mut png = png::Encoder::new(std::fs::File::create(path).unwrap(), W, H);
    png.set_color(png::ColorType::Rgba);
    png.set_depth(png::BitDepth::Eight);
    png.write_header().unwrap().write_image_data(bytes).unwrap();
  }
}
