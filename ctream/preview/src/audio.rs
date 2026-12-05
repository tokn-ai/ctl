//! Each selected source has its own transport and playback stream in the viewer.
mod lane;

use crate::{
  background_for,
  requests::{Requests, Scoped, Traffic},
  view::viewer_id,
};
use ctream_client::transport::Cancellation;
use ctream_client::{Session, transport::Transport};
use ctream_driver_audio::device::{Microphone, Playback};
use ctream_proto::{AudioApplication, AudioCaptureSource, Target, Window};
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

#[derive(Default)]
enum PlaybackState {
  #[default]
  Off,
  Active(Lane),
  Failed(String),
}

#[derive(Default)]
struct Output {
  label: String,
  available: bool,
  playback: PlaybackState,
}

impl Output {
  fn selected(&self) -> bool {
    matches!(self.playback, PlaybackState::Active(_))
  }

  fn checkbox(&self, ui: &mut egui::Ui) -> Option<bool> {
    let mut selected = self.selected();
    let changed = ui.checkbox(&mut selected, &self.label).changed();
    match &self.playback {
      PlaybackState::Active(lane) => {
        ui.small(&lane.status);
      }
      PlaybackState::Failed(error) => {
        ui.colored_label(ui.visuals().error_fg_color, error);
      }
      PlaybackState::Off => {}
    }
    changed.then_some(selected)
  }
}

pub(super) struct Panel<T> {
  transport: Arc<T>,
  traffic: Traffic,
  target: Target,
  window: Option<Window>,
  host_playback: bool,
  open: bool,
  application_query: Option<ApplicationQuery>,
  list_error: Option<String>,
  outputs: BTreeMap<AudioCaptureSource, Output>,
  mic: Option<Lane>,
  mic_error: Option<String>,
}

impl<T: Transport + Send + Sync + 'static> Panel<T> {
  pub fn new(
    transport: Arc<T>,
    traffic: Traffic,
    target: Target,
    window: Option<Window>,
    host_playback: bool,
  ) -> Self {
    Self {
      transport,
      traffic,
      target,
      window,
      host_playback,
      open: false,
      application_query: None,
      list_error: None,
      outputs: BTreeMap::from([(
        AudioCaptureSource::System,
        Output {
          label: "System output".into(),
          available: true,
          ..Output::default()
        },
      )]),
      mic: None,
      mic_error: None,
    }
  }

  fn request(&self) -> (Requests, Session<Scoped<T>>) {
    let requests = Requests::metered(self.traffic.clone());
    let session = requests
      .client(self.transport.clone())
      .session(self.target, self.window.clone());
    (requests, session)
  }

  pub fn active(&self) -> bool {
    self.open || self.outputs.values().any(Output::selected) || self.mic.is_some()
  }

  pub fn toggle(&mut self, ctx: &egui::Context) {
    self.open = !self.open;
    if self.open && self.host_playback {
      self.refresh(ctx);
    }
  }

  fn refresh(&mut self, ctx: &egui::Context) {
    self.application_query.take();
    self.list_error = None;
    let (requests, session) = self.request();
    let result = background_for(ctx, viewer_id(), move || session.audio_applications());
    self.application_query = Some(ApplicationQuery {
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
      .retain(|_, output| output.available || output.selected());
  }

  fn listen(&mut self, ctx: &egui::Context, source: AudioCaptureSource, enabled: bool) {
    if !enabled && !self.outputs[&source].available {
      self.outputs.remove(&source);
      return;
    }
    let playback = if enabled {
      let (requests, session) = self.request();
      PlaybackState::Active(Lane::start(requests, ctx, move |worker| {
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
      PlaybackState::Off
    };
    self
      .outputs
      .get_mut(&source)
      .expect("rendered audio source")
      .playback = playback;
  }

  fn microphone(&mut self, ctx: &egui::Context, enable: bool) {
    self.mic = None;
    self.mic_error = None;
    if enable {
      let (requests, session) = self.request();
      self.mic = Some(Lane::start(requests, ctx, move |worker| {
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
      }));
    }
  }

  fn poll(&mut self) {
    if let Some(query) = &self.application_query {
      match query.result.try_recv() {
        Err(TryRecvError::Empty) => {}
        update => {
          self.application_query = None;
          match update.unwrap_or_else(|_| Err(io::Error::other("Application query stopped"))) {
            Ok(apps) => self.update_applications(apps),
            Err(error) => self.list_error = Some(error.to_string()),
          }
        }
      }
    }
    for output in self.outputs.values_mut() {
      if let PlaybackState::Active(lane) = &mut output.playback
        && let Err(error) = lane.poll()
      {
        output.playback = PlaybackState::Failed(error.to_string());
        self.open = true;
      }
    }
    if let Some(lane) = &mut self.mic
      && let Err(error) = lane.poll()
    {
      self.mic = None;
      self.mic_error = Some(error.to_string());
      self.open = true;
    }
  }

  pub fn show(&mut self, ctx: &egui::Context) -> egui::Rect {
    self.poll();
    let mut open = self.open;
    let window = egui::Window::new("Audio")
      .open(&mut open)
      .resizable(false)
      .collapsible(false)
      .default_width(280.0)
      .max_width(360.0)
      .show(ctx, |ui| {
        if self.host_playback {
          self.playback_controls(ui);
        } else {
          ui.label("Host playback requires a separate sound server.");
        }
        ui.separator();
        let mut enabled = self.mic.is_some();
        if ui
          .checkbox(&mut enabled, "Send microphone to host")
          .changed()
        {
          self.microphone(ctx, enabled);
        }
        if let Some(lane) = &self.mic {
          ui.small(&lane.status);
        }
        if let Some(error) = &self.mic_error {
          ui.colored_label(ui.visuals().error_fg_color, error);
        }
      });
    self.open = open;
    window.map_or(egui::Rect::NOTHING, |shown| shown.response.rect)
  }

  fn playback_controls(&mut self, ui: &mut egui::Ui) {
    ui.strong("Listen to host audio");
    let system = AudioCaptureSource::System;
    if let Some(on) = self.outputs[&system].checkbox(ui) {
      self.listen(ui.ctx(), system, on);
    }
    ui.horizontal(|ui| {
      ui.label("Playing applications");
      if ui
        .add_enabled(
          self.application_query.is_none(),
          egui::Button::new("Refresh"),
        )
        .clicked()
      {
        self.refresh(ui.ctx());
      }
    });
    if self.application_query.is_some() {
      ui.spinner();
    } else if let Some(error) = &self.list_error {
      ui.colored_label(ui.visuals().error_fg_color, error);
    } else if self.outputs.len() == 1 {
      ui.weak("No applications are playing audio.");
    }
    let mut changes = Vec::new();
    egui::ScrollArea::vertical()
      .id_salt("audio_sources")
      .auto_shrink([false, true])
      .max_height(120.0)
      .show(ui, |ui| {
        for (&source, output) in &self.outputs {
          if let AudioCaptureSource::Application { process_id } = source
            && let Some(on) = ui.push_id(process_id, |ui| output.checkbox(ui)).inner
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
