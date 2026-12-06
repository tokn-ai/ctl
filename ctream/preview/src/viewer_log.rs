use eframe::egui;
use std::{collections::VecDeque, fmt::Write as _, time::Instant};

const MAX_ENTRIES: usize = 128;
const MAX_BYTES: usize = 48 * 1024;
const MAX_MESSAGE_BYTES: usize = 1024;

pub(super) enum Level {
  Info,
  Warning,
  Error,
}

impl Level {
  fn label(&self) -> &'static str {
    match self {
      Self::Info => "INFO",
      Self::Warning => "WARN",
      Self::Error => "ERROR",
    }
  }
}

pub(super) struct Log {
  open: bool,
  started: Instant,
  text: String,
  entry_lengths: VecDeque<usize>,
}

impl Default for Log {
  fn default() -> Self {
    Self {
      open: false,
      started: Instant::now(),
      text: String::new(),
      entry_lengths: VecDeque::new(),
    }
  }
}

impl Log {
  pub(super) fn toggle(&mut self) {
    self.open = !self.open;
  }

  pub(super) fn is_open(&self) -> bool {
    self.open
  }

  pub(super) fn record(&mut self, level: Level, message: impl Into<String>) {
    let message = message.into();
    let trimmed = message.trim();
    let end = trimmed.floor_char_boundary(MAX_MESSAGE_BYTES);
    let start = self.text.len();
    let elapsed = self.started.elapsed();
    write!(
      self.text,
      "[+{}.{:03} s] {}  ",
      elapsed.as_secs(),
      elapsed.subsec_millis(),
      level.label()
    )
    .expect("writing to the log string");
    for ch in trimmed[..end].chars() {
      match ch {
        '\n' => self.text.push_str("\n  "),
        '\t' => self.text.push(' '),
        _ if !ch.is_control() => self.text.push(ch),
        _ => {}
      }
    }
    if end < trimmed.len() {
      self.text.push('…');
    }
    self.text.push('\n');
    self.entry_lengths.push_back(self.text.len() - start);

    let mut remove = 0;
    while self.entry_lengths.len() > MAX_ENTRIES || self.text.len() - remove > MAX_BYTES {
      remove += self.entry_lengths.pop_front().expect("old log entry");
    }
    self.text.drain(..remove);
  }

  pub(super) fn show(&mut self, ctx: &egui::Context) {
    if !self.open {
      return;
    }
    let viewport = ctx.content_rect();
    let width = (viewport.width() - 36.0).clamp(140.0, 640.0);
    let height = (viewport.height() - 92.0).clamp(48.0, 360.0);
    let text = &self.text;
    let panel = panel_id(ctx);
    egui::Window::new("Viewer log")
      .id(panel)
      .open(&mut self.open)
      .collapsible(false)
      .default_width(width)
      .max_width(width)
      .show(ctx, |ui| {
        if ui
          .add_enabled(!text.is_empty(), egui::Button::new("Copy all"))
          .clicked()
        {
          ui.ctx().copy_text(text.clone());
        }
        egui::ScrollArea::vertical()
          .id_salt("viewer_log_entries")
          .auto_shrink([false, true])
          .stick_to_bottom(true)
          .max_height(height)
          .show(ui, |ui| {
            // The immutable text buffer allows selection and copying.
            let mut readonly = text.as_str();
            ui.add(
              egui::TextEdit::multiline(&mut readonly)
                .id(panel.with("text"))
                .font(egui::TextStyle::Monospace)
                .desired_width(f32::INFINITY)
                .desired_rows(5)
                .hint_text("No viewer events yet."),
            );
          });
      });
  }
}

fn panel_id(ctx: &egui::Context) -> egui::Id {
  egui::Id::unique((ctx.viewport_id(), "viewer_log"))
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn log_retains_recent_events_and_marks_their_levels() {
    let mut log = Log::default();
    for index in 0..MAX_ENTRIES + 1 {
      log.record(Level::Info, format!("event {index}\ncontinuation"));
    }
    assert!(!log.text.contains("event 0\n"));
    assert!(log.text.contains("INFO  event 1\n  continuation\n"));
    assert_eq!(log.entry_lengths.len(), MAX_ENTRIES);

    assert!(!log.is_open());
    log.toggle();
    assert!(log.is_open());
    log.toggle();
    assert!(log.text.contains("INFO  event 1"));
  }

  #[test]
  fn log_bounds_utf8_without_splitting_an_entry_or_retaining_controls() {
    let mut log = Log::default();
    let message = format!("\u{1b}{}", "界".repeat(MAX_MESSAGE_BYTES));
    for _ in 0..MAX_ENTRIES {
      log.record(Level::Warning, message.clone());
    }
    log.record(Level::Error, "last event");
    assert!(log.text.len() <= MAX_BYTES);
    assert_eq!(log.text.len(), log.entry_lengths.iter().sum::<usize>());
    assert!(!log.text.contains('\u{1b}'));
    assert!(log.text.contains("…\n"));
    assert!(log.text.ends_with("ERROR  last event\n"));
    assert!(log.text.lines().all(|line| line.starts_with("[+")));
  }

  #[test]
  fn viewer_log_text_can_be_selected_and_copied_without_editing_it() {
    let ctx = egui::Context::default();
    let mut log = Log::default();
    log.record(Level::Info, "Connected");
    log.toggle();
    let original = log.text.clone();
    let draw = |log: &mut Log, events| {
      crate::view::run_headless(
        &ctx,
        egui::RawInput {
          screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(720.0, 480.0),
          )),
          events,
          ..Default::default()
        },
        |ui| log.show(ui.ctx()),
      )
    };
    draw(&mut log, vec![]);
    let text_id = panel_id(&ctx).with("text");
    ctx.memory_mut(|memory| memory.request_focus(text_id));
    let output = draw(
      &mut log,
      vec![
        egui::Event::Key {
          key: egui::Key::A,
          physical_key: None,
          pressed: true,
          repeat: false,
          modifiers: egui::Modifiers::COMMAND,
        },
        egui::Event::Copy,
        egui::Event::Text("changed".into()),
      ],
    );
    assert!(
      output
        .platform_output
        .commands
        .contains(&egui::OutputCommand::CopyText(original.clone()))
    );
    assert_eq!(log.text, original);
  }
}
