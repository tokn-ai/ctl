use ctream_driver::{CaptureOptions, Frame, FramePacer};
use ctream_proto::Window;
use std::{
  error::Error,
  io::Write,
  time::{Duration, Instant},
};
use x11rb::{
  connection::Connection,
  errors::ReplyError,
  image::{BitsPerPixel, Image, ImageOrder, PixelLayout},
  protocol::{
    ErrorKind, Event,
    composite::{ConnectionExt as _, Redirect},
    xproto::{
      Atom, AtomEnum, ChangeWindowAttributesAux, ConnectionExt as _, EventMask, MapState, Screen,
      VisualClass, Visualtype, WindowClass,
    },
  },
};

fn disappeared(error: &ReplyError) -> bool {
  matches!(error, ReplyError::X11Error(error) if error.error_kind == ErrorKind::Window)
}

fn property(
  conn: &impl Connection,
  window: u32,
  name: Atom,
  kind: impl Into<Atom>,
  limit: u32,
) -> Result<x11rb::protocol::xproto::GetPropertyReply, ReplyError> {
  conn
    .get_property(false, window, name, kind, 0, limit)?
    .reply()
}

fn top_levels(conn: &impl Connection, root: u32) -> Result<Vec<u32>, ReplyError> {
  let clients = conn.intern_atom(true, b"_NET_CLIENT_LIST")?.reply()?.atom;
  if clients != 0 {
    let reply = property(conn, root, clients, AtomEnum::WINDOW, 16384)?;
    if let Some(ids) = reply.value32() {
      return Ok(ids.collect());
    }
  }
  Ok(conn.query_tree(root)?.reply()?.children)
}

fn composite_version(conn: &impl Connection) -> Result<(), Box<dyn Error>> {
  let version = conn.composite_query_version(0, 4)?.reply()?;
  if (version.major_version, version.minor_version) < (0, 2) {
    return Err("X11 window capture requires Composite 0.2 or newer".into());
  }
  Ok(())
}

pub fn list(display: &str) -> Result<Vec<Window>, Box<dyn Error>> {
  let (conn, screen) = ctream_driver::x11::connect(display)?;
  composite_version(&conn)?;
  let root = conn.setup().roots[screen].root;
  let net_name = conn.intern_atom(true, b"_NET_WM_NAME")?.reply()?.atom;
  let utf8 = conn.intern_atom(true, b"UTF8_STRING")?.reply()?.atom;
  let read_metadata = |window| -> Result<Option<Window>, ReplyError> {
    let attrs = conn.get_window_attributes(window)?.reply()?;
    if attrs.class != WindowClass::INPUT_OUTPUT
      || attrs.override_redirect
      || attrs.map_state != MapState::VIEWABLE
    {
      return Ok(None);
    }
    let mut title = Vec::new();
    if net_name != 0 && utf8 != 0 {
      title = property(&conn, window, net_name, utf8, 1024)?.value;
    }
    let title = if title.is_empty() {
      let legacy = property(
        &conn,
        window,
        AtomEnum::WM_NAME.into(),
        AtomEnum::STRING,
        1024,
      )?
      .value;
      legacy.into_iter().map(char::from).collect()
    } else {
      String::from_utf8_lossy(&title).into_owned()
    };
    let class = property(
      &conn,
      window,
      AtomEnum::WM_CLASS.into(),
      AtomEnum::STRING,
      1024,
    )?
    .value;
    let app_id = class
      .split(|byte| *byte == 0)
      .rfind(|part| !part.is_empty())
      .map(|part| part.iter().copied().map(char::from).collect())
      .unwrap_or_default();
    Ok(Some(Window {
      id: format!("x11-{window:x}"),
      title,
      app_id,
    }))
  };
  let mut windows = Vec::new();
  for id in top_levels(&conn, root)? {
    match read_metadata(id) {
      Ok(Some(window)) => windows.push(window),
      Ok(None) => {}
      Err(error) if disappeared(&error) => {}
      Err(error) => return Err(error.into()),
    }
  }
  Ok(windows)
}

fn visual(screen: &Screen, id: u32) -> Result<&Visualtype, Box<dyn Error>> {
  screen
    .allowed_depths
    .iter()
    .flat_map(|depth| &depth.visuals)
    .find(|visual| visual.visual_id == id && visual.class == VisualClass::TRUE_COLOR)
    .ok_or_else(|| "X11 capture requires a TrueColor visual".into())
}

fn read_drawable(
  conn: &impl Connection,
  drawable: u32,
  layout: PixelLayout,
  rgb32: Option<[usize; 3]>,
  rgb: &mut Vec<u8>,
) -> Result<[usize; 2], Box<dyn Error>> {
  let geometry = conn.get_geometry(drawable)?.reply()?;
  let size = [usize::from(geometry.width), usize::from(geometry.height)];
  ctream_proto::video::pixel_count(size)?;
  let (image, _) = Image::get(conn, drawable, 0, 0, geometry.width, geometry.height)?;
  convert_rgb(&image, layout, rgb32, rgb);
  Ok(size)
}

/// Read the root drawable at its current dimensions, independently of any
/// FFmpeg display stream and its fixed-size output contract.
pub fn root_frame(display: u32) -> ctream_driver::Result<Frame> {
  let (conn, screen) = ctream_driver::x11::connect(&format!(":{display}"))?;
  let screen = &conn.setup().roots[screen];
  let visual = visual(screen, screen.root_visual)?;
  let mut pixels = Vec::new();
  let size = read_drawable(
    &conn,
    screen.root,
    PixelLayout::from_visual_type(*visual)?,
    rgb32_channels(visual),
    &mut pixels,
  )?;
  Ok(Frame { size, pixels })
}

pub fn capture_to(
  display: &str,
  id: &str,
  options: CaptureOptions,
  out: &mut impl Write,
  mut closed: impl FnMut(Duration) -> bool,
) -> Result<(), Box<dyn Error>> {
  let id = id
    .strip_prefix("x11-")
    .ok_or("invalid X11 window identifier")?;
  let window = u32::from_str_radix(id, 16)?;
  let (conn, screen) = ctream_driver::x11::connect(display)?;
  composite_version(&conn)?;
  let screen = &conn.setup().roots[screen];
  if !top_levels(&conn, screen.root)?.contains(&window) {
    return Err("selected X11 window is no longer available".into());
  }
  let attrs = conn.get_window_attributes(window)?.reply()?;
  if attrs.class != WindowClass::INPUT_OUTPUT || attrs.override_redirect {
    return Err("selected X11 window is not capturable".into());
  }
  let visual = visual(screen, attrs.visual)?;
  let layout = PixelLayout::from_visual_type(*visual)?;
  let rgb32 = rgb32_channels(visual);

  conn
    .change_window_attributes(
      window,
      &ChangeWindowAttributesAux::new().event_mask(EventMask::STRUCTURE_NOTIFY),
    )?
    .check()?;
  conn
    .composite_redirect_window(window, Redirect::AUTOMATIC)?
    .check()?;

  let mut rgb = Vec::new();
  let mut pacer = FramePacer::new(options.interval());
  let mut viewable = attrs.map_state == MapState::VIEWABLE;
  loop {
    let started = Instant::now();
    while let Some(event) = conn.poll_for_event()? {
      match event {
        Event::DestroyNotify(event) if event.window == window => return Ok(()),
        Event::UnmapNotify(event) if event.window == window => viewable = false,
        Event::MapNotify(event) if event.window == window => viewable = true,
        _ => {}
      }
    }
    if viewable {
      // Composite replaces the backing pixmap on resize. Naming it anew makes
      // the pixmap and its geometry a consistent snapshot of this frame.
      let pixmap = conn.generate_id()?;
      match conn.composite_name_window_pixmap(window, pixmap)?.check() {
        Ok(()) => {
          let [width, height] = read_drawable(&conn, pixmap, layout, rgb32, &mut rgb)?;
          conn.free_pixmap(pixmap)?.check()?;
          write!(out, "P6\n{width} {height}\n255\n")?;
          out.write_all(&rgb)?;
          out.flush()?;
        }
        Err(error) if disappeared(&error) => return Ok(()),
        // An unmap can arrive between polling and naming the pixmap.
        Err(ReplyError::X11Error(error)) if error.error_kind == ErrorKind::Match => {}
        Err(error) => return Err(error.into()),
      }
    }
    let next = pacer.finish_frame(started, Instant::now());
    if closed(next.saturating_duration_since(Instant::now())) {
      return Ok(());
    }
  }
}

fn rgb32_channels(visual: &Visualtype) -> Option<[usize; 3]> {
  let byte = |mask| match mask {
    0x0000_00ff => Some(0),
    0x0000_ff00 => Some(1),
    0x00ff_0000 => Some(2),
    0xff00_0000 => Some(3),
    _ => None,
  };
  Some([
    byte(visual.red_mask)?,
    byte(visual.green_mask)?,
    byte(visual.blue_mask)?,
  ])
}

fn convert_rgb(
  image: &Image<'_>,
  layout: PixelLayout,
  rgb32: Option<[usize; 3]>,
  rgb: &mut Vec<u8>,
) {
  let pixels = usize::from(image.width()) * usize::from(image.height());
  let data = image.data();
  if let Some(channels) = rgb32
    && image.bits_per_pixel() == BitsPerPixel::B32
    && data.len() == pixels * 4
  {
    // With exactly four bytes per pixel there is no row padding to skip.
    let [r, g, b] = match image.byte_order() {
      ImageOrder::LsbFirst => channels,
      ImageOrder::MsbFirst => channels.map(|byte| 3 - byte),
    };
    rgb.resize(pixels * 3, 0);
    for (source, target) in data
      .as_chunks::<4>()
      .0
      .iter()
      .zip(rgb.as_chunks_mut::<3>().0)
    {
      *target = [source[r], source[g], source[b]];
    }
    return;
  }

  rgb.clear();
  rgb.reserve(pixels * 3);
  for y in 0..image.height() {
    for x in 0..image.width() {
      let (r, g, b) = layout.decode(image.get_pixel(x, y));
      rgb.extend_from_slice(&[(r >> 8) as u8, (g >> 8) as u8, (b >> 8) as u8]);
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use x11rb::image::ScanlinePad;

  fn visual([red_mask, green_mask, blue_mask]: [u32; 3]) -> Visualtype {
    Visualtype {
      visual_id: 1,
      class: VisualClass::TRUE_COLOR,
      bits_per_rgb_value: 8,
      colormap_entries: 256,
      red_mask,
      green_mask,
      blue_mask,
    }
  }

  fn paint(image: &mut Image<'_>) {
    for y in 0..image.height() {
      for x in 0..image.width() {
        let pixel = 0x0012_3456 + (u32::from(y) << 12) + (u32::from(x) << 4);
        image.put_pixel(x, y, pixel);
      }
    }
  }

  #[test]
  fn byte_aligned_pixels_match_x11rb_in_both_byte_orders() {
    for order in [ImageOrder::LsbFirst, ImageOrder::MsbFirst] {
      let mut image = Image::allocate(3, 2, ScanlinePad::Pad32, 24, BitsPerPixel::B32, order);
      paint(&mut image);
      for masks in [
        [0x00ff_0000, 0x0000_ff00, 0x0000_00ff],
        [0x0000_00ff, 0x0000_ff00, 0x00ff_0000],
      ] {
        let visual = visual(masks);
        let layout = PixelLayout::from_visual_type(visual).unwrap();
        let rgb32 = rgb32_channels(&visual);
        assert!(rgb32.is_some());
        let (mut fast, mut generic) = (Vec::new(), Vec::new());
        convert_rgb(&image, layout, rgb32, &mut fast);
        convert_rgb(&image, layout, None, &mut generic);
        assert_eq!(fast, generic);
      }
    }
  }

  #[test]
  fn padded_packed_rows_and_ten_bit_masks_use_generic_conversion() {
    let visual24 = visual([0x00ff_0000, 0x0000_ff00, 0x0000_00ff]);
    let layout = PixelLayout::from_visual_type(visual24).unwrap();
    let mut image = Image::allocate(
      3,
      2,
      ScanlinePad::Pad32,
      24,
      BitsPerPixel::B24,
      ImageOrder::LsbFirst,
    );
    image.data_mut().fill(0xff);
    paint(&mut image);
    // The padded 24-bit data has the same total length as six 32-bit pixels.
    assert_eq!(image.data().len(), 24);
    let (mut rgb, mut generic) = (Vec::new(), Vec::new());
    convert_rgb(&image, layout, rgb32_channels(&visual24), &mut rgb);
    convert_rgb(&image, layout, None, &mut generic);
    assert_eq!(rgb, generic);

    let visual30 = visual([0x3ff0_0000, 0x000f_fc00, 0x0000_03ff]);
    let layout = PixelLayout::from_visual_type(visual30).unwrap();
    let mut image = Image::allocate(
      1,
      1,
      ScanlinePad::Pad32,
      30,
      BitsPerPixel::B32,
      ImageOrder::MsbFirst,
    );
    image.put_pixel(0, 0, (512 << 20) | (291 << 10) | 1023);
    let rgb32 = rgb32_channels(&visual30);
    assert!(rgb32.is_none());
    convert_rgb(&image, layout, rgb32, &mut rgb);
    assert_eq!(rgb, [128, 72, 255]);
  }
}
