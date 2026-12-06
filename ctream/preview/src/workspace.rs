use super::{
  SourceOptions, agent_sync, background, view,
  workspace_hosts::{Host, Workspace},
};
#[cfg(not(target_os = "macos"))]
use ctream_client::transport::Local;
use ctream_client::transport::{Channel, ProcessReader, SshCommand, Transport};
use eframe::egui;
use std::{
  collections::HashMap,
  io,
  process::ChildStdin,
  sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc::{self, Receiver, TryRecvError},
  },
  time::Duration,
};

enum Connection {
  #[cfg(not(target_os = "macos"))]
  Local(Local),
  Remote(SshCommand),
}

impl Transport for Connection {
  type Reader = ProcessReader;
  type Writer = ChildStdin;

  fn open(&self, arguments: &[String]) -> io::Result<Channel<Self::Reader, Self::Writer>> {
    match self {
      #[cfg(not(target_os = "macos"))]
      Self::Local(local) => local.open(arguments),
      Self::Remote(remote) => remote.open(arguments),
    }
  }
}

struct Connecting {
  host: Host,
  stage: &'static str,
  progress: Receiver<&'static str>,
  finished: Receiver<io::Result<SshCommand>>,
  cancelled: Arc<AtomicBool>,
}

#[derive(Clone)]
enum SetupHost {
  Local,
  Remote(Host),
}

impl SetupHost {
  fn name(&self) -> &str {
    match self {
      Self::Local => "Local",
      Self::Remote(host) => &host.name,
    }
  }
}

impl Drop for Connecting {
  fn drop(&mut self) {
    self.cancelled.store(true, Ordering::Release);
  }
}

pub(super) struct Preview {
  workspace: Workspace,
  source: SourceOptions,
  hosts: Vec<Host>,
  selected: Option<String>,
  loading: Option<Receiver<io::Result<Vec<Host>>>>,
  host_error: Option<String>,
  connecting: Option<Connecting>,
  connect_error: Option<io::Error>,
  connected: Option<(SetupHost, view::ViewerState)>,
  viewers: view::Viewers,
  viewer_hosts: HashMap<view::Window, SetupHost>,
}

impl Preview {
  pub(super) fn new(source: SourceOptions, ctx: &egui::Context) -> Self {
    let mut app = Self {
      workspace: Workspace::default(),
      source,
      hosts: Vec::new(),
      selected: None,
      loading: None,
      host_error: None,
      connecting: None,
      connect_error: None,
      connected: None,
      viewers: view::Viewers::default(),
      viewer_hosts: HashMap::new(),
    };
    app.refresh(ctx);
    app
  }

  fn refresh(&mut self, ctx: &egui::Context) {
    let workspace = self.workspace.clone();
    self.hosts.clear();
    self.host_error = None;
    self.loading = Some(background(ctx, move || workspace.hosts()));
  }

  fn selected_host(&self) -> Option<&Host> {
    let selected = self.selected.as_deref()?;
    self.hosts.iter().find(|host| host.id == selected)
  }

  fn connect(&mut self, host: Host, ctx: &egui::Context) {
    self.selected = Some(host.id.clone());
    let request_host = host.clone();
    let workspace = self.workspace.clone();
    let cancelled = Arc::new(AtomicBool::new(false));
    let attempt = Arc::clone(&cancelled);
    let (send_progress, progress) = mpsc::channel();
    let repaint = ctx.clone();
    let finished = background(ctx, move || {
      agent_sync::connect(&workspace, &request_host, &attempt, |stage| {
        let _ = send_progress.send(stage);
        repaint.request_repaint_of(egui::ViewportId::ROOT);
      })
    });
    self.connect_error = None;
    self.connecting = Some(Connecting {
      host,
      stage: "Connecting…",
      progress,
      finished,
      cancelled,
    });
  }

  fn open(&mut self, host: SetupHost, connection: Connection, ctx: &egui::Context) {
    let diagnostics = match &host {
      SetupHost::Local => super::stats::Connection::Local,
      SetupHost::Remote(host) => super::stats::Connection::Ssh(host.name.clone()),
    };
    self.connected = Some((
      host,
      view::setup_state(
        self
          .source
          .clone()
          .setup(Arc::new(connection), diagnostics, ctx),
      ),
    ));
  }

  fn open_local(&mut self, ctx: &egui::Context) {
    self.connect_error = None;
    #[cfg(not(target_os = "macos"))]
    self.open(SetupHost::Local, Connection::Local(Local::default()), ctx);
    #[cfg(target_os = "macos")]
    {
      let viewer = view::setup_state(super::macos_local::Viewer::new(ctx));
      self.connected = Some((SetupHost::Local, viewer));
    }
  }

  fn restore_setup(&mut self, ctx: &egui::Context) {
    let Some(window) = view::take_setup_origin(ctx) else {
      return;
    };
    if self.connected.is_some() || self.connecting.is_some() {
      return;
    }
    match self.viewer_hosts.get(&window).cloned() {
      Some(SetupHost::Local) => self.open_local(ctx),
      Some(SetupHost::Remote(host)) => self.connect(host, ctx),
      None => {}
    }
  }

  fn poll(&mut self, ctx: &egui::Context) {
    if let Some(connecting) = &mut self.connecting {
      if let Some(stage) = connecting.progress.try_iter().last() {
        connecting.stage = stage;
      }
      if let Some(result) = completed(&connecting.finished) {
        let done = self.connecting.take().unwrap();
        if done.cancelled.load(Ordering::Acquire) {
          return;
        }
        match result {
          Ok(transport) => {
            self.open(
              SetupHost::Remote(done.host.clone()),
              Connection::Remote(transport),
              ctx,
            );
          }
          Err(error) => self.connect_error = Some(error),
        }
      }
    }
    if let Some(result) = self.loading.as_ref().and_then(completed) {
      self.loading = None;
      match result {
        Ok(hosts) => {
          self.hosts = hosts;
          let retry = self
            .connect_error
            .take()
            .as_ref()
            .is_some_and(agent_sync::is_missing_agent);
          match self.selected_host() {
            Some(host) if retry && self.connected.is_none() => self.connect(host.clone(), ctx),
            Some(_) => {}
            None => self.selected = None,
          }
        }
        Err(error) => self.host_error = Some(error.to_string()),
      }
    }
  }

  fn pick_host(&mut self, ui: &mut egui::Ui) {
    egui::Panel::top("workspace_heading").show(ui, |ui| {
      ui.horizontal(|ui| {
        ui.heading("Workspace hosts");
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
          view::quit_button(ui);
          if ui
            .add_enabled(
              self.loading.is_none() && self.connecting.is_none(),
              egui::Button::new("Refresh"),
            )
            .clicked()
          {
            self.refresh(ui.ctx());
          }
        });
      });
    });
    if self.connecting.is_none() {
      egui::Panel::bottom("workspace_actions").show(ui, |ui| {
        ui.horizontal(|ui| {
          #[cfg(not(target_os = "macos"))]
          if ui.button("Use local agent").clicked() {
            self.open_local(ui.ctx());
          }
          #[cfg(target_os = "macos")]
          if ui.button("Capture a local window").clicked() {
            self.open_local(ui.ctx());
          }
          let selected = self.selected_host().cloned();
          ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
              .add_enabled(
                selected.is_some(),
                egui::Button::new("Connect").min_size(egui::vec2(110.0, 36.0)),
              )
              .on_hover_text("Sync ctream-agent to the selected host and load its sources")
              .clicked()
              && let Some(host) = selected
            {
              self.connect(host, ui.ctx());
            }
          });
        });
      });
    }
    egui::CentralPanel::default_margins().show(ui, |ui| {
      if let Some(connecting) = &self.connecting {
        let stopping = connecting.cancelled.load(Ordering::Acquire);
        ui.horizontal(|ui| {
          ui.spinner();
          ui.label(if stopping {
            "Cancelling…"
          } else {
            connecting.stage
          });
          if ui
            .add_enabled(!stopping, egui::Button::new("Cancel"))
            .clicked()
          {
            connecting.cancelled.store(true, Ordering::Release);
          }
        });
        ui.label(&connecting.host.name);
        return;
      }
      if let Some(error) = &self.host_error {
        ui.colored_label(ui.visuals().error_fg_color, error);
      } else if self.loading.is_some() {
        ui.horizontal(|ui| {
          ui.spinner();
          ui.label("Loading workspace hosts…");
        });
      } else if self.hosts.is_empty() {
        ui.label("No saved hosts. Add one in ctl, then refresh.");
      }
      if self.loading.is_none()
        && let Some(error) = &self.connect_error
      {
        ui.colored_label(ui.visuals().error_fg_color, error.to_string());
      }
      egui::ScrollArea::vertical().show(ui, |ui| {
        for host in &self.hosts {
          let active = self.selected.as_deref() == Some(host.id.as_str());
          if ui
            .selectable_label(active, &host.name)
            .on_hover_text(&host.id)
            .clicked()
            && !active
          {
            self.selected = Some(host.id.clone());
            self.connect_error = None;
          }
        }
      });
    });
  }

  fn show_setup(&mut self, ui: &mut egui::Ui) {
    self.restore_setup(ui.ctx());
    self.poll(ui.ctx());
    if let Some((host, viewer)) = &self.connected {
      let mut change_host = false;
      egui::Panel::top("workspace_connection").show(ui, |ui| {
        ui.horizontal(|ui| {
          ui.strong(host.name());
          change_host = ui.button("Change host").clicked();
        });
      });
      if change_host {
        self.connected = None;
        self.connect_error = None;
        self.refresh(ui.ctx());
        ui.ctx().request_repaint();
      } else {
        let started = viewer.lock().unwrap().setup(ui).is_some();
        if started {
          let (host, viewer) = self.connected.take().expect("started viewer");
          self
            .viewer_hosts
            .insert(viewer.lock().unwrap().window(), host);
          self.viewers.start(viewer, ui.ctx());
        }
      }
    } else {
      self.pick_host(ui);
    }
  }

  fn shutdown(&mut self) {
    if let Some(connecting) = self.connecting.take() {
      connecting.cancelled.store(true, Ordering::Release);
      let _ = connecting.finished.recv_timeout(Duration::from_millis(100));
    }
    self.connected = None;
    self.viewers.clear();
    self.viewer_hosts.clear();
  }

  fn handle_close(&mut self, ctx: &egui::Context) -> bool {
    let Some(action) = view::main_panel_close(ctx, &self.viewers) else {
      return false;
    };
    if action == view::MainPanelClose::Quit {
      self.shutdown();
    }
    true
  }

  fn update_logic(&mut self, ctx: &egui::Context) {
    if self.handle_close(ctx) {
      return;
    }
    if let Some((_, connected)) = &self.connected {
      connected.lock().unwrap().logic(ctx);
    }
    self.viewers.logic(ctx);
  }

  fn update_ui(&mut self, ui: &mut egui::Ui) {
    let ctx = ui.ctx().clone();
    if self.handle_close(&ctx) {
      self.viewers.show(&ctx);
      return;
    }
    if view::setup_visible(&ctx) {
      self.show_setup(ui);
      if self.handle_close(&ctx) {
        return;
      }
    }
    self.viewers.show(&ctx);
    // A last viewer can close during pruning. Keep its route until setup consumes the request.
    let reopening_from = view::setup_origin(&ctx);
    self
      .viewer_hosts
      .retain(|window, _| Some(*window) == reopening_from || self.viewers.contains_window(*window));
  }
}

impl eframe::App for Preview {
  fn logic(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
    self.update_logic(ctx);
  }

  fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
    self.update_ui(ui);
  }
}

fn completed<T>(receiver: &Receiver<io::Result<T>>) -> Option<io::Result<T>> {
  match receiver.try_recv() {
    Ok(result) => Some(result),
    Err(TryRecvError::Empty) => None,
    Err(TryRecvError::Disconnected) => Some(Err(io::Error::other("Request stopped"))),
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use ctl_bundle::ctream::AgentTarget;

  fn test_preview(hosts: Vec<Host>, selected: &str) -> Preview {
    Preview {
      workspace: Workspace::with_ctl(std::path::PathBuf::new()),
      source: SourceOptions {
        target: None,
        windows: false,
        window: None,
        driver: "auto".into(),
        video: ctream_proto::VideoOptions::default(),
      },
      hosts,
      selected: Some(selected.into()),
      loading: None,
      host_error: None,
      connecting: None,
      connect_error: None,
      connected: None,
      viewer_hosts: Default::default(),
      viewers: view::Viewers::default(),
    }
  }

  fn host(id: &str) -> Host {
    Host {
      id: id.into(),
      name: "Display host".into(),
    }
  }

  #[test]
  fn hidden_setup_reconnects_to_the_requesting_viewers_host() {
    for reopen in [view::Window::show_setup, view::Window::close_viewer] {
      let ctx = egui::Context::default();
      let first = view::Window::new();
      let second = view::Window::new();
      let mut preview = test_preview(vec![host("first"), host("second")], "second");
      preview
        .viewer_hosts
        .insert(first, SetupHost::Remote(host("first")));
      preview
        .viewer_hosts
        .insert(second, SetupHost::Remote(host("second")));

      first.hide_setup(&ctx);
      assert!(!view::setup_visible(&ctx));
      reopen(first, &ctx);
      assert!(view::setup_visible(&ctx));
      preview.restore_setup(&ctx);

      assert_eq!(preview.selected.as_deref(), Some("first"));
      let connection = preview.connecting.as_ref().unwrap();
      assert_eq!(connection.host.id, "first");
      let attempt = connection.cancelled.clone();
      preview.restore_setup(&ctx);
      assert!(Arc::ptr_eq(
        &attempt,
        &preview.connecting.as_ref().unwrap().cancelled,
      ));
    }
  }

  #[derive(Default)]
  struct SetupFixture {
    window: view::Window,
    viewing: bool,
  }

  impl view::WindowState for SetupFixture {
    fn window(&self) -> view::Window {
      self.window
    }

    fn set_window(&mut self, window: view::Window) {
      self.window = window;
    }

    fn is_viewing(&self) -> bool {
      self.viewing
    }

    fn logic(&mut self, ctx: &egui::Context) {
      if ctx.input(|input| input.viewport().close_requested()) {
        self.viewing = false;
      }
    }

    fn setup(&mut self, ui: &mut egui::Ui) -> Option<egui::ViewportBuilder> {
      view::quit_button(ui);
      None
    }

    fn viewer_builder(&self, ctx: &egui::Context) -> Option<egui::ViewportBuilder> {
      self
        .viewing
        .then(|| view::viewer_builder(ctx, self.window, None))
    }

    fn viewer(&mut self, _: &mut egui::Ui, _: egui::ViewportClass) {}
  }

  #[test]
  fn closing_workspace_setup_hides_it_and_quit_drops_all_viewers() {
    for connected in [false, true] {
      let ctx = egui::Context::default();
      ctx.set_embed_viewports(false);
      let mut preview = test_preview(vec![host("first")], "first");
      if connected {
        preview.connected = Some((
          SetupHost::Remote(host("first")),
          view::setup_state(SetupFixture::default()),
        ));
      }
      let windows: [_; 2] = std::array::from_fn(|_| {
        let viewer = view::setup_state(SetupFixture {
          viewing: true,
          ..Default::default()
        });
        let window = viewer.lock().unwrap().window();
        preview
          .viewer_hosts
          .insert(window, SetupHost::Remote(host("first")));
        preview.viewers.start(viewer, &ctx);
        window
      });
      // Open the fixture panel without a recorded host when testing the chooser.
      view::Window::default().show_setup(&ctx);

      let draw = |preview: &mut Preview, events, close| {
        let mut input = egui::RawInput {
          screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(800.0, 600.0),
          )),
          events,
          ..Default::default()
        };
        if close {
          input
            .viewports
            .get_mut(&egui::ViewportId::ROOT)
            .unwrap()
            .events
            .push(egui::ViewportEvent::Close);
        }
        view::run_headless(&ctx, input, |ui| {
          preview.update_logic(ui.ctx());
          preview.update_ui(ui);
        })
      };
      draw(&mut preview, Vec::new(), false);
      let closed = draw(&mut preview, Vec::new(), true);
      let commands = &closed.viewport_output[&egui::ViewportId::ROOT].commands;
      assert!(commands.contains(&egui::ViewportCommand::CancelClose));
      assert!(commands.contains(&egui::ViewportCommand::Visible(false)));
      assert!(!view::setup_visible(&ctx));
      for window in windows {
        assert!(preview.viewers.contains_window(window));
        assert!(preview.viewer_hosts.contains_key(&window));
        assert!(closed.viewport_output.contains_key(&window.id()));
      }
      assert_eq!(preview.connected.is_some(), connected);

      view::Window::default().show_setup(&ctx);
      let opened = draw(&mut preview, Vec::new(), false);
      let quit = opened
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
          egui::epaint::Shape::Text(text) if text.galley.text() == "Quit" => {
            Some(text.pos + text.galley.rect.center().to_vec2())
          }
          _ => None,
        })
        .expect("Quit button");
      draw(&mut preview, vec![egui::Event::PointerMoved(quit)], false);
      let button = |pressed| egui::Event::PointerButton {
        pos: quit,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
      };
      draw(&mut preview, vec![button(true)], false);
      let quit = draw(&mut preview, vec![button(false)], false);
      let commands = &quit.viewport_output[&egui::ViewportId::ROOT].commands;
      assert!(commands.contains(&egui::ViewportCommand::Close));
      assert!(!commands.contains(&egui::ViewportCommand::CancelClose));
      assert!(preview.connected.is_none());
      assert!(preview.viewers.is_empty());
      assert!(preview.viewer_hosts.is_empty());
    }
  }

  #[test]
  fn reopening_preserves_an_already_visible_chooser_or_connected_setup() {
    let ctx = egui::Context::default();
    let first = view::Window::new();
    let mut preview = test_preview(vec![host("first"), host("second")], "second");
    preview
      .viewer_hosts
      .insert(first, SetupHost::Remote(host("first")));

    assert!(view::setup_visible(&ctx));
    first.show_setup(&ctx);
    preview.restore_setup(&ctx);
    assert_eq!(preview.selected.as_deref(), Some("second"));
    assert!(preview.connecting.is_none());

    let setup = view::setup_state(SetupFixture::default());
    preview.connected = Some((SetupHost::Remote(host("second")), setup.clone()));
    first.hide_setup(&ctx);
    first.show_setup(&ctx);
    preview.restore_setup(&ctx);
    assert!(preview.connecting.is_none());
    let (SetupHost::Remote(connected), state) = preview.connected.as_ref().unwrap() else {
      panic!("expected the connected setup to stay on its saved host");
    };
    assert_eq!(connected.id, "second");
    assert!(Arc::ptr_eq(state, &setup));
  }

  #[test]
  fn refresh_retries_a_missing_agent_for_the_reloaded_host() {
    let ctx = egui::Context::default();
    let missing_agent = || Some(agent_sync::missing_agent_error(AgentTarget::LinuxX64));
    for (connect_error, host_id, retry) in [
      (missing_agent(), "selected-id", true),
      (missing_agent(), "other-id", false),
      (
        Some(io::Error::from(io::ErrorKind::NotFound)),
        "selected-id",
        false,
      ),
      (None, "selected-id", false),
    ] {
      let mut preview = test_preview(
        vec![Host {
          id: "selected-id".into(),
          name: "Old name".into(),
        }],
        "selected-id",
      );
      preview.connect_error = connect_error;
      preview.refresh(&ctx);
      let (send, result) = mpsc::channel();
      send
        .send(Ok(vec![Host {
          id: host_id.into(),
          name: "Refreshed host".into(),
        }]))
        .unwrap();
      preview.loading = Some(result);
      preview.poll(&ctx);

      assert_eq!(
        preview
          .connecting
          .as_ref()
          .map(|connection| connection.host.name.as_str()),
        retry.then_some("Refreshed host")
      );
      assert_eq!(
        preview.selected.as_deref(),
        (host_id == "selected-id").then_some("selected-id")
      );
    }
  }
}
