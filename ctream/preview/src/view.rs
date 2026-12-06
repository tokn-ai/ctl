use ctream_client::geometry::{ImageGeometry, Point, Rect, ViewportSpace};
use eframe::egui;
use std::{
  sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicU64, Ordering},
    mpsc::{self, RecvTimeoutError, SyncSender},
  },
  thread,
  time::Duration,
};

pub(super) trait WindowState {
  fn window(&self) -> Window;
  fn set_window(&mut self, window: Window);
  fn is_viewing(&self) -> bool;
  fn logic(&mut self, ctx: &egui::Context);
  fn setup(&mut self, ui: &mut egui::Ui) -> Option<egui::ViewportBuilder>;
  fn viewer_builder(&self, ctx: &egui::Context) -> Option<egui::ViewportBuilder>;
  fn viewer(&mut self, ui: &mut egui::Ui, class: egui::ViewportClass);
}

pub(super) type ViewerState = Arc<Mutex<dyn WindowState + Send>>;

pub(super) fn setup_state(mut state: impl WindowState + Send + 'static) -> ViewerState {
  state.set_window(Window::new());
  Arc::new(Mutex::new(state))
}

#[derive(Default)]
pub(super) struct Viewers {
  active: Vec<ViewerState>,
}

impl Viewers {
  pub(super) fn start(&mut self, state: ViewerState, ctx: &egui::Context) {
    self.active.push(state);
    // The new viewport hides the native panel on its first pass. Stop showing
    // setup immediately so an intervening root pass cannot create another one.
    ctx.data_mut(|data| data.insert_temp(setup_visible_id(), false));
  }

  #[cfg(test)]
  pub(super) fn is_empty(&self) -> bool {
    self.active.is_empty()
  }

  pub(super) fn clear(&mut self) {
    self.active.clear();
  }

  pub(super) fn contains_window(&self, window: Window) -> bool {
    self
      .active
      .iter()
      .any(|state| state.lock().unwrap().window() == window)
  }

  pub(super) fn logic(&mut self, ctx: &egui::Context) {
    for state in &self.active {
      state.lock().unwrap().logic(ctx);
    }
    self.prune(ctx);
  }

  pub(super) fn show(&mut self, ctx: &egui::Context) {
    self.prune(ctx);
    for state in &self.active {
      let (window, builder) = {
        let state = state.lock().unwrap();
        (state.window(), state.viewer_builder(ctx))
      };
      if let Some(builder) = builder {
        // Closing a viewer drops its session even when eframe retains a callback.
        let state = Arc::downgrade(state);
        ctx.show_viewport_deferred(window.id(), builder, move |ui, class| {
          if let Some(state) = state.upgrade() {
            state.lock().unwrap().viewer(ui, class);
          }
        });
      }
    }
  }

  fn prune(&mut self, ctx: &egui::Context) {
    let mut closed = None;
    self.active.retain(|state| {
      let state = state.lock().unwrap();
      let viewing = state.is_viewing();
      if !viewing {
        closed = Some(state.window());
      }
      viewing
    });
    ctx.data_mut(|data| data.insert_temp(viewer_count_id(), self.active.len()));
    if self.active.is_empty()
      && !setup_visible(ctx)
      && let Some(window) = closed
    {
      window.show_setup(ctx);
    }
  }
}

pub(super) struct App {
  create: Box<dyn Fn(&egui::Context) -> ViewerState>,
  setup: Option<ViewerState>,
  viewers: Viewers,
}

impl App {
  pub(super) fn new<V>(create: impl Fn(&egui::Context) -> V + 'static) -> Self
  where
    V: WindowState + Send + 'static,
  {
    Self {
      create: Box::new(move |ctx| setup_state(create(ctx))),
      setup: None,
      viewers: Viewers::default(),
    }
  }

  fn update_ui(&mut self, ui: &mut egui::Ui) {
    let ctx = ui.ctx().clone();
    if self.handle_close(&ctx) {
      self.viewers.show(&ctx);
      return;
    }
    if setup_visible(&ctx) {
      let _ = take_setup_origin(&ctx);
      let setup = self.setup.get_or_insert_with(|| (self.create)(&ctx));
      let started = setup.lock().unwrap().setup(ui).is_some();
      if self.handle_close(&ctx) {
        return;
      }
      if started {
        self
          .viewers
          .start(self.setup.take().expect("started setup"), &ctx);
      }
    }
    self.viewers.show(&ctx);
  }

  fn update_logic(&mut self, ctx: &egui::Context) {
    // The framework runs logic before drawing and can run it on its own.
    if self.handle_close(ctx) {
      return;
    }
    if let Some(setup) = &mut self.setup {
      setup.lock().unwrap().logic(ctx);
    }
    self.viewers.logic(ctx);
  }

  fn handle_close(&mut self, ctx: &egui::Context) -> bool {
    let Some(action) = main_panel_close(ctx, &self.viewers) else {
      return false;
    };
    if action == MainPanelClose::Quit {
      self.setup = None;
      self.viewers.clear();
    }
    true
  }
}

impl eframe::App for App {
  fn logic(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
    self.update_logic(ctx);
  }

  fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
    self.update_ui(ui);
  }
}

#[derive(Clone, Default)]
pub(super) struct Repaint {
  window: Window,
  viewing: Arc<AtomicBool>,
}

impl Repaint {
  pub(super) fn new(window: Window) -> Self {
    Self {
      window,
      viewing: Arc::default(),
    }
  }

  pub(super) fn window(&self) -> Window {
    self.window
  }

  pub(super) fn set_viewing(&self, viewing: bool) {
    self.viewing.store(viewing, Ordering::Relaxed);
  }

  pub(super) fn viewport(&self) -> egui::ViewportId {
    if self.viewing.load(Ordering::Relaxed) {
      self.window.id()
    } else {
      egui::ViewportId::ROOT
    }
  }
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum PendingCapture {
  Idle,
  Frame,
  Ended,
}

impl PendingCapture {
  pub(super) fn new(has_frame: bool, ended: bool) -> Self {
    if ended {
      Self::Ended
    } else if has_frame {
      Self::Frame
    } else {
      Self::Idle
    }
  }
}

/// Keep the capture reader independent of the egui context lock. One pending
/// wake is enough because the current viewport consumes only the latest frame.
pub(super) fn capture_repaint(
  ctx: &egui::Context,
  repaint: Repaint,
  capture: impl Fn() -> PendingCapture + Send + 'static,
) -> SyncSender<()> {
  let (wake, pending) = mpsc::sync_channel(1);
  let ctx = ctx.clone();
  thread::spawn(move || {
    let window = repaint.window();
    let mut retry = false;
    let mut first = true;
    #[cfg(target_os = "macos")]
    let native_redraw_queued = Arc::new(AtomicBool::new(false));
    loop {
      let notified = if retry {
        pending.recv_timeout(Duration::from_millis(250))
      } else {
        pending.recv().map_err(|_| RecvTimeoutError::Disconnected)
      };
      let viewport = repaint.viewport();
      match notified {
        Ok(()) => {
          ctx.request_repaint_of(viewport);
          let capture = capture();
          // Setup can handle startup and capture end even if the viewer is minimized.
          if viewport != egui::ViewportId::ROOT && (first || capture == PendingCapture::Ended) {
            ctx.request_repaint_of(egui::ViewportId::ROOT);
          }
          first = false;
          retry = cfg!(target_os = "macos")
            && viewport == window.id()
            && capture == PendingCapture::Frame;
        }
        Err(RecvTimeoutError::Timeout) => {
          retry = viewport == window.id() && capture() == PendingCapture::Frame;
          #[cfg(target_os = "macos")]
          if retry && !native_redraw_queued.swap(true, Ordering::Relaxed) {
            // A missed native redraw can leave egui coalescing later requests
            // into one already consumed by eframe. Rearm the visible window.
            let queued = Arc::clone(&native_redraw_queued);
            let repaint = repaint.clone();
            dispatch2::DispatchQueue::main().exec_async(move || {
              if repaint.viewport() == window.id() {
                super::macos_chrome::redraw_visible_viewer(window);
              }
              queued.store(false, Ordering::Relaxed);
            });
          }
        }
        Err(RecvTimeoutError::Disconnected) => break,
      }
    }
  });
  wake
}

fn viewport(area: egui::Rect) -> Option<Rect<ViewportSpace>> {
  Rect::new(
    Point::new(f64::from(area.min.x), f64::from(area.min.y)),
    Point::new(f64::from(area.max.x), f64::from(area.max.y)),
  )
}

pub fn fit(area: egui::Rect, size: [u32; 2]) -> Option<ImageGeometry> {
  ImageGeometry::fit(viewport(area)?, size)
}

pub fn fill(area: egui::Rect, size: [u32; 2]) -> Option<ImageGeometry> {
  ImageGeometry::fill(viewport(area)?, size)
}

pub fn rect(rect: Rect<ViewportSpace>) -> egui::Rect {
  egui::Rect::from_min_max(
    egui::pos2(rect.min().x as f32, rect.min().y as f32),
    egui::pos2(rect.max().x as f32, rect.max().y as f32),
  )
}

pub(super) fn upload(
  ctx: &egui::Context,
  texture: &mut Option<egui::TextureHandle>,
  image: egui::ColorImage,
) {
  if let Some(texture) = texture {
    texture.set(image, egui::TextureOptions::LINEAR);
  } else {
    *texture = Some(ctx.load_texture("capture", image, egui::TextureOptions::LINEAR));
  }
}

pub(super) fn paint(
  ui: &mut egui::Ui,
  texture: &egui::TextureHandle,
  area: egui::Rect,
  image: &ImageGeometry,
) -> egui::Rect {
  // Painting alone does not occupy layout space.
  ui.allocate_rect(area, egui::Sense::hover());
  let rect = rect(image.viewport());
  ui.painter().image(
    texture.id(),
    rect,
    egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
    egui::Color32::WHITE,
  );
  rect
}

pub const MIN_WINDOW: egui::Vec2 = egui::vec2(200.0, 140.0);
const PREFERRED_WINDOW: egui::Vec2 = egui::vec2(1100.0, 720.0);
const RESIZE_SETTLE: Duration = Duration::from_millis(120);

#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub(super) struct Window(u64);

impl Window {
  pub(super) fn new() -> Self {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    Self(NEXT.fetch_add(1, Ordering::Relaxed))
  }

  pub(super) fn id(self) -> egui::ViewportId {
    egui::ViewportId::from_hash_of(("ctream_viewer", self.0))
  }

  #[cfg(any(target_os = "macos", test))]
  pub(super) fn controls_id(self) -> egui::ViewportId {
    egui::ViewportId::from_hash_of(("ctream_viewer_controls", self.0))
  }

  pub(super) fn title(self) -> String {
    self.numbered_title(super::chrome::VIEWER_TITLE)
  }

  #[cfg(any(target_os = "macos", test))]
  pub(super) fn controls_title(self) -> String {
    self.numbered_title(super::chrome::CONTROLS_TITLE)
  }

  fn numbered_title(self, title: &str) -> String {
    if self.0 == 0 {
      title.to_owned()
    } else {
      format!("{title} {}", self.0)
    }
  }

  pub(super) fn hide_setup(self, ctx: &egui::Context) {
    hide_main_panel(ctx);
    ctx.send_viewport_cmd_to(self.id(), egui::ViewportCommand::Focus);
  }

  pub(super) fn close_viewer(self, ctx: &egui::Context) {
    ctx.send_viewport_cmd_to(self.id(), egui::ViewportCommand::Visible(false));
    if ctx.data(|data| data.get_temp::<usize>(viewer_count_id()).unwrap_or(0)) <= 1 {
      self.show_setup(ctx);
    } else {
      ctx.request_repaint_of(egui::ViewportId::ROOT);
    }
  }

  pub(super) fn show_setup(self, ctx: &egui::Context) {
    ctx.data_mut(|data| {
      if !data.get_temp(setup_visible_id()).unwrap_or(true) {
        data.insert_temp(setup_origin_id(), self);
      }
      data.insert_temp(setup_visible_id(), true);
    });
    ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Visible(true));
    ctx.send_viewport_cmd_to(
      egui::ViewportId::ROOT,
      egui::ViewportCommand::Minimized(false),
    );
    ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Focus);
    ctx.request_repaint_of(egui::ViewportId::ROOT);
  }
}

#[cfg(test)]
pub(super) fn viewer_id() -> egui::ViewportId {
  Window::default().id()
}

pub(super) fn viewer_builder(
  ctx: &egui::Context,
  window: Window,
  initial: Option<([u32; 2], f32)>,
) -> egui::ViewportBuilder {
  let builder = egui::ViewportBuilder::default()
    .with_title(window.title())
    .with_decorations(false)
    .with_min_inner_size(MIN_WINDOW)
    .with_active(true);
  if let Some((image, sidebar)) = initial {
    let monitor = ctx.input(|input| input.viewport().monitor_size);
    builder.with_inner_size(initial_window(image, sidebar, monitor))
  } else {
    builder
  }
}

fn viewer_count_id() -> egui::Id {
  egui::Id::unique("ctream_viewer_count")
}

fn setup_visible_id() -> egui::Id {
  egui::Id::unique("ctream_main_panel_visible")
}

fn setup_origin_id() -> egui::Id {
  egui::Id::unique("ctream_main_panel_origin")
}

pub(super) fn setup_visible(ctx: &egui::Context) -> bool {
  ctx.data(|data| data.get_temp(setup_visible_id()).unwrap_or(true))
}

pub(super) fn setup_origin(ctx: &egui::Context) -> Option<Window> {
  ctx.data(|data| data.get_temp(setup_origin_id()))
}

pub(super) fn take_setup_origin(ctx: &egui::Context) -> Option<Window> {
  ctx.data_mut(|data| data.remove_temp(setup_origin_id()))
}

fn hide_main_panel(ctx: &egui::Context) {
  ctx.data_mut(|data| data.insert_temp(setup_visible_id(), false));
  ctx.send_viewport_cmd_to(
    egui::ViewportId::ROOT,
    egui::ViewportCommand::Visible(false),
  );
}

#[derive(PartialEq, Eq)]
pub(super) enum MainPanelClose {
  Hide,
  Quit,
}

pub(super) fn main_panel_close(ctx: &egui::Context, viewers: &Viewers) -> Option<MainPanelClose> {
  if quit_requested(ctx) {
    return Some(MainPanelClose::Quit);
  }
  if !ctx.input(|input| input.viewport().close_requested()) {
    return None;
  }
  if !viewers
    .active
    .iter()
    .any(|state| state.lock().unwrap().is_viewing())
  {
    return Some(MainPanelClose::Quit);
  }
  ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::CancelClose);
  hide_main_panel(ctx);
  Some(MainPanelClose::Hide)
}

fn quit_id() -> egui::Id {
  egui::Id::unique("ctream_quit")
}

fn quit_requested(ctx: &egui::Context) -> bool {
  ctx.data(|data| data.get_temp(quit_id()).unwrap_or(false))
}

fn request_quit(ctx: &egui::Context) {
  ctx.data_mut(|data| data.insert_temp(quit_id(), true));
  ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Close);
}

pub(super) fn quit_button(ui: &mut egui::Ui) {
  if ui
    .button("Quit")
    .on_hover_text("Quit ctream and close all viewers")
    .clicked()
  {
    request_quit(ui.ctx());
  }
}

#[cfg(test)]
pub(super) fn run_headless(
  ctx: &egui::Context,
  input: egui::RawInput,
  draw: impl FnMut(&mut egui::Ui),
) -> egui::FullOutput {
  let mut output = ctx.run_ui(input, draw);
  // These tests inspect geometry and viewport commands without a GPU renderer.
  output.textures_delta.clear();
  output
}

fn aspect([width, height]: [u32; 2]) -> Option<f32> {
  (width > 0 && height > 0).then(|| width as f32 / height as f32)
}

fn monitor_limit(monitor: Option<egui::Vec2>) -> egui::Vec2 {
  // Leave space for the taskbar or dock when the monitor size includes it.
  monitor.map_or(egui::Vec2::INFINITY, |size| size * 0.94)
}

fn sized_window(aspect: f32, chrome: egui::Vec2, limit: egui::Vec2, width: f32) -> egui::Vec2 {
  let max = (limit - chrome).max(egui::Vec2::splat(1.0));
  let min = (MIN_WINDOW - chrome).max(egui::Vec2::splat(1.0));
  let max_width = max.x.min(max.y * aspect);
  let min_width = min.x.max(min.y * aspect).min(max_width);
  let width = width.clamp(min_width, max_width);
  egui::vec2(width, width / aspect) + chrome
}

pub fn initial_window(
  source: [u32; 2],
  sidebar_width: f32,
  monitor: Option<egui::Vec2>,
) -> egui::Vec2 {
  let limit = PREFERRED_WINDOW.min(monitor_limit(monitor));
  aspect(source).map_or(limit, |aspect| {
    sized_window(aspect, egui::vec2(sidebar_width, 0.0), limit, f32::INFINITY)
  })
}

#[derive(PartialEq)]
struct Sample {
  video: egui::Vec2,
  chrome: egui::Vec2,
  aspect: f32,
  limit: egui::Vec2,
}

#[derive(Default)]
pub struct AspectResize {
  observed: Option<Sample>,
  matching: Option<egui::Vec2>,
  deadline: f64,
  requested: Option<egui::Vec2>,
}

impl AspectResize {
  pub fn update(&mut self, ctx: &egui::Context, source: [u32; 2], video: egui::Vec2) {
    let Some(aspect) = aspect(source) else { return };
    if video.x <= 0.0 || video.y <= 0.0 {
      return;
    }
    let (now, monitor, constrained) = ctx.input(|input| {
      let viewport = input.viewport();
      let constrained =
        [viewport.fullscreen, viewport.maximized, viewport.minimized].contains(&Some(true));
      (input.time, viewport.monitor_size, constrained)
    });
    if constrained {
      *self = Self::default();
      return;
    }
    let window = ctx.viewport_rect().size();
    let chrome = (window - video).max(egui::Vec2::ZERO);
    let limit = monitor_limit(monitor);
    let sample = Sample {
      video,
      chrome,
      aspect,
      limit,
    };
    if self.observed.as_ref() != Some(&sample) {
      self.observed = Some(sample);
      self.deadline = now + RESIZE_SETTLE.as_secs_f64();
    }

    if (video.y - video.x / aspect).abs() <= 1.0 || (video.x - video.y * aspect).abs() <= 1.0 {
      self.matching = Some(video);
      self.requested = None;
      return;
    }
    if now < self.deadline {
      ctx.request_repaint_after(Duration::from_secs_f64(self.deadline - now));
      return;
    }

    // Preserve the dimension the user changed most. If just the source aspect
    // changed, keep the current width so the viewport does not jump in scale.
    let width = if self.matching.is_some_and(|previous| {
      let change = (video / previous - egui::Vec2::splat(1.0)).abs();
      change.y > change.x
    }) {
      video.y * aspect
    } else {
      video.x
    };
    let desired = sized_window(aspect, chrome, limit, width);
    if self.requested != Some(desired) && (desired - window).abs().max_elem() > 1.0 {
      self.requested = Some(desired);
      ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(desired));
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[derive(Default)]
  struct TestViewer {
    window: Window,
    viewing: bool,
    opened: bool,
  }

  impl WindowState for TestViewer {
    fn window(&self) -> Window {
      self.window
    }

    fn set_window(&mut self, window: Window) {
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
      self.viewing = true;
      self.viewer_builder(ui.ctx())
    }

    fn viewer_builder(&self, ctx: &egui::Context) -> Option<egui::ViewportBuilder> {
      self.viewing.then(|| viewer_builder(ctx, self.window, None))
    }

    fn viewer(&mut self, ui: &mut egui::Ui, _class: egui::ViewportClass) {
      if ui.input(|input| input.viewport().close_requested()) {
        self.viewing = false;
        self.window.close_viewer(ui.ctx());
      } else if !std::mem::replace(&mut self.opened, true) {
        self.window.hide_setup(ui.ctx());
      }
    }
  }

  fn root_close_input() -> egui::RawInput {
    let mut input = egui::RawInput::default();
    input
      .viewports
      .entry(egui::ViewportId::ROOT)
      .or_default()
      .events
      .push(egui::ViewportEvent::Close);
    input
  }

  #[test]
  fn root_close_hides_setup_in_both_logic_and_ui_until_quit() {
    let ctx = egui::Context::default();
    ctx.set_embed_viewports(false);
    let mut app = App::new(|_| TestViewer::default());
    app.setup = Some(setup_state(TestViewer::default()));
    let setup = Arc::downgrade(app.setup.as_ref().unwrap());
    let windows = [(); 2].map(|_| {
      let state = setup_state(TestViewer {
        viewing: true,
        ..Default::default()
      });
      let window = state.lock().unwrap().window();
      app.viewers.start(state, &ctx);
      window
    });
    windows[0].show_setup(&ctx);

    let logic = ctx.run_logic(&root_close_input(), |ctx| app.update_logic(ctx));
    let commands = &logic.viewport_commands[&egui::ViewportId::ROOT];
    assert!(commands.contains(&egui::ViewportCommand::CancelClose));
    assert!(commands.contains(&egui::ViewportCommand::Visible(false)));
    assert!(!setup_visible(&ctx));

    let output = run_headless(&ctx, root_close_input(), |ui| {
      app.update_logic(ui.ctx());
      app.update_ui(ui);
    });
    for window in windows {
      assert!(app.viewers.contains_window(window));
      assert!(output.viewport_output.contains_key(&window.id()));
    }
    assert!(setup.upgrade().is_some());
    assert!(!setup_visible(&ctx));

    let output = run_headless(&ctx, root_close_input(), |ui| {
      request_quit(ui.ctx());
      app.update_logic(ui.ctx());
      app.update_ui(ui);
    });
    let commands = &output.viewport_output[&egui::ViewportId::ROOT].commands;
    assert!(commands.contains(&egui::ViewportCommand::Close));
    assert!(!commands.contains(&egui::ViewportCommand::CancelClose));
    assert!(app.viewers.is_empty());
    assert!(setup.upgrade().is_none());
  }

  #[test]
  fn root_close_exits_when_there_are_no_viewers() {
    let ctx = egui::Context::default();
    let mut app = App::new(|_| TestViewer::default());
    app.setup = Some(setup_state(TestViewer::default()));
    let output = run_headless(&ctx, root_close_input(), |ui| {
      app.update_logic(ui.ctx());
      app.update_ui(ui);
    });
    assert!(app.setup.is_none());
    assert!(
      !output.viewport_output[&egui::ViewportId::ROOT]
        .commands
        .contains(&egui::ViewportCommand::CancelClose)
    );
  }

  #[test]
  fn reopening_setup_starts_a_second_window_without_replacing_the_first() {
    let ctx = egui::Context::default();
    ctx.set_embed_viewports(false);
    let mut app = App::new(|_| TestViewer::default());
    let frame =
      |app: &mut App| run_headless(&ctx, egui::RawInput::default(), |ui| app.update_ui(ui));
    let draw = |output: &egui::FullOutput, viewport_id, closing| {
      let callback = output.viewport_output[&viewport_id]
        .viewport_ui_cb
        .as_ref()
        .unwrap();
      let mut input = egui::RawInput {
        viewport_id,
        ..Default::default()
      };
      let info = input.viewports.entry(viewport_id).or_default();
      info.parent = Some(egui::ViewportId::ROOT);
      if closing {
        info.events.push(egui::ViewportEvent::Close);
      }
      run_headless(&ctx, input, |ui| callback(ui))
    };

    let root = frame(&mut app);
    let first = app.viewers.active[0].lock().unwrap().window();
    assert!(!setup_visible(&ctx));
    draw(&root, first.id(), false);
    assert_eq!(app.viewers.active.len(), 1);
    frame(&mut app);
    assert_eq!(app.viewers.active.len(), 1);

    first.show_setup(&ctx);
    assert!(setup_visible(&ctx));
    assert_eq!(setup_origin(&ctx), Some(first));
    let root = frame(&mut app);
    let second = app.viewers.active[1].lock().unwrap().window();
    assert_ne!(first.id(), second.id());
    assert_ne!(first.controls_id(), second.controls_id());
    assert_ne!(first.title(), second.title());
    assert!(root.viewport_output.contains_key(&first.id()));
    draw(&root, second.id(), false);

    draw(&root, first.id(), true);
    assert!(!setup_visible(&ctx));
    let root = frame(&mut app);
    assert_eq!(app.viewers.active.len(), 1);
    assert_eq!(app.viewers.active[0].lock().unwrap().window(), second);
    draw(&root, second.id(), true);
    assert!(setup_visible(&ctx));
    assert_eq!(setup_origin(&ctx), Some(second));
  }
}
