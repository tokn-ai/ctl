use ctream_proto::Window;
use std::{
  collections::HashMap,
  error::Error,
  io::{self, Write},
  os::{fd::AsFd, unix::fs::FileExt},
};
use wayland_client::{
  Connection, Dispatch, QueueHandle, WEnum, delegate_noop,
  globals::{GlobalListContents, registry_queue_init},
  protocol::{wl_buffer, wl_registry, wl_shm, wl_shm_pool},
};
use wayland_protocols::ext::{
  foreign_toplevel_list::v1::client::{
    ext_foreign_toplevel_handle_v1 as handle, ext_foreign_toplevel_list_v1 as list,
  },
  image_capture_source::v1::client::{
    ext_foreign_toplevel_image_capture_source_manager_v1::ExtForeignToplevelImageCaptureSourceManagerV1 as SourceManager,
    ext_image_capture_source_v1::ExtImageCaptureSourceV1 as Source,
  },
  image_copy_capture::v1::client::{
    ext_image_copy_capture_frame_v1 as frame, ext_image_copy_capture_manager_v1 as manager,
    ext_image_copy_capture_session_v1 as session,
  },
};

#[derive(Default)]
struct WindowState {
  info: Window,
  ready: bool,
}

#[derive(Default)]
struct State {
  windows: HashMap<handle::ExtForeignToplevelHandleV1, WindowState>,
  finished: bool,
  constraints: Constraints,
  stopped: bool,
  result: Option<Result<(), WEnum<frame::FailureReason>>>,
}

#[derive(Default)]
struct Constraints {
  current: Option<Buffer>,
  pending: Buffer,
}

#[derive(Default)]
struct Buffer {
  size: (u32, u32),
  format: Option<wl_shm::Format>,
}

impl Constraints {
  fn receive(&mut self, event: session::Event) {
    // The compositor can send these events in any order before Done.
    match event {
      session::Event::BufferSize { width, height } => self.pending.size = (width, height),
      session::Event::ShmFormat { format } => {
        if let WEnum::Value(format @ (wl_shm::Format::Xrgb8888 | wl_shm::Format::Argb8888)) = format
        {
          self.pending.format = Some(format);
        }
      }
      session::Event::DmabufDevice { .. } | session::Event::DmabufFormat { .. } => {}
      session::Event::Done => {
        self.current = Some(std::mem::take(&mut self.pending));
        return;
      }
      _ => return,
    }
    self.current = None;
  }
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
  fn event(
    _: &mut Self,
    _: &wl_registry::WlRegistry,
    _: wl_registry::Event,
    _: &GlobalListContents,
    _: &Connection,
    _: &QueueHandle<Self>,
  ) {
  }
}

impl Dispatch<list::ExtForeignToplevelListV1, ()> for State {
  fn event(
    state: &mut Self,
    _: &list::ExtForeignToplevelListV1,
    event: list::Event,
    _: &(),
    _: &Connection,
    _: &QueueHandle<Self>,
  ) {
    if let list::Event::Finished = event {
      state.finished = true;
    }
  }
  wayland_client::event_created_child!(State, list::ExtForeignToplevelListV1, [
    0 => (handle::ExtForeignToplevelHandleV1, ())
  ]);
}

impl Dispatch<handle::ExtForeignToplevelHandleV1, ()> for State {
  fn event(
    state: &mut Self,
    proxy: &handle::ExtForeignToplevelHandleV1,
    event: handle::Event,
    _: &(),
    _: &Connection,
    _: &QueueHandle<Self>,
  ) {
    if let handle::Event::Closed = event {
      state.windows.remove(proxy);
      proxy.destroy();
      return;
    }
    let window = state.windows.entry(proxy.clone()).or_default();
    match event {
      handle::Event::Identifier { identifier } => window.info.id = identifier,
      handle::Event::Title { title } => window.info.title = title,
      handle::Event::AppId { app_id } => window.info.app_id = app_id,
      handle::Event::Done => window.ready = true,
      _ => {}
    }
  }
}

impl Dispatch<session::ExtImageCopyCaptureSessionV1, ()> for State {
  fn event(
    state: &mut Self,
    _: &session::ExtImageCopyCaptureSessionV1,
    event: session::Event,
    _: &(),
    _: &Connection,
    _: &QueueHandle<Self>,
  ) {
    if let session::Event::Stopped = event {
      state.stopped = true;
    } else {
      state.constraints.receive(event);
    }
  }
}

impl Dispatch<frame::ExtImageCopyCaptureFrameV1, ()> for State {
  fn event(
    state: &mut Self,
    _: &frame::ExtImageCopyCaptureFrameV1,
    event: frame::Event,
    _: &(),
    _: &Connection,
    _: &QueueHandle<Self>,
  ) {
    match event {
      frame::Event::Ready => state.result = Some(Ok(())),
      frame::Event::Failed { reason } => state.result = Some(Err(reason)),
      _ => {}
    }
  }
}

delegate_noop!(State: ignore SourceManager);
delegate_noop!(State: ignore Source);
delegate_noop!(State: ignore manager::ExtImageCopyCaptureManagerV1);
delegate_noop!(State: ignore wl_shm::WlShm);
delegate_noop!(State: ignore wl_shm_pool::WlShmPool);
delegate_noop!(State: ignore wl_buffer::WlBuffer);

pub(super) fn run(id: Option<&str>) -> Result<(), Box<dyn Error>> {
  let connection = Connection::connect_to_env()?;
  let (globals, mut queue) = registry_queue_init::<State>(&connection)?;
  let qh = queue.handle();
  let _list: list::ExtForeignToplevelListV1 = globals.bind(&qh, 1..=1, ())?;
  let sources: SourceManager = globals.bind(&qh, 1..=1, ())?;
  let manager: manager::ExtImageCopyCaptureManagerV1 = globals.bind(&qh, 1..=1, ())?;
  let mut state = State::default();
  queue.roundtrip(&mut state)?;
  if state.finished {
    return Err("compositor denied the window list".into());
  }
  let available = |window: &&WindowState| window.ready && !window.info.id.is_empty();
  let Some(id) = id else {
    let mut windows: Vec<_> = state
      .windows
      .values()
      .filter(available)
      .map(|window| &window.info)
      .collect();
    windows.sort_by(|a, b| (&a.app_id, &a.title, &a.id).cmp(&(&b.app_id, &b.title, &b.id)));
    serde_json::to_writer(io::stdout().lock(), &windows)?;
    return Ok(());
  };
  let window = state
    .windows
    .iter()
    .find(|(_, w)| available(w) && w.info.id == id)
    .map(|(proxy, _)| proxy.clone())
    .ok_or("selected window is no longer available")?;
  let shm: wl_shm::WlShm = globals.bind(&qh, 1..=1, ())?;
  let source = sources.create_source(&window, &qh, ());
  let session = manager.create_session(&source, manager::Options::empty(), &qh, ());
  let mut out = io::stdout().lock();
  let mut pixels = Vec::new();
  let mut rgb = Vec::new();
  while !state.stopped && state.windows.contains_key(&window) {
    let Some(constraints) = &state.constraints.current else {
      queue.blocking_dispatch(&mut state)?;
      continue;
    };
    let (width, height) = constraints.size;
    let count = width
      .checked_mul(height)
      .filter(|n| *n > 0 && *n <= 32 * 1024 * 1024 && width <= 16384 && height <= 16384)
      .ok_or("invalid capture buffer size")?;
    let format = constraints
      .format
      .ok_or("compositor offers no supported RGB shared-memory format")?;
    let file = tempfile::tempfile()?;
    file.set_len(u64::from(count) * 4)?;
    let pool = shm.create_pool(file.as_fd(), (count * 4) as i32, &qh, ());
    let buffer = pool.create_buffer(
      0,
      width as i32,
      height as i32,
      (width * 4) as i32,
      format,
      &qh,
      (),
    );
    pool.destroy();
    let frame = session.create_frame(&qh, ());
    frame.attach_buffer(&buffer);
    frame.damage_buffer(0, 0, width as i32, height as i32);
    frame.capture();
    while state.result.is_none() && !state.stopped && state.windows.contains_key(&window) {
      queue.blocking_dispatch(&mut state)?;
    }
    frame.destroy();
    buffer.destroy();
    if state.stopped || !state.windows.contains_key(&window) {
      break;
    }
    match state.result.take() {
      Some(Ok(())) => {}
      Some(Err(WEnum::Value(frame::FailureReason::BufferConstraints))) => continue,
      Some(Err(WEnum::Value(frame::FailureReason::Stopped))) => break,
      other => return Err(format!("toplevel capture failed: {other:?}").into()),
    }
    pixels.resize((count * 4) as usize, 0);
    file.read_exact_at(&mut pixels, 0)?;
    rgb.clear();
    for &pixel in pixels.as_chunks::<4>().0 {
      let [_, red, green, blue] = u32::from_ne_bytes(pixel).to_be_bytes();
      rgb.extend_from_slice(&[red, green, blue]);
    }
    write!(out, "P6\n{width} {height}\n255\n")?;
    out.write_all(&rgb)?;
    out.flush()?;
  }
  session.destroy();
  Ok(())
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn applies_complete_constraint_batches_regardless_of_event_order() {
    let mut constraints = Constraints::default();
    let shm = |format| session::Event::ShmFormat {
      format: WEnum::Value(format),
    };
    constraints.receive(shm(wl_shm::Format::Xrgb8888));
    constraints.receive(session::Event::BufferSize {
      width: 400,
      height: 300,
    });
    assert!(constraints.current.is_none());
    constraints.receive(session::Event::Done);
    let first = constraints.current.as_ref().unwrap();
    assert_eq!(first.size, (400, 300));
    assert_eq!(first.format, Some(wl_shm::Format::Xrgb8888));

    constraints.receive(session::Event::BufferSize {
      width: 320,
      height: 240,
    });
    assert!(constraints.current.is_none());
    constraints.receive(shm(wl_shm::Format::Argb8888));
    constraints.receive(session::Event::Done);
    let resized = constraints.current.as_ref().unwrap();
    assert_eq!(resized.size, (320, 240));
    assert_eq!(resized.format, Some(wl_shm::Format::Argb8888));

    constraints.receive(session::Event::BufferSize {
      width: 320,
      height: 240,
    });
    constraints.receive(shm(wl_shm::Format::Rgb565));
    constraints.receive(session::Event::Done);
    assert!(constraints.current.unwrap().format.is_none());
  }
}
