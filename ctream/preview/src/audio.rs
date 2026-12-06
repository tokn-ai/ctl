//! Each selected source has its own transport and playback stream in the viewer.
mod lane;

use crate::{
  background_for,
  requests::{Requests, Scoped, Traffic},
  viewer_log::{Level, Log},
};
use ctream_client::transport::Cancellation;
use ctream_client::{Session, transport::Transport};
use ctream_driver_audio::device::{Microphone, Playback};
use ctream_proto::{AudioApplication, AudioCaptureSource, Target};
use eframe::egui;
use lane::Lane;
use std::{
  collections::BTreeMap,
  io,
  sync::{
    Arc,
    mpsc::{Receiver, TryRecvError},
  },
};

struct ApplicationQuery {
  _requests: Requests,
  result: Receiver<io::Result<Vec<AudioApplication>>>,
}

enum ApplicationList {
  NotLoaded,
  Loading(ApplicationQuery),
  Ready,
  Failed(String),
}

#[derive(Default)]
enum StreamState {
  #[default]
  Off,
  Queued,
  Active(Lane),
  Failed(String),
}

impl StreamState {
  fn selected(&self) -> bool {
    matches!(self, Self::Queued | Self::Active(_))
  }

  fn checkbox(&self, ui: &mut egui::Ui, label: &str) -> Option<bool> {
    let mut selected = self.selected();
    let changed = ui.checkbox(&mut selected, label).changed();
    match self {
      Self::Active(lane) => {
        ui.small(&lane.status);
      }
      Self::Failed(error) => {
        ui.colored_label(ui.visuals().error_fg_color, error);
      }
      Self::Off | Self::Queued => {}
    }
    changed.then_some(selected)
  }

  fn poll_error(&mut self) -> Option<io::Error> {
    let Self::Active(lane) = self else {
      return None;
    };
    let error = lane.poll().err()?;
    *self = Self::Failed(error.to_string());
    Some(error)
  }
}

#[derive(Default)]
struct Output {
  label: String,
  available: bool,
  playback: StreamState,
}

pub(super) struct Panel<T> {
  transport: Arc<T>,
  traffic: Traffic,
  target: Target,
  host_playback: bool,
  running: bool,
  open: bool,
  applications: ApplicationList,
  outputs: BTreeMap<AudioCaptureSource, Output>,
  mic: StreamState,
}

impl<T: Transport + Send + Sync + 'static> Panel<T> {
  pub fn new(transport: Arc<T>, traffic: Traffic, target: Target, host_playback: bool) -> Self {
    Self {
      transport,
      traffic,
      target,
      host_playback,
      running: false,
      open: false,
      applications: ApplicationList::NotLoaded,
      outputs: BTreeMap::from([(
        AudioCaptureSource::System,
        Output {
          label: "System output".into(),
          available: true,
          ..Output::default()
        },
      )]),
      mic: StreamState::Off,
    }
  }

  fn request(&self) -> (Requests, Session<Scoped<T>>) {
    let requests = Requests::metered(self.traffic.clone());
    // Host audio belongs to the connection's sound server, regardless of the capture window.
    let session = requests
      .client(self.transport.clone())
      .session(self.target, None);
    (requests, session)
  }

  pub fn active(&self) -> bool {
    self.open
      || self
        .outputs
        .values()
        .any(|output| output.playback.selected())
      || self.mic.selected()
  }

  pub fn prepare_viewer(&mut self, traffic: Traffic, target: Target) {
    self.open = false;
    self.applications = ApplicationList::NotLoaded;
    self.traffic = traffic;
    self.target = target;
  }

  pub fn start_queued(&mut self, ctx: &egui::Context) {
    if self.running {
      return;
    }
    self.running = true;
    let sources: Vec<_> = self
      .outputs
      .iter()
      .filter_map(|(&source, output)| {
        matches!(output.playback, StreamState::Queued).then_some(source)
      })
      .collect();
    for source in sources {
      self.listen(ctx, source, true);
    }
    if matches!(self.mic, StreamState::Queued) {
      self.microphone(ctx, true);
    }
  }

  pub fn toggle(&mut self, ctx: &egui::Context) {
    self.open = !self.open;
    if self.open && self.host_playback {
      self.refresh(ctx);
    }
  }

  fn refresh(&mut self, ctx: &egui::Context) {
    let (requests, session) = self.request();
    let result = background_for(ctx, ctx.viewport_id(), move || session.audio_applications());
    self.applications = ApplicationList::Loading(ApplicationQuery {
      _requests: requests,
      result,
    });
  }

  fn update_applications(&mut self, apps: Vec<AudioApplication>) {
    for (source, output) in &mut self.outputs {
      output.available = *source == AudioCaptureSource::System;
    }
    for app in apps {
      let source = AudioCaptureSource::Application {
        process_id: app.process_id,
      };
      let output = self.outputs.entry(source).or_default();
      output.label = format!("{} (PID {})", app.name, app.process_id);
      output.available = true;
    }
    // A selected process can pause playback and disappear from discovery.
    self
      .outputs
      .retain(|_, output| output.available || output.playback.selected());
  }

  fn listen(&mut self, ctx: &egui::Context, source: AudioCaptureSource, enabled: bool) {
    if !enabled && !self.outputs[&source].available {
      self.outputs.remove(&source);
      return;
    }
    let playback = if !enabled {
      StreamState::Off
    } else if self.running {
      let (requests, session) = self.request();
      StreamState::Active(Lane::start(requests, ctx, move |worker| {
        let mut remote = session.audio_capture(source)?;
        worker.check_open()?;
        let mut playback = Playback::open()?;
        worker.ready(
          Cancellation::new(playback.stop_handle()),
          "Listening".into(),
        )?;
        io::copy(&mut remote, &mut playback)?;
        Ok(())
      }))
    } else {
      StreamState::Queued
    };
    self
      .outputs
      .get_mut(&source)
      .expect("rendered audio source")
      .playback = playback;
  }

  fn microphone(&mut self, ctx: &egui::Context, enable: bool) {
    self.mic = if !enable {
      StreamState::Off
    } else if self.running {
      let (requests, session) = self.request();
      StreamState::Active(Lane::start(requests, ctx, move |worker| {
        let mut remote = session.audio_microphone()?;
        worker.check_open()?;
        let mut microphone = Microphone::open()?;
        worker.ready(
          Cancellation::new(microphone.stop_handle()),
          format!(
            "On the host, select {} as the input device.",
            remote.source_name()
          ),
        )?;
        io::copy(&mut microphone, &mut remote)?;
        Ok(())
      }))
    } else {
      StreamState::Queued
    };
  }

  fn poll(&mut self, logs: &mut Log) {
    if let ApplicationList::Loading(query) = &self.applications {
      match query.result.try_recv() {
        Err(TryRecvError::Empty) => {}
        update => {
          self.applications =
            match update.unwrap_or_else(|_| Err(io::Error::other("Application query stopped"))) {
              Ok(apps) => {
                self.update_applications(apps);
                ApplicationList::Ready
              }
              Err(error) => {
                logs.record(Level::Warning, format!("Audio application list: {error}"));
                ApplicationList::Failed(error.to_string())
              }
            };
        }
      }
    }
    for output in self.outputs.values_mut() {
      if let Some(error) = output.playback.poll_error() {
        logs.record(Level::Error, format!("Audio playback: {error}"));
        self.open = true;
      }
    }
    if let Some(error) = self.mic.poll_error() {
      logs.record(Level::Error, format!("Microphone stream: {error}"));
      self.open = true;
    }
  }

  pub fn show_setup(&mut self, ui: &mut egui::Ui, logs: &mut Log) {
    if self.host_playback && matches!(self.applications, ApplicationList::NotLoaded) {
      self.refresh(ui.ctx());
    }
    self.poll(logs);
    self.controls(ui);
  }

  pub fn show(&mut self, ctx: &egui::Context, logs: &mut Log) -> egui::Rect {
    self.poll(logs);
    let mut open = self.open;
    let window = egui::Window::new("Audio")
      .open(&mut open)
      .resizable(false)
      .collapsible(false)
      .default_width(280.0)
      .max_width(360.0)
      .show(ctx, |ui| {
        if self.host_playback {
          ui.strong("Listen to host audio");
        }
        self.controls(ui);
      });
    self.open = open;
    window.map_or(egui::Rect::NOTHING, |shown| shown.response.rect)
  }

  fn controls(&mut self, ui: &mut egui::Ui) {
    if self.host_playback {
      self.playback_controls(ui);
    } else {
      ui.label("Host playback requires a separate sound server.");
    }
    ui.separator();
    if let Some(enabled) = self.mic.checkbox(ui, "Send microphone to host") {
      self.microphone(ui.ctx(), enabled);
    }
  }

  fn playback_controls(&mut self, ui: &mut egui::Ui) {
    let system = AudioCaptureSource::System;
    let output = &self.outputs[&system];
    if let Some(on) = output.playback.checkbox(ui, &output.label) {
      self.listen(ui.ctx(), system, on);
    }
    ui.horizontal_wrapped(|ui| {
      ui.label("Playing applications");
      if ui
        .add_enabled(
          !matches!(self.applications, ApplicationList::Loading(_)),
          egui::Button::new("Refresh"),
        )
        .clicked()
      {
        self.refresh(ui.ctx());
      }
    });
    match &self.applications {
      ApplicationList::Loading(_) => {
        ui.spinner();
      }
      ApplicationList::Failed(error) => {
        ui.colored_label(ui.visuals().error_fg_color, error);
      }
      ApplicationList::Ready if self.outputs.len() == 1 => {
        ui.weak("No applications are playing audio.");
      }
      _ => {}
    }
    let mut changes = Vec::new();
    egui::ScrollArea::vertical()
      .id_salt("audio_sources")
      .auto_shrink([false, true])
      .max_height(120.0)
      .show(ui, |ui| {
        for (&source, output) in &self.outputs {
          if let AudioCaptureSource::Application { process_id } = source
            && let Some(on) = ui
              .push_id(process_id, |ui| output.playback.checkbox(ui, &output.label))
              .inner
          {
            changes.push((source, on));
          }
        }
      });
    for (source, on) in changes {
      self.listen(ui.ctx(), source, on);
    }
  }
}
