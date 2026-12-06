use super::viewer_log::{Level, Log};
use super::{chrome, drivers, input, live, requests::Requests, setup, view, view::WindowState};
use ctream_client::media::Frame;
use ctream_client::transport::Local;
use ctream_driver_capture::macos::screen_capture_kit::{Capture, Event, Window, list_windows};
use ctream_driver_input::macos::WindowIdentity;
use ctream_proto::{Target, Window as RemoteWindow, WindowId};
use dispatch2::MainThreadBound;
use eframe::egui;
use objc2::MainThreadMarker;
use std::{
  io,
  sync::{
    Arc, Mutex,
    mpsc::{self, Receiver, TryRecvError},
  },
};

pub(super) const DRIVER: &str = "macos.screencapturekit";

#[derive(Default)]
struct Update {
  frame: Option<Frame>,
  end: Option<End>,
}

enum End {
  Cancelled,
  Finished,
  Failed(String),
}

type LocalControl = ctream_client::input::Input<io::PipeReader, io::PipeWriter>;

fn open_control(identity: WindowIdentity, activity: live::Publisher) -> io::Result<LocalControl> {
  use ctream_agent::native_input::picker;
  use ctream_client::{
    input::InputFormat,
    transport::{Cancellation, Channel},
  };
  let (input, writer) = io::pipe()?;
  let (reader, mut output) = io::pipe()?;
  let attachment = activity.attachment()?;
  std::thread::Builder::new()
    .name("ctream-picker-control".into())
    .spawn(move || {
      let _ = picker::serve(
        &Local::default().agent,
        identity,
        live::viewer_id(),
        attachment.as_ref(),
        io::BufReader::new(input),
        &mut output,
      );
    })?;
  LocalControl::open_viewer(
    Channel {
      reader,
      writer,
      cancellation: Cancellation::default(),
    },
    InputFormat::Macos,
  )
}

struct LiveWindow {
  identity: WindowIdentity,
  activity: live::Live,
  // Retain the cancellation scope while opening the local agent.
  _requests: Requests,
}

#[derive(Default)]
pub(super) struct Viewer {
  windows: Vec<Window>,
  window_query: Option<Receiver<io::Result<Vec<Window>>>>,
  window_error: Option<io::Error>,
  selected_window: Option<u32>,
  capture: Option<MainThreadBound<Capture>>,
  live: Option<LiveWindow>,
  update: Arc<Mutex<Update>>,
  repaint: view::Repaint,
  texture: Option<egui::TextureHandle>,
  input: Option<input::Input<LocalControl>>,
  opening_input: Option<Receiver<io::Result<LocalControl>>>,
  input_error: Option<String>,
  status: Option<(String, bool)>,
  viewing: bool,
  opening: bool,
  size: view::AspectResize,
  chrome: chrome::Chrome,
  logs: Log,
}

impl Viewer {
  pub(super) fn new(ctx: &egui::Context) -> Self {
    let mut viewer = Self::default();
    viewer.refresh_windows(ctx);
    viewer
  }

  fn refresh_windows(&mut self, ctx: &egui::Context) {
    self.window_error = None;
    let (send, receive) = mpsc::channel();
    let ctx = ctx.clone();
    self.window_query = match list_windows(move |result| {
      let _ = send.send(result);
      ctx.request_repaint_of(egui::ViewportId::ROOT);
    }) {
      Ok(()) => Some(receive),
      Err(error) => {
        self.windows.clear();
        self.window_error = Some(error);
        None
      }
    };
  }

  fn clear_capture(&mut self) {
    self.input = None;
    self.opening_input = None;
    self.live = None;
    self.input_error = None;
    self.selected_window = None;
    self.capture = None;
    self.texture = None;
    self.status = None;
    self.update = Arc::default();
  }

  fn choose(&mut self, ctx: &egui::Context, window_index: Option<usize>) {
    self.clear_capture();
    self.logs.record(Level::Info, "Opening window capture.");
    let update = Arc::clone(&self.update);
    let pending = Arc::clone(&update);
    let repaint = view::capture_repaint(ctx, self.repaint.clone(), move || {
      let update = pending.lock().unwrap();
      view::PendingCapture::new(update.frame.is_some(), update.end.is_some())
    });
    let callback = move |event| {
      let mut update = update.lock().unwrap();
      let frame_pending = update.frame.is_some();
      match event {
        Event::Frame { size, pixels } => {
          update.frame = Some(Frame { size, pixels });
        }
        Event::Cancelled => update.end = Some(End::Cancelled),
        Event::Finished => update.end = Some(End::Finished),
        Event::Failed(error) => update.end = Some(End::Failed(error)),
      }
      let wake = !frame_pending || update.end.is_some();
      drop(update);
      if wake {
        let _ = repaint.try_send(());
      }
    };
    let window = window_index.map(|index| &self.windows[index]);
    let result = if let Some(window) = window {
      Capture::start_session_window(window, callback)
    } else {
      Capture::start(callback)
    };
    match result {
      Ok(capture) => {
        self.selected_window = window.map(|window| window.id);
        let main =
          MainThreadMarker::new().expect("ScreenCaptureKit viewer runs on the main thread");
        self.capture = Some(MainThreadBound::new(capture, main));
      }
      Err(error) => {
        self
          .logs
          .record(Level::Error, format!("Cannot open capture: {error}"));
        self.status = Some((error.to_string(), true));
      }
    }
  }

  fn poll(&mut self, ctx: &egui::Context) {
    let result = self
      .window_query
      .as_ref()
      .and_then(|query| match query.try_recv() {
        Ok(result) => Some(result),
        Err(TryRecvError::Disconnected) => Some(Err(io::Error::other("Window discovery ended."))),
        Err(TryRecvError::Empty) => None,
      });
    if let Some(result) = result {
      self.window_query = None;
      match result {
        Ok(windows) => self.windows = windows,
        Err(error) => {
          self
            .logs
            .record(Level::Warning, format!("Window discovery: {error}"));
          self.windows.clear();
          self.window_error = Some(error);
        }
      }
    }
    let Update { frame, end } = std::mem::take(&mut *self.update.lock().unwrap());
    if let Some(end) = end {
      if self.viewing {
        self.close_viewer(ctx);
      }
      let refresh = self.selected_window.is_some() && matches!(end, End::Finished);
      self.clear_capture();
      if refresh {
        self.refresh_windows(ctx);
      }
      self.status = match end {
        End::Cancelled => None,
        End::Finished => {
          self.logs.record(Level::Warning, "Window capture ended.");
          Some(("Window capture ended.".into(), false))
        }
        End::Failed(error) => {
          self
            .logs
            .record(Level::Error, format!("Capture ended: {error}"));
          Some((error, true))
        }
      };
    } else if let Some(frame) = frame {
      if self.texture.is_none() {
        self
          .logs
          .record(Level::Info, "Capture received its first frame.");
      }
      // The system picker can reveal the identity only after capture starts.
      // Resolve its process-bound ID on the main thread, including read-only capture.
      let window = self
        .capture
        .as_ref()
        .and_then(|capture| {
          let main =
            MainThreadMarker::new().expect("ScreenCaptureKit viewer runs on the main thread");
          capture.get(main).window_identity()
        })
        .map(|(id, pid)| WindowIdentity { id, pid });
      if self.live.as_ref().map(|live| live.identity) != window {
        self.opening_input = None;
        if self.input.take().is_some() {
          let message = "View only: the selected window changed.";
          self.logs.record(Level::Warning, message);
          self.input_error = Some(message.into());
        }
        self.live = window.and_then(|identity| {
          let id = WindowId::macos(identity.id, identity.pid)?;
          let requests = Requests::new();
          let client = requests.client(Arc::new(Local::default()));
          let session = client.session(
            Target::MacosDesktop,
            Some(RemoteWindow {
              id: id.into(),
              ..Default::default()
            }),
          );
          Some(LiveWindow {
            identity,
            activity: live::Live::open(session, ctx, self.repaint.clone()),
            _requests: requests,
          })
        });
      }
      view::upload(
        ctx,
        &mut self.texture,
        egui::ColorImage::from_rgb(frame.size, &frame.pixels),
      );
    }
    if let Some(response) = self
      .opening_input
      .as_ref()
      .and_then(|query| match query.try_recv() {
        Ok(result) => Some(result),
        Err(TryRecvError::Disconnected) => Some(Err(io::Error::other("input connection ended"))),
        Err(TryRecvError::Empty) => None,
      })
    {
      self.opening_input = None;
      match response {
        Ok(control) if self.viewing => {
          self.logs.record(Level::Info, "Input connected.");
          let activity = self
            .live
            .as_ref()
            .map(|live| live.activity.publisher())
            .unwrap_or_default();
          self.input = Some(input::Input::new(
            control,
            activity,
            ctx,
            self.window().id(),
          ));
        }
        Ok(_) => {}
        Err(error) => {
          let message = format!("View only: {error}");
          self.logs.record(Level::Warning, message.as_str());
          self.input_error = Some(message);
        }
      }
    }
  }

  fn close_viewer(&mut self, ctx: &egui::Context) {
    self.input = None;
    self.opening_input = None;
    self.input_error = None;
    self.chrome.dismiss();
    self.viewing = false;
    self.opening = false;
    self.repaint.set_viewing(false);
    self.window().close_viewer(ctx);
  }

  fn show_setup(&mut self, ui: &mut egui::Ui) {
    let supported = Capture::is_supported();
    let mut choose_system = false;
    let mut choose_window = None;
    let mut refresh = false;
    let mut stop = false;
    let mut start = false;
    egui::Panel::top("local_window_heading").show(ui, |ui| {
      ui.horizontal(|ui| {
        ui.heading("Local window");
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
          view::quit_button(ui);
          if self.capture.is_some() {
            stop = ui.button("Stop capture").clicked();
          }
        });
      });
      ui.label("Choose a window, then start.");
    });
    egui::Panel::bottom("local_window_actions").show(ui, |ui| {
      ui.horizontal(|ui| {
        ui.label("View only");
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
          start = ui
            .add_enabled(
              self.capture.is_some() && self.texture.is_some(),
              egui::Button::new("Start").min_size(egui::vec2(110.0, 36.0)),
            )
            .clicked();
        });
      });
    });
    egui::CentralPanel::default_margins().show(ui, |ui| {
      let (selectors, pane) = setup::panes(ui);
      ui.scope_builder(egui::UiBuilder::new().max_rect(selectors), |ui| {
        ui.set_clip_rect(selectors.intersect(ui.clip_rect()));
        setup::heading(ui, "CAPTURE DRIVER");
        drivers::screen_capture_kit(ui);
        ui.add_space(18.0);
        setup::heading(ui, "SOURCE");
        let selected = self
          .windows
          .iter()
          .find(|window| Some(window.id) == self.selected_window);
        let label = selected.map(|window| setup::window_name(&window.title, &window.application));
        let choices = self.windows.iter().enumerate().map(|(index, window)| {
          (
            index,
            Some(window.id) == self.selected_window,
            window.title.as_str(),
            window.application.as_str(),
          )
        });
        ui.add_enabled_ui(
          !self.windows.is_empty() && self.window_query.is_none(),
          |ui| {
            choose_window = setup::window_picker(ui, label, choices);
          },
        );
        if let Some(error) = &self.window_error {
          if error.kind() == io::ErrorKind::PermissionDenied {
            ui.small(
              "Allow Screen Recording in System Settings to list windows, or use the macOS picker.",
            );
          } else if supported {
            ui.colored_label(ui.visuals().error_fg_color, error.to_string());
          }
        } else if self.window_query.is_some() {
          ui.small("Finding windows…");
        } else if self.windows.is_empty() {
          ui.small("No capturable windows found.");
        }
        ui.add_space(16.0);
        refresh = ui
          .add_enabled(
            supported && self.window_query.is_none(),
            egui::Button::new("Refresh windows"),
          )
          .clicked();
        choose_system = ui
          .add_enabled(supported, egui::Button::new("Use macOS picker…"))
          .clicked();
      });
      ui.scope_builder(egui::UiBuilder::new().max_rect(pane), |ui| {
        ui.set_clip_rect(pane.intersect(ui.clip_rect()));
        setup::heading(ui, "LIVE PREVIEW");
        if let Some(texture) = &self.texture {
          let area = ui.available_rect_before_wrap();
          if let Some(image) = view::fit(area, texture.size().map(|v| v as u32)) {
            view::paint(ui, texture, area, &image);
            if let Some(live) = &self.live {
              live.activity.paint(ui, &image);
            }
          }
        } else {
          ui.centered_and_justified(|ui| {
            if let Some((status, error)) = &self.status {
              if *error {
                ui.colored_label(ui.visuals().error_fg_color, status);
              } else {
                ui.label(status);
              }
            } else if !supported {
              ui.label("Local window capture requires macOS 14 or later.");
            } else if self.capture.is_some() {
              ui.label("Waiting for the selected window…");
            } else {
              ui.label("Choose a window to preview it.");
            }
          });
        }
      });
    });
    let ctx = ui.ctx();
    if choose_system || choose_window.is_some() {
      self.choose(ctx, choose_window);
    } else if stop {
      self.clear_capture();
    } else if refresh {
      self.refresh_windows(ctx);
    } else if start {
      let main = MainThreadMarker::new().expect("ScreenCaptureKit viewer runs on the main thread");
      let identity = self
        .capture
        .as_ref()
        .and_then(|capture| capture.get(main).window_identity());
      self.input_error = match identity {
        Some((id, pid)) => {
          let activity = self
            .live
            .as_ref()
            .map(|l| l.activity.publisher())
            .unwrap_or_default();
          self.opening_input = Some(crate::background_for(ctx, self.window().id(), move || {
            open_control(WindowIdentity { id, pid }, activity)
          }));
          None
        }
        None => {
          let message = "View only: the picker did not provide a window identity";
          self.logs.record(Level::Warning, message);
          Some(message.into())
        }
      };
      self.viewing = true;
      self.opening = true;
      self.size = view::AspectResize::default();
      self.chrome = chrome::Chrome::new(self.window());
      ctx.request_repaint();
    }
  }
}

impl WindowState for Viewer {
  fn window(&self) -> view::Window {
    self.repaint.window()
  }

  fn set_window(&mut self, window: view::Window) {
    self.chrome = chrome::Chrome::new(window);
    self.repaint = view::Repaint::new(window);
  }

  fn is_viewing(&self) -> bool {
    self.viewing
  }

  fn logic(&mut self, ctx: &egui::Context) {
    if ctx.input(|input| input.viewport().close_requested()) {
      self.chrome.dismiss();
      self.clear_capture();
      self.viewing = false;
      self.opening = false;
      self.repaint.set_viewing(false);
      return;
    }
    let ended = self.update.lock().unwrap().end.is_some();
    if ended {
      self.poll(ctx);
    }
  }

  fn setup(&mut self, ui: &mut egui::Ui) -> Option<egui::ViewportBuilder> {
    if !self.viewing {
      self.poll(ui.ctx());
      self.show_setup(ui);
    }
    self.viewer_builder(ui.ctx())
  }

  fn viewer_builder(&self, ctx: &egui::Context) -> Option<egui::ViewportBuilder> {
    if !self.viewing {
      return None;
    }
    let image_size = self.texture.as_ref()?.size().map(|v| v as u32);
    Some(view::viewer_builder(
      ctx,
      self.window(),
      self.opening.then_some((image_size, 0.0)),
    ))
  }

  fn viewer(&mut self, ui: &mut egui::Ui, class: egui::ViewportClass) {
    if !self.viewing {
      return;
    }
    let ctx = ui.ctx().clone();
    if class == egui::ViewportClass::EmbeddedWindow {
      self.close_viewer(&ctx);
      self.clear_capture();
      self.status = Some((
        "This backend cannot open a native viewer window.".into(),
        true,
      ));
      return;
    }
    if ui.input(|input| input.viewport().close_requested()) {
      self.close_viewer(&ctx);
      return;
    }
    if self.opening {
      self.repaint.set_viewing(true);
    }
    self.poll(&ctx);
    if !self.viewing {
      return;
    }
    if self.opening {
      self.window().hide_setup(&ctx);
      self.opening = false;
    }
    let Some(image_size) = self
      .texture
      .as_ref()
      .map(|texture| texture.size().map(|v| v as u32))
    else {
      return;
    };
    let controls = self.chrome.show(
      ui,
      chrome::Status {
        text: self
          .input_error
          .as_deref()
          .unwrap_or(if self.opening_input.is_some() {
            "Connecting controls…"
          } else {
            "Control enabled"
          }),
        error: self.input_error.is_some(),
        driver: Some(DRIVER),
        audio: None,
        debug: None,
        logs: self.logs.is_open(),
        turn: self.input.as_ref().and_then(input::Input::turn_state),
      },
    );
    if controls.toggle_turn
      && let Some(input) = self.input.as_mut()
    {
      self.input_error = input.toggle_turn().err().map(|err| err.to_string());
      if let Some(error) = &self.input_error {
        self
          .logs
          .record(Level::Warning, format!("Turn request: {error}"));
      }
    }
    if controls.close {
      self.close_viewer(&ctx);
      return;
    }
    if controls.toggle_logs {
      self.logs.toggle();
      ctx.request_repaint();
    }
    let logs_own_input = self.logs.is_open() || controls.toggle_logs;
    self.logs.show(&ctx);
    let video = ui.available_size();
    egui::CentralPanel::no_frame().show(ui, |ui| {
      let area = ui.available_rect_before_wrap();
      let image = view::fill(area, image_size);
      if let (Some(texture), Some(image)) = (&self.texture, &image) {
        view::paint(ui, texture, area, image);
        if let Some(live) = &self.live {
          live.activity.paint(ui, image);
        }
      }
      let [title, resize] = controls.pointer_regions;
      let roster = self
        .live
        .as_ref()
        .map_or(egui::Rect::NOTHING, |live| live.activity.region.get());
      if let Some(input) = &mut self.input {
        let target = image.as_ref().filter(|_| !logs_own_input);
        match input.update(ui.ctx(), target, &[title, resize, roster]) {
          Err(e) if input::retains_control(&e) => {
            self
              .logs
              .record(Level::Warning, format!("Input rejected: {e}"));
            self.input_error = Some(e.to_string());
            ui.ctx().request_repaint();
          }
          Err(error) => {
            self
              .logs
              .record(Level::Error, format!("Input disconnected: {error}"));
            self.input = None;
            self.input_error = Some(format!("View only: {error}"));
          }
          Ok(()) if input.delivered() && self.input_error.take().is_some() => {
            ui.ctx().request_repaint();
          }
          Ok(()) => {}
        }
      }
      self.size.update(ui.ctx(), image_size, video);
    });
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn local_controls_overlap_without_changing_the_capture_viewport() {
    let ctx = egui::Context::default();
    let texture = ctx.load_texture(
      "local capture fixture",
      egui::ColorImage::from_rgb([40, 20], &[0; 40 * 20 * 3]),
      egui::TextureOptions::LINEAR,
    );
    let texture_id = texture.id();
    let mut viewer = Viewer {
      viewing: true,
      texture: Some(texture),
      ..Default::default()
    };
    let window = view::Window::new();
    viewer.set_window(window);
    let bounds = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 200.0));
    for (events, visible) in [
      (Vec::new(), Some(false)),
      (vec![egui::Event::PointerMoved(egui::pos2(80.0, 3.0))], None),
      (Vec::new(), Some(true)),
      (vec![egui::Event::PointerGone], Some(false)),
    ] {
      let mut input = egui::RawInput {
        viewport_id: window.id(),
        screen_rect: Some(bounds),
        focused: true,
        events,
        ..Default::default()
      };
      input.viewports.insert(
        window.id(),
        egui::ViewportInfo {
          inner_rect: Some(bounds),
          outer_rect: Some(bounds),
          focused: Some(true),
          ..Default::default()
        },
      );
      let mut output = ctx.run_ui(input, |ui| viewer.viewer(ui, egui::ViewportClass::Deferred));
      output.textures_delta.clear();
      let video = output
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
          egui::epaint::Shape::Mesh(mesh) if mesh.texture_id == texture_id => {
            Some(mesh.calc_bounds())
          }
          _ => None,
        })
        .expect("local video must remain drawn");
      assert_eq!(video, bounds);
      let controls = output.shapes.iter().any(|shape| {
        matches!(&shape.shape,
        egui::epaint::Shape::Text(text) if text.galley.text() == chrome::VIEWER_TITLE)
      });
      if let Some(visible) = visible {
        assert_eq!(controls, visible);
      }
      assert!(
        !output
          .viewport_output
          .values()
          .flat_map(|viewport| &viewport.commands)
          .any(|command| matches!(
            command,
            egui::ViewportCommand::InnerSize(_) | egui::ViewportCommand::OuterPosition(_)
          ))
      );
    }
  }

  #[test]
  fn hidden_setup_leaves_frame_for_viewer_pass() {
    let ctx = egui::Context::default();
    let mut viewer = Viewer {
      viewing: true,
      ..Default::default()
    };
    let window = view::Window::new();
    viewer.set_window(window);
    viewer.update.lock().unwrap().frame = Some(Frame {
      size: [1, 1],
      pixels: vec![255, 0, 0],
    });
    let mut input = egui::RawInput::default();
    input
      .viewports
      .get_mut(&egui::ViewportId::ROOT)
      .unwrap()
      .occluded = Some(true);
    let output = ctx.run_logic(&input, |ctx| viewer.logic(ctx));
    assert!(output.viewport_commands.is_empty());
    assert!(viewer.texture.is_none());
    assert!(viewer.update.lock().unwrap().frame.is_some());

    input.viewport_id = window.id();
    input
      .viewports
      .insert(window.id(), egui::ViewportInfo::default());
    let mut output = ctx.run_ui(input, |ui| viewer.viewer(ui, egui::ViewportClass::Deferred));
    let uploaded = viewer.texture.as_ref().is_some_and(|texture| {
      output
        .textures_delta
        .set
        .iter()
        .any(|(id, _)| *id == texture.id())
    });
    output.textures_delta.clear();
    assert!(uploaded);
    assert_eq!(viewer.texture.as_ref().unwrap().size(), [1, 1]);
    assert!(viewer.update.lock().unwrap().frame.is_none());
  }

  #[test]
  fn ended_capture_returns_to_setup_and_discards_late_frames() {
    let ctx = egui::Context::default();
    // Consume egui’s initial font texture before checking capture output.
    ctx
      .run_ui(egui::RawInput::default(), |_| {})
      .textures_delta
      .clear();
    let mut viewer = Viewer {
      viewing: true,
      ..Default::default()
    };
    let window = view::Window::new();
    viewer.set_window(window);
    let retired = Arc::clone(&viewer.update);
    retired.lock().unwrap().end = Some(End::Finished);
    let output = ctx.run_logic(&egui::RawInput::default(), |ctx| viewer.logic(ctx));
    assert!(!viewer.is_viewing());
    assert!(
      output.viewport_commands[&window.id()].contains(&egui::ViewportCommand::Visible(false))
    );
    assert!(
      output.viewport_commands[&egui::ViewportId::ROOT]
        .contains(&egui::ViewportCommand::Visible(true))
    );
    retired.lock().unwrap().frame = Some(Frame {
      size: [1, 1],
      pixels: vec![255, 0, 0],
    });
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| viewer.poll(ui.ctx()));
    let texture_unchanged = output.textures_delta.set.is_empty();
    output.textures_delta.clear();
    assert!(texture_unchanged);
    assert!(viewer.texture.is_none());
  }
}
