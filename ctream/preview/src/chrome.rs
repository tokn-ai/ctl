#[cfg(test)]
use super::view;
use super::view::Window;
#[cfg(target_os = "macos")]
use dispatch2::MainThreadBound;
use eframe::egui::{self, Align, Pos2, Rect, ViewportCommand};
#[cfg(target_os = "macos")]
use objc2::MainThreadMarker;
#[cfg(target_os = "macos")]
use std::time::Duration;

pub(super) const REVEAL_HEIGHT: f32 = 8.0;
pub(super) const BAR_HEIGHT: f32 = 34.0;
pub(super) const BUTTON_WIDTH: f32 = 40.0;
const MIN_DRAG_WIDTH: f32 = 28.0;
pub(super) const VIEWER_TITLE: &str = "ctream viewer";
#[cfg(any(target_os = "macos", test))]
pub(super) const CONTROLS_TITLE: &str = "ctream viewer controls";
#[cfg(any(target_os = "linux", windows))]
pub(super) const RESIZE_GRIP: f32 = 14.0;

#[derive(Clone, Copy)]
pub(super) struct Status<'a> {
  pub text: &'a str,
  pub error: bool,
  pub driver: Option<&'a str>,
  pub debug: Option<bool>,
  pub audio: Option<bool>,
  pub turn: Option<bool>,
  pub logs: bool,
}

#[derive(Clone, Copy)]
struct ButtonWidths {
  window: f32,
  debug: f32,
  separator: f32,
  session: f32,
  main_panel: f32,
  compact: bool,
}

impl ButtonWidths {
  const REGULAR: Self = Self {
    window: BUTTON_WIDTH,
    debug: BUTTON_WIDTH,
    separator: 12.0,
    session: BUTTON_WIDTH,
    main_panel: 28.0,
    compact: false,
  };

  const COMPACT: Self = Self {
    window: 19.0,
    debug: 20.0,
    separator: 3.0,
    session: 26.0,
    main_panel: 20.0,
    compact: true,
  };

  fn for_width(status: Status<'_>, width: f32) -> Self {
    if width >= Self::REGULAR.total(status) + MIN_DRAG_WIDTH {
      Self::REGULAR
    } else {
      Self::COMPACT
    }
  }

  fn total(self, status: Status<'_>) -> f32 {
    let session_buttons = 1 + u8::from(status.audio.is_some()) + u8::from(status.turn.is_some());
    3.0 * self.window
      + self.main_panel
      + f32::from(session_buttons) * self.session
      + status.debug.map_or(0.0, |_| self.debug + self.separator)
  }
}

pub(super) struct Frame {
  pub pointer_regions: [Rect; 2],
  pub close: bool,
  pub toggle_debug: bool,
  pub toggle_audio: bool,
  pub toggle_turn: bool,
  pub toggle_logs: bool,
}

impl Frame {
  fn new(toolbar: Rect, resize: Rect) -> Self {
    Self {
      pointer_regions: [toolbar, resize],
      close: false,
      toggle_debug: false,
      toggle_audio: false,
      toggle_turn: false,
      toggle_logs: false,
    }
  }

  fn apply(mut self, ctx: &egui::Context, window: Window, action: Option<Action>) -> Self {
    self.close = action.is_some_and(|action| action.apply(ctx, window));
    self.toggle_turn = matches!(action, Some(Action::ToggleTurn));
    self.toggle_debug = matches!(action, Some(Action::ToggleDebug));
    self.toggle_audio = matches!(action, Some(Action::ToggleAudio));
    self.toggle_logs = matches!(action, Some(Action::ToggleLogs));
    self
  }
}

#[derive(Default)]
pub(super) struct Chrome {
  window: Window,
  overlay_shown: bool,
  #[cfg(target_os = "macos")]
  attached: Option<MainThreadBound<super::macos_chrome::AttachedPanel>>,
  #[cfg(test)]
  pub test_attached_hover: Option<bool>,
  #[cfg(test)]
  pub test_attached_overlap: Option<Rect>,
}

impl Chrome {
  pub fn new(window: Window) -> Self {
    Self {
      window,
      ..Self::default()
    }
  }

  pub fn show(&mut self, ui: &mut egui::Ui, status: Status<'_>) -> Frame {
    let ctx = ui.ctx().clone();
    let window = ctx.content_rect();
    #[cfg(test)]
    if let Some(hovered) = self.test_attached_hover {
      let action = hovered
        .then(|| show_controls(&ctx, self.window, status, true, window.width(), true).action)
        .flatten();
      let overlap = if hovered {
        self
          .test_attached_overlap
          .unwrap_or(Rect::NOTHING)
          .intersect(window)
      } else {
        Rect::NOTHING
      };
      return Frame::new(overlap, Rect::NOTHING).apply(&ctx, self.window, action);
    }
    let (hovered, pointer_down, released) = ctx.input(|input| {
      (
        input.pointer.hover_pos(),
        input.pointer.any_down(),
        input.pointer.any_released(),
      )
    });
    // Keep the same hit regions until release, including input batches that
    // contain both a press and its release.
    let gesture_active = pointer_down || released;
    if released {
      ctx.request_repaint();
    }
    #[cfg(target_os = "macos")]
    {
      if !self.overlay_shown
        && let Some(frame) = self.show_macos(&ctx, status, hovered, gesture_active)
      {
        return frame;
      }
      self.attached.take();
    }
    let reveal = Rect::from_min_size(window.min, egui::vec2(window.width(), REVEAL_HEIGHT));
    let bar = Rect::from_min_size(window.min, egui::vec2(window.width(), BAR_HEIGHT));
    if !gesture_active {
      let hover_zone = if self.overlay_shown { bar } else { reveal };
      self.overlay_shown = hovered.is_some_and(|pos| hover_zone.contains(pos));
    }
    let resize = resize_grip(&ctx, window, hovered);
    if !self.overlay_shown {
      return Frame::new(Rect::NOTHING, resize);
    }
    let bar = bar.intersect(window);
    let widths = ButtonWidths::for_width(status, bar.width());
    let action = egui::Area::new(egui::Id::unique(("ctream_title_overlay", self.window.id())))
      .order(egui::Order::Foreground)
      .fixed_pos(bar.min)
      .default_size(bar.size())
      .constrain(false)
      .fade_in(false)
      .show(&ctx, |ui| {
        title_bar(ui, bar, status, widths, maximized(&ctx), true)
      })
      .inner;
    Frame::new(bar, resize).apply(&ctx, self.window, action)
  }

  pub fn dismiss(&mut self) {
    self.overlay_shown = false;
    #[cfg(target_os = "macos")]
    self.attached.take();
  }

  #[cfg(target_os = "macos")]
  fn show_macos(
    &mut self,
    ctx: &egui::Context,
    status: Status<'_>,
    hovered: Option<Pos2>,
    gesture_active: bool,
  ) -> Option<Frame> {
    let main = MainThreadMarker::new()?;
    let viewer = super::macos_chrome::viewer(self.window)?;
    let zoom = ctx.zoom_factor();
    let height = BAR_HEIGHT * zoom;
    let reveal = REVEAL_HEIGHT * zoom;
    let min_width = (ButtonWidths::COMPACT.total(status) + MIN_DRAG_WIDTH) * zoom;
    let button_width = |window_width: f64| {
      f64::from(ButtonWidths::for_width(status, window_width as f32 / zoom).total(status) * zoom)
    };
    if !viewer.active() {
      self.dismiss();
      return Some(Frame::new(Rect::NOTHING, Rect::NOTHING));
    }
    let opening = self.attached.is_none();
    let width = if let Some(panel) = &self.attached {
      let panel = panel.get(main);
      panel.sync_drag(maximized(ctx), button_width);
      if !panel.dragging() && !gesture_active {
        if !panel.hovering(reveal) {
          self.dismiss();
          return Some(Frame::new(Rect::NOTHING, Rect::NOTHING));
        }
        if !panel.place(height, min_width) {
          return None;
        }
      }
      panel.width()
    } else {
      if gesture_active || hovered.is_none() {
        return Some(Frame::new(Rect::NOTHING, Rect::NOTHING));
      }
      let width = viewer.panel_width(height, min_width)?;
      if !viewer.reveal_hovering(height, min_width, reveal) {
        return Some(Frame::new(Rect::NOTHING, Rect::NOTHING));
      }
      width
    };

    let controls = show_controls(
      ctx,
      self.window,
      status,
      false,
      width as f32 / zoom,
      opening,
    );
    if opening {
      let panel = viewer.attach_controls(height, min_width, ctx)?;
      self.attached = Some(MainThreadBound::new(panel, main));
    }
    let panel = self.attached.as_mut()?.get_mut(main);
    panel.sync_drag(maximized(ctx), button_width);
    panel.set_drag_limit(f64::from(controls.drag_limit) * f64::from(zoom));
    let action = controls.action;
    let frame = Frame::new(panel.overlay_rect(ctx.content_rect()), Rect::NOTHING).apply(
      ctx,
      self.window,
      action,
    );
    if matches!(action, Some(Action::ShowMainPanel)) {
      panel.skip_focus_restore();
      self.dismiss();
    } else if frame.close || matches!(action, Some(Action::Minimize)) {
      self.dismiss();
    } else {
      if action.is_some() {
        panel.restore_focus();
      }
      // Leaving both native windows may produce no further pointer events.
      ctx.request_repaint_after(Duration::from_millis(33));
    }
    Some(frame)
  }
}

fn primary_press_in(ctx: &egui::Context, bounds: Rect) -> bool {
  ctx.current_pass_index() == 0
    && ctx.input(|input| {
      input.raw.events.iter().any(|event| {
        matches!(
          event,
          egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: true,
            ..
          } if bounds.contains(*pos)
        )
      })
    })
}

#[derive(Clone, Copy)]
enum Action {
  Drag,
  Minimize,
  Maximize(bool),
  ShowMainPanel,
  ToggleDebug,
  ToggleAudio,
  ToggleTurn,
  ToggleLogs,
  Close,
}

impl Action {
  fn apply(self, ctx: &egui::Context, window: Window) -> bool {
    let command = match self {
      Self::Drag => ViewportCommand::StartDrag,
      Self::Minimize => ViewportCommand::Minimized(true),
      Self::Maximize(maximized) => ViewportCommand::Maximized(maximized),
      Self::ShowMainPanel => {
        window.show_setup(ctx);
        return false;
      }
      Self::ToggleAudio | Self::ToggleDebug | Self::ToggleTurn | Self::ToggleLogs => return false,
      Self::Close => return true,
    };
    ctx.send_viewport_cmd(command);
    false
  }
}

fn maximized(ctx: &egui::Context) -> bool {
  ctx.input(|input| input.viewport().maximized == Some(true))
}

#[cfg(any(target_os = "macos", test))]
#[derive(Default)]
struct ControlsFrame {
  action: Option<Action>,
  #[cfg(target_os = "macos")]
  drag_limit: f32,
}

#[cfg(any(target_os = "macos", test))]
fn show_controls(
  ctx: &egui::Context,
  window: Window,
  status: Status<'_>,
  draggable: bool,
  width: f32,
  opening: bool,
) -> ControlsFrame {
  let maximized = maximized(ctx);
  let mut builder = egui::ViewportBuilder::default()
    .with_title(window.controls_title())
    .with_decorations(false)
    .with_resizable(false)
    .with_active(false)
    .with_visible(false);
  // AppKit owns placement and size once the panel is attached.
  if opening {
    builder = builder
      .with_clamp_size_to_monitor_size(false)
      .with_inner_size([width, BAR_HEIGHT]);
  }
  ctx.show_viewport_immediate(window.controls_id(), builder, |panel, class| {
    if class == egui::ViewportClass::EmbeddedWindow {
      return ControlsFrame::default();
    }
    if panel.input(|input| input.viewport().close_requested()) {
      return ControlsFrame {
        action: Some(Action::Close),
        #[cfg(target_os = "macos")]
        drag_limit: 0.0,
      };
    }
    let mut bounds = panel.ctx().content_rect();
    let window_left = panel.ctx().viewport_rect().left();
    // AppKit changes the panel synchronously. The child viewport's next
    // layout may still reflect its previous width during a drag.
    bounds.max.x = bounds.max.x.min(window_left + width);
    if bounds.width() < ButtonWidths::COMPACT.total(status) {
      return ControlsFrame::default();
    }
    let widths = ButtonWidths::for_width(status, bounds.width());
    ControlsFrame {
      action: title_bar(panel, bounds, status, widths, maximized, draggable),
      // Use the rendered button edge for native mouse events as well.
      #[cfg(target_os = "macos")]
      drag_limit: bounds.right() - widths.total(status) - window_left,
    }
  })
}

fn title_bar(
  ui: &mut egui::Ui,
  bounds: Rect,
  status: Status<'_>,
  widths: ButtonWidths,
  maximized: bool,
  draggable: bool,
) -> Option<Action> {
  let buttons_left = bounds.right() - widths.total(status);
  let title = Rect::from_min_max(
    bounds.min,
    egui::pos2(buttons_left.max(bounds.left()), bounds.bottom()),
  );
  let dragging = draggable && title.is_positive() && primary_press_in(ui.ctx(), title);
  ui.set_min_size(bounds.size());
  ui.set_clip_rect(bounds.intersect(ui.clip_rect()));
  if widths.compact {
    ui.spacing_mut().button_padding.x = 1.0;
  }
  ui.painter()
    .rect_filled(bounds, 0.0, ui.visuals().panel_fill);
  ui.painter().hline(
    bounds.x_range(),
    bounds.bottom(),
    ui.visuals().widgets.noninteractive.bg_stroke,
  );
  if title.width() > 20.0 {
    ui.scope_builder(
      egui::UiBuilder::new()
        .max_rect(title.shrink2(egui::vec2(10.0, 0.0)))
        .layout(egui::Layout::left_to_right(Align::Center)),
      |ui| show_status(ui, status),
    );
  }
  if control(ui, bounds, widths, 2, "−", "Minimize") {
    return Some(Action::Minimize);
  }
  let (icon, label) = if maximized {
    ("▣", "Restore")
  } else {
    ("□", "Maximize")
  };
  if control(ui, bounds, widths, 1, icon, label) {
    return Some(Action::Maximize(!maximized));
  }
  if control(ui, bounds, widths, 0, "×", "Close viewer") {
    return Some(Action::Close);
  }
  let mut right = bounds.right() - 3.0 * widths.window;
  if let Some(enabled) = status.debug {
    if debug_button(ui, bounds, right, widths, enabled) {
      return Some(Action::ToggleDebug);
    }
    right -= widths.debug + widths.separator;
  }

  if session_button(
    ui,
    button_slot(bounds, right, widths.session),
    SessionIcon::Logs,
    status.logs,
  ) {
    return Some(Action::ToggleLogs);
  }
  right -= widths.session;

  if let Some(enabled) = status.audio {
    if session_button(
      ui,
      button_slot(bounds, right, widths.session),
      SessionIcon::Audio,
      enabled,
    ) {
      return Some(Action::ToggleAudio);
    }
    right -= widths.session;
  }

  if let Some(owned) = status.turn {
    if session_button(
      ui,
      button_slot(bounds, right, widths.session),
      SessionIcon::Turn,
      owned,
    ) {
      return Some(Action::ToggleTurn);
    }
    right -= widths.session;
  }

  if main_panel_button(ui, button_slot(bounds, right, widths.main_panel)) {
    return Some(Action::ShowMainPanel);
  }
  dragging.then_some(Action::Drag)
}

#[derive(Clone, Copy)]
enum SessionIcon {
  Logs,
  Audio,
  Turn,
}

fn session_button(ui: &mut egui::Ui, bounds: Rect, icon: SessionIcon, selected: bool) -> bool {
  let (id, label) = match icon {
    SessionIcon::Logs => ("logs", "Logs"),
    SessionIcon::Audio => ("audio", "Audio"),
    SessionIcon::Turn => (
      "turn",
      if selected {
        "Release turn"
      } else {
        "Take turn"
      },
    ),
  };
  let button =
    toolbar_button(ui, bounds, id, egui::Button::new("").selected(selected)).on_hover_text(label);
  button.widget_info(|| {
    egui::WidgetInfo::selected(egui::Role::Button, ui.is_enabled(), selected, label)
  });
  let color = ui
    .style()
    .interact_selectable(&button, selected)
    .fg_stroke
    .color;
  icon.paint(
    ui.painter(),
    button.rect.center(),
    egui::Stroke::new(1.3, color),
  );
  if button.clicked() {
    button.surrender_focus();
  }
  button.clicked()
}

impl SessionIcon {
  fn paint(self, painter: &egui::Painter, center: Pos2, stroke: egui::Stroke) {
    let origin = center - egui::vec2(8.0, 8.0);
    let point = |(x, y)| origin + egui::vec2(x, y);
    let segment = |a, b| painter.line_segment([point(a), point(b)], stroke);
    let path = |points: &[(f32, f32)]| {
      painter.line(points.iter().copied().map(point).collect(), stroke);
    };
    match self {
      Self::Logs => {
        painter.rect_stroke(
          Rect::from_min_max(point((2.0, 1.0)), point((14.0, 15.0))),
          2.0,
          stroke,
          egui::StrokeKind::Inside,
        );
        for y in [5.0, 8.0, 11.0] {
          segment((5.0, y), (11.0, y));
        }
      }
      Self::Audio => {
        path(&[
          (1.0, 6.0),
          (4.0, 6.0),
          (8.0, 2.5),
          (8.0, 13.5),
          (4.0, 10.0),
          (1.0, 10.0),
          (1.0, 6.0),
        ]);
        path(&[(10.5, 5.5), (11.5, 7.0), (11.5, 9.0), (10.5, 10.5)]);
        path(&[
          (13.0, 3.5),
          (14.5, 5.5),
          (15.0, 8.0),
          (14.5, 10.5),
          (13.0, 12.5),
        ]);
      }
      Self::Turn => {
        path(&[
          (5.5, 14.5),
          (2.0, 9.5),
          (2.5, 8.3),
          (3.5, 8.3),
          (5.5, 10.0),
          (5.5, 2.5),
          (6.0, 1.5),
          (7.0, 1.5),
          (7.5, 2.5),
          (7.5, 7.0),
          (8.0, 4.5),
          (9.0, 4.5),
          (9.5, 5.5),
          (9.5, 7.5),
          (10.0, 5.5),
          (11.0, 5.5),
          (11.5, 6.5),
          (11.5, 8.0),
          (12.0, 7.0),
          (13.0, 7.0),
          (13.5, 8.0),
          (13.5, 11.0),
          (12.0, 14.5),
          (5.5, 14.5),
        ]);
      }
    }
  }
}

fn main_panel_button(ui: &mut egui::Ui, bounds: Rect) -> bool {
  const LABEL: &str = "Show main panel";
  let button = toolbar_button(ui, bounds, LABEL, egui::Button::new("")).on_hover_text(LABEL);
  button.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), LABEL));

  let icon = Rect::from_center_size(button.rect.center(), egui::vec2(15.0, 13.0));
  let ink = ui.style().interact(&button).fg_stroke.color;
  let stroke = egui::Stroke::new(1.0, ink);
  ui.painter()
    .rect_stroke(icon, 2.0, stroke, egui::StrokeKind::Inside);
  ui.painter().hline(icon.x_range(), icon.top() + 4.0, stroke);
  ui.painter()
    .vline(icon.left() + 5.0, icon.top() + 4.0..=icon.bottom(), stroke);

  if button.clicked() {
    button.surrender_focus();
  }
  button.clicked()
}

fn debug_button(
  ui: &mut egui::Ui,
  bounds: Rect,
  right: f32,
  widths: ButtonWidths,
  enabled: bool,
) -> bool {
  ui.painter().vline(
    right - widths.separator * 0.5,
    bounds.top() + 8.0..=bounds.bottom() - 8.0,
    ui.visuals().widgets.noninteractive.bg_stroke,
  );
  let debug = toolbar_button(
    ui,
    button_slot(bounds, right - widths.separator, widths.debug),
    "Debug overlay",
    egui::Button::new("").selected(enabled),
  )
  .on_hover_text(if enabled {
    "Hide debug overlay"
  } else {
    "Show debug overlay"
  });
  debug.widget_info(|| {
    egui::WidgetInfo::selected(
      egui::Role::Button,
      ui.is_enabled(),
      enabled,
      "Debug overlay",
    )
  });

  // Draw a diagnostics chart without depending on an icon font or glyph fallback.
  let icon = Rect::from_center_size(debug.rect.center(), egui::vec2(16.0, 16.0));
  let color = ui
    .style()
    .interact_selectable(&debug, enabled)
    .fg_stroke
    .color;
  for (x, height) in [(2.0, 5.0), (6.0, 11.0), (10.0, 8.0)] {
    let bar = Rect::from_min_size(
      egui::pos2(icon.left() + x, icon.bottom() - 3.0 - height),
      egui::vec2(2.5, height),
    );
    ui.painter().rect_filled(bar, 0.5, color);
  }
  ui.painter().line_segment(
    [
      icon.left_bottom() + egui::vec2(1.0, -1.0),
      icon.right_bottom() - egui::vec2(1.0, 1.0),
    ],
    egui::Stroke::new(1.0, color),
  );
  if debug.clicked() {
    debug.surrender_focus();
    return true;
  }
  false
}

fn show_status(ui: &mut egui::Ui, status: Status<'_>) {
  ui.add(egui::Label::new(egui::RichText::new(VIEWER_TITLE).strong()).truncate());
  let mut text = egui::RichText::new(status.text).small();
  if status.error {
    text = text.color(ui.visuals().error_fg_color);
  } else {
    text = text.weak();
  }
  ui.add(egui::Label::new(text).truncate())
    .on_hover_text(status.text);
  if let Some(driver) = status.driver {
    ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
      ui.add(egui::Label::new(egui::RichText::new(driver).small()).truncate())
        .on_hover_text(driver);
    });
  }
}

fn button_slot(bounds: Rect, right: f32, width: f32) -> Rect {
  Rect::from_min_size(
    egui::pos2(right - width, bounds.top()),
    egui::vec2(width, BAR_HEIGHT),
  )
  .shrink2(egui::vec2(2.0, 3.0))
}

fn toolbar_button(
  ui: &mut egui::Ui,
  bounds: Rect,
  id: &str,
  button: egui::Button<'_>,
) -> egui::Response {
  ui.scope_builder(
    egui::UiBuilder::new()
      .id_salt(("ctream_toolbar_button", id))
      .max_rect(bounds)
      .layout(egui::Layout::centered_and_justified(
        egui::Direction::TopDown,
      )),
    |ui| ui.add(button),
  )
  .inner
}

fn control(
  ui: &mut egui::Ui,
  bounds: Rect,
  widths: ButtonWidths,
  index: u8,
  icon: &str,
  label: &str,
) -> bool {
  let right = bounds.right() - f32::from(index) * widths.window;
  let font_size = if widths.compact { 14.0 } else { 17.0 };
  toolbar_button(
    ui,
    button_slot(bounds, right, widths.window),
    label,
    egui::Button::new(egui::RichText::new(icon).size(font_size)),
  )
  .on_hover_text(label)
  .clicked()
}

#[cfg(any(target_os = "linux", windows))]
fn resize_grip(ctx: &egui::Context, window: Rect, hovered: Option<Pos2>) -> Rect {
  let fixed = ctx.input(|input| {
    let viewport = input.viewport();
    viewport.maximized == Some(true) || viewport.fullscreen == Some(true)
  });
  if fixed {
    return Rect::NOTHING;
  }
  let grip = Rect::from_min_max(window.max - egui::Vec2::splat(RESIZE_GRIP), window.max);
  if hovered.is_some_and(|pos| grip.contains(pos)) {
    ctx.set_cursor_icon(egui::CursorIcon::ResizeNwSe);
    let painter = ctx.layer_painter(egui::LayerId::new(
      egui::Order::Foreground,
      egui::Id::unique("ctream_resize_grip"),
    ));
    painter.rect_filled(grip, 0.0, ctx.global_style().visuals.panel_fill);
    for inset in [6.0, 10.0] {
      let corner = grip.max - egui::Vec2::splat(3.0);
      painter.line_segment(
        [
          corner - egui::vec2(inset, 0.0),
          corner - egui::vec2(0.0, inset),
        ],
        egui::Stroke::new(1.0_f32, ctx.global_style().visuals.text_color()),
      );
    }
  }
  if primary_press_in(ctx, grip) {
    ctx.send_viewport_cmd(ViewportCommand::BeginResize(
      egui::ResizeDirection::SouthEast,
    ));
  }
  grip
}

#[cfg(not(any(target_os = "linux", windows)))]
fn resize_grip(_ctx: &egui::Context, _window: Rect, _hovered: Option<Pos2>) -> Rect {
  // AppKit exposes native resize edges on resizable borderless windows.
  Rect::NOTHING
}

#[cfg(test)]
mod tests {
  use super::*;

  fn primary_button(pos: Pos2, pressed: bool) -> egui::Event {
    egui::Event::PointerButton {
      pos,
      button: egui::PointerButton::Primary,
      pressed,
      modifiers: egui::Modifiers::NONE,
    }
  }

  #[test]
  fn narrow_and_regular_toolbars_keep_accessible_session_icons() {
    for (width, selected, turn_label) in [
      (view::MIN_WINDOW.x, false, "Take turn"),
      (480.0, false, "Take turn"),
      (480.0, true, "Release turn"),
    ] {
      let ctx = egui::Context::default();
      let bounds = Rect::from_min_size(Pos2::ZERO, egui::vec2(width, BAR_HEIGHT));
      let status = Status {
        text: "Connected",
        error: false,
        driver: None,
        debug: Some(false),
        audio: Some(selected),
        turn: Some(selected),
        logs: selected,
      };
      let widths = ButtonWidths::for_width(status, bounds.width());
      let frame = |events| {
        let mut painted = Frame::new(bounds, Rect::NOTHING);
        let output = view::run_headless(
          &ctx,
          egui::RawInput {
            screen_rect: Some(bounds),
            focused: true,
            events,
            ..Default::default()
          },
          |ui| {
            let action = title_bar(ui, bounds, status, widths, false, true);
            painted = Frame::new(bounds, Rect::NOTHING).apply(ui.ctx(), Window::default(), action);
          },
        );
        (painted, output)
      };

      let (_, initial) = frame(Vec::new());
      let mut right = bounds.right() - 3.0 * widths.window - widths.debug - widths.separator;
      for (label, expected) in [
        ("Logs", [true, false, false]),
        ("Audio", [false, true, false]),
        (turn_label, [false, false, true]),
      ] {
        let slot = button_slot(bounds, right, widths.session);
        right -= widths.session;
        let shapes = || {
          initial.shapes.iter().filter_map(|shape| {
            let painted = shape.shape.visual_bounding_rect();
            (painted.is_positive() && slot.contains_rect(painted)).then_some(&shape.shape)
          })
        };
        assert!(!shapes().any(|shape| matches!(shape, egui::epaint::Shape::Text(_))));
        assert!(
          shapes().any(|shape| matches!(
            shape,
            egui::epaint::Shape::LineSegment { .. }
              | egui::epaint::Shape::Path(_)
              | egui::epaint::Shape::Circle(_)
          )),
          "missing {label} icon in {}-point toolbar",
          bounds.width()
        );
        let at = slot.center();
        assert!(bounds.contains(at));
        frame(vec![egui::Event::PointerMoved(at)]);
        let (_, pressed) = frame(vec![primary_button(at, true)]);
        assert!(
          pressed.viewport_output[&egui::ViewportId::ROOT]
            .commands
            .is_empty()
        );
        let (clicked, output) = frame(vec![primary_button(at, false)]);
        assert_eq!(
          [
            clicked.toggle_logs,
            clicked.toggle_audio,
            clicked.toggle_turn
          ],
          expected
        );
        assert!(!clicked.close);
        assert!(output.platform_output.events.iter().any(|event| {
          matches!(event, egui::output::OutputEvent::Clicked(info)
            if info.role == egui::Role::Button
              && info.label.as_deref() == Some(label)
              && info.selected == Some(selected))
        }));
      }
    }
  }

  #[test]
  fn main_panel_button_focuses_root_without_sending_viewer_commands() {
    let ctx = egui::Context::default();
    ctx.set_embed_viewports(false);
    let window = Window::new();
    window.hide_setup(&ctx);
    view::run_headless(&ctx, egui::RawInput::default(), |ui| {
      ui.ctx()
        .show_viewport_deferred(window.id(), egui::ViewportBuilder::default(), |_, _| {});
    });
    let bounds = Rect::from_min_size(Pos2::ZERO, egui::vec2(420.0, BAR_HEIGHT));
    let status = Status {
      text: "Connected",
      error: false,
      driver: None,
      debug: Some(false),
      audio: Some(false),
      turn: Some(false),
      logs: false,
    };
    let widths = ButtonWidths::for_width(status, bounds.width());
    let at = egui::pos2(
      bounds.right() - widths.total(status) + widths.main_panel * 0.5,
      BAR_HEIGHT * 0.5,
    );
    let frame = |events| {
      let mut input = egui::RawInput {
        viewport_id: window.id(),
        focused: true,
        screen_rect: Some(bounds),
        events,
        ..Default::default()
      };
      input.viewports.entry(window.id()).or_default().parent = Some(egui::ViewportId::ROOT);
      view::run_headless(&ctx, input, |ui| {
        let action = title_bar(ui, bounds, status, widths, false, true);
        let frame = Frame::new(bounds, Rect::NOTHING).apply(ui.ctx(), window, action);
        assert!(!frame.close && !frame.toggle_debug && !frame.toggle_audio && !frame.toggle_turn);
      })
    };
    frame(vec![egui::Event::PointerMoved(at)]);
    let pressed = frame(vec![primary_button(at, true)]);
    let released = frame(vec![primary_button(at, false)]);
    assert!(pressed.viewport_output[&window.id()].commands.is_empty());
    assert!(released.viewport_output[&window.id()].commands.is_empty());
    let root = &released.viewport_output[&egui::ViewportId::ROOT].commands;
    assert!(root.contains(&ViewportCommand::Visible(true)));
    assert!(root.contains(&ViewportCommand::Focus));
    assert_eq!(view::setup_origin(&ctx), Some(window));
  }
}
